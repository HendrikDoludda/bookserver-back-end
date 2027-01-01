//! Video's bulk pass as a background job: one at a time, on a task of its own, publishing how far
//! it got and how it ended. An admin's request while a pass runs is refused; the server's own has
//! the pass run once more after it.

use std::{future::Future, sync::Arc, time::SystemTime};

use tokio::sync::watch;

use crate::{
    data_models::metadata_model::{
        FinishedPass, PassOutcome, PassProgress, PassStatus, RunningPass,
    },
    video_errors::VideoMetadataError,
};
use bookserver_core::db::convert_system_time_to_unix_time;

#[derive(Default)]
struct Pass {
    status: PassStatus,
    /// Something changed while it ran: it runs once more.
    again: bool,
}

/// The handle to video's bulk pass. Its clones share the pass and its status.
#[derive(Clone)]
pub struct PassJobs {
    pass: Arc<watch::Sender<Pass>>,
}

impl Default for PassJobs {
    fn default() -> Self {
        Self::new()
    }
}

impl PassJobs {
    pub fn new() -> Self {
        PassJobs {
            pass: Arc::new(watch::channel(Pass::default()).0),
        }
    }

    /// The status now.
    pub fn status(&self) -> PassStatus {
        self.pass.borrow().status.clone()
    }

    /// Starts `pass` on a task of its own, and answers the status that shows it running — unless
    /// a pass runs already. It reports how far it got through the `ProgressReporter` it is given,
    /// and returns how it ended; one that panics ends `Failed`.
    pub fn request<F, Fut>(&self, pass: F) -> Result<PassStatus, VideoMetadataError>
    where
        F: Fn(ProgressReporter) -> Fut + Send + 'static,
        Fut: Future<Output = PassOutcome> + Send + 'static,
    {
        match self.mark_running(false) {
            true => Ok(self.run(pass)),
            false => Err(VideoMetadataError::PassInProgress),
        }
    }

    /// [`PassJobs::request`] for the server itself: while a pass runs, that one runs once more
    /// when it ends.
    pub fn queue<F, Fut>(&self, pass: F)
    where
        F: Fn(ProgressReporter) -> Fut + Send + 'static,
        Fut: Future<Output = PassOutcome> + Send + 'static,
    {
        if self.mark_running(true) {
            self.run(pass);
        }
    }

    /// Marks a pass running, in one step with the check that none does; else has the running one
    /// run `again`, when asked.
    fn mark_running(&self, again: bool) -> bool {
        let mut free = false;
        self.pass.send_if_modified(|pass| {
            free = pass.status.current.is_none();
            if free {
                pass.status.current = Some(begun());
            } else {
                pass.again |= again;
            }
            free
        });
        free
    }

    fn run<F, Fut>(&self, pass: F) -> PassStatus
    where
        F: Fn(ProgressReporter) -> Fut + Send + 'static,
        Fut: Future<Output = PassOutcome> + Send + 'static,
    {
        let shown = self.status();
        let publisher = Arc::clone(&self.pass);
        tokio::spawn(async move {
            loop {
                let reporter = ProgressReporter {
                    pass: Arc::clone(&publisher),
                };
                let outcome = tokio::spawn(pass(reporter)).await.unwrap_or_else(|err| {
                    tracing::error!("video's bulk pass panicked: {err}");
                    PassOutcome::Failed
                });
                let mut again = false;
                publisher.send_modify(|pass| {
                    if let Some(running) = pass.status.current.take() {
                        pass.status.last = Some(FinishedPass {
                            started_at: running.started_at,
                            finished_at: now(),
                            outcome,
                            progress: running.progress,
                        });
                    }
                    again = std::mem::take(&mut pass.again);
                    if again {
                        pass.status.current = Some(begun());
                    }
                });
                if !again {
                    return;
                }
            }
        });
        shown
    }

    /// Waits until no pass runs.
    #[cfg(test)]
    pub async fn idle(&self) {
        let mut pass = self.pass.subscribe();
        // `self` holds the sender, so the wait can't fail.
        let _ = pass.wait_for(|pass| pass.status.current.is_none()).await;
    }
}

/// What a running pass reports how far it got through.
pub struct ProgressReporter {
    pass: Arc<watch::Sender<Pass>>,
}

impl ProgressReporter {
    pub fn report(&self, progress: PassProgress) {
        self.pass.send_modify(|pass| {
            if let Some(current) = &mut pass.status.current {
                current.progress = progress;
            }
        });
    }
}

fn begun() -> RunningPass {
    RunningPass {
        started_at: now(),
        progress: PassProgress::default(),
    }
}

fn now() -> i64 {
    convert_system_time_to_unix_time(SystemTime::now())
}

#[cfg(test)]
mod tests {
    use std::{
        future::Ready,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use tokio::sync::Semaphore;

    use super::*;

    fn progress(titles: usize, matched: usize) -> PassProgress {
        PassProgress {
            titles,
            matched,
            ..PassProgress::default()
        }
    }

    fn never_started(_: ProgressReporter) -> Ready<PassOutcome> {
        panic!("a refused pass never starts")
    }

    /// A pass that counts its runs, and ends each only once `gate` lets it.
    fn held(
        runs: &Arc<AtomicUsize>,
        gate: &Arc<Semaphore>,
    ) -> impl Fn(ProgressReporter) -> futures::future::BoxFuture<'static, PassOutcome> {
        let (runs, gate) = (Arc::clone(runs), Arc::clone(gate));
        move |reporter| {
            let (runs, gate) = (Arc::clone(&runs), Arc::clone(&gate));
            Box::pin(async move {
                let run = runs.fetch_add(1, Ordering::SeqCst) + 1;
                reporter.report(progress(4, run));
                gate.acquire().await.unwrap().forget();
                PassOutcome::Completed
            })
        }
    }

    #[tokio::test]
    async fn an_admins_pass_runs_alone_and_publishes_how_far_it_got_and_how_it_ended() {
        let jobs = PassJobs::new();
        let (runs, gate) = (Arc::default(), Arc::new(Semaphore::new(0)));

        let shown = jobs.request(held(&runs, &gate)).unwrap();
        assert_eq!(shown.current.unwrap().progress, PassProgress::default());
        assert_eq!(shown.last, None);
        assert!(matches!(
            jobs.request(never_started),
            Err(VideoMetadataError::PassInProgress)
        ));

        gate.add_permits(1);
        jobs.idle().await;
        let last = jobs.status().last.unwrap();
        assert_eq!(
            (last.outcome, last.progress),
            (PassOutcome::Completed, progress(4, 1))
        );
        assert_eq!(
            runs.load(Ordering::SeqCst),
            1,
            "a refused request doesn't have it run again"
        );
    }

    #[tokio::test]
    async fn what_the_server_asks_for_during_a_pass_has_it_run_once_more() {
        let jobs = PassJobs::new();
        let (runs, gate) = (Arc::default(), Arc::new(Semaphore::new(0)));

        jobs.queue(held(&runs, &gate));
        jobs.queue(never_started);
        jobs.queue(never_started);
        gate.add_permits(2);
        jobs.idle().await;

        assert_eq!(
            runs.load(Ordering::SeqCst),
            2,
            "once more, however often it was asked for"
        );
    }

    #[tokio::test]
    async fn a_pass_that_panics_ends_failed_and_another_may_start() {
        let jobs = PassJobs::new();

        jobs.request(|_| async { panic!("a broken pass") }).unwrap();
        jobs.idle().await;

        assert_eq!(
            jobs.status().last.map(|last| last.outcome),
            Some(PassOutcome::Failed)
        );
        assert!(jobs.request(|_| async { PassOutcome::Completed }).is_ok());
    }
}
