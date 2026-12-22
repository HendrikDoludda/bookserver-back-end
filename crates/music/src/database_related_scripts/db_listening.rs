//! The `music_listening_sessions` table: the time each user listened to music.

use rusqlite::{params, Connection};

use super::db_music::rows;
use bookserver_core::{
    database_related_scripts::db::logged, error_types::DatabaseError, time_spent::TimeSpent,
};

/// Keeps a session of the user with the track, unless one of the same `app_id` is kept. A track
/// that no longer exists leaves the time without one.
pub fn add_session(
    conn: &Connection,
    user_id: i64,
    track_id: i64,
    app_id: &str,
    time: TimeSpent,
) -> Result<(), DatabaseError> {
    conn.prepare_cached(
        "INSERT INTO music_listening_sessions \
         (user_id, app_id, track_id, started_at, seconds, utc_offset) \
         VALUES (?1, ?2, (SELECT id FROM music_tracks WHERE id = ?3), ?4, ?5, ?6) \
         ON CONFLICT (user_id, app_id) DO NOTHING",
    )
    .and_then(|mut statement| {
        statement.execute(params![
            user_id,
            app_id,
            track_id,
            time.started_at,
            time.seconds,
            time.utc_offset
        ])
    })
    .map_err(logged(
        "inserting into",
        "music_listening_sessions",
        DatabaseError::InsertionFailure,
    ))?;
    Ok(())
}

/// Every session of the user.
pub fn sessions(conn: &Connection, user_id: i64) -> Result<Vec<TimeSpent>, DatabaseError> {
    rows(
        conn,
        "SELECT started_at, seconds, utc_offset FROM music_listening_sessions WHERE user_id = ?1",
        [user_id],
        |row| {
            Ok(TimeSpent {
                started_at: row.get("started_at")?,
                seconds: row.get("seconds")?,
                utc_offset: row.get("utc_offset")?,
            })
        },
    )
}
