//! Video's search: the ids, of what the user `user_id` may see, whose title's words in the FTS5
//! index match an expression, best first, at most `limit`.

use rusqlite::{params, Connection};

use super::db_video::rows;
use crate::video_models::{Episode, Movie, Show};
use bookserver_core::{
    database_related_scripts::{db_library_access::directories_seen_by, table::Table},
    error_types::DatabaseError,
};

/// What a search finds by its title.
pub trait Searched: Table {
    const INDEX: &'static str;
    /// The `id` and `directory_id` of each.
    const PLACES: &'static str;
}

impl Searched for Movie {
    const INDEX: &'static str = "video_movies_fts";
    const PLACES: &'static str = "SELECT id, directory_id FROM video_movies";
}

impl Searched for Show {
    const INDEX: &'static str = "video_shows_fts";
    const PLACES: &'static str = "SELECT id, directory_id FROM video_shows";
}

impl Searched for Episode {
    const INDEX: &'static str = "video_episodes_fts";
    const PLACES: &'static str = "SELECT episodes.id, shows.directory_id \
        FROM video_episodes AS episodes \
        JOIN video_seasons AS seasons ON seasons.id = episodes.season_id \
        JOIN video_shows AS shows ON shows.id = seasons.show_id";
}

pub fn hits<T: Searched>(
    conn: &Connection,
    user_id: i64,
    expression: &str,
    limit: usize,
) -> Result<Vec<i64>, DatabaseError> {
    let index = T::INDEX;
    let query = format!(
        "SELECT rowid FROM {index} WHERE {index} MATCH ?1 \
         AND rowid IN (SELECT id FROM ({}) WHERE directory_id IN {}) \
         ORDER BY rank, rowid LIMIT ?2",
        T::PLACES,
        directories_seen_by("?3")
    );
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    rows(
        conn,
        T::TABLE,
        &query,
        params![expression, limit, user_id],
        |row| row.get(0),
    )
}
