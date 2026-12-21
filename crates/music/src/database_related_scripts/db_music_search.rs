//! Music's search: the ids whose words in the FTS5 index match an expression, best first. `MATCH`
//! is SQL the generic operations can't express.

use rusqlite::{params, Connection};

use super::db_music::{rows, MAIN_ARTISTS};
use bookserver_core::error_types::DatabaseError;

/// At most `limit` artists whose name matches `expression`, an FTS5 expression, best first: only
/// the main artists of an album.
pub fn artist_hits(
    conn: &Connection,
    expression: &str,
    limit: usize,
) -> Result<Vec<i64>, DatabaseError> {
    let statement = format!(
        "{MAIN_ARTISTS}SELECT found.id FROM ( \
         SELECT rowid AS id, rank FROM music_artists_fts WHERE music_artists_fts MATCH ?1 \
         ) AS found \
         WHERE found.id IN (SELECT artist_id FROM main_artists) \
         ORDER BY found.rank, found.id LIMIT ?2"
    );
    hits(conn, &statement, expression, limit)
}

/// At most `limit` albums whose title matches `expression`, best first.
pub fn album_hits(
    conn: &Connection,
    expression: &str,
    limit: usize,
) -> Result<Vec<i64>, DatabaseError> {
    hits(
        conn,
        "SELECT rowid FROM music_albums_fts WHERE music_albums_fts MATCH ?1 \
         ORDER BY rank, rowid LIMIT ?2",
        expression,
        limit,
    )
}

/// At most `limit` tracks whose title and artists' names match `expression`, best first.
pub fn track_hits(
    conn: &Connection,
    expression: &str,
    limit: usize,
) -> Result<Vec<i64>, DatabaseError> {
    hits(
        conn,
        "SELECT rowid FROM music_tracks_fts WHERE music_tracks_fts MATCH ?1 \
         ORDER BY rank, rowid LIMIT ?2",
        expression,
        limit,
    )
}

fn hits(
    conn: &Connection,
    statement: &str,
    expression: &str,
    limit: usize,
) -> Result<Vec<i64>, DatabaseError> {
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    rows(conn, statement, params![expression, limit], |row| {
        row.get(0)
    })
}
