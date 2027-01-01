//! What an admin set of conversions, and what a file is called where they are listed.

use rusqlite::{Connection, OptionalExtension};

use super::db_video::{change, rows};
use crate::data_models::conversion_model::ConversionSettings;
use bookserver_core::{database_related_scripts::db::logged, error_types::DatabaseError};

const SETTINGS: &str = "video_conversion_settings";

/// What an admin set; `None` until one did.
pub fn settings(conn: &Connection) -> Result<Option<ConversionSettings>, DatabaseError> {
    conn.query_row(
        "SELECT pictures, at_once FROM video_conversion_settings",
        [],
        |row| {
            Ok(ConversionSettings {
                pictures: row.get("pictures")?,
                at_once: row.get("at_once")?,
            })
        },
    )
    .optional()
    .map_err(logged("reading", SETTINGS, DatabaseError::QueryFailure))
}

pub fn set_settings(conn: &Connection, settings: ConversionSettings) -> Result<(), DatabaseError> {
    change(
        conn,
        SETTINGS,
        "INSERT INTO video_conversion_settings (id, pictures, at_once) VALUES (1, ?1, ?2) \
         ON CONFLICT (id) DO UPDATE SET pictures = excluded.pictures, at_once = excluded.at_once",
        (settings.pictures, settings.at_once),
    )?;
    Ok(())
}

/// What a file plays: a movie, or the first of its episodes.
#[derive(Debug, Clone, PartialEq)]
pub struct Played {
    /// The movie's or the show's.
    pub title: String,
    pub season_number: Option<i64>,
    pub episode_number: Option<i64>,
}

/// What the file `file_id` plays; `None` once it is gone.
pub fn played_by(conn: &Connection, file_id: i64) -> Result<Option<Played>, DatabaseError> {
    let found = rows(
        conn,
        "video_files",
        "SELECT COALESCE(of_movie.title, movies.title) AS title, NULL AS season, NULL AS episode, \
                0 AS position \
         FROM video_files AS files JOIN video_movies AS movies ON movies.id = files.movie_id \
         LEFT JOIN video_metadata AS of_movie ON of_movie.movie_id = movies.id \
         WHERE files.id = ?1 \
         UNION ALL \
         SELECT COALESCE(of_show.title, shows.title), seasons.number, episodes.number, \
                links.position \
         FROM video_file_episodes AS links \
         JOIN video_episodes AS episodes ON episodes.id = links.episode_id \
         JOIN video_seasons AS seasons ON seasons.id = episodes.season_id \
         JOIN video_shows AS shows ON shows.id = seasons.show_id \
         LEFT JOIN video_metadata AS of_show ON of_show.show_id = shows.id \
         WHERE links.file_id = ?1 ORDER BY position LIMIT 1",
        [file_id],
        |row| {
            Ok(Played {
                title: row.get("title")?,
                season_number: row.get("season")?,
                episode_number: row.get("episode")?,
            })
        },
    )?;
    Ok(found.into_iter().next())
}
