//! What admins put into an added directory: the names a folder or a file may take, the kinds of
//! file the scan reads, and how deep a folder and how long a path may be; an upload's folder,
//! found on disk as the scan reads folders; the folders a directory holds; and what the scan will
//! make of a file before it is sent.

use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs, io,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use tracing::warn;

use crate::{
    book_pages::{self, natural_order},
    data_models::upload_model::{
        FileKind, FilePreview, PreviewSeries, UploadPreview, UploadPreviewRequest,
    },
    db::Database,
    error_types::{AppErrors, UploadError},
    models::{
        BookDatabaseColumns, BookFormat, BookMetadata, BookSeriesMetadata, Directory, ParsedName,
        QuerySeparator,
    },
    scanner::{
        comic_info,
        folder_scanner::{self, match_key, parsed_name_at, series_by_title},
        folder_watch::{within, Call, CALL_LIMIT},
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

/// What a file is to the scan, by its name.
#[derive(Debug)]
pub enum UploadKind {
    /// A PDF, EPUB or CBZ, which the scan stores as a book of its own.
    Book(BookFormat),
    /// A JPEG, PNG or WebP image, which makes the folder it lies in a book of pages.
    Page,
    /// A folder of pages' `ComicInfo.xml`, which the scan reads with the pages.
    ComicInfo,
}

impl UploadKind {
    /// How a preview names it.
    fn answered(&self) -> FileKind {
        match self {
            UploadKind::Book(_) => FileKind::Book,
            UploadKind::Page => FileKind::Page,
            UploadKind::ComicInfo => FileKind::ComicInfo,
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
    } else if book_pages::page_media_type(name).is_some() {
        Ok(UploadKind::Page)
    } else if name.eq_ignore_ascii_case(comic_info::FILE_NAME) {
        Ok(UploadKind::ComicInfo)
    } else {
        Err(UploadError::UnsupportedFileType)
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
        && !folder_scanner::is_hidden(OsStr::new(name))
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
    plain && !folder_scanner::is_hidden(OsStr::new(name))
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
#[derive(Debug)]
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
}

fn joined(root: &Path, names: &[String]) -> PathBuf {
    names
        .iter()
        .fold(root.to_path_buf(), |path, name| path.join(name))
}

/// Finds `names` — as [`folder_names`] answers them — inside the directory at `root`, as
/// [`locate`] does, and checks that each missing one may name a new folder: 400
/// `invalid_folder_name` if not.
pub fn find_folder(
    root: &Path,
    names: &[String],
    holds_books: bool,
) -> Result<Folder, UploadError> {
    let folder = locate(root, names, holds_books)?;
    if !folder.names[folder.existing..]
        .iter()
        .all(|name| is_valid_new_name(name))
    {
        return Err(UploadError::InvalidFolderName);
    }
    Ok(folder)
}

/// Finds `names` inside the directory at `root` as the scan reads folders: each the entry of that
/// exact name, else the one whose [`match_key`] is the name's — never a hidden entry or a symlink.
/// A name that isn't there, and every name after it, is missing. 503 `directory_unavailable` when
/// the root is no folder, or is empty while `holds_books` — the catalog holds a book of the
/// directory — as an unplugged drive's mount point is; 409 `not_a_folder` for a name that is a
/// file, `folder_ambiguous` for one several entries fold to.
fn locate(root: &Path, names: &[String], holds_books: bool) -> Result<Folder, UploadError> {
    let metadata = fs::symlink_metadata(root).map_err(|_| UploadError::DirectoryUnavailable)?;
    // A write into an unplugged drive's mount point would land on the disk beneath it.
    if !metadata.is_dir() || (holds_books && !folder_scanner::holds_anything(root)) {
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
    if folder_scanner::is_hidden(&name) {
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

/// A failed call into a folder on an upload's path: no permission is the server account's; a
/// folder gone meanwhile is missing; anything else — a share that broke off, a failing drive —
/// leaves the directory unavailable.
fn disk_error(error: io::Error) -> UploadError {
    match error.kind() {
        io::ErrorKind::PermissionDenied => UploadError::FolderNotWritable,
        io::ErrorKind::NotFound => UploadError::FolderNotFound,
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
    /// Whether a page image lies directly in it.
    pages: bool,
}

/// What `folder` holds, read as the walk reads it: a hidden entry or a symlink is neither a book
/// nor a page, but every name is taken.
pub fn contents_of(folder: &Path) -> Result<Contents, UploadError> {
    let mut contents = Contents::default();
    for entry in fs::read_dir(folder).map_err(disk_error)?.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let is_file = entry.file_type().is_ok_and(|kind| kind.is_file());
        if is_file && !folder_scanner::is_hidden(OsStr::new(&name)) {
            contents.books |= folder_scanner::book_format(Path::new(&name)).is_some();
            contents.pages |= book_pages::page_media_type(&name).is_some();
        }
        contents.taken.insert(match_key(&name));
    }
    Ok(contents)
}

/// Each of `names` going into `folder`, which holds `contents`: its kind, or why its upload would
/// be refused. A name counts against the ones before it that pass, as if they had arrived.
fn check_names(
    folder: &Folder,
    mut contents: Contents,
    names: &[String],
) -> Vec<Result<UploadKind, UploadError>> {
    names
        .iter()
        .map(|name| {
            let kind = check_name(folder, &contents, name)?;
            contents.taken.insert(match_key(name));
            match kind {
                UploadKind::Book(_) => contents.books = true,
                UploadKind::Page => contents.pages = true,
                UploadKind::ComicInfo => {}
            }
            Ok(kind)
        })
        .collect()
}

/// The kind of a file named `name` going into `folder`, which holds `contents`, or why it can't go
/// there: a folder holds book files or a book's pages, never both, and a name is taken by any entry
/// it folds to.
fn check_name(folder: &Folder, contents: &Contents, name: &str) -> Result<UploadKind, UploadError> {
    let kind = file_kind(name)?;
    if !path_fits(&folder.root, &folder.names, name) {
        return Err(UploadError::PathTooLong);
    }
    match kind {
        // Images in the root make no book, so a book file may lie beside them there.
        UploadKind::Book(_) if contents.pages && !folder.is_root() => {
            return Err(UploadError::FolderHoldsPages)
        }
        UploadKind::Page | UploadKind::ComicInfo if folder.is_root() => {
            return Err(UploadError::PagesInRoot)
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
/// a book file is a book of its own, a page or `ComicInfo.xml` part of its folder's.
fn book_of(folder: &Folder, name: &str, kind: &UploadKind) -> ParsedName {
    match kind {
        UploadKind::Book(format) => parsed_name_at(&folder.path().join(name), format),
        UploadKind::Page | UploadKind::ComicInfo => {
            parsed_name_at(&folder.path(), &BookFormat::ImageComic)
        }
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

/// The folder of the directory `directory_id` — 404 `not_found` for no such directory — and
/// whether the catalog holds a book of it.
async fn directory(db: Arc<Database>, directory_id: i64) -> Result<(PathBuf, bool), AppErrors> {
    db.read(move |conn| {
        let directory = Database::get_entry_with_connection::<Directory>(conn, directory_id)?;
        let book = Database::search_for_single_row_with_connection::<BookMetadata>(
            conn,
            &[BookDatabaseColumns::DirectoryId],
            &[&directory_id],
            QuerySeparator::And,
        )?;
        Ok((PathBuf::from(directory.path), book.is_some()))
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
    let (root, holds_books) = directory(db, directory_id).await?;
    on_disk(move || {
        let folder = locate(&root, &names, holds_books)?;
        if !folder.exists() {
            return Err(UploadError::FolderNotFound);
        }
        subfolders(&folder.deepest())
    })
    .await
}

/// What the scan will make of each of `request.names` once uploaded into `request.folder` of the
/// directory `directory_id` — or why its upload would be refused — and the room uploads there
/// have. A problem with the folder itself answers for the request; nothing is written.
pub async fn preview(
    db: Arc<Database>,
    directory_id: i64,
    request: UploadPreviewRequest,
) -> Result<UploadPreview, AppErrors> {
    if request.names.len() > MAX_PREVIEW_NAMES {
        return Err(AppErrors::InvalidRequest);
    }
    let typed = folder_names(&request.folder)?;
    let (root, holds_books) = directory(Arc::clone(&db), directory_id).await?;
    let data_folder = db.folder().to_path_buf();
    let (folder, contents, room) = on_disk(move || {
        let folder = find_folder(&root, &typed, holds_books)?;
        let contents = if folder.exists() {
            contents_of(&folder.deepest())?
        } else {
            Contents::default()
        };
        let room = room_at(&folder.deepest(), &data_folder).map_err(disk_error)?;
        Ok((folder, contents, room))
    })
    .await?;

    let checked: Vec<Result<(FileKind, ParsedName), UploadError>> =
        check_names(&folder, contents, &request.names)
            .into_iter()
            .zip(&request.names)
            .map(|(checked, name)| {
                checked.map(|kind| (kind.answered(), book_of(&folder, name, &kind)))
            })
            .collect();
    let titles: HashSet<String> = checked
        .iter()
        .flatten()
        .map(|(_, book)| book.title.clone())
        .collect();
    let series = db
        .read(move |conn| {
            titles
                .into_iter()
                .map(|title| {
                    let series = match series_by_title(conn, &title, directory_id)? {
                        Some(id) => Some(PreviewSeries {
                            id,
                            name: Database::get_entry_with_connection::<BookSeriesMetadata>(
                                conn, id,
                            )?
                            .name,
                        }),
                        None => None,
                    };
                    Ok((title, series))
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
            Ok((kind, book)) => FilePreview::Accepted {
                name,
                kind,
                series: series.get(&book.title).cloned().flatten(),
                title: book.title,
                volume: book.volume_number,
                chapter: book.chapter_number,
            },
        })
        .collect();
    Ok(UploadPreview { room, files })
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::*;
    use crate::{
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
        for name in ["001.jpg", "002.JPEG", "003.png", "004.WebP"] {
            assert!(matches!(file_kind(name), Ok(UploadKind::Page)), "{name}");
        }
        for name in ["ComicInfo.xml", "comicinfo.XML"] {
            assert!(
                matches!(file_kind(name), Ok(UploadKind::ComicInfo)),
                "{name}"
            );
        }
    }

    #[test]
    fn a_file_the_scan_does_not_read_is_refused_and_a_bad_name_before_that() {
        for name in [
            "Berserk v01.cbr",
            "Berserk v01.cbz.part",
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
        dir.write("Berserk/Vol. 1./001.jpg", b"page");
        dir.write("Berserk v01.cbz", b"cbz");
        // An accent stored apart, as a folder copied from an older macOS disk keeps it.
        fs::create_dir(dir.path().join("A\u{308}rger")).unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();

        let folder = find_folder(&root, &typed("berserk/vol. 1./Extras/Covers"), true).unwrap();
        assert_eq!(folder.names(), ["Berserk", "Vol. 1.", "Extras", "Covers"]);
        assert!(!folder.exists());
        assert_eq!(folder.deepest(), root.join("Berserk").join("Vol. 1."));
        assert_eq!(
            folder.path(),
            root.join("Berserk/Vol. 1./Extras/Covers"),
            "an existing `Vol. 1.` is chosen, though a new folder couldn't be named so"
        );

        let accented = find_folder(&root, &typed("Ärger"), true).unwrap();
        assert_eq!(accented.names(), ["A\u{308}rger"]);
        assert!(accented.exists());

        let own = find_folder(&root, &[], true).unwrap();
        assert!(own.is_root() && own.exists());
        assert_eq!(own.deepest(), root);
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
        }
    }

    /// Each name's kind as a preview answers it, or its problem's key.
    fn checked(
        folder: &Folder,
        contents: Contents,
        names: &[&str],
    ) -> Vec<Result<FileKind, &'static str>> {
        let names: Vec<String> = names.iter().map(|name| name.to_string()).collect();
        check_names(folder, contents, &names)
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
            folder_scanner::scan(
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
        assert!(fresh.room <= fs4::available_space(dir.path()).unwrap());
        assert_eq!(everything_in(&dir), before, "a preview writes nothing");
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
        match error {
            AppErrors::Upload(error) => error.key(),
            AppErrors::Database(crate::error_types::DatabaseError::EntryNotFound) => "not_found",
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
}
