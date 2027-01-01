//! The `video_progress` table: each user's place in each movie and episode. A row's key is its user
//! with its movie or its episode, so it gets these dedicated functions instead of the generic
//! traits.

use rusqlite::{params, Connection, OptionalExtension};

use super::db_video::{change, rows};
use crate::data_models::progress_model::{EpisodeGroup, Progress, Watchable};
use bookserver_core::{
    database_related_scripts::{db::logged, db_library_access::directories_seen_by},
    error_types::DatabaseError,
};

const TABLE: &str = "video_progress";

/// When a place or a mark was reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reached {
    /// Just now, which this is.
    Now(i64),
    /// Earlier, while the server was out of reach: stored only while nothing reached later is.
    Earlier(i64),
}

impl Reached {
    fn stamp(self) -> i64 {
        match self {
            Reached::Now(at) | Reached::Earlier(at) => at,
        }
    }

    fn unless_later(self) -> bool {
        matches!(self, Reached::Earlier(_))
    }
}

impl Watchable {
    fn column(self) -> &'static str {
        match self {
            Watchable::Movie(_) => "movie_id",
            Watchable::Episode(_) => "episode_id",
        }
    }

    fn id(self) -> i64 {
        match self {
            Watchable::Movie(id) | Watchable::Episode(id) => id,
        }
    }
}

pub fn find(
    conn: &Connection,
    user_id: i64,
    item: Watchable,
) -> Result<Option<Progress>, DatabaseError> {
    let query = format!(
        "SELECT position_ms, watched FROM video_progress WHERE user_id = ?1 AND {} = ?2",
        item.column()
    );
    conn.query_row(&query, [user_id, item.id()], |row| {
        Ok(Progress {
            position_ms: row.get(0)?,
            watched: row.get(1)?,
        })
    })
    .optional()
    .map_err(logged("reading", TABLE, DatabaseError::QueryFailure))
}

/// Stores the user's place in `item`, which stays watched if it was.
pub fn save_place(
    conn: &Connection,
    user_id: i64,
    item: Watchable,
    position_ms: i64,
    reached: Reached,
) -> Result<(), DatabaseError> {
    upsert(conn, user_id, item, Some(position_ms), None, reached)
}

/// Marks `item` watched or not, either way without a place.
pub fn mark(
    conn: &Connection,
    user_id: i64,
    item: Watchable,
    watched: bool,
    reached: Reached,
) -> Result<(), DatabaseError> {
    upsert(conn, user_id, item, None, Some(watched), reached)
}

// One statement, so a place saved from another device between a read and a write can't be
// overwritten by an older one.
fn upsert(
    conn: &Connection,
    user_id: i64,
    item: Watchable,
    position_ms: Option<i64>,
    watched: Option<bool>,
    reached: Reached,
) -> Result<(), DatabaseError> {
    let column = item.column();
    let query = format!(
        "INSERT INTO video_progress (user_id, {column}, position_ms, watched, last_watched_at) \
         VALUES (?1, ?2, ?3, COALESCE(?4, 0), ?5) \
         ON CONFLICT (user_id, {column}) DO UPDATE SET \
         position_ms = excluded.position_ms, \
         watched = COALESCE(?4, watched), \
         last_watched_at = excluded.last_watched_at \
         WHERE NOT ?6 OR video_progress.last_watched_at <= excluded.last_watched_at"
    );
    let values = params![
        user_id,
        item.id(),
        position_ms,
        watched,
        reached.stamp(),
        reached.unless_later()
    ];
    change(conn, TABLE, &query, values)?;
    Ok(())
}

/// Takes away the user's place in `item`, if they have one.
pub fn clear_place(
    conn: &Connection,
    user_id: i64,
    item: Watchable,
    reached: Reached,
) -> Result<(), DatabaseError> {
    let query = format!(
        "UPDATE video_progress SET position_ms = NULL, last_watched_at = ?3 \
         WHERE user_id = ?1 AND {} = ?2 AND position_ms IS NOT NULL \
         AND (NOT ?4 OR last_watched_at <= ?3)",
        item.column()
    );
    let values = params![user_id, item.id(), reached.stamp(), reached.unless_later()];
    change(conn, TABLE, &query, values)?;
    Ok(())
}

/// Marks every episode of `group` watched or not, each without a place.
pub fn mark_group(
    conn: &Connection,
    user_id: i64,
    group: EpisodeGroup,
    watched: bool,
    now: i64,
) -> Result<(), DatabaseError> {
    let (column, id) = match group {
        EpisodeGroup::Show(id) => ("seasons.show_id", id),
        EpisodeGroup::Season(id) => ("seasons.id", id),
    };
    let query = format!(
        "INSERT INTO video_progress (user_id, episode_id, watched, last_watched_at) \
         SELECT ?1, episodes.id, ?3, ?4 FROM video_episodes AS episodes \
         JOIN video_seasons AS seasons ON seasons.id = episodes.season_id \
         WHERE {column} = ?2 \
         ON CONFLICT (user_id, episode_id) DO UPDATE SET \
         position_ms = NULL, watched = excluded.watched, \
         last_watched_at = excluded.last_watched_at"
    );
    change(conn, TABLE, &query, params![user_id, id, watched, now])?;
    Ok(())
}

/// An episode as the choice of the next one weighs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EpisodeState {
    pub id: i64,
    pub season_number: i64,
    pub has_place: bool,
    pub watched: bool,
    /// 0 for one never played.
    pub last_watched_at: i64,
}

/// The show's episodes in order, each with what the user did with it.
pub fn episode_states(
    conn: &Connection,
    user_id: i64,
    show_id: i64,
) -> Result<Vec<EpisodeState>, DatabaseError> {
    let query = format!(
        "SELECT episodes.id, seasons.number, progress.position_ms IS NOT NULL, \
         COALESCE(progress.watched, 0), COALESCE(progress.last_watched_at, 0) \
         FROM video_episodes AS episodes \
         JOIN video_seasons AS seasons ON seasons.id = episodes.season_id \
         LEFT JOIN video_progress AS progress \
         ON progress.episode_id = episodes.id AND progress.user_id = ?1 \
         WHERE seasons.show_id = ?2 ORDER BY {}",
        super::db_browse::EPISODE_ORDER
    );
    rows(conn, TABLE, &query, [user_id, show_id], |row| {
        Ok(EpisodeState {
            id: row.get(0)?,
            season_number: row.get(1)?,
            has_place: row.get(2)?,
            watched: row.get(3)?,
            last_watched_at: row.get(4)?,
        })
    })
}

/// The movies the user has a place in, of those they may see, the latest first, at most `limit`,
/// each with when they watched it.
pub fn movies_begun(
    conn: &Connection,
    user_id: i64,
    limit: usize,
) -> Result<Vec<(i64, i64)>, DatabaseError> {
    let query = format!(
        "SELECT movies.id, progress.last_watched_at FROM video_progress AS progress \
         JOIN video_movies AS movies ON movies.id = progress.movie_id \
         WHERE progress.user_id = ?1 AND progress.position_ms IS NOT NULL \
         AND movies.directory_id IN {} \
         ORDER BY progress.last_watched_at DESC, movies.id LIMIT ?2",
        directories_seen_by("?1")
    );
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    rows(conn, TABLE, &query, [user_id, limit], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })
}

/// The shows the user watched an episode of or has a place in, of those they may see, the latest
/// first, each with when that was.
pub fn shows_begun(conn: &Connection, user_id: i64) -> Result<Vec<(i64, i64)>, DatabaseError> {
    let query = format!(
        "SELECT shows.id, MAX(progress.last_watched_at) AS latest \
         FROM video_progress AS progress \
         JOIN video_episodes AS episodes ON episodes.id = progress.episode_id \
         JOIN video_seasons AS seasons ON seasons.id = episodes.season_id \
         JOIN video_shows AS shows ON shows.id = seasons.show_id \
         WHERE progress.user_id = ?1 AND (progress.watched OR progress.position_ms IS NOT NULL) \
         AND shows.directory_id IN {} \
         GROUP BY shows.id ORDER BY latest DESC, shows.id",
        directories_seen_by("?1")
    );
    rows(conn, TABLE, &query, [user_id], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use crate::test_support::{
        episode, library_with_directory, movie, season, show, video_connection,
    };
    use bookserver_core::test_support::{insert_user, migrated_connection};

    /// What storing `values` — the movie, the episode, the place and the mark of user 1 — answers.
    fn store(conn: &Connection, values: &str) -> rusqlite::Result<usize> {
        conn.execute(
            &format!(
                "INSERT INTO video_progress \
                 (user_id, movie_id, episode_id, position_ms, watched, last_watched_at) \
                 VALUES (1, {values}, 5)"
            ),
            [],
        )
    }

    #[test]
    fn a_row_belongs_to_one_movie_or_one_episode_and_goes_with_it_or_its_user() {
        let conn = video_connection();
        insert_user(&conn, "alice");
        let (_, directory) = library_with_directory(&conn, "Films", "movies", "/f");
        let heat = movie(&conn, directory, "Heat", None);
        let archer = show(&conn, directory, "Archer", None);
        let pilot = episode(&conn, season(&conn, archer, 1), 1, None);
        for refused in [
            "NULL, NULL, 70000, 0".to_string(),
            format!("{heat}, {pilot}, 70000, 0"),
            format!("{heat}, NULL, 0, 0"),
            format!("{heat}, NULL, 70000, 2"),
            "99, NULL, 70000, 0".to_string(),
        ] {
            assert!(store(&conn, &refused).is_err(), "{refused}");
        }
        let count = |conn: &Connection| -> i64 {
            conn.query_row("SELECT COUNT(*) FROM video_progress", [], |row| row.get(0))
                .unwrap()
        };
        let both = [
            format!("{heat}, NULL, 70000, 0"),
            format!("NULL, {pilot}, NULL, 1"),
        ];
        for row in &both {
            store(&conn, row).unwrap();
            assert!(store(&conn, row).is_err(), "{row} twice");
        }

        conn.execute("DELETE FROM video_shows", []).unwrap();
        assert_eq!(count(&conn), 1);
        conn.execute("DELETE FROM users", []).unwrap();
        assert_eq!(count(&conn), 0);
    }

    #[test]
    fn titles_stored_before_the_search_index_are_found_in_it() {
        let conn = migrated_connection();
        conn.execute_batch(include_str!("../../migrations/0001_library.sql"))
            .unwrap();
        let (_, directory) = library_with_directory(&conn, "Films", "movies", "/f");
        movie(&conn, directory, "Heat", None);
        let archer = show(&conn, directory, "Archer", None);
        let first = season(&conn, archer, 1);
        episode(&conn, first, 1, Some("Mole Hunt"));
        episode(&conn, first, 2, None);

        conn.execute_batch(include_str!("../../migrations/0002_progress.sql"))
            .unwrap();

        for (index, word) in [
            ("video_movies_fts", "heat"),
            ("video_shows_fts", "archer"),
            ("video_episodes_fts", "mole"),
        ] {
            let found: i64 = conn
                .query_row(
                    &format!("SELECT rowid FROM {index} WHERE {index} MATCH ?1"),
                    [word],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(found, 1, "{index}");
        }
    }
}
