//! What admins put into an added directory: the names a folder or a file may take, the kinds of
//! file the scan reads — or, in a directory it doesn't scan, the media files another server reads —
//! and how deep a folder and how long a path may be; an upload's folder, found on disk as the scan
//! reads folders; the folders a directory holds; what the scan will make of a file before it is
//! sent; and storing one — streamed into a staging file, placed without overwriting anything, and
//! handed to the scans of changes.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Write},
    mem,
    path::{Component, Path, PathBuf},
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
use tracing::{info, warn};
use uuid::Uuid;

use crate::{
    audio_tracks,
    book_errors::UploadError,
    book_models::{BookDatabaseColumns, BookFormat, BookMetadata, BookSeriesMetadata, ParsedName},
    book_module::LIBRARY_TYPES,
    book_pages::{self, natural_order},
    data_models::upload_model::{
        FileKind, FilePreview, PreviewSeries, UploadPreview, UploadPreviewRequest,
    },
    database_related_scripts::db_upload_staging,
    scanner::{
        comic_info,
        folder_scanner::{self, parsed_name_at, series_by_title},
    },
};
use bookserver_core::{
    data_models::scan_model::{ScanScope, ScanTrigger},
    database_related_scripts::db::checked_unix_time,
    db::Database,
    error_types::AppErrors,
    models::{Directory, LibraryMetadata, QuerySeparator},
    scanner::{
        folder_watch::{within, Call, FolderWatch, CALL_LIMIT},
        lock,
        scan::{self, match_key},
        scan_jobs::ScanJobs,
    },
};

/// The most bytes a name may take.
// What APFS, ext4 and NTFS all take: NTFS counts 255 UTF-16 units, which 255 bytes of UTF-8 never
// exceed.
pub const MAX_NAME_BYTES: usize = 255;

/// How many folders deep below a directory's root an upload may go.
// Each level is one more folder a request reads and matches; a library nests a few — a publisher,
// a series, a volume.
pub const MAX_DEPTH: usize = 16;

/// The most bytes a file's whole path may take: its directory's own path, the folders and its name.
// macOS opens no longer path — its limit of 1024 counts the zero byte that ends one — and the limit
// holds on every system, so a library can move to a Mac.
pub const MAX_PATH_BYTES: usize = 1023;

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

/// Which files a directory takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Takes {
    /// Those its scan reads, by the rules of book files and pages.
    Books,
    /// Media files for another server: the server doesn't scan it.
    Media,
}

/// What a file is to the scan, by its name.
#[derive(Debug)]
pub enum UploadKind {
    /// A PDF, EPUB, CBZ or M4B, which the scan stores as a book of its own.
    Book(BookFormat),
    /// A JPEG, PNG or WebP image, which makes the folder it lies in a book of pages.
    Page,
    /// A folder of pages' `ComicInfo.xml`, which the scan reads with the pages.
    ComicInfo,
    /// An audio file, which makes the folder it lies in — or the book a disc folder is part of —
    /// an audio book of tracks.
    Track,
    /// A `cover` or `folder` image beside tracks: their book's cover, never a page.
    Cover,
    /// A file of [`MEDIA_EXTENSIONS`] in a directory the server doesn't scan.
    Media,
}

impl UploadKind {
    /// How a preview names it.
    fn answered(&self) -> FileKind {
        match self {
            UploadKind::Book(_) => FileKind::Book,
            UploadKind::Page => FileKind::Page,
            UploadKind::ComicInfo => FileKind::ComicInfo,
            UploadKind::Track => FileKind::Track,
            UploadKind::Cover => FileKind::Cover,
            UploadKind::Media => FileKind::Media,
        }
    }

    /// Whether it makes an audio book, or is part of one.
    fn is_audio(&self) -> bool {
        match self {
            UploadKind::Book(format) => format.is_audio(),
            UploadKind::Track | UploadKind::Cover => true,
            UploadKind::Page | UploadKind::ComicInfo | UploadKind::Media => false,
        }
    }
}

/// What a file named `name` is to the scan, by the scanner's own lists, so an upload is only ever
/// what a scan catalogs: 400 `invalid_file_name` for a name a new file can't take,
/// `unsupported_file_type` for a file the scan doesn't read.
pub fn file_kind(name: &str) -> Result<UploadKind, UploadError> {
    if !is_valid_new_name(name) {
        return Err(UploadError::InvalidFileName);
    }
    if let Some(format) = folder_scanner::book_format(Path::new(name)) {
        Ok(UploadKind::Book(format))
    } else if audio_tracks::is_track(name) {
        Ok(UploadKind::Track)
    } else if book_pages::page_media_type(name).is_some() {
        Ok(UploadKind::Page)
    } else if name.eq_ignore_ascii_case(comic_info::FILE_NAME) {
        Ok(UploadKind::ComicInfo)
    } else {
        Err(UploadError::UnsupportedFileType)
    }
}

/// What a file named `name` is in a directory the server doesn't scan: a media file by its
/// extension, in any case; 400 `invalid_file_name` for a name a new file can't take,
/// `not_a_media_file` for any other file.
fn media_kind(name: &str) -> Result<UploadKind, UploadError> {
    if !is_valid_new_name(name) {
        return Err(UploadError::InvalidFileName);
    }
    let extension = Path::new(name).extension().and_then(OsStr::to_str);
    match extension {
        Some(extension)
            if MEDIA_EXTENSIONS
                .iter()
                .any(|media| media.eq_ignore_ascii_case(extension)) =>
        {
            Ok(UploadKind::Media)
        }
        _ => Err(UploadError::NotAMediaFile),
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

/// Whether `name` may name a folder the server makes or a file it stores: 1 to
/// [`MAX_NAME_BYTES`] bytes; not hidden — no leading `.`, not `@eaDir` in any case — so the scan
/// reads it; without `\ / : * ? " < > |` or a control or bidi character; ending in no space or
/// dot; and none of the device names Windows keeps. The rules hold on every system the server runs
/// on, so a library can move from any one to another.
pub fn is_valid_new_name(name: &str) -> bool {
    (1..=MAX_NAME_BYTES).contains(&name.len())
        && !scan::is_hidden(OsStr::new(name))
        // On a drive that ignores case, a new `@EADIR` would be the NAS's hidden `@eaDir`.
        && !name.eq_ignore_ascii_case("@eaDir")
        && !name.contains(is_forbidden)
        && !name.ends_with([' ', '.'])
        && !is_device_name(name)
}

/// Whether a file named `name` fits into `folders` — spelled as on disk, from the root down — of
/// the directory at `root` within [`MAX_PATH_BYTES`], as does the staging file it arrives in.
pub fn path_fits(root: &Path, folders: &[String], name: &str) -> bool {
    let folders: usize = folders.iter().map(|folder| folder.len() + 1).sum();
    root.as_os_str().len() + folders + 1 + name.len().max(STAGING_NAME_BYTES) <= MAX_PATH_BYTES
}

/// Whether `name` is one plain name on this system — no `.` or `..`, no drive, no path — and one
/// the scan reads, as it isn't hidden.
fn is_plain_visible(name: &str) -> bool {
    let mut components = Path::new(name).components();
    let plain = matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(only)), None) if only == name
    );
    plain && !scan::is_hidden(OsStr::new(name))
}

/// A character no new name may hold: one a system keeps for its paths — `\ / : * ? " < > |` — a
/// control character, or one that turns the direction text runs in, with which a name could pose
/// as another.
fn is_forbidden(c: char) -> bool {
    matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        || c.is_control()
        || matches!(
            c,
            '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        )
}

/// Whether `name` is a device name Windows keeps — `CON`, `PRN`, `AUX`, `NUL`, `CONIN$`,
/// `CONOUT$`, or `COM` or `LPT` with a digit or `¹`, `²` or `³` — in any case, whatever follows a
/// dot.
fn is_device_name(name: &str) -> bool {
    // Windows reads such a name up to its first dot, without the spaces before it: `nul .txt` is NUL.
    let device = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    match device.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" => true,
        _ => ["COM", "LPT"].into_iter().any(|port| {
            device.strip_prefix(port).is_some_and(|number| {
                matches!(
                    number,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        }),
    }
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

/// What a folder holds, as the rules for a file going into it read it.
#[derive(Debug, Default)]
pub struct Contents {
    /// Every entry's name, folded: a new file's name can't fold to one of them.
    taken: HashSet<String>,
    /// Whether a book file lies directly in it.
    books: bool,
    /// Whether a page image other than a `cover` or `folder` image lies directly in it.
    pages: bool,
    /// Whether a `cover` or `folder` image lies directly in it: a page, unless tracks lie beside it.
    covers: bool,
    /// Whether a track lies directly in it.
    tracks: bool,
}

impl Contents {
    /// Whether the scan reads it as a book of pages, once it lies below the root.
    fn holds_pages(&self) -> bool {
        self.pages || (self.covers && !self.tracks)
    }

    /// Notes a file named `name` of `kind` as arrived.
    fn add(&mut self, name: &str, kind: &UploadKind) {
        self.taken.insert(match_key(name));
        match kind {
            UploadKind::Book(_) => self.books = true,
            UploadKind::Page | UploadKind::Cover => self.add_image(name),
            UploadKind::Track => self.tracks = true,
            UploadKind::ComicInfo | UploadKind::Media => {}
        }
    }

    fn add_image(&mut self, name: &str) {
        if bookserver_audio::is_cover_image(name) {
            self.covers = true;
        } else {
            self.pages = true;
        }
    }
}

/// What `folder` holds, read as the walk reads it: a hidden entry or a symlink is neither a book,
/// a page nor a track, but every name is taken.
pub fn contents_of(folder: &Path) -> Result<Contents, UploadError> {
    let mut contents = Contents::default();
    for entry in fs::read_dir(folder).map_err(disk_error)?.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let is_file = entry.file_type().is_ok_and(|kind| kind.is_file());
        if is_file && !scan::is_hidden(OsStr::new(&name)) {
            contents.books |= folder_scanner::book_format(Path::new(&name)).is_some();
            contents.tracks |= audio_tracks::is_track(&name);
            if book_pages::page_media_type(&name).is_some() {
                contents.add_image(&name);
            }
        }
        contents.taken.insert(match_key(&name));
    }
    Ok(contents)
}

/// Each of `names` going into `folder` of a directory that `takes` them, the folder holding
/// `contents`: its kind, or why its upload would be refused. A name counts against the ones before
/// it that pass, as if they had arrived.
fn check_names(
    folder: &Folder,
    takes: Takes,
    mut contents: Contents,
    names: &[String],
) -> Vec<Result<UploadKind, UploadError>> {
    let mut checked: Vec<Result<UploadKind, UploadError>> = names
        .iter()
        .map(|name| {
            let kind = check_name(folder, takes, &contents, name)?;
            contents.add(name, &kind);
            Ok(kind)
        })
        .collect();
    // A cover image named before the tracks is theirs once all of them arrived.
    if contents.tracks {
        for (kind, name) in checked.iter_mut().zip(names) {
            if matches!(kind, Ok(UploadKind::Page)) && bookserver_audio::is_cover_image(name) {
                *kind = Ok(UploadKind::Cover);
            }
        }
    }
    checked
}

/// The kind of a file named `name` going into `folder` of a directory that `takes` it, the folder
/// holding `contents`, or why it can't go there: where the server scans, a folder holds book files,
/// a book's pages or its tracks, never two of them, and only a cover image beside tracks; anywhere,
/// a name is taken by any entry it folds to.
fn check_name(
    folder: &Folder,
    takes: Takes,
    contents: &Contents,
    name: &str,
) -> Result<UploadKind, UploadError> {
    let mut kind = match takes {
        Takes::Books => file_kind(name)?,
        Takes::Media => media_kind(name)?,
    };
    if !path_fits(&folder.root, &folder.names, name) {
        return Err(UploadError::PathTooLong);
    }
    match kind {
        // Images and tracks in the root make no book, so a book file may lie beside them there.
        UploadKind::Book(_) if folder.is_root() => {}
        UploadKind::Book(_) if contents.tracks => return Err(UploadError::FolderHoldsTracks),
        UploadKind::Book(_) if contents.holds_pages() => return Err(UploadError::FolderHoldsPages),
        UploadKind::Track if folder.is_root() => return Err(UploadError::TracksInRoot),
        UploadKind::Track if contents.books => return Err(UploadError::FolderHoldsBooks),
        UploadKind::Track if contents.pages => return Err(UploadError::FolderHoldsPages),
        UploadKind::Page | UploadKind::ComicInfo if folder.is_root() => {
            return Err(UploadError::PagesInRoot)
        }
        UploadKind::Page if contents.tracks && bookserver_audio::is_cover_image(name) => {
            kind = UploadKind::Cover;
        }
        UploadKind::Page | UploadKind::ComicInfo if contents.tracks => {
            return Err(UploadError::FolderHoldsTracks)
        }
        UploadKind::Page | UploadKind::ComicInfo if contents.books => {
            return Err(UploadError::FolderHoldsBooks)
        }
        _ => {}
    }
    if contents.taken.contains(&match_key(name)) {
        return Err(UploadError::FileTaken);
    }
    Ok(kind)
}

/// The title and numbers of the book a file named `name` of `kind` is part of once in `folder`:
/// a book file is a book of its own, a page or `ComicInfo.xml` part of its folder's, a track or a
/// cover its folder's — or, in a disc folder below another, that folder's. A media file is no book:
/// its title is its name.
fn book_of(folder: &Folder, name: &str, kind: &UploadKind) -> ParsedName {
    match kind {
        UploadKind::Book(format) => parsed_name_at(&folder.path().join(name), format),
        UploadKind::Page | UploadKind::ComicInfo => {
            parsed_name_at(&folder.path(), &BookFormat::ImageComic)
        }
        UploadKind::Track | UploadKind::Cover => {
            let path = folder.path();
            // Judged by the name alone: the book folder above may not exist yet.
            let on_disc = folder.names.len() > 1
                && folder
                    .names
                    .last()
                    .is_some_and(|name| bookserver_audio::is_disc_name(name));
            let book = match path.parent() {
                Some(parent) if on_disc => parent.to_path_buf(),
                _ => path,
            };
            parsed_name_at(&book, &BookFormat::AudioFolder)
        }
        UploadKind::Media => ParsedName {
            title: name.to_string(),
            volume_number: None,
            chapter_number: None,
            page_number: None,
        },
    }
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
async fn on_disk<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, UploadError> + Send + 'static,
) -> Result<T, AppErrors> {
    match within(CALL_LIMIT, work).await {
        Call::Returned(result) => Ok(result?),
        Call::TookTooLong => Err(UploadError::DirectoryUnavailable.into()),
        Call::Panicked => Err(UploadError::TaskFailed.into()),
    }
}

/// An added directory as an upload into it reads it.
struct Destination {
    root: PathBuf,
    takes: Takes,
    /// Whether an empty root counts as an unplugged drive's mount point: the catalog holds a book of
    /// the directory, or the server doesn't scan it, which leaves no books to tell by.
    guarded: bool,
}

/// The directory `directory_id` as an upload reads it: 404 `not_found` for no such directory, and
/// 409 `uploads_not_supported` for one whose library is of a type books doesn't read.
async fn directory(db: Arc<Database>, directory_id: i64) -> Result<Destination, AppErrors> {
    db.read(move |conn| {
        let directory = Database::get_entry_with_connection::<Directory>(conn, directory_id)?;
        if let Some(library_id) = directory.library_id {
            let library = Database::get_entry_with_connection::<LibraryMetadata>(conn, library_id)?;
            if !LIBRARY_TYPES.contains(&library.library_type) {
                return Err(UploadError::NotSupported.into());
            }
        }
        let guarded = !directory.scanned
            || Database::search_for_single_row_with_connection::<BookMetadata>(
                conn,
                &[BookDatabaseColumns::DirectoryId],
                &[&directory_id],
                QuerySeparator::And,
            )?
            .is_some();
        Ok(Destination {
            root: PathBuf::from(directory.path),
            takes: if directory.scanned {
                Takes::Books
            } else {
                Takes::Media
            },
            guarded,
        })
    })
    .await
}

/// The folders inside the directory `directory_id`'s folder at `path` that an upload can go into:
/// 404 `not_found` when that folder isn't there.
pub async fn folders_at(
    db: Arc<Database>,
    directory_id: i64,
    path: &str,
) -> Result<Vec<String>, AppErrors> {
    let names = folder_names(path)?;
    let destination = directory(db, directory_id).await?;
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
    directory_id: i64,
    request: UploadPreviewRequest,
) -> Result<UploadPreview, AppErrors> {
    if request.names.len() > MAX_PREVIEW_NAMES {
        return Err(AppErrors::InvalidRequest);
    }
    let typed = folder_names(&request.folder)?;
    let Destination {
        root,
        takes,
        guarded,
    } = directory(Arc::clone(&db), directory_id).await?;
    let data_folder = db.folder().to_path_buf();
    let (folder, contents, room) = on_disk(move || {
        let folder = find_folder(&root, &typed, guarded)?;
        let contents = if folder.exists() {
            contents_of(&folder.deepest())?
        } else {
            Contents::default()
        };
        let room = room_at(&folder.deepest(), &data_folder).map_err(disk_error)?;
        Ok((folder, contents, room))
    })
    .await?;

    let checked: Vec<Result<(FileKind, ParsedName, bool), UploadError>> =
        check_names(&folder, takes, contents, &request.names)
            .into_iter()
            .zip(&request.names)
            .map(|(checked, name)| {
                checked.map(|kind| {
                    (
                        kind.answered(),
                        book_of(&folder, name, &kind),
                        kind.is_audio(),
                    )
                })
            })
            .collect();
    let titles: HashSet<(String, bool)> = checked
        .iter()
        .flatten()
        .filter(|(kind, _, _)| *kind != FileKind::Media)
        .map(|(_, book, audio)| (book.title.clone(), *audio))
        .collect();
    let series = db
        .read(move |conn| {
            titles
                .into_iter()
                .map(|(title, audio)| {
                    let series = match series_by_title(conn, &title, audio, directory_id)? {
                        Some(id) => Some(PreviewSeries {
                            id,
                            name: Database::get_entry_with_connection::<BookSeriesMetadata>(
                                conn, id,
                            )?
                            .name,
                        }),
                        None => None,
                    };
                    Ok(((title, audio), series))
                })
                .collect::<Result<HashMap<_, _>, AppErrors>>()
        })
        .await?;

    let files = request
        .names
        .into_iter()
        .zip(checked)
        .map(|(name, checked)| match checked {
            Err(problem) => FilePreview::Refused {
                name,
                problem: problem.key(),
            },
            Ok((kind, book, audio)) => FilePreview::Accepted {
                name,
                kind,
                series: series.get(&(book.title.clone(), audio)).cloned().flatten(),
                title: book.title,
                volume: book.volume_number,
                chapter: book.chapter_number,
            },
        })
        .collect();
    Ok(UploadPreview {
        folder: folder.relative(),
        new_folders: folder.missing().to_vec(),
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
/// took there, `/` between the names, the existing folders spelled as the disk spells them. Nothing is ever overwritten,
/// and a refused or broken upload leaves nothing behind.
pub async fn store<S, E>(
    db: Arc<Database>,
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
    let destination = directory(Arc::clone(&db), upload.directory_id).await?;
    let scanned = destination.takes == Takes::Books;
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
        &db,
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
) -> Result<(Folder, Vec<PathBuf>, Reservation), UploadError> {
    let folder = find_folder(&destination.root, typed, destination.guarded)?;
    let contents = if folder.exists() {
        contents_of(&folder.deepest())?
    } else {
        Contents::default()
    };
    check_name(&folder, destination.takes, &contents, name)?;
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
    db: &Arc<Database>,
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
    Arc::clone(db)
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

    let takes = directory(Arc::clone(db), upload.directory_id).await?.takes;
    let (folder, name, path) = (folder.clone(), name.to_string(), staging.path.clone());
    let target = on_disk(move || place(&folder, takes, &name, &path)).await?;
    staging.pending = false;
    let noted = staging.noted();
    // A note left by a failure here names a file gone already: the next start forgets it.
    let _ = Arc::clone(db)
        .transact(move |conn| Ok(db_upload_staging::remove(conn, &noted)?))
        .await;
    Ok(target)
}

/// Places the finished staging file at `staging` as `name` in `folder` of a directory that `takes`
/// it, under the folder's hold:
/// its rules and the folded names read again, as other uploads may have placed files meanwhile;
/// the name claimed by an exclusive create, which no other writer can win as well; then the
/// staging file renamed over the claim. Answers where it lies.
fn place(
    folder: &Folder,
    takes: Takes,
    name: &str,
    staging: &Path,
) -> Result<PathBuf, UploadError> {
    let target = folder.path().join(name);
    {
        let _held = PLACING.hold(&folder.path());
        check_name(folder, takes, &contents_of(&folder.path())?, name)?;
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
        return Err(disk_error(error));
    }
    Ok(target)
}

/// Renames `from` over `to` — three tries on Windows, where a virus scanner may hold a new file
/// for a moment.
fn rename_over(from: &Path, to: &Path) -> io::Result<()> {
    let tries = if cfg!(windows) { 3 } else { 1 };
    let mut renamed = fs::rename(from, to);
    for _ in 1..tries {
        if renamed.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        renamed = fs::rename(from, to);
    }
    renamed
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
            Ok((file, piece))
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
    use std::time::SystemTime;

    use super::*;
    use crate::test_support::BookFiles;
    use bookserver_audio::test_support::{Silence, Tagging};
    use bookserver_core::{
        data_models::scan_model::ScanScope,
        scanner::{cover_image_retriever::Covers, heartbeat::Heartbeat},
        test_support::{TempDatabase, TempDir},
    };

    #[test]
    fn a_new_name_holds_no_character_a_system_keeps_nor_a_control_or_bidi_one() {
        let forbidden = [
            '\\', '/', ':', '*', '?', '"', '<', '>', '|', '\0', '\t', '\u{1F}', '\u{7F}', '\u{85}',
            '\u{061C}', '\u{200E}', '\u{200F}', '\u{202A}', '\u{202E}', '\u{2066}', '\u{2069}',
        ];
        for c in forbidden {
            assert!(!is_valid_new_name(&format!("Berserk{c}v01.cbz")), "{c:?}");
        }
        for name in [
            "Berserk v01.cbz",
            "Ärger",
            "ベルセルク 第1巻",
            "Vol. 1",
            " Berserk",
            "a.b.c",
            "@eaDir2",
            "Saga #12 (2014) [Digital].cbz",
            "Berserk – Deluxe & Co!",
        ] {
            assert!(is_valid_new_name(name), "{name}");
        }
    }

    #[test]
    fn a_new_name_is_not_hidden_and_ends_in_no_space_or_dot() {
        for name in [
            "",
            ".",
            "..",
            ".hidden",
            "._Berserk v01.cbz",
            "@eaDir",
            "@EADIR",
            "@eadir",
            "Vol. 1.",
            "Berserk ",
            "Berserk v01.cbz.",
        ] {
            assert!(!is_valid_new_name(name), "{name:?}");
        }
    }

    #[test]
    fn a_new_name_is_no_windows_device_in_any_case_and_with_any_extension() {
        for name in [
            "CON",
            "con",
            "Prn",
            "aux.cbz",
            "NUL.tar.gz",
            "nul .txt",
            "CONIN$",
            "conout$.log",
            "COM0",
            "com9.pdf",
            "LPT1",
            "lpt¹",
            "Lpt³.epub",
            "COM²",
        ] {
            assert!(!is_valid_new_name(name), "{name}");
        }
        for name in [
            "CONSOLE",
            "icon.png",
            "con-man.cbz",
            "COM10",
            "LPT",
            "comic.cbz",
            "Nullpunkt.pdf",
            "AUX2",
        ] {
            assert!(is_valid_new_name(name), "{name}");
        }
    }

    #[test]
    fn a_new_name_takes_up_to_255_bytes_however_many_letters_they_are() {
        // "ä" takes two bytes, "ベ" three.
        assert!(is_valid_new_name(&format!("{}a", "ä".repeat(127))));
        assert!(!is_valid_new_name(&"ä".repeat(128)));
        assert!(is_valid_new_name(&"ベ".repeat(85)));
        assert!(!is_valid_new_name(&"ベ".repeat(86)));
        assert!(is_valid_new_name(&"a".repeat(255)));
        assert!(!is_valid_new_name(&"a".repeat(256)));
    }

    #[test]
    fn a_file_is_a_book_a_page_or_comic_info_by_its_name_in_any_case() {
        assert!(matches!(
            file_kind("Berserk v01.CBZ"),
            Ok(UploadKind::Book(BookFormat::Cbz))
        ));
        assert!(matches!(
            file_kind("Dune.Epub"),
            Ok(UploadKind::Book(BookFormat::Epub))
        ));
        assert!(matches!(
            file_kind("Report.PDF"),
            Ok(UploadKind::Book(BookFormat::Pdf))
        ));
        assert!(matches!(
            file_kind("Hyperion v01.M4B"),
            Ok(UploadKind::Book(BookFormat::Audio))
        ));
        for name in ["001.jpg", "002.JPEG", "003.png", "004.WebP"] {
            assert!(matches!(file_kind(name), Ok(UploadKind::Page)), "{name}");
        }
        for name in ["ComicInfo.xml", "comicinfo.XML"] {
            assert!(
                matches!(file_kind(name), Ok(UploadKind::ComicInfo)),
                "{name}"
            );
        }
        for name in [
            "Track 01.flac",
            "02.MP3",
            "03.m4a",
            "04.opus",
            "05.ogg",
            "06.wav",
            "07.aiff",
        ] {
            assert!(matches!(file_kind(name), Ok(UploadKind::Track)), "{name}");
        }
    }

    #[test]
    fn a_file_the_scan_does_not_read_is_refused_and_a_bad_name_before_that() {
        for name in [
            "Berserk v01.cbr",
            "Berserk v01.cbz.part",
            "Track 01.wma",
            "Track 01.flac.part",
            "README",
            "cover.gif",
            "Info.xml",
            "notes.txt",
        ] {
            assert!(
                matches!(file_kind(name), Err(UploadError::UnsupportedFileType)),
                "{name}"
            );
        }
        for name in [
            "",
            ".Berserk v01.cbz",
            "Berserk v01.cbz.",
            "CON.cbz",
            "Berserk:v01.cbz",
            "notes.txt ",
        ] {
            assert!(
                matches!(file_kind(name), Err(UploadError::InvalidFileName)),
                "{name:?}"
            );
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

    /// A folder of the directory at `/books`: `names` from the root down, the first `existing` of
    /// them there.
    fn folder_at(names: &[&str], existing: usize) -> Folder {
        Folder {
            root: PathBuf::from("/books"),
            names: names.iter().map(|name| name.to_string()).collect(),
            existing,
        }
    }

    fn holding(names: &[&str], books: bool, pages: bool) -> Contents {
        Contents {
            taken: names.iter().map(|name| match_key(name)).collect(),
            books,
            pages,
            ..Contents::default()
        }
    }

    /// A folder holding the tracks `names`, and a cover image when `cover`.
    fn holding_tracks(names: &[&str], cover: bool) -> Contents {
        Contents {
            taken: names.iter().map(|name| match_key(name)).collect(),
            tracks: true,
            covers: cover,
            ..Contents::default()
        }
    }

    /// Each name's kind as a preview answers it, or its problem's key, where the server scans.
    fn checked(
        folder: &Folder,
        contents: Contents,
        names: &[&str],
    ) -> Vec<Result<FileKind, &'static str>> {
        checked_in(folder, Takes::Books, contents, names)
    }

    /// Each name's kind as a preview answers it, or its problem's key, in a directory that `takes`
    /// files.
    fn checked_in(
        folder: &Folder,
        takes: Takes,
        contents: Contents,
        names: &[&str],
    ) -> Vec<Result<FileKind, &'static str>> {
        let names: Vec<String> = names.iter().map(|name| name.to_string()).collect();
        check_names(folder, takes, contents, &names)
            .into_iter()
            .map(|checked| {
                checked
                    .map(|kind| kind.answered())
                    .map_err(|error| error.key())
            })
            .collect()
    }

    #[test]
    fn a_name_is_refused_by_the_rules_its_kind_its_length_or_its_folder() {
        let series = folder_at(&["Berserk"], 1);
        let books = || holding(&["Berserk v01.cbz"], true, false);
        // 6 bytes of root and 969 of folders: no room left for the staging file's name.
        let deep = Folder {
            root: PathBuf::from("/books"),
            names: vec![
                "f".repeat(255),
                "g".repeat(255),
                "h".repeat(255),
                "i".repeat(200),
            ],
            existing: 0,
        };

        assert_eq!(
            checked(
                &series,
                books(),
                &[
                    "CON.cbz",
                    "Berserk v02.cbr",
                    "berserk V01.CBZ",
                    "001.jpg",
                    "ComicInfo.xml"
                ]
            ),
            [
                Err("invalid_file_name"),
                Err("unsupported_file_type"),
                Err("file_taken"),
                Err("folder_holds_books"),
                Err("folder_holds_books"),
            ]
        );
        assert_eq!(
            checked(
                &folder_at(&[], 0),
                holding(&[], false, false),
                &["001.jpg", "ComicInfo.xml"]
            ),
            [Err("pages_in_root"), Err("pages_in_root")]
        );
        assert_eq!(
            checked(
                &folder_at(&["Dune", "v01"], 2),
                holding(&["001.jpg"], false, true),
                &["Dune v01.cbz", "002.jpg", "ComicInfo.xml"]
            ),
            [
                Err("folder_holds_pages"),
                Ok(FileKind::Page),
                Ok(FileKind::ComicInfo)
            ]
        );
        assert_eq!(
            checked(&deep, Contents::default(), &["v01.cbz"]),
            [Err("path_too_long")]
        );
    }

    #[test]
    fn a_track_goes_into_a_folder_of_its_own_beside_tracks_and_their_cover_alone() {
        let book = || folder_at(&["Dune v01"], 1);

        assert_eq!(
            checked(
                &folder_at(&[], 0),
                Contents::default(),
                &["01.flac", "Dune v01.m4b"]
            ),
            [Err("tracks_in_root"), Ok(FileKind::Book)],
            "an .m4b is a book of its own, anywhere"
        );
        assert_eq!(
            checked(
                &book(),
                holding(&["Dune v01.cbz"], true, false),
                &["01.flac"]
            ),
            [Err("folder_holds_books")]
        );
        assert_eq!(
            checked(&book(), holding(&["001.jpg"], false, true), &["01.flac"]),
            [Err("folder_holds_pages")]
        );
        assert_eq!(
            checked(
                &book(),
                holding_tracks(&["01.flac"], false),
                &[
                    "02.flac",
                    "cover.jpg",
                    "Folder.PNG",
                    "001.jpg",
                    "ComicInfo.xml",
                    "Dune v01.epub",
                    "Dune v01.m4b",
                    "01.FLAC"
                ]
            ),
            [
                Ok(FileKind::Track),
                Ok(FileKind::Cover),
                Ok(FileKind::Cover),
                Err("folder_holds_tracks"),
                Err("folder_holds_tracks"),
                Err("folder_holds_tracks"),
                Err("folder_holds_tracks"),
                Err("file_taken"),
            ]
        );
    }

    #[test]
    fn a_cover_image_without_tracks_is_a_page_and_with_them_their_cover() {
        let book = || folder_at(&["Dune v01"], 1);
        let covered = || Contents {
            covers: true,
            ..holding(&["cover.jpg"], false, false)
        };

        assert_eq!(
            checked(&book(), covered(), &["Dune v01.cbz", "01.flac"]),
            [Err("folder_holds_pages"), Ok(FileKind::Track)],
            "a cover alone makes a book of pages, which tracks may still join"
        );
        assert_eq!(
            checked(
                &book(),
                holding_tracks(&["01.flac"], true),
                &["Dune v01.cbz"]
            ),
            [Err("folder_holds_tracks")]
        );
        assert_eq!(
            checked(
                &folder_at(&[], 0),
                holding_tracks(&[], false),
                &["cover.jpg"]
            ),
            [Err("pages_in_root")],
            "tracks lying in the root make no book to cover"
        );
    }

    #[test]
    fn tracks_and_their_cover_pass_in_either_order_and_the_cover_is_theirs() {
        let new = || folder_at(&["Dune v01"], 0);
        let order = |names: &[&str]| checked(&new(), Contents::default(), names);

        assert_eq!(
            order(&["01.flac", "cover.jpg", "02.flac"]),
            [
                Ok(FileKind::Track),
                Ok(FileKind::Cover),
                Ok(FileKind::Track)
            ]
        );
        assert_eq!(
            order(&["cover.jpg", "01.flac"]),
            [Ok(FileKind::Cover), Ok(FileKind::Track)]
        );
        assert_eq!(
            order(&["cover.jpg", "001.jpg"]),
            [Ok(FileKind::Page), Ok(FileKind::Page)],
            "without tracks, a cover image is a page"
        );
        assert_eq!(
            order(&["01.flac", "001.jpg"]),
            [Ok(FileKind::Track), Err("folder_holds_tracks")]
        );
        assert_eq!(
            order(&["001.jpg", "01.flac"]),
            [Ok(FileKind::Page), Err("folder_holds_pages")]
        );
        assert_eq!(
            order(&["Dune v01.cbz", "01.flac"]),
            [Ok(FileKind::Book), Err("folder_holds_books")]
        );
        assert_eq!(
            order(&["01.flac", "Dune v01.cbz"]),
            [Ok(FileKind::Track), Err("folder_holds_tracks")]
        );
        assert_eq!(
            order(&["cover.jpg", "01.flac", "001.jpg"]),
            [
                Ok(FileKind::Cover),
                Ok(FileKind::Track),
                Err("folder_holds_tracks")
            ]
        );
    }

    #[test]
    fn a_folder_on_disk_holds_tracks_and_a_cover_as_the_walk_reads_them() {
        let dir = TempDir::new();
        dir.write("Dune/01.flac", b"track");
        dir.write("Dune/cover.jpg", b"cover");
        dir.write("Dune/.02.flac", b"hidden");
        dir.write("Hidden/._01.flac", b"hidden");
        dir.write("Hidden/cover.jpg", b"cover");
        let contents = |name: &str| contents_of(&dir.path().join(name)).unwrap();

        let dune = contents("Dune");
        assert!(dune.tracks && dune.covers && !dune.pages && !dune.books);
        assert!(!dune.holds_pages());
        let hidden = contents("Hidden");
        assert!(!hidden.tracks && hidden.covers);
        assert!(hidden.holds_pages(), "a lone cover image is a page");
        assert_eq!(
            checked(
                &folder_at(&["Dune"], 1),
                contents("Dune"),
                &["02.flac", "002.jpg"]
            ),
            [Ok(FileKind::Track), Err("folder_holds_tracks")]
        );
    }

    #[test]
    fn a_track_is_part_of_its_folders_book_or_on_a_disc_of_the_folder_above() {
        let track = |names: &[&str]| book_of(&folder_at(names, 0), "01.flac", &UploadKind::Track);

        let own = track(&["Audio", "Dune v02"]);
        assert_eq!((own.title.as_str(), own.volume_number), ("Dune", Some(2)));
        for disc in [
            &["Audio", "Dune v02", "CD1"][..],
            &["Audio", "Dune v02", "Disc 2"],
        ] {
            let on_disc = track(disc);
            assert_eq!(
                (on_disc.title.as_str(), on_disc.volume_number),
                ("Dune", Some(2)),
                "{disc:?}"
            );
        }
        let cover = book_of(
            &folder_at(&["Dune v02", "CD1"], 0),
            "cover.jpg",
            &UploadKind::Cover,
        );
        assert_eq!(
            (cover.title.as_str(), cover.volume_number),
            ("Dune", Some(2))
        );
        assert_eq!(
            track(&["CD1"]).title,
            parsed_name_at(Path::new("/books/CD1"), &BookFormat::AudioFolder).title,
            "a disc folder right in the root is a book of its own"
        );
    }

    #[test]
    fn a_book_may_lie_beside_loose_images_in_the_root() {
        assert_eq!(
            checked(
                &folder_at(&[], 0),
                holding(&["cover.jpg"], false, true),
                &["Berserk v01.cbz"]
            ),
            [Ok(FileKind::Book)]
        );
    }

    #[test]
    fn a_name_counts_against_the_ones_before_it_that_pass() {
        let new = || folder_at(&["Vagabond"], 0);

        assert_eq!(
            checked(
                &new(),
                Contents::default(),
                &["Vagabond v01.cbz", "VAGABOND V01.cbz", "Vagabond v02.cbz"]
            ),
            [Ok(FileKind::Book), Err("file_taken"), Ok(FileKind::Book)],
            "two names alike"
        );
        assert_eq!(
            checked(
                &new(),
                Contents::default(),
                &["Vagabond v01.cbz", "001.jpg"]
            ),
            [Ok(FileKind::Book), Err("folder_holds_books")]
        );
        assert_eq!(
            checked(
                &new(),
                Contents::default(),
                &["001.jpg", "Vagabond v01.cbz"]
            ),
            [Ok(FileKind::Page), Err("folder_holds_pages")]
        );
        assert_eq!(
            checked(
                &new(),
                Contents::default(),
                &["Vagabond v01.cbr", "CON.cbz", "001.jpg", "001.JPG"]
            ),
            [
                Err("unsupported_file_type"),
                Err("invalid_file_name"),
                Ok(FileKind::Page),
                Err("file_taken"),
            ],
            "a refused name takes neither its name nor the folder for books"
        );
    }

    #[test]
    fn a_media_file_is_one_by_its_extension_in_any_case() {
        for name in [
            "Berserk (1997).mkv",
            "Berserk (1997).en.forced.SRT",
            "S01E01.m2ts",
            "Clip.WebM",
            "poster.JPG",
            "fanart.jpeg",
            "movie.nfo",
        ] {
            assert!(matches!(media_kind(name), Ok(UploadKind::Media)), "{name}");
        }
        for (name, key) in [
            ("Berserk v01.cbz", "not_a_media_file"),
            ("Dune.epub", "not_a_media_file"),
            ("notes.txt", "not_a_media_file"),
            ("mkv", "not_a_media_file"),
            (".hidden.mkv", "invalid_file_name"),
            ("CON.mkv", "invalid_file_name"),
        ] {
            assert_eq!(media_kind(name).unwrap_err().key(), key, "{name}");
        }
    }

    #[test]
    fn where_the_server_does_not_scan_a_media_file_goes_anywhere_its_name_is_free() {
        let movies = folder_at(&["Movies"], 1);
        let beside = holding(&["Berserk v01.cbz", "001.jpg", "Other.mkv"], true, true);
        // 6 bytes of root and 969 of folders: no room left for the staging file's name.
        let deep = Folder {
            root: PathBuf::from("/books"),
            names: vec![
                "f".repeat(255),
                "g".repeat(255),
                "h".repeat(255),
                "i".repeat(200),
            ],
            existing: 0,
        };

        assert_eq!(
            checked_in(
                &folder_at(&[], 0),
                Takes::Media,
                Contents::default(),
                &["Berserk (1997).mkv", "Berserk (1997).en.srt", "poster.jpg"]
            ),
            [Ok(FileKind::Media); 3],
            "in the root, where a scanned directory takes no image"
        );
        assert_eq!(
            checked_in(
                &movies,
                Takes::Media,
                beside,
                &[
                    "Berserk.mkv",
                    "other.MKV",
                    "Berserk v02.cbz",
                    "002.jpg",
                    "BERSERK.mkv"
                ]
            ),
            [
                Ok(FileKind::Media),
                Err("file_taken"),
                Err("not_a_media_file"),
                Ok(FileKind::Media),
                Err("file_taken"),
            ],
            "beside book files and pages; a name taken on disk, or by one sent before"
        );
        assert_eq!(
            checked_in(&deep, Takes::Media, Contents::default(), &["a.mkv"]),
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

    /// Scans every directory, as the scan the watcher starts would.
    async fn scan_now(temp: &TempDatabase, covers: &TempDir) {
        let db = Arc::clone(&temp.db);
        let covers = Covers::unmade(covers.path().to_path_buf());
        // On the blocking pool, as the scan worker runs it: it waits for the covers' lock there.
        tokio::task::spawn_blocking(move || {
            crate::test_support::scan_with_books(
                &db,
                &covers,
                &ScanScope::All,
                &Heartbeat::default(),
                &mut |_| {},
            )
            .unwrap();
        })
        .await
        .unwrap();
    }

    fn request(folder: &str, names: &[&str]) -> UploadPreviewRequest {
        UploadPreviewRequest {
            folder: folder.to_string(),
            names: names.iter().map(|name| name.to_string()).collect(),
        }
    }

    fn series_named(temp: &TempDatabase, name: &str) -> PreviewSeries {
        temp.db
            .read_now(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT id, name FROM series WHERE name = ?1",
                        [name],
                        |row| {
                            Ok(PreviewSeries {
                                id: row.get(0)?,
                                name: row.get(1)?,
                            })
                        },
                    )
                    .unwrap())
            })
            .unwrap()
    }

    fn sql(temp: &TempDatabase, statement: &str) {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(statement, []).unwrap();
                Ok(())
            })
            .unwrap();
    }

    fn accepted(
        name: &str,
        kind: FileKind,
        title: &str,
        series: Option<PreviewSeries>,
        volume: Option<i64>,
    ) -> FilePreview {
        FilePreview::Accepted {
            name: name.to_string(),
            kind,
            title: title.to_string(),
            series,
            volume,
            chapter: None,
        }
    }

    /// Every path under `dir`, relative to it.
    fn everything_in(dir: &TempDir) -> Vec<PathBuf> {
        walkdir::WalkDir::new(dir.path())
            .sort_by_file_name()
            .into_iter()
            .map(|entry| {
                entry
                    .unwrap()
                    .path()
                    .strip_prefix(dir.path())
                    .unwrap()
                    .to_path_buf()
            })
            .collect()
    }

    #[tokio::test]
    async fn a_preview_names_the_series_each_book_joins_under_its_current_name() {
        let dir = TempDir::new();
        let other = TempDir::new();
        let covers = TempDir::new();
        let temp = TempDatabase::open();
        dir.write_cbz("Berserk/Berserk v01.cbz", &[("001.jpg", b"berserk")]);
        dir.write("Dune/v01/001.jpg", b"dune");
        other.write_cbz("Vagabond/Vagabond v01.cbz", &[("001.jpg", b"vagabond")]);
        let directory = add_directory(&temp, dir.path());
        add_directory(&temp, other.path());
        scan_now(&temp, &covers).await;
        let berserk = series_named(&temp, "Berserk");
        let dune = series_named(&temp, "Dune");
        sql(
            &temp,
            &format!(
                "UPDATE series SET name = 'Dune (Hardcover)' WHERE id = {}",
                dune.id
            ),
        );
        let before = everything_in(&dir);

        let answer = preview(
            Arc::clone(&temp.db),
            directory,
            request(
                "berserk",
                &["Berserk v02.cbz", "v03.cbz", "Vagabond v02.cbz"],
            ),
        )
        .await
        .unwrap();
        assert_eq!(
            answer.files,
            [
                accepted(
                    "Berserk v02.cbz",
                    FileKind::Book,
                    "Berserk",
                    Some(berserk.clone()),
                    Some(2)
                ),
                accepted(
                    "v03.cbz",
                    FileKind::Book,
                    "Berserk",
                    Some(berserk.clone()),
                    Some(3)
                ),
                accepted(
                    "Vagabond v02.cbz",
                    FileKind::Book,
                    "Vagabond",
                    None,
                    Some(2)
                ),
            ],
            "a typed `berserk` read as the disk spells it; another directory's series left alone"
        );
        assert_eq!(answer.folder, "Berserk");
        assert!(answer.new_folders.is_empty());

        let pages = preview(
            Arc::clone(&temp.db),
            directory,
            request("Dune/v02", &["001.jpg", "ComicInfo.xml"]),
        )
        .await
        .unwrap();
        let renamed = Some(PreviewSeries {
            id: dune.id,
            name: "Dune (Hardcover)".to_string(),
        });
        assert_eq!(
            pages.files,
            [
                accepted("001.jpg", FileKind::Page, "Dune", renamed.clone(), Some(2)),
                accepted(
                    "ComicInfo.xml",
                    FileKind::ComicInfo,
                    "Dune",
                    renamed,
                    Some(2)
                ),
            ],
            "pages answer as their folder's book"
        );
        assert_eq!(pages.folder, "Dune/v02");
        assert_eq!(pages.new_folders, ["v02"]);

        let fresh = preview(
            Arc::clone(&temp.db),
            directory,
            request("Vinland Saga", &["v01.cbz"]),
        )
        .await
        .unwrap();
        assert_eq!(
            fresh.files,
            [accepted(
                "v01.cbz",
                FileKind::Book,
                "Vinland Saga",
                None,
                Some(1)
            )],
            "a title from a new folder"
        );
        assert_eq!(fresh.folder, "Vinland Saga");
        assert_eq!(fresh.new_folders, ["Vinland Saga"]);
        assert!(fresh.room <= fs4::available_space(dir.path()).unwrap());
        assert_eq!(everything_in(&dir), before, "a preview writes nothing");
    }

    #[tokio::test]
    async fn a_preview_names_each_book_the_series_of_its_own_kind() {
        let dir = TempDir::new();
        let covers = TempDir::new();
        let temp = TempDatabase::open();
        dir.write_cbz("Dune/Dune v01.cbz", &[("001.jpg", b"read")]);
        dir.write("Dune/Dune v02/01.flac", b"heard");
        let directory = add_directory(&temp, dir.path());
        scan_now(&temp, &covers).await;
        sql(
            &temp,
            "UPDATE series SET name = 'Dune (Audio)' WHERE id = \
             (SELECT series FROM books WHERE format = 'audio_folder')",
        );
        let read = series_named(&temp, "Dune");
        let heard = series_named(&temp, "Dune (Audio)");

        let answer = preview(
            Arc::clone(&temp.db),
            directory,
            request("Dune", &["Dune v03.cbz", "Dune v03.m4b"]),
        )
        .await
        .unwrap();

        assert_eq!(
            answer.files,
            [
                accepted("Dune v03.cbz", FileKind::Book, "Dune", Some(read), Some(3)),
                accepted("Dune v03.m4b", FileKind::Book, "Dune", Some(heard), Some(3)),
            ]
        );
    }

    #[tokio::test]
    async fn a_preview_names_a_tracks_book_and_the_audio_series_it_joins() {
        let dir = TempDir::new();
        let covers = TempDir::new();
        let temp = TempDatabase::open();
        dir.write_cbz("Dune/Dune v01.cbz", &[("001.jpg", b"read")]);
        dir.write("Dune/Dune v01 Audio/Dune v01.m4b", b"heard");
        let directory = add_directory(&temp, dir.path());
        scan_now(&temp, &covers).await;
        sql(
            &temp,
            "UPDATE series SET name = 'Dune (Audio)' WHERE id = \
             (SELECT series FROM books WHERE format = 'audio')",
        );
        let heard = series_named(&temp, "Dune (Audio)");

        let answer = preview(
            Arc::clone(&temp.db),
            directory,
            request("Dune/Dune v02/CD1", &["01.flac", "cover.jpg", "002.jpg"]),
        )
        .await
        .unwrap();

        assert_eq!(answer.new_folders, ["Dune v02", "CD1"]);
        assert_eq!(
            answer.files,
            [
                accepted(
                    "01.flac",
                    FileKind::Track,
                    "Dune",
                    Some(heard.clone()),
                    Some(2)
                ),
                accepted("cover.jpg", FileKind::Cover, "Dune", Some(heard), Some(2)),
                FilePreview::Refused {
                    name: "002.jpg".to_string(),
                    problem: "folder_holds_tracks",
                },
            ]
        );
    }

    #[tokio::test]
    async fn a_preview_finds_the_series_a_merge_left_a_title_to() {
        let dir = TempDir::new();
        let covers = TempDir::new();
        let temp = TempDatabase::open();
        dir.write_cbz("Berserk/Berserk v01.cbz", &[("001.jpg", b"berserk")]);
        dir.write_cbz("Deluxe/Berserk Deluxe v01.cbz", &[("001.jpg", b"deluxe")]);
        let directory = add_directory(&temp, dir.path());
        scan_now(&temp, &covers).await;
        let merged = series_named(&temp, "Berserk");
        let kept = series_named(&temp, "Berserk Deluxe");
        // As a merge leaves them: the book moved, the key kept, the merged series gone.
        sql(
            &temp,
            &format!(
                "UPDATE books SET series = {} WHERE series = {}",
                kept.id, merged.id
            ),
        );
        sql(
            &temp,
            &format!(
                "INSERT INTO series_match_keys (series_id, match_key) VALUES ({}, 'berserk')",
                kept.id
            ),
        );
        sql(
            &temp,
            &format!("DELETE FROM series WHERE id = {}", merged.id),
        );

        let answer = preview(
            Arc::clone(&temp.db),
            directory,
            request("Berserk", &["Berserk v02.cbz"]),
        )
        .await
        .unwrap();

        assert_eq!(
            answer.files,
            [accepted(
                "Berserk v02.cbz",
                FileKind::Book,
                "Berserk",
                Some(kept),
                Some(2)
            )]
        );
    }

    /// The id and name of the series of the book stored at `file`.
    fn stored_series(temp: &TempDatabase, file: &Path) -> PreviewSeries {
        temp.db
            .read_now(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT series.id, series.name FROM books JOIN series ON series.id = books.series \
                         WHERE books.file_path = ?1",
                        [file.to_string_lossy()],
                        |row| {
                            Ok(PreviewSeries {
                                id: row.get(0)?,
                                name: row.get(1)?,
                            })
                        },
                    )
                    .unwrap())
            })
            .unwrap()
    }

    #[tokio::test]
    async fn the_series_a_preview_names_is_the_one_a_scan_of_the_file_stores() {
        let dir = TempDir::new();
        let covers = TempDir::new();
        let temp = TempDatabase::open();
        dir.write_cbz("Berserk/Berserk v01.cbz", &[("001.jpg", b"one")]);
        let directory = add_directory(&temp, dir.path());
        scan_now(&temp, &covers).await;

        let answer = preview(
            Arc::clone(&temp.db),
            directory,
            request("BERSERK", &["v02.cbz", "Vagabond v01.cbz"]),
        )
        .await
        .unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let joined = root.join("Berserk/v02.cbz");
        let started = root.join("Berserk/Vagabond v01.cbz");
        dir.write_cbz("Berserk/v02.cbz", &[("001.jpg", b"two")]);
        dir.write_cbz("Berserk/Vagabond v01.cbz", &[("001.jpg", b"three")]);
        scan_now(&temp, &covers).await;

        let FilePreview::Accepted {
            series: Some(series),
            ..
        } = &answer.files[0]
        else {
            panic!("expected the series it joins: {:?}", answer.files[0]);
        };
        assert_eq!(&stored_series(&temp, &joined), series);
        let FilePreview::Accepted {
            series: None,
            title,
            ..
        } = &answer.files[1]
        else {
            panic!("expected a new series: {:?}", answer.files[1]);
        };
        assert_eq!(&stored_series(&temp, &started).name, title);
    }

    /// The key the API answers `error` with, for the errors a preview or a folder list returns.
    fn key_of(error: AppErrors) -> &'static str {
        if let Some(error) = error.module::<UploadError>() {
            return error.key();
        }
        match error {
            AppErrors::Database(bookserver_core::error_types::DatabaseError::EntryNotFound) => {
                "not_found"
            }
            AppErrors::InvalidRequest => "invalid_request",
            other => panic!("unexpected: {other}"),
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
                directory,
                UploadPreviewRequest {
                    folder: folder.to_string(),
                    names,
                },
            )
            .await
            .unwrap_err();
            assert_eq!(key_of(error), key, "{folder}");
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
        assert_eq!(
            shown.files,
            [
                accepted("Trailer.mp4", FileKind::Media, "Trailer.mp4", None, None),
                FilePreview::Refused {
                    name: "Berserk v01.cbz".to_string(),
                    problem: "not_a_media_file",
                },
                FilePreview::Refused {
                    name: "trailer.MP4".to_string(),
                    problem: "file_taken",
                },
                accepted("poster.jpg", FileKind::Media, "poster.jpg", None, None),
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
            folders_at(Arc::clone(&temp.db), directory, "")
                .await
                .unwrap_err(),
            preview(
                Arc::clone(&temp.db),
                directory,
                request("Movies", &["Berserk.mkv"]),
            )
            .await
            .unwrap_err(),
            store(
                Arc::clone(&temp.db),
                FolderWatch::off(),
                ScanJobs::without_worker(),
                upload_of(directory, "Movies/Berserk.mkv", 5),
                video(),
            )
            .await
            .unwrap_err(),
        ];

        for error in refused {
            assert_eq!(key_of(error), "directory_unavailable");
        }
        assert!(!dir.path().join("Mount/Movies").exists(), "no folder made");
        dir.write("Mount/Movies/Other.mkv", b"mkv");
        assert_eq!(
            folders_at(Arc::clone(&temp.db), directory, "")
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
            folders_at(Arc::clone(&temp.db), directory, "berserk")
                .await
                .unwrap(),
            ["Vol 1"]
        );
        let missing = folders_at(Arc::clone(&temp.db), directory, "Berserk/CON")
            .await
            .unwrap_err();
        assert_eq!(key_of(missing), "not_found", "missing, whatever its name");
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
            assert_eq!(key_of(length(&pairs).unwrap_err()), key, "{pairs:?}");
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

    /// A finished staging file holding `bytes` in the folder at `folder`.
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
        let folder = find_folder(&root, &typed("Berserk"), true).unwrap();

        let new = staged(&root.join("Berserk"), b"new");
        assert_eq!(
            place(&folder, Takes::Books, "Berserk v02.cbz", &new).unwrap(),
            root.join("Berserk/Berserk v02.cbz")
        );
        assert_eq!(
            fs::read(root.join("Berserk/Berserk v02.cbz")).unwrap(),
            b"new"
        );
        assert!(!new.exists());

        let again = staged(&root.join("Berserk"), b"again");
        assert!(matches!(
            place(&folder, Takes::Books, "berserk V01.CBZ", &again),
            Err(UploadError::FileTaken)
        ));
        assert_eq!(
            fs::read(root.join("Berserk/Berserk v01.cbz")).unwrap(),
            b"old"
        );
        assert!(
            matches!(
                place(&folder, Takes::Books, "001.jpg", &again),
                Err(UploadError::FolderHoldsBooks)
            ),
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

        assert_eq!(key_of(error), "upload_incomplete");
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
                store(db, watch, ScanJobs::without_worker(), upload, body).await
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
    async fn a_track_uploaded_onto_a_disc_is_placed_and_its_book_scanned_as_one() {
        let dir = TempDir::new();
        let covers = TempDir::new();
        let temp = TempDatabase::open();
        dir.write_audio("Dune v01/CD1/01.flac", Silence::Flac, &Tagging::default());
        let scanned = add_directory(&temp, dir.path());
        let root = fs::canonicalize(dir.path()).unwrap();
        let scans = ScanJobs::without_worker();

        let stored = store(
            Arc::clone(&temp.db),
            FolderWatch::off(),
            scans.clone(),
            upload_of(scanned, "dune v01/CD2/01.flac", Silence::Flac.bytes().len()),
            futures::stream::iter([Ok::<_, io::Error>(Bytes::from_static(
                Silence::Flac.bytes(),
            ))]),
        )
        .await
        .unwrap();

        assert_eq!(stored, "Dune v01/CD2/01.flac");
        let pending = scans.status().pending.expect("a scan waits");
        assert_eq!(pending.scope, ScanScope::folder(root.join("Dune v01/CD2")));
        let db = Arc::clone(&temp.db);
        let covers = Covers::unmade(covers.path().to_path_buf());
        let report = tokio::task::spawn_blocking(move || {
            crate::test_support::scan_with_books(
                &db,
                &covers,
                &pending.scope,
                &Heartbeat::default(),
                &mut |_| {},
            )
            .unwrap()
        })
        .await
        .unwrap();
        assert_eq!((report.added, report.failures.len()), (1, 0));
        let stored_paths: Vec<String> = temp
            .db
            .read_now(|conn| {
                let mut stmt = conn.prepare("SELECT file_path FROM books").unwrap();
                let paths = stmt
                    .query_map([], |row| row.get(0))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap();
                Ok(paths)
            })
            .unwrap();
        assert_eq!(
            stored_paths,
            [root.join("Dune v01").to_string_lossy().into_owned()],
            "the scan of the disc stored its book"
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
