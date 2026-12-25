//! A user's reports: listing, making, reading, renaming and deleting them, and the edits their
//! devices send. Each is its owner's alone: to anyone else it doesn't exist.

use std::{sync::Arc, time::SystemTime};

use rusqlite::Connection;
use uuid::Uuid;

use crate::{
    api_models::{
        BatchAnswer, EditBatch, ReportEntry, ReportState, ReportText, SentOp, Version, VersionText,
    },
    database_related_scripts::db_reports,
    files::{self, Folder},
    lines::Lines,
    report_errors::ReportError,
    report_models::{LogEntry, Op, Report, ReportColumns, ReportKind},
    routes::live::OpenReports,
};
use bookserver_core::{
    database_related_scripts::{
        db::{convert_system_time_to_unix_time, logged},
        db_library_access::sees_library,
    },
    db::Database,
    error_types::{AppErrors, DatabaseError},
    models::{LibraryMetadata, LibraryType, QuerySeparator, Role, UserMetadata, WithId},
    routes::libraries::checked_name,
};

/// Per library, far beyond what its users write; it keeps one from filling the list without end.
/// A scan adds past it: a folder is shown whole.
pub const MAX_REPORTS: i64 = 10_000;
pub const MAX_LINES: usize = 10_000;
/// A long novel is about 1 MB; a report is read whole into memory with every batch.
pub const MAX_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_LINE_CHARS: usize = 10_000;
pub const MAX_OPS: usize = 500;
/// The most log entries one answer carries.
pub const MAX_ENTRIES: usize = 1_000;

/// What a report's log takes up at most, about ten times the longest report: past it, its oldest
/// edits go.
pub const MAX_HISTORY_BYTES: i64 = 20 * 1024 * 1024;
/// What is kept of a log that got too long: well under the most, so not every batch after shortens
/// it again.
const KEPT_HISTORY_BYTES: i64 = MAX_HISTORY_BYTES / 4 * 3;

/// Edits less than this many seconds apart are one version of a report's history.
pub const VERSION_GAP: i64 = 5 * 60;
pub const MAX_VERSIONS: i64 = 1_000;

/// The ids devices make up are UUIDs, 36 characters long.
const MAX_ID_LENGTH: usize = 36;

/// The reports of the library `library_id` as the user `user_id` is shown them, the last changed
/// first; 404 `not_found` for a library that holds no reports.
pub async fn reports_of(
    db: Arc<Database>,
    user_id: i64,
    library_id: i64,
) -> Result<Vec<WithId<ReportEntry>>, AppErrors> {
    let (mut reports, folder, admin) = db
        .read(move |conn| {
            check_library(conn, library_id)?;
            let folder = Folder::of_library(conn, library_id)?;
            let reports = Database::search_for_multiple_rows_with_id_with_connection::<Report>(
                conn,
                &[ReportColumns::LibraryId],
                &[&library_id],
                QuerySeparator::And,
            )?;
            Ok((reports, folder, is_admin(conn, user_id)?))
        })
        .await?;
    reports.sort_by_key(|report| std::cmp::Reverse((report.data.updated_at, report.id)));
    Ok(reports
        .into_iter()
        .map(|report| WithId {
            id: report.id,
            data: {
                let can_manage = admin || report.data.created_by == Some(user_id);
                let root = folder.as_ref().map(|folder| folder.root.as_path());
                ReportEntry::new(report.data, root, can_manage)
            },
        })
        .collect())
}

/// A new, empty report of the library `library_id`, made by the user `user_id`; 404 `not_found` as
/// [`reports_of`], 400 `invalid_name` for a title of no or more than
/// 200 characters once trimmed, 409 `too_many_reports` past [`MAX_REPORTS`]. In a library with a
/// folder it is a new file of `inside`, a folder in it by its path (`files::create`); 400 for a kind the app makes none of, 409
/// `report_needs_folder` for a Word or Excel file in one without.
pub async fn create(
    db: Arc<Database>,
    user_id: i64,
    library_id: i64,
    title: &str,
    inside: Option<&str>,
    kind: ReportKind,
) -> Result<WithId<ReportText>, AppErrors> {
    if !kind.starts_empty() {
        return Err(AppErrors::InvalidRequest);
    }
    let title = checked_name(title)?;
    let inside = inside.unwrap_or_default().to_string();
    let folder = Arc::clone(&db)
        .read(move |conn| {
            check_library(conn, library_id)?;
            Ok(Folder::of_library(conn, library_id)?)
        })
        .await?;
    if let Some(folder) = folder {
        return files::on_disk(move || {
            let id = files::create(&db, user_id, library_id, &folder, &inside, &title, kind)?;
            db.read_now(|conn| text(conn, user_id, id, readable(conn, user_id, id)?))
        })
        .await;
    }
    if !inside.is_empty() {
        return Err(DatabaseError::EntryNotFound.into());
    }
    if kind != ReportKind::Markdown {
        return Err(ReportError::NeedsFolder.into());
    }
    let now = unix_now();
    db.transact(move |conn| {
        check_room(conn, library_id)?;
        let report = Report {
            library_id,
            created_by: Some(user_id),
            title,
            created_at: now,
            updated_at: now,
            ..Report::default()
        };
        let id = Database::insert_with_connection(conn, &report)?;
        text(conn, user_id, id, report)
    })
    .await
}

/// 409 `too_many_reports` for a library that can take no other.
pub(crate) fn check_room(conn: &Connection, library_id: i64) -> Result<(), AppErrors> {
    match db_reports::count_of(conn, library_id)? >= MAX_REPORTS {
        true => Err(ReportError::TooManyReports.into()),
        false => Ok(()),
    }
}

/// The report `id` with its lines; 404 `not_found` unless the user `user_id` sees its library.
pub async fn read(
    db: Arc<Database>,
    user_id: i64,
    id: i64,
) -> Result<WithId<ReportText>, AppErrors> {
    snapshot(db, move |conn| {
        let report = with_lines(conn, user_id, id)?;
        text(conn, user_id, id, report)
    })
    .await
}

/// The report `id`, titled `title` from now on; 400 `invalid_name` as
/// [`create`], 404 `not_found` as [`read`], 403 `not_report_creator` to anyone but its
/// creator and admins. Its file is renamed with it (`files::rename`).
pub async fn rename(
    db: Arc<Database>,
    open: OpenReports,
    user_id: i64,
    id: i64,
    title: &str,
) -> Result<WithId<ReportEntry>, AppErrors> {
    let title = checked_name(title)?;
    files::on_disk(move || {
        files::rename(&db, id, &title, |conn, id| manageable(conn, user_id, id))?;
        open.wake(id);
        db.read_now(|conn| {
            let report = readable(conn, user_id, id)?;
            Ok(WithId {
                id,
                data: entry(conn, report, true)?,
            })
        })
    })
    .await
}

/// Deletes the report `id` with its lines, its log and its file (`files::delete`); refused as
/// [`rename`].
pub async fn delete(
    db: Arc<Database>,
    open: OpenReports,
    user_id: i64,
    id: i64,
) -> Result<(), AppErrors> {
    files::on_disk(move || {
        files::delete(&db, id, |conn, id| manageable(conn, user_id, id))?;
        open.wake(id);
        Ok(())
    })
    .await
}

/// Applies `batch` to the report `id`, all of it or nothing, and answers
/// what changed since the revision it was made on; an edit the log holds already is skipped. 404
/// `not_found` as [`read`], 400 `invalid_request` for an edit that can't be
/// one, 409 `report_full` past [`MAX_LINES`] or [`MAX_BYTES`].
pub async fn apply(
    db: Arc<Database>,
    open: OpenReports,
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
    change(db, open, id, move |conn| {
        apply_in(conn, user_id, id, batch, now)
    })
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
    let report = with_lines(conn, user_id, id)?;
    let start = report.revision;
    if !(0..=start).contains(&based_on) {
        return Err(AppErrors::InvalidRequest);
    }
    let mut revision = start;
    let mut added = 0;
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
            added += db_reports::add_to_log(conn, id, &op_id, &LogEntry { revision, op }, now)?;
        }
    }
    if revision > start {
        check_size(&lines)?;
        store(conn, id, report, lines, (revision, added), now)?;
    }
    news(conn, user_id, id, based_on).map(|news| news.answer)
}

/// 409 `report_full` past [`MAX_LINES`] or [`MAX_BYTES`].
pub(crate) fn check_size(lines: &Lines) -> Result<(), AppErrors> {
    let (count, bytes) = lines.size();
    match count > MAX_LINES || bytes > MAX_BYTES {
        true => Err(ReportError::Full.into()),
        false => Ok(()),
    }
}

/// What a report's stream tells of it.
pub(crate) struct News {
    pub state: ReportState,
    pub answer: BatchAnswer,
}

/// The report `id`: its title and the state of its file, its revision and its log after `after`, which
/// is left out when the log starts later.
pub(crate) fn news(
    conn: &Connection,
    user_id: i64,
    id: i64,
    after: i64,
) -> Result<News, AppErrors> {
    let report = readable(conn, user_id, id)?;
    let ops = match after < report.history_start {
        true => Vec::new(),
        false => db_reports::log_after(conn, id, after, MAX_ENTRIES)?,
    };
    let revision = report.revision;
    // Whether the caller may manage it is no part of its state.
    let entry = entry(conn, report, false)?;
    Ok(News {
        state: ReportState {
            title: entry.title,
            file: entry.file,
            file_failed: entry.file_failed,
        },
        answer: BatchAnswer { revision, ops },
    })
}

/// The history of the report `id`, the newest version first — the last what its file held when a
/// scan found it, while the log goes back that far; 404 `not_found` as [`read`].
pub async fn versions(db: Arc<Database>, user_id: i64, id: i64) -> Result<Vec<Version>, AppErrors> {
    db.read(move |conn| {
        let report = with_lines(conn, user_id, id)?;
        let mut versions = db_reports::versions(conn, id, VERSION_GAP, MAX_VERSIONS)?;
        if report.history_start == 0 && db_reports::has_history_start(conn, id)? {
            versions.push(Version {
                revision: 0,
                created_at: report.created_at,
            });
        }
        Ok(versions)
    })
    .await
}

/// The report `id` as it was at `revision`; 404 `not_found` as [`read`],
/// and for a revision it never had or one its history no longer goes back to.
pub async fn version(
    db: Arc<Database>,
    user_id: i64,
    id: i64,
    revision: i64,
) -> Result<VersionText, AppErrors> {
    snapshot(db, move |conn| {
        known_revision(&with_lines(conn, user_id, id)?, revision)?;
        Ok(VersionText {
            revision,
            lines: db_reports::lines_at(conn, id, revision)?.shown(),
        })
    })
    .await
}

/// Makes the report `id` what it was at `revision`, by adding edits: nothing
/// leaves its history, so a restoration can be undone by another. 404 as [`version`].
pub async fn restore(
    db: Arc<Database>,
    open: OpenReports,
    user_id: i64,
    id: i64,
    revision: i64,
) -> Result<WithId<ReportText>, AppErrors> {
    let now = unix_now();
    change(db, open, id, move |conn| {
        let report = with_lines(conn, user_id, id)?;
        known_revision(&report, revision)?;
        let target = db_reports::lines_at(conn, id, revision)?.shown();
        let mut lines = db_reports::lines(conn, id)?;
        let first = report.revision;
        let (mut last, mut added) = (first, 0);
        for op in lines.restore(target, last + 1) {
            last += 1;
            let entry = LogEntry { revision: last, op };
            added += db_reports::add_to_log(conn, id, &Uuid::new_v4().to_string(), &entry, now)?;
        }
        if last > first {
            store(conn, id, report, lines, (last, added), now)?;
        }
        text(conn, user_id, id, readable(conn, user_id, id)?)
    })
    .await
}

fn known_revision(report: &Report, revision: i64) -> Result<(), DatabaseError> {
    match (report.history_start..=report.revision).contains(&revision) {
        true => Ok(()),
        false => Err(DatabaseError::EntryNotFound),
    }
}

/// Stores `lines`, those of `report` changed up to `revision` by edits that added `added` bytes to
/// its log, and shortens a log that got too long.
pub(crate) fn store(
    conn: &Connection,
    id: i64,
    report: Report,
    mut lines: Lines,
    (revision, added): (i64, i64),
    now: i64,
) -> Result<(), DatabaseError> {
    let (mut history_start, mut history_bytes) =
        (report.history_start, report.history_bytes + added);
    if history_bytes > MAX_HISTORY_BYTES {
        // The revision its file holds may go, and with it what tells a change from outside.
        if report.file_path.is_some() && db_reports::file_lines(conn, id)?.is_none() {
            let held = db_reports::lines_at(conn, id, report.file_revision)?.shown();
            db_reports::store_file_lines(conn, id, &held)?;
        }
        (history_start, history_bytes) =
            db_reports::drop_oldest(conn, id, history_bytes, KEPT_HISTORY_BYTES)?;
        // Kept for good, the lines deleted would pile up as the log no longer does.
        let forgotten = lines.forget_deleted(history_start);
        db_reports::delete_lines(conn, id, &forgotten)?;
    }
    db_reports::store_lines(conn, id, &lines)?;
    Database::update_multiple_values_with_connection::<Report>(
        conn,
        &[
            ReportColumns::Revision,
            ReportColumns::UpdatedAt,
            ReportColumns::HistoryStart,
            ReportColumns::HistoryBytes,
        ],
        &[&revision, &now, &history_start, &history_bytes],
        id,
    )?;
    Ok(())
}

/// Changes the report `id` by `operation`, in a transaction, and then wakes its streams.
async fn change<T: Send + 'static>(
    db: Arc<Database>,
    open: OpenReports,
    id: i64,
    operation: impl FnOnce(&Connection) -> Result<T, AppErrors> + Send + 'static,
) -> Result<T, AppErrors> {
    // A task of its own: a device that hangs up ends its handler, while the transaction still
    // commits, and the other devices would hear nothing of it.
    let changing = tokio::spawn(async move {
        let changed = db.transact(operation).await;
        if changed.is_ok() {
            open.wake(id);
        }
        changed
    });
    changing.await.map_err(|err| {
        tracing::error!("The task changing a report did not finish: {err}");
        DatabaseError::TransactionFailure
    })?
}

/// Reads by `operation` from one snapshot: a batch between two queries would give the lines of one
/// revision under the number of another.
pub(crate) async fn snapshot<T: Send + 'static>(
    db: Arc<Database>,
    operation: impl FnOnce(&Connection) -> Result<T, AppErrors> + Send + 'static,
) -> Result<T, AppErrors> {
    db.read(move |conn| {
        let snapshot = conn.unchecked_transaction().map_err(logged(
            "opening",
            "a read transaction",
            DatabaseError::TransactionFailure,
        ))?;
        operation(&snapshot)
    })
    .await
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

/// The report `id`, if the user sees its library: whoever does reads and writes it.
pub(crate) fn readable(conn: &Connection, user_id: i64, id: i64) -> Result<Report, AppErrors> {
    let report = Database::get_entry_with_connection::<Report>(conn, id)?;
    match sees_library(conn, user_id, report.library_id)? {
        true => Ok(report),
        false => Err(DatabaseError::EntryNotFound.into()),
    }
}

/// [`readable`], for what works on a report's lines; 409 `report_is_document` for any other kind,
/// which has none: an app that doesn't know them would show it empty.
pub(crate) fn with_lines(conn: &Connection, user_id: i64, id: i64) -> Result<Report, AppErrors> {
    let report = readable(conn, user_id, id)?;
    match report.kind() {
        ReportKind::Markdown => Ok(report),
        ReportKind::Word | ReportKind::Excel | ReportKind::PowerPoint => {
            Err(ReportError::IsDocument.into())
        }
    }
}

/// Refuses a change only the report's creator and admins make: renaming or deleting it.
fn manageable(conn: &Connection, user_id: i64, id: i64) -> Result<(), AppErrors> {
    let report = readable(conn, user_id, id)?;
    match may_manage(conn, user_id, &report)? {
        true => Ok(()),
        false => Err(ReportError::NotCreator.into()),
    }
}

pub(crate) fn may_manage(
    conn: &Connection,
    user_id: i64,
    report: &Report,
) -> Result<bool, DatabaseError> {
    Ok(report.created_by == Some(user_id) || is_admin(conn, user_id)?)
}

fn is_admin(conn: &Connection, user_id: i64) -> Result<bool, DatabaseError> {
    let user = Database::get_entry_with_connection::<UserMetadata>(conn, user_id)?;
    Ok(user.role == Role::Admin)
}

/// `not_found` for a library that is unknown or holds no reports.
fn check_library(conn: &Connection, library_id: i64) -> Result<(), DatabaseError> {
    let library = Database::get_entry_with_connection::<LibraryMetadata>(conn, library_id)?;
    match library.library_type {
        LibraryType::Reports => Ok(()),
        _ => Err(DatabaseError::EntryNotFound),
    }
}

/// `report` as the caller is shown it.
pub(crate) fn entry(
    conn: &Connection,
    report: Report,
    can_manage: bool,
) -> Result<ReportEntry, DatabaseError> {
    let folder = Folder::of_library(conn, report.library_id)?;
    let root = folder.as_ref().map(|folder| folder.root.as_path());
    Ok(ReportEntry::new(report, root, can_manage))
}

fn text(
    conn: &Connection,
    user_id: i64,
    id: i64,
    report: Report,
) -> Result<WithId<ReportText>, AppErrors> {
    let can_manage = may_manage(conn, user_id, &report)?;
    let lines = db_reports::lines(conn, id)?.shown();
    Ok(WithId {
        id,
        data: ReportText {
            revision: report.revision,
            lines,
            entry: entry(conn, report, can_manage)?,
        },
    })
}

pub(crate) fn unix_now() -> i64 {
    convert_system_time_to_unix_time(SystemTime::now())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{
        delete as gone, edit, insert, insert_reports_library, replay, reports_database, LIBRARY,
    };
    use bookserver_core::test_support::{insert_user, module_error, TempDatabase};

    async fn report(temp: &TempDatabase) -> (i64, i64) {
        let user = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "alice")))
            .unwrap();
        let created = create(
            Arc::clone(&temp.db),
            user,
            LIBRARY,
            " Trip ",
            None,
            ReportKind::Markdown,
        )
        .await
        .unwrap();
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
        let first = apply(
            Arc::clone(&temp.db),
            OpenReports::default(),
            user,
            id,
            sent(),
        )
        .await
        .unwrap();
        let again = apply(
            Arc::clone(&temp.db),
            OpenReports::default(),
            user,
            id,
            sent(),
        )
        .await
        .unwrap();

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
        apply(db(), OpenReports::default(), user, id, batch(0, start))
            .await
            .unwrap();
        let phone = vec![
            ("p1", edit("a", "phone")),
            ("p2", gone("b")),
            ("p3", edit("c", "changed")),
        ];
        apply(db(), OpenReports::default(), user, id, batch(3, phone))
            .await
            .unwrap();

        let mac = vec![
            ("m1", edit("a", "mac")),
            ("m2", edit("b", "kept")),
            ("m3", gone("c")),
            ("m4", insert("d", Some("c"), "end")),
        ];
        let answer = apply(db(), OpenReports::default(), user, id, batch(3, mac))
            .await
            .unwrap();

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
            let refused = apply(
                Arc::clone(&temp.db),
                OpenReports::default(),
                user,
                id,
                batch(0, ops),
            )
            .await;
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
            let refused = apply(
                Arc::clone(&temp.db),
                OpenReports::default(),
                user,
                id,
                refused,
            )
            .await;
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
            apply(
                db(),
                OpenReports::default(),
                user,
                id,
                lines(from, MAX_OPS, ""),
            )
            .await
            .unwrap();
        }
        let refused = apply(
            db(),
            OpenReports::default(),
            user,
            id,
            lines(MAX_LINES, 1, ""),
        )
        .await;
        assert_eq!(module_error(&refused), Some(&ReportError::Full));
        assert_eq!(texts(&temp, user, id).await.len(), MAX_LINES);

        let heavy = create(db(), user, LIBRARY, "Heavy", None, ReportKind::Markdown)
            .await
            .unwrap()
            .id;
        let text = "x".repeat(MAX_LINE_CHARS);
        let fitting = MAX_BYTES / (MAX_LINE_CHARS + 1);
        apply(
            db(),
            OpenReports::default(),
            user,
            heavy,
            lines(0, fitting, &text),
        )
        .await
        .unwrap();
        let refused = apply(
            db(),
            OpenReports::default(),
            user,
            heavy,
            lines(fitting, 1, &text),
        )
        .await;
        assert_eq!(module_error(&refused), Some(&ReportError::Full));
    }

    #[tokio::test]
    async fn an_answer_carries_the_oldest_entries_when_there_are_too_many() {
        let temp = reports_database();
        let (user, id) = report(&temp).await;
        let db = || Arc::clone(&temp.db);
        apply(
            db(),
            OpenReports::default(),
            user,
            id,
            batch(0, vec![("s", insert("a", None, ""))]),
        )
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
            apply(
                db(),
                OpenReports::default(),
                user,
                id,
                EditBatch { based_on, ops },
            )
            .await
            .unwrap();
        }
        let answer = apply(db(), OpenReports::default(), user, id, batch(1, vec![]))
            .await
            .unwrap();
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
                tokio::spawn(apply(
                    Arc::clone(&temp.db),
                    OpenReports::default(),
                    user,
                    id,
                    sent,
                ))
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
    async fn a_library_holds_at_most_so_many_reports_and_another_is_not_held_back() {
        let temp = reports_database();
        let (user, _) = report(&temp).await;
        let other = temp
            .db
            .setup_new_transaction(|conn| {
                for _ in 1..MAX_REPORTS {
                    conn.execute(
                        "INSERT INTO reports_documents (library_id, title, created_at, updated_at) \
                         VALUES (?1, 'x', 0, 0)",
                        [LIBRARY],
                    )
                    .unwrap();
                }
                Ok(insert_reports_library(conn, "Work"))
            })
            .unwrap();
        let refused = create(
            Arc::clone(&temp.db),
            user,
            LIBRARY,
            "One more",
            None,
            ReportKind::Markdown,
        )
        .await;
        assert_eq!(module_error(&refused), Some(&ReportError::TooManyReports));
        create(
            Arc::clone(&temp.db),
            user,
            other,
            "Mine",
            None,
            ReportKind::Markdown,
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn a_deleted_report_leaves_no_rows_and_a_deleted_account_leaves_its_reports() {
        let temp = reports_database();
        let (user, first) = report(&temp).await;
        let db = || Arc::clone(&temp.db);
        let second = create(db(), user, LIBRARY, "Second", None, ReportKind::Markdown)
            .await
            .unwrap()
            .id;
        for id in [first, second] {
            let ops = vec![("s", insert("a", None, "a"))];
            apply(db(), OpenReports::default(), user, id, batch(0, ops))
                .await
                .unwrap();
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
        delete(db(), OpenReports::default(), user, first)
            .await
            .unwrap();
        assert_eq!(rows(), [1, 1, 1]);
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("DELETE FROM users WHERE id = ?1", [user])
                    .unwrap();
                Ok(())
            })
            .unwrap();
        assert_eq!(rows(), [1, 1, 1]);
        let bob = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "bob")))
            .unwrap();
        assert_eq!(texts(&temp, bob, second).await, ["a"]);
        let refused = delete(db(), OpenReports::default(), bob, second).await;
        assert_eq!(module_error(&refused), Some(&ReportError::NotCreator));
    }

    #[tokio::test]
    async fn the_history_joins_edits_close_together_and_a_version_reads_as_it_was() {
        let temp = reports_database();
        let (user, id) = report(&temp).await;
        let db = || Arc::clone(&temp.db);
        assert_eq!(versions(db(), user, id).await.unwrap(), []);
        // 299 s after the one before, the second is one version with it; 300 s on, the third isn't.
        for (n, at) in [1_000, 1_299, 1_599].into_iter().enumerate() {
            let op = match n {
                0 => insert("a", None, "0"),
                _ => edit("a", &n.to_string()),
            };
            let ops = vec![SentOp {
                id: format!("op-{n}"),
                op,
            }];
            let sent = EditBatch {
                based_on: n as i64,
                ops,
            };
            temp.db
                .setup_new_transaction(|conn| apply_in(conn, user, id, sent, at))
                .unwrap();
        }
        let version_at = |revision, created_at| Version {
            revision,
            created_at,
        };
        assert_eq!(
            versions(db(), user, id).await.unwrap(),
            [version_at(3, 1_599), version_at(2, 1_299)]
        );
        for (n, at) in [(4, 7_100), (5, 7_199), (6, 7_200)] {
            let ops = vec![(format!("op-{n}"), edit("a", "x"))];
            let ops = ops.into_iter().map(|(id, op)| SentOp { id, op }).collect();
            let sent = EditBatch { based_on: 3, ops };
            temp.db
                .setup_new_transaction(|conn| apply_in(conn, user, id, sent, at))
                .unwrap();
        }
        let listed = versions(db(), user, id).await.unwrap();
        assert_eq!(
            listed[..2],
            [version_at(6, 7_200), version_at(5, 7_199)],
            "a new hour is a new version"
        );
        for (revision, expected) in [(0, None), (1, Some("0")), (2, Some("1")), (3, Some("2"))] {
            let read = version(db(), user, id, revision).await.unwrap();
            let texts: Vec<&str> = read.lines.iter().map(|line| line.text.as_str()).collect();
            assert_eq!(texts, Vec::from_iter(expected));
        }
        for unknown in [-1, 7] {
            assert!(version(db(), user, id, unknown).await.is_err());
        }
    }

    #[tokio::test]
    async fn a_restored_version_is_new_edits_and_can_be_undone_by_another() {
        let temp = reports_database();
        let (user, id) = report(&temp).await;
        let db = || Arc::clone(&temp.db);
        let open = OpenReports::default;
        let written = vec![
            ("1", insert("a", None, "a")),
            ("2", insert("b", Some("a"), "b")),
            ("3", edit("a", "A")),
            ("4", gone("b")),
            ("5", insert("c", Some("a"), "c")),
        ];
        apply(db(), open(), user, id, batch(0, written))
            .await
            .unwrap();

        let back = restore(db(), open(), user, id, 2).await.unwrap();
        assert_eq!(texts(&temp, user, id).await, ["a", "b"]);
        assert_eq!(back.data.revision, 8);
        assert_eq!(back.data.lines.len(), 2);

        restore(db(), open(), user, id, 5).await.unwrap();
        assert_eq!(texts(&temp, user, id).await, ["A", "c"]);
        let ops: Vec<Op> = log(&temp, id).into_iter().map(|entry| entry.op).collect();
        let now = read(db(), user, id).await.unwrap();
        assert_eq!(replay(&ops), now.data.lines);

        let same = restore(db(), open(), user, id, now.data.revision).await;
        assert_eq!(same.unwrap().data.revision, now.data.revision);
        for unknown in [-1, now.data.revision + 1] {
            assert!(restore(db(), open(), user, id, unknown).await.is_err());
        }
    }

    #[tokio::test]
    async fn a_log_too_long_loses_its_oldest_edits_and_the_report_nothing() {
        let temp = reports_database();
        let (user, id) = report(&temp).await;
        let db = || Arc::clone(&temp.db);
        let open = OpenReports::default;
        let ops = vec![
            ("s1", insert("a", None, "")),
            ("s2", insert("old", Some("a"), "deleted early")),
            ("s3", insert("z", Some("old"), "end")),
            ("s4", gone("old")),
        ];
        apply(db(), open(), user, id, batch(0, ops)).await.unwrap();
        let mut revision = 4;
        let mut round = 0;
        let stored = || {
            temp.db
                .read_now(|conn| Ok(readable(conn, user, id).unwrap()))
                .unwrap()
        };
        while stored().history_start == 0 {
            round += 1;
            let ops = (0..150)
                .map(|n| SentOp {
                    id: format!("op-{round}-{n}"),
                    op: edit("a", &format!("{round} {n} {}", "x".repeat(9_900))),
                })
                .collect();
            let sent = EditBatch {
                based_on: revision,
                ops,
            };
            let answer = apply(db(), open(), user, id, sent).await.unwrap();
            assert_eq!(answer.ops.len(), 150);
            revision = answer.revision;
            assert!(round < 20, "it never got shorter");
        }

        let after = stored();
        assert!(after.history_bytes <= KEPT_HISTORY_BYTES);
        let counted: i64 = temp
            .db
            .read_now(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT SUM(octet_length(op) + 100) FROM reports_ops",
                        [],
                        |row| row.get(0),
                    )
                    .unwrap())
            })
            .unwrap();
        assert_eq!(counted, after.history_bytes);

        let now = texts(&temp, user, id).await;
        assert!(now[0].starts_with(&format!("{round} 149 ")));
        assert_eq!(now[1], "end");
        let last = version(db(), user, id, revision).await.unwrap().lines;
        assert_eq!(last, read(db(), user, id).await.unwrap().data.lines);
        let first = version(db(), user, id, after.history_start).await.unwrap();
        assert_eq!(first.lines.len(), 2);
        assert!(version(db(), user, id, after.history_start - 1)
            .await
            .is_err());

        // A device gone since before: told to read anew, its edit of a line still there taken.
        let ops = vec![("late", edit("z", "from offline"))];
        let answer = apply(db(), open(), user, id, batch(4, ops)).await.unwrap();
        assert_eq!((answer.revision, answer.ops), (revision + 1, vec![]));
        assert_eq!(texts(&temp, user, id).await[1], "from offline");
        let ops = vec![("later", edit("old", "x"))];
        let refused = apply(db(), open(), user, id, batch(4, ops)).await;
        assert!(matches!(refused, Err(AppErrors::InvalidRequest)));

        restore(db(), open(), user, id, after.history_start)
            .await
            .unwrap();
        assert_eq!(read(db(), user, id).await.unwrap().data.lines, first.lines);
    }
}
