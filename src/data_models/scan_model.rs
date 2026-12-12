//! What a scan answers: the report of one run, and the status of the scan job.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use serde::Serialize;

/// What a scan did, as an admin gets it.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct ScanReport {
    /// Books this scan stored.
    pub added: usize,
    /// Stored books whose file changed — or that got a cover at last — read again.
    pub updated: usize,
    /// Books found stored already, left as they are.
    pub unchanged: usize,
    /// Stored books found at another path — renamed or moved — that kept their row.
    pub moved: usize,
    /// Stored books whose files are gone, removed from the catalog.
    pub removed: usize,
    /// What couldn't be read or stored: per directory, the folders the walk couldn't read, then
    /// the books.
    pub failures: Vec<ScanFailure>,
    pub measures: ScanMeasures,
}

/// Where a scan's time went. Each step is summed over the whole scan, in milliseconds.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ScanMeasures {
    /// Listing the folders for books.
    pub walk_ms: u64,
    /// Reading files whole to hash them.
    pub hash_ms: u64,
    /// Reading details and covers out of files, and writing the covers.
    pub details_ms: u64,
    /// Looking books up in the catalog and writing it.
    pub store_ms: u64,
    pub bytes_hashed: u64,
    /// The books that took longest, slowest first; at most [`ScanMeasures::SLOWEST`].
    pub slowest: Vec<SlowBook>,
}

impl ScanMeasures {
    pub const SLOWEST: usize = 10;
}

/// A book among a scan's slowest.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SlowBook {
    pub directory_id: i64,
    pub relative_path: String,
    /// As a book's `format` is spelled.
    pub format: String,
    /// Bytes; `None` when neither its file nor its row told.
    pub size: Option<u64>,
    /// Every step of it, in milliseconds.
    pub ms: u64,
}

/// A folder or a book a scan couldn't read or store.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ScanFailure {
    pub directory_id: i64,
    /// Relative to the directory; empty for the directory itself.
    pub relative_path: String,
    pub error_key: ScanProblem,
}

impl ScanFailure {
    /// The failure `error_key` at `path`, inside the directory `directory_id` at `root`.
    pub fn at(directory_id: i64, root: &Path, path: &Path, error_key: ScanProblem) -> ScanFailure {
        ScanFailure {
            directory_id,
            relative_path: relative_path(root, path),
            error_key,
        }
    }
}

/// `path` relative to the directory at `root`, as a scan answers it; empty for `root` itself.
pub fn relative_path(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path).to_string_lossy();
    // Only on Windows is every `\` a separator; elsewhere it may be part of a file's name.
    if cfg!(windows) {
        relative.replace('\\', "/")
    } else {
        relative.into_owned()
    }
}

/// Why a scan skipped a whole directory, a folder in it, or a book.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanProblem {
    /// The directory's folder is gone, as on an unplugged drive.
    DirectoryMissing,
    /// The directory's folder can't be read — macOS privacy settings keep some folders closed.
    DirectoryUnreadable,
    /// A folder inside the directory can't be read; the rest of it is scanned.
    FolderUnreadable,
    /// The book's file can't be opened or read to its end.
    FileUnreadable,
    /// The database didn't store the book; nothing of it was kept.
    StoreFailed,
    /// A library reading the book panicked.
    Panicked,
    /// The scan showed no sign of life for 2 minutes — a share that stopped answering — and was
    /// given up on; the path is where it got stuck.
    Stalled,
}

/// Where a scan reads: every added directory, or these folders — a directory's own, or one inside
/// it — each with everything in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanScope {
    All,
    Folders(BTreeSet<PathBuf>),
}

impl ScanScope {
    /// The folder at `path` alone.
    pub fn folder(path: impl Into<PathBuf>) -> ScanScope {
        ScanScope::Folders(BTreeSet::from([path.into()]))
    }

    /// One scope that reads what both read: a folder inside another adds nothing.
    pub fn merge(self, other: ScanScope) -> ScanScope {
        match (self, other) {
            (ScanScope::Folders(mut folders), ScanScope::Folders(more)) => {
                folders.extend(more);
                let all = folders.clone();
                folders.retain(|folder| {
                    !all.iter()
                        .any(|other| other != folder && folder.starts_with(other))
                });
                ScanScope::Folders(folders)
            }
            _ => ScanScope::All,
        }
    }
}

/// What asked for a scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanTrigger {
    /// An admin, through `POST /scan` or `POST /directories/{id}/scan`.
    Request,
    /// A directory was added.
    DirectoryAdded,
    /// Files changed in a watched directory.
    Watcher,
}

/// How far a running scan got: the books its walk found, and how many of them it handled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ScanProgress {
    pub found: usize,
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub moved: usize,
    pub failed: usize,
}

/// A scan asked for that hasn't started: every request since the last one started, merged.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PendingScan {
    pub scope: ScanScope,
    pub triggers: BTreeSet<ScanTrigger>,
}

/// What a running scan does now: list the books, then read them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanPhase {
    Walking,
    Reading,
}

/// The scan that runs now.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunningScan {
    pub scope: ScanScope,
    pub triggers: BTreeSet<ScanTrigger>,
    /// Unix seconds.
    pub started_at: i64,
    pub phase: ScanPhase,
    #[serde(flatten)]
    pub progress: ScanProgress,
    /// The book it reads now, relative to its directory; `None` while it walks.
    pub book: Option<String>,
    /// How long it has run, in seconds.
    pub elapsed_seconds: i64,
}

/// How a scan ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanOutcome {
    /// It ran to its end; what it couldn't read is among its failures.
    Completed,
    /// It stopped early — the directories couldn't be read, it panicked, or it was given up on
    /// when it stalled — and its counts are as far as it got.
    Failed,
}

/// The last scan that ended.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FinishedScan {
    pub scope: ScanScope,
    pub triggers: BTreeSet<ScanTrigger>,
    /// Unix seconds.
    pub started_at: i64,
    /// Unix seconds.
    pub finished_at: i64,
    pub outcome: ScanOutcome,
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub moved: usize,
    pub removed: usize,
    /// Every failure; `failures` lists the first 100.
    pub failure_count: usize,
    pub failures: Vec<ScanFailure>,
    /// `None` for a scan that stopped early.
    pub measures: Option<ScanMeasures>,
}

/// Whether a scan runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanState {
    #[default]
    Idle,
    Running,
}

/// What `GET /api/v1/scan/status` answers: whether a scan runs and how far it got, the scan that
/// waits, and how the last one ended.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ScanStatus {
    pub state: ScanState,
    pub current: Option<RunningScan>,
    pub pending: Option<PendingScan>,
    pub last: Option<FinishedScan>,
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::database_related_scripts::translation_seed;

    /// Every problem a scan reports.
    fn every_problem() -> Vec<ScanProblem> {
        use ScanProblem::*;
        let every = vec![
            DirectoryMissing,
            DirectoryUnreadable,
            FolderUnreadable,
            FileUnreadable,
            StoreFailed,
            Panicked,
            Stalled,
        ];
        // Stops compiling once a problem is added, so the list above can't miss it.
        for problem in &every {
            match problem {
                DirectoryMissing | DirectoryUnreadable | FolderUnreadable | FileUnreadable
                | StoreFailed | Panicked | Stalled => {}
            }
        }
        every
    }

    #[test]
    fn a_path_inside_a_directory_has_a_slash_between_its_names_on_every_system() {
        let root = Path::new("books");
        let book = root.join("Manga").join("Berserk").join("Berserk v01.cbz");

        assert_eq!(relative_path(root, &book), "Manga/Berserk/Berserk v01.cbz");
        assert_eq!(
            relative_path(root, &root.join("Monster v01.cbz")),
            "Monster v01.cbz"
        );
        assert_eq!(relative_path(root, root), "", "the directory itself");
    }

    #[cfg(not(windows))]
    #[test]
    fn a_backslash_in_a_name_outside_windows_is_kept() {
        let root = Path::new("/books");

        assert_eq!(
            relative_path(root, &root.join("Manga").join(r"AC\DC v01.cbz")),
            r"Manga/AC\DC v01.cbz"
        );
    }

    #[test]
    fn the_english_scan_problem_texts_cover_exactly_the_problems_a_scan_reports() {
        let reported: BTreeSet<String> = every_problem()
            .into_iter()
            .map(|problem| serde_json::to_value(problem).unwrap())
            .map(|key| key.as_str().unwrap().to_string())
            .collect();

        let catalog = translation_seed::shipped().unwrap();
        let texts: BTreeSet<String> = catalog
            .keys
            .keys()
            .filter(|key| key.namespace == "scan_problems")
            .map(|key| key.name.clone())
            .collect();
        assert_eq!(texts, reported);
    }
}
