//! A report's lines and log, both keyed by two columns, so read and written here rather than
//! through the operation traits.

use rusqlite::{params, types::Type, Connection, OptionalExtension, Row};

use crate::{
    api_models::{LineEntry, Version},
    lines::{Lines, StoredLine, UnknownLine},
    report_models::{LogEntry, Op},
};
use bookserver_core::{database_related_scripts::db::logged, error_types::DatabaseError};

/// What a log entry takes up besides its edit: its ids, its time and its place in two indexes,
/// about. Migration 2 counts with it too.
const ENTRY_BYTES: i64 = 100;

/// How many reports the library `library_id` holds.
pub fn count_of(conn: &Connection, library_id: i64) -> Result<i64, DatabaseError> {
    conn.query_row(
        "SELECT COUNT(*) FROM reports_documents WHERE library_id = ?1",
        [library_id],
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

/// Adds `entry` to the log of the report `report_id`, under the id its device gave the edit;
/// answers the bytes it takes up.
pub fn add_to_log(
    conn: &Connection,
    report_id: i64,
    op_id: &str,
    entry: &LogEntry,
    now: i64,
) -> Result<i64, DatabaseError> {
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
    Ok(op.len() as i64 + ENTRY_BYTES)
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

/// What the report `report_id` showed at `revision`, played back from its history's start.
pub fn lines_at(conn: &Connection, report_id: i64, revision: i64) -> Result<Lines, DatabaseError> {
    let failed = || logged("reading", "reports_ops", DatabaseError::QueryFailure);
    let broken = |_: UnknownLine| {
        tracing::error!("The log of report {report_id} names a line not shown at that point");
        DatabaseError::QueryFailure
    };
    let mut lines = Lines::default();
    let mut above = None;
    let mut start = conn
        .prepare_cached(
            "SELECT line_id, text FROM reports_history_start WHERE report_id = ?1 ORDER BY position",
        )
        .map_err(failed())?;
    let start = start
        .query_map([report_id], |row| {
            Ok((row.get("line_id")?, row.get("text")?))
        })
        .map_err(failed())?;
    for line in start {
        let (line, text): (String, String) = line.map_err(failed())?;
        let after = above.replace(line.clone());
        let insert = Op::Insert { line, after, text };
        lines.follow(insert).map_err(broken)?;
    }
    let mut log = conn
        .prepare_cached(
            "SELECT op FROM reports_ops WHERE report_id = ?1 AND revision <= ?2 ORDER BY revision",
        )
        .map_err(failed())?;
    let log = log
        .query_map([report_id, revision], stored_op)
        .map_err(failed())?;
    for op in log {
        lines.follow(op.map_err(failed())?).map_err(broken)?;
    }
    Ok(lines)
}

/// Drops the oldest entries of the log of the report `report_id`, which takes up `bytes`, until
/// it takes up `keep` at most, and stores what the report showed there as its history's start.
/// Answers the revision of the last one dropped and what is left.
pub fn drop_oldest(
    conn: &Connection,
    report_id: i64,
    mut bytes: i64,
    keep: i64,
) -> Result<(i64, i64), DatabaseError> {
    let failed = || logged("shortening", "reports_ops", DatabaseError::UpdatingFailure);
    let mut start = 0;
    let mut sizes = conn
        .prepare_cached(
            "SELECT revision, octet_length(op) FROM reports_ops WHERE report_id = ?1 \
             ORDER BY revision",
        )
        .map_err(failed())?;
    let mut sizes = sizes
        .query_map([report_id], |row| Ok((row.get(0)?, row.get::<_, i64>(1)?)))
        .map_err(failed())?;
    while bytes > keep {
        let Some(entry) = sizes.next() else { break };
        let (revision, op) = entry.map_err(failed())?;
        start = revision;
        bytes -= op + ENTRY_BYTES;
    }
    let lines = lines_at(conn, report_id, start)?.shown();
    store_history_start(conn, report_id, &lines)?;
    conn.execute(
        "DELETE FROM reports_ops WHERE report_id = ?1 AND revision <= ?2",
        [report_id, start],
    )
    .map_err(failed())?;
    Ok((start, bytes))
}

/// Makes `lines` what the history of the report `report_id` starts with.
pub fn store_history_start(
    conn: &Connection,
    report_id: i64,
    lines: &[LineEntry],
) -> Result<(), DatabaseError> {
    let failed = || {
        logged(
            "writing",
            "reports_history_start",
            DatabaseError::UpdatingFailure,
        )
    };
    conn.execute(
        "DELETE FROM reports_history_start WHERE report_id = ?1",
        [report_id],
    )
    .map_err(failed())?;
    let mut insert = conn
        .prepare_cached(
            "INSERT INTO reports_history_start (report_id, position, line_id, text) \
             VALUES (?1, ?2, ?3, ?4)",
        )
        .map_err(failed())?;
    for (position, line) in lines.iter().enumerate() {
        insert
            .execute(params![report_id, position as i64, line.id, line.text])
            .map_err(failed())?;
    }
    Ok(())
}

/// Whether the history of the report `report_id` starts with lines rather than with nothing.
pub fn has_history_start(conn: &Connection, report_id: i64) -> Result<bool, DatabaseError> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM reports_history_start WHERE report_id = ?1)",
        [report_id],
        |row| row.get(0),
    )
    .map_err(logged(
        "reading",
        "reports_history_start",
        DatabaseError::QueryFailure,
    ))
}

/// The lines the file of the report `report_id` holds, where no revision says them.
pub fn file_lines(
    conn: &Connection,
    report_id: i64,
) -> Result<Option<Vec<LineEntry>>, DatabaseError> {
    let failed = || logged("reading", "reports_file_lines", DatabaseError::QueryFailure);
    let mut lines: Vec<LineEntry> = conn
        .prepare_cached(
            "SELECT line_id, text FROM reports_file_lines WHERE report_id = ?1 ORDER BY position",
        )
        .map_err(failed())?
        .query_map([report_id], |row| {
            Ok(LineEntry {
                id: row.get("line_id")?,
                text: row.get("text")?,
            })
        })
        .and_then(Iterator::collect)
        .map_err(failed())?;
    if lines.is_empty() {
        return Ok(None);
    }
    lines.remove(0);
    Ok(Some(lines))
}

/// Stores what the file of the report `report_id` holds.
pub fn store_file_lines(
    conn: &Connection,
    report_id: i64,
    lines: &[LineEntry],
) -> Result<(), DatabaseError> {
    let failed = || {
        logged(
            "writing",
            "reports_file_lines",
            DatabaseError::UpdatingFailure,
        )
    };
    delete_file_lines(conn, report_id)?;
    let mut insert = conn
        .prepare_cached(
            "INSERT INTO reports_file_lines (report_id, position, line_id, text) \
             VALUES (?1, ?2, ?3, ?4)",
        )
        .map_err(failed())?;
    // A row before the first line, or an emptied file would look like one never stored.
    insert
        .execute(params![report_id, 0, "", ""])
        .map_err(failed())?;
    for (position, line) in (1i64..).zip(lines) {
        insert
            .execute(params![report_id, position, line.id, line.text])
            .map_err(failed())?;
    }
    Ok(())
}

pub fn delete_file_lines(conn: &Connection, report_id: i64) -> Result<(), DatabaseError> {
    conn.execute(
        "DELETE FROM reports_file_lines WHERE report_id = ?1",
        [report_id],
    )
    .map(drop)
    .map_err(logged(
        "deleting from",
        "reports_file_lines",
        DatabaseError::UpdatingFailure,
    ))
}

/// The start of the id an edit taken from a file gets in the log: no device's id holds a colon.
pub const FROM_FILE: &str = "file:";

/// The revisions after `after` of the report `report_id` that came from its file.
pub fn from_file_after(
    conn: &Connection,
    report_id: i64,
    after: i64,
) -> Result<Vec<i64>, DatabaseError> {
    let failed = || logged("reading", "reports_ops", DatabaseError::QueryFailure);
    conn.prepare_cached(
        "SELECT revision FROM reports_ops \
         WHERE report_id = ?1 AND revision > ?2 AND substr(op_id, 1, 5) = ?3",
    )
    .map_err(failed())?
    .query_map(params![report_id, after, FROM_FILE], |row| row.get(0))
    .and_then(Iterator::collect)
    .map_err(failed())
}

/// The reports whose files lack edits or aren't there yet, but those whose library has no folder.
pub fn waiting_for_files(conn: &Connection) -> Result<Vec<i64>, DatabaseError> {
    let failed = || logged("reading", "reports_documents", DatabaseError::QueryFailure);
    conn.prepare_cached(
        "SELECT id FROM reports_documents AS report \
         WHERE (directory_id IS NOT NULL AND (revision <> file_revision OR fingerprint IS NULL)) \
             OR (directory_id IS NULL AND EXISTS ( \
                 SELECT 1 FROM directories WHERE library_id = report.library_id)) \
         ORDER BY id",
    )
    .map_err(failed())?
    .query_map([], |row| row.get(0))
    .and_then(Iterator::collect)
    .map_err(failed())
}

/// Whether a report's file was once in the directory `directory_id`.
pub fn has_files(conn: &Connection, directory_id: i64) -> Result<bool, DatabaseError> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM reports_documents \
         WHERE directory_id = ?1 AND fingerprint IS NOT NULL)",
        [directory_id],
        |row| row.get(0),
    )
    .map_err(logged(
        "reading",
        "reports_documents",
        DatabaseError::QueryFailure,
    ))
}

/// Deletes the rows of the lines `ids` of the report `report_id`.
pub fn delete_lines(
    conn: &Connection,
    report_id: i64,
    ids: &[String],
) -> Result<(), DatabaseError> {
    let failed = || {
        logged(
            "deleting from",
            "reports_lines",
            DatabaseError::UpdatingFailure,
        )
    };
    let mut delete = conn
        .prepare_cached("DELETE FROM reports_lines WHERE report_id = ?1 AND line_id = ?2")
        .map_err(failed())?;
    for id in ids {
        delete.execute(params![report_id, id]).map_err(failed())?;
    }
    Ok(())
}

/// The history of the report `report_id`: edits less than `gap` seconds apart are one version,
/// but none runs on into the next hour, so a long day of writing has more than one.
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
         ) WHERE next IS NULL OR next - created_at >= ?2 \
             OR next / 3600 <> created_at / 3600 ORDER BY revision DESC LIMIT ?3",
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
