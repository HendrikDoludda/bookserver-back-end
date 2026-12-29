//! The scan of a module whose items are single files: the walk that finds them, and the loops that
//! read them into the scan's report, one at a time or several at once.

use std::{
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    thread,
};

use tracing::warn;
use walkdir::WalkDir;

use crate::{
    data_models::scan_model::{ScanFailure, ScanProblem, ScanReport},
    scanner::{
        found_files::root_problem,
        heartbeat::Heartbeat,
        read_ahead::read_ahead,
        scan::{is_hidden, ScanTarget},
    },
};

/// What a walk found: the files the module reads, and the folders it couldn't read.
#[derive(Debug, Default)]
pub struct Walk {
    pub files: Vec<PathBuf>,
    pub problems: Vec<(PathBuf, ScanProblem)>,
}

/// The files `wanted` takes by their path in `folder` — the directory at `root`, or a folder
/// inside it — in name order, and what couldn't be read on the way. A symlink is never followed
/// and a hidden entry never read.
pub fn walk(
    root: &Path,
    folder: &Path,
    wanted: impl Fn(&Path) -> bool,
    heartbeat: &Heartbeat,
) -> Walk {
    let mut walk = Walk::default();
    if let Some(problem) = root_problem(root) {
        walk.problems.push((root.to_path_buf(), problem));
        return walk;
    }
    let entries = WalkDir::new(folder)
        .min_depth(if folder == root { 1 } else { 0 })
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|entry| !is_hidden(entry.file_name()));
    for entry in entries {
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
        // the directory.
        if entry.file_type().is_file() && wanted(entry.path()) {
            walk.files.push(entry.into_path());
        }
    }
    walk
}

/// How a found file left the scan.
#[derive(Debug, PartialEq)]
pub enum Stored {
    Added,
    /// Its contents changed, and it was read again.
    Updated,
    /// Left as it was, or only its fingerprint renewed.
    Unchanged,
    /// A row whose file this scan lost took it over.
    Moved,
}

/// Adds the walk's problems to `report`, then reads its files one at a time with `read`, telling
/// `after_each` the report so far. A file that fails — or makes a library reading it panic —
/// costs that file only.
pub fn record(
    report: &mut ScanReport,
    target: &ScanTarget,
    walk: Walk,
    mut read: impl FnMut(&Path) -> Result<Stored, ScanProblem>,
    after_each: impl FnMut(&ScanReport),
) {
    record_ahead(
        report,
        target,
        walk,
        1,
        |_| (),
        |_| {},
        |path, ()| read(path),
        after_each,
    );
}

/// As [`record`], but the files are read with `read` on up to `threads` threads at once and stored
/// one at a time with `store`, in the walk's order; `waiting` hears each file before it is waited
/// for.
#[allow(
    clippy::too_many_arguments,
    reason = "each is a separate piece of the scan; grouping them would only name the group"
)]
pub fn record_ahead<R: Send>(
    report: &mut ScanReport,
    target: &ScanTarget,
    walk: Walk,
    threads: usize,
    read: impl Fn(&Path) -> R + Sync,
    mut waiting: impl FnMut(&Path),
    mut store: impl FnMut(&Path, R) -> Result<Stored, ScanProblem>,
    mut after_each: impl FnMut(&ScanReport),
) {
    let failure =
        |path: &Path, problem| ScanFailure::at(target.directory_id, &target.root, path, problem);
    for (path, problem) in walk.problems {
        report.failures.push(failure(&path, problem));
    }
    after_each(report);
    let store = |path: &PathBuf, read: thread::Result<R>| {
        let outcome = read
            .and_then(|read| panic::catch_unwind(AssertUnwindSafe(|| store(path, read))))
            .unwrap_or_else(|_| {
                warn!("reading {path:?} panicked; the scan goes on");
                Err(ScanProblem::Panicked)
            });
        match outcome {
            Ok(Stored::Added) => report.added += 1,
            Ok(Stored::Updated) => report.updated += 1,
            Ok(Stored::Unchanged) => report.unchanged += 1,
            Ok(Stored::Moved) => report.moved += 1,
            Err(problem) => report.failures.push(failure(path, problem)),
        }
        after_each(report);
    };
    read_ahead(
        threads,
        &walk.files,
        |path| read(path),
        |path| waiting(path),
        store,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn a_walk_takes_the_wanted_files_in_name_order_and_no_hidden_one() {
        let dir = TempDir::new();
        for name in ["b/2.txt", "a/1.txt", "a/1.md", ".hidden/3.txt", ".4.txt"] {
            dir.write(name, b"a");
        }
        let root = dir.path();
        let texts = |path: &Path| path.extension().is_some_and(|extension| extension == "txt");

        let whole = walk(root, root, texts, &Heartbeat::default());
        let part = walk(root, &root.join("b"), texts, &Heartbeat::default());

        assert_eq!(whole.files, [root.join("a/1.txt"), root.join("b/2.txt")]);
        assert_eq!(part.files, [root.join("b/2.txt")]);
        assert!(whole.problems.is_empty() && part.problems.is_empty());
    }

    #[test]
    fn a_file_that_fails_or_panics_costs_that_file_only() {
        let root = Path::new("/files");
        let target = ScanTarget {
            directory_id: 1,
            root: root.to_path_buf(),
            folder: root.to_path_buf(),
        };
        let walk = Walk {
            files: ["1", "2", "3"].map(|name| root.join(name)).to_vec(),
            problems: vec![(root.join("Locked"), ScanProblem::FolderUnreadable)],
        };
        let mut report = ScanReport::default();
        let mut told = 0;

        record(
            &mut report,
            &target,
            walk,
            |path| match path.file_name().and_then(|name| name.to_str()) {
                Some("1") => Err(ScanProblem::FileUnreadable),
                Some("2") => panic!("a broken file"),
                _ => Ok(Stored::Added),
            },
            |_| told += 1,
        );

        assert_eq!(report.added, 1);
        let problems: Vec<_> = report
            .failures
            .iter()
            .map(|failure| (failure.relative_path.as_str(), failure.error_key))
            .collect();
        assert_eq!(
            problems,
            [
                ("Locked", ScanProblem::FolderUnreadable),
                ("1", ScanProblem::FileUnreadable),
                ("2", ScanProblem::Panicked),
            ]
        );
        assert_eq!(told, 4, "once before the files, then after each");
    }
}
