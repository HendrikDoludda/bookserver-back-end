//! What admins put into an added directory: the names a folder or a file may take, and how deep a
//! folder and how long a path may be; an upload's folder, found on disk as the scan reads folders;
//! the folders a directory holds; what the scan will make of a file before it is sent; and storing
//! one — streamed into a staging file, placed without overwriting anything, and handed to the scans
//! of changes. Which files a scanned directory takes, and what they become, its module says through
//! [`Uploads`]; one the server doesn't scan takes the media files another server reads.

use std::{
    collections::{BTreeSet, HashSet},
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Write},
    mem,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Condvar, Mutex, PoisonError,
    },
    time::{Duration, SystemTime},
};

use axum::{
    body::Bytes,
    http::{header, HeaderMap},
};
use futures::{Stream, StreamExt};
use rusqlite::Connection;
use serde_json::{Map, Value};
use tracing::{info, warn};
use uuid::Uuid;

use crate::{
    data_models::{
        scan_model::{ScanScope, ScanTrigger},
        upload_model::{FilePreview, MediaPreview, UploadPreview, UploadPreviewRequest},
    },
    database_related_scripts::{db::checked_unix_time, db_upload_staging},
    db::Database,
    error_types::{AppErrors, LibraryError, UploadError},
    file_names::{is_plain_visible, is_valid_new_name, natural_order, rename_over, MAX_PATH_BYTES},
    models::{Directory, LibraryMetadata, LibraryType},
    modules::{fields_of, ModuleSwitches, Modules},
    scanner::{
        folder_watch::{within, Call, FolderWatch, CALL_LIMIT},
        lock,
        scan::{self, match_key},
        scan_jobs::ScanJobs,
    },
};

/// How many folders deep below a directory's root an upload may go.
// Each level is one more folder a request reads and matches; a library nests a few — a publisher,
// a series, a volume.
pub const MAX_DEPTH: usize = 16;

/// The start of a staging file's name: hidden, so neither the scan nor the watcher reads it.
pub const STAGING_PREFIX: &str = ".bookserver-upload-";

/// The length of a staging file's name: [`STAGING_PREFIX`] and a UUID's 36 characters.
const STAGING_NAME_BYTES: usize = STAGING_PREFIX.len() + 36;

/// The most names one preview reads.
// Several volumes' pages at once, while a request's work stays bounded.
pub const MAX_PREVIEW_NAMES: usize = 500;

/// What uploads leave free on the drive that holds the server's data folder.
// SQLite fails a write on a full disk, and the covers are written to that drive too.
const DATA_RESERVE: u64 = 1024 * 1024 * 1024;

/// How long an upload waits for the next bytes of its file before it ends.
// A phone gone to sleep sends nothing more, and would hold its staging file and its room for good.
pub const IDLE_LIMIT: Duration = Duration::from_secs(2 * 60);

/// How many bytes an upload hands its drive at once.
// Few calls into a slow share, while a request holds little memory.
const PIECE_BYTES: usize = 1024 * 1024;

/// How many bytes an upload writes between two syncs to disk.
// The system may hold gigabytes not yet written to a slow drive, more than one closing sync
// flushes within `CALL_LIMIT`; 64 MiB takes 13 s at 5 MB/s.
const SYNC_BYTES: u64 = 64 * 1024 * 1024;

/// The files a directory the server doesn't scan takes, by extension: video, subtitles, artwork and
/// `.nfo` details.
// What Plex, Jellyfin and Emby read in a movie's or a show's folder.
const MEDIA_EXTENSIONS: [&str; 19] = [
    "mkv", "mp4", "m4v", "avi", "mov", "webm", "ts", "m2ts", "srt", "ass", "ssa", "vtt", "sub",
    "idx", "sup", "jpg", "jpeg", "png", "nfo",
];

/// What a module says about the files uploaded into the directories it reads.
pub trait Uploads: Send + Sync {
    /// Whether the catalog holds anything of the directory `directory_id`: then an empty root is an
    /// unplugged drive's mount point, and takes nothing.
    fn holds_any(&self, conn: &Connection, directory_id: i64) -> Result<bool, AppErrors>;

    /// The rules for files going into `into`; told from its listing alone, without a call into the
    /// disk or the database.
    fn rules(&self, into: &Target) -> Box<dyn FolderRules>;

    /// The files on disk, besides those `into` holds, that decide what the scan makes of `names`
    /// there. It may read the disk: it runs on the blocking pool, without the database.
    fn around(&self, _into: &Target, _names: &[String]) -> Vec<PathBuf> {
        Vec::new()
    }

    /// What a preview says the scan will make of each of `names` in `into`, in their order; all of
    /// them have passed [`Uploads::rules`], and `around` is what [`Uploads::around`] found.
    fn previews(
        &self,
        conn: &Connection,
        into: &Target,
        around: &[PathBuf],
        names: &[String],
    ) -> Result<Vec<Map<String, Value>>, AppErrors>;
}

/// Which files may go into one folder, beside those it holds.
pub trait FolderRules {
    /// Why a file named `name` can't go there, if so. The name itself, the length of its path and
    /// whether it is taken are the core's to check.
    fn check(&self, name: &str) -> Result<(), AppErrors>;

    /// A file named `name`, which passed, counts as lying there for the names after it.
    fn arrived(&mut self, _name: &str) {}
}

/// Where files go: a folder of an added directory, and what it holds.
#[derive(Debug)]
pub struct Target {
    pub directory_id: i64,
    /// The type of the directory's library, if it has one.
    pub library_type: Option<LibraryType>,
    pub folder: Folder,
    pub contents: Contents,
}

/// What a folder holds.
#[derive(Debug, Default)]
pub struct Contents {
    /// Every entry's name, folded: a new file's name can't fold to one of them.
    taken: HashSet<String>,
    /// The files the scan reads: real and visible, lying directly in it.
    files: Vec<String>,
}

impl Contents {
    pub fn files(&self) -> &[String] {
        &self.files
    }

    /// A folder that holds the files `names`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn of_files(names: &[&str]) -> Self {
        Contents {
            taken: names.iter().map(|name| match_key(name)).collect(),
            files: names.iter().map(|name| name.to_string()).collect(),
        }
    }
}

/// What `folder` holds, read as the walk reads it: a hidden entry or a symlink is no file of it,
/// but every name is taken.
fn contents_of(folder: &Path) -> Result<Contents, UploadError> {
    let mut contents = Contents::default();
    for entry in fs::read_dir(folder).map_err(disk_error)?.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        contents.taken.insert(match_key(&name));
        let is_file = entry.file_type().is_ok_and(|kind| kind.is_file());
        if is_file && !scan::is_hidden(OsStr::new(&name)) {
            contents.files.push(name);
        }
    }
    Ok(contents)
}

/// Each of `names` going into `into`, or why its upload would be refused. A name counts against the
/// ones before it that pass, as if they had arrived.
pub fn check_names(
    uploads: &dyn Uploads,
    into: &Target,
    names: &[String],
) -> Vec<Result<(), AppErrors>> {
    let mut rules = uploads.rules(into);
    let mut taken = into.contents.taken.clone();
    names
        .iter()
        .map(|name| {
            check_name(&*rules, &into.folder, &taken, name)?;
            taken.insert(match_key(name));
            rules.arrived(name);
            Ok(())
        })
        .collect()
}

/// Why a file named `name` can't go into `folder`, if so: a name a new file can't take, the
/// folder's `rules`, a path too long, or a name that an entry in `taken` folds to.
fn check_name(
    rules: &dyn FolderRules,
    folder: &Folder,
    taken: &HashSet<String>,
    name: &str,
) -> Result<(), AppErrors> {
    if !is_valid_new_name(name) {
        return Err(UploadError::InvalidFileName.into());
    }
    rules.check(name)?;
    if !path_fits(&folder.root, &folder.names, name) {
        return Err(UploadError::PathTooLong.into());
    }
    if taken.contains(&match_key(name)) {
        return Err(UploadError::FileTaken.into());
    }
    Ok(())
}

/// The media files for another server that a directory this one doesn't scan takes, anywhere in it:
/// those of [`MEDIA_EXTENSIONS`], in any case.
struct MediaFiles;

impl Uploads for MediaFiles {
    /// Always, as no catalog can tell an unplugged drive from a directory empty from the start.
    fn holds_any(&self, _conn: &Connection, _directory_id: i64) -> Result<bool, AppErrors> {
        Ok(true)
    }

    fn rules(&self, _into: &Target) -> Box<dyn FolderRules> {
        Box::new(MediaFiles)
    }

    fn previews(
        &self,
        _conn: &Connection,
        _into: &Target,
        _around: &[PathBuf],
        names: &[String],
    ) -> Result<Vec<Map<String, Value>>, AppErrors> {
        Ok(names
            .iter()
            .map(|name| fields_of(&MediaPreview::named(name)))
            .collect())
    }
}

impl FolderRules for MediaFiles {
    fn check(&self, name: &str) -> Result<(), AppErrors> {
        let extension = Path::new(name).extension().and_then(OsStr::to_str);
        let is_media = extension.is_some_and(|extension| {
            MEDIA_EXTENSIONS
                .iter()
                .any(|media| media.eq_ignore_ascii_case(extension))
        });
        if is_media {
            Ok(())
        } else {
            Err(UploadError::NotAMediaFile.into())
        }
    }
}

/// The folders `folder` names, `/` between them, from the directory's root down — none for the
/// root itself; the empty names a leading, trailing or doubled `/` leaves are skipped. 400
/// `invalid_folder_name` for a name the scan wouldn't read — hidden, `.` or `..`, or no plain name
/// on this system — and past [`MAX_DEPTH`] folders. That is all an existing folder has to pass; a
/// missing one, which the server would make, must also pass [`is_valid_new_name`].
pub fn folder_names(folder: &str) -> Result<Vec<String>, UploadError> {
    let names: Vec<String> = folder
        .split('/')
        .filter(|name| !name.is_empty())
        .map(String::from)
        .collect();
    if names.len() > MAX_DEPTH || !names.iter().all(|name| is_plain_visible(name)) {
        return Err(UploadError::InvalidFolderName);
    }
    Ok(names)
}

/// Whether a file named `name` fits into `folders` — spelled as on disk, from the root down — of
/// the directory at `root` within [`MAX_PATH_BYTES`], as does the staging file it arrives in.
pub fn path_fits(root: &Path, folders: &[String], name: &str) -> bool {
    let folders: usize = folders.iter().map(|folder| folder.len() + 1).sum();
    root.as_os_str().len() + folders + 1 + name.len().max(STAGING_NAME_BYTES) <= MAX_PATH_BYTES
}

/// An upload's folder inside its directory: its folders as far as they exist, spelled as the disk
/// spells them, and the rest as typed, for the server to make.
#[derive(Debug, Clone)]
pub struct Folder {
    root: PathBuf,
    names: Vec<String>,
    /// How many of `names`, from the first, exist.
    existing: usize,
}

impl Folder {
    /// The folder `names` of the directory at `root`, the first `existing` of them there.
    #[cfg(any(test, feature = "test-support"))]
    pub fn at(root: &str, names: &[&str], existing: usize) -> Self {
        Folder {
            root: PathBuf::from(root),
            names: names.iter().map(|name| name.to_string()).collect(),
            existing,
        }
    }

    /// The directory's own folder.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Its folders from the root down.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Whether it is the directory's own folder.
    pub fn is_root(&self) -> bool {
        self.names.is_empty()
    }

    /// Whether all of its folders exist.
    pub fn exists(&self) -> bool {
        self.existing == self.names.len()
    }

    /// The deepest of its folders that exists: the directory's own, if none below it does.
    pub fn deepest(&self) -> PathBuf {
        joined(&self.root, &self.names[..self.existing])
    }

    /// Where it lies once all of its folders exist.
    pub fn path(&self) -> PathBuf {
        joined(&self.root, &self.names)
    }

    /// Its folders that don't exist yet, from the outermost: the ones an upload makes.
    pub fn missing(&self) -> &[String] {
        &self.names[self.existing..]
    }

    /// Its path inside the directory, `/` between its names on every system; empty for the
    /// directory's own folder.
    pub fn relative(&self) -> String {
        self.names.join("/")
    }
}

fn joined(root: &Path, names: &[String]) -> PathBuf {
    names
        .iter()
        .fold(root.to_path_buf(), |path, name| path.join(name))
}

/// Finds `names` — as [`folder_names`] answers them — inside the directory at `root`, as
/// [`locate`] does, and checks that each missing one may name a new folder: 400
/// `invalid_folder_name` if not.
pub fn find_folder(root: &Path, names: &[String], guarded: bool) -> Result<Folder, UploadError> {
    let folder = locate(root, names, guarded)?;
    if !folder.missing().iter().all(|name| is_valid_new_name(name)) {
        return Err(UploadError::InvalidFolderName);
    }
    Ok(folder)
}

/// Finds `names` inside the directory at `root` as the scan reads folders: each the entry of that
/// exact name, else the one whose [`match_key`] is the name's — never a hidden entry or a symlink.
/// A name that isn't there, and every name after it, is missing. 503 `directory_unavailable` when
/// the root is no folder, or is empty while `guarded` ([`Destination::guarded`]), as an unplugged
/// drive's mount point is; 409 `not_a_folder` for a name that is a file, `folder_ambiguous` for one
/// several entries fold to.
fn locate(root: &Path, names: &[String], guarded: bool) -> Result<Folder, UploadError> {
    let metadata = fs::symlink_metadata(root).map_err(|_| UploadError::DirectoryUnavailable)?;
    // A write into an unplugged drive's mount point would land on the disk beneath it.
    if !metadata.is_dir() || (guarded && !scan::holds_anything(root)) {
        return Err(UploadError::DirectoryUnavailable);
    }
    let mut folder = Folder {
        root: root.to_path_buf(),
        names: Vec::new(),
        existing: 0,
    };
    for name in names {
        let entry = if folder.exists() {
            let entries = visible_entries(&folder.deepest())?;
            match matching(&entries, name)? {
                Some((spelled, true)) => Some(spelled.clone()),
                Some((_, false)) => return Err(UploadError::NotAFolder),
                None => None,
            }
        } else {
            None
        };
        match entry {
            Some(spelled) => {
                folder.names.push(spelled);
                folder.existing += 1;
            }
            None => folder.names.push(name.clone()),
        }
    }
    inside(root, &folder.deepest())?;
    Ok(folder)
}

/// The entry of `entries` — `(name, is_folder)` — that `name` names: the one of that exact name,
/// else the one whose [`match_key`] is the name's; 409 `folder_ambiguous` when several are.
fn matching<'a>(
    entries: &'a [(String, bool)],
    name: &str,
) -> Result<Option<&'a (String, bool)>, UploadError> {
    if let Some(exact) = entries.iter().find(|(entry, _)| entry == name) {
        return Ok(Some(exact));
    }
    let key = match_key(name);
    let mut folded = entries.iter().filter(|(entry, _)| match_key(entry) == key);
    match (folded.next(), folded.next()) {
        (None, _) => Ok(None),
        (Some(only), None) => Ok(Some(only)),
        (Some(_), Some(_)) => Err(UploadError::FolderAmbiguous),
    }
}

/// The entries of `folder` that a typed name can match — visible, with UTF-8 names — each with
/// whether it is a real folder, by the entry's own type: a symlink is none, as the scan follows
/// no symlink.
fn visible_entries(folder: &Path) -> Result<Vec<(String, bool)>, UploadError> {
    Ok(fs::read_dir(folder)
        .map_err(disk_error)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
            Some((visible_name(entry.file_name())?, is_folder))
        })
        .collect())
}

/// An entry's name as a typed name can match it: none for a hidden entry, which the scan never
/// reads, nor for a name that isn't UTF-8, which no typed name is.
fn visible_name(name: OsString) -> Option<String> {
    if scan::is_hidden(&name) {
        return None;
    }
    name.into_string().ok()
}

/// Refuses `folder` — 409 `not_a_folder` — unless it lies inside `root` once every symlink is
/// resolved: the way down read none, but a folder can be swapped for one meanwhile.
fn inside(root: &Path, folder: &Path) -> Result<(), UploadError> {
    let real = |path: &Path| fs::canonicalize(path).map_err(disk_error);
    if real(folder)?.starts_with(real(root)?) {
        Ok(())
    } else {
        Err(UploadError::NotAFolder)
    }
}

/// A failed call into a folder on an upload's path: no permission, or a drive mounted read-only,
/// is the server account's; a folder gone meanwhile is missing; a full drive or quota has no room,
/// and a file system too small a file for the bytes; anything else — a share that broke off, a
/// failing drive — leaves the directory unavailable.
fn disk_error(error: io::Error) -> UploadError {
    match error.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
            UploadError::FolderNotWritable
        }
        io::ErrorKind::NotFound => UploadError::FolderNotFound,
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
            UploadError::InsufficientStorage
        }
        io::ErrorKind::FileTooLarge => UploadError::FileTooLarge,
        _ => {
            warn!("a folder of an added directory can't be read: {error}");
            UploadError::DirectoryUnavailable
        }
    }
}

/// The folders directly in `folder` that an upload can go into — real folders, visible, with UTF-8
/// names — in natural order.
pub fn subfolders(folder: &Path) -> Result<Vec<String>, UploadError> {
    let mut names: Vec<String> = visible_entries(folder)?
        .into_iter()
        .filter_map(|(name, is_folder)| is_folder.then_some(name))
        .collect();
    names.sort_by(|a, b| natural_order(a, b));
    Ok(names)
}

/// The bytes uploads into `folder` may take: its drive's space left, less [`DATA_RESERVE`] on the
/// drive that holds `data_folder`.
pub fn room_at(folder: &Path, data_folder: &Path) -> io::Result<u64> {
    let available = fs4::available_space(folder)?;
    Ok(if same_drive(folder, data_folder) {
        available.saturating_sub(DATA_RESERVE)
    } else {
        available
    })
}

/// Whether `one` and `other` lie on the same drive; when that can't be told, they count as one.
#[cfg(unix)]
fn same_drive(one: &Path, other: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (fs::metadata(one), fs::metadata(other)) {
        (Ok(one), Ok(other)) => one.dev() == other.dev(),
        _ => true,
    }
}

/// Whether `one` and `other` lie on the same drive, by their drive letter or share; when that
/// can't be told, they count as one.
#[cfg(not(unix))]
fn same_drive(one: &Path, other: &Path) -> bool {
    let drive = |path: &Path| {
        let real = fs::canonicalize(path).ok()?;
        let first = real.components().next()?;
        Some(first.as_os_str().to_os_string())
    };
    match (drive(one), drive(other)) {
        (Some(one), Some(other)) => one == other,
        _ => true,
    }
}

/// Runs `work` — calls into a directory's folders — on the blocking pool within [`CALL_LIMIT`]: a
/// share that stopped answering leaves the directory unavailable.
async fn on_disk<T, E>(work: impl FnOnce() -> Result<T, E> + Send + 'static) -> Result<T, AppErrors>
where
    T: Send + 'static,
    E: Into<AppErrors> + Send + 'static,
{
    match within(CALL_LIMIT, work).await {
        Call::Returned(result) => result.map_err(Into::into),
        Call::TookTooLong => Err(UploadError::DirectoryUnavailable.into()),
        Call::Panicked => Err(UploadError::TaskFailed.into()),
    }
}

/// The modules that read the added directories, and which of them are switched off.
#[derive(Clone, Default)]
pub struct Readers {
    pub modules: Modules,
    pub switches: ModuleSwitches,
}

/// An added directory as an upload into it reads it.
struct Destination {
    directory_id: i64,
    library_type: Option<LibraryType>,
    root: PathBuf,
    scanned: bool,
    /// What its files are to the module that reads it.
    uploads: Arc<dyn Uploads>,
    /// Whether an empty root counts as an unplugged drive's mount point ([`Uploads::holds_any`]).
    guarded: bool,
}

impl Destination {
    /// The folder `typed` names inside it, and what that holds; nothing is made.
    fn target(&self, typed: &[String]) -> Result<Target, UploadError> {
        let folder = find_folder(&self.root, typed, self.guarded)?;
        let contents = if folder.exists() {
            contents_of(&folder.deepest())?
        } else {
            Contents::default()
        };
        Ok(Target {
            directory_id: self.directory_id,
            library_type: self.library_type,
            folder,
            contents,
        })
    }
}

/// The directory `directory_id` as an upload reads it: 404 `not_found` for no such directory, 409
/// `uploads_not_supported` for one whose module takes none or isn't there, and 409 `module_off`
/// while that module is switched off. One the server doesn't scan is no module's.
async fn directory(
    db: Arc<Database>,
    readers: Readers,
    directory_id: i64,
) -> Result<Destination, AppErrors> {
    db.read(move |conn| {
        let directory = Database::get_entry_with_connection::<Directory>(conn, directory_id)?;
        let library_type = directory
            .library_id
            .map(|library| Database::get_entry_with_connection::<LibraryMetadata>(conn, library))
            .transpose()?
            .map(|library| library.library_type);
        let uploads = if directory.scanned {
            readers.uploads(library_type)?
        } else {
            Arc::new(MediaFiles)
        };
        Ok(Destination {
            directory_id,
            library_type,
            root: PathBuf::from(directory.path),
            scanned: directory.scanned,
            guarded: uploads.holds_any(conn, directory_id)?,
            uploads,
        })
    })
    .await
}

impl Readers {
    /// What the module that reads a directory of a library of `library_type`, or of none, says
    /// about uploads.
    fn uploads(&self, library_type: Option<LibraryType>) -> Result<Arc<dyn Uploads>, AppErrors> {
        let uploads = self
            .modules
            .reader_of(library_type)
            .and_then(|id| self.modules.get(id)?.uploads())
            .ok_or(UploadError::NotSupported)?;
        if self.switches.reader_is_off(&self.modules, library_type) {
            return Err(LibraryError::ModuleOff.into());
        }
        Ok(uploads)
    }
}

/// The folders inside the directory `directory_id`'s folder at `path` that an upload can go into:
/// 404 `not_found` when that folder isn't there.
pub async fn folders_at(
    db: Arc<Database>,
    readers: Readers,
    directory_id: i64,
    path: &str,
) -> Result<Vec<String>, AppErrors> {
    let names = folder_names(path)?;
    let destination = directory(db, readers, directory_id).await?;
    on_disk(move || {
        let folder = locate(&destination.root, &names, destination.guarded)?;
        if !folder.exists() {
            return Err(UploadError::FolderNotFound);
        }
        subfolders(&folder.deepest())
    })
    .await
}

/// What the scan will make of each of `request.names` once uploaded into `request.folder` of the
/// directory `directory_id`, or why its upload would be refused; that folder as it will be on
/// disk; and the room uploads there have. A problem with the folder itself answers for the
/// request; nothing is written.
pub async fn preview(
    db: Arc<Database>,
    readers: Readers,
    directory_id: i64,
    request: UploadPreviewRequest,
) -> Result<UploadPreview, AppErrors> {
    if request.names.len() > MAX_PREVIEW_NAMES {
        return Err(AppErrors::InvalidRequest);
    }
    let typed = folder_names(&request.folder)?;
    let names = request.names;
    let destination = directory(Arc::clone(&db), readers, directory_id).await?;
    let uploads = Arc::clone(&destination.uploads);
    let data_folder = db.folder().to_path_buf();
    let (into, room, around, names) = on_disk(move || {
        let into = destination.target(&typed)?;
        let room = room_at(&into.folder.deepest(), &data_folder).map_err(disk_error)?;
        let around = destination.uploads.around(&into, &names);
        Ok::<_, UploadError>((into, room, around, names))
    })
    .await?;

    let folder = into.folder.relative();
    let new_folders = into.folder.missing().to_vec();
    let checked = check_names(&*uploads, &into, &names);
    let accepted: Vec<String> = names
        .iter()
        .zip(&checked)
        .filter(|(_, checked)| checked.is_ok())
        .map(|(name, _)| name.clone())
        .collect();
    let mut fields = db
        .read(move |conn| uploads.previews(conn, &into, &around, &accepted))
        .await?
        .into_iter();
    let files = names
        .into_iter()
        .zip(checked)
        .map(|(name, checked)| match checked {
            Err(problem) => FilePreview::Refused {
                name,
                problem: problem.key(),
            },
            Ok(()) => FilePreview::Accepted {
                name,
                fields: fields.next().unwrap_or_default(),
            },
        })
        .collect();
    Ok(UploadPreview {
        folder,
        new_folders,
        room,
        files,
    })
}

/// The length an upload's request announces: 411 `length_required` without a `Content-Length`,
/// 400 `empty_file` for none, and `invalid_request` for a `Content-Encoding` but `identity` — the
/// bytes are stored as they arrive.
pub fn declared_length(headers: &HeaderMap) -> Result<u64, AppErrors> {
    if let Some(encoding) = headers.get(header::CONTENT_ENCODING) {
        let identity = encoding
            .to_str()
            .is_ok_and(|encoding| encoding.trim().eq_ignore_ascii_case("identity"));
        if !identity {
            return Err(AppErrors::InvalidRequest);
        }
    }
    let length = headers
        .get(header::CONTENT_LENGTH)
        .ok_or(UploadError::LengthRequired)?
        .to_str()
        .ok()
        .and_then(|length| length.trim().parse::<u64>().ok())
        .ok_or(AppErrors::InvalidRequest)?;
    if length == 0 {
        return Err(UploadError::EmptyFile.into());
    }
    Ok(length)
}

/// An upload: who sends it, where it goes — `path` inside the directory, `/` between its folders,
/// the last name the file's — and how many bytes it announced.
pub struct Upload {
    pub admin_id: i64,
    pub directory_id: i64,
    pub path: String,
    pub length: u64,
}

/// Stores the file `body` brings at `upload.path` inside its directory, making the folders missing
/// on the way, and hands it to the scans of changes where the server scans; answers the path it
/// took there, `/` between the names, the existing folders spelled as the disk spells them. Nothing
/// is ever overwritten, and a refused or broken upload leaves nothing behind.
pub async fn store<S, E>(
    db: Arc<Database>,
    readers: Readers,
    watch: FolderWatch,
    scans: ScanJobs,
    upload: Upload,
    body: S,
) -> Result<String, AppErrors>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
{
    let (typed, name) = match upload.path.rsplit_once('/') {
        Some((folder, name)) => (folder_names(folder)?, name.to_string()),
        None => (Vec::new(), upload.path.clone()),
    };
    let destination = directory(Arc::clone(&db), readers.clone(), upload.directory_id).await?;
    let scanned = destination.scanned;
    let data_folder = db.folder().to_path_buf();
    let length = upload.length;
    let (folder, made, mut reservation) = {
        let name = name.clone();
        on_disk(move || prepare(&destination, &typed, &name, length, &data_folder, &RESERVED))
            .await?
    };
    let _uploading = scanned.then(|| watch.uploading(folder.path()));
    let staging_name = format!("{STAGING_PREFIX}{}", Uuid::new_v4());
    let mut staging = Staging {
        db: Arc::clone(&db),
        path: folder.path().join(staging_name),
        file: None,
        made,
        pending: true,
    };
    let placed = receive_and_place(
        readers,
        &mut staging,
        &folder,
        &name,
        &upload,
        &mut reservation,
        body,
    )
    .await;
    let target = match placed {
        Ok(target) => target,
        Err(error) => {
            staging.give_up().await;
            return Err(error);
        }
    };

    let stored = if folder.is_root() {
        name
    } else {
        format!("{}/{name}", folder.relative())
    };
    info!(
        "the admin {} uploaded {stored:?} into the directory {}",
        upload.admin_id, upload.directory_id
    );
    if scanned && !watch.written(target.clone()) {
        scans.queue(ScanScope::folder(folder.path()), ScanTrigger::Watcher);
    }
    Ok(stored)
}

/// Readies an upload of `length` bytes named `name` into the folders `typed` of `destination`: its
/// folder found, the name checked against it, its room taken from `reserved`, and the missing
/// folders made — so a refused upload leaves nothing behind. Answers the folder, the folders made,
/// and the room taken.
fn prepare(
    destination: &Destination,
    typed: &[String],
    name: &str,
    length: u64,
    data_folder: &Path,
    reserved: &'static Reserved,
) -> Result<(Folder, Vec<PathBuf>, Reservation), AppErrors> {
    let into = destination.target(typed)?;
    let rules = destination.uploads.rules(&into);
    check_name(&*rules, &into.folder, &into.contents.taken, name)?;
    let folder = into.folder;
    let room = room_at(&folder.deepest(), data_folder).map_err(disk_error)?;
    let reservation = reserved.take(length, room)?;
    let made = make_folders(&folder)?;
    Ok((folder, made, reservation))
}

/// Makes the folders of `folder` that don't exist yet, one by one, and answers those it made; one
/// another upload made meanwhile is used. A failure removes what this call made.
fn make_folders(folder: &Folder) -> Result<Vec<PathBuf>, UploadError> {
    let mut made = Vec::new();
    let mut path = folder.deepest();
    for name in folder.missing() {
        path.push(name);
        if let Err(error) = fs::create_dir(&path) {
            let theirs = error.kind() == io::ErrorKind::AlreadyExists
                && fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_dir());
            if !theirs {
                remove_empty(&made);
                return Err(match error.kind() {
                    io::ErrorKind::AlreadyExists => UploadError::NotAFolder,
                    _ => disk_error(error),
                });
            }
        } else {
            made.push(path.clone());
        }
    }
    Ok(made)
}

/// Removes `folders`, the deepest first, as long as each is empty.
fn remove_empty(folders: &[PathBuf]) {
    for folder in folders.iter().rev() {
        if fs::remove_dir(folder).is_err() {
            break;
        }
    }
}

/// Notes the staging file, makes it, fills it with what `body` brings and places it in `folder`
/// as `name`, while the directory is still added; answers where it lies.
async fn receive_and_place<S, E>(
    readers: Readers,
    staging: &mut Staging,
    folder: &Folder,
    name: &str,
    upload: &Upload,
    reservation: &mut Reservation,
    mut body: S,
) -> Result<PathBuf, AppErrors>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
{
    let noted = staging.noted();
    let now = checked_unix_time(SystemTime::now()).unwrap_or_default();
    Arc::clone(&staging.db)
        .transact(move |conn| Ok(db_upload_staging::add(conn, &noted, now)?))
        .await?;
    let path = staging.path.clone();
    let file = on_disk(move || {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(disk_error)
    })
    .await?;
    staging.file = Some(file);

    let mut piece = Vec::with_capacity(PIECE_BYTES);
    let mut received: u64 = 0;
    let mut unsynced: u64 = 0;
    loop {
        let next = tokio::time::timeout(IDLE_LIMIT, body.next())
            .await
            .map_err(|_| UploadError::Incomplete)?;
        let Some(bytes) = next else {
            break;
        };
        let bytes = bytes.map_err(|_| UploadError::Incomplete)?;
        received += bytes.len() as u64;
        if received > upload.length {
            return Err(UploadError::Incomplete.into());
        }
        piece.extend_from_slice(&bytes);
        if piece.len() >= PIECE_BYTES {
            let written = piece.len() as u64;
            piece = staging.write(piece).await?;
            reservation.written(written);
            unsynced += written;
            if unsynced >= SYNC_BYTES {
                staging.sync().await?;
                unsynced = 0;
            }
        }
    }
    if received < upload.length {
        return Err(UploadError::Incomplete.into());
    }
    if !piece.is_empty() {
        staging.write(piece).await?;
    }
    staging.finish().await?;

    let destination = directory(Arc::clone(&staging.db), readers, upload.directory_id).await?;
    let (folder, name, path) = (folder.clone(), name.to_string(), staging.path.clone());
    let target = on_disk(move || place(&destination, folder, &name, &path)).await?;
    staging.pending = false;
    let noted = staging.noted();
    // A note left by a failure here names a file gone already: the next start forgets it.
    let _ = Arc::clone(&staging.db)
        .transact(move |conn| Ok(db_upload_staging::remove(conn, &noted)?))
        .await;
    Ok(target)
}

/// Places the finished staging file at `staging` as `name` in `folder` of `destination`, under the
/// folder's hold: its rules and the folded names read again, as other uploads may have placed files
/// meanwhile; the name claimed by an exclusive create, which no other writer can win as well; then
/// the staging file renamed over the claim. Answers where it lies.
fn place(
    destination: &Destination,
    folder: Folder,
    name: &str,
    staging: &Path,
) -> Result<PathBuf, AppErrors> {
    let path = folder.path();
    let target = path.join(name);
    {
        let _held = PLACING.hold(&path);
        let into = Target {
            directory_id: destination.directory_id,
            library_type: destination.library_type,
            contents: contents_of(&path)?,
            folder,
        };
        let rules = destination.uploads.rules(&into);
        check_name(&*rules, &into.folder, &into.contents.taken, name)?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .map_err(|error| match error.kind() {
                io::ErrorKind::AlreadyExists => UploadError::FileTaken,
                _ => disk_error(error),
            })?;
    }
    if let Err(error) = rename_over(staging, &target) {
        let _ = fs::remove_file(&target);
        return Err(disk_error(error).into());
    }
    Ok(target)
}

/// The bytes the uploads under way have still to write.
#[derive(Debug, Default)]
struct Reserved(AtomicU64);

/// The room every upload takes from: one fits only beside those under way, wherever they go.
static RESERVED: Reserved = Reserved(AtomicU64::new(0));

impl Reserved {
    /// Takes `length` bytes of `room` for an upload, beside what those under way still need: 507
    /// `insufficient_storage` when it doesn't fit.
    fn take(&'static self, length: u64, room: u64) -> Result<Reservation, UploadError> {
        self.0
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |reserved| {
                (length <= room.saturating_sub(reserved)).then_some(reserved + length)
            })
            .map(|_| Reservation {
                reserved: self,
                left: length,
            })
            .map_err(|_| UploadError::InsufficientStorage)
    }
}

/// An upload's room, given back as its bytes are written and the rest once it ends.
#[derive(Debug)]
struct Reservation {
    reserved: &'static Reserved,
    left: u64,
}

impl Reservation {
    /// Gives back the room of `bytes` written to the drive, which shows in its free space now.
    fn written(&mut self, bytes: u64) {
        let bytes = bytes.min(self.left);
        self.left -= bytes;
        self.reserved.0.fetch_sub(bytes, Ordering::SeqCst);
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.reserved.0.fetch_sub(self.left, Ordering::SeqCst);
    }
}

/// The folders, folded, that uploads are being placed into: one at a time each.
struct Placing {
    busy: Mutex<BTreeSet<String>>,
    freed: Condvar,
}

static PLACING: Placing = Placing {
    busy: Mutex::new(BTreeSet::new()),
    freed: Condvar::new(),
};

impl Placing {
    /// Waits until no upload is being placed into `folder` — spelled in any case, as a drive may
    /// ignore it — then holds it until the answer is dropped.
    fn hold(&'static self, folder: &Path) -> Held {
        let folder = match_key(&folder.to_string_lossy());
        let mut busy = lock(&self.busy);
        while busy.contains(&folder) {
            busy = self
                .freed
                .wait(busy)
                .unwrap_or_else(PoisonError::into_inner);
        }
        busy.insert(folder.clone());
        Held {
            placing: self,
            folder,
        }
    }
}

/// A folder held by [`Placing::hold`].
struct Held {
    placing: &'static Placing,
    folder: String,
}

impl Drop for Held {
    fn drop(&mut self) {
        lock(&self.placing.busy).remove(&self.folder);
        self.placing.freed.notify_all();
    }
}

/// An upload's staging file, noted in the database, and the folders its request made. Unless it
/// was placed, it is cleared away — the file, then its note, then those folders while empty —
/// at once on a refusal, or on the blocking pool once dropped by a client that left.
struct Staging {
    db: Arc<Database>,
    path: PathBuf,
    file: Option<File>,
    made: Vec<PathBuf>,
    /// Whether it is still to be placed or cleared away.
    pending: bool,
}

impl Staging {
    /// Its path as noted in the database.
    fn noted(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }

    /// Writes `piece` to the end of the file, and answers it emptied, to be filled again.
    async fn write(&mut self, mut piece: Vec<u8>) -> Result<Vec<u8>, AppErrors> {
        let Some(mut file) = self.file.take() else {
            return Err(UploadError::TaskFailed.into());
        };
        let (file, piece) = on_disk(move || {
            file.write_all(&piece).map_err(disk_error)?;
            piece.clear();
            Ok::<_, UploadError>((file, piece))
        })
        .await?;
        self.file = Some(file);
        Ok(piece)
    }

    /// Makes the bytes written so far durable, keeping the file open.
    async fn sync(&mut self) -> Result<(), AppErrors> {
        let Some(file) = self.file.take() else {
            return Err(UploadError::TaskFailed.into());
        };
        let file = on_disk(move || file.sync_data().map(|()| file).map_err(disk_error)).await?;
        self.file = Some(file);
        Ok(())
    }

    /// Makes the file's bytes durable, then closes it: an answer of 201 means on disk.
    async fn finish(&mut self) -> Result<(), AppErrors> {
        let Some(file) = self.file.take() else {
            return Err(UploadError::TaskFailed.into());
        };
        on_disk(move || file.sync_all().map_err(disk_error)).await
    }

    /// What [`abandon`] clears away, taken out, so that this clears nothing more.
    fn take(&mut self) -> (Arc<Database>, PathBuf, Option<File>, Vec<PathBuf>) {
        self.pending = false;
        (
            Arc::clone(&self.db),
            self.path.clone(),
            self.file.take(),
            mem::take(&mut self.made),
        )
    }

    /// Clears the upload away now, within `CALL_LIMIT`.
    async fn give_up(&mut self) {
        let (db, path, file, made) = self.take();
        let _ = within(CALL_LIMIT, move || abandon(&db, &path, file, &made)).await;
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.pending {
            return;
        }
        let (db, path, file, made) = self.take();
        let abandon = move || abandon(&db, &path, file, &made);
        // A client that leaves drops its request on an async thread, which must never block.
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => drop(runtime.spawn_blocking(abandon)),
            Err(_) => abandon(),
        }
    }
}

/// Deletes an upload's staging file at `path`, closing `file` first, then its note, then the
/// folders in `made` while empty. A file that can't be deleted keeps its note, so the next start
/// tries again.
fn abandon(db: &Database, path: &Path, file: Option<File>, made: &[PathBuf]) {
    drop(file);
    if let Err(error) = fs::remove_file(path) {
        if error.kind() != io::ErrorKind::NotFound {
            warn!("an upload's staging file {path:?} can't be deleted: {error}");
            return;
        }
    }
    let noted = path.to_string_lossy();
    let _ = db.setup_new_transaction(|conn| Ok(db_upload_staging::remove(conn, &noted)?));
    remove_empty(made);
}

/// Deletes the staging files of uploads that a stop or a crash cut off before `started`, each
/// within `CALL_LIMIT`, as its drive may be gone, and forgets each one gone; one that can't be
/// deleted is tried again at the next start.
pub async fn sweep_staging(db: Arc<Database>, started: i64) {
    let Ok(noted) = Arc::clone(&db)
        .read(move |conn| Ok(db_upload_staging::noted_before(conn, started)?))
        .await
    else {
        return;
    };
    let mut deleted = 0;
    for path in noted {
        let staged = Path::new(&path)
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with(STAGING_PREFIX));
        let gone = !staged || {
            let path = PathBuf::from(&path);
            let removed = within(CALL_LIMIT, move || match fs::remove_file(&path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    warn!("an upload's staging file {path:?} can't be deleted: {error}");
                    false
                }
                _ => true,
            });
            matches!(removed.await, Call::Returned(true))
        };
        if gone {
            deleted += 1;
            let _ = Arc::clone(&db)
                .transact(move |conn| Ok(db_upload_staging::remove(conn, &path)?))
                .await;
        }
    }
    if deleted > 0 {
        info!("cleared away {deleted} staging files of uploads cut off before the start");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        modules::{Module, ModuleId},
        test_support::{TempDatabase, TempDir},
    };

    /// Books' stand-in: it takes `.cbz` and `.jpg` files, never both in one folder.
    struct Stand;

    /// The extension a folder's files share, once it holds one.
    struct OneKind(Option<String>);

    fn extension_of(name: &str) -> Option<String> {
        let extension = Path::new(name).extension()?.to_str()?;
        Some(extension.to_ascii_lowercase())
    }

    impl Module for Stand {
        fn id(&self) -> ModuleId {
            ModuleId::Books
        }

        fn library_types(&self) -> &'static [LibraryType] {
            &[LibraryType::Books]
        }

        fn uploads(&self) -> Option<Arc<dyn Uploads>> {
            Some(Arc::new(Stand))
        }
    }

    impl Uploads for Stand {
        fn holds_any(&self, _conn: &Connection, _directory_id: i64) -> Result<bool, AppErrors> {
            Ok(false)
        }

        fn rules(&self, into: &Target) -> Box<dyn FolderRules> {
            let first = into.contents.files().first();
            Box::new(OneKind(first.and_then(|name| extension_of(name))))
        }

        fn previews(
            &self,
            _conn: &Connection,
            _into: &Target,
            _around: &[PathBuf],
            names: &[String],
        ) -> Result<Vec<Map<String, Value>>, AppErrors> {
            Ok(names
                .iter()
                .map(|name| Map::from_iter([("read".to_string(), Value::from(name.as_str()))]))
                .collect())
        }
    }

    impl FolderRules for OneKind {
        fn check(&self, name: &str) -> Result<(), AppErrors> {
            let extension = extension_of(name);
            let known = matches!(extension.as_deref(), Some("cbz" | "jpg"));
            if known && (self.0.is_none() || self.0 == extension) {
                Ok(())
            } else {
                Err(UploadError::UnsupportedFileType.into())
            }
        }

        fn arrived(&mut self, name: &str) {
            self.0 = extension_of(name);
        }
    }

    /// Books' stand-in alone, switched on.
    fn readers() -> Readers {
        Readers {
            modules: Modules::new(vec![Arc::new(Stand)]).unwrap(),
            ..Readers::default()
        }
    }

    #[test]
    fn a_folder_path_names_its_folders_and_an_existing_one_only_has_to_be_visible() {
        assert!(folder_names("").unwrap().is_empty(), "the directory's root");
        assert!(
            folder_names("/").unwrap().is_empty(),
            "the directory's root"
        );
        assert_eq!(
            folder_names("Berserk/Vol. 1.").unwrap(),
            ["Berserk", "Vol. 1."],
            "a folder made elsewhere, ending in a dot, can be chosen"
        );
        assert_eq!(
            folder_names("/Berserk//Vol 2/").unwrap(),
            ["Berserk", "Vol 2"]
        );
        for folder in [
            "..",
            "Berserk/../..",
            "./Berserk",
            ".hidden/Berserk",
            "Berserk/@eaDir",
        ] {
            assert!(
                matches!(folder_names(folder), Err(UploadError::InvalidFolderName)),
                "{folder}"
            );
        }
    }

    #[test]
    fn a_folder_path_goes_16_folders_deep_at_most() {
        let levels = |count: usize| vec!["a"; count].join("/");
        assert_eq!(folder_names(&levels(16)).unwrap().len(), 16);
        assert!(matches!(
            folder_names(&levels(17)),
            Err(UploadError::InvalidFolderName)
        ));
    }

    #[test]
    fn a_whole_path_takes_1023_bytes_with_the_staging_file_beside_it() {
        // A root of 100 bytes and folders of 868, `/` before each: 155 bytes left for `/` and name.
        let root = PathBuf::from(format!("/{}", "r".repeat(99)));
        let folders = vec![
            "f".repeat(255),
            "g".repeat(255),
            "h".repeat(255),
            "i".repeat(99),
        ];
        assert!(path_fits(&root, &folders[..3], &"n".repeat(154)));
        assert!(!path_fits(&root, &folders[..3], &"n".repeat(155)));
        assert!(
            path_fits(&root, &folders[..3], &"ä".repeat(77)),
            "154 bytes in two-byte letters"
        );
        assert!(!path_fits(&root, &folders[..3], &"ä".repeat(78)));

        // 968 bytes before the name: a short name fits only while the staging name does too.
        assert!(!path_fits(&root, &folders, "v01.cbz"));
        assert!(path_fits(&root, &folders[..3], "v01.cbz"));
        let shorter = vec![
            "f".repeat(255),
            "g".repeat(255),
            "h".repeat(255),
            "i".repeat(98),
        ];
        assert!(
            path_fits(&root, &shorter, "v01.cbz"),
            "967 bytes, `/` and the staging name: 1023"
        );
    }

    /// `entries` as `visible_entries` answers them: every one a folder but those named in `files`.
    fn entries(names: &[&str], files: &[&str]) -> Vec<(String, bool)> {
        names
            .iter()
            .map(|name| (name.to_string(), !files.contains(name)))
            .collect()
    }

    #[test]
    fn a_typed_name_finds_its_exact_entry_first_else_the_one_it_folds_to() {
        let found = |names: &[&str], typed| {
            matching(&entries(names, &["Berserk v01.cbz"]), typed)
                .map(|entry| entry.map(|(name, is_folder)| (name.clone(), *is_folder)))
        };

        assert_eq!(
            found(&["Berserk", "berserk"], "berserk").unwrap(),
            Some(("berserk".to_string(), true)),
            "on a drive that tells case apart"
        );
        assert_eq!(
            found(&["Berserk", "Dune"], "BERSERK").unwrap(),
            Some(("Berserk".to_string(), true))
        );
        assert_eq!(
            found(&["A\u{308}rger"], "Ärger").unwrap(),
            Some(("A\u{308}rger".to_string(), true)),
            "an accent stored apart, as older macOS disks store it"
        );
        assert_eq!(
            found(&["Berserk v01.cbz"], "berserk V01.CBZ").unwrap(),
            Some(("Berserk v01.cbz".to_string(), false))
        );
        assert_eq!(found(&["Berserk"], "Vagabond").unwrap(), None);
        assert!(matches!(
            found(&["Berserk", "berserk"], "BERSERK"),
            Err(UploadError::FolderAmbiguous)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn an_entry_a_typed_name_can_match_is_visible_and_utf_8() {
        use std::os::unix::ffi::OsStrExt;

        assert_eq!(
            visible_name(OsString::from("Berserk")),
            Some("Berserk".to_string())
        );
        for hidden in [".Trashes", "._Berserk", "@eaDir"] {
            assert_eq!(visible_name(OsString::from(hidden)), None, "{hidden}");
        }
        let not_utf_8 = OsStr::from_bytes(b"Berserk \xff").to_os_string();
        assert_eq!(visible_name(not_utf_8), None);
    }

    /// The directory at `dir`, stored as adding it stores it: canonical, in no library.
    fn add_directory(temp: &TempDatabase, dir: &Path) -> i64 {
        temp.db
            .insert(&Directory {
                path: fs::canonicalize(dir)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                library_id: None,
                scanned: true,
                created_at: SystemTime::now(),
            })
            .unwrap()
    }

    /// The directory at `dir`, stored as adding it unscanned stores it.
    fn add_unscanned(temp: &TempDatabase, dir: &Path) -> i64 {
        temp.db
            .insert(&Directory {
                path: fs::canonicalize(dir)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                library_id: None,
                scanned: false,
                created_at: SystemTime::now(),
            })
            .unwrap()
    }

    fn typed(folder: &str) -> Vec<String> {
        folder_names(folder).unwrap()
    }

    #[test]
    fn a_folder_is_found_as_the_disk_spells_it_and_the_rest_is_new() {
        let dir = TempDir::new();
        dir.write("Berserk v01.cbz", b"cbz");
        let root = fs::canonicalize(dir.path()).unwrap();
        // On Windows only the `\\?\` path canonicalize answers keeps a name's trailing dot.
        fs::create_dir_all(root.join("Berserk").join("Vol. 1.")).unwrap();
        fs::write(
            root.join("Berserk").join("Vol. 1.").join("001.jpg"),
            b"page",
        )
        .unwrap();
        // An accent stored apart, as a folder copied from an older macOS disk keeps it.
        fs::create_dir(root.join("A\u{308}rger")).unwrap();

        let folder = find_folder(&root, &typed("berserk/vol. 1./Extras/Covers"), true).unwrap();
        assert_eq!(folder.names(), ["Berserk", "Vol. 1.", "Extras", "Covers"]);
        assert!(!folder.exists());
        assert_eq!(folder.deepest(), root.join("Berserk").join("Vol. 1."));
        assert_eq!(
            folder.path(),
            root.join("Berserk/Vol. 1./Extras/Covers"),
            "an existing `Vol. 1.` is chosen, though a new folder couldn't be named so"
        );
        assert_eq!(folder.missing(), ["Extras", "Covers"]);
        assert_eq!(folder.relative(), "Berserk/Vol. 1./Extras/Covers");

        let accented = find_folder(&root, &typed("Ärger"), true).unwrap();
        assert_eq!(accented.names(), ["A\u{308}rger"]);
        assert!(accented.exists() && accented.missing().is_empty());
        assert_eq!(accented.relative(), "A\u{308}rger");

        let own = find_folder(&root, &[], true).unwrap();
        assert!(own.is_root() && own.exists() && own.missing().is_empty());
        assert_eq!(own.deepest(), root);
        assert_eq!(own.relative(), "");
        assert!(
            !dir.path().join("Berserk/Vol. 1./Extras").exists(),
            "finding makes nothing"
        );
    }

    #[test]
    fn a_new_folder_takes_the_rules_of_a_new_name() {
        let dir = TempDir::new();
        dir.write("Berserk/Berserk v01.cbz", b"cbz");
        dir.write("@eaDir/thumbnail.jpg", b"thumbnail");
        let root = fs::canonicalize(dir.path()).unwrap();

        for folder in ["Berserk/Vol 1.", "Berserk/CON", "Berserk/Vol 1 ", "@EADIR"] {
            assert!(
                matches!(
                    find_folder(&root, &typed(folder), true),
                    Err(UploadError::InvalidFolderName)
                ),
                "{folder}"
            );
        }
        assert!(
            matches!(
                locate(&root, &typed("@EADIR"), true),
                Ok(folder) if !folder.exists()
            ),
            "the hidden `@eaDir` is never found"
        );
    }

    #[test]
    fn a_file_on_the_way_is_not_a_folder() {
        let dir = TempDir::new();
        dir.write("Berserk/Berserk v01.cbz", b"cbz");
        let root = fs::canonicalize(dir.path()).unwrap();

        for folder in ["Berserk/Berserk v01.cbz", "Berserk/berserk V01.CBZ/Extras"] {
            assert!(
                matches!(
                    find_folder(&root, &typed(folder), true),
                    Err(UploadError::NotAFolder)
                ),
                "{folder}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_on_the_way_or_as_the_root_is_not_followed() {
        let dir = TempDir::new();
        let elsewhere = TempDir::new();
        dir.write("Library/Berserk/Berserk v01.cbz", b"cbz");
        let root = fs::canonicalize(dir.path().join("Library")).unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), root.join("Linked")).unwrap();
        std::os::unix::fs::symlink(&root, dir.path().join("Shortcut")).unwrap();

        assert!(matches!(
            find_folder(&root, &typed("Linked/Berserk"), true),
            Err(UploadError::NotAFolder)
        ));
        assert!(matches!(
            find_folder(&dir.path().join("Shortcut"), &[], true),
            Err(UploadError::DirectoryUnavailable)
        ));
    }

    #[test]
    fn a_missing_root_or_one_emptied_while_it_holds_books_is_unavailable() {
        let dir = TempDir::new();
        fs::create_dir_all(dir.path().join("Mount")).unwrap();
        let empty = fs::canonicalize(dir.path().join("Mount")).unwrap();

        assert!(matches!(
            find_folder(&dir.path().join("Unplugged"), &[], false),
            Err(UploadError::DirectoryUnavailable)
        ));
        assert!(
            matches!(
                find_folder(&empty, &typed("Berserk"), true),
                Err(UploadError::DirectoryUnavailable)
            ),
            "an unplugged drive's mount point, while the catalog holds its books"
        );
        assert_eq!(
            find_folder(&empty, &typed("Berserk"), false)
                .unwrap()
                .names(),
            ["Berserk"],
            "a new directory, empty from the start"
        );
    }

    #[test]
    fn the_folders_listed_are_the_visible_real_ones_in_natural_order() {
        let dir = TempDir::new();
        for name in [
            "Vol 10/001.jpg",
            "Vol 2/001.jpg",
            "vol 1/001.jpg",
            ".hidden/001.jpg",
            "@eaDir/thumbnail.jpg",
            "Berserk v01.cbz",
        ] {
            dir.write(name, b"file");
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.path().join("Vol 2"), dir.path().join("Linked")).unwrap();

        assert_eq!(
            subfolders(dir.path()).unwrap(),
            ["vol 1", "Vol 2", "Vol 10"]
        );
    }

    /// Each name's problem's key, or `Ok` for one that passes, going into `folder`, which holds
    /// `contents`.
    fn checked(
        uploads: &dyn Uploads,
        folder: Folder,
        contents: Contents,
        names: &[&str],
    ) -> Vec<Result<(), &'static str>> {
        let names: Vec<String> = names.iter().map(|name| name.to_string()).collect();
        let into = Target {
            directory_id: 1,
            library_type: None,
            folder,
            contents,
        };
        check_names(uploads, &into, &names)
            .into_iter()
            .map(|checked| checked.map_err(|error| error.key()))
            .collect()
    }

    /// A folder whose path leaves no room for the staging file's name: 6 bytes of root and 969 of
    /// folders.
    fn deep() -> Folder {
        let names = ["f", "g", "h", "i"].map(|name| name.repeat(255));
        Folder::at(
            "/books",
            &[&names[0], &names[1], &names[2], &names[3][..200]],
            0,
        )
    }

    #[test]
    fn a_name_is_refused_by_the_name_rules_its_module_its_length_or_a_file_of_that_name() {
        assert_eq!(
            checked(
                &Stand,
                Folder::at("/books", &["Berserk"], 1),
                Contents::of_files(&["Berserk v01.cbz"]),
                &[
                    "CON.cbr",
                    ".hidden.cbz",
                    "Berserk v02.cbr",
                    "001.jpg",
                    "berserk V01.CBZ",
                    "Berserk v02.cbz",
                ]
            ),
            [
                Err("invalid_file_name"),
                Err("invalid_file_name"),
                Err("unsupported_file_type"),
                Err("unsupported_file_type"),
                Err("file_taken"),
                Ok(()),
            ],
            "the name's own rules before the module's"
        );
        assert_eq!(
            checked(&Stand, deep(), Contents::default(), &["v01.cbz"]),
            [Err("path_too_long")]
        );
    }

    #[test]
    fn a_name_counts_against_the_ones_before_it_that_pass() {
        let new = |names: &[&str]| {
            let folder = Folder::at("/books", &["Vagabond"], 0);
            checked(&Stand, folder, Contents::default(), names)
        };

        assert_eq!(
            new(&["Vagabond v01.cbz", "VAGABOND V01.cbz", "001.jpg"]),
            [Ok(()), Err("file_taken"), Err("unsupported_file_type")]
        );
        assert_eq!(
            new(&["Vagabond v01.cbr", "CON.cbz", "001.jpg", "001.JPG"]),
            [
                Err("unsupported_file_type"),
                Err("invalid_file_name"),
                Ok(()),
                Err("file_taken"),
            ],
            "a refused name takes neither its name nor the folder"
        );
    }

    #[test]
    fn a_folder_holds_its_visible_real_files_while_every_entry_takes_its_name() {
        let dir = TempDir::new();
        for name in ["01.cbz", ".02.cbz", "._03.cbz", "04.cbz/001.jpg"] {
            dir.write(name, b"file");
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.path().join("01.cbz"), dir.path().join("05.cbz")).unwrap();

        let contents = contents_of(dir.path()).unwrap();

        assert_eq!(contents.files(), ["01.cbz"]);
        assert!(contents.taken.contains("04.cbz"));
        #[cfg(unix)]
        assert!(contents.taken.contains("05.cbz"));
    }

    #[test]
    fn a_media_file_is_one_by_its_extension_in_any_case() {
        let media = |name| {
            let root = Folder::at("/movies", &[], 0);
            checked(&MediaFiles, root, Contents::default(), &[name])
        };
        for name in [
            "Berserk (1997).mkv",
            "Berserk (1997).en.forced.SRT",
            "S01E01.m2ts",
            "Clip.WebM",
            "poster.JPG",
            "fanart.jpeg",
            "movie.nfo",
        ] {
            assert_eq!(media(name), [Ok(())], "{name}");
        }
        for (name, key) in [
            ("Berserk v01.cbz", "not_a_media_file"),
            ("Dune.epub", "not_a_media_file"),
            ("notes.txt", "not_a_media_file"),
            ("mkv", "not_a_media_file"),
            (".hidden.mkv", "invalid_file_name"),
            ("CON.mkv", "invalid_file_name"),
        ] {
            assert_eq!(media(name), [Err(key)], "{name}");
        }
    }

    #[test]
    fn where_the_server_does_not_scan_a_media_file_goes_anywhere_its_name_is_free() {
        assert_eq!(
            checked(
                &MediaFiles,
                Folder::at("/books", &[], 0),
                Contents::default(),
                &["Berserk (1997).mkv", "Berserk (1997).en.srt", "poster.jpg"]
            ),
            [Ok(()); 3],
            "in the root, where a scanned directory takes no image"
        );
        assert_eq!(
            checked(
                &MediaFiles,
                Folder::at("/books", &["Movies"], 1),
                Contents::of_files(&["Berserk v01.cbz", "001.jpg", "Other.mkv"]),
                &[
                    "Berserk.mkv",
                    "other.MKV",
                    "Berserk v02.cbz",
                    "002.jpg",
                    "BERSERK.mkv"
                ]
            ),
            [
                Ok(()),
                Err("file_taken"),
                Err("not_a_media_file"),
                Ok(()),
                Err("file_taken"),
            ],
            "beside book files and pages; a name taken on disk, or by one sent before"
        );
        assert_eq!(
            checked(&MediaFiles, deep(), Contents::default(), &["a.mkv"]),
            [Err("path_too_long")]
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_room_left_keeps_a_gigabyte_free_on_the_data_folder_s_drive() {
        let dir = TempDir::new();
        fs::create_dir_all(dir.path()).unwrap();
        let free = fs4::available_space(dir.path()).unwrap();
        // Other programs write meanwhile.
        let close = |room: u64, expected: u64| room.abs_diff(expected) < 64 * 1024 * 1024;

        assert!(same_drive(dir.path(), &std::env::temp_dir()));
        assert!(!same_drive(dir.path(), Path::new("/dev")));
        assert!(close(room_at(dir.path(), Path::new("/dev")).unwrap(), free));
        assert!(close(
            room_at(dir.path(), dir.path()).unwrap(),
            free.saturating_sub(DATA_RESERVE)
        ));
    }

    fn request(folder: &str, names: &[&str]) -> UploadPreviewRequest {
        UploadPreviewRequest {
            folder: folder.to_string(),
            names: names.iter().map(|name| name.to_string()).collect(),
        }
    }

    fn media(name: &str) -> FilePreview {
        FilePreview::Accepted {
            name: name.to_string(),
            fields: fields_of(&MediaPreview::named(name)),
        }
    }

    #[tokio::test]
    async fn a_problem_with_the_folder_answers_for_the_whole_preview() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        dir.write("Berserk/Berserk v01.cbz", b"cbz");
        let directory = add_directory(&temp, dir.path());
        let missing = add_directory(&temp, &dir.path().join("Berserk"));
        fs::remove_dir_all(dir.path().join("Berserk")).unwrap();
        dir.write("Berserk v01.cbz", b"cbz");
        let names = vec!["Berserk v02.cbz".to_string(); MAX_PREVIEW_NAMES + 1];

        for (directory, folder, names, key) in [
            (directory, "..", vec![], "invalid_folder_name"),
            (directory, "Vol 1.", vec![], "invalid_folder_name"),
            (directory, "Berserk v01.cbz/Extras", vec![], "not_a_folder"),
            (missing, "", vec![], "directory_unavailable"),
            (directory + 100, "", vec![], "not_found"),
            (directory, "", names, "invalid_request"),
        ] {
            let error = preview(
                Arc::clone(&temp.db),
                readers(),
                directory,
                UploadPreviewRequest {
                    folder: folder.to_string(),
                    names,
                },
            )
            .await
            .unwrap_err();
            assert_eq!(error.key(), key, "{folder}");
        }
    }

    #[tokio::test]
    async fn a_preview_where_the_server_does_not_scan_names_media_files_without_a_series() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        dir.write("Movies/Berserk (1997)/Berserk (1997).mkv", b"mkv");
        let directory = add_unscanned(&temp, dir.path());

        let shown = preview(
            Arc::clone(&temp.db),
            readers(),
            directory,
            request(
                "movies/Berserk (1997)/Extras",
                &[
                    "Trailer.mp4",
                    "Berserk v01.cbz",
                    "trailer.MP4",
                    "poster.jpg",
                ],
            ),
        )
        .await
        .unwrap();

        assert_eq!(shown.folder, "Movies/Berserk (1997)/Extras");
        assert_eq!(shown.new_folders, ["Extras"]);
        assert!(shown.room <= fs4::available_space(dir.path()).unwrap());
        assert_eq!(
            shown.files,
            [
                media("Trailer.mp4"),
                FilePreview::Refused {
                    name: "Berserk v01.cbz".to_string(),
                    problem: "not_a_media_file",
                },
                FilePreview::Refused {
                    name: "trailer.MP4".to_string(),
                    problem: "file_taken",
                },
                media("poster.jpg"),
            ]
        );
    }

    #[tokio::test]
    async fn a_directory_the_server_does_not_scan_takes_nothing_while_its_root_is_empty() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        fs::create_dir_all(dir.path().join("Mount")).unwrap();
        let directory = add_unscanned(&temp, &dir.path().join("Mount"));
        let video = || futures::stream::iter([Ok::<_, io::Error>(Bytes::from_static(b"video"))]);

        let refused = [
            folders_at(Arc::clone(&temp.db), readers(), directory, "")
                .await
                .unwrap_err(),
            preview(
                Arc::clone(&temp.db),
                readers(),
                directory,
                request("Movies", &["Berserk.mkv"]),
            )
            .await
            .unwrap_err(),
            store(
                Arc::clone(&temp.db),
                readers(),
                FolderWatch::off(),
                ScanJobs::without_worker(),
                upload_of(directory, "Movies/Berserk.mkv", 5),
                video(),
            )
            .await
            .unwrap_err(),
        ];

        for error in refused {
            assert_eq!(error.key(), "directory_unavailable");
        }
        assert!(!dir.path().join("Mount/Movies").exists(), "no folder made");
        dir.write("Mount/Movies/Other.mkv", b"mkv");
        assert_eq!(
            folders_at(Arc::clone(&temp.db), readers(), directory, "")
                .await
                .unwrap(),
            ["Movies"],
            "a drive plugged in"
        );
    }

    #[tokio::test]
    async fn the_folders_of_a_missing_folder_are_not_found() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        dir.write("Berserk/Vol 1/001.jpg", b"page");
        let directory = add_directory(&temp, dir.path());

        assert_eq!(
            folders_at(Arc::clone(&temp.db), readers(), directory, "berserk")
                .await
                .unwrap(),
            ["Vol 1"]
        );
        let missing = folders_at(Arc::clone(&temp.db), readers(), directory, "Berserk/CON")
            .await
            .unwrap_err();
        assert_eq!(missing.key(), "not_found", "missing, whatever its name");
    }

    #[test]
    fn an_upload_announces_its_length_in_plain_bytes() {
        let length = |pairs: &[(&'static str, &'static str)]| {
            let mut headers = HeaderMap::new();
            for (name, value) in pairs {
                headers.insert(*name, axum::http::HeaderValue::from_static(value));
            }
            declared_length(&headers)
        };

        assert_eq!(length(&[("content-length", "1048576")]).ok(), Some(1048576));
        assert_eq!(
            length(&[("content-length", "12"), ("content-encoding", "Identity")]).ok(),
            Some(12)
        );
        for (pairs, key) in [
            (vec![], "length_required"),
            (vec![("content-length", "0")], "empty_file"),
            (vec![("content-length", "-1")], "invalid_request"),
            (vec![("content-length", "twelve")], "invalid_request"),
            (
                vec![("content-length", "12"), ("content-encoding", "gzip")],
                "invalid_request",
            ),
        ] {
            assert_eq!(length(&pairs).unwrap_err().key(), key, "{pairs:?}");
        }
    }

    #[test]
    fn an_upload_takes_its_room_beside_those_under_way_and_gives_it_back() {
        let reserved: &'static Reserved = Box::leak(Box::default());
        let mut first = reserved.take(600, 1000).unwrap();

        assert!(
            matches!(
                reserved.take(500, 1000),
                Err(UploadError::InsufficientStorage)
            ),
            "400 bytes are left beside it"
        );
        let second = reserved.take(400, 1000).unwrap();
        first.written(250);
        assert_eq!(
            reserved.0.load(Ordering::SeqCst),
            750,
            "written bytes show in the drive's free space instead"
        );
        drop(second);
        drop(first);
        assert_eq!(reserved.0.load(Ordering::SeqCst), 0);
        assert!(reserved.take(1001, 1000).is_err());
        assert!(reserved.take(1000, 1000).is_ok());
    }

    #[test]
    fn an_upload_makes_the_missing_folders_and_removes_only_its_own_and_only_while_empty() {
        let dir = TempDir::new();
        dir.write("Berserk/Berserk v01.cbz", b"cbz");
        let root = fs::canonicalize(dir.path()).unwrap();

        let folder = find_folder(&root, &typed("berserk/Extras/Covers"), true).unwrap();
        fs::create_dir(root.join("Berserk/Extras")).unwrap();
        let made = make_folders(&folder).unwrap();
        assert_eq!(
            made,
            [root.join("Berserk/Extras/Covers")],
            "one another upload made meanwhile is used, not counted as made"
        );
        fs::write(root.join("Berserk/Extras/Covers/cover.jpg"), b"image").unwrap();
        remove_empty(&made);
        assert!(root.join("Berserk/Extras/Covers").is_dir(), "not empty");
        fs::remove_file(root.join("Berserk/Extras/Covers/cover.jpg")).unwrap();
        remove_empty(&made);
        assert!(!root.join("Berserk/Extras/Covers").exists());
        assert!(root.join("Berserk/Extras").is_dir());

        let blocked = find_folder(&root, &typed("Vagabond/Vol 1"), true).unwrap();
        fs::write(root.join("Vagabond"), b"a file, made meanwhile").unwrap();
        assert!(matches!(
            make_folders(&blocked),
            Err(UploadError::NotAFolder)
        ));
    }

    fn staged(folder: &Path, bytes: &[u8]) -> PathBuf {
        let path = folder.join(format!("{STAGING_PREFIX}{}", Uuid::new_v4()));
        fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn a_file_is_placed_under_its_own_name_never_over_another_and_by_the_rules_of_now() {
        let dir = TempDir::new();
        dir.write("Berserk/Berserk v01.cbz", b"old");
        let root = fs::canonicalize(dir.path()).unwrap();
        let destination = Destination {
            directory_id: 1,
            library_type: None,
            root: root.clone(),
            scanned: true,
            uploads: Arc::new(Stand),
            guarded: true,
        };
        let place = |name: &str, staging: &Path| {
            let folder = find_folder(&root, &typed("Berserk"), true).unwrap();
            place(&destination, folder, name, staging).map_err(|error| error.key())
        };

        let new = staged(&root.join("Berserk"), b"new");
        assert_eq!(
            place("Berserk v02.cbz", &new).unwrap(),
            root.join("Berserk/Berserk v02.cbz")
        );
        assert_eq!(
            fs::read(root.join("Berserk/Berserk v02.cbz")).unwrap(),
            b"new"
        );
        assert!(!new.exists());

        let again = staged(&root.join("Berserk"), b"again");
        assert_eq!(place("berserk V01.CBZ", &again), Err("file_taken"));
        assert_eq!(
            fs::read(root.join("Berserk/Berserk v01.cbz")).unwrap(),
            b"old"
        );
        assert_eq!(
            place("001.jpg", &again),
            Err("unsupported_file_type"),
            "the folder's rules are read again"
        );
        assert!(
            again.exists(),
            "a refused staging file is its upload's to clear away"
        );
    }

    #[test]
    fn a_folder_takes_one_upload_at_a_time_however_it_is_spelled() {
        let placing: &'static Placing = Box::leak(Box::new(Placing {
            busy: Mutex::new(BTreeSet::new()),
            freed: Condvar::new(),
        }));
        let held = placing.hold(Path::new("/books/Berserk"));
        let holding = |folder: &'static str| {
            let (placed, waiting) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _held = placing.hold(Path::new(folder));
                placed.send(()).unwrap();
            });
            waiting
        };

        let beside = holding("/books/Vagabond");
        let same = holding("/books/BERSERK");
        assert!(
            beside.recv_timeout(Duration::from_secs(10)).is_ok(),
            "another folder doesn't wait"
        );
        assert!(
            same.recv_timeout(Duration::from_millis(200)).is_err(),
            "the same folder waits"
        );
        drop(held);
        assert!(
            same.recv_timeout(Duration::from_secs(10)).is_ok(),
            "until the first is placed"
        );
    }

    fn upload_of(directory_id: i64, path: &str, length: usize) -> Upload {
        Upload {
            admin_id: 1,
            directory_id,
            path: path.to_string(),
            length: length as u64,
        }
    }

    fn notes(temp: &TempDatabase) -> Vec<String> {
        temp.db
            .read_now(|conn| Ok(db_upload_staging::noted_before(conn, i64::MAX)?))
            .unwrap()
    }

    fn staging_files(folder: &Path) -> Vec<String> {
        fs::read_dir(folder)
            .map(|entries| {
                entries
                    .flatten()
                    .filter_map(|entry| entry.file_name().into_string().ok())
                    .filter(|name| name.starts_with(STAGING_PREFIX))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Waits up to 10 s for `condition`: work handed to the blocking pool is awaited by no one.
    async fn eventually(condition: impl Fn() -> bool) -> bool {
        for _ in 0..1000 {
            if condition() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    #[tokio::test(start_paused = true)]
    async fn an_upload_whose_bytes_stop_arriving_ends_two_minutes_after_the_last_and_leaves_nothing(
    ) {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        dir.write("Berserk/Berserk v01.cbz", b"cbz");
        let directory = add_directory(&temp, dir.path());
        let (sender, body) = futures::channel::mpsc::unbounded::<Result<Bytes, io::Error>>();
        sender
            .unbounded_send(Ok(Bytes::from_static(b"the first bytes")))
            .unwrap();
        let started = tokio::time::Instant::now();
        let db = Arc::clone(&temp.db);
        let upload = tokio::spawn(async move {
            let upload = upload_of(directory, "berserk/New/Berserk v02.cbz", 1000);
            store(
                db,
                readers(),
                FolderWatch::off(),
                ScanJobs::without_worker(),
                upload,
                body,
            )
            .await
        });

        // A slow connection: every gap is under the limit, the whole upload over it.
        for _ in 0..2 {
            tokio::time::sleep(Duration::from_secs(100)).await;
            sender
                .unbounded_send(Ok(Bytes::from_static(b"more")))
                .unwrap();
        }
        let error = upload.await.unwrap().unwrap_err();

        assert_eq!(error.key(), "upload_incomplete");
        assert_eq!(
            started.elapsed().as_secs(),
            320,
            "two minutes after the last bytes"
        );
        assert!(
            !dir.path().join("Berserk/New").exists(),
            "the folder it made is gone"
        );
        assert!(notes(&temp).is_empty());
        drop(sender);
    }

    #[tokio::test]
    async fn an_upload_dropped_by_a_client_that_left_is_cleared_away_on_the_blocking_pool() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        dir.write("Berserk/Berserk v01.cbz", b"cbz");
        let directory = add_directory(&temp, dir.path());
        let (sender, body) = futures::channel::mpsc::unbounded::<Result<Bytes, io::Error>>();
        sender
            .unbounded_send(Ok(Bytes::from_static(b"the first bytes")))
            .unwrap();
        let db = Arc::clone(&temp.db);
        let watch = FolderWatch::off();
        let upload = {
            let watch = watch.clone();
            tokio::spawn(async move {
                let upload = upload_of(directory, "Berserk/New/Berserk v02.cbz", 1000);
                store(
                    db,
                    readers(),
                    watch,
                    ScanJobs::without_worker(),
                    upload,
                    body,
                )
                .await
            })
        };
        let new = fs::canonicalize(dir.path()).unwrap().join("Berserk/New");
        assert!(
            eventually(|| staging_files(&new).len() == 1).await,
            "under way"
        );
        assert_eq!(notes(&temp).len(), 1);
        assert!(
            watch.uploading_into(&new),
            "its folder waits for it to be scanned"
        );

        upload.abort();

        assert!(
            eventually(|| !new.exists()).await,
            "the staging file and the folder it made are gone"
        );
        assert!(notes(&temp).is_empty());
        assert!(!watch.uploading_into(&new));
        drop(sender);
    }

    #[tokio::test]
    async fn an_upload_synced_on_its_way_arrives_whole() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        dir.write("Berserk/Berserk v01.cbz", b"cbz");
        let directory = add_directory(&temp, dir.path());
        let pattern: Vec<u8> = (0..251).collect();
        let mut bytes = pattern.repeat(SYNC_BYTES as usize / pattern.len() + 20_000);
        bytes.truncate(SYNC_BYTES as usize + 3 * PIECE_BYTES + 5);
        let pieces: Vec<Result<Bytes, io::Error>> = bytes
            .chunks(200_000)
            .map(|piece| Ok(Bytes::copy_from_slice(piece)))
            .collect();

        let stored = store(
            Arc::clone(&temp.db),
            readers(),
            FolderWatch::off(),
            ScanJobs::without_worker(),
            upload_of(directory, "Berserk/Berserk v02.cbz", bytes.len()),
            futures::stream::iter(pieces),
        )
        .await
        .unwrap();

        assert_eq!(stored, "Berserk/Berserk v02.cbz");
        assert!(
            fs::read(dir.path().join("Berserk/Berserk v02.cbz")).unwrap() == bytes,
            "every byte, in order"
        );
        assert!(notes(&temp).is_empty());
    }

    #[tokio::test]
    async fn an_upload_where_the_server_does_not_scan_is_placed_and_handed_to_no_scan() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        dir.write("Movies/Other (2001)/Other (2001).mkv", b"mkv");
        let unscanned = add_unscanned(&temp, &dir.path().join("Movies"));
        dir.write("Books/Berserk/Berserk v01.cbz", b"cbz");
        let scanned = add_directory(&temp, &dir.path().join("Books"));
        let scans = ScanJobs::without_worker();
        let upload = |directory, path: &str, bytes: &'static [u8]| {
            store(
                Arc::clone(&temp.db),
                readers(),
                FolderWatch::off(),
                scans.clone(),
                upload_of(directory, path, bytes.len()),
                futures::stream::iter([Ok::<_, io::Error>(Bytes::from_static(bytes))]),
            )
        };

        let stored = upload(unscanned, "berserk (1997)/Berserk (1997).mkv", b"video")
            .await
            .unwrap();

        assert_eq!(stored, "berserk (1997)/Berserk (1997).mkv");
        assert_eq!(
            fs::read(dir.path().join("Movies/berserk (1997)/Berserk (1997).mkv")).unwrap(),
            b"video"
        );
        assert!(notes(&temp).is_empty());
        assert!(scans.status().pending.is_none(), "no scan to hand it to");
        upload(scanned, "Berserk/Berserk v02.cbz", b"cbz")
            .await
            .unwrap();
        assert!(
            scans.status().pending.is_some(),
            "a scanned directory's upload is scanned"
        );
    }

    #[tokio::test]
    async fn the_staging_files_of_uploads_cut_off_are_cleared_away_at_the_next_start() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        let left = dir.write(&format!("Berserk/{STAGING_PREFIX}left"), b"half");
        let running = dir.write(&format!("Berserk/{STAGING_PREFIX}running"), b"half");
        let book = dir.write("Berserk/Berserk v01.cbz", b"cbz");
        let gone = dir.path().join(format!("Berserk/{STAGING_PREFIX}gone"));
        temp.db
            .setup_new_transaction(|conn| {
                for (path, started) in [(&left, 100), (&gone, 100), (&book, 100), (&running, 200)] {
                    db_upload_staging::add(conn, &path.to_string_lossy(), started)?;
                }
                Ok(())
            })
            .unwrap();

        sweep_staging(Arc::clone(&temp.db), 200).await;

        assert!(!left.exists());
        assert!(
            running.exists(),
            "an upload under way since the start keeps its file"
        );
        assert!(book.exists(), "nothing but a staging file is ever deleted");
        assert_eq!(notes(&temp), [running.to_string_lossy()]);
    }
}
