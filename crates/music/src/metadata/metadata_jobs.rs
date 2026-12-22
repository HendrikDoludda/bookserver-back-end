//! Music's bulk pass as a background job: one at a time, on a task of its own, publishing how far
//! it got and how it ended. A request while a pass runs is refused.

use std::{future::Future, sync::Arc, time::SystemTime};

use tokio::sync::watch;

use crate::{
    api_models::{
        AlbumPassOutcome, AlbumPassProgress, AlbumPassScope, AlbumPassStatus, FinishedAlbumPass,
        RunningAlbumPass,
    },
    music_errors::MusicMetadataError,
};
use bookserver_core::db::convert_system_time_to_unix_time;

/// The handle to music's bulk pass. Its clones share the pass and its status.
#[derive(Clone)]
pub struct AlbumPassJobs {
    status: Arc<watch::Sender<AlbumPassStatus>>,
}

impl Default for AlbumPassJobs {
    fn default() -> Self {
        Self::new()
    }
}

impl AlbumPassJobs {
    pub fn new() -> Self {
        let (status, _) = watch::channel(AlbumPassStatus::default());
        AlbumPassJobs {
            status: Arc::new(status),
        }
    }

    /// The status now.
    pub fn status(&self) -> AlbumPassStatus {
        self.status.borrow().clone()
    }

    /// Starts `pass` over `scope` on a task of its own, and answers the status that shows it
    /// running — unless a pass runs already. The pass reports how far it got through the
    /// `ProgressReporter` it is given, and returns how it ended; one that panics ends `Failed`.
    pub fn request<F, Fut>(
        &self,
        scope: AlbumPassScope,
        pass: F,
    ) -> Result<AlbumPassStatus, MusicMetadataError>
    where
        F: FnOnce(ProgressReporter) -> Fut,
        Fut: Future<Output = AlbumPassOutcome> + Send + 'static,
    {
        let mut started = Err(MusicMetadataError::BulkPassInProgress);
        // Checked and marked running in one step, so two requests at once can't both start one.
        self.status.send_if_modified(|status| {
            if status.current.is_some() {
                return false;
            }
            status.current = Some(RunningAlbumPass {
                scope,
                started_at: now(),
                progress: AlbumPassProgress::default(),
            });
            started = Ok(status.clone());
            true
        });
        let shown = started?;

        let running = tokio::spawn(pass(ProgressReporter {
            status: Arc::clone(&self.status),
        }));
        let publisher = Arc::clone(&self.status);
        tokio::spawn(async move {
            let outcome = running.await.unwrap_or_else(|err| {
                tracing::error!("music's bulk pass panicked: {err}");
                AlbumPassOutcome::Failed
            });
            publisher.send_modify(|status| {
                if let Some(running) = status.current.take() {
                    status.last = Some(FinishedAlbumPass {
                        scope: running.scope,
                        started_at: running.started_at,
                        finished_at: now(),
                        outcome,
                        progress: running.progress,
                    });
                }
            });
        });
        Ok(shown)
    }

    /// Waits until no pass runs.
    #[cfg(test)]
    pub async fn idle(&self) {
        let mut status = self.status.subscribe();
        // `self` holds the sender, so the wait can't fail.
        let _ = status.wait_for(|status| status.current.is_none()).await;
    }
}

/// What a running pass reports how far it got through.
pub struct ProgressReporter {
    status: Arc<watch::Sender<AlbumPassStatus>>,
}

impl ProgressReporter {
    pub fn report(&self, progress: AlbumPassProgress) {
        self.status.send_modify(|status| {
            if let Some(current) = &mut status.current {
                current.progress = progress;
            }
        });
    }
}

fn now() -> i64 {
    convert_system_time_to_unix_time(SystemTime::now())
}

#[cfg(test)]
mod tests {
    use std::future::Ready;

    use tokio::sync::oneshot;

    use super::*;

    fn progress(albums: usize, matched: usize, unmatched: usize) -> AlbumPassProgress {
        AlbumPassProgress {
            albums,
            matched,
            unmatched,
            failed: 0,
        }
    }

    fn never_started(_: ProgressReporter) -> Ready<AlbumPassOutcome> {
        panic!("a refused pass never starts")
    }

    #[tokio::test]
    async fn a_pass_runs_alone_publishes_its_progress_and_ends_with_its_outcome() {
        let jobs = AlbumPassJobs::new();
        let (release, held) = oneshot::channel::<()>();

        let shown = jobs
            .request(AlbumPassScope::Library(3), |reporter| async move {
                reporter.report(progress(4, 1, 0));
                let _ = held.await;
                reporter.report(progress(4, 2, 2));
                AlbumPassOutcome::Completed
            })
            .unwrap();

        let running = shown.current.unwrap();
        assert_eq!(
            (running.scope, running.progress),
            (AlbumPassScope::Library(3), AlbumPassProgress::default())
        );
        assert_eq!(shown.last, None);
        let mut status = jobs.status.subscribe();
        let _ = status
            .wait_for(|status| {
                status
                    .current
                    .as_ref()
                    .is_some_and(|current| current.progress == progress(4, 1, 0))
            })
            .await;
        for scope in [AlbumPassScope::All, AlbumPassScope::Library(3)] {
            assert!(matches!(
                jobs.request(scope, never_started),
                Err(MusicMetadataError::BulkPassInProgress)
            ));
        }

        release.send(()).unwrap();
        jobs.idle().await;

        let ended = jobs.status();
        assert_eq!(ended.current, None);
        let last = ended.last.unwrap();
        assert_eq!(
            (last.scope, last.outcome, last.progress),
            (
                AlbumPassScope::Library(3),
                AlbumPassOutcome::Completed,
                progress(4, 2, 2)
            )
        );
        assert!(last.finished_at >= last.started_at);
    }

    #[tokio::test]
    async fn a_pass_that_panics_ends_failed_and_another_may_start() {
        let jobs = AlbumPassJobs::new();

        jobs.request(AlbumPassScope::All, |_| async { panic!("a broken pass") })
            .unwrap();
        jobs.idle().await;

        assert_eq!(
            jobs.status().last.map(|last| last.outcome),
            Some(AlbumPassOutcome::Failed)
        );
        assert!(jobs
            .request(AlbumPassScope::All, |_| async {
                AlbumPassOutcome::Completed
            })
            .is_ok());
    }
}
