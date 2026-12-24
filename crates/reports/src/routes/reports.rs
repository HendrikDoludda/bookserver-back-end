//! A user's reports: listing, making, reading, renaming and deleting them, and the edits their
//! devices send. Each is its owner's alone: to anyone else it doesn't exist.

use std::{sync::Arc, time::SystemTime};

use rusqlite::Connection;

use crate::{
    api_models::{BatchAnswer, EditBatch, ReportEntry, ReportText, SentOp},
    database_related_scripts::db_reports,
    report_errors::ReportError,
    report_models::{LogEntry, Op, Report, ReportColumns},
};
use bookserver_core::{
    database_related_scripts::db::{convert_system_time_to_unix_time, logged},
    db::Database,
    error_types::{AppErrors, DatabaseError},
    models::{QuerySeparator, WithId},
    routes::libraries::checked_name,
};

/// Far beyond what one person writes; it keeps an account from filling the list without end.
pub const MAX_REPORTS: i64 = 1_000;
pub const MAX_LINES: usize = 10_000;
/// A long novel is about 1 MB; a report is read whole into memory with every batch.
pub const MAX_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_LINE_CHARS: usize = 10_000;
pub const MAX_OPS: usize = 500;
/// The most log entries one answer carries.
pub const MAX_ENTRIES: usize = 1_000;

/// The ids devices make up are UUIDs, 36 characters long.
const MAX_ID_LENGTH: usize = 36;

/// The reports of the user `user_id`, the last changed first.
pub async fn reports_of(
    db: Arc<Database>,
    user_id: i64,
) -> Result<Vec<WithId<ReportEntry>>, AppErrors> {
    let mut reports = db
        .read(move |conn| {
            Ok(
                Database::search_for_multiple_rows_with_id_with_connection::<Report>(
                    conn,
                    &[ReportColumns::UserId],
                    &[&user_id],
                    QuerySeparator::And,
                )?,
            )
        })
        .await?;
    reports.sort_by_key(|report| std::cmp::Reverse((report.data.updated_at, report.id)));
    Ok(reports
        .into_iter()
        .map(|report| WithId {
            id: report.id,
            data: report.data.into(),
        })
        .collect())
}

/// A new, empty report of the user `user_id`; 400 `invalid_name` for a title of no or more than
/// 200 characters once trimmed, 409 `too_many_reports` past [`MAX_REPORTS`].
pub async fn create(
    db: Arc<Database>,
    user_id: i64,
    title: &str,
) -> Result<WithId<ReportText>, AppErrors> {
    let title = checked_name(title)?;
    let now = unix_now();
    db.transact(move |conn| {
        if db_reports::count_of(conn, user_id)? >= MAX_REPORTS {
            return Err(ReportError::TooManyReports.into());
        }
        let report = Report {
            user_id,
            title,
            revision: 0,
            created_at: now,
            updated_at: now,
        };
        let id = Database::insert_with_connection(conn, &report)?;
        text(conn, id, report)
    })
    .await
}

/// The report `id` of the user `user_id` with its lines; 404 `not_found` for one that isn't
/// theirs.
pub async fn read(
    db: Arc<Database>,
    user_id: i64,
    id: i64,
) -> Result<WithId<ReportText>, AppErrors> {
    db.read(move |conn| {
        // One snapshot for both queries: a batch between them would give the lines of one
        // revision under the number of another.
        let snapshot = conn.unchecked_transaction().map_err(logged(
            "opening",
            "a read transaction",
            DatabaseError::TransactionFailure,
        ))?;
        let report = owned(&snapshot, user_id, id)?;
        text(&snapshot, id, report)
    })
    .await
}

/// The report `id` of the user `user_id`, titled `title` from now on; 400 `invalid_name` as
/// [`create`], 404 `not_found` for one that isn't theirs.
pub async fn rename(
    db: Arc<Database>,
    user_id: i64,
    id: i64,
    title: &str,
) -> Result<WithId<ReportEntry>, AppErrors> {
    let title = checked_name(title)?;
    let now = unix_now();
    db.transact(move |conn| {
        owned(conn, user_id, id)?;
        Database::update_multiple_values_with_connection::<Report>(
            conn,
            &[ReportColumns::Title, ReportColumns::UpdatedAt],
            &[&title, &now],
            id,
        )?;
        Ok(WithId {
            id,
            data: owned(conn, user_id, id)?.into(),
        })
    })
    .await
}

/// Deletes the report `id` of the user `user_id` with its lines and its log; 404 `not_found` for
/// one that isn't theirs.
pub async fn delete(db: Arc<Database>, user_id: i64, id: i64) -> Result<(), AppErrors> {
    db.transact(move |conn| {
        owned(conn, user_id, id)?;
        Database::remove_entry_with_connection::<Report>(conn, id)?;
        Ok(())
    })
    .await
}

/// Applies `batch` to the report `id` of the user `user_id`, all of it or nothing, and answers
/// what changed since the revision it was made on; an edit the log holds already is skipped. 404
/// `not_found` for a report that isn't theirs, 400 `invalid_request` for an edit that can't be
/// one, 409 `report_full` past [`MAX_LINES`] or [`MAX_BYTES`].
pub async fn apply(
    db: Arc<Database>,
    user_id: i64,
    id: i64,
    batch: EditBatch,
) -> Result<BatchAnswer, AppErrors> {
    if batch.ops.len() > MAX_OPS || !batch.ops.iter().all(well_formed) {
        return Err(AppErrors::InvalidRequest);
    }
    let now = unix_now();
    // The transaction takes the write lock before it reads, so two devices' batches follow one
    // another and never read the same revision.
    db.transact(move |conn| apply_in(conn, user_id, id, batch, now))
        .await
}

fn apply_in(
    conn: &Connection,
    user_id: i64,
    id: i64,
    batch: EditBatch,
    now: i64,
) -> Result<BatchAnswer, AppErrors> {
    let EditBatch { based_on, ops } = batch;
    let start = owned(conn, user_id, id)?.revision;
    if !(0..=start).contains(&based_on) {
        return Err(AppErrors::InvalidRequest);
    }
    let mut revision = start;
    let mut lines = db_reports::lines(conn, id)?;
    for SentOp { id: op_id, op } in ops {
        if let Some(known) = db_reports::revision_of(conn, id, &op_id)? {
            lines.own(known);
            continue;
        }
        let came_of_it = lines
            .apply(op, based_on, revision + 1)
            .map_err(|_| AppErrors::InvalidRequest)?;
        if let Some(op) = came_of_it {
            revision += 1;
            db_reports::add_to_log(conn, id, &op_id, &LogEntry { revision, op }, now)?;
        }
    }
    if revision > start {
        let (count, bytes) = lines.size();
        if count > MAX_LINES || bytes > MAX_BYTES {
            return Err(ReportError::Full.into());
        }
        db_reports::store_lines(conn, id, &lines)?;
        Database::update_multiple_values_with_connection::<Report>(
            conn,
            &[ReportColumns::Revision, ReportColumns::UpdatedAt],
            &[&revision, &now],
            id,
        )?;
    }
    Ok(BatchAnswer {
        revision,
        ops: db_reports::log_after(conn, id, based_on, MAX_ENTRIES)?,
    })
}

/// Whether the ids in `sent` look like ids and its text is one line of an allowed length.
fn well_formed(sent: &SentOp) -> bool {
    let id = |id: &str| {
        (1..=MAX_ID_LENGTH).contains(&id.len())
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    };
    let line_text = |text: &str| {
        !text.contains(['\n', '\r'])
            && text.chars().take(MAX_LINE_CHARS + 1).count() <= MAX_LINE_CHARS
    };
    id(&sent.id)
        && match &sent.op {
            Op::Insert { line, after, text } => {
                id(line) && after.as_deref().is_none_or(id) && line_text(text)
            }
            Op::Edit { line, text } => id(line) && line_text(text),
            Op::Delete { line } => id(line),
        }
}

/// The report `id`, when the user `user_id` owns it; `not_found` otherwise, as for one that
/// doesn't exist, so nobody learns which ids others' reports have.
fn owned(conn: &Connection, user_id: i64, id: i64) -> Result<Report, AppErrors> {
    let report = Database::get_entry_with_connection::<Report>(conn, id)?;
    if report.user_id != user_id {
        return Err(DatabaseError::EntryNotFound.into());
    }
    Ok(report)
}

fn text(conn: &Connection, id: i64, report: Report) -> Result<WithId<ReportText>, AppErrors> {
    let lines = db_reports::lines(conn, id)?.shown();
    Ok(WithId {
        id,
        data: ReportText {
            revision: report.revision,
            lines,
            entry: report.into(),
        },
    })
}

fn unix_now() -> i64 {
    convert_system_time_to_unix_time(SystemTime::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{delete as gone, edit, insert, replay, reports_database};
    use bookserver_core::test_support::{insert_user, module_error, TempDatabase};

    async fn report(temp: &TempDatabase) -> (i64, i64) {
        let user = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "alice")))
            .unwrap();
        let created = create(Arc::clone(&temp.db), user, " Trip ").await.unwrap();
        assert_eq!(created.data.entry.title, "Trip");
        (user, created.id)
    }

    fn batch(based_on: i64, ops: Vec<(&str, Op)>) -> EditBatch {
        EditBatch {
            based_on,
            ops: ops
                .into_iter()
                .map(|(id, op)| SentOp {
                    id: id.to_string(),
                    op,
                })
                .collect(),
        }
    }

    async fn texts(temp: &TempDatabase, user: i64, id: i64) -> Vec<String> {
        let read = read(Arc::clone(&temp.db), user, id).await.unwrap();
        read.data.lines.into_iter().map(|line| line.text).collect()
    }

    fn log(temp: &TempDatabase, id: i64) -> Vec<LogEntry> {
        temp.db
            .read_now(|conn| Ok(db_reports::log_after(conn, id, 0, usize::MAX)?))
            .unwrap()
    }

    #[tokio::test]
    async fn a_batch_sent_again_changes_nothing_and_gets_the_same_answer() {
        let temp = reports_database();
        let (user, id) = report(&temp).await;
        let sent = || {
            batch(
                0,
                vec![
                    ("op-1", insert("a", None, "one")),
                    ("op-2", insert("b", Some("a"), "two")),
                    ("op-3", edit("a", "ONE")),
                ],
            )
        };
        let first = apply(Arc::clone(&temp.db), user, id, sent()).await.unwrap();
        let again = apply(Arc::clone(&temp.db), user, id, sent()).await.unwrap();

        assert_eq!(first, again);
        assert_eq!(first.revision, 3);
        assert_eq!(first.ops.len(), 3);
        assert_eq!(texts(&temp, user, id).await, ["ONE", "two"]);
    }

    #[tokio::test]
    async fn edits_made_offline_meet_those_of_another_device() {
        let temp = reports_database();
        let (user, id) = report(&temp).await;
        let db = || Arc::clone(&temp.db);
        let start = vec![
            ("s1", insert("a", None, "a")),
            ("s2", insert("b", Some("a"), "b")),
            ("s3", insert("c", Some("b"), "c")),
        ];
        apply(db(), user, id, batch(0, start)).await.unwrap();
        let phone = vec![
            ("p1", edit("a", "phone")),
            ("p2", gone("b")),
            ("p3", edit("c", "changed")),
        ];
        apply(db(), user, id, batch(3, phone)).await.unwrap();

        let mac = vec![
            ("m1", edit("a", "mac")),
            ("m2", edit("b", "kept")),
            ("m3", gone("c")),
            ("m4", insert("d", Some("c"), "end")),
        ];
        let answer = apply(db(), user, id, batch(3, mac)).await.unwrap();

        assert_eq!(
            texts(&temp, user, id).await,
            ["phone", "mac", "kept", "changed", "end"]
        );
        let revisions: Vec<i64> = answer.ops.iter().map(|entry| entry.revision).collect();
        assert_eq!(revisions, [4, 5, 6, 7, 8, 9], "the phone's edits come too");
        assert_eq!(answer.revision, 9);
        let ops: Vec<Op> = log(&temp, id).into_iter().map(|entry| entry.op).collect();
        let read = read(db(), user, id).await.unwrap();
        assert_eq!(replay(&ops), read.data.lines);
    }

    #[tokio::test]
    async fn a_batch_with_one_bad_edit_leaves_nothing_behind() {
        let temp = reports_database();
        let (user, id) = report(&temp).await;
        let long = "x".repeat(MAX_LINE_CHARS + 1);
        for bad in [
            edit("nope", "x"),
            insert("b", Some("nope"), "x"),
            insert("b", None, "two\nlines"),
            insert("b", None, "two\rlines"),
            insert("b", None, &long),
            insert("not an id", None, "x"),
            insert("", None, "x"),
        ] {
            let ops = vec![("ok", insert("a", None, "a")), ("bad", bad)];
            let refused = apply(Arc::clone(&temp.db), user, id, batch(0, ops)).await;
            assert!(
                matches!(refused, Err(AppErrors::InvalidRequest)),
                "{refused:?}"
            );
        }
        assert!(texts(&temp, user, id).await.is_empty());
        assert!(log(&temp, id).is_empty());
    }

    #[tokio::test]
    async fn a_batch_too_long_or_on_a_revision_the_report_never_had_is_refused() {
        let temp = reports_database();
        let (user, id) = report(&temp).await;
        let many = (0..=MAX_OPS)
            .map(|n| SentOp {
                id: format!("op-{n}"),
                op: insert(&format!("line-{n}"), None, ""),
            })
            .collect();
        for refused in [
            EditBatch {
                based_on: 0,
                ops: many,
            },
            batch(1, vec![]),
            batch(-1, vec![]),
        ] {
            let refused = apply(Arc::clone(&temp.db), user, id, refused).await;
            assert!(
                matches!(refused, Err(AppErrors::InvalidRequest)),
                "{refused:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_report_takes_its_most_lines_and_bytes_and_no_more() {
        let temp = reports_database();
        let (user, id) = report(&temp).await;
        let db = || Arc::clone(&temp.db);
        let lines = |from: usize, count: usize, text: &str| EditBatch {
            based_on: 0,
            ops: (from..from + count)
                .map(|n| SentOp {
                    id: format!("op-{n}"),
                    op: insert(&format!("line-{n}"), None, text),
                })
                .collect(),
        };
        for from in (0..MAX_LINES).step_by(MAX_OPS) {
            apply(db(), user, id, lines(from, MAX_OPS, ""))
                .await
                .unwrap();
        }
        let refused = apply(db(), user, id, lines(MAX_LINES, 1, "")).await;
        assert_eq!(module_error(&refused), Some(&ReportError::Full));
        assert_eq!(texts(&temp, user, id).await.len(), MAX_LINES);

        let heavy = create(db(), user, "Heavy").await.unwrap().id;
        let text = "x".repeat(MAX_LINE_CHARS);
        let fitting = MAX_BYTES / (MAX_LINE_CHARS + 1);
        apply(db(), user, heavy, lines(0, fitting, &text))
            .await
            .unwrap();
        let refused = apply(db(), user, heavy, lines(fitting, 1, &text)).await;
        assert_eq!(module_error(&refused), Some(&ReportError::Full));
    }

    #[tokio::test]
    async fn an_answer_carries_the_oldest_entries_when_there_are_too_many() {
        let temp = reports_database();
        let (user, id) = report(&temp).await;
        let db = || Arc::clone(&temp.db);
        apply(db(), user, id, batch(0, vec![("s", insert("a", None, ""))]))
            .await
            .unwrap();
        for round in 0..3 {
            let ops = (0..MAX_OPS)
                .map(|n| SentOp {
                    id: format!("op-{round}-{n}"),
                    op: edit("a", &format!("{round} {n}")),
                })
                .collect();
            let based_on = 1 + (round * MAX_OPS) as i64;
            apply(db(), user, id, EditBatch { based_on, ops })
                .await
                .unwrap();
        }
        let answer = apply(db(), user, id, batch(1, vec![])).await.unwrap();
        assert_eq!(answer.ops.len(), MAX_ENTRIES);
        assert_eq!(answer.ops[0].revision, 2);
        assert_eq!(answer.revision, 1 + 3 * MAX_OPS as i64);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn batches_sent_at_once_end_in_one_order() {
        let temp = reports_database();
        let (user, id) = report(&temp).await;
        let sending: Vec<_> = (0..20)
            .map(|device| {
                let ops = (0..5)
                    .map(|n| SentOp {
                        id: format!("op-{device}-{n}"),
                        op: insert(&format!("line-{device}-{n}"), None, "x"),
                    })
                    .collect();
                let sent = EditBatch { based_on: 0, ops };
                tokio::spawn(apply(Arc::clone(&temp.db), user, id, sent))
            })
            .collect();
        for sent in sending {
            sent.await.unwrap().unwrap();
        }
        let log = log(&temp, id);
        let revisions: Vec<i64> = log.iter().map(|entry| entry.revision).collect();
        assert_eq!(revisions, (1..=100).collect::<Vec<i64>>());
        let ops: Vec<Op> = log.into_iter().map(|entry| entry.op).collect();
        let read = read(Arc::clone(&temp.db), user, id).await.unwrap();
        assert_eq!(replay(&ops), read.data.lines);
        assert_eq!(read.data.revision, 100);
    }

    #[tokio::test]
    async fn a_report_opens_while_another_connection_writes() {
        let temp = reports_database();
        let (user, id) = report(&temp).await;
        let writing = rusqlite::Connection::open(temp.path()).unwrap();
        writing.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(texts(&temp, user, id).await.is_empty());
    }

    #[tokio::test]
    async fn a_user_has_at_most_so_many_reports_and_another_user_is_not_held_back() {
        let temp = reports_database();
        let (user, _) = report(&temp).await;
        let other = temp
            .db
            .setup_new_transaction(|conn| {
                for _ in 1..MAX_REPORTS {
                    conn.execute(
                        "INSERT INTO reports_documents (user_id, title, created_at, updated_at) \
                         VALUES (?1, 'x', 0, 0)",
                        [user],
                    )
                    .unwrap();
                }
                Ok(insert_user(conn, "bob"))
            })
            .unwrap();
        let refused = create(Arc::clone(&temp.db), user, "One more").await;
        assert_eq!(module_error(&refused), Some(&ReportError::TooManyReports));
        create(Arc::clone(&temp.db), other, "Mine").await.unwrap();
    }

    #[tokio::test]
    async fn a_deleted_report_and_a_deleted_account_leave_no_rows() {
        let temp = reports_database();
        let (user, first) = report(&temp).await;
        let db = || Arc::clone(&temp.db);
        let second = create(db(), user, "Second").await.unwrap().id;
        for id in [first, second] {
            let ops = vec![("s", insert("a", None, "a"))];
            apply(db(), user, id, batch(0, ops)).await.unwrap();
        }
        let rows = || {
            temp.db
                .read_now(|conn| {
                    let count = |table: &str| -> i64 {
                        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                            row.get(0)
                        })
                        .unwrap()
                    };
                    Ok([
                        count("reports_documents"),
                        count("reports_lines"),
                        count("reports_ops"),
                    ])
                })
                .unwrap()
        };
        delete(db(), user, first).await.unwrap();
        assert_eq!(rows(), [1, 1, 1]);
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("DELETE FROM users WHERE id = ?1", [user])
                    .unwrap();
                Ok(())
            })
            .unwrap();
        assert_eq!(rows(), [0, 0, 0]);
    }
}
