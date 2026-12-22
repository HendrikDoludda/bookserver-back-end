//! Which of music's rows a user may see: those of a directory whose library they see, and, for a
//! user who sees everything, those of a directory without one too.

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension};

use super::db_music::rows;
use bookserver_core::{
    database_related_scripts::{db::logged, db_library_access::sees_everything},
    error_types::DatabaseError,
};

/// The directories the user whose id is the statement's parameter `user` sees, as a subquery.
pub(crate) fn directories_seen_by(user: &str) -> String {
    format!(
        "(SELECT id FROM directories \
         WHERE EXISTS (SELECT 1 FROM unrestricted_users WHERE user_id = {user}) \
         OR library_id IN (SELECT library_id FROM visible_libraries WHERE user_id = {user}))"
    )
}

/// The directories whose music the user sees.
pub fn visible_directories(conn: &Connection, user_id: i64) -> Result<HashSet<i64>, DatabaseError> {
    let statement = format!(
        "SELECT id FROM directories WHERE id IN {}",
        directories_seen_by("?1")
    );
    let found = rows(conn, &statement, [user_id], |row| row.get(0))?;
    Ok(found.into_iter().collect())
}

/// Whether the user may see the album. An unknown id passes for a user who sees everything, for
/// each route to answer as it does.
pub fn sees_album(conn: &Connection, user_id: i64, album_id: i64) -> Result<bool, DatabaseError> {
    sees(
        conn,
        user_id,
        "SELECT directory_id FROM music_albums WHERE id = ?1",
        album_id,
    )
}

/// Whether the user may see the track, an unknown one as [`sees_album`] says.
pub fn sees_track(conn: &Connection, user_id: i64, track_id: i64) -> Result<bool, DatabaseError> {
    sees(
        conn,
        user_id,
        "SELECT directory_id FROM music_tracks WHERE id = ?1",
        track_id,
    )
}

fn sees(
    conn: &Connection,
    user_id: i64,
    directory_of: &str,
    id: i64,
) -> Result<bool, DatabaseError> {
    if sees_everything(conn, user_id)? {
        return Ok(true);
    }
    let directory: Option<i64> = conn
        .query_row(directory_of, [id], |row| row.get(0))
        .optional()
        .map_err(logged(
            "reading",
            "music's directories",
            DatabaseError::QueryFailure,
        ))?;
    Ok(match directory {
        Some(directory) => visible_directories(conn, user_id)?.contains(&directory),
        None => false,
    })
}
