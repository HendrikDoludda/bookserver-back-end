//! Which of video's rows a user may see: those of a directory whose library they see, and, for a
//! user who sees everything, those of a directory without one too.

use rusqlite::{params, Connection};

use crate::video_models::{Episode, Movie, Season, Show, Track, VideoFile};
use bookserver_core::{
    database_related_scripts::{db::logged, db_library_access::directories_seen_by},
    error_types::DatabaseError,
};

/// A row of video's that lies in a directory.
pub trait InDirectory {
    /// The `directory_id` of the one `?1`.
    const DIRECTORY: &'static str;
}

impl InDirectory for Movie {
    const DIRECTORY: &'static str = "SELECT directory_id FROM video_movies WHERE id = ?1";
}

impl InDirectory for Show {
    const DIRECTORY: &'static str = "SELECT directory_id FROM video_shows WHERE id = ?1";
}

impl InDirectory for Season {
    const DIRECTORY: &'static str = "SELECT shows.directory_id FROM video_seasons AS seasons \
        JOIN video_shows AS shows ON shows.id = seasons.show_id WHERE seasons.id = ?1";
}

impl InDirectory for Episode {
    const DIRECTORY: &'static str = "SELECT shows.directory_id FROM video_episodes AS episodes \
        JOIN video_seasons AS seasons ON seasons.id = episodes.season_id \
        JOIN video_shows AS shows ON shows.id = seasons.show_id WHERE episodes.id = ?1";
}

impl InDirectory for VideoFile {
    const DIRECTORY: &'static str = "SELECT directory_id FROM video_files WHERE id = ?1";
}

impl InDirectory for Track {
    const DIRECTORY: &'static str = "SELECT files.directory_id FROM video_tracks AS tracks \
        JOIN video_files AS files ON files.id = tracks.file_id WHERE tracks.id = ?1";
}

/// Whether the user may see a movie or a show the person `person_id` is credited in.
pub fn sees_person(conn: &Connection, user_id: i64, person_id: i64) -> Result<bool, DatabaseError> {
    let query = format!(
        "SELECT EXISTS (SELECT 1 FROM video_credits AS credits \
         JOIN video_metadata AS known ON known.id = credits.metadata_id \
         LEFT JOIN video_movies AS movies ON movies.id = known.movie_id \
         LEFT JOIN video_shows AS shows ON shows.id = known.show_id \
         WHERE credits.person_id = ?1 \
         AND COALESCE(movies.directory_id, shows.directory_id) IN {})",
        directories_seen_by("?2")
    );
    conn.query_row(&query, params![person_id, user_id], |row| row.get(0))
        .map_err(logged(
            "reading",
            "video_credits",
            DatabaseError::QueryFailure,
        ))
}

/// Whether the one of `T` with the id `id` exists and the user may see it.
pub fn sees<T: InDirectory>(
    conn: &Connection,
    user_id: i64,
    id: i64,
) -> Result<bool, DatabaseError> {
    let query = format!(
        "SELECT EXISTS (SELECT 1 FROM directories WHERE id = ({}) AND id IN {})",
        T::DIRECTORY,
        directories_seen_by("?2")
    );
    conn.query_row(&query, params![id, user_id], |row| row.get(0))
        .map_err(logged(
            "reading",
            "video's directories",
            DatabaseError::QueryFailure,
        ))
}
