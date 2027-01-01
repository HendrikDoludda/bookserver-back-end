//! Books' scanner: each folder the core hands it walked once, each book file, image folder and
//! folder of tracks in it stored in a transaction of its own, and what couldn't be read or stored
//! reported.

use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs, mem,
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

use blake3::Hasher;
use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::{Connection, ToSql};
use tracing::{info, warn};
use walkdir::WalkDir;

use crate::audio_tracks;
use crate::book_pages;
use crate::data_models::book_models::{
    BookDatabaseColumns, BookFormat, BookLanguage, BookMetadata, BookSeriesMetadata, HandEdited,
    HandField, ParsedName, SeriesLibraryConnection, UNKNOWN_AUTHOR,
};
use crate::database_related_scripts::db_books;
use crate::database_related_scripts::db_checkpoints;
use crate::scanner::comic_info;
use crate::scanner::file_details::{self, FileDetails, Wanted};
use crate::scanner::pdf_helpers::{PdfHelpers, PdfReaders};
use bookserver_core::data_models::models::{Directory, QuerySeparator, WithId};
use bookserver_core::data_models::scan_model::{
    ScanFailure, ScanProblem, ScanProgress, ScanReport,
};
use bookserver_core::db::{checked_unix_time, Database};
use bookserver_core::error_types::{AppErrors, DatabaseError};
use bookserver_core::scanner::cover_image_retriever::Covers;
use bookserver_core::scanner::found_files::{
    file_fingerprint, hash_files, root_problem, Contents, ScanContext,
};
use bookserver_core::scanner::heartbeat::Heartbeat;
use bookserver_core::scanner::lock;
use bookserver_core::scanner::measure::Measure;
use bookserver_core::scanner::read_ahead::{read_ahead, threads_for};
use bookserver_core::scanner::scan::{self, is_hidden, match_key, ScanTarget};

/// Which details the scan reads from a book's file: 1 its title, author and description, 2 also
/// its length and reading direction, and its cover tried once, 3 an EPUB's length without what
/// its spine marks outside the reading order, 4 an audio book's tags, narrator, length and cover.
/// A stored book read by an older version has its file read once more, without hashing it; raised
/// whenever the scan reads more.
const DETAILS_VERSION: i64 = 4;

// Filename patterns, compiled once on first use and then reused.
// A keyword and its number may be joined by nothing, a space, `.`, `-` or — for a keyword of two
// letters or more — `. `: `v01`, `vol 3`, `vol.3`, `v-3`, `Vol. 3`. A lone letter takes no `. `:
// `c. 1920` is circa 1920, not chapter 1920.
static VOLUME_REGEX: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\b(?:v[ .-]?|(?:vol|volume|book)(?:\. |[ .-])?)(\d+)\b").unwrap()
});

// A chapter may be a decimal one: `c01.5` lies between chapters 1 and 2.
static CHAPTER_REGEX: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)\b(?:c[ .-]?|(?:ch|chap|chapter)(?:\. |[ .-])?)(\d+(?:\.\d+)?)\b").unwrap()
});

static PAGE_REGEX: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\b(?:p[ .-]?|(?:pa|page)(?:\. |[ .-])?)(\d+)\b").unwrap());

// A comic's issue: `Saga #12`. Only after a space or at the start, so `C# 10` names no issue; a
// decimal one — `#12.1`, an extra between two issues — is no volume's number.
static ISSUE_REGEX: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?:^|\s)#\s?(\d+(?:\.\d+)?)\b").unwrap());

// Up to three digits: a fourth makes it a year — `Radio-Craft August 1936` — not a volume.
static TRAILING_NUMBER_REGEX: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s(\d{1,3})\s*$").unwrap());

// Tags in brackets — `[Group]`, `(Digital)`, `{HQ}` — say who made a file, not what it is.
static TAG_REGEX: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\[[^\]]*\]|\([^)]*\)|\{[^}]*\}").unwrap());

// `v`, `c`, `p` and `book` also end ordinary words — `bleach12`, `notebook2` — so only the long
// markers are cut out of a run-together name.
static RUN_TOGETHER_MARKER_REGEX: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)(?:volume|vol|chapter)\d").unwrap());

/// Scans `targets` — books' folders of the scan, as [`scan::Scanner::scan`] hands them over — and
/// answers what it did and where its time went, once its last book is written. `progress` hears
/// how many books the walk found, then how far the scan got after each book. `heartbeat` hears
/// every step; once the worker gives up on the scan, it writes nothing more. A PDF's cover and
/// pages are read by `pdf_helpers`, started for this scan. Up to `threads` threads read books at once, while this one
/// stores them in the order the walk found them.
#[allow(
    clippy::too_many_arguments,
    reason = "each is a separate piece of the scan; grouping them would only name the group"
)]
pub fn scan(
    db: &Database,
    covers: &Covers,
    pdf_helpers: &PdfHelpers,
    targets: &[ScanTarget],
    full: bool,
    threads: usize,
    heartbeat: &Heartbeat,
    progress: &mut dyn FnMut(ScanProgress),
) -> Result<ScanReport, AppErrors> {
    let started = Instant::now();
    let measure = Measure::default();
    let targets = book_targets(targets);
    // Every folder is walked before any book is read, so the progress knows how many there are.
    let walks: Vec<Walk> = measure.time(&measure.walk, || {
        targets
            .iter()
            .map(|target| {
                heartbeat.in_directory(target.directory_id, &target.root);
                walk(&target.root, &target.folder, heartbeat)
            })
            .collect()
    });
    let found = walks.iter().map(|walk| walk.books.len()).sum();
    progress(ScanProgress {
        found,
        ..ScanProgress::default()
    });
    let mut context = ScanContext::default();
    for (target, walk) in targets.iter().zip(&walks) {
        let found = walk.books.iter().map(|book| book.path.as_path());
        context.add(target, found, &walk.problems);
    }
    let scanning = Scanning {
        db,
        covers,
        pdfs: &pdf_helpers.for_scan(),
        context: &context,
        heartbeat,
        measure: &measure,
        looking_up: Mutex::new(()),
    };
    let mut report = ScanReport::default();
    // The series that moved books left: those left without books go at the end.
    let mut left = BTreeSet::new();
    for (target, walk) in targets.iter().zip(walks) {
        let directory_id = target.directory_id;
        heartbeat.in_directory(directory_id, &target.root);
        measure.read_by(threads_for(threads, walk.books.len()));
        record(
            &mut report,
            directory_id,
            &target.root,
            walk,
            threads,
            |book| scanning.read(book),
            // Told by this thread alone: a stalled scan is stuck at the book it waits for.
            |book| heartbeat.at(&book.path),
            |book, read| {
                if heartbeat.given_up() {
                    return Err(ScanProblem::Stalled);
                }
                let storing = Instant::now();
                let stored = read
                    .outcome
                    .and_then(|outcome| scanning.store(directory_id, book, outcome));
                measure.book(
                    directory_id,
                    &target.root,
                    &book.path,
                    book.format.as_str(),
                    read.size,
                    read.took + storing.elapsed(),
                );
                if let Ok(Stored::Moved(Some(series)) | Stored::Updated(Some(series))) = stored {
                    left.insert(series);
                }
                stored
            },
            |report| {
                progress(ScanProgress {
                    found,
                    added: report.added,
                    updated: report.updated,
                    unchanged: report.unchanged,
                    moved: report.moved,
                    failed: report.failures.len(),
                })
            },
        );
    }
    heartbeat.beat();
    report.removed = scanning.transaction(|conn| {
        let mut removed = remove_lost(conn, &context, &mut left)?;
        if full {
            removed += remove_unplaced(conn, &mut left)?;
        }
        remove_emptied(conn, &left)?;
        Ok(removed)
    })?;
    report.measures = measure.finish();
    log_ended(&report, found, started.elapsed());
    Ok(report)
}

/// The log line a scan that ran to its end leaves: what it did, and where its time went.
fn log_ended(report: &ScanReport, found: usize, took: Duration) {
    let measures = &report.measures;
    // A scan that found nothing may end within the clock's resolution.
    let books_per_second = found as f64 / took.as_secs_f64().max(0.001);
    info!(
        "a scan of {found} books ended in {took:.1?}: {} added, {} updated, {} unchanged, {} moved, \
         {} removed, {} failed; walk {} ms, hash {} ms ({:.1} MB), details and covers {} ms, \
         store {} ms, read by {} threads; {books_per_second:.1} books/s",
        report.added,
        report.updated,
        report.unchanged,
        report.moved,
        report.removed,
        report.failures.len(),
        measures.walk_ms,
        measures.hash_ms,
        measures.bytes_hashed as f64 / 1_000_000.0,
        measures.details_ms,
        measures.store_ms,
        measures.threads,
    );
}

/// `targets`, each disc folder replaced by the book it is a disc of.
fn book_targets(targets: &[ScanTarget]) -> Vec<ScanTarget> {
    let mut books: Vec<ScanTarget> = Vec::new();
    for target in targets {
        let folder =
            book_of_disc(&target.root, &target.folder).unwrap_or_else(|| target.folder.clone());
        // Two discs of one book name it twice, and a book walked twice is stored twice.
        if !books.iter().any(|book| book.folder == folder) {
            books.push(ScanTarget {
                folder,
                ..target.clone()
            });
        }
    }
    books
}

/// The book `folder` is a disc of, when it is one inside `root`: a scan of the disc alone would make
/// it a book of its own.
fn book_of_disc(root: &Path, folder: &Path) -> Option<PathBuf> {
    let name = folder.file_name()?.to_str()?;
    let book = folder.parent()?;
    let is_disc = bookserver_audio::is_disc_name(name)
        && book != root
        && book.starts_with(root)
        && audio_tracks::holds_discs(book);
    is_disc.then(|| book.to_path_buf())
}

/// Deletes the rows of the available directories this scan read whose files no walk met; answers
/// how many, and adds their series to `left`.
fn remove_lost(
    conn: &Connection,
    context: &ScanContext,
    left: &mut BTreeSet<i64>,
) -> Result<usize, DatabaseError> {
    let mut removed = 0;
    for directory_id in context.available_directories() {
        for (id, path, series) in db_books::books_placed_in(conn, Some(directory_id))? {
            if context.lost(Some(directory_id), &path) {
                Database::remove_entry_with_connection::<BookMetadata>(conn, id)?;
                removed += 1;
                left.extend(series);
            }
        }
    }
    Ok(removed)
}

/// Deletes every book in no directory: its file is never served, and a full scan reached every
/// directory. Answers how many, and adds their series to `left`.
fn remove_unplaced(conn: &Connection, left: &mut BTreeSet<i64>) -> Result<usize, DatabaseError> {
    let unplaced = db_books::books_placed_in(conn, None)?;
    for (id, _, series) in &unplaced {
        Database::remove_entry_with_connection::<BookMetadata>(conn, *id)?;
        left.extend(*series);
    }
    Ok(unplaced.len())
}

/// Deletes the series of `left` that hold no book any more.
fn remove_emptied(conn: &Connection, left: &BTreeSet<i64>) -> Result<(), DatabaseError> {
    for &series_id in left {
        if db_books::books_in_series(conn, series_id)?.is_empty() {
            Database::remove_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
        }
    }
    Ok(())
}

/// A book file or an image folder that the walk found.
#[derive(Debug)]
struct Found {
    path: PathBuf,
    format: BookFormat,
}

impl Found {
    /// Its title and numbers, as [`parsed_name_at`] reads them.
    fn parsed_name(&self) -> ParsedName {
        parsed_name_at(&self.path, &self.format)
    }
}

/// The title and numbers of a book at `path` in `format`, read from its name: a file's without
/// its extension, a folder's whole — "Mr. Robot" has none to drop. A name that leaves no title —
/// `Chapter 12`, `v01` — takes the title of the nearest folder above it that has one. The walk
/// reads every book it finds through this, and an upload's preview a file not written yet.
pub(crate) fn parsed_name_at(path: &Path, format: &BookFormat) -> ParsedName {
    let name = match format {
        BookFormat::ImageComic | BookFormat::AudioFolder => path.file_name(),
        _ => path.file_stem(),
    };
    let mut parsed = parse_name(&name.unwrap_or_default().to_string_lossy());
    if parsed.title.is_empty() {
        parsed.title = path
            .ancestors()
            .skip(1)
            .filter_map(Path::file_name)
            .map(|name| parse_name(&name.to_string_lossy()).title)
            .find(|title| !title.is_empty())
            .unwrap_or_default();
    }
    parsed
}

/// What a walk found: the books, and the folders it couldn't read.
#[derive(Debug, Default)]
struct Walk {
    books: Vec<Found>,
    problems: Vec<(PathBuf, ScanProblem)>,
}

/// The book files, image folders and folders of tracks or of discs in `folder` — the directory at
/// `root`, or a folder inside it — in name order, and what couldn't be read on the way. A symlink
/// is never followed and a hidden entry never read; images or tracks lying in `root` itself make no
/// book, while a folder inside it can be one.
fn walk(root: &Path, folder: &Path, heartbeat: &Heartbeat) -> Walk {
    let mut walk = Walk::default();
    if let Some(problem) = root_problem(root) {
        walk.problems.push((root.to_path_buf(), problem));
        return walk;
    }
    let mut entries = WalkDir::new(folder)
        .min_depth(if folder == root { 1 } else { 0 })
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|entry| !is_hidden(entry.file_name()));
    // The discs of the books of discs met so far, each passed over once the walk reaches it.
    let mut discs: Vec<PathBuf> = Vec::new();
    while let Some(entry) = entries.next() {
        let entry = match entry {
            Ok(entry) => {
                heartbeat.at(entry.path());
                entry
            }
            Err(error) => {
                heartbeat.beat();
                warn!("part of the directory {root:?} can't be read: {error}");
                let path = error.path().unwrap_or(root).to_path_buf();
                walk.problems.push((path, ScanProblem::FolderUnreadable));
                continue;
            }
        };
        // The entry's own type — `walkdir` follows no symlink: what one leads to may lie outside
        // the directory, and a book read there would show its page 1 as a cover.
        let kind = entry.file_type();
        let format = if kind.is_dir() {
            if let Some(at) = discs.iter().position(|disc| disc == entry.path()) {
                // A disc's tracks are its book's, never a book of their own.
                discs.swap_remove(at);
                entries.skip_current_dir();
                continue;
            }
            // Tracks first: the images of a folder of tracks are its cover, not pages.
            if audio_tracks::holds_tracks(entry.path()) {
                Some(BookFormat::AudioFolder)
            } else {
                let book_discs = audio_tracks::disc_folders(entry.path()).unwrap_or_default();
                if book_discs.is_empty() {
                    book_pages::holds_pages(entry.path()).then_some(BookFormat::ImageComic)
                } else {
                    discs.extend(book_discs);
                    Some(BookFormat::AudioFolder)
                }
            }
        } else if kind.is_file() {
            book_format(entry.path())
        } else {
            None
        };
        if let Some(format) = format {
            walk.books.push(Found {
                path: entry.into_path(),
                format,
            });
        }
    }
    walk
}

/// The format of a book file, by its extension in any case.
pub(crate) fn book_format(path: &Path) -> Option<BookFormat> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "pdf" => Some(BookFormat::Pdf),
        "epub" => Some(BookFormat::Epub),
        "cbz" => Some(BookFormat::Cbz),
        "m4b" => Some(BookFormat::Audio),
        _ => None,
    }
}

/// How a found book left the scan.
#[derive(Debug, PartialEq)]
enum Stored {
    /// Stored as a new book.
    Added,
    /// Read again — its file changed, or a detail or a cover came at last — or its name parses
    /// differently now; with the series it left, if it left one.
    Updated(Option<i64>),
    /// Left as it was, or only its fingerprint renewed or its details found to hold nothing new.
    Unchanged,
    /// A row whose file this scan lost took it over; with the series that row left, if it left one.
    Moved(Option<i64>),
}

/// Adds the walk's problems to `report`, then has its books read with `read` on up to `threads`
/// threads and stored one at a time with `store`, in the walk's order, telling `waiting` each book
/// before it is waited for and `after_each` the report so far. A book that fails — or makes a
/// library reading it panic — costs that book only.
#[allow(
    clippy::too_many_arguments,
    reason = "each is a separate piece of the scan; grouping them would only name the group"
)]
fn record<R: Send>(
    report: &mut ScanReport,
    directory_id: i64,
    root: &Path,
    walk: Walk,
    threads: usize,
    read: impl Fn(&Found) -> R + Sync,
    waiting: impl FnMut(&Found),
    mut store: impl FnMut(&Found, R) -> Result<Stored, ScanProblem>,
    mut after_each: impl FnMut(&ScanReport),
) {
    let failure = |path: &Path, problem| ScanFailure::at(directory_id, root, path, problem);
    for (path, problem) in walk.problems {
        report.failures.push(failure(&path, problem));
    }
    after_each(report);
    let store = |found: &Found, read: thread::Result<R>| {
        let outcome = read
            .and_then(|read| panic::catch_unwind(AssertUnwindSafe(|| store(found, read))))
            .unwrap_or_else(|_| {
                warn!("reading {:?} panicked; the scan goes on", found.path);
                Err(ScanProblem::Panicked)
            });
        match outcome {
            Ok(Stored::Added) => report.added += 1,
            Ok(Stored::Updated(_)) => report.updated += 1,
            Ok(Stored::Unchanged) => report.unchanged += 1,
            Ok(Stored::Moved(_)) => report.moved += 1,
            Err(problem) => report.failures.push(failure(&found.path, problem)),
        }
        after_each(report);
    };
    read_ahead(threads, &walk.books, read, waiting, store);
}

/// What the steps of one scan share: its threads', which read books, and its writer's, the one
/// thread that stores them.
struct Scanning<'a> {
    db: &'a Database,
    covers: &'a Covers,
    pdfs: &'a PdfReaders<'a>,
    context: &'a ScanContext,
    heartbeat: &'a Heartbeat,
    measure: &'a Measure,
    /// Held by a thread while it looks books up: together the threads take one of the pool's few
    /// connections, and leave the others to requests.
    looking_up: Mutex<()>,
}

/// What a thread read of a found book, and what reading it took.
struct ReadBook {
    outcome: Result<Read, ScanProblem>,
    size: Option<u64>,
    took: Duration,
}

/// What is to be stored of a found book.
enum Read {
    New(Box<NewBook>),
    Known(Box<KnownBook>),
}

/// A book no row has the path of.
struct NewBook {
    fingerprint: Option<String>,
    contents: Contents,
    parsed: ParsedName,
    /// `None` when it looked moved: its row then keeps what it has.
    pages: Option<(FileDetails, Option<String>)>,
}

/// A stored book, and what its file changes of its row.
struct KnownBook {
    stored: WithId<BookMetadata>,
    changes: Changes,
    parsed: ParsedName,
    reparsed: bool,
}

impl Scanning<'_> {
    /// Reads `found` as far as it goes without writing a row: on any thread, in any order.
    fn read(&self, found: &Found) -> ReadBook {
        let started = Instant::now();
        let mut size = None;
        let outcome = if self.heartbeat.given_up() {
            Err(ScanProblem::Stalled)
        } else {
            self.read_found(found, &mut size)
        };
        ReadBook {
            outcome,
            size,
            took: started.elapsed(),
        }
    }

    fn read_found(&self, found: &Found, size: &mut Option<u64>) -> Result<Read, ScanProblem> {
        let file_path = found.path.to_string_lossy().into_owned();
        // Taken before the file is read: a change while it is read then shows at the next scan.
        let fingerprint = fingerprint(found);
        let stored = {
            let _turn = lock(&self.looking_up);
            self.measure.time(&self.measure.store, || {
                self.db.search_for_single_row_with_id::<BookMetadata>(
                    &[BookDatabaseColumns::FilePath],
                    &[&file_path],
                    QuerySeparator::And,
                )
            })
        }
        .map_err(|_| ScanProblem::StoreFailed)?;
        Ok(match stored {
            Some(stored) => {
                *size = stored.data.file_size;
                Read::Known(Box::new(self.read_known(
                    found,
                    stored,
                    fingerprint,
                    size,
                )?))
            }
            None => Read::New(Box::new(self.read_new(found, fingerprint, size)?)),
        })
    }

    /// Reads a new book: its hash, then — unless it looks moved — its details and cover in one more
    /// read.
    fn read_new(
        &self,
        found: &Found,
        fingerprint: Option<String>,
        size: &mut Option<u64>,
    ) -> Result<NewBook, ScanProblem> {
        let contents = self.contents(found, size)?;
        let rows = {
            let _turn = lock(&self.looking_up);
            self.rows_with(&contents.hash)
        };
        let moved = rows
            .and_then(|rows| self.moved_from(rows))
            .map_err(|_| ScanProblem::StoreFailed)?;
        let pages = match moved {
            Some(_) => None,
            None => Some(self.details_and_cover(found, &contents.hash)?),
        };
        Ok(NewBook {
            fingerprint,
            contents,
            parsed: found.parsed_name(),
            pages,
        })
    }

    /// Reads what changed of the stored book: one whose fingerprint is unchanged isn't read, one
    /// only touched takes its new fingerprint and time, and one changed its new contents. The
    /// details its file states — title, author, description, narrator — are read on any change,
    /// each filling only while the book has none, so one set by hand or a provider stays; the facts
    /// of its contents — its length, reading direction and a cover it lacks — only when its hash
    /// changed. A book whose `details_version` is below `DETAILS_VERSION` has all of them read once
    /// more, without hashing its file.
    fn read_known(
        &self,
        found: &Found,
        stored: WithId<BookMetadata>,
        fingerprint: Option<String>,
        size: &mut Option<u64>,
    ) -> Result<KnownBook, ScanProblem> {
        let book = &stored.data;
        let mut changes = Changes::default();
        let stale = book.details_version < DETAILS_VERSION;
        let unchanged =
            fingerprint.is_some() && fingerprint == book.fingerprint && book.file_hash.is_some();
        let mut hash = book.file_hash.clone().unwrap_or_default();
        let mut renewed = false;
        if !unchanged {
            let contents = self.contents(found, size)?;
            changes.set(
                BookDatabaseColumns::LastModified,
                contents.modified.and_then(checked_unix_time),
            );
            changes.set(BookDatabaseColumns::Fingerprint, fingerprint);
            if book.file_hash.as_ref() != Some(&contents.hash) {
                renewed = true;
                changes.set(BookDatabaseColumns::FileHash, contents.hash.clone());
                changes.set(
                    BookDatabaseColumns::FileSize,
                    contents.size.map(|size| size as i64),
                );
            }
            hash = contents.hash;
        }
        if !unchanged || stale {
            let facts = renewed || stale;
            // Covers are named by the hash: new contents need a cover of their own.
            let cover_wanted = facts && (renewed || book.cover_image.is_none());
            let (details, cover) = self.details(found, &hash, facts, cover_wanted)?;
            fill(&mut changes, book, &details);
            if facts {
                changes.replace(
                    BookDatabaseColumns::ReadingDirection,
                    &book.reading_direction,
                    details.reading_direction,
                );
                if details.measured || renewed {
                    changes.replace(
                        BookDatabaseColumns::PageCount,
                        &book.page_count,
                        details.page_count,
                    );
                    changes.replace(
                        BookDatabaseColumns::WordCount,
                        &book.word_count,
                        details.word_count,
                    );
                    changes.replace(
                        BookDatabaseColumns::DurationMs,
                        &book.duration_ms,
                        details.duration_ms,
                    );
                }
                // A PDF read without PDFium stays unstamped, so its length comes once PDFium is
                // there.
                let version = if details.measured { DETAILS_VERSION } else { 0 };
                changes.replace(
                    BookDatabaseColumns::DetailsVersion,
                    &book.details_version,
                    version,
                );
            }
            if cover_wanted {
                changes.replace(BookDatabaseColumns::CoverImage, &book.cover_image, cover);
            }
        }
        let parsed = found.parsed_name();
        let reparsed = parses_differently(&parsed, book);
        if reparsed {
            set_parsed(&mut changes, &parsed, &book.hand_edited);
        }
        Ok(KnownBook {
            stored,
            changes,
            parsed,
            reparsed,
        })
    }

    /// Stores what was read of `found`, on the scan's one writing thread: as a new book of the
    /// directory — or as a moved one, in the row whose file the scan shows lost — or in its stored
    /// row.
    fn store(&self, directory_id: i64, found: &Found, read: Read) -> Result<Stored, ScanProblem> {
        match read {
            Read::New(book) => self.add(directory_id, found, *book),
            Read::Known(book) => self.refresh(directory_id, found, *book),
        }
    }

    /// Stores `found` as a new book of the directory: in the row of a book it is a moved copy of,
    /// else in a new one. One transaction finds or makes its series and inserts it, so a failure
    /// leaves neither behind.
    fn add(&self, directory_id: i64, found: &Found, new: NewBook) -> Result<Stored, ScanProblem> {
        let file_path = found.path.to_string_lossy().into_owned();
        let NewBook {
            fingerprint,
            contents,
            parsed,
            pages,
        } = new;
        // Asked again, in the walk's order: of two copies of a lost book, the first takes its row.
        let moved = self
            .rows_with(&contents.hash)
            .and_then(|rows| self.moved_from(rows))
            .map_err(|_| ScanProblem::StoreFailed)?;
        if let Some((id, old_path)) = moved {
            let place = Place {
                directory_id,
                found,
                file_path: &file_path,
                fingerprint: &fingerprint,
            };
            if let Some(stored) = self.take_over(id, &old_path, &place, &contents, &parsed)? {
                return Ok(stored);
            }
        }
        let (details, cover_image) = match pages {
            Some(pages) => pages,
            None => self.details_and_cover(found, &contents.hash)?,
        };
        let mut book = BookMetadata {
            title: parsed.title,
            display_title: details.title,
            author: details.author.unwrap_or_else(|| UNKNOWN_AUTHOR.to_string()),
            format: found.format.clone(),
            tags: vec![],
            description: details.description,
            file_path,
            language: BookLanguage::Other("Unknown".to_string()),
            page_count: details.page_count,
            word_count: details.word_count,
            duration_ms: details.duration_ms,
            narrator: details.narrator,
            cover_image,
            series: None,
            volume_number: parsed.volume_number,
            chapter_number: parsed.chapter_number,
            page_number: parsed.page_number,
            file_hash: Some(contents.hash),
            last_modified: contents.modified,
            file_size: contents.size,
            reading_direction: details.reading_direction,
            directory_id: Some(directory_id),
            fingerprint,
            details_version: if details.measured { DETAILS_VERSION } else { 0 },
            hand_edited: HandEdited::default(),
        };
        self.transaction(move |conn| {
            // Another scan may have stored it since it was read.
            let stored = Database::search_for_single_row_with_connection::<BookMetadata>(
                conn,
                &[BookDatabaseColumns::FilePath],
                &[&book.file_path],
                QuerySeparator::And,
            )?;
            if stored.is_some() {
                return Ok(Stored::Unchanged);
            }
            book.series = Some(series_for(conn, &book.title, &book.format, directory_id)?);
            Database::insert_with_connection(conn, &book)?;
            Ok(Stored::Added)
        })
        .map_err(|_| ScanProblem::StoreFailed)
    }

    /// The rows of the books whose contents hash to `hash`, as `(id, stored path, directory)`.
    fn rows_with(&self, hash: &str) -> Result<Vec<(i64, String, Option<i64>)>, AppErrors> {
        self.measure.time(&self.measure.store, || {
            self.db
                .read_now(|conn| Ok(db_books::books_with_hash(conn, hash)?))
        })
    }

    /// The one of `rows` a new file with their contents takes over, as `(id, stored path)`: one
    /// whose file this scan lost, or — outside the scan — one whose file is gone while its directory
    /// is still there, so a copy elsewhere never takes an unplugged drive's book.
    fn moved_from(
        &self,
        rows: Vec<(i64, String, Option<i64>)>,
    ) -> Result<Option<(i64, String)>, AppErrors> {
        for (id, path, directory_id) in rows {
            if self.context.gone(self.db, directory_id, &path)? {
                return Ok(Some((id, path)));
            }
        }
        Ok(None)
    }

    /// Moves the row `id`, stored at `old_path`, to `place`: the same id — so the same reading state
    /// — with the new path, directory, name and numbers but those set by hand, in the series its
    /// name finds in that directory. `None` when the row changed since it was picked.
    fn take_over(
        &self,
        id: i64,
        old_path: &str,
        place: &Place,
        contents: &Contents,
        parsed: &ParsedName,
    ) -> Result<Option<Stored>, ScanProblem> {
        self.transaction(|conn| {
            let row = match Database::get_entry_with_connection::<BookMetadata>(conn, id) {
                Ok(row) => row,
                Err(DatabaseError::EntryNotFound) => return Ok(None),
                Err(error) => return Err(error.into()),
            };
            if row.file_path != old_path {
                return Ok(None);
            }
            let series = series_for(conn, &parsed.title, &place.found.format, place.directory_id)?;
            if row.series != Some(series) {
                db_checkpoints::cut_links_of(conn, id)?;
            }
            let mut changes = Changes::default();
            changes.set(BookDatabaseColumns::FilePath, place.file_path.to_string());
            changes.set(BookDatabaseColumns::DirectoryId, place.directory_id);
            changes.set(
                BookDatabaseColumns::Format,
                place.found.format.as_str().to_string(),
            );
            set_parsed(&mut changes, parsed, &row.hand_edited);
            changes.set(BookDatabaseColumns::Series, series);
            changes.set(BookDatabaseColumns::Fingerprint, place.fingerprint.clone());
            changes.set(
                BookDatabaseColumns::LastModified,
                contents.modified.and_then(checked_unix_time),
            );
            changes.apply(conn, id)?;
            Ok(Some(Stored::Moved(row.series.filter(|old| *old != series))))
        })
        .map_err(|_| ScanProblem::StoreFailed)
    }

    /// Writes what `known` changes of its row, under the same id. A name that parses differently
    /// than when it was stored — the rules changed since — gives the book its new title and numbers,
    /// in the series of `directory_id` that title finds; a number set by hand neither counts as
    /// parsing differently nor changes. A change the row no longer allows when it is written — a
    /// field filled or set by hand meanwhile — is left out.
    fn refresh(
        &self,
        directory_id: i64,
        found: &Found,
        known: KnownBook,
    ) -> Result<Stored, ScanProblem> {
        let KnownBook {
            stored,
            mut changes,
            parsed,
            reparsed,
        } = known;
        let book = &stored.data;
        if changes.is_empty() {
            return Ok(Stored::Unchanged);
        }
        self.transaction(|conn| {
            let row = match Database::get_entry_with_connection::<BookMetadata>(conn, stored.id) {
                Ok(row) => row,
                Err(DatabaseError::EntryNotFound) => return Ok(Stored::Unchanged),
                Err(error) => return Err(error.into()),
            };
            // Another write stored this file meanwhile, and what it read stands.
            if row.file_path != book.file_path || row.fingerprint != book.fingerprint {
                return Ok(Stored::Unchanged);
            }
            changes.retain(|column| still_holds(column, book, &row));
            let mut left = None;
            if reparsed {
                let series = series_for(conn, &parsed.title, &found.format, directory_id)?;
                if row.series != Some(series) {
                    db_checkpoints::cut_links_of(conn, stored.id)?;
                }
                changes.set(BookDatabaseColumns::Series, series);
                left = row.series.filter(|old| *old != series);
            }
            if !changes.is_empty() {
                changes.apply(conn, stored.id)?;
            }
            Ok(if changes.updates() {
                Stored::Updated(left)
            } else {
                Stored::Unchanged
            })
        })
        .map_err(|_| ScanProblem::StoreFailed)
    }

    /// What `found`'s file holds ([`read_contents`]), its time counted as hashing, its size told to
    /// `size`.
    fn contents(&self, found: &Found, size: &mut Option<u64>) -> Result<Contents, ScanProblem> {
        let contents = self.measure.time(&self.measure.hash, || {
            read_contents(found, self.heartbeat, self.measure)
        })?;
        *size = contents.size;
        Ok(contents)
    }

    /// What a new book's file states and holds, and the name of its cover's file.
    fn details_and_cover(
        &self,
        found: &Found,
        hash: &str,
    ) -> Result<(FileDetails, Option<String>), ScanProblem> {
        self.details(found, hash, true, true)
    }

    /// What `found`'s file states, with the `facts` of its contents if wanted; and, if `cover` is,
    /// the name of the cover file of the contents that hash to `hash`, written unless it is there.
    /// `FileUnreadable` when the file system failed opening or reading it, and `Panicked` when a PDF
    /// ended its helper, so the book is read again at the next scan.
    fn details(
        &self,
        found: &Found,
        hash: &str,
        facts: bool,
        cover: bool,
    ) -> Result<(FileDetails, Option<String>), ScanProblem> {
        self.measure.time(&self.measure.details, || {
            let existing = cover.then(|| self.covers.existing(hash)).flatten();
            let wanted = Wanted {
                facts,
                cover: cover && existing.is_none(),
            };
            let mut details = match found.format {
                BookFormat::Pdf => self.pdfs.read(&found.path, wanted, self.heartbeat)?,
                _ => file_details::read(&found.path, &found.format, wanted, self.heartbeat)
                    .map_err(|_| ScanProblem::FileUnreadable)?,
            };
            // Taken out: read books wait for the writer, and a picture can be large.
            let picture = details.cover.take();
            let written = existing.or_else(|| self.covers.write_picture(hash, picture.as_ref()?));
            Ok((details, written))
        })
    }

    /// A write of the scan ([`scan::transaction`]), its time counted as storing.
    fn transaction<T>(
        &self,
        operation: impl FnOnce(&Connection) -> Result<T, AppErrors>,
    ) -> Result<T, AppErrors> {
        self.measure.time(&self.measure.store, || {
            scan::transaction(self.db, self.heartbeat, operation)
        })
    }
}

/// Where a found book lies: its directory, its file, and the file's fingerprint.
struct Place<'a> {
    directory_id: i64,
    found: &'a Found,
    file_path: &'a str,
    fingerprint: &'a Option<String>,
}

/// Sets in `changes` each detail its file states that `book` lacks: its title, author,
/// description and narrator.
fn fill(changes: &mut Changes, book: &BookMetadata, details: &FileDetails) {
    if let (None, Some(title)) = (&book.display_title, &details.title) {
        changes.set(BookDatabaseColumns::DisplayTitle, Some(title.clone()));
    }
    if let (UNKNOWN_AUTHOR, Some(author)) = (book.author.as_str(), &details.author) {
        changes.set(BookDatabaseColumns::Author, author.clone());
    }
    if let (None, Some(description)) = (&book.description, &details.description) {
        changes.set(BookDatabaseColumns::Description, Some(description.clone()));
    }
    if let (None, Some(narrator)) = (&book.narrator, &details.narrator) {
        changes.set(BookDatabaseColumns::Narrator, Some(narrator.clone()));
    }
}

/// Whether `parsed`, the book's file name read now, gives it another title or number than `book`
/// holds — a number set by hand left aside.
fn parses_differently(parsed: &ParsedName, book: &BookMetadata) -> bool {
    let by_hand = |field| book.hand_edited.contains(field);
    parsed.title != book.title
        || (!by_hand(HandField::VolumeNumber) && parsed.volume_number != book.volume_number)
        || (!by_hand(HandField::ChapterNumber) && parsed.chapter_number != book.chapter_number)
        || parsed.page_number != book.page_number
}

/// Sets in `changes` the title and numbers `parsed` gives a book, but a number `by_hand` holds.
fn set_parsed(changes: &mut Changes, parsed: &ParsedName, by_hand: &HandEdited) {
    changes.set(BookDatabaseColumns::Title, parsed.title.clone());
    if !by_hand.contains(HandField::VolumeNumber) {
        changes.set(BookDatabaseColumns::VolumeNumber, parsed.volume_number);
    }
    if !by_hand.contains(HandField::ChapterNumber) {
        changes.set(BookDatabaseColumns::ChapterNumber, parsed.chapter_number);
    }
    changes.set(BookDatabaseColumns::PageNumber, parsed.page_number);
}

/// Whether the change of `column` that the scan made of `read`, the book's row as it was read,
/// still holds for `row`, the row now: a field filled or set by hand meanwhile keeps its value,
/// and the details count as read only while they are as they were read.
fn still_holds(column: &BookDatabaseColumns, read: &BookMetadata, row: &BookMetadata) -> bool {
    match column {
        BookDatabaseColumns::DisplayTitle => row.display_title.is_none(),
        BookDatabaseColumns::Author => row.author == UNKNOWN_AUTHOR,
        BookDatabaseColumns::Description => row.description.is_none(),
        BookDatabaseColumns::Narrator => row.narrator.is_none(),
        BookDatabaseColumns::VolumeNumber => !row.hand_edited.contains(HandField::VolumeNumber),
        BookDatabaseColumns::ChapterNumber => !row.hand_edited.contains(HandField::ChapterNumber),
        BookDatabaseColumns::DetailsVersion => {
            row.details_version == read.details_version
                && row.display_title == read.display_title
                && row.author == read.author
                && row.description == read.description
                && row.narrator == read.narrator
        }
        _ => true,
    }
}

/// Columns of a stored book to change, and their new values.
#[derive(Default)]
struct Changes {
    columns: Vec<BookDatabaseColumns>,
    values: Vec<Box<dyn ToSql + Send>>,
}

impl Changes {
    fn set(&mut self, column: BookDatabaseColumns, value: impl ToSql + Send + 'static) {
        self.columns.push(column);
        self.values.push(Box::new(value));
    }

    fn is_empty(&self) -> bool {
        self.columns.is_empty()
    }

    /// Sets `column` to `value` when that differs from `stored`.
    fn replace<T: ToSql + PartialEq + Send + 'static>(
        &mut self,
        column: BookDatabaseColumns,
        stored: &T,
        value: T,
    ) {
        if *stored != value {
            self.set(column, value);
        }
    }

    /// Whether they change more than the file's fingerprint and time and its details' stamp: what
    /// counts a book as updated.
    fn updates(&self) -> bool {
        self.columns.iter().any(|column| {
            !matches!(
                column,
                BookDatabaseColumns::LastModified
                    | BookDatabaseColumns::Fingerprint
                    | BookDatabaseColumns::DetailsVersion
            )
        })
    }

    /// Keeps only the changes of the columns `keep` holds to.
    fn retain(&mut self, keep: impl Fn(&BookDatabaseColumns) -> bool) {
        let columns = mem::take(&mut self.columns);
        let values = mem::take(&mut self.values);
        for (column, value) in columns.into_iter().zip(values) {
            if keep(&column) {
                self.columns.push(column);
                self.values.push(value);
            }
        }
    }

    fn apply(&self, conn: &Connection, id: i64) -> Result<usize, DatabaseError> {
        let values: Vec<&dyn ToSql> = self
            .values
            .iter()
            .map(|value| value.as_ref() as &dyn ToSql)
            .collect();
        Database::update_multiple_values_with_connection::<BookMetadata>(
            conn,
            &self.columns,
            &values,
            id,
        )
    }
}

/// What a book's file holds: its BLAKE3 hash, its size and when it last changed. An image
/// folder's hash covers its pages in page order, its size is theirs summed, and its time the
/// newest page's. Also tells `measure` the bytes it hashed.
fn read_contents(
    found: &Found,
    heartbeat: &Heartbeat,
    measure: &Measure,
) -> Result<Contents, ScanProblem> {
    let unreadable = |path: &Path, error: &dyn std::fmt::Display| {
        warn!("{path:?} can't be read: {error}");
        ScanProblem::FileUnreadable
    };
    let files = match found.format {
        BookFormat::ImageComic => book_pages::folder_pages(&found.path)
            .map_err(|error| unreadable(&found.path, &error))?,
        BookFormat::AudioFolder => audio_tracks::folder_tracks(&found.path)
            .map_err(|error| unreadable(&found.path, &error))?,
        _ => vec![found.path.clone()],
    };
    if files.is_empty() {
        return Err(unreadable(&found.path, &"its pages or tracks are gone"));
    }
    hash_files(&files, heartbeat, &mut |read| measure.hashed(read))
}

/// What `found` looks like on disk, told without opening it: a file's size and modification time
/// in nanoseconds — `last_modified` keeps whole seconds, which misses two saves within one — and a
/// folder's digest of the names, sizes and times of its files that count: an image folder's pages
/// and its `ComicInfo.xml`, a folder of tracks' tracks and its cover image, its discs' too. `None`
/// when the system can't tell, which has it read every time.
fn fingerprint(found: &Found) -> Option<String> {
    match found.format {
        BookFormat::ImageComic => Some(folder_fingerprint(counted_files(
            &found.path,
            counts_in_image_folder,
        )?)),
        BookFormat::AudioFolder => {
            let mut files = counted_files(&found.path, counts_in_folder_of_tracks)?;
            for disc in audio_tracks::disc_folders(&found.path).ok()? {
                let disc_name = disc.file_name()?.to_os_string();
                for (name, print) in counted_files(&disc, counts_in_folder_of_tracks)? {
                    let mut named = disc_name.clone();
                    named.push("/");
                    named.push(name);
                    files.push((named, print));
                }
            }
            Some(folder_fingerprint(files))
        }
        _ => file_fingerprint(&fs::metadata(&found.path).ok()?),
    }
}

fn counts_in_image_folder(name: &str) -> bool {
    book_pages::page_media_type(name).is_some() || name.eq_ignore_ascii_case(comic_info::FILE_NAME)
}

fn counts_in_folder_of_tracks(name: &str) -> bool {
    audio_tracks::is_track(name) || bookserver_audio::is_cover_image(name)
}

/// The files directly in `folder` whose name `counts`, each with its [`file_fingerprint`].
fn counted_files(folder: &Path, counts: fn(&str) -> bool) -> Option<Vec<(OsString, String)>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        if name.to_str().is_some_and(counts) && entry.file_type().ok()?.is_file() {
            files.push((name, file_fingerprint(&entry.metadata().ok()?)?));
        }
    }
    Some(files)
}

/// A digest of `entries`, each a file's name and its [`file_fingerprint`], in any order.
fn folder_fingerprint(mut entries: Vec<(OsString, String)>) -> String {
    entries.sort();
    let mut hasher = Hasher::new();
    for (name, print) in &entries {
        hasher.update(name.as_encoded_bytes());
        hasher.update(b"\0");
        hasher.update(print.as_bytes());
        hasher.update(b"\n");
    }
    hasher.finalize().to_hex().to_string()
}

/// The series a book titled `title` in the directory `directory_id` joins, an audio book when
/// `audio`: the one whose [`match_key`] — its own, or one a merge left it — is the title's and that
/// holds a book of the same directory and kind; none when no series does, and the book starts a
/// new one.
pub(crate) fn series_by_title(
    conn: &Connection,
    title: &str,
    audio: bool,
    directory_id: i64,
) -> Result<Option<i64>, DatabaseError> {
    db_books::series_of_directory_by_match_key(conn, directory_id, &match_key(title), audio)
}

/// The series a book titled `title` of `format` joins: [`series_by_title`]'s, else a new one named
/// as found and put into the directory's library, if it has one. A failing lookup fails the book,
/// as "none" would make a second series.
fn series_for(
    conn: &Connection,
    title: &str,
    format: &BookFormat,
    directory_id: i64,
) -> Result<i64, DatabaseError> {
    if let Some(id) = series_by_title(conn, title, format.is_audio(), directory_id)? {
        return Ok(id);
    }
    let key = match_key(title);
    // Read here rather than when the scan started: the library may have been deleted since, and
    // linking to it would fail the book.
    let directory = Database::get_entry_with_connection::<Directory>(conn, directory_id)?;
    let id = Database::insert_with_connection(
        conn,
        &BookSeriesMetadata {
            name: title.to_string(),
            match_key: key,
            description: None,
            cover_image: None,
            start_release_year: None,
            end_release_year: None,
            is_sensitive: false,
            hand_edited: HandEdited::default(),
        },
    )?;
    if let Some(library_id) = directory.library_id {
        Database::insert_with_connection(
            conn,
            &SeriesLibraryConnection {
                series_id: id,
                library_id,
            },
        )?;
    }
    Ok(id)
}

/// Splits a name like `[Group] My_Series v02 c13.5` into a clean title plus the volume / chapter /
/// page numbers found in it — an issue's `#12` is its volume; bracketed tags leave the title. The
/// title ends at the first marker —
/// in `Berserk v01 The Black Swordsman` what follows names the volume, not the series. A name
/// without one may end in its volume's bare number: `Picture book 2`. A name without any separator
/// is first split where its words meet: `BerserkV02`.
fn parse_name(name: &str) -> ParsedName {
    // `\b` counts `_` as a letter: as a space, it lets `Berserk_v01` show its volume.
    let name = TAG_REGEX.replace_all(name, " ").replace('_', " ");
    // A name with a separator already shows where its words are; only one without any is guessed at.
    let name = if is_run_together(&name) {
        split_run_together(&name)
    } else {
        name
    };
    let number = |regex: &Regex| {
        regex
            .captures(&name)
            .and_then(|captures| captures.get(1))
            .map(|number| number.as_str().to_string())
    };
    let mut volume = number(&VOLUME_REGEX)
        .or_else(|| number(&ISSUE_REGEX))
        .and_then(|number| number.parse().ok());
    let chapter = number(&CHAPTER_REGEX).and_then(|number| number.parse().ok());
    let page = number(&PAGE_REGEX).and_then(|number| number.parse().ok());

    let first_marker = [&*VOLUME_REGEX, &*ISSUE_REGEX, &*CHAPTER_REGEX, &*PAGE_REGEX]
        .into_iter()
        .filter_map(|regex| regex.find(&name))
        .map(|marker| marker.start())
        .min();
    let mut title = first_marker
        .map(|start| clean_title(&name[..start]))
        .unwrap_or_default();
    if title.is_empty() {
        title = clean_title(&PAGE_REGEX.replace_all(
            &CHAPTER_REGEX.replace_all(
                &ISSUE_REGEX.replace_all(&VOLUME_REGEX.replace_all(&name, ""), ""),
                "",
            ),
            "",
        ));
    }
    if first_marker.is_none() {
        if let Some(captures) = TRAILING_NUMBER_REGEX.captures(&name) {
            let before = clean_title(&name[..captures.get(0).map_or(0, |all| all.start())]);
            if !before.is_empty() {
                volume = captures[1].parse().ok();
                title = before;
            }
        }
    }

    ParsedName {
        title,
        volume_number: volume,
        chapter_number: chapter,
        page_number: page,
    }
}

/// Whether `name`, trimmed, holds no white space and no `-`.
fn is_run_together(name: &str) -> bool {
    !name
        .trim()
        .contains(|c: char| c.is_whitespace() || c == '-')
}

/// `name` with a space before each `volume`, `vol` or `chapter` that a number follows, and before
/// every character that [`starts_word`].
fn split_run_together(name: &str) -> String {
    let name = RUN_TOGETHER_MARKER_REGEX.replace_all(name, " $0");
    let mut split = String::with_capacity(name.len() + 8);
    let mut chars = name.chars().peekable();
    let mut before = None;
    while let Some(c) = chars.next() {
        if before.is_some_and(|before| starts_word(before, c, chars.peek().copied())) {
            split.push(' ');
        }
        split.push(c);
        before = Some(c);
    }
    split
}

/// Whether `c`, between `before` and `after`, starts a word of a run-together name: a capital after
/// a lowercase letter (`yB` in `HellboyBPRD`), the last capital of a run when a lowercase letter
/// follows (`DV` in `BPRDVolume`), or a digit next to a letter (`e1`, `0T`).
fn starts_word(before: char, c: char, after: Option<char>) -> bool {
    // Only letters with a case: a CJK name has no capitals to show its words, and stays as written.
    let cased = |c: char| c.is_uppercase() || c.is_lowercase();
    (before.is_lowercase() && c.is_uppercase())
        || (before.is_uppercase() && c.is_uppercase() && after.is_some_and(char::is_lowercase))
        || (cased(before) && c.is_ascii_digit())
        || (before.is_ascii_digit() && cased(c))
}

/// `text` with `-` as a space and every run of white space one space, trimmed.
fn clean_title(text: &str) -> String {
    text.replace('-', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::time::SystemTime;

    use super::*;
    use crate::test_support::{books_module, scan_with_books, scan_with_threads};
    use crate::test_support::{package_document, BookFiles};
    use bookserver_audio::test_support::{Silence, Tagging};
    use bookserver_core::data_models::models::{LibraryMetadata, LibraryType};
    use bookserver_core::data_models::scan_model::{ScanMeasures, ScanScope};
    use bookserver_core::error_types::ScanError;
    use bookserver_core::modules::{ModuleId, ModuleSwitches, Modules};
    use bookserver_core::scanner::cover_image_retriever::DEFAULT_IMAGE;
    use bookserver_core::scanner::found_files::HASH_CHUNK;
    use bookserver_core::test_support::reader;
    use bookserver_core::test_support::{TempDatabase, TempDir};
    use lofty::{picture::PictureType, tag::ItemKey};

    const RIGHT_TO_LEFT: &[u8] = b"<ComicInfo><Manga>YesAndRightToLeft</Manga></ComicInfo>";

    /// Reads and stores `found` outside a scan: no walk met anything, so no row counts as moved.
    fn store(
        db: &Database,
        covers: &Covers,
        directory_id: i64,
        found: &Found,
    ) -> Result<Stored, ScanProblem> {
        let no_helpers = PdfHelpers::none();
        let scanning = Scanning {
            db,
            covers,
            pdfs: &no_helpers.for_scan(),
            context: &ScanContext::default(),
            heartbeat: &Heartbeat::default(),
            measure: &Measure::default(),
            looking_up: Mutex::new(()),
        };
        scanning.store(directory_id, found, scanning.read(found).outcome?)
    }

    /// The book file at `path`, as the walk finds it.
    fn found(path: &Path) -> Found {
        Found {
            path: path.to_path_buf(),
            format: book_format(path).expect("a book file"),
        }
    }

    /// The image folder at `path`, as the walk finds it.
    fn folder(path: &Path) -> Found {
        Found {
            path: path.to_path_buf(),
            format: BookFormat::ImageComic,
        }
    }

    /// The folder of tracks at `path`, as the walk finds it.
    fn tracks(path: &Path) -> Found {
        Found {
            path: path.to_path_buf(),
            format: BookFormat::AudioFolder,
        }
    }

    /// The books `walk` finds under `root`: each one's path relative to it, its parts joined by
    /// `/` on every system, and its format.
    fn books_under(root: &Path) -> Vec<(String, String)> {
        walk(root, root, &Heartbeat::default())
            .books
            .iter()
            .map(|found| {
                (
                    found
                        .path
                        .strip_prefix(root)
                        .unwrap()
                        .iter()
                        .map(|part| part.to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("/"),
                    found.format.as_str().to_string(),
                )
            })
            .collect()
    }

    fn expected(books: &[(&str, &str)]) -> Vec<(String, String)> {
        books
            .iter()
            .map(|(path, format)| (path.to_string(), format.to_string()))
            .collect()
    }

    fn stored_direction(db: &Database, file_path: &Path) -> Option<String> {
        db.setup_new_transaction(|conn| {
            Ok(conn
                .query_row(
                    "SELECT reading_direction FROM books WHERE file_path = ?1",
                    [file_path.to_string_lossy()],
                    |row| row.get(0),
                )
                .unwrap())
        })
        .unwrap()
    }

    fn covers_in(dir: &TempDir) -> Covers {
        Covers::unmade(dir.path().join("covers"))
    }

    /// A directory row for `folder` whose new series join `library_id`; answers its id.
    fn add_directory(db: &Database, folder: &Path, library_id: Option<i64>) -> i64 {
        db.insert(&Directory {
            path: folder.to_string_lossy().into_owned(),
            library_id,
            scanned: true,
            created_at: SystemTime::now(),
        })
        .unwrap()
    }

    fn add_library(db: &Database, name: &str) -> i64 {
        db.insert(&LibraryMetadata {
            name: name.to_string(),
            library_type: LibraryType::Books,
            description: None,
            is_sensitive: false,
        })
        .unwrap()
    }

    /// Runs one statement, as a change made outside the scanner would.
    fn sql(db: &Database, statement: &str) {
        db.setup_new_transaction(|conn| {
            conn.execute(statement, []).unwrap();
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn the_walk_finds_book_files_in_any_case_and_each_folder_of_pages_once() {
        let dir = TempDir::new();
        for name in [
            "Berserk v01.PDF",
            "Dune.Epub",
            "Saga v02.CBZ",
            "notes.txt",
            "loose.jpg",
            "Pluto/1.jpg",
            "Pluto/2.png",
            "Pluto/3.WEBP",
            "Series/Vol 1/001.jpg",
            "Series/Vol 2.cbz",
        ] {
            dir.write(name, b"contents");
        }

        assert_eq!(
            books_under(dir.path()),
            expected(&[
                ("Berserk v01.PDF", "pdf"),
                ("Dune.Epub", "epub"),
                ("Pluto", "image_comic"),
                ("Saga v02.CBZ", "cbz"),
                ("Series/Vol 1", "image_comic"),
                ("Series/Vol 2.cbz", "cbz"),
            ]),
            "the root's loose image makes no book, and `Series` holds no page of its own"
        );
    }

    #[test]
    fn a_folder_of_tracks_is_one_audio_book_and_an_m4b_a_book_of_its_own() {
        let dir = TempDir::new();
        for name in [
            "Dune v02/01 Opening.flac",
            "Dune v02/02 Arrakis.FLAC",
            "Dune v02/cover.jpg",
            "Hyperion.m4b",
            "Mixed/Foundation.m4b",
            "Mixed/Interview.mp3",
            "Only m4b/A.m4b",
            "Only m4b/B.M4B",
            "Pluto/1.jpg",
            "loose.mp3",
        ] {
            dir.write(name, b"contents");
        }

        assert_eq!(
            books_under(dir.path()),
            expected(&[
                ("Dune v02", "audio_folder"),
                ("Hyperion.m4b", "audio"),
                ("Mixed", "audio_folder"),
                ("Mixed/Foundation.m4b", "audio"),
                ("Only m4b/A.m4b", "audio"),
                ("Only m4b/B.M4B", "audio"),
                ("Pluto", "image_comic"),
            ]),
            "the root's loose track makes no book, a folder's image is no page beside tracks, and \
             a folder of only `.m4b`s holds no tracks"
        );
    }

    #[test]
    fn a_folder_of_disc_folders_is_one_audio_book_and_its_discs_none() {
        let dir = TempDir::new();
        for name in [
            "Dune v01/CD1/01.flac",
            "Dune v01/CD2/01.flac",
            "Dune v01/CD2/Pictures/1.jpg",
            "Dune v01/cover.jpg",
            "Dune v01/booklet.pdf",
            "Dune v02/Disc 1/01.mp3",
            "Dune v02/Extras/01.mp3",
            "Dune v03/01.mp3",
            "Dune v03/CD1/01.mp3",
        ] {
            dir.write(name, b"contents");
        }

        assert_eq!(
            books_under(dir.path()),
            expected(&[
                ("Dune v01", "audio_folder"),
                ("Dune v01/booklet.pdf", "pdf"),
                ("Dune v02/Disc 1", "audio_folder"),
                ("Dune v02/Extras", "audio_folder"),
                ("Dune v03", "audio_folder"),
                ("Dune v03/CD1", "audio_folder"),
            ]),
            "a disc's own subfolder is part of the disc, while a book file beside the discs is a \
             book of its own; beside another subfolder, or beside tracks of the folder's own, a \
             disc is a book of its own"
        );
    }

    #[test]
    fn a_folder_of_tracks_is_stored_named_after_it_its_tracks_hashed_in_order() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        dir.write("Dune v02/Track 10.flac", b"ten");
        dir.write("Dune v02/Track 2.flac", b"two");
        dir.write("Dune v02/cover.jpg", b"not a track");
        let dune = dir.path().join("Dune v02");

        let stored = store(&temp.db, &covers, directory, &tracks(&dune));

        assert_eq!(stored, Ok(Stored::Added));
        assert_eq!(
            title_and_volume(&temp.db, &dune),
            ("Dune".to_string(), Some(2))
        );
        let (_, hash, _, _) = stored_row(&temp.db, &dune);
        let mut in_order = blake3::Hasher::new();
        in_order.update(b"two");
        in_order.update(b"ten");
        assert_eq!(hash, in_order.finalize().to_hex().to_string());
        let (format, size): (String, i64) = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row("SELECT format, file_size FROM books", [], |row| {
                        Ok((row.get(0)?, row.get(1)?))
                    })
                    .unwrap())
            })
            .unwrap();
        assert_eq!(format, "audio_folder");
        assert_eq!(size, 6, "the tracks' bytes alone");
    }

    #[test]
    fn an_m4b_is_stored_as_one_audio_book_named_by_its_file() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let hyperion = dir.write("Hyperion v01.m4b", b"audio");

        let stored = store(&temp.db, &covers, directory, &found(&hyperion));

        assert_eq!(stored, Ok(Stored::Added));
        assert_eq!(
            title_and_volume(&temp.db, &hyperion),
            ("Hyperion".to_string(), Some(1))
        );
        let format: String = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row("SELECT format FROM books", [], |row| row.get(0))
                    .unwrap())
            })
            .unwrap();
        assert_eq!(format, "audio");
    }

    #[test]
    fn a_hidden_entry_is_never_read_but_a_hidden_directory_is_walked() {
        let dir = TempDir::new();
        for name in [
            ".books/Visible v01.cbz",
            ".books/._Visible v01.cbz",
            ".books/.Trashes/Deleted v01.cbz",
            ".books/.thumbnails/1.jpg",
            ".books/@eaDir/Visible v01.cbz/thumb.jpg",
        ] {
            dir.write(name, b"contents");
        }

        assert_eq!(
            books_under(&dir.path().join(".books")),
            expected(&[("Visible v01.cbz", "cbz")])
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_never_followed_so_a_loop_ends() {
        use std::os::unix::fs::symlink;

        let dir = TempDir::new();
        let outside = TempDir::new();
        dir.write("books/Kept v01.cbz", b"archive");
        let private = outside.write("Private v01.cbz", b"archive");
        outside.write("Pages/1.jpg", b"page");
        let books = dir.path().join("books");
        symlink(&private, books.join("Leak v01.cbz")).unwrap();
        symlink(outside.path(), books.join("Linked")).unwrap();
        symlink(&books, books.join("Loop")).unwrap();

        assert_eq!(books_under(&books), expected(&[("Kept v01.cbz", "cbz")]));
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_or_closed_directory_and_a_closed_folder_are_reported() {
        use std::os::unix::fs::PermissionsExt;
        let set_mode = |path: &Path, mode| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        };
        let dir = TempDir::new();
        dir.write("closed/Hidden v01.cbz", b"archive");
        for name in ["open/A v01.cbz", "open/Locked/B v01.cbz", "open/Z v01.cbz"] {
            dir.write(name, b"archive");
        }
        let (missing, closed, open) = (
            dir.path().join("gone"),
            dir.path().join("closed"),
            dir.path().join("open"),
        );
        let locked = open.join("Locked");
        set_mode(&closed, 0o000);
        set_mode(&locked, 0o000);

        let walks = [&missing, &closed, &open].map(|root| walk(root, root, &Heartbeat::default()));
        // So that the folder can be deleted again.
        set_mode(&closed, 0o755);
        set_mode(&locked, 0o755);

        let [missing_walk, closed_walk, open_walk] = walks;
        assert!(missing_walk.books.is_empty() && closed_walk.books.is_empty());
        assert_eq!(
            missing_walk.problems,
            [(missing, ScanProblem::DirectoryMissing)]
        );
        assert_eq!(
            closed_walk.problems,
            [(closed, ScanProblem::DirectoryUnreadable)]
        );
        let names: Vec<&Path> = open_walk
            .books
            .iter()
            .map(|found| found.path.strip_prefix(&open).unwrap())
            .collect();
        assert_eq!(names, [Path::new("A v01.cbz"), Path::new("Z v01.cbz")]);
        assert_eq!(
            open_walk.problems,
            [(locked, ScanProblem::FolderUnreadable)]
        );
    }

    #[test]
    fn a_scanned_cbz_keeps_the_direction_its_comic_info_states() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let berserk = dir.write_cbz(
            "Berserk v01.cbz",
            &[
                ("001.jpg", b"not a picture"),
                ("ComicInfo.xml", RIGHT_TO_LEFT),
            ],
        );
        let pluto = dir.write_cbz("Pluto v01.cbz", &[("001.jpg", b"not a picture")]);

        store(&temp.db, &covers, directory, &found(&berserk)).unwrap();
        store(&temp.db, &covers, directory, &found(&pluto)).unwrap();

        assert_eq!(stored_direction(&temp.db, &berserk).as_deref(), Some("rtl"));
        assert_eq!(stored_direction(&temp.db, &pluto), None);
    }

    fn stored_cover(db: &Database, file_path: &Path) -> Option<String> {
        db.setup_new_transaction(|conn| {
            Ok(conn
                .query_row(
                    "SELECT cover_image FROM books WHERE file_path = ?1",
                    [file_path.to_string_lossy()],
                    |row| row.get(0),
                )
                .unwrap())
        })
        .unwrap()
    }

    #[test]
    fn a_pdf_without_pdfium_is_catalogued_without_a_cover() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let pdf = dir.write("Berserk v01.pdf", b"%PDF-1.7 tiny");

        store(&temp.db, &covers, directory, &found(&pdf)).unwrap();

        assert_eq!(stored_cover(&temp.db, &pdf), None);
    }

    #[test]
    fn an_epub_whose_cover_cant_be_read_is_catalogued_without_one() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let epub = dir.write_cbz(
            "Dune v01.epub",
            &[(
                "META-INF/container.xml",
                b"<container><rootfiles></container>",
            )],
        );

        store(&temp.db, &covers, directory, &found(&epub)).unwrap();

        assert_eq!(stored_cover(&temp.db, &epub), None);
    }

    /// Every series as `(name, match_key)`, by id.
    fn series_rows(db: &Database) -> Vec<(String, String)> {
        db.setup_new_transaction(|conn| {
            Ok(conn
                .prepare("SELECT name, match_key FROM series ORDER BY id")
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap())
        })
        .unwrap()
    }

    fn series_of(db: &Database, file_path: &Path) -> Option<i64> {
        db.setup_new_transaction(|conn| {
            Ok(conn
                .query_row(
                    "SELECT series FROM books WHERE file_path = ?1",
                    [file_path.to_string_lossy()],
                    |row| row.get(0),
                )
                .unwrap())
        })
        .unwrap()
    }

    fn directory_of(db: &Database, file_path: &Path) -> Option<i64> {
        db.setup_new_transaction(|conn| {
            Ok(conn
                .query_row(
                    "SELECT directory_id FROM books WHERE file_path = ?1",
                    [file_path.to_string_lossy()],
                    |row| row.get(0),
                )
                .unwrap())
        })
        .unwrap()
    }

    /// Every library link as `(library_id, series_id)`, in the order they were made.
    fn links(db: &Database) -> Vec<(i64, i64)> {
        db.setup_new_transaction(|conn| {
            Ok(conn
                .prepare("SELECT library_id, series_id FROM library_elements ORDER BY rowid")
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap())
        })
        .unwrap()
    }

    fn count(db: &Database, table: &str) -> i64 {
        db.setup_new_transaction(|conn| {
            Ok(conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap())
        })
        .unwrap()
    }

    /// Stores each of `names` as a one-page CBZ in `dir`, a file of the directory `directory`;
    /// answers their paths.
    fn scan_books(dir: &TempDir, db: &Database, directory: i64, names: &[&str]) -> Vec<PathBuf> {
        let covers = covers_in(dir);
        names
            .iter()
            .map(|name| {
                let book = dir.write_cbz(name, &[("001.jpg", b"not a picture")]);
                store(db, &covers, directory, &found(&book)).unwrap();
                book
            })
            .collect()
    }

    #[test]
    fn a_series_is_named_as_found_and_a_volume_in_other_capitals_joins_it() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);

        let books = scan_books(
            &dir,
            &temp.db,
            directory,
            &["Berserk v01.cbz", "BERSERK v02.cbz"],
        );

        assert_eq!(
            series_rows(&temp.db),
            [("Berserk".to_string(), "berserk".to_string())]
        );
        assert_eq!(
            series_of(&temp.db, &books[0]),
            series_of(&temp.db, &books[1])
        );
    }

    #[test]
    fn volumes_named_without_separators_join_one_series() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);

        let books = scan_books(
            &dir,
            &temp.db,
            directory,
            &[
                "HellboyBPRDVolume10Title.cbz",
                "HellboyBPRDVolume11Title.cbz",
            ],
        );

        assert_eq!(
            series_rows(&temp.db),
            [("Hellboy BPRD".to_string(), "hellboy bprd".to_string())]
        );
        assert_eq!(
            title_and_volume(&temp.db, &books[0]),
            ("Hellboy BPRD".to_string(), Some(10))
        );
        assert_eq!(
            title_and_volume(&temp.db, &books[1]),
            ("Hellboy BPRD".to_string(), Some(11))
        );
    }

    #[test]
    fn lowercase_volumes_named_without_separators_join_one_series() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);

        let books = scan_books(
            &dir,
            &temp.db,
            directory,
            &[
                "hellboybprdvolume10title.cbz",
                "hellboybprdvolume11title.cbz",
            ],
        );

        assert_eq!(
            series_rows(&temp.db),
            [("hellboybprd".to_string(), "hellboybprd".to_string())]
        );
        assert_eq!(
            title_and_volume(&temp.db, &books[0]),
            ("hellboybprd".to_string(), Some(10))
        );
        assert_eq!(
            title_and_volume(&temp.db, &books[1]),
            ("hellboybprd".to_string(), Some(11))
        );
    }

    #[test]
    fn letters_beyond_ascii_match_in_any_case() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);

        let books = scan_books(
            &dir,
            &temp.db,
            directory,
            &["Ärger v01.cbz", "ÄRGER v02.cbz"],
        );

        assert_eq!(
            series_rows(&temp.db),
            [("Ärger".to_string(), "ärger".to_string())]
        );
        assert_eq!(
            series_of(&temp.db, &books[0]),
            series_of(&temp.db, &books[1])
        );
    }

    #[test]
    fn a_name_with_its_accents_stored_apart_joins_the_series_of_one_with_them_together() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);

        // "Ä" as one character, then as "A" and a combining diaeresis, as older macOS disks store it.
        let books = scan_books(
            &dir,
            &temp.db,
            directory,
            &["\u{c4}rger v01.cbz", "A\u{308}rger v02.cbz"],
        );

        assert_eq!(
            series_rows(&temp.db),
            [("\u{c4}rger".to_string(), "\u{e4}rger".to_string())]
        );
        assert_eq!(
            series_of(&temp.db, &books[0]),
            series_of(&temp.db, &books[1])
        );
    }

    #[test]
    fn a_folders_title_is_its_whole_name_and_a_files_drops_its_extension() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        dir.write("Mr. Robot/1.jpg", b"page");
        dir.write("St. Elsewhere/01.mp3", b"track");
        let file = dir.write_cbz("Dr. Stone v01.cbz", &[("001.jpg", b"not a picture")]);

        store(
            &temp.db,
            &covers,
            directory,
            &folder(&dir.path().join("Mr. Robot")),
        )
        .unwrap();
        store(
            &temp.db,
            &covers,
            directory,
            &tracks(&dir.path().join("St. Elsewhere")),
        )
        .unwrap();
        store(&temp.db, &covers, directory, &found(&file)).unwrap();

        assert_eq!(
            series_rows(&temp.db),
            [
                ("Mr. Robot".to_string(), "mr. robot".to_string()),
                ("St. Elsewhere".to_string(), "st. elsewhere".to_string()),
                ("Dr. Stone".to_string(), "dr. stone".to_string())
            ]
        );
    }

    #[test]
    fn a_renamed_series_still_collects_new_volumes() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let first = scan_books(&dir, &temp.db, directory, &["Berserk v01.cbz"]);
        let series_id = series_of(&temp.db, &first[0]).unwrap();
        // As `PATCH /series/{id}` renames it: the name only.
        temp.db
            .setup_new_transaction(|conn| {
                Database::update_multiple_values_with_connection::<BookSeriesMetadata>(
                    conn,
                    &[crate::book_models::SeriesDatabaseColumns::Name],
                    &[&"Berserk: Deluxe Edition"],
                    series_id,
                )?;
                Ok(())
            })
            .unwrap();

        let second = scan_books(&dir, &temp.db, directory, &["Berserk v02.cbz"]);

        assert_eq!(series_of(&temp.db, &second[0]), Some(series_id));
        assert_eq!(
            series_rows(&temp.db),
            [("Berserk: Deluxe Edition".to_string(), "berserk".to_string())]
        );
    }

    #[test]
    fn a_new_volume_named_like_a_merged_series_joins_the_series_it_went_into() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let first = scan_books(
            &dir,
            &temp.db,
            directory,
            &["Berserk v01.cbz", "Berserk Deluxe v01.cbz"],
        );
        let merged = series_of(&temp.db, &first[0]).unwrap();
        let kept = series_of(&temp.db, &first[1]).unwrap();
        // As a merge leaves them: the book moved, the key kept, the merged series gone.
        sql(
            &temp.db,
            &format!("UPDATE books SET series = {kept} WHERE series = {merged}"),
        );
        sql(
            &temp.db,
            &format!(
                "INSERT INTO series_match_keys (series_id, match_key) VALUES ({kept}, 'berserk')"
            ),
        );
        sql(&temp.db, &format!("DELETE FROM series WHERE id = {merged}"));

        let second = scan_books(&dir, &temp.db, directory, &["Berserk v02.cbz"]);

        assert_eq!(series_of(&temp.db, &second[0]), Some(kept));
        assert_eq!(
            series_rows(&temp.db),
            [("Berserk Deluxe".to_string(), "berserk deluxe".to_string())]
        );
    }

    #[test]
    fn an_extra_key_finds_its_series_only_in_a_directory_holding_a_book_of_it() {
        let manga = TempDir::new();
        let comics = TempDir::new();
        let temp = TempDatabase::open();
        let manga_directory = add_directory(&temp.db, manga.path(), None);
        let comics_directory = add_directory(&temp.db, comics.path(), None);
        let deluxe = scan_books(
            &manga,
            &temp.db,
            manga_directory,
            &["Berserk Deluxe v01.cbz"],
        );
        let kept = series_of(&temp.db, &deluxe[0]).unwrap();
        sql(
            &temp.db,
            &format!(
                "INSERT INTO series_match_keys (series_id, match_key) VALUES ({kept}, 'berserk')"
            ),
        );

        let elsewhere = scan_books(&comics, &temp.db, comics_directory, &["Berserk v01.cbz"]);

        assert_ne!(series_of(&temp.db, &elsewhere[0]), Some(kept));
        assert_eq!(
            series_rows(&temp.db),
            [
                ("Berserk Deluxe".to_string(), "berserk deluxe".to_string()),
                ("Berserk".to_string(), "berserk".to_string()),
            ]
        );
    }

    #[test]
    fn a_title_finds_its_directory_s_series_by_its_own_key_or_one_a_merge_left_it() {
        let manga = TempDir::new();
        let comics = TempDir::new();
        let temp = TempDatabase::open();
        let manga_directory = add_directory(&temp.db, manga.path(), None);
        let comics_directory = add_directory(&temp.db, comics.path(), None);
        let first = scan_books(
            &manga,
            &temp.db,
            manga_directory,
            &["Berserk v01.cbz", "Berserk Deluxe v01.cbz"],
        );
        let merged = series_of(&temp.db, &first[0]).unwrap();
        let kept = series_of(&temp.db, &first[1]).unwrap();
        // As a merge leaves them: the book moved, the key kept, the merged series gone.
        sql(
            &temp.db,
            &format!("UPDATE books SET series = {kept} WHERE series = {merged}"),
        );
        sql(
            &temp.db,
            &format!(
                "INSERT INTO series_match_keys (series_id, match_key) VALUES ({kept}, 'berserk')"
            ),
        );
        sql(&temp.db, &format!("DELETE FROM series WHERE id = {merged}"));
        let elsewhere = scan_books(&comics, &temp.db, comics_directory, &["Berserk v01.cbz"]);
        let comics_berserk = series_of(&temp.db, &elsewhere[0]).unwrap();
        let lookup = |title: &str, directory| {
            temp.db
                .read_now(|conn| Ok(series_by_title(conn, title, false, directory)?))
                .unwrap()
        };

        assert_eq!(
            lookup("BERSERK DELUXE", manga_directory),
            Some(kept),
            "its own key, in any capitals"
        );
        assert_eq!(
            lookup("Berserk", manga_directory),
            Some(kept),
            "a key a merge left it"
        );
        assert_eq!(lookup("Berserk", comics_directory), Some(comics_berserk));
        assert_eq!(
            lookup("Berserk Deluxe", comics_directory),
            None,
            "another directory's series"
        );
        assert_eq!(lookup("Vagabond", manga_directory), None);
        assert_eq!(count(&temp.db, "series"), 2, "a lookup makes no series");
    }

    #[test]
    fn a_failing_series_lookup_stores_no_book_and_no_second_series() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        scan_books(&dir, &temp.db, directory, &["Berserk v01.cbz"]);
        // Without its column, every lookup answers an error.
        sql(
            &temp.db,
            "ALTER TABLE series RENAME COLUMN match_key TO lost",
        );
        let second = dir.write_cbz("Berserk v02.cbz", &[("001.jpg", b"not a picture")]);

        let result = store(&temp.db, &covers_in(&dir), directory, &found(&second));

        assert_eq!(result, Err(ScanProblem::StoreFailed));
        assert_eq!(count(&temp.db, "series"), 1);
        assert_eq!(
            count(&temp.db, "books"),
            1,
            "no row, so the next scan tries the file again"
        );
    }

    #[test]
    fn a_book_whose_insert_fails_leaves_no_series_behind() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        sql(
            &temp.db,
            "CREATE TRIGGER refuse_books BEFORE INSERT ON books \
             BEGIN SELECT RAISE(ABORT, 'refused'); END",
        );
        let book = dir.write_cbz("Berserk v01.cbz", &[("001.jpg", b"not a picture")]);

        let result = store(&temp.db, &covers_in(&dir), directory, &found(&book));

        assert_eq!(result, Err(ScanProblem::StoreFailed));
        assert_eq!(count(&temp.db, "series"), 0, "made for it, gone with it");
    }

    #[cfg(unix)]
    #[test]
    fn a_stored_book_is_not_read_again_and_one_that_cannot_be_read_gets_no_row() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let stored = dir.write_cbz("Berserk v01.cbz", &[("001.jpg", b"not a picture")]);
        let closed = dir.write_cbz("Monster v01.cbz", &[("001.jpg", b"not a picture")]);
        assert_eq!(
            store(&temp.db, &covers, directory, &found(&stored)),
            Ok(Stored::Added)
        );
        for file in [&stored, &closed] {
            fs::set_permissions(file, fs::Permissions::from_mode(0o000)).unwrap();
        }

        assert_eq!(
            store(&temp.db, &covers, directory, &found(&stored)),
            Ok(Stored::Unchanged)
        );
        assert_eq!(
            store(&temp.db, &covers, directory, &found(&closed)),
            Err(ScanProblem::FileUnreadable)
        );
        assert_eq!(count(&temp.db, "books"), 1);
        assert_eq!(count(&temp.db, "series"), 1, "none for the closed book");
    }

    #[test]
    fn a_book_that_panics_is_reported_and_the_next_one_is_stored() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        dir.write_cbz("A v01.cbz", &[("001.jpg", b"not a picture")]);
        let kept = dir.write_cbz("B v01.cbz", &[("001.jpg", b"not a picture")]);
        let mut report = ScanReport::default();

        record(
            &mut report,
            directory,
            dir.path(),
            walk(dir.path(), dir.path(), &Heartbeat::default()),
            2,
            |found| {
                if found.path.ends_with("A v01.cbz") {
                    panic!("a library broke on this file");
                }
            },
            |_| {},
            |found, ()| store(&temp.db, &covers, directory, found),
            |_| {},
        );

        assert_eq!(
            report,
            ScanReport {
                measures: Default::default(),
                added: 1,
                updated: 0,
                unchanged: 0,
                moved: 0,
                removed: 0,
                failures: vec![ScanFailure {
                    directory_id: directory,
                    relative_path: "A v01.cbz".to_string(),
                    error_key: ScanProblem::Panicked,
                }],
            }
        );
        assert!(series_of(&temp.db, &kept).is_some());
    }

    #[test]
    fn a_scan_reads_its_scope_tells_its_progress_and_has_stored_its_books_when_it_returns() {
        let books = TempDir::new();
        let others = TempDir::new();
        let elsewhere = TempDir::new();
        let cover_folder = TempDir::new();
        let temp = TempDatabase::open();
        let cbz = books.write_cbz("Berserk v01.cbz", &[("001.jpg", b"not a picture")]);
        books.write("Pluto/1.jpg", b"page");
        others.write_cbz("Saga v01.cbz", &[("001.jpg", b"not a picture")]);
        let present = add_directory(&temp.db, books.path(), None);
        let missing = add_directory(&temp.db, &elsewhere.path().join("gone"), None);
        add_directory(&temp.db, others.path(), None);
        let covers = covers_in(&cover_folder);
        let gone = ScanFailure {
            directory_id: missing,
            relative_path: String::new(),
            error_key: ScanProblem::DirectoryMissing,
        };
        let mut heard = Vec::new();

        let first = scan_with_books(
            &temp.db,
            &covers,
            &ScanScope::Folders(BTreeSet::from([
                books.path().to_path_buf(),
                elsewhere.path().join("gone"),
            ])),
            &Heartbeat::default(),
            &mut |progress| heard.push(progress),
        )
        .unwrap();

        assert_eq!(
            first,
            ScanReport {
                measures: first.measures.clone(),
                added: 2,
                updated: 0,
                unchanged: 0,
                moved: 0,
                removed: 0,
                failures: vec![gone.clone()],
            }
        );
        assert_eq!(
            (heard.first(), heard.last()),
            (
                Some(&ScanProgress {
                    found: 2,
                    ..ScanProgress::default()
                }),
                Some(&ScanProgress {
                    found: 2,
                    added: 2,
                    updated: 0,
                    unchanged: 0,
                    moved: 0,
                    failed: 1,
                })
            )
        );
        assert_eq!(directory_of(&temp.db, &cbz), Some(present));
        assert_eq!(
            directory_of(&temp.db, &books.path().join("Pluto")),
            Some(present)
        );
        assert_eq!(
            count(&temp.db, "books"),
            2,
            "the third directory was not in scope"
        );

        let second = scan_with_books(
            &temp.db,
            &covers,
            &ScanScope::All,
            &Heartbeat::default(),
            &mut |_| {},
        )
        .unwrap();

        assert_eq!(
            second,
            ScanReport {
                measures: second.measures.clone(),
                added: 1,
                updated: 0,
                unchanged: 2,
                moved: 0,
                removed: 0,
                failures: vec![gone],
            }
        );
    }

    #[test]
    fn a_scanned_cbz_stores_its_cover_by_name_from_the_given_folder() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let page = bookserver_core::test_support::encoded_image(image::ImageFormat::Png, 2, 3);
        let cbz = dir.write_cbz("Berserk v01.cbz", &[("001.png", &page)]);

        store(&temp.db, &covers, directory, &found(&cbz)).unwrap();

        let name = stored_cover(&temp.db, &cbz).expect("a cover");
        assert!(!name.contains('/'), "a bare file name: {name}");
        assert_eq!(std::fs::read(covers.path_of(&name)).unwrap(), page);
    }

    #[test]
    fn a_book_belongs_to_its_directory_and_its_name_in_another_is_another_series() {
        let manga_folder = TempDir::new();
        let comics_folder = TempDir::new();
        let temp = TempDatabase::open();
        let manga = add_directory(&temp.db, manga_folder.path(), None);
        let comics = add_directory(&temp.db, comics_folder.path(), None);

        let in_manga = scan_books(
            &manga_folder,
            &temp.db,
            manga,
            &["Berserk v01.cbz", "Berserk v02.cbz"],
        );
        let in_comics = scan_books(&comics_folder, &temp.db, comics, &["Berserk v01.cbz"]);

        assert_eq!(directory_of(&temp.db, &in_manga[1]), Some(manga));
        assert_eq!(directory_of(&temp.db, &in_comics[0]), Some(comics));
        assert_eq!(
            series_of(&temp.db, &in_manga[0]),
            series_of(&temp.db, &in_manga[1])
        );
        assert_ne!(
            series_of(&temp.db, &in_manga[0]),
            series_of(&temp.db, &in_comics[0])
        );
        let berserk = ("Berserk".to_string(), "berserk".to_string());
        assert_eq!(series_rows(&temp.db), [berserk.clone(), berserk]);
        assert!(
            links(&temp.db).is_empty(),
            "neither directory has a library"
        );
    }

    #[test]
    fn a_new_series_joins_its_directorys_library_once_and_one_taken_out_stays_out() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        let library = add_library(&temp.db, "Manga");
        let directory = add_directory(&temp.db, dir.path(), Some(library));

        let first = scan_books(
            &dir,
            &temp.db,
            directory,
            &["Berserk v01.cbz", "Berserk v02.cbz"],
        );
        let berserk = series_of(&temp.db, &first[0]).unwrap();
        assert_eq!(links(&temp.db), [(library, berserk)]);

        // As `DELETE /libraries/{id}/series/{series_id}` takes it out.
        sql(&temp.db, "DELETE FROM library_elements");
        let later = scan_books(
            &dir,
            &temp.db,
            directory,
            &["Berserk v03.cbz", "Monster v01.cbz"],
        );

        assert_eq!(series_of(&temp.db, &later[0]), Some(berserk));
        let monster = series_of(&temp.db, &later[1]).unwrap();
        assert_eq!(links(&temp.db), [(library, monster)], "only the new series");
    }

    #[test]
    fn a_series_found_after_its_directorys_library_was_deleted_joins_none() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        let library = add_library(&temp.db, "Manga");
        let directory = add_directory(&temp.db, dir.path(), Some(library));
        // As `DELETE /libraries/{id}` does: the directory stays, without its library.
        sql(
            &temp.db,
            &format!("DELETE FROM library WHERE id = {library}"),
        );

        let books = scan_books(&dir, &temp.db, directory, &["Monster v01.cbz"]);

        assert!(series_of(&temp.db, &books[0]).is_some());
        assert!(links(&temp.db).is_empty());
    }

    #[test]
    fn a_file_of_a_directory_removed_meanwhile_makes_no_series_and_no_book() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        // As `DELETE /directories/{id}` does while a scan of it still runs.
        sql(&temp.db, "DELETE FROM directories");
        let book = dir.write_cbz("Berserk v01.cbz", &[("001.jpg", b"not a picture")]);

        let result = store(&temp.db, &covers_in(&dir), directory, &found(&book));

        assert_eq!(result, Err(ScanProblem::StoreFailed));
        assert_eq!(count(&temp.db, "series"), 0);
        assert_eq!(count(&temp.db, "books"), 0);
    }

    /// A stored book's id, hash, fingerprint and time, read with plain SQL.
    fn stored_row(db: &Database, file_path: &Path) -> (i64, String, Option<String>, Option<i64>) {
        db.setup_new_transaction(|conn| {
            Ok(conn
                .query_row(
                    "SELECT id, file_hash, fingerprint, last_modified FROM books \
                     WHERE file_path = ?1",
                    [file_path.to_string_lossy()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .unwrap())
        })
        .unwrap()
    }

    /// Sets the file's modification time to `seconds` after 2000.
    fn set_time(path: &Path, seconds: u64) {
        let time = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(946_684_800 + seconds);
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        bookserver_core::test_support::encoded_image(image::ImageFormat::Png, width, height)
    }

    #[cfg(unix)]
    #[test]
    fn an_unchanged_book_with_a_cover_is_not_opened_again() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let cbz = dir.write_cbz("Berserk v01.cbz", &[("001.png", &png(2, 3))]);
        assert_eq!(
            store(&temp.db, &covers, directory, &found(&cbz)),
            Ok(Stored::Added)
        );
        assert!(stored_cover(&temp.db, &cbz).is_some());
        // Its fingerprint stays: a mode change touches neither size nor time.
        fs::set_permissions(&cbz, fs::Permissions::from_mode(0o000)).unwrap();

        let again = store(&temp.db, &covers, directory, &found(&cbz));

        assert_eq!(again, Ok(Stored::Unchanged));
    }

    #[test]
    fn a_touched_book_only_takes_its_new_fingerprint_and_time() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let cbz = dir.write_cbz("Berserk v01.cbz", &[("001.png", &png(2, 3))]);
        set_time(&cbz, 100);
        store(&temp.db, &covers, directory, &found(&cbz)).unwrap();
        let (id, hash, fingerprint, time) = stored_row(&temp.db, &cbz);

        set_time(&cbz, 200);
        let again = store(&temp.db, &covers, directory, &found(&cbz));

        assert_eq!(again, Ok(Stored::Unchanged), "the same contents");
        let (id_after, hash_after, fingerprint_after, time_after) = stored_row(&temp.db, &cbz);
        assert_eq!((id_after, hash_after), (id, hash));
        assert_ne!(fingerprint_after, fingerprint);
        assert_eq!(time_after, time.map(|time| time + 100));
    }

    #[test]
    fn a_changed_book_is_read_again_under_its_id_and_in_its_series() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let cbz = dir.write_cbz("Berserk v01.cbz", &[("001.png", &png(2, 3))]);
        store(&temp.db, &covers, directory, &found(&cbz)).unwrap();
        let (id, hash, _, _) = stored_row(&temp.db, &cbz);
        let (series, cover) = (series_of(&temp.db, &cbz), stored_cover(&temp.db, &cbz));

        let page = png(4, 5);
        dir.write_cbz("Berserk v01.cbz", &[("001.png", &page)]);
        let again = store(&temp.db, &covers, directory, &found(&cbz));

        assert_eq!(again, Ok(Stored::Updated(None)));
        let (id_after, hash_after, _, _) = stored_row(&temp.db, &cbz);
        assert_eq!(id_after, id);
        assert_ne!(hash_after, hash);
        assert_eq!(series_of(&temp.db, &cbz), series);
        let cover_after = stored_cover(&temp.db, &cbz).expect("a cover");
        assert_ne!(Some(&cover_after), cover.as_ref());
        assert_eq!(fs::read(covers.path_of(&cover_after)).unwrap(), page);
        assert_eq!(count(&temp.db, "books"), 1);
    }

    #[test]
    fn a_page_added_to_an_image_folder_reads_the_folder_again() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let first = png(2, 3);
        dir.write("Pluto/1.png", &first);
        let pluto = dir.path().join("Pluto");
        store(&temp.db, &covers, directory, &folder(&pluto)).unwrap();
        let (id, hash, _, _) = stored_row(&temp.db, &pluto);
        assert_eq!(hash, blake3::hash(&first).to_hex().to_string());

        let second = png(4, 5);
        dir.write("Pluto/2.png", &second);
        let again = store(&temp.db, &covers, directory, &folder(&pluto));

        assert_eq!(again, Ok(Stored::Updated(None)));
        let (id_after, hash_after, _, _) = stored_row(&temp.db, &pluto);
        assert_eq!(id_after, id);
        let mut both = blake3::Hasher::new();
        both.update(&first);
        both.update(&second);
        assert_eq!(
            hash_after,
            both.finalize().to_hex().to_string(),
            "in page order"
        );
        let size: i64 = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row("SELECT file_size FROM books", [], |row| row.get(0))
                    .unwrap())
            })
            .unwrap();
        assert_eq!(size as usize, first.len() + second.len());
    }

    #[cfg(unix)]
    #[test]
    fn a_book_stored_before_fingerprints_is_read_once_more() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let page = png(2, 3);
        let cbz = dir.write_cbz("Berserk v01.cbz", &[("001.png", &page)]);
        store(&temp.db, &covers, directory, &found(&cbz)).unwrap();
        // As migration 0007 leaves a book: no fingerprint yet.
        sql(&temp.db, "UPDATE books SET fingerprint = NULL");

        let first = store(&temp.db, &covers, directory, &found(&cbz));
        fs::set_permissions(&cbz, fs::Permissions::from_mode(0o000)).unwrap();
        let second = store(&temp.db, &covers, directory, &found(&cbz));

        assert_eq!(first, Ok(Stored::Unchanged), "read, and found the same");
        assert!(stored_row(&temp.db, &cbz).2.is_some());
        assert_eq!(second, Ok(Stored::Unchanged), "and not read again");
    }

    #[test]
    fn a_book_without_a_cover_tries_for_one_again_only_once_its_contents_change() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let cbz = dir.write_cbz("Berserk v01.cbz", &[("001.jpg", b"not a picture")]);
        store(&temp.db, &covers, directory, &found(&cbz)).unwrap();
        assert_eq!(stored_cover(&temp.db, &cbz), None);
        // A cover under its hash, as a newer server would have extracted it: not looked for.
        let hash = stored_row(&temp.db, &cbz).1;
        fs::create_dir_all(&covers.folder).unwrap();
        fs::write(covers.path_of(&format!("{hash}.png")), png(2, 3)).unwrap();

        let again = store(&temp.db, &covers, directory, &found(&cbz));
        set_time(&cbz, 300);
        let touched = store(&temp.db, &covers, directory, &found(&cbz));
        let unlooked = stored_cover(&temp.db, &cbz);
        let page = png(4, 5);
        dir.write_cbz("Berserk v01.cbz", &[("001.png", &page)]);
        let changed = store(&temp.db, &covers, directory, &found(&cbz));

        assert_eq!(again, Ok(Stored::Unchanged));
        assert_eq!(touched, Ok(Stored::Unchanged));
        assert_eq!(unlooked, None, "not tried again while its contents stay");
        assert_eq!(changed, Ok(Stored::Updated(None)));
        let cover = stored_cover(&temp.db, &cbz).expect("a cover of its new contents");
        assert_eq!(fs::read(covers.path_of(&cover)).unwrap(), page);
    }

    #[test]
    fn a_pdf_read_without_pdfium_stays_unread_and_takes_its_cover_once_there_is_one() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let pdf = dir.write("Berserk v01.pdf", b"%PDF-1.7 tiny");
        store(&temp.db, &covers, directory, &found(&pdf)).unwrap();
        let unread = stored_details(&temp.db, &pdf);
        let still = store(&temp.db, &covers, directory, &found(&pdf));

        // As if rendered by PDFium installed since, for another copy of the file.
        let hash = stored_row(&temp.db, &pdf).1;
        fs::create_dir_all(&covers.folder).unwrap();
        fs::write(covers.path_of(&format!("{hash}.jpg")), png(2, 3)).unwrap();
        let again = store(&temp.db, &covers, directory, &found(&pdf));

        assert_eq!(unread, (None, 0), "its length needs PDFium");
        assert_eq!(still, Ok(Stored::Unchanged));
        assert_eq!(again, Ok(Stored::Updated(None)));
        assert_eq!(stored_cover(&temp.db, &pdf), Some(format!("{hash}.jpg")));
        assert_eq!(stored_details(&temp.db, &pdf), (None, 0), "still unread");
    }

    #[test]
    fn an_image_folders_fingerprint_follows_its_pages_and_its_comic_info_only() {
        let dir = TempDir::new();
        dir.write("Pluto/1.png", b"one");
        dir.write("Pluto/ComicInfo.xml", b"<ComicInfo/>");
        let pluto = dir.path().join("Pluto");
        let print = || fingerprint(&folder(&pluto)).unwrap();
        let first = print();

        dir.write("Pluto/notes.txt", b"not a page");
        dir.write("Pluto/Extras/1.png", b"a book of its own");
        dir.write("Pluto/.hidden.png", b"hidden");
        assert_eq!(print(), first, "nothing that counts changed");

        for (change, path) in [
            ("a page added", "Pluto/2.png"),
            ("ComicInfo.xml rewritten", "Pluto/ComicInfo.xml"),
        ] {
            let before = print();
            dir.write(path, b"something else entirely");
            assert_ne!(print(), before, "{change}");
        }
        let before = print();
        set_time(&pluto.join("1.png"), 300);
        assert_ne!(print(), before, "a page touched");
    }

    #[test]
    fn an_image_folders_fingerprint_is_the_digest_stored_ones_were_made_with() {
        let dir = TempDir::new();
        let page = dir.write("Pluto/1.png", b"one");
        set_time(&page, 0);
        let mut digest = Hasher::new();
        digest.update(b"1.png\0");
        digest.update(format!("3:{}", 946_684_800_u128 * 1_000_000_000).as_bytes());
        digest.update(b"\n");

        assert_eq!(
            fingerprint(&folder(&dir.path().join("Pluto"))),
            Some(digest.finalize().to_hex().to_string()),
            "another digest would have every stored image folder read again"
        );
    }

    #[test]
    fn a_folder_of_tracks_fingerprint_follows_its_tracks_and_its_cover_only() {
        let dir = TempDir::new();
        dir.write("Dune/01.flac", b"one");
        dir.write("Dune/cover.jpg", b"cover");
        let dune = dir.path().join("Dune");
        let print = || fingerprint(&tracks(&dune)).unwrap();
        let first = print();

        dir.write("Dune/scan.jpg", b"not its cover");
        dir.write("Dune/notes.txt", b"not a track");
        dir.write("Dune/.hidden.flac", b"hidden");
        dir.write("Dune/CD2/02.flac", b"a book of its own");
        assert_eq!(print(), first, "nothing that counts changed");

        for (change, path) in [
            ("a track added", "Dune/02.mp3"),
            ("a track rewritten", "Dune/01.flac"),
            ("the cover replaced", "Dune/cover.jpg"),
            ("a folder picture added", "Dune/Folder.PNG"),
        ] {
            let before = print();
            dir.write(path, b"something else entirely");
            assert_ne!(print(), before, "{change}");
        }
        let before = print();
        set_time(&dune.join("01.flac"), 300);
        assert_ne!(print(), before, "a track touched");
    }

    #[test]
    fn a_folder_of_discs_fingerprint_follows_each_discs_tracks_and_cover() {
        let dir = TempDir::new();
        dir.write("Dune/CD1/01.flac", b"one");
        dir.write("Dune/CD2/01.flac", b"two");
        let dune = dir.path().join("Dune");
        let print = || fingerprint(&tracks(&dune)).unwrap();
        let first = print();

        dir.write("Dune/CD2/rip.log", b"not a track");
        dir.write("Dune/CD2/Scans/01.flac", b"no track of the disc");
        assert_eq!(print(), first, "nothing that counts changed");

        for (change, path) in [
            ("a track added to a disc", "Dune/CD2/02.flac"),
            ("a disc's track rewritten", "Dune/CD1/01.flac"),
            ("a disc's cover added", "Dune/CD1/cover.jpg"),
            ("the book's cover added", "Dune/cover.jpg"),
            ("a disc added", "Dune/CD3/01.flac"),
        ] {
            let before = print();
            dir.write(path, b"something else entirely");
            assert_ne!(print(), before, "{change}");
        }
        let before = print();
        fs::rename(dune.join("CD3/01.flac"), dune.join("CD3/02.flac")).unwrap();
        assert_ne!(print(), before, "a disc's track renamed");
    }

    #[test]
    fn a_folder_of_tracks_fingerprint_is_the_digest_stored_ones_were_made_with() {
        let dir = TempDir::new();
        let track = dir.write("Dune/1.flac", b"one");
        set_time(&track, 0);
        dir.write("Dune/CD2/1.flac", b"a book of its own");
        let mut digest = Hasher::new();
        digest.update(b"1.flac\0");
        digest.update(format!("3:{}", 946_684_800_u128 * 1_000_000_000).as_bytes());
        digest.update(b"\n");

        assert_eq!(
            fingerprint(&tracks(&dir.path().join("Dune"))),
            Some(digest.finalize().to_hex().to_string()),
            "another digest would have every stored folder of tracks read again"
        );
    }

    #[test]
    fn a_track_rewritten_in_place_reads_its_folder_again() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let track = dir.write("Dune/01.flac", b"first take");
        let dune = dir.path().join("Dune");
        store(&temp.db, &covers, directory, &tracks(&dune)).unwrap();
        let (id, hash, _, _) = stored_row(&temp.db, &dune);

        fs::write(&track, b"second take, a little longer").unwrap();
        let again = store(&temp.db, &covers, directory, &tracks(&dune));

        assert_eq!(again, Ok(Stored::Updated(None)));
        let (id_after, hash_after, _, _) = stored_row(&temp.db, &dune);
        assert_eq!(id_after, id);
        assert_ne!(hash_after, hash);
    }

    #[test]
    fn a_file_name_gives_its_title_volume_chapter_and_page() {
        for (name, title, volume, chapter, page) in [
            ("Berserk v01", "Berserk", Some(1), None, None),
            ("Berserk vol.3", "Berserk", Some(3), None, None),
            ("Berserk v-3", "Berserk", Some(3), None, None),
            ("Berserk Volume 12", "Berserk", Some(12), None, None),
            ("Berserk_v01_c003", "Berserk", Some(1), Some(3.0), None),
            ("One Piece c01.5", "One Piece", None, Some(1.5), None),
            ("One Piece c.12", "One Piece", None, Some(12.0), None),
            ("One Piece Ch.1001", "One Piece", None, Some(1001.0), None),
            ("One Piece Chapter 7", "One Piece", None, Some(7.0), None),
            (
                "My_Series v02 c13 p4",
                "My Series",
                Some(2),
                Some(13.0),
                Some(4),
            ),
            (
                "[Group] Berserk (Digital) v02 {HQ}",
                "Berserk",
                Some(2),
                None,
                None,
            ),
            ("Mr. Robot", "Mr. Robot", None, None, None),
            ("Chapter 12", "", None, Some(12.0), None),
            // `Book` marks a volume too, as long as a number follows it.
            ("Harry Potter Book 3", "Harry Potter", Some(3), None, None),
            ("Harry Potter book.3", "Harry Potter", Some(3), None, None),
            ("Harry Potter Book3", "Harry Potter", Some(3), None, None),
            ("The Book Thief", "The Book Thief", None, None, None),
            ("Notebook 3", "Notebook", Some(3), None, None),
            ("Picture book 2", "Picture", Some(2), None, None),
            // The title ends at the first marker.
            (
                "Berserk v01 The Black Swordsman",
                "Berserk",
                Some(1),
                None,
                None,
            ),
            (
                "Harry Potter Book 3 The Prisoner of Azkaban",
                "Harry Potter",
                Some(3),
                None,
                None,
            ),
            (
                "One Piece c001 Romance Dawn",
                "One Piece",
                None,
                Some(1.0),
                None,
            ),
            ("Berserk - v01 - Guts", "Berserk", Some(1), None, None),
            ("Berserk p4 cover", "Berserk", None, None, Some(4)),
            ("v01 Berserk", "Berserk", Some(1), None, None),
            // Without a marker, a bare number of up to three digits at the end is the volume.
            ("Picture Book 2", "Picture", Some(2), None, None),
            ("Picture album 2", "Picture album", Some(2), None, None),
            ("Berserk 001", "Berserk", Some(1), None, None),
            ("Berserk - 01", "Berserk", Some(1), None, None),
            (
                "Vinland Saga 07 (Digital)",
                "Vinland Saga",
                Some(7),
                None,
                None,
            ),
            ("Catch 22", "Catch", Some(22), None, None),
            (
                "Radio-Craft August 1936",
                "Radio Craft August 1936",
                None,
                None,
                None,
            ),
            ("1984", "1984", None, None, None),
            ("[Group] 12", "12", None, None, None),
            ("Version 2.0", "Version 2.0", None, None, None),
            ("COVID-19", "COVID 19", None, None, None),
            ("Berserk v01 extra 3", "Berserk", Some(1), None, None),
            // A name without any separator is split where its words meet.
            (
                "HellboyBPRDVolume10Title",
                "Hellboy BPRD",
                Some(10),
                None,
                None,
            ),
            ("BerserkV01", "Berserk", Some(1), None, None),
            ("Berserk01", "Berserk", Some(1), None, None),
            ("OnePieceChapter7", "One Piece", None, Some(7.0), None),
            (
                "[Group]HellboyBPRDVol2(Digital)",
                "Hellboy BPRD",
                Some(2),
                None,
                None,
            ),
            ("ÄrgerV2", "Ärger", Some(2), None, None),
            ("XMen", "X Men", None, None, None),
            ("ONEPIECE", "ONEPIECE", None, None, None),
            ("Berserk", "Berserk", None, None, None),
            ("進撃の巨人1", "進撃の巨人1", None, None, None),
            // One separator, and the name is left as written.
            ("Hellboy BPRDVol2", "Hellboy BPRDVol2", None, None, None),
            // In one without capitals, only a long marker followed by a number is cut out.
            (
                "hellboybprdvolume10title",
                "hellboybprd",
                Some(10),
                None,
                None,
            ),
            ("hellboyvol3", "hellboy", Some(3), None, None),
            ("onepiecechapter12", "onepiece", None, Some(12.0), None),
            ("HELLBOYVOLUME10", "HELLBOY", Some(10), None, None),
            ("bleach12", "bleach", Some(12), None, None),
            ("notebook2", "notebook", Some(2), None, None),
            ("revolver", "revolver", None, None, None),
            // A keyword of two letters or more may take a dot and a space; a lone letter can't.
            (
                "Hellboy Vol. 1 Seed of Destruction",
                "Hellboy",
                Some(1),
                None,
                None,
            ),
            ("Hellboy Vol. 1", "Hellboy", Some(1), None, None),
            ("Berserk Volume. 2", "Berserk", Some(2), None, None),
            ("One Piece Ch. 5", "One Piece", None, Some(5.0), None),
            ("One Piece Chapter. 5.5", "One Piece", None, Some(5.5), None),
            ("Berserk Page. 3", "Berserk", None, None, Some(3)),
            ("London c. 1850", "London c. 1850", None, None, None),
            // A comic's issue is its volume, and its title ends where its number begins.
            ("Saga #12", "Saga", Some(12), None, None),
            ("Saga #012 (2012) (Digital)", "Saga", Some(12), None, None),
            ("Saga # 3 The Will", "Saga", Some(3), None, None),
            ("Batman #1000", "Batman", Some(1000), None, None),
            ("#7 Saga", "Saga", Some(7), None, None),
            ("Saga #12.1", "Saga", None, None, None),
            (
                "C# 10 in a Nutshell",
                "C# 10 in a Nutshell",
                None,
                None,
                None,
            ),
        ] {
            let parsed = parse_name(name);
            assert_eq!(
                (
                    parsed.title.as_str(),
                    parsed.volume_number,
                    parsed.chapter_number,
                    parsed.page_number
                ),
                (title, volume, chapter, page),
                "{name}"
            );
        }
    }

    #[test]
    fn a_name_without_a_title_takes_the_nearest_folder_that_has_one() {
        let parsed = |path: &str, format| {
            Found {
                path: PathBuf::from(path),
                format,
            }
            .parsed_name()
        };

        let file = parsed("/books/Berserk/Chapter 12.cbz", BookFormat::Cbz);
        let nested = parsed("/books/Berserk/Vol 1/c013.cbz", BookFormat::Cbz);
        let pages = parsed("/books/Dune/v01", BookFormat::ImageComic);
        let numbered = parsed("/books/Berserk 2/c013.cbz", BookFormat::Cbz);
        let run_together = parsed("/books/HellboyBPRD/v01", BookFormat::ImageComic);

        assert_eq!(
            (file.title.as_str(), file.chapter_number),
            ("Berserk", Some(12.0))
        );
        assert_eq!(
            (nested.title.as_str(), nested.chapter_number),
            ("Berserk", Some(13.0)),
            "`Vol 1` names no title either"
        );
        assert_eq!(
            (pages.title.as_str(), pages.volume_number),
            ("Dune", Some(1))
        );
        assert_eq!(
            (numbered.title.as_str(), numbered.chapter_number),
            ("Berserk", Some(13.0)),
            "a folder's own number leaves its title"
        );
        assert_eq!(
            (run_together.title.as_str(), run_together.volume_number),
            ("Hellboy BPRD", Some(1)),
            "a folder's name is split as a file's is"
        );
    }

    #[test]
    fn a_book_named_by_its_chapter_alone_joins_its_folders_series() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let book = dir.write_cbz("Berserk/Chapter 12.cbz", &[("001.jpg", b"not a picture")]);

        store(&temp.db, &covers_in(&dir), directory, &found(&book)).unwrap();

        assert_eq!(
            series_rows(&temp.db),
            [("Berserk".to_string(), "berserk".to_string())]
        );
    }

    /// The title, volume, chapter and page stored for the book at `file_path`.
    fn stored_name(
        db: &Database,
        file_path: &Path,
    ) -> (String, Option<i64>, Option<f64>, Option<i64>) {
        db.setup_new_transaction(|conn| {
            Ok(conn
                .query_row(
                    "SELECT title, volume_number, chapter_number, page_number \
                     FROM books WHERE file_path = ?1",
                    [file_path.to_string_lossy()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .unwrap())
        })
        .unwrap()
    }

    #[test]
    fn a_path_parses_as_the_walk_stores_the_book_found_there() {
        let dir = TempDir::new();
        let temp = TempDatabase::open();
        // The directory's own folder names a title, which a title-less book at its root takes.
        let root = dir.path().join("Hellsing");
        dir.write_cbz(
            "Hellsing/Berserk/Berserk v03 c12.cbz",
            &[("001.jpg", b"not a picture")],
        );
        dir.write_cbz("Hellsing/v01.cbz", &[("001.jpg", b"not a picture")]);
        dir.write("Hellsing/Dune/v02/001.jpg", b"not a picture");
        let directory = add_directory(&temp.db, &root, None);
        let covers = covers_in(&dir);

        let books = walk(&root, &root, &Heartbeat::default()).books;
        for book in &books {
            store(&temp.db, &covers, directory, book).unwrap();
        }

        let stored: Vec<_> = books
            .iter()
            .map(|book| stored_name(&temp.db, &book.path))
            .collect();
        let previewed: Vec<_> = books
            .iter()
            .map(|book| {
                let parsed = parsed_name_at(&book.path, &book.format);
                (
                    parsed.title,
                    parsed.volume_number,
                    parsed.chapter_number,
                    parsed.page_number,
                )
            })
            .collect();
        assert_eq!(previewed, stored);
        assert_eq!(
            stored,
            [
                ("Berserk".to_string(), Some(3), Some(12.0), None),
                ("Dune".to_string(), Some(2), None, None),
                ("Hellsing".to_string(), Some(1), None, None),
            ],
            "a file in a folder, an image folder, and a title-less file at the root"
        );
    }

    fn scan_all(db: &Database, covers: &Covers) -> ScanReport {
        scan_with_books(
            db,
            covers,
            &ScanScope::All,
            &Heartbeat::default(),
            &mut |_| {},
        )
        .unwrap()
    }

    /// The id of the book stored at `file_path`, if one is.
    fn row_id(db: &Database, file_path: &Path) -> Option<i64> {
        use rusqlite::OptionalExtension;
        db.setup_new_transaction(|conn| {
            Ok(conn
                .query_row(
                    "SELECT id FROM books WHERE file_path = ?1",
                    [file_path.to_string_lossy()],
                    |row| row.get(0),
                )
                .optional()
                .unwrap())
        })
        .unwrap()
    }

    /// The title and volume stored for the book at `file_path`.
    fn title_and_volume(db: &Database, file_path: &Path) -> (String, Option<i64>) {
        db.setup_new_transaction(|conn| {
            Ok(conn
                .query_row(
                    "SELECT title, volume_number FROM books WHERE file_path = ?1",
                    [file_path.to_string_lossy()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap())
        })
        .unwrap()
    }

    /// A one-page CBZ at `name` in `dir`, its contents its own: no other file hashes alike.
    fn own_cbz(dir: &TempDir, name: &str) -> PathBuf {
        dir.write_cbz(name, &[("001.jpg", name.as_bytes())])
    }

    /// (added, moved, removed)
    fn changes_of(report: &ScanReport) -> (usize, usize, usize) {
        (report.added, report.moved, report.removed)
    }

    #[test]
    fn a_scan_measures_its_steps_the_bytes_it_hashed_and_its_slowest_books() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        let root = canonical(&dir);
        let directory = add_directory(&temp.db, &root, None);
        let big = dir.write_cbz("Manga/Berserk v01.cbz", &[("001.jpg", &[7; 300_000])]);
        let small = own_cbz(&dir, "Monster v01.cbz");
        dir.write("Pluto v01/001.jpg", &[1; 1_000]);
        dir.write("Pluto v01/002.jpg", &[2; 500]);
        let size = |path: &Path| fs::metadata(path).unwrap().len();
        let expected = BTreeSet::from([
            (
                "Manga/Berserk v01.cbz".to_string(),
                "cbz".to_string(),
                Some(size(&big)),
            ),
            (
                "Monster v01.cbz".to_string(),
                "cbz".to_string(),
                Some(size(&small)),
            ),
            (
                "Pluto v01".to_string(),
                "image_comic".to_string(),
                Some(1_500),
            ),
        ]);
        let slowest = |measures: &ScanMeasures| {
            assert!(
                measures
                    .slowest
                    .windows(2)
                    .all(|pair| pair[0].ms >= pair[1].ms),
                "slowest first: {measures:?}"
            );
            assert!(measures
                .slowest
                .iter()
                .all(|book| book.directory_id == directory));
            measures
                .slowest
                .iter()
                .map(|book| (book.relative_path.clone(), book.format.clone(), book.size))
                .collect::<BTreeSet<_>>()
        };
        let timed_scan = || {
            let started = Instant::now();
            let report = scan_all(&temp.db, &covers);
            (report, millis(started.elapsed()))
        };

        let (first, took) = timed_scan();
        let (again, took_again) = timed_scan();

        assert_eq!(first.added, 3);
        let measures = &first.measures;
        assert_eq!(measures.bytes_hashed, size(&big) + size(&small) + 1_500);
        assert_eq!(slowest(measures), expected);
        let steps = measures.walk_ms + measures.hash_ms + measures.details_ms + measures.store_ms;
        assert!(steps <= took, "no step counted twice: {steps} of {took} ms");
        assert_eq!(again.unchanged, 3);
        assert_eq!(
            again.measures.bytes_hashed, 0,
            "nothing changed, nothing hashed"
        );
        assert_eq!(
            slowest(&again.measures),
            expected,
            "an unchanged book's size is its row's"
        );
        let steps = again.measures.walk_ms
            + again.measures.hash_ms
            + again.measures.details_ms
            + again.measures.store_ms;
        assert!(steps <= took_again, "{steps} of {took_again} ms");
    }

    fn millis(duration: Duration) -> u64 {
        duration.as_millis() as u64
    }

    #[test]
    fn a_deleted_file_leaves_the_catalog_with_the_series_it_empties() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        add_directory(&temp.db, dir.path(), None);
        let berserk = own_cbz(&dir, "Berserk v01.cbz");
        let monster = own_cbz(&dir, "Monster v01.cbz");
        scan_all(&temp.db, &covers);

        fs::remove_file(&monster).unwrap();
        let report = scan_all(&temp.db, &covers);

        assert_eq!(changes_of(&report), (0, 0, 1));
        assert_eq!(row_id(&temp.db, &monster), None);
        assert!(row_id(&temp.db, &berserk).is_some());
        assert_eq!(
            series_rows(&temp.db),
            [("Berserk".to_string(), "berserk".to_string())]
        );
    }

    #[test]
    fn a_renamed_or_moved_file_keeps_its_row() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        add_directory(&temp.db, dir.path(), None);
        let first = own_cbz(&dir, "Berserk v01.cbz");
        own_cbz(&dir, "Berserk v02.cbz");
        scan_all(&temp.db, &covers);
        let id = row_id(&temp.db, &first).unwrap();
        let series = series_of(&temp.db, &first);

        let renamed = dir.path().join("Old").join("Berserk_v01.cbz");
        fs::create_dir_all(renamed.parent().unwrap()).unwrap();
        fs::rename(&first, &renamed).unwrap();
        let report = scan_all(&temp.db, &covers);

        assert_eq!(changes_of(&report), (0, 1, 0));
        assert_eq!(row_id(&temp.db, &renamed), Some(id), "the same row");
        assert_eq!(series_of(&temp.db, &renamed), series);
        assert_eq!(count(&temp.db, "books"), 2);
    }

    #[test]
    fn an_ebook_and_an_audio_book_of_one_title_make_two_series() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let v01 = dir.write_cbz("Dune v01.cbz", &[("001.jpg", b"one")]);
        dir.write("Dune v02/01.flac", b"two");
        dir.write("Dune v03/01.flac", b"three");
        let v04 = dir.write_cbz("Dune v04.cbz", &[("001.jpg", b"four")]);
        let (v02, v03) = (dir.path().join("Dune v02"), dir.path().join("Dune v03"));

        for book in [found(&v01), tracks(&v02), tracks(&v03), found(&v04)] {
            store(&temp.db, &covers, directory, &book).unwrap();
        }

        let read = series_of(&temp.db, &v01);
        let heard = series_of(&temp.db, &v02);
        assert_ne!(read, heard);
        assert_eq!(series_of(&temp.db, &v04), read);
        assert_eq!(series_of(&temp.db, &v03), heard);
        assert_eq!(
            series_rows(&temp.db),
            [
                ("Dune".to_string(), "dune".to_string()),
                ("Dune".to_string(), "dune".to_string())
            ]
        );
    }

    #[test]
    fn a_moved_audio_book_keeps_its_row_and_its_audio_series() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        add_directory(&temp.db, dir.path(), None);
        let ebook = own_cbz(&dir, "Dune v01.cbz");
        dir.write("Dune v02/01.flac", b"two");
        let audio_book = dir.path().join("Dune v02");
        scan_all(&temp.db, &covers);
        let id = row_id(&temp.db, &audio_book).unwrap();
        let heard = series_of(&temp.db, &audio_book);
        assert_ne!(heard, series_of(&temp.db, &ebook));

        let moved = dir.path().join("Audio").join("Dune v02");
        fs::create_dir_all(moved.parent().unwrap()).unwrap();
        fs::rename(&audio_book, &moved).unwrap();
        let report = scan_all(&temp.db, &covers);

        assert_eq!(changes_of(&report), (0, 1, 0));
        assert_eq!(row_id(&temp.db, &moved), Some(id), "the same row");
        assert_eq!(series_of(&temp.db, &moved), heard);
    }

    #[test]
    fn an_audio_book_whose_name_parses_differently_now_joins_the_audio_series() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        add_directory(&temp.db, dir.path(), None);
        let ebook = own_cbz(&dir, "Dune v01.cbz");
        dir.write("Dune v02/01.flac", b"two");
        dir.write("Dune v03/01.flac", b"three");
        let (v02, v03) = (dir.path().join("Dune v02"), dir.path().join("Dune v03"));
        scan_all(&temp.db, &covers);
        let heard = series_of(&temp.db, &v02);
        // As if older name rules had stored v03 under another title, in a series of its own.
        sql(
            &temp.db,
            "INSERT INTO series (name, match_key) VALUES ('Dune Messiah', 'dune messiah')",
        );
        sql(
            &temp.db,
            "UPDATE books SET title = 'Dune Messiah', series = \
             (SELECT id FROM series WHERE match_key = 'dune messiah') \
             WHERE file_path LIKE '%Dune v03'",
        );

        let report = scan_all(&temp.db, &covers);

        assert_eq!(report.updated, 1);
        assert_eq!(series_of(&temp.db, &v03), heard);
        assert_ne!(series_of(&temp.db, &v03), series_of(&temp.db, &ebook));
    }

    #[test]
    fn a_book_stored_under_older_name_rules_moves_to_the_series_its_name_finds_now() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        add_directory(&temp.db, dir.path(), None);
        let v01 = own_cbz(&dir, "Berserk v01 The Black Swordsman.cbz");
        let v02 = own_cbz(&dir, "Berserk v02 The Golden Age.cbz");
        let v03 = own_cbz(&dir, "Berserk v03 Conviction.cbz");
        let other = own_cbz(&dir, "Berserk The Golden Age.cbz");
        let books = [&v01, &v02, &v03, &other];
        scan_all(&temp.db, &covers);
        let ids = books.map(|book| row_id(&temp.db, book));
        // As the rules before a marker ended the title stored them: v02 in the series of the
        // book titled like it, v03 in one of its own.
        sql(
            &temp.db,
            "UPDATE books SET title = 'Berserk The Golden Age', series = \
             (SELECT id FROM series WHERE match_key = 'berserk the golden age') \
             WHERE file_path LIKE '%v02%'",
        );
        sql(
            &temp.db,
            "INSERT INTO series (name, match_key) VALUES ('Berserk Conviction', 'berserk conviction')",
        );
        sql(
            &temp.db,
            "UPDATE books SET title = 'Berserk Conviction', series = \
             (SELECT id FROM series WHERE match_key = 'berserk conviction') \
             WHERE file_path LIKE '%v03%'",
        );
        // An admin's new name keeps the series' match key.
        sql(
            &temp.db,
            "UPDATE series SET name = 'Berserk (Deluxe)' WHERE match_key = 'berserk'",
        );

        let report = scan_all(&temp.db, &covers);

        assert_eq!((report.updated, report.unchanged), (2, 2));
        assert_eq!(
            books.map(|book| row_id(&temp.db, book)),
            ids,
            "the same rows"
        );
        assert_eq!(
            title_and_volume(&temp.db, &v03),
            ("Berserk".to_string(), Some(3))
        );
        let berserk = series_of(&temp.db, &v01);
        assert_eq!(series_of(&temp.db, &v02), berserk);
        assert_eq!(series_of(&temp.db, &v03), berserk);
        assert_ne!(series_of(&temp.db, &other), berserk);
        assert_eq!(
            series_rows(&temp.db).into_iter().collect::<BTreeSet<_>>(),
            BTreeSet::from([
                ("Berserk (Deluxe)".to_string(), "berserk".to_string()),
                (
                    "Berserk The Golden Age".to_string(),
                    "berserk the golden age".to_string()
                ),
            ]),
            "the series v03 emptied is gone, the one still holding a book stays"
        );
    }

    #[test]
    fn a_book_whose_name_parses_as_it_was_stored_is_left_as_it_is() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        // A decimal chapter, a whole one SQLite stores as an integer, a page and a bare volume.
        for name in [
            "One Piece c01.5.cbz",
            "One Piece c12.cbz",
            "Berserk v01 p4.cbz",
            "Picture album 2.cbz",
        ] {
            let book = dir.write_cbz(name, &[("001.jpg", b"not a picture")]);
            store(&temp.db, &covers, directory, &found(&book)).unwrap();

            let again = store(&temp.db, &covers, directory, &found(&book));

            assert_eq!(again, Ok(Stored::Unchanged), "{name}");
        }
    }

    #[test]
    fn a_file_renamed_in_its_letter_case_only_keeps_its_row() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        add_directory(&temp.db, dir.path(), None);
        let book = own_cbz(&dir, "Berserk v01.cbz");
        scan_all(&temp.db, &covers);
        let id = row_id(&temp.db, &book).unwrap();

        let lower = dir.path().join("berserk v01.cbz");
        fs::rename(&book, &lower).unwrap();
        let report = scan_all(&temp.db, &covers);

        assert_eq!(changes_of(&report), (0, 1, 0));
        assert_eq!(row_id(&temp.db, &lower), Some(id));
    }

    #[test]
    fn a_copy_is_a_book_of_its_own() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        add_directory(&temp.db, dir.path(), None);
        let book = own_cbz(&dir, "Berserk v01.cbz");
        scan_all(&temp.db, &covers);
        let id = row_id(&temp.db, &book).unwrap();

        let copy = dir.path().join("Copy").join("Berserk v01.cbz");
        fs::create_dir_all(copy.parent().unwrap()).unwrap();
        fs::copy(&book, &copy).unwrap();
        let report = scan_all(&temp.db, &covers);

        assert_eq!(changes_of(&report), (1, 0, 0));
        assert_eq!(row_id(&temp.db, &book), Some(id));
        assert!(row_id(&temp.db, &copy).is_some());
    }

    #[test]
    fn a_book_moved_to_another_directory_takes_a_series_there() {
        let manga = TempDir::new();
        let comics = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        add_directory(&temp.db, manga.path(), None);
        let library = add_library(&temp.db, "Comics");
        let to = add_directory(&temp.db, comics.path(), Some(library));
        let book = own_cbz(&manga, "Berserk v01.cbz");
        // A second book keeps the folder from looking empty, like an unplugged drive.
        own_cbz(&manga, "Monster v01.cbz");
        scan_all(&temp.db, &covers);
        let id = row_id(&temp.db, &book).unwrap();
        let old_series = series_of(&temp.db, &book).unwrap();

        let moved = comics.path().join("Berserk v01.cbz");
        fs::create_dir_all(comics.path()).unwrap();
        fs::rename(&book, &moved).unwrap();
        let report = scan_all(&temp.db, &covers);

        assert_eq!(changes_of(&report), (0, 1, 0));
        assert_eq!(row_id(&temp.db, &moved), Some(id));
        assert_eq!(directory_of(&temp.db, &moved), Some(to));
        let new_series = series_of(&temp.db, &moved).unwrap();
        assert_ne!(new_series, old_series, "the series of its new directory");
        assert_eq!(links(&temp.db), [(library, new_series)]);
        assert_eq!(
            series_rows(&temp.db),
            [
                ("Monster".to_string(), "monster".to_string()),
                ("Berserk".to_string(), "berserk".to_string())
            ],
            "the series it left, now empty, is gone"
        );
    }

    /// A checkpoint at the start of `book_id`, under the arc `parent_id`; answers its id.
    fn checkpoint(db: &Database, book_id: i64, parent_id: Option<i64>) -> i64 {
        db.setup_new_transaction(|conn| {
            conn.execute(
                "INSERT INTO checkpoints (book_id, position, name, parent_id) \
                 VALUES (?1, 0, 'Arc', ?2)",
                rusqlite::params![book_id, parent_id],
            )
            .unwrap();
            Ok(conn.last_insert_rowid())
        })
        .unwrap()
    }

    fn arc_of(db: &Database, checkpoint_id: i64) -> Option<i64> {
        db.read_now(|conn| {
            Ok(conn
                .query_row(
                    "SELECT parent_id FROM checkpoints WHERE id = ?1",
                    [checkpoint_id],
                    |row| row.get(0),
                )
                .unwrap())
        })
        .unwrap()
    }

    #[test]
    fn a_book_moved_to_another_series_keeps_its_checkpoints_but_not_their_links_to_the_old_one() {
        let manga = TempDir::new();
        let comics = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        add_directory(&temp.db, manga.path(), None);
        add_directory(&temp.db, comics.path(), None);
        let moving = own_cbz(&manga, "Berserk v01.cbz");
        let staying = own_cbz(&manga, "Berserk v02.cbz");
        scan_all(&temp.db, &covers);
        let [moving_id, staying_id] =
            [&moving, &staying].map(|book| row_id(&temp.db, book).unwrap());
        let arc_staying = checkpoint(&temp.db, staying_id, None);
        let sub_arc_moving = checkpoint(&temp.db, moving_id, Some(arc_staying));
        let arc_moving = checkpoint(&temp.db, moving_id, None);
        let sub_arc_staying = checkpoint(&temp.db, staying_id, Some(arc_moving));
        let sub_arc_moving_too = checkpoint(&temp.db, moving_id, Some(arc_moving));

        let moved = comics.path().join("Berserk v01.cbz");
        fs::create_dir_all(comics.path()).unwrap();
        fs::rename(&moving, &moved).unwrap();
        let report = scan_all(&temp.db, &covers);

        assert_eq!(changes_of(&report), (0, 1, 0));
        assert_ne!(series_of(&temp.db, &moved), series_of(&temp.db, &staying));
        assert_eq!(
            [sub_arc_moving, sub_arc_staying, sub_arc_moving_too].map(|id| arc_of(&temp.db, id)),
            [None, None, Some(arc_moving)],
            "only the links within the moved volume stay"
        );
        assert_eq!(count(&temp.db, "checkpoints"), 5);
    }

    #[test]
    fn a_book_whose_name_finds_another_series_now_cuts_its_checkpoints_links_to_the_old_one() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        add_directory(&temp.db, dir.path(), None);
        own_cbz(&dir, "Berserk v01.cbz");
        let reparsed = own_cbz(&dir, "Berserk v02.cbz");
        let other = own_cbz(&dir, "Berserk Old v01.cbz");
        scan_all(&temp.db, &covers);
        // As older name rules might have stored it: in the series of the book titled like that.
        sql(
            &temp.db,
            "UPDATE books SET title = 'Berserk Old', series = \
             (SELECT id FROM series WHERE match_key = 'berserk old') \
             WHERE file_path LIKE '%Berserk v02%'",
        );
        let [reparsed_id, other_id] =
            [&reparsed, &other].map(|book| row_id(&temp.db, book).unwrap());
        let arc_other = checkpoint(&temp.db, other_id, None);
        let sub_arc_reparsed = checkpoint(&temp.db, reparsed_id, Some(arc_other));
        let arc_reparsed = checkpoint(&temp.db, reparsed_id, None);
        let sub_arc_other = checkpoint(&temp.db, other_id, Some(arc_reparsed));
        let sub_arc_reparsed_too = checkpoint(&temp.db, reparsed_id, Some(arc_reparsed));

        let report = scan_all(&temp.db, &covers);

        assert_eq!(report.updated, 1);
        assert_ne!(series_of(&temp.db, &reparsed), series_of(&temp.db, &other));
        assert_eq!(
            [sub_arc_reparsed, sub_arc_other, sub_arc_reparsed_too].map(|id| arc_of(&temp.db, id)),
            [None, None, Some(arc_reparsed)]
        );
    }

    #[cfg(unix)]
    #[test]
    fn nothing_leaves_a_directory_that_is_empty_missing_or_unreadable() {
        use std::os::unix::fs::PermissionsExt;
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        let [emptied, gone, closed] = [TempDir::new(), TempDir::new(), TempDir::new()];
        for dir in [&emptied, &gone, &closed] {
            add_directory(&temp.db, dir.path(), None);
            own_cbz(
                dir,
                &format!("{} v01.cbz", dir.path().display()).replace('/', "_"),
            );
        }
        scan_all(&temp.db, &covers);

        // An unplugged drive leaves its mount point empty.
        for entry in fs::read_dir(emptied.path()).unwrap() {
            fs::remove_file(entry.unwrap().path()).unwrap();
        }
        fs::rename(gone.path(), gone.path().with_extension("away")).unwrap();
        fs::set_permissions(closed.path(), fs::Permissions::from_mode(0o000)).unwrap();
        let report = scan_all(&temp.db, &covers);
        fs::set_permissions(closed.path(), fs::Permissions::from_mode(0o755)).unwrap();
        fs::rename(gone.path().with_extension("away"), gone.path()).unwrap();

        assert_eq!(report.removed, 0);
        assert_eq!(count(&temp.db, "books"), 3);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cant_be_read_keeps_its_books() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        add_directory(&temp.db, dir.path(), None);
        let locked = own_cbz(&dir, "Locked/Berserk v01.cbz");
        let deleted = own_cbz(&dir, "Monster v01.cbz");
        own_cbz(&dir, "Pluto v01.cbz");
        scan_all(&temp.db, &covers);

        fs::remove_file(&deleted).unwrap();
        let folder = locked.parent().unwrap();
        fs::set_permissions(folder, fs::Permissions::from_mode(0o000)).unwrap();
        let report = scan_all(&temp.db, &covers);
        fs::set_permissions(folder, fs::Permissions::from_mode(0o755)).unwrap();

        assert_eq!(report.removed, 1, "the deleted one only");
        assert!(row_id(&temp.db, &locked).is_some());
        assert_eq!(row_id(&temp.db, &deleted), None);
    }

    #[test]
    fn only_a_full_scan_removes_the_books_in_no_directory() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        add_directory(&temp.db, dir.path(), None);
        own_cbz(&dir, "Berserk v01.cbz");
        sql(
            &temp.db,
            "INSERT INTO series (name, match_key) VALUES ('Report', 'report')",
        );
        sql(
            &temp.db,
            "INSERT INTO books (title, author, format, language, tags, file_path, series) \
             VALUES ('Report', 'Unknown Author', 'pdf', 'Unknown', '', \
             '../Downloads/Report.pdf', (SELECT id FROM series WHERE name = 'Report'))",
        );

        let one_directory = scan_with_books(
            &temp.db,
            &covers,
            &ScanScope::folder(dir.path()),
            &Heartbeat::default(),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(one_directory.removed, 0);
        let full = scan_all(&temp.db, &covers);

        assert_eq!(full.removed, 1);
        assert_eq!(count(&temp.db, "books"), 1);
        assert_eq!(
            series_rows(&temp.db),
            [("Berserk".to_string(), "berserk".to_string())],
            "its series went with it"
        );
    }

    #[test]
    fn a_book_in_no_directory_whose_file_is_gone_is_found_again_where_it_moved() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let book = own_cbz(&dir, "Berserk v01.cbz");
        let hash = blake3::hash(&fs::read(&book).unwrap()).to_hex().to_string();
        // As a scan of `BOOK_DIRS` stored it, at a path whose file is gone.
        sql(
            &temp.db,
            &format!(
                "INSERT INTO books (title, author, format, language, tags, file_path, file_hash) \
                 VALUES ('Berserk', 'Unknown Author', 'cbz', 'Unknown', '', \
                 '../Downloads/Berserk v01.cbz', '{hash}')"
            ),
        );
        let id = row_id(&temp.db, Path::new("../Downloads/Berserk v01.cbz")).unwrap();

        let report = scan_all(&temp.db, &covers);

        assert_eq!(changes_of(&report), (0, 1, 0));
        assert_eq!(row_id(&temp.db, &book), Some(id));
        assert_eq!(directory_of(&temp.db, &book), Some(directory));
    }

    #[test]
    fn a_copy_never_takes_the_book_of_an_unplugged_drive() {
        let local = TempDir::new();
        let drive = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        add_directory(&temp.db, local.path(), None);
        add_directory(&temp.db, drive.path(), None);
        let original = own_cbz(&drive, "Berserk v01.cbz");
        scan_all(&temp.db, &covers);
        let id = row_id(&temp.db, &original).unwrap();

        let copy = local.path().join("Berserk v01.cbz");
        fs::create_dir_all(local.path()).unwrap();
        fs::copy(&original, &copy).unwrap();
        // Unplugged: the mount point stays, empty.
        fs::remove_file(&original).unwrap();
        let report = scan_with_books(
            &temp.db,
            &covers,
            &ScanScope::folder(local.path()),
            &Heartbeat::default(),
            &mut |_| {},
        )
        .unwrap();

        assert_eq!(changes_of(&report), (1, 0, 0));
        assert_eq!(row_id(&temp.db, &original), Some(id), "still the drive's");
    }

    #[test]
    fn a_full_scan_deletes_the_covers_no_row_names_but_the_fallback() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        fs::create_dir_all(&covers.folder).unwrap();
        let temp = TempDatabase::open();
        add_directory(&temp.db, dir.path(), None);
        let page = png(2, 3);
        let book = dir.write_cbz("Berserk v01.cbz", &[("001.png", &page)]);
        let library = add_library(&temp.db, "Manga");
        for name in ["chosen.png", "library.png", "orphan.png", DEFAULT_IMAGE] {
            fs::write(covers.path_of(name), name).unwrap();
        }
        fs::create_dir_all(covers.path_of("folder")).unwrap();
        scan_with_books(
            &temp.db,
            &covers,
            &ScanScope::folder(dir.path()),
            &Heartbeat::default(),
            &mut |_| {},
        )
        .unwrap();
        sql(&temp.db, "UPDATE series SET cover_image = 'chosen.png'");
        sql(
            &temp.db,
            &format!("UPDATE library SET cover_image = 'library.png' WHERE id = {library}"),
        );
        assert!(
            covers.path_of("orphan.png").exists(),
            "a directory scan tidies nothing"
        );

        // The others as well: a full scan deletes no cover while a module that names covers is
        // missing.
        let modules = Modules::new(vec![
            books_module(),
            reader(ModuleId::Music, &[]),
            reader(ModuleId::Video, &[]),
        ])
        .unwrap();
        bookserver_core::scanner::scan::scan(
            &temp.db,
            &covers,
            &modules,
            &ModuleSwitches::default(),
            &ScanScope::All,
            &Heartbeat::default(),
            &mut |_| {},
        )
        .unwrap();

        let book_cover = stored_cover(&temp.db, &book).expect("a cover");
        for kept in [
            book_cover.as_str(),
            "chosen.png",
            "library.png",
            DEFAULT_IMAGE,
            "folder",
        ] {
            assert!(covers.path_of(kept).exists(), "{kept} stays");
        }
        assert!(!covers.path_of("orphan.png").exists());
    }

    /// The canonical path of `dir`, made if it isn't there: the form an added directory is
    /// stored in, and the one a watcher reports.
    fn canonical(dir: &TempDir) -> PathBuf {
        fs::create_dir_all(dir.path()).unwrap();
        fs::canonicalize(dir.path()).unwrap()
    }

    fn scan_folder(db: &Database, covers: &Covers, folder: &Path) -> ScanReport {
        scan_with_books(
            db,
            covers,
            &ScanScope::folder(folder),
            &Heartbeat::default(),
            &mut |_| {},
        )
        .unwrap()
    }

    #[test]
    fn a_folder_scan_reads_that_folder_alone_and_removes_only_what_it_lost_there() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        let root = canonical(&dir);
        add_directory(&temp.db, &root, None);
        for name in [
            "Manga/Berserk v01.cbz",
            "Manga/Berserk v02.cbz",
            "Comics/Saga v01.cbz",
        ] {
            own_cbz(&dir, name);
        }
        scan_all(&temp.db, &covers);
        fs::remove_file(root.join("Manga/Berserk v02.cbz")).unwrap();
        fs::remove_file(root.join("Comics/Saga v01.cbz")).unwrap();
        own_cbz(&dir, "Manga/Berserk v03.cbz");

        let report = scan_folder(&temp.db, &covers, &root.join("Manga"));

        assert_eq!((report.added, report.unchanged, report.removed), (1, 1, 1));
        assert!(row_id(&temp.db, &root.join("Manga/Berserk v03.cbz")).is_some());
        assert!(
            row_id(&temp.db, &root.join("Comics/Saga v01.cbz")).is_some(),
            "outside the folder"
        );
        assert_eq!(scan_all(&temp.db, &covers).removed, 1);
    }

    #[test]
    fn a_folder_inside_a_directory_can_be_an_image_folder_book_itself() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        let root = canonical(&dir);
        add_directory(&temp.db, &root, None);
        dir.write("Pluto/1.jpg", b"page one");
        dir.write("Pluto/2.jpg", b"page two");

        let report = scan_folder(&temp.db, &covers, &root.join("Pluto"));

        assert_eq!(report.added, 1);
        assert!(row_id(&temp.db, &root.join("Pluto")).is_some());
    }

    #[test]
    fn a_file_moved_to_another_folder_keeps_its_row_when_that_folder_is_scanned_first() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        let root = canonical(&dir);
        add_directory(&temp.db, &root, None);
        own_cbz(&dir, "Inbox/Berserk v01.cbz");
        fs::create_dir_all(root.join("Manga")).unwrap();
        scan_all(&temp.db, &covers);
        let (old, new) = (
            root.join("Inbox/Berserk v01.cbz"),
            root.join("Manga/Berserk v01.cbz"),
        );
        let id = row_id(&temp.db, &old).unwrap();
        fs::rename(&old, &new).unwrap();

        let report = scan_folder(&temp.db, &covers, &root.join("Manga"));

        assert_eq!(changes_of(&report), (0, 1, 0));
        assert_eq!(row_id(&temp.db, &new), Some(id));
        let later = scan_folder(&temp.db, &covers, &root.join("Inbox"));
        assert_eq!(changes_of(&later), (0, 0, 0), "nothing left to remove");
    }

    #[test]
    fn a_file_is_hashed_in_chunks_with_a_sign_of_life_after_each() {
        let dir = TempDir::new();
        let bytes: Vec<u8> = (0..HASH_CHUNK * 5 / 2).map(|n| (n % 251) as u8).collect();
        let path = dir.write("Big v01.pdf", &bytes);
        let heartbeat = Heartbeat::default();
        let measure = Measure::default();

        let contents = read_contents(
            &Found {
                path,
                format: BookFormat::Pdf,
            },
            &heartbeat,
            &measure,
        )
        .unwrap();

        assert_eq!(contents.hash, blake3::hash(&bytes).to_hex().to_string());
        assert!(heartbeat.beats() >= 3, "{} beats", heartbeat.beats());
        measure.book(
            1,
            dir.path(),
            &dir.path().join("Big v01.pdf"),
            BookFormat::Pdf.as_str(),
            contents.size,
            Duration::ZERO,
        );
        let measures = measure.finish();
        assert_eq!(measures.bytes_hashed, bytes.len() as u64);
        assert_eq!(measures.slowest[0].size, Some(bytes.len() as u64));
    }

    #[test]
    fn the_walk_beats_for_every_entry_and_tells_where_it_is() {
        let dir = TempDir::new();
        dir.write("Manga/Berserk v01.cbz", b"cbz");
        dir.write("Manga/Pluto/1.jpg", b"page");
        let heartbeat = Heartbeat::default();
        heartbeat.in_directory(1, dir.path());

        walk(dir.path(), dir.path(), &heartbeat);

        // Entering the directory, then Manga, Berserk v01.cbz, Pluto and 1.jpg.
        assert_eq!(heartbeat.beats(), 5);
        assert_eq!(
            heartbeat.spot().unwrap().path,
            dir.path().join("Manga/Pluto/1.jpg")
        );
    }

    #[test]
    fn a_scan_given_up_on_from_the_start_adds_and_removes_nothing() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        add_directory(&temp.db, dir.path(), None);
        let lost = own_cbz(&dir, "Berserk v01.cbz");
        scan_all(&temp.db, &covers);
        fs::remove_file(&lost).unwrap();
        own_cbz(&dir, "Berserk v02.cbz");
        fs::create_dir_all(&covers.folder).unwrap();
        fs::write(covers.path_of("orphan.png"), b"orphan").unwrap();
        let heartbeat = Heartbeat::default();
        heartbeat.give_up();

        let result = scan_with_books(&temp.db, &covers, &ScanScope::All, &heartbeat, &mut |_| {});

        assert!(matches!(result, Err(AppErrors::Scan(ScanError::GivenUp))));
        assert!(row_id(&temp.db, &lost).is_some(), "the lost row stays");
        assert_eq!(count(&temp.db, "books"), 1, "nothing added");
        assert!(covers.path_of("orphan.png").exists());
    }

    #[test]
    fn a_scan_given_up_on_after_its_first_book_keeps_that_one_and_removes_nothing() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        add_directory(&temp.db, dir.path(), None);
        let lost = own_cbz(&dir, "Lost v01.cbz");
        scan_all(&temp.db, &covers);
        fs::remove_file(&lost).unwrap();
        // Pictures of their own, so each would get a cover file if it were read.
        for (name, width) in [("A v01.cbz", 2), ("B v01.cbz", 3), ("C v01.cbz", 4)] {
            dir.write_cbz(name, &[("001.png", &png(width, 3))]);
        }
        let heartbeat = Heartbeat::default();

        let result = scan_with_books(
            &temp.db,
            &covers,
            &ScanScope::All,
            &heartbeat,
            &mut |progress| {
                if progress.added == 1 {
                    heartbeat.give_up();
                }
            },
        );

        assert!(result.is_err());
        assert_eq!(
            count(&temp.db, "books"),
            2,
            "the lost row and the first book"
        );
        assert!(row_id(&temp.db, &lost).is_some());
        assert!(row_id(&temp.db, &dir.path().join("A v01.cbz")).is_some());
        assert_eq!(
            fs::read_dir(&covers.folder).unwrap().count(),
            1,
            "the books after it weren't even read"
        );
    }

    fn stored_author(db: &Database, file_path: &Path) -> String {
        db.setup_new_transaction(|conn| {
            Ok(conn
                .query_row(
                    "SELECT author FROM books WHERE file_path = ?1",
                    [file_path.to_string_lossy()],
                    |row| row.get(0),
                )
                .unwrap())
        })
        .unwrap()
    }

    fn epub_by(dir: &TempDir, name: &str, creator: &str) -> PathBuf {
        dir.write_epub(
            name,
            "content.opf",
            &package_document(&format!("<dc:creator>{creator}</dc:creator>"), ""),
            &[],
        )
    }

    #[test]
    fn a_new_book_takes_the_author_its_file_names_and_a_pdf_none() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let epub = epub_by(&dir, "The Bell Jar.epub", "Sylvia Plath");
        let cbz = dir.write_cbz(
            "Hellboy v01.cbz",
            &[
                ("001.jpg", b"not a picture"),
                (
                    "ComicInfo.xml",
                    b"<ComicInfo><Writer>Mike Mignola</Writer></ComicInfo>",
                ),
            ],
        );
        let pdf = dir.write("Article.pdf", b"%PDF-1.4 /Author (Whoever saved it)");
        let silent = dir.write_cbz("Pluto v01.cbz", &[("001.jpg", b"not a picture")]);

        for book in [&epub, &cbz, &pdf, &silent] {
            store(&temp.db, &covers, directory, &found(book)).unwrap();
        }

        assert_eq!(stored_author(&temp.db, &epub), "Sylvia Plath");
        assert_eq!(stored_author(&temp.db, &cbz), "Mike Mignola");
        assert_eq!(stored_author(&temp.db, &pdf), UNKNOWN_AUTHOR);
        assert_eq!(stored_author(&temp.db, &silent), UNKNOWN_AUTHOR);
    }

    #[test]
    fn a_stored_book_read_again_takes_its_file_s_author_only_while_it_has_none() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let epub = epub_by(&dir, "The Bell Jar.epub", "Sylvia Plath");
        store(&temp.db, &covers, directory, &found(&epub)).unwrap();

        // As migration 14 leaves a book stored before authors were read.
        sql(
            &temp.db,
            "UPDATE books SET author = 'Unknown Author', fingerprint = NULL",
        );
        assert!(matches!(
            store(&temp.db, &covers, directory, &found(&epub)).unwrap(),
            Stored::Updated(None)
        ));
        assert_eq!(stored_author(&temp.db, &epub), "Sylvia Plath");

        sql(
            &temp.db,
            "UPDATE books SET author = 'Set By Hand', fingerprint = NULL",
        );
        store(&temp.db, &covers, directory, &found(&epub)).unwrap();
        assert_eq!(stored_author(&temp.db, &epub), "Set By Hand");

        sql(&temp.db, "UPDATE books SET author = 'Unknown Author'");
        assert!(matches!(
            store(&temp.db, &covers, directory, &found(&epub)).unwrap(),
            Stored::Unchanged
        ));
        assert_eq!(
            stored_author(&temp.db, &epub),
            UNKNOWN_AUTHOR,
            "a file whose fingerprint is unchanged isn't read"
        );
    }

    #[test]
    fn a_changed_file_never_replaces_the_author_a_book_has() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let epub = epub_by(&dir, "The Bell Jar.epub", "Sylvia Plath");
        store(&temp.db, &covers, directory, &found(&epub)).unwrap();

        epub_by(&dir, "The Bell Jar.epub", "Victoria Lucas, her pen name");
        assert!(matches!(
            store(&temp.db, &covers, directory, &found(&epub)).unwrap(),
            Stored::Updated(None)
        ));

        assert_eq!(stored_author(&temp.db, &epub), "Sylvia Plath");
    }

    fn stored_description(db: &Database, file_path: &Path) -> Option<String> {
        db.setup_new_transaction(|conn| {
            Ok(conn
                .query_row(
                    "SELECT description FROM books WHERE file_path = ?1",
                    [file_path.to_string_lossy()],
                    |row| row.get(0),
                )
                .unwrap())
        })
        .unwrap()
    }

    fn epub_about(dir: &TempDir, name: &str, description: &str) -> PathBuf {
        dir.write_epub(
            name,
            "content.opf",
            &package_document(
                &format!("<dc:description>{description}</dc:description>"),
                "",
            ),
            &[],
        )
    }

    #[test]
    fn a_new_book_takes_the_description_its_file_states_and_a_pdf_none() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let epub = epub_about(&dir, "Dune.epub", "&lt;p&gt;Spice.&lt;/p&gt;");
        let cbz = dir.write_cbz(
            "Saga 001.cbz",
            &[
                ("001.jpg", b"not a picture"),
                (
                    "ComicInfo.xml",
                    b"<ComicInfo><Summary>Alana and Marko flee.</Summary></ComicInfo>",
                ),
            ],
        );
        let pdf = dir.write("Article.pdf", b"%PDF-1.4 /Subject (Physics)");
        let silent = dir.write_cbz("Pluto v01.cbz", &[("001.jpg", b"not a picture")]);

        for book in [&epub, &cbz, &pdf, &silent] {
            store(&temp.db, &covers, directory, &found(book)).unwrap();
        }

        assert_eq!(
            stored_description(&temp.db, &epub).as_deref(),
            Some("Spice.")
        );
        assert_eq!(
            stored_description(&temp.db, &cbz).as_deref(),
            Some("Alana and Marko flee.")
        );
        assert_eq!(stored_description(&temp.db, &pdf), None);
        assert_eq!(stored_description(&temp.db, &silent), None);
    }

    #[test]
    fn a_stored_book_read_again_takes_its_file_s_description_only_while_it_has_none() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let epub = epub_about(&dir, "Dune.epub", "Spice.");
        store(&temp.db, &covers, directory, &found(&epub)).unwrap();

        // As migration 17 leaves a book stored before descriptions were read.
        sql(
            &temp.db,
            "UPDATE books SET description = NULL, fingerprint = NULL",
        );
        assert!(matches!(
            store(&temp.db, &covers, directory, &found(&epub)).unwrap(),
            Stored::Updated(None)
        ));
        assert_eq!(
            stored_description(&temp.db, &epub).as_deref(),
            Some("Spice.")
        );

        sql(
            &temp.db,
            "UPDATE books SET description = 'From a provider', fingerprint = NULL",
        );
        store(&temp.db, &covers, directory, &found(&epub)).unwrap();
        assert_eq!(
            stored_description(&temp.db, &epub).as_deref(),
            Some("From a provider")
        );

        sql(&temp.db, "UPDATE books SET description = NULL");
        assert!(matches!(
            store(&temp.db, &covers, directory, &found(&epub)).unwrap(),
            Stored::Unchanged
        ));
        assert_eq!(
            stored_description(&temp.db, &epub),
            None,
            "a file whose fingerprint is unchanged isn't read"
        );
    }

    #[test]
    fn a_changed_file_never_replaces_the_description_a_book_has() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let epub = epub_about(&dir, "Dune.epub", "Spice.");
        store(&temp.db, &covers, directory, &found(&epub)).unwrap();

        epub_about(&dir, "Dune.epub", "A new edition's blurb.");
        assert!(matches!(
            store(&temp.db, &covers, directory, &found(&epub)).unwrap(),
            Stored::Updated(None)
        ));

        assert_eq!(
            stored_description(&temp.db, &epub).as_deref(),
            Some("Spice.")
        );
    }

    /// The display title stored for the book at `file_path`, and the version its details were
    /// read with.
    fn stored_details(db: &Database, file_path: &Path) -> (Option<String>, i64) {
        db.setup_new_transaction(|conn| {
            Ok(conn
                .query_row(
                    "SELECT display_title, details_version FROM books WHERE file_path = ?1",
                    [file_path.to_string_lossy()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap())
        })
        .unwrap()
    }

    /// An EPUB at `name` stating each of its details.
    fn epub_stating(
        dir: &TempDir,
        name: &str,
        title: &str,
        creator: &str,
        description: &str,
    ) -> PathBuf {
        dir.write_epub(
            name,
            "content.opf",
            &package_document(
                &format!(
                    "<dc:title>{title}</dc:title><dc:creator>{creator}</dc:creator>\
                     <dc:description>{description}</dc:description>"
                ),
                "",
            ),
            &[],
        )
    }

    fn dune(dir: &TempDir) -> PathBuf {
        epub_stating(dir, "Dune.epub", "Dune", "Frank Herbert", "Spice.")
    }

    fn titled(title: &str) -> (Option<String>, i64) {
        (Some(title.to_string()), DETAILS_VERSION)
    }

    #[test]
    fn a_new_book_takes_the_title_its_file_states_and_a_pdf_none_each_with_its_details_read() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let epub = epub_stating(
            &dir,
            "Lantern Keepers v01.epub",
            "The Lantern Keepers, Volume 1: The First Wick",
            "A. Writer",
            "Light.",
        );
        let cbz = dir.write_cbz(
            "Moth Patrol #1.cbz",
            &[
                ("001.jpg", b"not a picture"),
                (
                    "ComicInfo.xml",
                    b"<ComicInfo><Series>Moth Patrol</Series><Title>Lights Out</Title></ComicInfo>",
                ),
            ],
        );
        let pdf = dir.write("Article.pdf", b"%PDF-1.4 /Title (report-final.docx)");
        let silent = dir.write_cbz("Pluto v01.cbz", &[("001.jpg", b"not a picture")]);

        for book in [&epub, &cbz, &pdf, &silent] {
            assert_eq!(
                store(&temp.db, &covers, directory, &found(book)),
                Ok(Stored::Added)
            );
        }

        assert_eq!(
            stored_details(&temp.db, &epub),
            titled("The Lantern Keepers, Volume 1: The First Wick")
        );
        assert_eq!(stored_details(&temp.db, &cbz), titled("Lights Out"));
        assert_eq!(
            stored_details(&temp.db, &pdf),
            (None, 0),
            "read once PDFium is there"
        );
        assert_eq!(stored_details(&temp.db, &silent), (None, DETAILS_VERSION));
        assert_eq!(
            title_and_volume(&temp.db, &epub),
            ("Lantern Keepers".to_string(), Some(1)),
            "the name still places the book"
        );
    }

    #[test]
    fn a_book_whose_details_are_stale_has_them_read_once_more_without_its_file_hashed() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let epub = dune(&dir);
        store(&temp.db, &covers, directory, &found(&epub)).unwrap();
        // As migration 19 leaves a book stored before titles were read; hashing the file would
        // replace the stand-in hash.
        sql(
            &temp.db,
            "UPDATE books SET display_title = NULL, author = 'Unknown Author', \
             description = NULL, details_version = 0, file_hash = 'stand-in'",
        );

        let again = store(&temp.db, &covers, directory, &found(&epub));
        let then = store(&temp.db, &covers, directory, &found(&epub));

        assert_eq!(again, Ok(Stored::Updated(None)));
        assert_eq!(stored_details(&temp.db, &epub), titled("Dune"));
        assert_eq!(stored_author(&temp.db, &epub), "Frank Herbert");
        assert_eq!(
            stored_description(&temp.db, &epub).as_deref(),
            Some("Spice.")
        );
        assert_eq!(stored_row(&temp.db, &epub).1, "stand-in", "not hashed");
        assert_eq!(then, Ok(Stored::Unchanged), "read once");
    }

    #[test]
    fn stale_details_fill_only_what_a_book_lacks() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let epub = dune(&dir);
        store(&temp.db, &covers, directory, &found(&epub)).unwrap();
        sql(
            &temp.db,
            "UPDATE books SET display_title = 'Set By Hand', author = 'Set By Hand', \
             description = 'Set By Hand', details_version = 0",
        );

        let again = store(&temp.db, &covers, directory, &found(&epub));

        assert_eq!(again, Ok(Stored::Unchanged), "only stamped");
        assert_eq!(stored_details(&temp.db, &epub), titled("Set By Hand"));
        assert_eq!(stored_author(&temp.db, &epub), "Set By Hand");
        assert_eq!(
            stored_description(&temp.db, &epub).as_deref(),
            Some("Set By Hand")
        );
    }

    #[test]
    fn a_changed_file_never_replaces_the_display_title_a_book_has() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let epub = dune(&dir);
        store(&temp.db, &covers, directory, &found(&epub)).unwrap();

        epub_stating(&dir, "Dune.epub", "Dune: Deluxe", "Frank Herbert", "Spice.");
        let again = store(&temp.db, &covers, directory, &found(&epub));

        assert_eq!(again, Ok(Stored::Updated(None)), "its hash changed");
        assert_eq!(stored_details(&temp.db, &epub), titled("Dune"));
    }

    #[cfg(unix)]
    #[test]
    fn a_book_whose_file_states_no_details_is_stamped_and_not_opened_again() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let cbz = dir.write_cbz("Pluto v01.cbz", &[("001.png", &png(2, 3))]);
        store(&temp.db, &covers, directory, &found(&cbz)).unwrap();
        sql(&temp.db, "UPDATE books SET details_version = 0");

        let again = store(&temp.db, &covers, directory, &found(&cbz));
        fs::set_permissions(&cbz, fs::Permissions::from_mode(0o000)).unwrap();
        let then = store(&temp.db, &covers, directory, &found(&cbz));

        assert_eq!(again, Ok(Stored::Unchanged));
        assert_eq!(stored_details(&temp.db, &cbz), (None, DETAILS_VERSION));
        assert_eq!(then, Ok(Stored::Unchanged), "not opened");
    }

    #[cfg(unix)]
    #[test]
    fn a_book_whose_file_cant_be_opened_keeps_its_details_unread_until_it_can() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let epub = dune(&dir);
        store(&temp.db, &covers, directory, &found(&epub)).unwrap();
        sql(
            &temp.db,
            "UPDATE books SET display_title = NULL, details_version = 0",
        );

        fs::set_permissions(&epub, fs::Permissions::from_mode(0o000)).unwrap();
        let closed = store(&temp.db, &covers, directory, &found(&epub));
        let unread = stored_details(&temp.db, &epub);
        fs::set_permissions(&epub, fs::Permissions::from_mode(0o644)).unwrap();
        let open = store(&temp.db, &covers, directory, &found(&epub));

        assert_eq!(closed, Err(ScanProblem::FileUnreadable));
        assert_eq!(unread, (None, 0));
        assert_eq!(open, Ok(Stored::Updated(None)));
        assert_eq!(stored_details(&temp.db, &epub), titled("Dune"));
    }

    #[test]
    fn a_moved_book_keeps_its_details_as_they_were_read_until_the_next_scan() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        add_directory(&temp.db, dir.path(), None);
        let epub = dune(&dir);
        scan_all(&temp.db, &covers);
        sql(
            &temp.db,
            "UPDATE books SET display_title = NULL, details_version = 0",
        );

        let moved = dir.path().join("Herbert").join("Dune.epub");
        fs::create_dir_all(moved.parent().unwrap()).unwrap();
        fs::rename(&epub, &moved).unwrap();
        let report = scan_all(&temp.db, &covers);
        let after_move = stored_details(&temp.db, &moved);
        scan_all(&temp.db, &covers);

        assert_eq!(changes_of(&report), (0, 1, 0));
        assert_eq!(after_move, (None, 0), "the move reads no details");
        assert_eq!(stored_details(&temp.db, &moved), titled("Dune"));
    }

    /// The row of the book at `file_path` as the scan reads it, before it reads the file.
    fn row_as_read(db: &Database, file_path: &Path) -> WithId<BookMetadata> {
        let file_path = file_path.to_string_lossy().into_owned();
        db.search_for_single_row_with_id::<BookMetadata>(
            &[BookDatabaseColumns::FilePath],
            &[&file_path],
            QuerySeparator::And,
        )
        .unwrap()
        .expect("a stored book")
    }

    /// Reads the book at `path` and brings its row up to date, from `read`: its row as the scan read it before
    /// something else changed it.
    fn refresh_from(
        db: &Database,
        covers: &Covers,
        directory_id: i64,
        path: &Path,
        read: WithId<BookMetadata>,
    ) -> Result<Stored, ScanProblem> {
        let found = found(path);
        let print = fingerprint(&found);
        let no_helpers = PdfHelpers::none();
        let scanning = Scanning {
            db,
            covers,
            pdfs: &no_helpers.for_scan(),
            context: &ScanContext::default(),
            heartbeat: &Heartbeat::default(),
            measure: &Measure::default(),
            looking_up: Mutex::new(()),
        };
        let known = scanning.read_known(&found, read, print, &mut None)?;
        scanning.refresh(directory_id, &found, known)
    }

    #[test]
    fn a_field_filled_while_the_file_was_read_keeps_its_value() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let epub = dune(&dir);
        store(&temp.db, &covers, directory, &found(&epub)).unwrap();
        sql(
            &temp.db,
            "UPDATE books SET display_title = NULL, author = 'Unknown Author', \
             description = NULL, details_version = 0",
        );
        let read = row_as_read(&temp.db, &epub);
        // Filled by a merge, or by hand, while the scan reads the file.
        sql(
            &temp.db,
            "UPDATE books SET display_title = 'Meanwhile', author = 'Meanwhile', \
             description = 'Meanwhile'",
        );

        let outcome = refresh_from(&temp.db, &covers, directory, &epub, read);

        assert_eq!(outcome, Ok(Stored::Unchanged));
        assert_eq!(
            stored_details(&temp.db, &epub),
            (Some("Meanwhile".to_string()), 0),
            "details changed since they were read count as unread"
        );
        assert_eq!(stored_author(&temp.db, &epub), "Meanwhile");
        assert_eq!(
            stored_description(&temp.db, &epub).as_deref(),
            Some("Meanwhile")
        );
        store(&temp.db, &covers, directory, &found(&epub)).unwrap();
        assert_eq!(stored_details(&temp.db, &epub), titled("Meanwhile"));
    }

    #[test]
    fn a_detail_emptied_while_the_file_was_read_is_filled_at_the_next_scan() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let epub = dune(&dir);
        store(&temp.db, &covers, directory, &found(&epub)).unwrap();
        sql(&temp.db, "UPDATE books SET details_version = 0");
        let read = row_as_read(&temp.db, &epub);
        // Emptied by hand while the scan reads the file, which hands it back to the file.
        sql(&temp.db, "UPDATE books SET author = 'Unknown Author'");

        let outcome = refresh_from(&temp.db, &covers, directory, &epub, read);
        let unread = stored_details(&temp.db, &epub);
        let next = store(&temp.db, &covers, directory, &found(&epub));

        assert_eq!(outcome, Ok(Stored::Unchanged));
        assert_eq!(unread, (Some("Dune".to_string()), 0));
        assert_eq!(next, Ok(Stored::Updated(None)));
        assert_eq!(stored_author(&temp.db, &epub), "Frank Herbert");
        assert_eq!(stored_details(&temp.db, &epub), titled("Dune"));
    }

    /// The narrator and the length stored for the book at `file_path`.
    fn narrator_and_length(db: &Database, file_path: &Path) -> (Option<String>, Option<i64>) {
        db.setup_new_transaction(|conn| {
            Ok(conn
                .query_row(
                    "SELECT narrator, duration_ms FROM books WHERE file_path = ?1",
                    [file_path.to_string_lossy()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap())
        })
        .unwrap()
    }

    const NARRATED: Tagging = Tagging {
        items: &[
            (ItemKey::AlbumTitle, "Dune"),
            (ItemKey::AlbumArtist, "Frank Herbert"),
            (ItemKey::Comment, "Spice."),
        ],
        pictures: &[],
        narrators: &["Scott Brick"],
    };

    #[test]
    fn a_folder_of_tracks_is_stored_with_what_its_tags_state_its_length_and_its_cover() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let front = png(2, 3);
        let pictured = Tagging {
            pictures: &[(PictureType::CoverFront, &front)],
            ..NARRATED
        };
        dir.write_audio("Dune v01/1.flac", Silence::Flac, &pictured);
        dir.write_audio("Dune v01/2.flac", Silence::Flac, &Tagging::default());
        let dune = dir.path().join("Dune v01");

        let stored = store(&temp.db, &covers, directory, &tracks(&dune));

        assert_eq!(stored, Ok(Stored::Added));
        assert_eq!(stored_details(&temp.db, &dune), titled("Dune"));
        assert_eq!(stored_author(&temp.db, &dune), "Frank Herbert");
        assert_eq!(
            stored_description(&temp.db, &dune).as_deref(),
            Some("Spice.")
        );
        assert_eq!(
            narrator_and_length(&temp.db, &dune),
            (Some("Scott Brick".to_string()), Some(2000))
        );
        let cover = stored_cover(&temp.db, &dune).expect("a cover");
        assert_eq!(fs::read(covers.path_of(&cover)).unwrap(), front);
    }

    #[test]
    fn a_folder_of_discs_is_stored_as_one_book_its_length_over_every_disc() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let root = canonical(&dir);
        add_directory(&temp.db, &root, None);
        dir.write_audio("Dune v01/CD1/1.flac", Silence::Flac, &NARRATED);
        dir.write_audio("Dune v01/CD2/1.flac", Silence::Flac, &Tagging::default());
        dir.write_audio("Dune v01/CD2/2.mp3", Silence::Mp3, &Tagging::default());
        let dune = root.join("Dune v01");

        let report = scan_all(&temp.db, &covers);

        assert_eq!((report.added, report.failures.len()), (1, 0));
        assert_eq!(stored_details(&temp.db, &dune), titled("Dune"));
        let (narrator, length) = narrator_and_length(&temp.db, &dune);
        assert_eq!(narrator.as_deref(), Some("Scott Brick"));
        assert!(
            (3000..=3200).contains(&length.unwrap()),
            "three tracks of a second, the MP3's to its last whole frame: {length:?}"
        );
    }

    #[test]
    fn a_scan_of_one_disc_reads_its_whole_book_and_adds_no_book_of_the_disc() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let root = canonical(&dir);
        add_directory(&temp.db, &root, None);
        dir.write_audio("Dune v01/CD1/1.flac", Silence::Flac, &Tagging::default());
        dir.write_audio("Dune v01/CD2/1.flac", Silence::Flac, &Tagging::default());
        dir.write_audio("Hyperion/CD1/1.flac", Silence::Flac, &Tagging::default());
        dir.write_audio("Hyperion/Extras/1.flac", Silence::Flac, &Tagging::default());
        let dune = root.join("Dune v01");
        scan_all(&temp.db, &covers);
        let (id, _, _, _) = stored_row(&temp.db, &dune);

        dir.write_audio("Dune v01/CD2/2.flac", Silence::Flac, &Tagging::default());
        let report = scan_with_books(
            &temp.db,
            &covers,
            &ScanScope::Folders(BTreeSet::from([dune.join("CD1"), dune.join("CD2")])),
            &Heartbeat::default(),
            &mut |_| {},
        )
        .unwrap();

        assert_eq!(
            (
                report.added,
                report.updated,
                report.unchanged,
                report.removed
            ),
            (0, 1, 0, 0),
            "both discs name one book, read once"
        );
        assert_eq!(stored_row(&temp.db, &dune).0, id);
        assert_eq!(narrator_and_length(&temp.db, &dune).1, Some(3000));
        assert!(row_id(&temp.db, &dune.join("CD2")).is_none());
        let beside_other = scan_folder(&temp.db, &covers, &root.join("Hyperion/CD1"));
        assert_eq!(
            (beside_other.added, beside_other.unchanged),
            (0, 1),
            "a disc beside another subfolder is a book of its own"
        );
        assert!(row_id(&temp.db, &root.join("Hyperion/CD1")).is_some());
    }

    #[test]
    fn a_folder_of_tracks_that_gains_a_track_plays_longer() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        dir.write_audio("Dune v01/1.flac", Silence::Flac, &NARRATED);
        let dune = dir.path().join("Dune v01");
        store(&temp.db, &covers, directory, &tracks(&dune)).unwrap();

        dir.write_audio("Dune v01/2.flac", Silence::Flac, &Tagging::default());
        let again = store(&temp.db, &covers, directory, &tracks(&dune));

        assert_eq!(again, Ok(Stored::Updated(None)));
        assert_eq!(
            narrator_and_length(&temp.db, &dune),
            (Some("Scott Brick".to_string()), Some(2000)),
            "its length replaced, as a page count is"
        );
    }

    #[test]
    fn stale_details_give_an_audio_book_its_length_and_only_the_tags_it_lacks() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let m4b = dir.write_audio("Dune v01.m4b", Silence::M4b, &NARRATED);
        store(&temp.db, &covers, directory, &found(&m4b)).unwrap();
        // As the scan before this one stored it, without reading its tags.
        sql(
            &temp.db,
            "UPDATE books SET display_title = 'Set By Hand', author = 'Unknown Author',              narrator = NULL, duration_ms = NULL, details_version = 3",
        );

        let again = store(&temp.db, &covers, directory, &found(&m4b));

        assert_eq!(again, Ok(Stored::Updated(None)));
        assert_eq!(stored_details(&temp.db, &m4b), titled("Set By Hand"));
        assert_eq!(stored_author(&temp.db, &m4b), "Frank Herbert");
        let (narrator, length) = narrator_and_length(&temp.db, &m4b);
        assert_eq!(narrator.as_deref(), Some("Scott Brick"));
        let length = length.expect("a length");
        assert!((1000..=1200).contains(&length), "{length} ms");
    }

    #[test]
    fn a_narrator_set_while_the_file_was_read_keeps_its_value() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let m4b = dir.write_audio("Dune v01.m4b", Silence::M4b, &NARRATED);
        store(&temp.db, &covers, directory, &found(&m4b)).unwrap();
        sql(
            &temp.db,
            "UPDATE books SET narrator = NULL, details_version = 0",
        );
        let read = row_as_read(&temp.db, &m4b);
        sql(&temp.db, "UPDATE books SET narrator = 'Meanwhile'");

        let outcome = refresh_from(&temp.db, &covers, directory, &m4b, read);

        assert_eq!(outcome, Ok(Stored::Unchanged));
        assert_eq!(
            narrator_and_length(&temp.db, &m4b).0.as_deref(),
            Some("Meanwhile")
        );
        assert_eq!(
            stored_details(&temp.db, &m4b).1,
            0,
            "details changed since they were read count as unread"
        );
    }

    /// The volume, chapter and page stored for the book at `file_path`.
    fn numbers(db: &Database, file_path: &Path) -> (Option<i64>, Option<f64>, Option<i64>) {
        db.setup_new_transaction(|conn| {
            Ok(conn
                .query_row(
                    "SELECT volume_number, chapter_number, page_number FROM books \
                     WHERE file_path = ?1",
                    [file_path.to_string_lossy()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .unwrap())
        })
        .unwrap()
    }

    #[test]
    fn numbers_set_by_hand_stay_and_count_as_no_new_parse_while_the_title_still_parses() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let book = own_cbz(&dir, "Berserk_v01_c003.cbz");
        store(&temp.db, &covers, directory, &found(&book)).unwrap();
        let series = series_of(&temp.db, &book);
        // As `PATCH /books/{id}` sets them.
        sql(
            &temp.db,
            "UPDATE books SET volume_number = 41, chapter_number = 351.5, \
             hand_edited = 'volume_number,chapter_number'",
        );

        let again = store(&temp.db, &covers, directory, &found(&book));

        assert_eq!(again, Ok(Stored::Unchanged), "no new parse");
        assert_eq!(numbers(&temp.db, &book), (Some(41), Some(351.5), None));

        // As older name rules stored the title and a page: both parse again.
        sql(
            &temp.db,
            "UPDATE books SET title = 'Berserk Old Rules', page_number = 9",
        );
        let reparsed = store(&temp.db, &covers, directory, &found(&book));

        assert_eq!(reparsed, Ok(Stored::Updated(None)));
        assert_eq!(
            title_and_volume(&temp.db, &book),
            ("Berserk".to_string(), Some(41))
        );
        assert_eq!(numbers(&temp.db, &book), (Some(41), Some(351.5), None));
        assert_eq!(
            series_of(&temp.db, &book),
            series,
            "its name still places it"
        );
    }

    #[test]
    fn only_the_number_set_by_hand_stays_the_other_parses_again() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let book = own_cbz(&dir, "Berserk_v01_c003.cbz");
        store(&temp.db, &covers, directory, &found(&book)).unwrap();
        sql(
            &temp.db,
            "UPDATE books SET volume_number = 41, chapter_number = 7, \
             hand_edited = 'volume_number'",
        );

        let again = store(&temp.db, &covers, directory, &found(&book));

        assert_eq!(again, Ok(Stored::Updated(None)));
        assert_eq!(numbers(&temp.db, &book), (Some(41), Some(3.0), None));
    }

    #[test]
    fn a_moved_book_keeps_its_numbers_set_by_hand() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        add_directory(&temp.db, dir.path(), None);
        let berserk = own_cbz(&dir, "Berserk_v01_c003.cbz");
        let monster = own_cbz(&dir, "Monster_v01_c005.cbz");
        scan_all(&temp.db, &covers);
        let ids = [&berserk, &monster].map(|book| row_id(&temp.db, book));
        sql(
            &temp.db,
            "UPDATE books SET volume_number = 41, hand_edited = 'volume_number' \
             WHERE title = 'Berserk'",
        );
        sql(
            &temp.db,
            "UPDATE books SET chapter_number = 99.5, hand_edited = 'chapter_number' \
             WHERE title = 'Monster'",
        );

        let moves = [
            (
                &berserk,
                dir.path().join("Berserk").join("Berserk_v02_c004.cbz"),
            ),
            (
                &monster,
                dir.path().join("Monster").join("Monster_v03_c006.cbz"),
            ),
        ];
        for (from, to) in &moves {
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::rename(from, to).unwrap();
        }
        let report = scan_all(&temp.db, &covers);

        assert_eq!(changes_of(&report), (0, 2, 0));
        assert_eq!(
            moves.each_ref().map(|(_, to)| row_id(&temp.db, to)),
            ids,
            "the same rows"
        );
        assert_eq!(
            numbers(&temp.db, &moves[0].1),
            (Some(41), Some(4.0), None),
            "the chapter, not set by hand, takes the new name's"
        );
        assert_eq!(numbers(&temp.db, &moves[1].1), (Some(3), Some(99.5), None));
    }

    #[test]
    fn a_number_set_by_hand_while_the_file_was_read_keeps_its_value() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let book = own_cbz(&dir, "Berserk_v01_c003.cbz");
        store(&temp.db, &covers, directory, &found(&book)).unwrap();
        // As older name rules stored them: the scan parses both again.
        sql(
            &temp.db,
            "UPDATE books SET volume_number = 7, chapter_number = 8",
        );
        let read = row_as_read(&temp.db, &book);
        // Set by hand while the scan reads the file.
        sql(
            &temp.db,
            "UPDATE books SET volume_number = 41, hand_edited = 'volume_number'",
        );

        refresh_from(&temp.db, &covers, directory, &book, read).unwrap();

        assert_eq!(
            numbers(&temp.db, &book),
            (Some(41), Some(3.0), None),
            "the chapter still parses again"
        );
    }

    #[test]
    fn a_book_stored_again_meanwhile_keeps_what_that_write_read() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let epub = dune(&dir);
        store(&temp.db, &covers, directory, &found(&epub)).unwrap();
        sql(
            &temp.db,
            "UPDATE books SET display_title = NULL, fingerprint = NULL",
        );
        let read = row_as_read(&temp.db, &epub);
        sql(&temp.db, "UPDATE books SET fingerprint = 'another write'");

        let outcome = refresh_from(&temp.db, &covers, directory, &epub, read);

        assert_eq!(outcome, Ok(Stored::Unchanged));
        assert_eq!(stored_details(&temp.db, &epub).0, None);
        assert_eq!(
            stored_row(&temp.db, &epub).2.as_deref(),
            Some("another write")
        );
    }

    #[test]
    fn a_book_deleted_while_its_file_was_read_stays_deleted() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let epub = dune(&dir);
        store(&temp.db, &covers, directory, &found(&epub)).unwrap();
        sql(&temp.db, "UPDATE books SET details_version = 0");
        let read = row_as_read(&temp.db, &epub);
        sql(&temp.db, "DELETE FROM books");

        let outcome = refresh_from(&temp.db, &covers, directory, &epub, read);

        assert_eq!(outcome, Ok(Stored::Unchanged));
        assert_eq!(count(&temp.db, "books"), 0);
    }

    /// The page and word counts stored for the book at `file_path`.
    fn stored_length(db: &Database, file_path: &Path) -> (Option<i64>, Option<i64>) {
        db.setup_new_transaction(|conn| {
            Ok(conn
                .query_row(
                    "SELECT page_count, word_count FROM books WHERE file_path = ?1",
                    [file_path.to_string_lossy()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap())
        })
        .unwrap()
    }

    const FIXED_LAYOUT: &str = r#"<meta property="rendition:layout">pre-paginated</meta>"#;

    #[test]
    fn a_new_book_is_stored_with_its_pages_or_its_words() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let cbz = dir.write_cbz(
            "Berserk v01.cbz",
            &[("001.png", &png(2, 3)), ("002.png", &png(2, 3))],
        );
        dir.write("Pluto/1.png", &png(2, 3));
        dir.write("Pluto/2.png", &png(2, 3));
        dir.write("Pluto/3.png", &png(2, 3));
        let pluto = dir.path().join("Pluto");
        let flowing = dir.write_epub_chapters(
            "Dune.epub",
            "",
            &["<p>Three words here.</p>", "<p>Two more.</p>"],
        );
        let fixed = dir.write_epub_chapters("Cookbook.epub", FIXED_LAYOUT, &["", "", ""]);
        let pdf = dir.write("Article.pdf", b"%PDF-1.7 tiny");

        for book in [
            found(&cbz),
            folder(&pluto),
            found(&flowing),
            found(&fixed),
            found(&pdf),
        ] {
            store(&temp.db, &covers, directory, &book).unwrap();
        }

        assert_eq!(stored_length(&temp.db, &cbz), (Some(2), None));
        assert_eq!(stored_length(&temp.db, &pluto), (Some(3), None));
        assert_eq!(stored_length(&temp.db, &flowing), (None, Some(5)));
        assert_eq!(stored_length(&temp.db, &fixed), (Some(3), None));
        assert_eq!(stored_length(&temp.db, &pdf), (None, None), "no PDFium");
    }

    #[test]
    fn a_touched_book_is_not_measured_again_but_a_changed_one_is() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let epub = dir.write_epub_chapters("Dune.epub", "", &["<p>Three words here.</p>"]);
        set_time(&epub, 100);
        store(&temp.db, &covers, directory, &found(&epub)).unwrap();
        // A count no reading of the file gives.
        sql(&temp.db, "UPDATE books SET word_count = 999");

        set_time(&epub, 200);
        let touched = store(&temp.db, &covers, directory, &found(&epub));
        let after_touch = stored_length(&temp.db, &epub);
        dir.write_epub_chapters("Dune.epub", "", &["<p>Now four words here.</p>"]);
        let changed = store(&temp.db, &covers, directory, &found(&epub));

        assert_eq!(touched, Ok(Stored::Unchanged));
        assert_eq!(after_touch, (None, Some(999)), "not decompressed again");
        assert_eq!(changed, Ok(Stored::Updated(None)));
        assert_eq!(stored_length(&temp.db, &epub), (None, Some(4)));
    }

    #[test]
    fn a_book_whose_details_are_stale_gets_its_length_and_direction_without_its_file_hashed() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let cbz = dir.write_cbz(
            "Berserk v01.cbz",
            &[
                ("001.png", &png(2, 3)),
                ("002.png", &png(2, 3)),
                ("ComicInfo.xml", RIGHT_TO_LEFT),
            ],
        );
        store(&temp.db, &covers, directory, &found(&cbz)).unwrap();
        // As a scan of details version 1 left the book; hashing the file would replace the
        // stand-in hash.
        sql(
            &temp.db,
            "UPDATE books SET page_count = NULL, reading_direction = NULL, \
             details_version = 1, file_hash = 'stand-in'",
        );

        let again = store(&temp.db, &covers, directory, &found(&cbz));

        assert_eq!(again, Ok(Stored::Updated(None)));
        assert_eq!(stored_length(&temp.db, &cbz), (Some(2), None));
        assert_eq!(stored_direction(&temp.db, &cbz).as_deref(), Some("rtl"));
        assert_eq!(stored_details(&temp.db, &cbz).1, DETAILS_VERSION);
        assert_eq!(stored_row(&temp.db, &cbz).1, "stand-in", "not hashed");
    }

    #[test]
    fn a_fixed_layout_epub_stored_by_details_version_2_is_counted_again_without_its_pages_outside_the_reading_order(
    ) {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let epub = dir.write_epub_spine(
            "Cookbook.epub",
            r#"<meta property="rendition:layout">pre-paginated</meta>"#,
            &[("", true), ("", false), ("", true)],
        );
        store(&temp.db, &covers, directory, &found(&epub)).unwrap();
        // As version 2 counted it, every spine item a page; hashing the file would replace the
        // stand-in hash.
        sql(
            &temp.db,
            "UPDATE books SET page_count = 3, details_version = 2, file_hash = 'stand-in'",
        );

        let again = store(&temp.db, &covers, directory, &found(&epub));

        assert_eq!(again, Ok(Stored::Updated(None)));
        assert_eq!(stored_length(&temp.db, &epub), (Some(2), None));
        assert_eq!(stored_details(&temp.db, &epub).1, DETAILS_VERSION);
        assert_eq!(stored_row(&temp.db, &epub).1, "stand-in", "not hashed");
    }

    #[test]
    fn a_new_book_is_read_once_beside_its_hashing() {
        let dir = TempDir::new();
        let covers = covers_in(&dir);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let cbz = dir.write_cbz(
            "Berserk v01.cbz",
            &[
                ("001.png", &png(2, 3)),
                (
                    "ComicInfo.xml",
                    b"<ComicInfo><Title>Black Swordsman</Title><Writer>Kentaro Miura</Writer>\
                      <Summary>Guts.</Summary><Manga>YesAndRightToLeft</Manga></ComicInfo>",
                ),
            ],
        );

        store(&temp.db, &covers, directory, &found(&cbz)).unwrap();

        assert_eq!(stored_details(&temp.db, &cbz), titled("Black Swordsman"));
        assert_eq!(stored_author(&temp.db, &cbz), "Kentaro Miura");
        assert_eq!(stored_description(&temp.db, &cbz).as_deref(), Some("Guts."));
        assert_eq!(stored_direction(&temp.db, &cbz).as_deref(), Some("rtl"));
        assert_eq!(stored_length(&temp.db, &cbz), (Some(1), None));
        assert!(stored_cover(&temp.db, &cbz).is_some());
    }

    /// A library scanned by `threads` threads, then changed in every way a scan tells apart and
    /// scanned again: what both scans did, and every row they left.
    fn end_state(threads: usize) -> (Vec<ScanReport>, Vec<String>) {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        add_directory(&temp.db, dir.path(), None);
        let scan = || {
            let mut report = scan_with_threads(
                threads,
                &temp.db,
                &covers,
                &ScanScope::All,
                &Heartbeat::default(),
                &mut |_| {},
            )
            .unwrap();
            report.measures = ScanMeasures::default();
            report
        };
        for n in 1..=30 {
            dir.write_cbz(
                &format!("Berserk/Berserk v{n:02}.cbz"),
                &[("1.png", &png(n, 1))],
            );
        }
        // Large, so that the books behind it are read before it is.
        let page = vec![7; 3_000_000];
        dir.write_cbz("A first v01.cbz", &[("1.png", &page)]);
        for copy in ["Copy a.cbz", "Copy b.cbz"] {
            dir.write_cbz(copy, &[("1.png", &png(100, 1))]);
        }
        dir.write_cbz("Lost.cbz", &[("1.png", &png(101, 1))]);
        dir.write_cbz("Gone.cbz", &[("1.png", &png(102, 1))]);
        dir.write("Pluto/1.png", &png(103, 1));
        let first = scan();

        let at = |name: &str| dir.path().join(name);
        // One lost book, found again twice: the first in the walk's order is the moved one.
        fs::copy(at("Lost.cbz"), at("Found a.cbz")).unwrap();
        fs::rename(at("Lost.cbz"), at("Found b.cbz")).unwrap();
        fs::remove_file(at("Gone.cbz")).unwrap();
        // Two books that changed places.
        fs::rename(at("Berserk/Berserk v01.cbz"), at("swap")).unwrap();
        fs::rename(at("Berserk/Berserk v02.cbz"), at("Berserk/Berserk v01.cbz")).unwrap();
        fs::rename(at("swap"), at("Berserk/Berserk v02.cbz")).unwrap();
        // A folder moved whole, and a book rewritten.
        fs::create_dir_all(at("Naoki")).unwrap();
        fs::rename(at("Pluto"), at("Naoki/Pluto")).unwrap();
        dir.write_cbz("Copy a.cbz", &[("1.png", &png(104, 1)), ("2.png", b"2")]);
        let second = scan();

        let rows =
            temp.db
                .read_now(|conn| {
                    Ok(conn.prepare(
                "SELECT books.id, file_path, title, volume_number, page_count, file_hash, \
                 books.cover_image, details_version, series.name FROM books \
                 LEFT JOIN series ON series.id = books.series ORDER BY books.id",
            )
            .unwrap()
            .query_map([], |row| {
                let path: String = row.get(1)?;
                let text = format!(
                    "{} {:?} {} {:?} {:?} {:?} {:?} {} {:?}",
                    row.get::<_, i64>(0)?,
                    Path::new(&path).strip_prefix(dir.path()).unwrap(),
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, Option<String>>(8)?,
                );
                Ok((row.get::<_, String>(5)?, text))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap())
                })
                .unwrap();
        // An archive holds the time it was written, so each run hashes it otherwise: each hash is
        // told by its place among them.
        let mut hashes: Vec<String> = Vec::new();
        let rows = rows
            .into_iter()
            .map(|(hash, row)| {
                let place = hashes.iter().position(|known| *known == hash);
                let place = place.unwrap_or_else(|| {
                    hashes.push(hash.clone());
                    hashes.len() - 1
                });
                row.replace(&hash, &format!("#{place}"))
            })
            .collect();
        (vec![first, second], rows)
    }

    #[test]
    fn a_scan_ends_the_same_on_one_thread_and_on_several() {
        let one = end_state(1);
        let reports = &one.0;

        let second = &reports[1];
        assert_eq!(reports[0].added, 36);
        assert_eq!(
            (second.added, second.updated, second.moved, second.removed),
            (1, 3, 2, 1),
            "{second:?}"
        );
        for _ in 0..3 {
            assert_eq!(end_state(8), one);
        }
    }

    #[test]
    fn a_copy_of_a_lost_book_that_looked_moved_too_is_stored_with_its_details() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let lost = dune(&dir);
        store(&temp.db, &covers, directory, &found(&lost)).unwrap();
        let copies = ["a/Dune.epub", "b/Dune.epub"].map(|name| dir.path().join(name));
        for copy in &copies {
            fs::create_dir_all(copy.parent().unwrap()).unwrap();
            fs::copy(&lost, copy).unwrap();
        }
        fs::remove_file(&lost).unwrap();
        let no_helpers = PdfHelpers::none();
        let scanning = Scanning {
            db: &temp.db,
            covers: &covers,
            pdfs: &no_helpers.for_scan(),
            context: &ScanContext::default(),
            heartbeat: &Heartbeat::default(),
            measure: &Measure::default(),
            looking_up: Mutex::new(()),
        };

        // Both read before either is stored, as two threads do.
        let read = copies
            .each_ref()
            .map(|copy| scanning.read(&found(copy)).outcome.unwrap());
        for read in &read {
            assert!(matches!(read, Read::New(book) if book.pages.is_none()));
        }
        let [first, second] = read;
        let first = scanning.store(directory, &found(&copies[0]), first);
        let second = scanning.store(directory, &found(&copies[1]), second);

        assert_eq!(first, Ok(Stored::Moved(None)));
        assert_eq!(second, Ok(Stored::Added));
        assert_eq!(stored_details(&temp.db, &copies[1]), titled("Dune"));
    }

    #[test]
    fn a_scan_tells_how_many_threads_read_and_where_its_writer_waits() {
        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        add_directory(&temp.db, dir.path(), None);
        let books: Vec<PathBuf> = (1..=9)
            .map(|n| dir.write_cbz(&format!("Pluto v{n}.cbz"), &[("1.png", &png(n, 1))]))
            .collect();
        let heartbeat = Heartbeat::default();
        let mut spots = Vec::new();

        let report = scan_with_threads(
            3,
            &temp.db,
            &covers,
            &ScanScope::All,
            &heartbeat,
            &mut |progress| {
                if progress.added > 0 {
                    spots.push(heartbeat.spot().unwrap().path);
                }
            },
        )
        .unwrap();

        assert_eq!(report.measures.threads, 3);
        assert_eq!(spots, books, "the book being stored, never one read ahead");
    }

    #[test]
    fn pdfs_are_read_by_helpers_and_one_that_ends_its_helper_costs_itself_only() {
        use crate::scanner::{pdf_helpers::stand_in, pdf_messages::Answer};
        use std::sync::atomic::{AtomicBool, Ordering};

        let dir = TempDir::new();
        let cover_folder = TempDir::new();
        let covers = covers_in(&cover_folder);
        let temp = TempDatabase::open();
        let directory = add_directory(&temp.db, dir.path(), None);
        let pdfs: Vec<PathBuf> = (1..=12)
            .map(|n| dir.write(&format!("Dune v{n:02}.pdf"), format!("%PDF {n}").as_bytes()))
            .collect();
        let crashing = std::sync::Arc::new(AtomicBool::new(true));
        let crashes = crashing.clone();
        let helpers = stand_in::helpers(Duration::from_secs(20), move |path, _, say| {
            if path.ends_with("Dune v05.pdf") && crashes.load(Ordering::SeqCst) {
                return false;
            }
            say(Answer::Pages(7));
            say(Answer::Cover(bookserver_core::test_support::encoded_image(
                image::ImageFormat::Jpeg,
                2,
                3,
            )));
            say(Answer::Done);
            true
        });
        let scan = || {
            let target = ScanTarget {
                directory_id: directory,
                root: dir.path().to_path_buf(),
                folder: dir.path().to_path_buf(),
            };
            super::scan(
                &temp.db,
                &covers,
                &helpers,
                &[target],
                true,
                4,
                &Heartbeat::default(),
                &mut |_| {},
            )
            .unwrap()
        };

        let first = scan();
        crashing.store(false, Ordering::SeqCst);
        let second = scan();

        assert_eq!(first.added, 11);
        assert_eq!(
            first.failures,
            [ScanFailure {
                directory_id: directory,
                relative_path: "Dune v05.pdf".to_string(),
                error_key: ScanProblem::Panicked,
            }]
        );
        assert_eq!((second.added, second.unchanged), (1, 11), "tried again");
        for pdf in &pdfs {
            let cover = stored_cover(&temp.db, pdf).expect("a cover");
            assert!(covers.path_of(&cover).is_file());
            let pages = temp.db.read_now(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT page_count FROM books WHERE file_path = ?1",
                        [pdf.to_string_lossy()],
                        |row| row.get::<_, Option<i64>>(0),
                    )
                    .unwrap())
            });
            assert_eq!(pages.unwrap(), Some(7));
        }
    }
}
