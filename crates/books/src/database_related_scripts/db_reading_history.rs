//! The `finished_books` and `reading_sessions` tables: when each user read what. Beside
//! `reading_progress`, which keeps only each book's latest place.

use rusqlite::{params, Connection, OptionalExtension};

use crate::book_models::BookFormat;
use bookserver_core::{
    database_related_scripts::db::logged, error_types::DatabaseError, time_spent::TimeSpent,
};

/// A moment and the device's offset from UTC, in minutes, then.
pub type Moment = (i64, i64);

/// Whether a time was spent reading a book or listening to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    Reading,
    Listening,
}

impl SessionKind {
    fn as_str(self) -> &'static str {
        match self {
            SessionKind::Reading => "reading",
            SessionKind::Listening => "listening",
        }
    }
}

/// Keeps that the user finished the book at `finished_at`; one kept already stays one.
pub fn add_finish(
    conn: &Connection,
    user_id: i64,
    book_id: i64,
    (finished_at, utc_offset): Moment,
) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO finished_books (user_id, book_id, finished_at, utc_offset) \
         VALUES (?1, ?2, ?3, ?4) ON CONFLICT (user_id, book_id, finished_at) DO NOTHING",
        params![user_id, book_id, finished_at, utc_offset],
    )
    .map_err(logged(
        "inserting into",
        "finished_books",
        DatabaseError::InsertionFailure,
    ))?;
    Ok(())
}

/// Whether a finish of the book by the user is kept from `moment` or later.
pub fn finished_since(
    conn: &Connection,
    user_id: i64,
    book_id: i64,
    moment: i64,
) -> Result<bool, DatabaseError> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM finished_books \
         WHERE user_id = ?1 AND book_id = ?2 AND finished_at >= ?3)",
        [user_id, book_id, moment],
        |row| row.get(0),
    )
    .map_err(logged(
        "reading",
        "finished_books",
        DatabaseError::QueryFailure,
    ))
}

/// Keeps a session of the user with the book, unless one of the same `app_id` is kept: listening
/// for an audio book, else reading. A book that no longer exists leaves the time without one.
pub fn add_session(
    conn: &Connection,
    user_id: i64,
    book_id: i64,
    app_id: &str,
    time: TimeSpent,
) -> Result<(), DatabaseError> {
    let format: Option<String> = conn
        .prepare_cached("SELECT format FROM books WHERE id = ?1")
        .and_then(|mut statement| statement.query_row([book_id], |row| row.get(0)).optional())
        .map_err(logged("reading", "books", DatabaseError::QueryFailure))?;
    let kind = match &format {
        Some(format) if BookFormat::from_str(format).is_audio() => SessionKind::Listening,
        _ => SessionKind::Reading,
    };
    conn.prepare_cached(
        "INSERT INTO reading_sessions \
         (user_id, app_id, book_id, kind, started_at, seconds, utc_offset) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT (user_id, app_id) DO NOTHING",
    )
    .and_then(|mut statement| {
        statement.execute(params![
            user_id,
            app_id,
            format.is_some().then_some(book_id),
            kind.as_str(),
            time.started_at,
            time.seconds,
            time.utc_offset
        ])
    })
    .map_err(logged(
        "inserting into",
        "reading_sessions",
        DatabaseError::InsertionFailure,
    ))?;
    Ok(())
}

/// Every session of the user of this kind.
pub fn sessions(
    conn: &Connection,
    user_id: i64,
    kind: SessionKind,
) -> Result<Vec<TimeSpent>, DatabaseError> {
    conn.prepare(
        "SELECT started_at, seconds, utc_offset FROM reading_sessions \
         WHERE user_id = ?1 AND kind = ?2",
    )
    .and_then(|mut statement| {
        statement
            .query_map(params![user_id, kind.as_str()], |row| {
                Ok(TimeSpent {
                    started_at: row.get("started_at")?,
                    seconds: row.get("seconds")?,
                    utc_offset: row.get("utc_offset")?,
                })
            })?
            .collect()
    })
    .map_err(logged(
        "reading",
        "reading_sessions",
        DatabaseError::QueryFailure,
    ))
}

/// Every time the user finished a book.
pub fn finishes(conn: &Connection, user_id: i64) -> Result<Vec<Moment>, DatabaseError> {
    moments(
        conn,
        user_id,
        "SELECT finished_at, utc_offset FROM finished_books WHERE user_id = ?1",
    )
}

/// The last finish in each series whose every book the user has finished in their read state.
pub fn series_completions(conn: &Connection, user_id: i64) -> Result<Vec<Moment>, DatabaseError> {
    // Beside MAX, SQLite takes the other columns from the row that holds it.
    moments(
        conn,
        user_id,
        "SELECT MAX(finished_at), utc_offset FROM finished_books \
         JOIN books ON books.id = finished_books.book_id \
         WHERE finished_books.user_id = ?1 AND books.series IS NOT NULL \
         AND NOT EXISTS (SELECT 1 FROM books AS sibling \
         LEFT JOIN reading_progress ON reading_progress.book_id = sibling.id \
         AND reading_progress.user_id = ?1 \
         WHERE sibling.series = books.series AND COALESCE(reading_progress.finished, 0) = 0) \
         GROUP BY books.series",
    )
}

fn moments(conn: &Connection, user_id: i64, query: &str) -> Result<Vec<Moment>, DatabaseError> {
    conn.prepare(query)
        .and_then(|mut statement| {
            statement
                .query_map([user_id], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect()
        })
        .map_err(logged(
            "reading",
            "finished_books",
            DatabaseError::QueryFailure,
        ))
}
