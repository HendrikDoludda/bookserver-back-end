//! Reports' scanner: each folder the core hands it walked once, each text file in it stored as a
//! report in a transaction of its own, a change made to one from outside taken in as edits, and the
//! reports whose files are gone deleted where the drive is surely there.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use tracing::info;

use crate::{
    files::{self, Found},
    report_errors::ReportError,
    report_models::{Report, ReportColumns},
    routes::live::OpenReports,
};
use bookserver_core::{
    data_models::{
        models::{QuerySeparator, WithId},
        scan_model::{ScanProblem, ScanProgress, ScanReport},
    },
    db::Database,
    error_types::AppErrors,
    scanner::{
        file_scan::{record, walk, Stored, Walk},
        found_files::{file_fingerprint, ScanContext},
        heartbeat::Heartbeat,
        measure::Measure,
        scan::{transaction, ScanTarget},
    },
};

/// Scans `targets` — reports' folders of the scan, as `Scanner::scan` hands them over — and answers
/// what it did. `progress` hears how many files the walk found, then how far the scan got after
/// each; `open` which reports changed. Once the worker gives up on `heartbeat`, it writes nothing
/// more.
pub fn scan(
    db: &Database,
    open: &OpenReports,
    targets: &[ScanTarget],
    heartbeat: &Heartbeat,
    progress: &mut dyn FnMut(ScanProgress),
) -> Result<ScanReport, AppErrors> {
    let started = Instant::now();
    let measure = Measure::default();
    // Every folder is walked before any file is read, so the progress knows how many there are.
    let walks: Vec<Walk> = measure.time(&measure.walk, || {
        targets
            .iter()
            .map(|target| {
                heartbeat.in_directory(target.directory_id, &target.root);
                walk(&target.root, &target.folder, files::is_report, heartbeat)
            })
            .collect()
    });
    let found = walks.iter().map(|walk| walk.files.len()).sum();
    progress(ScanProgress {
        found,
        ..ScanProgress::default()
    });
    let mut context = ScanContext::default();
    for (target, walk) in targets.iter().zip(&walks) {
        let found = walk.files.iter().map(PathBuf::as_path);
        context.add(target, found, &walk.problems);
    }
    let scanning = Scanning {
        db,
        open,
        context: &context,
        heartbeat,
        measure: &measure,
    };
    let mut report = ScanReport::default();
    for (target, walk) in targets.iter().zip(walks) {
        heartbeat.in_directory(target.directory_id, &target.root);
        record(
            &mut report,
            target,
            walk,
            |path| {
                if heartbeat.given_up() {
                    return Err(ScanProblem::Stalled);
                }
                heartbeat.at(path);
                scanning.store(target.directory_id, path)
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
    report.removed = scanning.remove_lost()?;
    report.measures = measure.finish();
    // Reports of a library that just got its folder, and files deleted while edits waited.
    open.files.write_all();
    log_ended(&report, found, started.elapsed());
    Ok(report)
}

/// The log line a scan that ran to its end leaves.
fn log_ended(report: &ScanReport, found: usize, took: Duration) {
    info!(
        "a scan of {found} reports ended in {took:.1?}: {} added, {} updated, {} unchanged, \
         {} moved, {} removed, {} failed",
        report.added,
        report.updated,
        report.unchanged,
        report.moved,
        report.removed,
        report.failures.len(),
    );
}

struct Scanning<'a> {
    db: &'a Database,
    open: &'a OpenReports,
    context: &'a ScanContext,
    heartbeat: &'a Heartbeat,
    measure: &'a Measure,
}

impl Scanning<'_> {
    /// Stores the file at `path` as a new report — or as a moved one, in the row whose file the
    /// scan's context shows gone — or takes in what changed in it since it was last read. It is
    /// read only when its fingerprint changed.
    fn store(&self, directory_id: i64, path: &Path) -> Result<Stored, ScanProblem> {
        // A path that isn't UTF-8 could only be stored altered, and its file never written.
        let file_path = path.to_str().ok_or(ScanProblem::FileUnreadable)?;
        let _held = files::hold(path);
        let Ok(metadata) = fs::symlink_metadata(path) else {
            // Renamed or deleted since the walk; the next scan meets it where it is.
            return Ok(Stored::Unchanged);
        };
        let stored = self.read(|conn| Ok(files::at_path(conn, file_path)?))?;
        let stored = match stored {
            Some(stored)
                if stored.data.file.fingerprint.is_some()
                    && stored.data.file.fingerprint == file_fingerprint(&metadata) =>
            {
                return Ok(Stored::Unchanged);
            }
            stored => stored,
        };
        let found = self
            .measure
            .time(&self.measure.details, || files::read(path))?;
        match stored {
            Some(stored) => self.refresh(directory_id, file_path, stored, &found),
            None => self.add(directory_id, file_path, &found),
        }
    }

    fn refresh(
        &self,
        directory_id: i64,
        file_path: &str,
        stored: WithId<Report>,
        found: &Found,
    ) -> Result<Stored, ScanProblem> {
        let report = &stored.data;
        let is_its_own = report.file.hash.is_some()
            || report.pending.as_ref().map(|(hash, _)| hash) == found.state.hash.as_ref();
        if !is_its_own {
            // The report was only meant to get this name, and someone else's file has it now.
            return self.write(|conn| {
                files::unplace(conn, stored.id)?;
                files::import(conn, directory_id, file_path, found)?;
                Ok(Stored::Added)
            });
        }
        let changed = self.write(|conn| files::take_in(conn, stored.id, found))?;
        if changed {
            self.open.wake(stored.id);
            return Ok(Stored::Updated);
        }
        Ok(Stored::Unchanged)
    }

    fn add(
        &self,
        directory_id: i64,
        file_path: &str,
        found: &Found,
    ) -> Result<Stored, ScanProblem> {
        if let Some((id, old_path)) = self
            .moved_from(found)
            .map_err(|_| ScanProblem::StoreFailed)?
        {
            let taken = self.write(|conn| {
                let still_there = files::row(conn, id)?
                    .is_some_and(|report| report.file_path.as_ref() == Some(&old_path));
                if !still_there {
                    return Ok(false);
                }
                files::update(
                    conn,
                    id,
                    &[
                        (
                            ReportColumns::LibraryId,
                            &files::library_of(conn, directory_id)?,
                        ),
                        (ReportColumns::DirectoryId, &directory_id),
                        (ReportColumns::FilePath, &file_path),
                        (ReportColumns::Title, &files::title_of(Path::new(file_path))),
                        (ReportColumns::Fingerprint, &found.state.fingerprint),
                    ],
                )?;
                Ok(true)
            })?;
            if taken {
                self.open.wake(id);
                return Ok(Stored::Moved);
            }
        }
        self.write(|conn| {
            files::import(conn, directory_id, file_path, found)?;
            Ok(Stored::Added)
        })
    }

    /// The report a new file with the contents of `found` was moved from, as `(id, stored path)`:
    /// one whose file is gone from where it was, so a copy never takes another file's report.
    fn moved_from(&self, found: &Found) -> Result<Option<(i64, String)>, AppErrors> {
        let reports = self.db.search_for_multiple_rows_with_id::<Report>(
            &[ReportColumns::FileHash],
            &[&found.state.hash],
            QuerySeparator::And,
        )?;
        for WithId { id, data } in reports {
            let (Some(directory_id), Some(path)) = (data.directory_id, data.file_path) else {
                continue;
            };
            // The app may have made or renamed it since the walk, which then never met it.
            if self.context.gone(self.db, Some(directory_id), &path)?
                && !files::is_there(Path::new(&path))
            {
                return Ok(Some((id, path)));
            }
        }
        Ok(None)
    }

    /// Deletes the reports of the available directories this scan read whose files are gone;
    /// answers how many went. One with edits its file never got stays, and its file is written
    /// again.
    fn remove_lost(&self) -> Result<usize, AppErrors> {
        let mut removed = 0;
        for directory_id in self.context.available_directories() {
            let reports = self.db.search_for_multiple_rows_with_id::<Report>(
                &[ReportColumns::DirectoryId],
                &[&directory_id],
                QuerySeparator::And,
            )?;
            for WithId { id, data } in reports {
                let Some(path) = data.file_path else { continue };
                if data.file.fingerprint.is_none() || !self.context.lost(Some(directory_id), &path)
                {
                    continue;
                }
                let _held = files::hold(Path::new(&path));
                if files::is_there(Path::new(&path)) {
                    continue;
                }
                let gone = transaction(self.db, self.heartbeat, |conn| {
                    let Some(report) = files::row(conn, id)? else {
                        return Ok(false);
                    };
                    if report.file_path.as_ref() != Some(&path) {
                        return Ok(false);
                    }
                    if report.waits_for_file() {
                        files::update(conn, id, &[(ReportColumns::Fingerprint, &None::<String>)])?;
                        return Ok(false);
                    }
                    Database::remove_entry_with_connection::<Report>(conn, id)?;
                    Ok(true)
                })?;
                if gone {
                    self.open.wake(id);
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }

    fn read<T>(
        &self,
        operation: impl FnOnce(&rusqlite::Connection) -> Result<T, AppErrors>,
    ) -> Result<T, ScanProblem> {
        self.db
            .read_now(operation)
            .map_err(|_| ScanProblem::StoreFailed)
    }

    fn write<T>(
        &self,
        operation: impl FnOnce(&rusqlite::Connection) -> Result<T, AppErrors>,
    ) -> Result<T, ScanProblem> {
        self.measure
            .time(&self.measure.store, || {
                transaction(self.db, self.heartbeat, operation)
            })
            .map_err(|error| match error.module::<ReportError>() {
                Some(ReportError::Full) => ScanProblem::TextTooLarge,
                _ => ScanProblem::StoreFailed,
            })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{
        reports_module::ReportsModule,
        routes::reports,
        test_support::{insert_reports_library, ReportFolder},
    };
    use bookserver_core::{data_models::scan_model::ScanScope, modules::Module};

    fn counts(report: &ScanReport) -> [usize; 5] {
        [
            report.added,
            report.updated,
            report.unchanged,
            report.moved,
            report.removed,
        ]
    }

    #[tokio::test]
    async fn text_files_become_reports_titled_by_their_names() {
        let files = ReportFolder::new();
        files.put("Trip.md", "# Trip\n\nRome\n");
        files.put("Work/2026/Plan.MARKDOWN", "a");
        files.put("Empty.md", "");
        files.put("Letter.docx", "no text");
        files.put(".obsidian/notes.md", "hidden");
        files.put("Work/.draft.md", "hidden");

        assert_eq!(counts(&files.scan()), [3, 0, 0, 0, 0]);
        let id = files.id_of("Trip.md");
        assert_eq!(files.text(id), ["# Trip", "", "Rome"]);
        let report = files.report(id);
        assert_eq!((report.title.as_str(), report.created_by), ("Trip", None));
        assert_eq!((report.revision, report.library_id), (0, files.library));
        assert_eq!(
            files.report(files.id_of("Work/2026/Plan.MARKDOWN")).title,
            "Plan"
        );
        assert_eq!(files.text(files.id_of("Empty.md")), [""; 0]);
        assert_eq!(counts(&files.scan()), [0, 0, 3, 0, 0]);
    }

    #[tokio::test]
    async fn the_text_a_file_came_with_stays_in_its_history() {
        let files = ReportFolder::new();
        let path = files.put("Trip.md", "one\ntwo\n");
        files.scan();
        let id = files.id_of("Trip.md");
        files.edit_line(id, "one", "app").await;
        files.write(id);
        fs::write(&path, "app\ntwo\nfile\n").unwrap();
        assert_eq!(counts(&files.scan()), [0, 1, 0, 0, 0]);

        let db = || Arc::clone(&files.temp.db);
        let versions = reports::versions(db(), files.user, id).await.unwrap();
        let revisions: Vec<i64> = versions.iter().map(|version| version.revision).collect();
        assert_eq!(revisions, [2, 0]);
        let open = OpenReports::default();
        reports::restore(db(), open, files.user, id, 0)
            .await
            .unwrap();
        files.write(id);
        assert_eq!(files.read("Trip.md"), "one\ntwo\n");
    }

    #[tokio::test]
    async fn a_moved_file_keeps_its_report_and_a_copy_gets_its_own() {
        let files = ReportFolder::new();
        let old = files.put("Trip.md", "one\n");
        files.scan();
        let id = files.id_of("Trip.md");
        files.edit_line(id, "one", "two").await;
        files.write(id);

        files.put("Copy.md", "two\n");
        assert_eq!(counts(&files.scan()), [1, 0, 1, 0, 0]);
        assert_ne!(files.id_of("Copy.md"), id);

        fs::create_dir(files.root.join("Old")).unwrap();
        fs::rename(&old, files.root.join("Old/Rome.md")).unwrap();
        // With an edit its file doesn't have yet.
        files.append(id, "three").await;
        assert_eq!(counts(&files.scan()), [0, 0, 1, 1, 0]);
        assert_eq!(files.id_of("Old/Rome.md"), id);
        assert_eq!(files.report(id).title, "Rome");
        files.write(id);
        assert_eq!(files.read("Old/Rome.md"), "two\nthree\n");
        assert!(!old.exists());
    }

    #[tokio::test]
    async fn a_file_moved_into_another_librarys_folder_takes_its_report_along() {
        let files = ReportFolder::new();
        let old = files.put("Trip.md", "one\n");
        files.put("Stays.md", "x\n");
        files.scan();
        let id = files.id_of("Trip.md");
        let other = files.dir.path().canonicalize().unwrap().join("other");
        fs::create_dir(&other).unwrap();
        let library = files.sql(|conn| {
            let library = insert_reports_library(conn, "Other");
            conn.execute(
                "INSERT INTO directories (path, library_id) VALUES (?1, ?2)",
                rusqlite::params![other.to_str().unwrap(), library],
            )
            .unwrap();
            library
        });
        fs::rename(old, other.join("Trip.md")).unwrap();
        assert_eq!(counts(&files.scan()), [0, 0, 1, 1, 0]);
        assert_eq!(files.report(id).library_id, library);
    }

    #[tokio::test]
    async fn a_deleted_files_report_goes_unless_it_holds_edits_the_file_never_got() {
        let files = ReportFolder::new();
        files.put("Keep.md", "x\n");
        for name in ["Gone.md", "Edited.md"] {
            files.put(name, &format!("{name}\n"));
        }
        files.scan();
        let edited = files.id_of("Edited.md");
        files.append(edited, "app").await;
        for name in ["Gone.md", "Edited.md"] {
            fs::remove_file(files.root.join(name)).unwrap();
        }
        let gone = files::write(&files.temp.db, edited).unwrap();
        assert_eq!(gone, files::Written::Gone(files.root.clone()));

        assert_eq!(counts(&files.scan()), [0, 0, 1, 0, 1]);
        files.write(edited);
        assert_eq!(files.names(), ["Edited.md", "Keep.md"]);
        assert_eq!(files.read("Edited.md"), "Edited.md\napp\n");
    }

    #[tokio::test]
    async fn an_unplugged_drive_deletes_nothing() {
        let files = ReportFolder::new();
        files.put("Trip.md", "one\n");
        files.scan();
        let id = files.id_of("Trip.md");
        let away = files.dir.path().join("unplugged");
        fs::rename(&files.root, &away).unwrap();
        assert_eq!(files.scan().removed, 0);
        fs::create_dir(&files.root).unwrap();
        assert_eq!(files.scan().removed, 0);
        assert_eq!(files.text(id), ["one"]);
    }

    #[tokio::test]
    async fn a_file_that_is_no_report_is_named_and_left_alone() {
        let files = ReportFolder::new();
        let latin = files.root.join("Latin.md");
        fs::write(&latin, [b'a', 0xe4, b'\n']).unwrap();
        files.put("Long.md", &"x\n".repeat(reports::MAX_LINES + 1));
        files.put("Huge.md", &"x".repeat(5 * 1024 * 1024));
        files.put("Good.md", "x\n");
        let report = files.scan();
        assert_eq!(report.added, 1);
        let failures: Vec<_> = report
            .failures
            .iter()
            .map(|failure| (failure.relative_path.as_str(), failure.error_key))
            .collect();
        assert_eq!(
            failures,
            [
                ("Huge.md", ScanProblem::TextTooLarge),
                ("Latin.md", ScanProblem::TextUnreadable),
                ("Long.md", ScanProblem::TextTooLarge),
            ]
        );
        assert_eq!(fs::read(&latin).unwrap(), [b'a', 0xe4, b'\n']);
        fs::write(&latin, "aä\n").unwrap();
        assert_eq!(files.scan().added, 1, "saved as UTF-8 it appears");
    }

    #[tokio::test]
    async fn a_scan_of_one_folder_leaves_the_others_reports_alone() {
        let files = ReportFolder::new();
        let gone = files.put("a/Gone.md", "a\n");
        files.put("b/Stays.md", "b\n");
        files.scan();
        fs::remove_file(gone).unwrap();
        let module = ReportsModule::default();
        let scan = |name: &str| {
            let scope = ScanScope::folder(files.root.join(name));
            files.scan_of(&module, &scope).removed
        };
        assert_eq!(scan("b"), 0);
        assert_eq!(scan("a"), 1);
    }

    #[tokio::test]
    async fn removing_a_folder_leaves_its_files_and_every_text_a_file_lacks() {
        let files = ReportFolder::new();
        files.put("Saved.md", "x\n");
        files.put("Edited.md", "y\n");
        files.scan();
        let edited = files.id_of("Edited.md");
        files.append(edited, "app").await;
        let directory = files.report(edited).directory_id.unwrap();
        files.sql(|conn| {
            ReportsModule::default()
                .removing_directory(conn, directory)
                .unwrap();
            conn.execute("DELETE FROM directories", []).unwrap();
        });
        assert_eq!(files.names(), ["Edited.md", "Saved.md"]);
        assert_eq!(files.read("Edited.md"), "y\n");
        assert_eq!(files.text(edited), ["y", "app"]);
        let report = files.report(edited);
        assert_eq!((report.directory_id, report.file_path), (None, None));
        let count: i64 = files.sql(|conn| {
            conn.query_row("SELECT COUNT(*) FROM reports_documents", [], |row| {
                row.get(0)
            })
            .unwrap()
        });
        assert_eq!(count, 1);
    }
}
