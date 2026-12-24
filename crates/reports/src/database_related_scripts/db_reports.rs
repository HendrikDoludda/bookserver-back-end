//! A report's lines and log, both keyed by two columns, so read and written here rather than
//! through the operation traits.

use rusqlite::{params, types::Type, Connection, OptionalExtension, Row};

use crate::{
    api_models::Version,
    lines::{Lines, StoredLine},
    report_models::{LogEntry, Op},
};
use bookserver_core::{database_related_scripts::db::logged, error_types::DatabaseError};

/// How many reports the user `user_id` has.
pub fn count_of(conn: &Connection, user_id: i64) -> Result<i64, DatabaseError> {
    conn.query_row(
        "SELECT COUNT(*) FROM reports_documents WHERE user_id = ?1",
        [user_id],
        |row| row.get(0),
    )
    .map_err(logged(
        "counting",
        "reports_documents",
        DatabaseError::QueryFailure,
    ))
}

/// The lines of the report `report_id`, deleted ones included.
pub fn lines(conn: &Connection, report_id: i64) -> Result<Lines, DatabaseError> {
    let failed = || logged("reading", "reports_lines", DatabaseError::QueryFailure);
    let mut query = conn
        .prepare_cached(
            "SELECT line_id, previous, text, revision, deleted FROM reports_lines \
             WHERE report_id = ?1",
        )
        .map_err(failed())?;
    let rows = query
        .query_map([report_id], |row| {
            Ok(StoredLine {
                id: row.get("line_id")?,
                previous: row.get("previous")?,
                text: row.get("text")?,
                revision: row.get("revision")?,
                deleted: row.get("deleted")?,
            })
        })
        .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
        .map_err(failed())?;
    Lines::from_rows(rows).map_err(|_| {
        tracing::error!("The lines of report {report_id} don't form one list");
        DatabaseError::QueryFailure
    })
}

/// Writes the rows of `lines` changed since they were read.
pub fn store_lines(conn: &Connection, report_id: i64, lines: &Lines) -> Result<(), DatabaseError> {
    let failed = || logged("writing", "reports_lines", DatabaseError::UpdatingFailure);
    let mut upsert = conn
        .prepare_cached(
            "INSERT INTO reports_lines (report_id, line_id, previous, text, revision, deleted) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT (report_id, line_id) DO UPDATE SET previous = excluded.previous, \
             text = excluded.text, revision = excluded.revision, deleted = excluded.deleted",
        )
        .map_err(failed())?;
    for line in lines.changed_rows() {
        upsert
            .execute(params![
                report_id,
                line.id,
                line.previous,
                line.text,
                line.revision,
                line.deleted
            ])
            .map_err(failed())?;
    }
    Ok(())
}

/// The revision the edit `op_id` got in the report `report_id`, if its log holds it.
pub fn revision_of(
    conn: &Connection,
    report_id: i64,
    op_id: &str,
) -> Result<Option<i64>, DatabaseError> {
    let failed = || logged("reading", "reports_ops", DatabaseError::QueryFailure);
    conn.prepare_cached("SELECT revision FROM reports_ops WHERE report_id = ?1 AND op_id = ?2")
        .map_err(failed())?
        .query_row(params![report_id, op_id], |row| row.get(0))
        .optional()
        .map_err(failed())
}

/// Adds `entry` to the log of the report `report_id`, under the id its device gave the edit.
pub fn add_to_log(
    conn: &Connection,
    report_id: i64,
    op_id: &str,
    entry: &LogEntry,
    now: i64,
) -> Result<(), DatabaseError> {
    let failed = || {
        logged(
            "inserting into",
            "reports_ops",
            DatabaseError::InsertionFailure,
        )
    };
    let op = serde_json::to_string(&entry.op).map_err(|cause| {
        tracing::error!("Writing an edit as JSON failed: {cause}");
        DatabaseError::InsertionFailure
    })?;
    conn.prepare_cached(
        "INSERT INTO reports_ops (report_id, revision, op_id, op, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .map_err(failed())?
    .execute(params![report_id, entry.revision, op_id, op, now])
    .map_err(failed())?;
    Ok(())
}

/// The log of the report `report_id` after the revision `after`: the oldest `limit` entries.
pub fn log_after(
    conn: &Connection,
    report_id: i64,
    after: i64,
    limit: usize,
) -> Result<Vec<LogEntry>, DatabaseError> {
    let failed = || logged("reading", "reports_ops", DatabaseError::QueryFailure);
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    conn.prepare_cached(
        "SELECT revision, op FROM reports_ops WHERE report_id = ?1 AND revision > ?2 \
         ORDER BY revision LIMIT ?3",
    )
    .map_err(failed())?
    .query_map(params![report_id, after, limit], |row| {
        Ok(LogEntry {
            revision: row.get("revision")?,
            op: stored_op(row)?,
        })
    })
    .and_then(Iterator::collect)
    .map_err(failed())
}

/// What the report `report_id` showed at `revision`, played back from its log.
pub fn lines_at(conn: &Connection, report_id: i64, revision: i64) -> Result<Lines, DatabaseError> {
    let failed = || logged("reading", "reports_ops", DatabaseError::QueryFailure);
    let mut query = conn
        .prepare_cached(
            "SELECT op FROM reports_ops WHERE report_id = ?1 AND revision <= ?2 ORDER BY revision",
        )
        .map_err(failed())?;
    let ops = query
        .query_map([report_id, revision], stored_op)
        .map_err(failed())?;
    let mut lines = Lines::default();
    for op in ops {
        lines.follow(op.map_err(failed())?).map_err(|_| {
            tracing::error!("The log of report {report_id} names a line not shown at that point");
            DatabaseError::QueryFailure
        })?;
    }
    Ok(lines)
}

/// The history of the report `report_id`: edits less than `gap` seconds apart are one version.
/// The latest `limit`, the newest first.
pub fn versions(
    conn: &Connection,
    report_id: i64,
    gap: i64,
    limit: i64,
) -> Result<Vec<Version>, DatabaseError> {
    let failed = || logged("reading", "reports_ops", DatabaseError::QueryFailure);
    conn.prepare_cached(
        "SELECT revision, created_at FROM ( \
             SELECT revision, created_at, \
                 LEAD(created_at) OVER (ORDER BY revision) AS next FROM reports_ops \
             WHERE report_id = ?1 \
         ) WHERE next IS NULL OR next - created_at >= ?2 ORDER BY revision DESC LIMIT ?3",
    )
    .map_err(failed())?
    .query_map([report_id, gap, limit], |row| {
        Ok(Version {
            revision: row.get("revision")?,
            created_at: row.get("created_at")?,
        })
    })
    .and_then(Iterator::collect)
    .map_err(failed())
}

fn stored_op(row: &Row) -> rusqlite::Result<Op> {
    let column = row.as_ref().column_index("op")?;
    serde_json::from_str(&row.get::<_, String>(column)?).map_err(|cause| {
        rusqlite::Error::FromSqlConversionFailure(column, Type::Text, cause.into())
    })
}
