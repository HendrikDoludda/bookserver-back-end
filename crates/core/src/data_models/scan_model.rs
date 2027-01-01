//! What a scan answers: the report of one run, and the status of the scan job.

use std::{
    cmp::Reverse,
    collections::BTreeSet,
    ops::Add,
    path::{Path, PathBuf},
};

use serde::Serialize;

/// What a scan did, as an admin gets it.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct ScanReport {
    /// Books or tracks this scan stored.
    pub added: usize,
    /// Stored books or tracks whose file changed — or that got a cover at last — read again.
    pub updated: usize,
    /// Books or tracks found stored already, left as they are.
    pub unchanged: usize,
    /// Stored books or tracks found at another path — renamed or moved — that kept their row.
    pub moved: usize,
    /// Stored books or tracks whose files are gone, removed from the catalog.
    pub removed: usize,
    /// What couldn't be read or stored: per directory, the folders the walk couldn't read, then
    /// the books or tracks.
    pub failures: Vec<ScanFailure>,
    pub measures: ScanMeasures,
}

/// Where a scan's time went. Each step is summed over the whole scan and its threads, in
/// milliseconds, so the steps can add up to more than the scan took.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ScanMeasures {
    /// Listing the folders for books or tracks.
    pub walk_ms: u64,
    /// Reading files whole to hash them.
    pub hash_ms: u64,
    /// Reading details and covers out of files, and writing the covers.
    pub details_ms: u64,
    /// Looking books up in the catalog and writing it.
    pub store_ms: u64,
    /// The most threads that read at once.
    pub threads: usize,
    pub bytes_hashed: u64,
    /// The books or tracks that took longest, slowest first; at most [`ScanMeasures::SLOWEST`].
    pub slowest: Vec<SlowBook>,
}

impl ScanReport {
    /// Adds `other`, the report of the next module's part of the same scan.
    pub fn join(&mut self, other: ScanReport) {
        self.added += other.added;
        self.updated += other.updated;
        self.unchanged += other.unchanged;
        self.moved += other.moved;
        self.removed += other.removed;
        self.failures.extend(other.failures);
        self.measures.join(other.measures);
    }
}

impl ScanMeasures {
    pub const SLOWEST: usize = 10;

    /// Adds `other`'s times and bytes, and keeps the slowest books and the most threads of both.
    fn join(&mut self, other: ScanMeasures) {
        self.walk_ms += other.walk_ms;
        self.hash_ms += other.hash_ms;
        self.details_ms += other.details_ms;
        self.store_ms += other.store_ms;
        self.threads = self.threads.max(other.threads);
        self.bytes_hashed += other.bytes_hashed;
        self.slowest.extend(other.slowest);
        // A stable sort: of two books as slow, the earlier module's stays first.
        self.slowest.sort_by_key(|book| Reverse(book.ms));
        self.slowest.truncate(Self::SLOWEST);
    }
}

/// A book or a track among a scan's slowest.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SlowBook {
    pub directory_id: i64,
    pub relative_path: String,
    /// As a book's `format` is spelled, or a track's extension.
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
    /// The file opens, but isn't a picture the server reads.
    PictureUnreadable,
    /// The picture has more pixels than the server unpacks.
    PictureTooLarge,
    /// The photo is stored, but its thumbnail couldn't be made or written.
    ThumbnailFailed,
    /// The file isn't text in UTF-8.
    TextUnreadable,
    /// The text has more lines, longer ones or more bytes than a report may.
    TextTooLarge,
    /// The file is no Word document, or one with a password, or too large.
    DocumentUnreadable,
    /// The file opens, but isn't a video ffprobe reads, or ffprobe took too long over it.
    VideoUnreadable,
    /// The file's name doesn't say which episode it is.
    EpisodeNotRecognised,
    /// No working ffprobe was found, so no video was read and none removed.
    FfprobeMissing,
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

/// How far a running scan got: the books or tracks its walk found, and how many of them it
/// handled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ScanProgress {
    pub found: usize,
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub moved: usize,
    pub failed: usize,
}

/// The progress of a module's part of a scan, counted on from the parts before it.
impl Add for ScanProgress {
    type Output = ScanProgress;

    fn add(self, more: ScanProgress) -> ScanProgress {
        ScanProgress {
            found: self.found + more.found,
            added: self.added + more.added,
            updated: self.updated + more.updated,
            unchanged: self.unchanged + more.unchanged,
            moved: self.moved + more.moved,
            failed: self.failed + more.failed,
        }
    }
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
            PictureUnreadable,
            PictureTooLarge,
            ThumbnailFailed,
            TextUnreadable,
            TextTooLarge,
            DocumentUnreadable,
            VideoUnreadable,
            EpisodeNotRecognised,
            FfprobeMissing,
            StoreFailed,
            Panicked,
            Stalled,
        ];
        // Stops compiling once a problem is added, so the list above can't miss it.
        for problem in &every {
            match problem {
                DirectoryMissing | DirectoryUnreadable | FolderUnreadable | FileUnreadable
                | PictureUnreadable | PictureTooLarge | ThumbnailFailed | TextUnreadable
                | TextTooLarge | DocumentUnreadable | VideoUnreadable | EpisodeNotRecognised
                | FfprobeMissing | StoreFailed | Panicked | Stalled => {}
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

    /// A book among the slowest: `name` in the directory `directory_id`, `ms` long.
    fn slow(directory_id: i64, name: &str, ms: u64) -> SlowBook {
        SlowBook {
            directory_id,
            relative_path: name.to_string(),
            format: "cbz".to_string(),
            size: None,
            ms,
        }
    }

    #[test]
    fn a_joined_report_sums_both_and_keeps_the_ten_slowest_books_of_both_slowest_first() {
        let failure = |directory_id| ScanFailure {
            directory_id,
            relative_path: String::new(),
            error_key: ScanProblem::DirectoryMissing,
        };
        let mut report = ScanReport {
            added: 1,
            updated: 2,
            unchanged: 3,
            moved: 4,
            removed: 5,
            failures: vec![failure(1)],
            measures: ScanMeasures {
                walk_ms: 10,
                hash_ms: 20,
                details_ms: 30,
                store_ms: 40,
                threads: 4,
                bytes_hashed: 50,
                slowest: (0..8).map(|n| slow(1, &format!("a{n}"), 100 - n)).collect(),
            },
        };
        let other = ScanReport {
            added: 10,
            updated: 20,
            unchanged: 30,
            moved: 40,
            removed: 50,
            failures: vec![failure(2), failure(3)],
            measures: ScanMeasures {
                walk_ms: 1,
                hash_ms: 2,
                details_ms: 3,
                store_ms: 4,
                threads: 1,
                bytes_hashed: 5,
                slowest: vec![slow(2, "b0", 200), slow(2, "b1", 99), slow(2, "b2", 1)],
            },
        };

        report.join(other);

        let slowest: Vec<&str> = report
            .measures
            .slowest
            .iter()
            .map(|book| book.relative_path.as_str())
            .collect();
        assert_eq!(
            slowest,
            ["b0", "a0", "a1", "b1", "a2", "a3", "a4", "a5", "a6", "a7"],
            "a book as slow as another stays after the earlier module's"
        );
        assert_eq!(
            ScanReport {
                measures: ScanMeasures {
                    slowest: Vec::new(),
                    ..report.measures
                },
                ..report
            },
            ScanReport {
                added: 11,
                updated: 22,
                unchanged: 33,
                moved: 44,
                removed: 55,
                failures: vec![failure(1), failure(2), failure(3)],
                measures: ScanMeasures {
                    walk_ms: 11,
                    hash_ms: 22,
                    details_ms: 33,
                    store_ms: 44,
                    threads: 4,
                    bytes_hashed: 55,
                    slowest: Vec::new(),
                },
            }
        );
    }

    #[test]
    fn progress_is_added_field_by_field() {
        let before = ScanProgress {
            found: 1,
            added: 2,
            updated: 3,
            unchanged: 4,
            moved: 5,
            failed: 6,
        };
        let more = ScanProgress {
            found: 10,
            added: 20,
            updated: 30,
            unchanged: 40,
            moved: 50,
            failed: 60,
        };

        assert_eq!(
            before + more,
            ScanProgress {
                found: 11,
                added: 22,
                updated: 33,
                unchanged: 44,
                moved: 55,
                failed: 66,
            }
        );
    }
}
