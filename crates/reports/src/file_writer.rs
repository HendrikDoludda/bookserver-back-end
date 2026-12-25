//! The task that writes edits into reports' files: a moment after the last one, and again each
//! minute while a folder can't be written to.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard, PoisonError,
    },
    time::Duration,
};

use tokio::{
    sync::Notify,
    time::{Instant, MissedTickBehavior},
};
use tracing::{info, warn};

use crate::{
    database_related_scripts::db_reports,
    files::{self, Written},
    report_errors::ReportError,
    report_models::ReportColumns,
    routes::live::OpenReports,
};
use bookserver_core::{
    app_state::CoreState,
    data_models::scan_model::{ScanScope, ScanTrigger},
    modules::ModuleId,
};

/// How long a report goes without an edit before its file is written: the app sends a batch about
/// as often while someone types.
const QUIET: Duration = Duration::from_secs(2);

/// How long the file of a report that keeps changing waits at most.
const LONGEST: Duration = Duration::from_secs(10);

/// How often what still waits is tried again: a drive plugged back in, a folder made writable.
const RETRY: Duration = Duration::from_secs(60);

struct Waiting {
    first: Instant,
    last: Instant,
}

impl Waiting {
    fn due(&self) -> Instant {
        (self.last + QUIET).min(self.first + LONGEST)
    }
}

/// The reports edited since their files were written, as far as the server knows since its start;
/// what an earlier run left is found in the database.
#[derive(Default)]
pub struct WaitingFiles {
    edited: Mutex<HashMap<i64, Waiting>>,
    all: AtomicBool,
    stopped: AtomicBool,
    changed: Notify,
}

impl WaitingFiles {
    pub fn edited(&self, id: i64) {
        let now = Instant::now();
        self.lock()
            .entry(id)
            .and_modify(|waiting| waiting.last = now)
            .or_insert(Waiting {
                first: now,
                last: now,
            });
        self.changed.notify_one();
    }

    /// Has every file that lacks something written now.
    pub fn write_all(&self) {
        self.all.store(true, Ordering::SeqCst);
        self.changed.notify_one();
    }

    /// Ends the task. What it hasn't written, the next start does.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.changed.notify_one();
    }

    fn next(&self) -> Option<Instant> {
        self.lock().values().map(Waiting::due).min()
    }

    fn take_due(&self) -> Vec<i64> {
        let now = Instant::now();
        let mut edited = self.lock();
        let due: Vec<i64> = edited
            .iter()
            .filter(|(_, waiting)| waiting.due() <= now)
            .map(|(id, _)| *id)
            .collect();
        for id in &due {
            edited.remove(id);
        }
        due
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<i64, Waiting>> {
        self.edited.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Writes reports' files until [`WaitingFiles::stop`].
pub async fn run(core: CoreState, open: OpenReports) {
    let mut retry = tokio::time::interval(RETRY);
    retry.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        let next = open.files.next();
        let every = tokio::select! {
            _ = open.files.changed.notified() => open.files.all.swap(false, Ordering::SeqCst),
            _ = tokio::time::sleep_until(next.unwrap_or_else(Instant::now)), if next.is_some() => false,
            _ = retry.tick() => true,
        };
        if open.files.stopped.load(Ordering::SeqCst) {
            return;
        }
        let mut ids = open.files.take_due();
        if !core.switches.is_on(ModuleId::Reports) {
            continue;
        }
        if every {
            let waiting = Arc::clone(&core.db)
                .read(|conn| Ok(db_reports::waiting_for_files(conn)?))
                .await;
            ids = waiting.unwrap_or(ids);
        }
        write_files(&core, &open, ids).await;
    }
}

/// Writes the files of the reports `ids`, one at a time.
pub async fn write_files(core: &CoreState, open: &OpenReports, ids: Vec<i64>) {
    // A folder that can't be reached costs one attempt, not one for each of its reports.
    let mut unavailable = HashSet::new();
    let mut gone: HashSet<PathBuf> = HashSet::new();
    for id in ids {
        let library = Arc::clone(&core.db)
            .read(move |conn| Ok(files::row(conn, id)?.map(|report| report.library_id)))
            .await;
        let Ok(Some(library)) = library else {
            continue;
        };
        let written = if unavailable.contains(&library) {
            Err(ReportError::FolderUnavailable.into())
        } else {
            let db = Arc::clone(&core.db);
            files::on_disk(move || files::write(&db, id)).await
        };
        match written {
            Ok(Written::Done { heard: true }) => open.tell(id),
            Ok(Written::Done { heard: false }) => {}
            Ok(Written::Busy) => open.files.edited(id),
            Ok(Written::Unreadable) => note_failure(core, open, id, "it is no text").await,
            Ok(Written::Gone(root)) => {
                gone.insert(root);
            }
            Err(error) => {
                if error.module::<ReportError>() == Some(&ReportError::FolderUnavailable) {
                    unavailable.insert(library);
                }
                note_failure(core, open, id, &error.to_string()).await;
            }
        }
    }
    for root in gone {
        info!("a report's file is gone from {root:?}: a scan looks for it");
        core.scans
            .queue(ScanScope::folder(root), ScanTrigger::Watcher);
    }
}

/// Marks the report `id` as one whose file couldn't be written, and tells its streams — once, not
/// at every attempt.
async fn note_failure(core: &CoreState, open: &OpenReports, id: i64, why: &str) {
    let marked = Arc::clone(&core.db)
        .transact(move |conn| match files::row(conn, id)? {
            Some(report) if !report.file_failed => {
                files::update(conn, id, &[(ReportColumns::FileFailed, &true)])?;
                Ok(true)
            }
            _ => Ok(false),
        })
        .await;
    if matches!(marked, Ok(true)) {
        warn!("the file of report {id} couldn't be written and is tried again each minute: {why}");
        open.tell(id);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::{
        api_models::{EditBatch, ReportState, SentOp},
        routes::{
            live::{self, ReportEvent},
            reports,
        },
        test_support::{edit, ReportFolder},
    };
    use bookserver_core::routes::email_helper::Mailer;
    use futures::{FutureExt, StreamExt};

    /// Waits up to 20 s for `is_so`: the writer and the scan run on their own.
    async fn eventually(what: &str, mut is_so: impl FnMut() -> bool) {
        for _ in 0..400 {
            if is_so() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("not within 20 s: {what}");
    }

    #[test]
    fn a_file_waits_for_the_last_edit_but_not_for_ever() {
        let first = Instant::now();
        let after = |seconds| Waiting {
            first,
            last: first + Duration::from_secs(seconds),
        };
        assert_eq!(after(0).due(), first + QUIET);
        assert_eq!(after(5).due(), first + Duration::from_secs(7));
        assert_eq!(after(9).due(), first + LONGEST);
    }

    #[tokio::test]
    async fn an_edit_reaches_its_file_on_its_own_and_so_does_one_from_before_the_start() {
        let files = ReportFolder::new();
        let path = files.put("Trip.md", "one\ntwo\n");
        files.scan();
        let id = files.id_of("Trip.md");
        files.edit_line(id, "one", "before the start").await;
        let open = OpenReports::default();
        let core = files.temp.core_state(Mailer::Disabled);
        let running = tokio::spawn(run(core, open.clone()));
        eventually("the edit of an earlier run is written", || {
            fs::read_to_string(&path).unwrap() == "before the start\ntwo\n"
        })
        .await;

        let batch = EditBatch {
            based_on: files.report(id).revision,
            ops: vec![SentOp {
                id: "1".to_string(),
                op: edit(&files.line(id, "two"), "after it"),
            }],
        };
        let db = Arc::clone(&files.temp.db);
        reports::apply(db, open.clone(), files.user, id, batch)
            .await
            .unwrap();
        eventually("the new edit is written", || {
            fs::read_to_string(&path).unwrap() == "before the start\nafter it\n"
        })
        .await;
        open.files.stop();
        tokio::time::timeout(Duration::from_secs(5), running)
            .await
            .expect("it ends")
            .unwrap();
    }

    #[tokio::test]
    async fn a_failed_write_is_told_once_and_told_again_once_it_works() {
        let files = ReportFolder::new();
        for name in ["Broken.md", "Fine.md"] {
            files.put(name, "one\n");
        }
        files.scan();
        let (id, fine) = (files.id_of("Broken.md"), files.id_of("Fine.md"));
        for id in [id, fine] {
            files.edit_line(id, "one", "two").await;
        }
        let path = files.root.join("Broken.md");
        fs::write(&path, [0xff]).unwrap();
        let core = files.temp.core_state(Mailer::Disabled);
        let open = OpenReports::default();
        let db = Arc::clone(&files.temp.db);
        let events = live::events(db, open.clone(), files.user, id, 1).await;
        let mut events = Box::pin(events.unwrap());
        let state = |file_failed| {
            Some(ReportEvent::State(ReportState {
                title: "Broken".to_string(),
                file: Some("Broken.md".to_string()),
                file_failed,
            }))
        };
        assert_eq!(events.next().await, state(false));

        for _ in 0..2 {
            write_files(&core, &open, vec![id, fine]).await;
        }
        assert_eq!(events.next().await, state(true));
        assert!(events.next().now_or_never().is_none(), "once");
        let db = Arc::clone(&files.temp.db);
        let opened = live::events(db, open.clone(), files.user, id, 1).await;
        let mut opened = Box::pin(opened.unwrap());
        assert_eq!(opened.next().await, state(true), "a stream opened since");
        assert_eq!(
            files.read("Fine.md"),
            "two\n",
            "one bad file holds up no other"
        );

        fs::write(&path, "one\n").unwrap();
        write_files(&core, &open, vec![id]).await;
        assert_eq!(events.next().await, state(false));
        assert_eq!(files.read("Broken.md"), "two\n");
    }
}
