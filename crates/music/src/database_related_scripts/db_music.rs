//! Music's queries the generic operations can't express: a track's artists in order, and the
//! albums and artists nothing names any more.

use std::collections::BTreeSet;

use rusqlite::{params, Connection, OptionalExtension};

use bookserver_core::{database_related_scripts::db::logged, error_types::DatabaseError};

/// The artists of the track `track_id`, in their order.
pub fn track_artists(conn: &Connection, track_id: i64) -> Result<Vec<i64>, DatabaseError> {
    let mut statement = conn
        .prepare("SELECT artist_id FROM music_track_artists WHERE track_id = ?1 ORDER BY position")
        .map_err(logged(
            "reading",
            "music_track_artists",
            DatabaseError::TaskPreparationFailure,
        ))?;
    let artists = statement
        .query_map([track_id], |row| row.get(0))
        .and_then(|rows| rows.collect())
        .map_err(logged(
            "reading",
            "music_track_artists",
            DatabaseError::QueryFailure,
        ))?;
    Ok(artists)
}

/// Makes `artist_ids`, in this order, the artists of the track `track_id`; each id once.
pub fn set_track_artists(
    conn: &Connection,
    track_id: i64,
    artist_ids: &[i64],
) -> Result<(), DatabaseError> {
    conn.execute(
        "DELETE FROM music_track_artists WHERE track_id = ?1",
        [track_id],
    )
    .map_err(logged(
        "deleting from",
        "music_track_artists",
        DatabaseError::QueryFailure,
    ))?;
    for (position, artist_id) in artist_ids.iter().enumerate() {
        conn.execute(
            "INSERT INTO music_track_artists (track_id, artist_id, position) VALUES (?1, ?2, ?3)",
            params![track_id, artist_id, position as i64],
        )
        .map_err(logged(
            "inserting into",
            "music_track_artists",
            DatabaseError::InsertionFailure,
        ))?;
    }
    Ok(())
}

/// The artists the tracks and albums of the directory `directory_id` name.
pub fn artists_in_directory(
    conn: &Connection,
    directory_id: i64,
) -> Result<BTreeSet<i64>, DatabaseError> {
    let mut statement = conn
        .prepare(
            "SELECT links.artist_id FROM music_track_artists AS links \
             JOIN music_tracks AS tracks ON tracks.id = links.track_id \
             WHERE tracks.directory_id = ?1 \
             UNION \
             SELECT album_artist_id FROM music_albums \
             WHERE directory_id = ?1 AND album_artist_id IS NOT NULL",
        )
        .map_err(logged(
            "reading",
            "music_track_artists",
            DatabaseError::TaskPreparationFailure,
        ))?;
    let artists = statement
        .query_map([directory_id], |row| row.get(0))
        .and_then(|rows| rows.collect())
        .map_err(logged(
            "reading",
            "music_track_artists",
            DatabaseError::QueryFailure,
        ))?;
    Ok(artists)
}

/// Deletes each album of `albums` no track lies in, then each artist of `artists` — or album
/// artist of an album deleted — that no track or album names.
pub fn remove_emptied(
    conn: &Connection,
    albums: &BTreeSet<i64>,
    artists: &BTreeSet<i64>,
) -> Result<(), DatabaseError> {
    let mut artists = artists.clone();
    for &album_id in albums {
        let album_artist: Option<Option<i64>> = conn
            .query_row(
                "DELETE FROM music_albums WHERE id = ?1 \
                 AND NOT EXISTS (SELECT 1 FROM music_tracks WHERE album_id = ?1) \
                 RETURNING album_artist_id",
                [album_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(logged(
                "deleting from",
                "music_albums",
                DatabaseError::QueryFailure,
            ))?;
        artists.extend(album_artist.flatten());
    }
    for artist_id in artists {
        conn.execute(
            "DELETE FROM music_artists WHERE id = ?1 \
             AND NOT EXISTS (SELECT 1 FROM music_track_artists WHERE artist_id = ?1) \
             AND NOT EXISTS (SELECT 1 FROM music_albums WHERE album_artist_id = ?1)",
            [artist_id],
        )
        .map_err(logged(
            "deleting from",
            "music_artists",
            DatabaseError::QueryFailure,
        ))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::music_module::MusicModule;
    use bookserver_core::{modules::Modules, test_support::migrated_with};

    fn music_database() -> Connection {
        migrated_with(&Modules::new(vec![Arc::new(MusicModule)]).unwrap())
    }

    fn insert(conn: &Connection, statement: &str, values: impl rusqlite::Params) -> i64 {
        conn.execute(statement, values).unwrap();
        conn.last_insert_rowid()
    }

    fn directory(conn: &Connection, path: &str) -> i64 {
        insert(conn, "INSERT INTO directories (path) VALUES (?1)", [path])
    }

    fn artist(conn: &Connection, name: &str) -> i64 {
        insert(
            conn,
            "INSERT INTO music_artists (name, match_key) VALUES (?1, lower(?1))",
            [name],
        )
    }

    fn album(conn: &Connection, directory_id: i64, title: &str, artist: Option<i64>) -> i64 {
        insert(
            conn,
            "INSERT INTO music_albums (directory_id, title, album_artist_id, match_key) \
             VALUES (?1, ?2, ?3, ?2)",
            params![directory_id, title, artist],
        )
    }

    fn track(conn: &Connection, album_id: i64, directory_id: i64, path: &str) -> i64 {
        insert(
            conn,
            "INSERT INTO music_tracks (album_id, directory_id, file_path, title) \
             VALUES (?1, ?2, ?3, ?3)",
            params![album_id, directory_id, path],
        )
    }

    fn ids(conn: &Connection, table: &str) -> Vec<i64> {
        conn.prepare(&format!("SELECT id FROM {table} ORDER BY id"))
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn a_tracks_artists_are_set_in_order_and_replace_those_it_had() {
        let conn = music_database();
        let music = directory(&conn, "/music");
        let album_id = album(&conn, music, "a", None);
        let track_id = track(&conn, album_id, music, "/music/a.mp3");
        let [a, b, c] = ["A", "B", "C"].map(|name| artist(&conn, name));

        set_track_artists(&conn, track_id, &[c, a]).unwrap();
        assert_eq!(track_artists(&conn, track_id).unwrap(), [c, a]);

        set_track_artists(&conn, track_id, &[b]).unwrap();
        assert_eq!(track_artists(&conn, track_id).unwrap(), [b]);

        set_track_artists(&conn, track_id, &[]).unwrap();
        assert!(track_artists(&conn, track_id).unwrap().is_empty());
    }

    #[test]
    fn a_directorys_artists_are_its_tracks_and_its_albums_and_no_others() {
        let conn = music_database();
        let music = directory(&conn, "/music");
        let other = directory(&conn, "/other");
        let [singer, band, elsewhere] = ["Singer", "Band", "Elsewhere"].map(|n| artist(&conn, n));
        let album_id = album(&conn, music, "a", Some(band));
        let track_id = track(&conn, album_id, music, "/music/a.mp3");
        set_track_artists(&conn, track_id, &[singer]).unwrap();
        let other_album = album(&conn, other, "b", Some(elsewhere));
        let other_track = track(&conn, other_album, other, "/other/b.mp3");
        set_track_artists(&conn, other_track, &[elsewhere, singer]).unwrap();

        assert_eq!(
            artists_in_directory(&conn, music).unwrap(),
            BTreeSet::from([singer, band])
        );
    }

    #[test]
    fn an_emptied_album_goes_with_its_album_artist_and_what_is_still_named_stays() {
        let conn = music_database();
        let music = directory(&conn, "/music");
        let [band, singer, guest] = ["Band", "Singer", "Guest"].map(|n| artist(&conn, n));
        let empty = album(&conn, music, "empty", Some(band));
        let full = album(&conn, music, "full", None);
        let track_id = track(&conn, full, music, "/music/a.mp3");
        set_track_artists(&conn, track_id, &[singer]).unwrap();

        remove_emptied(
            &conn,
            &BTreeSet::from([empty, full]),
            &BTreeSet::from([singer, guest]),
        )
        .unwrap();

        assert_eq!(ids(&conn, "music_albums"), [full]);
        assert_eq!(ids(&conn, "music_artists"), [singer]);
    }

    #[test]
    fn an_album_artist_of_an_album_still_held_stays() {
        let conn = music_database();
        let music = directory(&conn, "/music");
        let band = artist(&conn, "Band");
        let held = album(&conn, music, "held", Some(band));
        track(&conn, held, music, "/music/a.mp3");
        let empty = album(&conn, music, "empty", Some(band));

        remove_emptied(&conn, &BTreeSet::from([empty]), &BTreeSet::new()).unwrap();

        assert_eq!(ids(&conn, "music_albums"), [held]);
        assert_eq!(ids(&conn, "music_artists"), [band]);
    }
}
