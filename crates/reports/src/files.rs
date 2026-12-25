//! The files of reports: a report is a file of its library's folder, which holds its text up to a
//! revision. Edits go into it a moment after they were made, and what another program changes in it
//! comes into the report as edits. Every call into the folder blocks; async code goes through
//! [`on_disk`].

use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::{Condvar, LazyLock, Mutex, PoisonError},
    time::SystemTime,
};

use rusqlite::{Connection, ToSql};
use tracing::warn;
use uuid::Uuid;

use crate::{
    api_models::LineEntry,
    database_related_scripts::db_reports,
    excel,
    lines::Lines,
    office::package::Package,
    report_errors::ReportError,
    report_models::{FileState, LogEntry, Op, Report, ReportColumns, ReportKind, TextForm},
    routes::reports::{self, unix_now, MAX_REPORTS},
    text_file::{self, Text, MAX_FILE_BYTES},
    word,
};
use bookserver_core::{
    data_models::scan_model::ScanProblem,
    database_related_scripts::db::convert_system_time_to_unix_time,
    db::Database,
    error_types::{AppErrors, DatabaseError},
    file_names::{is_plain_visible, is_valid_new_name, rename_over, MAX_PATH_BYTES},
    models::{Directory, DirectoryDatabaseColumns, QuerySeparator, WithId},
    routes::libraries::checked_name,
    scanner::{
        folder_watch::{within, Call, CALL_LIMIT},
        found_files::file_fingerprint,
        scan::{holds_anything, match_key},
    },
};

/// The ending of a file made for a report that had none.
const EXTENSION: &str = "md";

/// The largest document read: pictures make one large, and each save writes all of it.
const MAX_DOCUMENT_BYTES: u64 = 100 * 1024 * 1024;

/// The start of the name a text is written under before it takes its file's place: hidden, so
/// neither the scan nor the watcher reads it.
pub const STAGING_PREFIX: &str = ".bookserver-report-";

/// Whether the file at `path` is a report, by its name.
pub fn is_report(path: &Path) -> bool {
    ReportKind::of(path).is_some()
}

/// A report's title: its file's name without the ending.
pub fn title_of(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// Runs `work`, which calls into a library's folder, on the blocking pool; 503
/// `directory_unavailable` once it takes too long.
pub async fn on_disk<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, AppErrors> + Send + 'static,
) -> Result<T, AppErrors> {
    match within(CALL_LIMIT, work).await {
        Call::Returned(done) => done,
        Call::Panicked => Err(DatabaseError::TransactionFailure.into()),
        Call::TookTooLong => Err(ReportError::FolderUnavailable.into()),
    }
}

/// The files some thread is at work on. Reading one and storing what it held are two steps: a
/// write between them would have the old text taken for a change from outside.
#[derive(Default)]
struct Busy {
    files: Mutex<HashSet<String>>,
    freed: Condvar,
}

static BUSY: LazyLock<Busy> = LazyLock::new(Busy::default);

/// The files held by [`hold`], [`hold_both`] or [`try_hold`].
pub struct Held(Vec<String>);

/// Waits until no other thread is at work on the file at `path`, and keeps them off it.
pub fn hold(path: &Path) -> Held {
    hold_all(vec![key_of(path)])
}

/// [`hold`] of two files in one step: one after the other, two renames that swap names would each
/// wait for the file the other holds, for good.
fn hold_both(one: &Path, other: &Path) -> Held {
    let mut keys = vec![key_of(one), key_of(other)];
    keys.dedup();
    hold_all(keys)
}

fn hold_all(keys: Vec<String>) -> Held {
    let mut files = BUSY.files.lock().unwrap_or_else(PoisonError::into_inner);
    while keys.iter().any(|key| files.contains(key)) {
        files = BUSY
            .freed
            .wait(files)
            .unwrap_or_else(PoisonError::into_inner);
    }
    files.extend(keys.iter().cloned());
    Held(keys)
}

/// [`hold`], or `None` at once while another thread is at work on it.
pub fn try_hold(path: &Path) -> Option<Held> {
    let key = key_of(path);
    let mut files = BUSY.files.lock().unwrap_or_else(PoisonError::into_inner);
    files.insert(key.clone()).then(|| Held(vec![key]))
}

// A drive that ignores case has one file by both spellings.
fn key_of(path: &Path) -> String {
    match_key(&path.to_string_lossy())
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut files = BUSY.files.lock().unwrap_or_else(PoisonError::into_inner);
        for key in &self.0 {
            files.remove(key);
        }
        BUSY.freed.notify_all();
    }
}

/// A file as read from the disk.
pub struct Found {
    pub state: FileState,
    /// Unix seconds.
    pub modified: i64,
    pub contents: Contents,
}

pub enum Contents {
    Text(Text),
    /// A Word, Excel or PowerPoint file, whose contents stay in it alone.
    Document,
}

/// Reads the file at `path`.
pub fn read(path: &Path) -> Result<Found, ScanProblem> {
    let unreadable = |error: io::Error| {
        warn!("{path:?} can't be read: {error}");
        ScanProblem::FileUnreadable
    };
    let mut file = File::open(path).map_err(unreadable)?;
    // Taken before the file is read: a change while it is read then shows at the next look.
    let metadata = file.metadata().map_err(unreadable)?;
    let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let modified = convert_system_time_to_unix_time(modified);
    let root = match ReportKind::of(path) {
        Some(ReportKind::Word) => Some("w:document"),
        Some(ReportKind::Excel) => Some("workbook"),
        Some(ReportKind::PowerPoint) => Some("p:presentation"),
        Some(ReportKind::Markdown) | None => None,
    };
    if let Some(root) = root {
        if metadata.len() > MAX_DOCUMENT_BYTES {
            return Err(ScanProblem::DocumentUnreadable);
        }
        let hash = hash_of_file(&file).map_err(unreadable)?;
        file.rewind().map_err(unreadable)?;
        let found = Package::open(file).and_then(|mut package| package.root_name());
        if found.as_deref() != Ok(root) {
            return Err(ScanProblem::DocumentUnreadable);
        }
        return Ok(Found {
            state: FileState {
                fingerprint: Some(fingerprint(&metadata)?),
                hash: Some(hash),
            },
            modified,
            contents: Contents::Document,
        });
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(ScanProblem::TextTooLarge);
    }
    Ok(Found {
        state: FileState {
            fingerprint: Some(fingerprint(&metadata)?),
            hash: Some(hash_of(&bytes)),
        },
        modified,
        contents: Contents::Text(Text::read(&bytes)?),
    })
}

pub(crate) fn fingerprint(metadata: &fs::Metadata) -> Result<String, ScanProblem> {
    file_fingerprint(metadata).ok_or(ScanProblem::FileUnreadable)
}

fn hash_of(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// The hash of the file at `path`, which can be larger than one wants in memory.
pub(crate) fn hash_file(path: &Path) -> io::Result<String> {
    hash_of_file(&File::open(path)?)
}

fn hash_of_file(mut file: &File) -> io::Result<String> {
    let mut hasher = blake3::Hasher::new();
    io::copy(&mut file, &mut hasher)?;
    Ok(hasher.finalize().to_hex().to_string())
}

/// Whether the disk has the entry `path`, spelled so: a drive that ignores case also finds a file
/// renamed only in its case under its old name.
pub fn is_there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok() && fs::canonicalize(path).map_or(true, |real| real == path)
}

/// Stores the file at `path`, `found` in the directory `directory`, as a new report.
pub fn import(
    conn: &Connection,
    directory_id: i64,
    path: &str,
    found: &Found,
) -> Result<i64, AppErrors> {
    let text = match &found.contents {
        Contents::Text(text) => Some(text),
        Contents::Document => None,
    };
    let report = Report {
        library_id: library_of(conn, directory_id)?,
        title: title_of(Path::new(path)),
        created_at: unix_now(),
        updated_at: found.modified,
        directory_id: Some(directory_id),
        file_path: Some(path.to_string()),
        file: found.state.clone(),
        form: text.map(|text| text.form).unwrap_or_default(),
        ..Report::default()
    };
    let id = Database::insert_with_connection(conn, &report)?;
    let Some(text) = text else {
        return Ok(id);
    };
    let mut lines = Lines::default();
    let mut above = None;
    for text in &text.lines {
        let line = Uuid::new_v4().to_string();
        let insert = Op::Insert {
            after: above.replace(line.clone()),
            line,
            text: text.clone(),
        };
        lines
            .apply(insert, 0, 0)
            .map_err(|_| DatabaseError::InsertionFailure)?;
    }
    db_reports::store_lines(conn, id, &lines)?;
    db_reports::store_history_start(conn, id, &lines.shown())?;
    Ok(id)
}

/// The library the files of the directory `directory_id` belong to.
pub fn library_of(conn: &Connection, directory_id: i64) -> Result<i64, DatabaseError> {
    Database::get_entry_with_connection::<Directory>(conn, directory_id)?
        .library_id
        .ok_or(DatabaseError::EntryNotFound)
}

/// Brings the report `id` up to date with its file, which now is as `found`; answers whether its
/// text changed. 409 `report_full` when both sides' lines are more than a report may hold.
pub fn take_in(conn: &Connection, id: i64, found: &Found) -> Result<bool, AppErrors> {
    let report = Database::get_entry_with_connection::<Report>(conn, id)?;
    if report.file.hash == found.state.hash {
        // Only touched, or put back.
        update(
            conn,
            id,
            &[(ReportColumns::Fingerprint, &found.state.fingerprint)],
        )?;
        return Ok(false);
    }
    let Contents::Text(text) = &found.contents else {
        store_document(conn, id, &found.state, report.revision + 1)?;
        return Ok(true);
    };
    if let Some((hash, revision)) = &report.pending {
        if found.state.hash.as_ref() == Some(hash) {
            settle(conn, id, &found.state, *revision)?;
            return Ok(false);
        }
    }
    let mut lines = db_reports::lines(conn, id)?;
    if text.says(&lines.shown()) {
        settle(conn, id, &found.state, report.revision)?;
        store_form(conn, id, text.form)?;
        return Ok(false);
    }
    let known = db_reports::file_lines(conn, id)?;
    let up_to_date = known.is_none() && report.revision == report.file_revision;
    let base = match known {
        Some(lines) => lines,
        None => db_reports::lines_at(conn, id, report.file_revision)?.shown(),
    };
    for revision in db_reports::from_file_after(conn, id, report.file_revision)? {
        lines.own(revision);
    }
    let merged = text_file::merge(
        &mut lines,
        &base,
        &text.lines,
        report.file_revision,
        report.revision,
    )
    .map_err(|_| DatabaseError::UpdatingFailure)?;
    let (now, before) = (unix_now(), report.revision);
    let mut added = 0;
    for entry in &merged.entries {
        let op_id = format!("{}{}", db_reports::FROM_FILE, Uuid::new_v4());
        added += db_reports::add_to_log(conn, id, &op_id, entry, now)?;
    }
    let revision = merged
        .entries
        .last()
        .map_or(before, |LogEntry { revision, .. }| *revision);
    if revision > before {
        reports::check_size(&lines)?;
        reports::store(conn, id, report, lines, (revision, added), now)?;
    }
    if up_to_date {
        settle(conn, id, &found.state, revision)?;
    } else {
        db_reports::store_file_lines(conn, id, &merged.held)?;
        update(
            conn,
            id,
            &[
                (ReportColumns::Fingerprint, &found.state.fingerprint),
                (ReportColumns::FileHash, &found.state.hash),
            ],
        )?;
    }
    store_form(conn, id, text.form)?;
    Ok(revision > before)
}

/// The file of the report `id` is as `state`, and holds the revision `revision`.
fn settle(
    conn: &Connection,
    id: i64,
    state: &FileState,
    revision: i64,
) -> Result<(), DatabaseError> {
    db_reports::delete_file_lines(conn, id)?;
    update(
        conn,
        id,
        &[
            (ReportColumns::Fingerprint, &state.fingerprint),
            (ReportColumns::FileHash, &state.hash),
            (ReportColumns::FileRevision, &revision),
            (ReportColumns::PendingHash, &None::<String>),
            (ReportColumns::PendingRevision, &None::<i64>),
            (ReportColumns::FileFailed, &false),
        ],
    )
}

/// The document file of the report `id` is as `state`, its contents the `revision`th the server knows:
/// the number a device names when it saves what it opened.
pub(crate) fn store_document(
    conn: &Connection,
    id: i64,
    state: &FileState,
    revision: i64,
) -> Result<(), DatabaseError> {
    settle(conn, id, state, revision)?;
    update(
        conn,
        id,
        &[
            (ReportColumns::Revision, &revision),
            (ReportColumns::UpdatedAt, &unix_now()),
        ],
    )
}

fn store_form(conn: &Connection, id: i64, form: TextForm) -> Result<(), DatabaseError> {
    update(
        conn,
        id,
        &[
            (ReportColumns::Crlf, &form.crlf),
            (ReportColumns::FinalBreak, &form.final_break),
            (ReportColumns::Bom, &form.bom),
        ],
    )
}

/// Takes the report `id` out of its folder: it waits for its library to get one.
pub fn unplace(conn: &Connection, id: i64) -> Result<(), DatabaseError> {
    settle(conn, id, &FileState::default(), 0)?;
    update(
        conn,
        id,
        &[
            (ReportColumns::DirectoryId, &None::<i64>),
            (ReportColumns::FilePath, &None::<String>),
        ],
    )
}

pub fn update(
    conn: &Connection,
    id: i64,
    changes: &[(ReportColumns, &dyn ToSql)],
) -> Result<(), DatabaseError> {
    let columns: Vec<ReportColumns> = changes.iter().map(|(column, _)| *column).collect();
    let values: Vec<&dyn ToSql> = changes.iter().map(|(_, value)| *value).collect();
    Database::update_multiple_values_with_connection::<Report>(conn, &columns, &values, id)?;
    Ok(())
}

/// The report `id`; `None` once it is deleted.
pub fn row(conn: &Connection, id: i64) -> Result<Option<Report>, DatabaseError> {
    match Database::get_entry_with_connection::<Report>(conn, id) {
        Ok(report) => Ok(Some(report)),
        Err(DatabaseError::EntryNotFound) => Ok(None),
        Err(error) => Err(error),
    }
}

/// The report whose file lies at `path`.
pub fn at_path(conn: &Connection, path: &str) -> Result<Option<WithId<Report>>, DatabaseError> {
    Database::search_for_single_row_with_id_with_connection::<Report>(
        conn,
        &[ReportColumns::FilePath],
        &[&path],
        QuerySeparator::And,
    )
}

/// A library's folder, as far as the database knows it.
#[derive(Debug, Clone)]
pub struct Folder {
    pub directory_id: i64,
    pub root: PathBuf,
    /// Whether a report's file was once in it.
    has_files: bool,
}

impl Folder {
    /// The folder of the library `library_id`, if it has one.
    pub fn of_library(conn: &Connection, library_id: i64) -> Result<Option<Folder>, DatabaseError> {
        let directory = Database::search_for_single_row_with_id_with_connection::<Directory>(
            conn,
            &[DirectoryDatabaseColumns::LibraryId],
            &[&library_id],
            QuerySeparator::And,
        )?;
        let Some(directory) = directory else {
            return Ok(None);
        };
        Ok(Some(Folder {
            directory_id: directory.id,
            root: PathBuf::from(directory.data.path),
            has_files: db_reports::has_files(conn, directory.id)?,
        }))
    }

    /// Refuses a folder that is gone, or empty though it held files: an unplugged drive's mount
    /// point, where a write would land on the disk beneath it.
    pub(crate) fn check(&self) -> Result<(), ReportError> {
        let there = fs::symlink_metadata(&self.root).is_ok_and(|metadata| metadata.is_dir());
        if there && (!self.has_files || holds_anything(&self.root)) {
            Ok(())
        } else {
            Err(ReportError::FolderUnavailable)
        }
    }

    /// Refuses `folder` unless it is one inside this, once every symlink is resolved.
    pub(crate) fn check_inside(&self, folder: &Path) -> Result<(), ReportError> {
        let real = fs::canonicalize(folder).map_err(disk_error)?;
        if real.starts_with(&self.root) && real.is_dir() {
            Ok(())
        } else {
            Err(ReportError::FolderUnavailable)
        }
    }
}

pub(crate) fn disk_error(error: io::Error) -> ReportError {
    match error.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
            ReportError::FolderNotWritable
        }
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => ReportError::NoRoom,
        _ => {
            warn!("a file of a reports folder can't be reached: {error}");
            ReportError::FolderUnavailable
        }
    }
}

/// How a report's file is after [`write`].
#[derive(Debug, PartialEq, Eq)]
pub enum Written {
    /// It holds every edit; `heard` when the report changed with it, for its streams.
    Done { heard: bool },
    /// Another thread is at work on it.
    Busy,
    /// It is gone from where it was: a scan of the folder finds out whether it was moved.
    Gone(PathBuf),
    /// What lies at its place is no text the server can read, so it isn't replaced either.
    Unreadable,
}

/// Writes the edits the file of the report `id` lacks into it — first taking in what another
/// program changed there. A report without a file gets one, once its library has a folder.
pub fn write(db: &Database, id: i64) -> Result<Written, AppErrors> {
    let mut heard = false;
    // Each round answers one thing that changed underneath the last.
    for _ in 0..5 {
        let read = db.read_now(|conn| {
            let Some(report) = row(conn, id)? else {
                return Ok(None);
            };
            let folder = Folder::of_library(conn, report.library_id)?;
            Ok(folder.map(|folder| (report, folder)))
        })?;
        let Some((report, folder)) = read else {
            return Ok(Written::Done { heard });
        };
        folder.check()?;
        let Some(file_path) = report.file_path.clone() else {
            place(db, id, &report, &folder)?;
            heard = true;
            continue;
        };
        let path = PathBuf::from(&file_path);
        let Some(_held) = try_hold(&path) else {
            return Ok(Written::Busy);
        };
        // Read before the file was held.
        let report = match db.read_now(|conn| Ok(row(conn, id)?))? {
            Some(report) if report.file_path.as_ref() == Some(&file_path) => report,
            _ => continue,
        };
        if !report.waits_for_file() {
            return Ok(Written::Done { heard });
        }
        let on_disk = match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() => {
                Some(fingerprint(&metadata).map_err(|_| ReportError::FolderUnavailable)?)
            }
            Ok(_) => return Ok(Written::Unreadable),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(disk_error(error).into()),
        };
        match &on_disk {
            None if report.file.fingerprint.is_some() => {
                return Ok(Written::Gone(folder.root));
            }
            Some(_) if on_disk != report.file.fingerprint => {
                let Ok(found) = self::read(&path) else {
                    return Ok(Written::Unreadable);
                };
                let ours = report.file.hash.is_some()
                    || report.pending.as_ref().map(|(hash, _)| hash) == found.state.hash.as_ref();
                heard |= db.setup_new_transaction(|conn| {
                    if ours {
                        return take_in(conn, id, &found);
                    }
                    // Someone else's, put there before this report's was written.
                    unplace(conn, id)?;
                    Ok(true)
                })?;
                continue;
            }
            _ => {}
        }
        let was_failed = report.file_failed;
        if put(db, id, &report, &folder, &path)? {
            return Ok(Written::Done {
                heard: heard || was_failed,
            });
        }
    }
    // Changed at every look; the next try finds it at rest.
    Ok(Written::Busy)
}

/// Writes the text of `report` into its file, which is as the report last knew it; `false` when it
/// no longer is.
fn put(
    db: &Database,
    id: i64,
    report: &Report,
    folder: &Folder,
    path: &Path,
) -> Result<bool, AppErrors> {
    let (revision, lines, form) = db.read_now(|conn| {
        let snapshot = conn
            .unchecked_transaction()
            .map_err(|_| DatabaseError::TransactionFailure)?;
        let report = Database::get_entry_with_connection::<Report>(&snapshot, id)?;
        let lines: Vec<LineEntry> = db_reports::lines(&snapshot, id)?.shown();
        Ok((report.revision, lines, report.form))
    })?;
    let bytes = text_file::render(&lines, form);
    let hash = hash_of(&bytes);
    let is_new = report.file.fingerprint.is_none();
    if !is_new && report.file.hash.as_ref() == Some(&hash) {
        // Edited, and back again.
        db.setup_new_transaction(|conn| Ok(settle(conn, id, &report.file, revision)?))?;
        return Ok(true);
    }
    let parent = path.parent().unwrap_or(&folder.root);
    if is_new {
        fs::create_dir_all(parent).map_err(disk_error)?;
    }
    folder.check_inside(parent)?;
    let known = report.file.fingerprint.as_deref();
    let write = |file: &mut File| file.write_all(&bytes);
    let placed = replace(id, path, known, write, |_| {
        db.setup_new_transaction(|conn| {
            let pending = [
                (ReportColumns::PendingHash, &hash as &dyn ToSql),
                (ReportColumns::PendingRevision, &revision),
            ];
            Ok(update(conn, id, &pending)?)
        })
    })?;
    let Some(fingerprint) = placed else {
        return Ok(false);
    };
    let state = FileState {
        fingerprint: Some(fingerprint),
        hash: Some(hash),
    };
    db.setup_new_transaction(|conn| Ok(settle(conn, id, &state, revision)?))?;
    Ok(true)
}

/// Puts what `write` writes in the place of the file of the report `id` at `path`, in one step:
/// whoever reads it finds the old file or the new one, whole. `ready` gets the new file before, and
/// may refuse it. Answers its fingerprint; `None`, with nothing replaced, when the file at `path`
/// no longer has the fingerprint `known` — `None` for a file that isn't there yet.
pub(crate) fn replace(
    id: i64,
    path: &Path,
    known: Option<&str>,
    write: impl FnOnce(&mut File) -> io::Result<()>,
    ready: impl FnOnce(&Path) -> Result<(), AppErrors>,
) -> Result<Option<String>, AppErrors> {
    let staging = path.with_file_name(format!("{STAGING_PREFIX}{id}"));
    let placed = stage(&staging, path, write).and_then(|state| {
        ready(&staging)?;
        // The last look before the file is replaced.
        let as_known = match fs::symlink_metadata(path) {
            Ok(metadata) => file_fingerprint(&metadata).as_deref() == known,
            Err(error) => known.is_none() && error.kind() == io::ErrorKind::NotFound,
        };
        if !as_known {
            return Ok(None);
        }
        rename_over(&staging, path).map_err(disk_error)?;
        Ok(Some(state))
    });
    if !matches!(placed, Ok(Some(_))) {
        let _ = fs::remove_file(&staging);
    }
    placed
}

/// Has `write` fill `staging`, durably and with the permissions of the file at `path`; answers its
/// fingerprint, which it keeps once renamed.
fn stage(
    staging: &Path,
    path: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> Result<String, AppErrors> {
    // Left by a crash, or put there as a link to somewhere else.
    match fs::remove_file(staging) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            return Err(disk_error(error).into());
        }
        _ => {}
    }
    let fill = || -> io::Result<fs::Metadata> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(staging)?;
        write(&mut file)?;
        if let Ok(metadata) = fs::metadata(path) {
            // Some shares know no permissions; the text matters more.
            let _ = file.set_permissions(metadata.permissions());
        }
        file.sync_all()?;
        file.metadata()
    };
    let metadata = fill().map_err(disk_error)?;
    Ok(fingerprint(&metadata).map_err(|_| ReportError::FolderUnavailable)?)
}

/// Gives the report `id`, which has no file, the name of one in its library's folder: its title, as
/// far as a file can have it, and a number where that is taken.
fn place(db: &Database, id: i64, report: &Report, folder: &Folder) -> Result<(), AppErrors> {
    let stem = file_stem(&report.title);
    for number in 1..=MAX_REPORTS {
        let stem = match number {
            1 => stem.clone(),
            _ => format!("{stem} ({number})"),
        };
        let path = folder.root.join(format!("{stem}.{EXTENSION}"));
        if fs::symlink_metadata(&path).is_ok() {
            continue;
        }
        let file_path = path.to_string_lossy().into_owned();
        let placed = db.setup_new_transaction(|conn| {
            let Some(report) = row(conn, id)? else {
                return Ok(true);
            };
            if report.file_path.is_some() {
                return Ok(true);
            }
            if at_path(conn, &file_path)?.is_some() {
                return Ok(false);
            }
            update(
                conn,
                id,
                &[
                    (ReportColumns::DirectoryId, &folder.directory_id),
                    (ReportColumns::FilePath, &file_path),
                    (ReportColumns::Title, &stem),
                ],
            )?;
            Ok(true)
        })?;
        if placed {
            return Ok(());
        }
    }
    Err(ReportError::NameTaken.into())
}

/// `title` as the name of a file: what no name may hold becomes `_`.
fn file_stem(title: &str) -> String {
    /// Leaves room for a number and the ending.
    const MOST_BYTES: usize = 200;
    let mut stem: String = title
        .chars()
        .map(|c| match is_valid_new_name(&format!("a{c}a")) {
            true => c,
            false => '_',
        })
        .collect();
    while stem.len() > MOST_BYTES {
        stem.pop();
    }
    let stem = stem.trim_end_matches([' ', '.']);
    match is_valid_new_name(&format!("{stem}.{EXTENSION}")) {
        true => stem.to_string(),
        false => format!("_{stem}"),
    }
}

/// The path of a file named `title` with `ending` in `parent`; 400 `report_name_invalid` for a
/// title no file can have.
fn named(parent: &Path, title: &str, ending: &str) -> Result<PathBuf, ReportError> {
    let name = format!("{title}.{ending}");
    let path = parent.join(&name);
    let fits =
        path.as_os_str().len().max(
            parent.as_os_str().len() + 1 + STAGING_PREFIX.len() + i64::MAX.ilog10() as usize + 1,
        ) <= MAX_PATH_BYTES;
    if is_valid_new_name(&name) && !title.ends_with([' ', '.']) && fits {
        Ok(path)
    } else {
        Err(ReportError::NameInvalid)
    }
}

/// Makes the empty report `title` of `kind` and the user `user_id` as a new file in `inside`, a folder of
/// `folder` named by its path in it; answers its id. 404 `not_found` for a folder that isn't there,
/// 409 `report_name_taken` when it has a file of that name.
pub fn create(
    db: &Database,
    user_id: i64,
    library_id: i64,
    folder: &Folder,
    inside: &str,
    title: &str,
    kind: ReportKind,
) -> Result<i64, AppErrors> {
    let title = checked_name(title)?;
    folder.check()?;
    let names: Vec<&str> = inside.split('/').filter(|name| !name.is_empty()).collect();
    if !names.iter().all(|name| is_plain_visible(name)) {
        return Err(DatabaseError::EntryNotFound.into());
    }
    let parent = names
        .iter()
        .fold(folder.root.clone(), |path, name| path.join(name));
    if !parent.is_dir() {
        return Err(DatabaseError::EntryNotFound.into());
    }
    folder.check_inside(&parent)?;
    let path = named(&parent, &title, kind.ending())?;
    let _held = hold(&path);
    let mut file = claim(&path)?;
    let mut fill = || {
        let bytes = match kind {
            ReportKind::Markdown => Vec::new(),
            ReportKind::Word => word::template::empty()?,
            ReportKind::Excel => excel::template::empty()?,
            ReportKind::PowerPoint => return Err(io::ErrorKind::Unsupported.into()),
        };
        file.write_all(&bytes)?;
        file.sync_all()?;
        Ok((file.metadata()?, hash_of(&bytes)))
    };
    let stored = fill()
        .map_err(|error| AppErrors::from(disk_error(error)))
        .and_then(|(metadata, hash)| {
            let state = FileState {
                fingerprint: Some(
                    fingerprint(&metadata).map_err(|_| ReportError::FolderUnavailable)?,
                ),
                hash: Some(hash),
            };
            let file_path = path.to_string_lossy().into_owned();
            db.setup_new_transaction(|conn| {
                // Of a file deleted a moment ago, which no scan has noticed yet.
                if at_path(conn, &file_path)?.is_some() {
                    return Err(ReportError::NameTaken.into());
                }
                reports::check_room(conn, library_id)?;
                let now = unix_now();
                let report = Report {
                    library_id,
                    created_by: Some(user_id),
                    title,
                    created_at: now,
                    updated_at: now,
                    directory_id: Some(folder.directory_id),
                    file_path: Some(file_path),
                    file: state,
                    ..Report::default()
                };
                Ok(Database::insert_with_connection(conn, &report)?)
            })
        });
    if stored.is_err() {
        let _ = fs::remove_file(&path);
    }
    stored
}

/// Makes the empty file at `path`, where there is none.
fn claim(path: &Path) -> Result<File, ReportError> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => ReportError::NameTaken,
            _ => disk_error(error),
        })
}

pub(crate) type Placed = (Report, Option<(Folder, PathBuf)>);

/// The report `id` with its library's folder and its file's path; without these while it has none.
/// `allowed` refuses it.
pub(crate) fn placed(
    conn: &Connection,
    id: i64,
    allowed: impl Fn(&Connection, i64) -> Result<(), AppErrors>,
) -> Result<Placed, AppErrors> {
    allowed(conn, id)?;
    let report = Database::get_entry_with_connection::<Report>(conn, id)?;
    let folder = Folder::of_library(conn, report.library_id)?;
    let place = folder.zip(report.file_path.as_ref().map(PathBuf::from));
    Ok((report, place))
}

/// Titles the report `id` `title`, and names its file so; `allowed` refuses who may not. 409
/// `report_name_taken` when the folder has another entry of that name.
pub fn rename(
    db: &Database,
    id: i64,
    title: &str,
    allowed: impl Fn(&Connection, i64) -> Result<(), AppErrors>,
) -> Result<(), AppErrors> {
    let title = checked_name(title)?;
    let store = |path: Option<&Path>| {
        db.setup_new_transaction(|conn| {
            allowed(conn, id)?;
            let now = unix_now();
            update(
                conn,
                id,
                &[
                    (ReportColumns::Title, &title),
                    (ReportColumns::UpdatedAt, &now),
                ],
            )?;
            if let Some(path) = path {
                let path = path.to_string_lossy();
                if at_path(conn, &path)?.is_some_and(|other| other.id != id) {
                    return Err(ReportError::NameTaken.into());
                }
                update(conn, id, &[(ReportColumns::FilePath, &path)])?;
            }
            Ok(())
        })
    };
    let (_, place) = db.read_now(|conn| placed(conn, id, &allowed))?;
    let Some((folder, old)) = place else {
        return store(None);
    };
    let parent = old.parent().unwrap_or(&folder.root).to_path_buf();
    let ending = old
        .extension()
        .map_or(EXTENSION.into(), |ending| ending.to_string_lossy());
    let new = named(&parent, &title, &ending)?;
    if new == old {
        return store(None);
    }
    folder.check()?;
    folder.check_inside(&parent)?;
    // On a drive that ignores case, a title changed only in its case names the same file.
    let same_file = key_of(&new) == key_of(&old);
    let _held = hold_both(&old, &new);
    let (report, place) = db.read_now(|conn| placed(conn, id, &allowed))?;
    if place.is_none_or(|(_, path)| path != old) {
        return Err(ReportError::FolderUnavailable.into());
    }
    if report.file.fingerprint.is_none() {
        // Not written yet: it is under its new name.
        if fs::symlink_metadata(&new).is_ok() {
            return Err(ReportError::NameTaken.into());
        }
        return store(Some(&new));
    }
    if !fs::symlink_metadata(&old).map_err(disk_error)?.is_file() {
        return Err(ReportError::FolderUnavailable.into());
    }
    let is_itself = same_file
        && fs::canonicalize(&new)
            .is_ok_and(|real| fs::canonicalize(&old).is_ok_and(|old| old == real));
    if !is_itself {
        // Held by an empty file, so the rename replaces nothing of anyone's.
        claim(&new)?;
    }
    if let Err(error) = rename_over(&old, &new) {
        if !is_itself {
            let _ = fs::remove_file(&new);
        }
        return Err(disk_error(error).into());
    }
    store(Some(&new)).inspect_err(|_| {
        if let Err(error) = rename_over(&new, &old) {
            warn!("{new:?} couldn't get its old name back: {error}");
        }
    })
}

/// Deletes the report `id` with its file, the file first: were it left, the next scan would bring
/// the report back. `allowed` refuses who may not; 503 `directory_unavailable` while the folder
/// can't be reached, and nothing is deleted.
pub fn delete(
    db: &Database,
    id: i64,
    allowed: impl Fn(&Connection, i64) -> Result<(), AppErrors>,
) -> Result<(), AppErrors> {
    let remove = || {
        db.setup_new_transaction(|conn| {
            allowed(conn, id)?;
            Database::remove_entry_with_connection::<Report>(conn, id)?;
            Ok(())
        })
    };
    let (_, place) = db.read_now(|conn| placed(conn, id, &allowed))?;
    let Some((folder, path)) = place else {
        return remove();
    };
    folder.check()?;
    let _held = hold(&path);
    let (report, place) = db.read_now(|conn| placed(conn, id, &allowed))?;
    if place.is_none_or(|(_, now)| now != path) {
        return Err(ReportError::FolderUnavailable.into());
    }
    // A name it was only meant to get may be someone else's file by now.
    if report.file.fingerprint.is_some() {
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() => {
                folder.check_inside(path.parent().unwrap_or(&folder.root))?;
                fs::remove_file(&path).map_err(disk_error)?;
            }
            Ok(_) => return Err(ReportError::FolderUnavailable.into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(disk_error(error).into()),
        }
    }
    remove()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{
        api_models::{EditBatch, SentOp},
        routes::live::OpenReports,
        test_support::{insert, ReportFolder},
    };
    use bookserver_core::test_support::module_error;

    fn everyone(_: &Connection, _: i64) -> Result<(), AppErrors> {
        Ok(())
    }

    fn done(heard: bool) -> Written {
        Written::Done { heard }
    }

    #[tokio::test]
    async fn an_edit_changes_its_line_of_the_file_and_nothing_else() {
        let files = ReportFolder::new();
        let path = files.put("Notes/Trip.md", "\u{feff}# Trip\r\n\r\nRome\r\nParis");
        files.scan();
        let id = files.id_of("Notes/Trip.md");
        assert_eq!(files.write(id), done(false), "nothing to write");
        let before = fs::metadata(&path).unwrap().modified().unwrap();
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), before);

        files.edit_line(id, "Rome", "Rome, Milan").await;
        assert_eq!(files.write(id), done(false));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "\u{feff}# Trip\r\n\r\nRome, Milan\r\nParis"
        );
        assert!(!files.report(id).waits_for_file());
        assert_eq!(files.names(), ["Notes", "Notes/Trip.md"], "nothing left");
        let report = files.scan();
        assert_eq!((report.updated, report.unchanged), (0, 1), "its own write");
    }

    #[tokio::test]
    async fn an_unedited_file_is_never_written() {
        let files = ReportFolder::new();
        // Both kinds of line ending: a write would change it.
        let path = files.put("Mixed.md", "a\r\nb\nc");
        let before = fs::metadata(&path).unwrap().modified().unwrap();
        files.scan();
        files.write_all();
        files.scan();
        assert_eq!(fs::read(&path).unwrap(), b"a\r\nb\nc");
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), before);
    }

    #[tokio::test]
    async fn an_edit_undone_before_the_write_leaves_the_file_alone() {
        let files = ReportFolder::new();
        let path = files.put("Trip.md", "a\r\nb\nc");
        files.scan();
        let id = files.id_of("Trip.md");
        files.edit_line(id, "b", "x").await;
        files.edit_line(id, "x", "b").await;
        files.write(id);
        // It mixes line endings, so its bytes differ from a written one's: written once, whole.
        assert_eq!(fs::read(&path).unwrap(), b"a\r\nb\r\nc");
        files.edit_line(id, "b", "x").await;
        files.edit_line(id, "x", "b").await;
        let before = fs::metadata(&path).unwrap().modified().unwrap();
        files.write(id);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), before);
        assert!(!files.report(id).waits_for_file());
    }

    #[tokio::test]
    async fn what_both_sides_changed_before_the_write_is_all_kept_on_both() {
        let files = ReportFolder::new();
        let path = files.put("Trip.md", "one\ntwo\nthree\n");
        files.scan();
        let id = files.id_of("Trip.md");
        files.edit_line(id, "one", "one, app").await;
        files.edit_line(id, "two", "two, app").await;
        fs::write(&path, "one\ntwo, file\nthree\nfour, file\n").unwrap();

        assert_eq!(files.write(id), done(true), "its streams are told");
        let both = "one, app\ntwo, app\ntwo, file\nthree\nfour, file\n";
        assert_eq!(fs::read_to_string(&path).unwrap(), both);
        assert_eq!(files.text(id), both.lines().collect::<Vec<_>>());
        files.scan();
        assert_eq!(files.write(id), done(false));
        assert_eq!(fs::read_to_string(&path).unwrap(), both);
    }

    #[tokio::test]
    async fn a_file_changed_twice_while_edits_wait_gives_nothing_twice() {
        let files = ReportFolder::new();
        let path = files.put("Trip.md", "one\ntwo\n");
        files.scan();
        let id = files.id_of("Trip.md");
        files.edit_line(id, "one", "one, app").await;
        fs::write(&path, "one\ntwo\nthree\n").unwrap();
        files.scan();
        assert_eq!(files.text(id), ["one, app", "two", "three"]);
        fs::write(&path, "one\ntwo\nthree!\nfour\n").unwrap();
        files.scan();
        assert_eq!(files.text(id), ["one, app", "two", "three!", "four"]);
        // Only now the line the app changed too.
        fs::write(&path, "one, file\ntwo\nthree!\nfour\n").unwrap();
        files.write(id);
        let both = "one, app\none, file\ntwo\nthree!\nfour\n";
        assert_eq!(fs::read_to_string(&path).unwrap(), both);
    }

    #[tokio::test]
    async fn an_emptied_file_changed_again_while_edits_wait_is_compared_with_nothing() {
        let files = ReportFolder::new();
        let path = files.put("Trip.md", "one\ntwo\n");
        files.scan();
        let id = files.id_of("Trip.md");
        files.edit_line(id, "one", "one, app").await;
        fs::write(&path, "").unwrap();
        files.scan();
        assert_eq!(files.text(id), ["one, app"]);
        fs::write(&path, "new\n").unwrap();
        files.scan();
        let mut text = files.text(id);
        text.sort();
        assert_eq!(text, ["new", "one, app"]);
    }

    #[tokio::test]
    async fn a_write_cut_off_by_a_crash_repeats_nothing() {
        for renamed in [true, false] {
            let files = ReportFolder::new();
            let path = files.put("Trip.md", "one\n");
            files.scan();
            let id = files.id_of("Trip.md");
            files.edit_line(id, "one", "one, app").await;
            files.append(id, "two, app").await;
            // As the write leaves it before its last step.
            let text = b"one, app\ntwo, app\n";
            let revision = files.report(id).revision;
            files.sql(|conn| {
                let pending: [(ReportColumns, &dyn ToSql); 2] = [
                    (ReportColumns::PendingHash, &hash_of(text)),
                    (ReportColumns::PendingRevision, &revision),
                ];
                update(conn, id, &pending).unwrap();
            });
            let staging = files.root.join(format!("{STAGING_PREFIX}{id}"));
            fs::write(&staging, text).unwrap();
            if renamed {
                fs::rename(&staging, &path).unwrap();
            }
            // An edit made after the restart, before the file is looked at.
            files.append(id, "three, app").await;
            files.write(id);
            assert_eq!(files.text(id), ["one, app", "two, app", "three, app"]);
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                "one, app\ntwo, app\nthree, app\n"
            );
            assert_eq!(files.names(), ["Trip.md"]);
        }
    }

    #[tokio::test]
    async fn a_file_shortened_history_no_longer_knows_still_merges() {
        let files = ReportFolder::new();
        let path = files.put("Trip.md", "one\ntwo\n");
        files.scan();
        let id = files.id_of("Trip.md");
        files.sql(|conn| {
            conn.execute(
                "UPDATE reports_documents SET history_bytes = ?1",
                [reports::MAX_HISTORY_BYTES],
            )
            .unwrap();
        });
        files.edit_line(id, "one", "one, app").await;
        files.edit_line(id, "one, app", "one, app!").await;
        assert!(files.report(id).history_start > 0);
        fs::write(&path, "one\ntwo, file\n").unwrap();
        files.write(id);
        assert_eq!(files.text(id), ["one, app!", "two, file"]);
    }

    #[tokio::test]
    async fn a_folder_that_takes_no_file_keeps_the_edits_and_is_tried_again() {
        let files = ReportFolder::new();
        let path = files.put("Trip.md", "one\n");
        files.scan();
        let id = files.id_of("Trip.md");
        files.edit_line(id, "one", "one, app").await;

        let away = files.dir.path().join("unplugged");
        fs::rename(&files.root, &away).unwrap();
        let refused = write(&files.temp.db, id);
        assert_eq!(
            module_error(&refused),
            Some(&ReportError::FolderUnavailable)
        );
        assert!(!files.root.exists());
        // An unplugged drive's mount point.
        fs::create_dir(&files.root).unwrap();
        let refused = write(&files.temp.db, id);
        assert_eq!(
            module_error(&refused),
            Some(&ReportError::FolderUnavailable)
        );
        let refused = delete(&files.temp.db, id, everyone);
        assert_eq!(
            module_error(&refused),
            Some(&ReportError::FolderUnavailable)
        );
        assert!(files.names().is_empty(), "nothing is written beneath it");
        fs::remove_dir(&files.root).unwrap();
        fs::rename(&away, &files.root).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |mode| {
                fs::set_permissions(&files.root, fs::Permissions::from_mode(mode)).unwrap();
            };
            mode(0o555);
            let refused = write(&files.temp.db, id);
            let deleted = delete(&files.temp.db, id, everyone);
            mode(0o755);
            assert_eq!(
                module_error(&refused),
                Some(&ReportError::FolderNotWritable)
            );
            assert_eq!(
                module_error(&deleted),
                Some(&ReportError::FolderNotWritable)
            );
            assert_eq!(files.report(id).revision, 1, "the report stays");
        }
        assert_eq!(files.write(id), done(false));
        assert_eq!(fs::read_to_string(&path).unwrap(), "one, app\n");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_written_file_keeps_its_permissions_and_a_link_is_not_followed() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let files = ReportFolder::new();
        let path = files.put("Trip.md", "one\n");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        files.scan();
        let id = files.id_of("Trip.md");
        files.edit_line(id, "one", "two").await;
        files.write(id);
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o640);

        let outside = files.dir.write("outside.md", b"secret\n");
        fs::remove_file(&path).unwrap();
        symlink(&outside, &path).unwrap();
        files.edit_line(id, "two", "three").await;
        assert_eq!(files.write(id), Written::Unreadable);
        assert!(delete(&files.temp.db, id, everyone).is_err());
        assert_eq!(fs::read(&outside).unwrap(), b"secret\n");
        assert_eq!(files.text(id), ["three"], "nothing of it comes in");
    }

    #[tokio::test]
    async fn a_file_that_became_no_text_is_not_replaced() {
        let files = ReportFolder::new();
        let path = files.put("Trip.md", "one\n");
        files.scan();
        let id = files.id_of("Trip.md");
        files.edit_line(id, "one", "two").await;
        fs::write(&path, [0xff, 0xfe, 0]).unwrap();
        assert_eq!(files.write(id), Written::Unreadable);
        assert_eq!(fs::read(&path).unwrap(), [0xff, 0xfe, 0]);
    }

    #[tokio::test]
    async fn a_new_report_is_a_file_of_its_folder_and_no_name_is_taken_twice() {
        let files = ReportFolder::new();
        files.put("Trips/Rome.md", "");
        files.put("Trips/Hidden.txt", "");
        let folder = files.folder();
        let make = |inside: &str, title: &str| {
            create(
                &files.temp.db,
                files.user,
                files.library,
                &folder,
                inside,
                title,
                ReportKind::Markdown,
            )
        };
        let id = make("Trips", " Paris ").unwrap();
        make("", "Rome").unwrap();
        assert_eq!(
            files.names(),
            [
                "Rome.md",
                "Trips",
                "Trips/Hidden.txt",
                "Trips/Paris.md",
                "Trips/Rome.md"
            ]
        );
        let report = files.report(id);
        assert_eq!(
            (report.title.as_str(), report.created_by),
            ("Paris", Some(files.user))
        );
        assert!(!report.waits_for_file());

        for (inside, title) in [("Trips", "Rome"), ("Trips/", "Paris"), ("", "Rome")] {
            let refused = make(inside, title);
            assert_eq!(
                module_error(&refused),
                Some(&ReportError::NameTaken),
                "{title}"
            );
        }
        for title in [
            "a/b",
            "..",
            ".hidden",
            "CON",
            "a:b",
            "Trip.",
            &"ä".repeat(150),
        ] {
            let refused = make("", title);
            assert_eq!(
                module_error(&refused),
                Some(&ReportError::NameInvalid),
                "{title}"
            );
        }
        for inside in ["Nowhere", "..", "Trips/../..", ".git", "Rome.md"] {
            let refused = make(inside, "New");
            assert!(
                matches!(
                    refused,
                    Err(AppErrors::Database(DatabaseError::EntryNotFound))
                ),
                "{inside}: {refused:?}"
            );
        }
        let report = files.scan();
        assert_eq!(
            (report.added, report.unchanged),
            (1, 2),
            "Trips/Rome.md alone is new"
        );
        files.append(id, "Louvre").await;
        files.write(id);
        assert_eq!(files.read("Trips/Paris.md"), "Louvre\n");
    }

    #[tokio::test]
    async fn a_renamed_report_takes_its_file_along_and_replaces_no_other() {
        let files = ReportFolder::new();
        files.put("Trips/Rome.markdown", "one\n");
        files.put("Trips/Paris.markdown", "other\n");
        files.scan();
        let id = files.id_of("Trips/Rome.markdown");
        let db = &files.temp.db;

        let taken = rename(db, id, "Paris", everyone);
        assert_eq!(module_error(&taken), Some(&ReportError::NameTaken));
        let invalid = rename(db, id, "a/b", everyone);
        assert_eq!(module_error(&invalid), Some(&ReportError::NameInvalid));
        for title in ["Milan", "MILAN", "Milan"] {
            rename(db, id, title, everyone).unwrap();
            assert_eq!(files.report(id).title, title);
            assert_eq!(
                files.names(),
                [
                    "Trips".to_string(),
                    format!("Trips/{title}.markdown"),
                    "Trips/Paris.markdown".to_string()
                ]
            );
        }
        let report = files.scan();
        assert_eq!((report.unchanged, report.moved), (2, 0));
        assert_eq!(files.read("Trips/Paris.markdown"), "other\n");
        files.edit_line(id, "one", "two").await;
        files.write(id);
        assert_eq!(files.read("Trips/Milan.markdown"), "two\n");
    }

    #[test]
    fn two_renames_that_swap_names_at_once_both_end() {
        let files = ReportFolder::new();
        files.put("a.md", "a\n");
        files.put("b.md", "b\n");
        files.scan();
        let (a, b) = (files.id_of("a.md"), files.id_of("b.md"));
        std::thread::scope(|scope| {
            for (id, title) in [(a, "b"), (b, "a")] {
                let db = &files.temp.db;
                scope.spawn(move || {
                    for _ in 0..50 {
                        let taken = rename(db, id, title, everyone);
                        assert_eq!(module_error(&taken), Some(&ReportError::NameTaken));
                    }
                });
            }
        });
        assert_eq!(files.names(), ["a.md", "b.md"]);
        assert_eq!(
            (files.read("a.md"), files.read("b.md")),
            ("a\n".into(), "b\n".into())
        );
    }

    #[tokio::test]
    async fn a_deleted_report_takes_its_file_with_it_and_a_refusal_neither() {
        let files = ReportFolder::new();
        files.put("Rome.md", "one\n");
        files.put("Paris.md", "two\n");
        files.scan();
        let id = files.id_of("Rome.md");
        let refused = delete(&files.temp.db, id, |_, _| {
            Err(ReportError::NotCreator.into())
        });
        assert_eq!(module_error(&refused), Some(&ReportError::NotCreator));
        assert_eq!(files.names(), ["Paris.md", "Rome.md"]);

        delete(&files.temp.db, id, everyone).unwrap();
        assert_eq!(files.names(), ["Paris.md"]);
        let report = files.scan();
        assert_eq!((report.added, report.unchanged), (0, 1));
    }

    #[tokio::test]
    async fn reports_without_a_folder_become_files_once_their_library_has_one() {
        let files = ReportFolder::new();
        let taken = files.put("Trip.md", "someone else's\n");
        files.sql(|conn| {
            conn.execute("UPDATE directories SET library_id = NULL", [])
                .unwrap();
        });
        let mut ids = Vec::new();
        for title in ["Trip", "a/b: c?", "...", "Empty"] {
            let db = Arc::clone(&files.temp.db);
            let made = reports::create(
                db,
                files.user,
                files.library,
                title,
                None,
                ReportKind::Markdown,
            );
            ids.push(made.await.unwrap().id);
        }
        for id in &ids[..3] {
            files.append(*id, "text").await;
        }
        files.write_all();
        assert_eq!(files.names(), ["Trip.md"], "no folder yet");

        files.sql(|conn| {
            conn.execute("UPDATE directories SET library_id = ?1", [files.library])
                .unwrap();
        });
        files.write_all();
        assert_eq!(
            files.names(),
            ["Empty.md", "Trip (2).md", "Trip.md", "_.md", "a_b_ c_.md"]
        );
        assert_eq!(fs::read(&taken).unwrap(), b"someone else's\n");
        assert_eq!(files.read("Trip (2).md"), "text\n");
        assert_eq!(files.report(ids[0]).title, "Trip (2)");
        assert_eq!(files.read("Empty.md"), "");
        let report = files.scan();
        assert_eq!((report.added, report.unchanged), (1, 4));
    }

    #[tokio::test]
    async fn a_name_meant_for_a_report_that_another_file_took_is_left_to_it() {
        let files = ReportFolder::new();
        files.put("Keep.md", "");
        let db = Arc::clone(&files.temp.db);
        files.sql(|conn| {
            conn.execute("UPDATE directories SET library_id = NULL", [])
                .unwrap();
        });
        let id = reports::create(
            db,
            files.user,
            files.library,
            "Trip",
            None,
            ReportKind::Markdown,
        )
        .await
        .unwrap()
        .id;
        files.append(id, "mine").await;
        files.sql(|conn| {
            conn.execute("UPDATE directories SET library_id = ?1", [files.library])
                .unwrap();
        });
        place(&files.temp.db, id, &files.report(id), &files.folder()).unwrap();
        files.put("Trip.md", "theirs\n");
        files.write(id);
        assert_eq!(files.read("Trip.md"), "theirs\n");
        assert_eq!(files.read("Trip (2).md"), "mine\n");
        files.scan();
        assert_eq!(files.text(files.id_of("Trip.md")), ["theirs"]);
        assert_eq!(files.text(id), ["mine"]);
    }

    #[tokio::test]
    async fn edits_of_two_devices_and_the_file_at_once_lose_nothing() {
        let files = ReportFolder::new();
        let path = files.put("Trip.md", "start\n");
        files.scan();
        let id = files.id_of("Trip.md");
        let start = files.line(id, "start");
        for round in 0..40 {
            let ops = ["a", "b"].map(|device| SentOp {
                id: format!("{device}{round}"),
                op: insert(
                    &format!("{device}-{round}"),
                    Some(&start),
                    &format!("{device} {round}"),
                ),
            });
            let batch = EditBatch {
                based_on: 0,
                ops: ops.into(),
            };
            let db = Arc::clone(&files.temp.db);
            let sent = reports::apply(db, OpenReports::default(), files.user, id, batch);
            let db = Arc::clone(&files.temp.db);
            let writing = tokio::task::spawn_blocking(move || write(&db, id).unwrap());
            sent.await.unwrap();
            writing.await.unwrap();
            let mut text = fs::read_to_string(&path).unwrap();
            text.push_str(&format!("file {round}\n"));
            fs::write(&path, text).unwrap();
            if round % 3 == 0 {
                files.scan();
            }
        }
        files.scan();
        files.write(id);
        let text = files.text(id);
        assert_eq!(
            fs::read_to_string(&path)
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            text
        );
        for round in 0..40 {
            for who in ["a", "b", "file"] {
                let line = format!("{who} {round}");
                let times = text.iter().filter(|text| **text == line).count();
                assert_eq!(times, 1, "{line}");
            }
        }
    }
}
