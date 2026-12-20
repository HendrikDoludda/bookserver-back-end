//! The bulk pass as a background job: one at a time, on a task of its own, publishing how far it
//! got and how it ended. A request while a pass runs is refused.

use std::{future::Future, sync::Arc, time::SystemTime};

use tokio::sync::watch;

use crate::{
    book_errors::MetadataError,
    data_models::metadata_model::{
        BulkPassMode, BulkPassOutcome, BulkPassProgress, BulkPassScope, BulkPassStatus,
        FinishedBulkPass, RunningBulkPass,
    },
};
use bookserver_core::db::convert_system_time_to_unix_time;

/// The handle to the bulk pass. Its clones share the pass and its status.
#[derive(Clone)]
pub struct MetadataJobs {
    status: Arc<watch::Sender<BulkPassStatus>>,
}

impl Default for MetadataJobs {
    fn default() -> Self {
        Self::new()
    }
}

impl MetadataJobs {
    pub fn new() -> Self {
        let (status, _) = watch::channel(BulkPassStatus::default());
        MetadataJobs {
            status: Arc::new(status),
        }
    }

    /// The status now.
    pub fn status(&self) -> BulkPassStatus {
        self.status.borrow().clone()
    }

    /// Starts `pass` over `scope` in `mode` on a task of its own, and answers the status that shows
    /// it running — unless a pass runs already. The pass reports how far it got through the
    /// `ProgressReporter` it is given, and returns how it ended; one that panics ends `Failed`.
    pub fn request<F, Fut>(
        &self,
        scope: BulkPassScope,
        mode: BulkPassMode,
        pass: F,
    ) -> Result<BulkPassStatus, MetadataError>
    where
        F: FnOnce(ProgressReporter) -> Fut,
        Fut: Future<Output = BulkPassOutcome> + Send + 'static,
    {
        let mut started = Err(MetadataError::BulkPassInProgress);
        // Checked and marked running in one step, so two requests at once can't both start one.
        self.status.send_if_modified(|status| {
            if status.current.is_some() {
                return false;
            }
            status.current = Some(RunningBulkPass {
                scope,
                mode,
                started_at: now(),
                progress: BulkPassProgress::default(),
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
                tracing::error!("the bulk pass panicked: {err}");
                BulkPassOutcome::Failed
            });
            publisher.send_modify(|status| {
                if let Some(running) = status.current.take() {
                    status.last = Some(FinishedBulkPass {
                        scope: running.scope,
                        mode: running.mode,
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
    status: Arc<watch::Sender<BulkPassStatus>>,
}

impl ProgressReporter {
    pub fn report(&self, progress: BulkPassProgress) {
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

    fn progress(series: usize, matched: usize, unmatched: usize) -> BulkPassProgress {
        BulkPassProgress {
            series,
            matched,
            unmatched,
            ..BulkPassProgress::default()
        }
    }

    fn never_started(_: ProgressReporter) -> Ready<BulkPassOutcome> {
        panic!("a refused pass never starts")
    }

    #[tokio::test]
    async fn a_pass_runs_alone_publishes_its_progress_and_ends_with_its_outcome() {
        let jobs = MetadataJobs::new();
        let (release, held) = oneshot::channel::<()>();

        let shown = jobs
            .request(
                BulkPassScope::Library(3),
                BulkPassMode::Rematch,
                |reporter| async move {
                    reporter.report(progress(4, 1, 0));
                    let _ = held.await;
                    reporter.report(progress(4, 2, 2));
                    BulkPassOutcome::Completed
                },
            )
            .unwrap();

        let running = shown.current.unwrap();
        assert_eq!(
            (running.scope, running.mode, running.progress),
            (
                BulkPassScope::Library(3),
                BulkPassMode::Rematch,
                BulkPassProgress::default()
            )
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
        for scope in [BulkPassScope::All, BulkPassScope::Library(3)] {
            for mode in [BulkPassMode::FillGaps, BulkPassMode::Rematch] {
                assert!(matches!(
                    jobs.request(scope, mode, never_started),
                    Err(MetadataError::BulkPassInProgress)
                ));
            }
        }

        release.send(()).unwrap();
        jobs.idle().await;

        let ended = jobs.status();
        assert_eq!(ended.current, None);
        let last = ended.last.unwrap();
        assert_eq!(
            (last.scope, last.mode, last.outcome, last.progress),
            (
                BulkPassScope::Library(3),
                BulkPassMode::Rematch,
                BulkPassOutcome::Completed,
                progress(4, 2, 2)
            )
        );
        assert!(last.finished_at >= last.started_at);

        jobs.request(BulkPassScope::All, BulkPassMode::FillGaps, |_| async {
            BulkPassOutcome::ProviderUnavailable
        })
        .unwrap();
        jobs.idle().await;
        let last = jobs.status().last.unwrap();
        assert_eq!(
            (last.scope, last.mode, last.outcome),
            (
                BulkPassScope::All,
                BulkPassMode::FillGaps,
                BulkPassOutcome::ProviderUnavailable
            )
        );
    }

    #[tokio::test]
    async fn a_pass_that_panics_ends_failed_with_how_far_it_got_and_the_next_one_runs() {
        let jobs = MetadataJobs::new();

        jobs.request(
            BulkPassScope::All,
            BulkPassMode::FillGaps,
            |reporter| async move {
                reporter.report(progress(3, 1, 0));
                panic!("a bug in the pass");
            },
        )
        .unwrap();
        jobs.idle().await;

        let last = jobs.status().last.unwrap();
        assert_eq!(
            (last.outcome, last.progress),
            (BulkPassOutcome::Failed, progress(3, 1, 0))
        );
        jobs.request(BulkPassScope::All, BulkPassMode::FillGaps, |_| async {
            BulkPassOutcome::Completed
        })
        .unwrap();
        jobs.idle().await;
        assert_eq!(
            jobs.status().last.unwrap().outcome,
            BulkPassOutcome::Completed
        );
    }
}
