//! A report's event stream: what each device that has it open is told as it changes. A change
//! only wakes the streams; what changed, each reads from the log after the revision it sent last,
//! so none is missed, sent twice or out of order.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use futures::{stream, Stream};
use tokio::sync::watch;

use crate::{
    api_models::BatchAnswer,
    file_writer::WaitingFiles,
    report_models::Report,
    routes::reports::{news, readable, snapshot, News, MAX_ENTRIES},
};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError},
};

type Streams = HashMap<i64, watch::Sender<()>>;

/// The reports some device has a stream of open, and those whose files wait for edits; clones
/// share them.
#[derive(Clone, Default)]
pub struct OpenReports {
    streams: Arc<Mutex<Streams>>,
    pub files: Arc<WaitingFiles>,
}

impl OpenReports {
    /// Tells the streams of the report `id` that it changed, and has its file written.
    pub fn wake(&self, id: i64) {
        self.tell(id);
        self.files.edited(id);
    }

    /// Tells the streams of the report `id` that it changed.
    pub fn tell(&self, id: i64) {
        if let Some(open) = self.lock().get(&id) {
            open.send_replace(());
        }
    }

    /// Ends every stream.
    pub fn close_all(&self) {
        self.lock().clear();
    }

    fn listen(&self, id: i64) -> Listener {
        let receiver = self
            .lock()
            .entry(id)
            .or_insert_with(|| watch::channel(()).0)
            .subscribe();
        Listener {
            open: self.clone(),
            id,
            receiver: Some(receiver),
        }
    }

    // A panic can't leave the map half-changed.
    fn lock(&self) -> MutexGuard<'_, Streams> {
        self.streams.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One stream's ear on a report; the last to go takes the report out of the open ones.
struct Listener {
    open: OpenReports,
    id: i64,
    /// `None` only while it is dropped.
    receiver: Option<watch::Receiver<()>>,
}

impl Listener {
    /// Waits for a change since the last call; `false` once every stream is ended.
    async fn changed(&mut self) -> bool {
        match &mut self.receiver {
            Some(receiver) => receiver.changed().await.is_ok(),
            None => false,
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let mut open = self.open.lock();
        // Before the count, which it would be part of.
        self.receiver = None;
        if open
            .get(&self.id)
            .is_some_and(|sender| sender.receiver_count() == 0)
        {
            open.remove(&self.id);
        }
    }
}

/// What a report's stream sends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportEvent {
    Title(String),
    Ops(BatchAnswer),
    /// Whether the last write of its file failed.
    FileFailed(bool),
    Deleted,
}

struct Reading {
    db: Arc<Database>,
    user_id: i64,
    id: i64,
    listener: Listener,
    /// The last revision sent.
    after: i64,
    title: Option<String>,
    file_failed: bool,
    waiting: VecDeque<ReportEvent>,
    /// The log may hold more than was read.
    more: bool,
    ended: bool,
}

/// The events of the report `id` for the user `user_id`, from the revision `after` on: its title
/// first — and that its file couldn't be written, if so —, then the edits since and each change as it comes, until the report is deleted or
/// the user no longer sees its library. 404 `not_found` unless they see it, 400 `invalid_request` for a revision it never had.
pub async fn events(
    db: Arc<Database>,
    open: OpenReports,
    user_id: i64,
    id: i64,
    after: i64,
) -> Result<impl Stream<Item = ReportEvent>, AppErrors> {
    // Before the first read, so a change right after it is heard.
    let listener = open.listen(id);
    let revision = Arc::clone(&db)
        .read(move |conn| Ok(readable(conn, user_id, id)?.revision))
        .await?;
    if !(0..=revision).contains(&after) {
        return Err(AppErrors::InvalidRequest);
    }
    let reading = Reading {
        db,
        user_id,
        id,
        listener,
        after,
        title: None,
        file_failed: false,
        waiting: VecDeque::new(),
        more: true,
        ended: false,
    };
    Ok(stream::unfold(reading, |mut reading| async move {
        let event = reading.next().await?;
        Some((event, reading))
    }))
}

impl Reading {
    async fn next(&mut self) -> Option<ReportEvent> {
        loop {
            if let Some(event) = self.waiting.pop_front() {
                return Some(event);
            }
            if self.ended || (!self.more && !self.listener.changed().await) {
                return None;
            }
            self.read().await;
        }
    }

    /// Reads what changed since the last event into `waiting`.
    async fn read(&mut self) {
        let (user_id, id, after) = (self.user_id, self.id, self.after);
        let read = snapshot(Arc::clone(&self.db), move |conn| {
            match news(conn, user_id, id, after) {
                // Not told as deleted, on which a device drops its copy, unsent edits with it.
                Err(AppErrors::Database(DatabaseError::EntryNotFound))
                    if Database::get_entry_with_connection::<Report>(conn, id).is_ok() =>
                {
                    Ok(None)
                }
                read => read.map(Some),
            }
        })
        .await;
        match read {
            Ok(Some(News {
                title,
                file_failed,
                answer: news,
            })) => {
                self.more = news.ops.len() == MAX_ENTRIES;
                if self.title.as_ref() != Some(&title) {
                    self.title = Some(title.clone());
                    self.waiting.push_back(ReportEvent::Title(title));
                }
                if self.file_failed != file_failed {
                    self.file_failed = file_failed;
                    self.waiting.push_back(ReportEvent::FileFailed(file_failed));
                }
                // Without edits when the log starts later: the device reads the report anew.
                if news.revision > self.after {
                    self.after = news.ops.last().map_or(news.revision, |last| last.revision);
                    self.waiting.push_back(ReportEvent::Ops(news));
                }
            }
            Ok(None) => self.ended = true,
            Err(AppErrors::Database(DatabaseError::EntryNotFound)) => {
                self.ended = true;
                self.waiting.push_back(ReportEvent::Deleted);
            }
            // Logged where it failed; the device opens the stream again.
            Err(_) => self.ended = true,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use futures::{FutureExt, StreamExt};

    use super::*;
    use crate::{
        api_models::{EditBatch, SentOp},
        routes::reports,
        test_support::{edit, insert, reports_database, LIBRARY},
    };
    use bookserver_core::test_support::{insert_user, restrict, TempDatabase};

    async fn report(temp: &TempDatabase) -> (i64, i64) {
        let user = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "alice")))
            .unwrap();
        let created = reports::create(Arc::clone(&temp.db), user, LIBRARY, "Trip", None)
            .await
            .unwrap();
        (user, created.id)
    }

    fn batch(round: usize, count: usize, based_on: i64) -> EditBatch {
        let ops = (0..count).map(|n| SentOp {
            id: format!("op-{round}-{n}"),
            op: match (round, n) {
                (0, 0) => insert("a", None, "0"),
                _ => edit("a", &format!("{round} {n}")),
            },
        });
        EditBatch {
            based_on,
            ops: ops.collect(),
        }
    }

    fn revisions(event: Option<ReportEvent>) -> Vec<i64> {
        match event {
            Some(ReportEvent::Ops(news)) => news.ops.iter().map(|entry| entry.revision).collect(),
            other => panic!("not edits: {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_stream_sends_every_edit_missed_and_every_new_one_once_and_in_order() {
        let temp = reports_database();
        let (user, id) = report(&temp).await;
        let (db, open) = (|| Arc::clone(&temp.db), OpenReports::default());
        let send = async |round: usize, count: usize, based_on: i64| {
            reports::apply(db(), open.clone(), user, id, batch(round, count, based_on))
                .await
                .unwrap()
        };
        send(0, 500, 0).await;
        send(1, 500, 500).await;
        send(2, 500, 1000).await;

        let mut events = Box::pin(events(db(), open.clone(), user, id, 2).await.unwrap());
        assert_eq!(
            events.next().await,
            Some(ReportEvent::Title("Trip".to_string()))
        );
        assert_eq!(
            revisions(events.next().await),
            (3..=1002).collect::<Vec<i64>>()
        );
        assert_eq!(
            revisions(events.next().await),
            (1003..=1500).collect::<Vec<i64>>()
        );
        assert!(events.next().now_or_never().is_none(), "nothing new");

        // Two changes before the stream looks again.
        send(3, 1, 1500).await;
        send(4, 1, 1501).await;
        assert_eq!(revisions(events.next().await), [1501, 1502]);
        assert!(events.next().now_or_never().is_none());
    }

    #[tokio::test]
    async fn a_stream_from_before_the_logs_start_says_only_the_revision_and_goes_on_from_there() {
        let temp = reports_database();
        let (user, id) = report(&temp).await;
        let (db, open) = (|| Arc::clone(&temp.db), OpenReports::default());
        reports::apply(db(), open.clone(), user, id, batch(0, 5, 0))
            .await
            .unwrap();
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("UPDATE reports_documents SET history_start = 3", [])
                    .unwrap();
                Ok(())
            })
            .unwrap();
        let mut events = Box::pin(events(db(), open.clone(), user, id, 2).await.unwrap());
        events.next().await;
        let (revision, ops) = (5, vec![]);
        assert_eq!(
            events.next().await,
            Some(ReportEvent::Ops(BatchAnswer { revision, ops }))
        );
        reports::apply(db(), open.clone(), user, id, batch(1, 1, 5))
            .await
            .unwrap();
        assert_eq!(revisions(events.next().await), [6]);
    }

    #[tokio::test]
    async fn a_stream_tells_a_new_title_and_ends_when_the_report_is_deleted() {
        let temp = reports_database();
        let (user, id) = report(&temp).await;
        let (db, open) = (|| Arc::clone(&temp.db), OpenReports::default());
        let mut events = Box::pin(events(db(), open.clone(), user, id, 0).await.unwrap());
        events.next().await;

        reports::rename(db(), open.clone(), user, id, "Journey")
            .await
            .unwrap();
        assert_eq!(
            events.next().await,
            Some(ReportEvent::Title("Journey".to_string()))
        );
        reports::delete(db(), open.clone(), user, id).await.unwrap();
        assert_eq!(events.next().await, Some(ReportEvent::Deleted));
        assert_eq!(events.next().await, None);
    }

    #[tokio::test]
    async fn a_stream_ends_without_a_word_once_its_user_no_longer_sees_the_library() {
        let temp = reports_database();
        let (alice, id) = report(&temp).await;
        let bob = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "bob")))
            .unwrap();
        let (db, open) = (|| Arc::clone(&temp.db), OpenReports::default());
        let mut bobs = Box::pin(events(db(), open.clone(), bob, id, 0).await.unwrap());
        let mut alices = Box::pin(events(db(), open.clone(), alice, id, 0).await.unwrap());
        bobs.next().await;
        alices.next().await;

        restrict(&temp, "bob", &[]);
        reports::apply(db(), open.clone(), alice, id, batch(0, 1, 0))
            .await
            .unwrap();

        assert_eq!(bobs.next().await, None, "neither the edit nor a deletion");
        assert_eq!(revisions(alices.next().await), [1]);
        assert!(events(db(), open.clone(), bob, id, 0).await.is_err());
    }

    #[tokio::test]
    async fn a_change_whose_sender_hangs_up_still_wakes_the_streams() {
        let temp = reports_database();
        let (user, id) = report(&temp).await;
        let (db, open) = (|| Arc::clone(&temp.db), OpenReports::default());
        let mut events = Box::pin(events(db(), open.clone(), user, id, 0).await.unwrap());
        events.next().await;

        let sent = reports::apply(db(), open.clone(), user, id, batch(0, 1, 0));
        assert!(sent.now_or_never().is_none(), "dropped before its answer");

        let heard = tokio::time::timeout(Duration::from_secs(10), events.next()).await;
        assert_eq!(revisions(heard.unwrap()), [1]);
    }

    #[tokio::test]
    async fn a_report_is_open_as_long_as_one_stream_of_it_is() {
        let temp = reports_database();
        let (user, id) = report(&temp).await;
        let open = OpenReports::default();
        let listen = || events(Arc::clone(&temp.db), open.clone(), user, id, 0);
        let first = listen().await.unwrap();
        let second = listen().await.unwrap();
        drop(first);
        assert_eq!(open.lock().len(), 1);
        drop(second);
        assert!(open.lock().is_empty());

        let refused = events(Arc::clone(&temp.db), open.clone(), user + 1, id, 0).await;
        assert!(refused.is_err());
        assert!(open.lock().is_empty(), "a refused one leaves nothing");
    }

    #[tokio::test]
    async fn an_ended_stream_leaves_one_opened_after_it_alone() {
        let temp = reports_database();
        let (user, id) = report(&temp).await;
        let open = OpenReports::default();
        let listen = || events(Arc::clone(&temp.db), open.clone(), user, id, 0);
        let mut old = Box::pin(listen().await.unwrap());
        old.next().await;
        open.close_all();
        let _new = listen().await.unwrap();
        assert_eq!(old.next().await, None);
        drop(old);
        assert_eq!(open.lock().len(), 1);
    }
}
