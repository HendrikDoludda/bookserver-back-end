//! Music's queries the generic operations can't express: a track's artists in order, the albums
//! and artists nothing names any more, the cover files albums name, what music's lists show — the
//! albums of a library, each album's main artists and tallies, and an artist's albums — a
//! playlist's tracks in order, and which albums may be looked up on MusicBrainz.

use std::collections::{BTreeSet, HashMap, HashSet};

use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};

use bookserver_core::{
    database_related_scripts::{db::logged, db_library_access::directories_seen_by},
    error_types::DatabaseError,
};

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

/// Every cover file an album names: its files' own, and MusicBrainz's.
pub fn cover_names(conn: &Connection) -> Result<HashSet<String>, DatabaseError> {
    let mut statement = conn
        .prepare(
            "SELECT cover_image FROM music_albums WHERE cover_image IS NOT NULL \
             UNION SELECT cover_image FROM music_album_metadata WHERE cover_image IS NOT NULL",
        )
        .map_err(logged(
            "reading",
            "music_albums",
            DatabaseError::TaskPreparationFailure,
        ))?;
    let names = statement
        .query_map([], |row| row.get(0))
        .and_then(|rows| rows.collect())
        .map_err(logged(
            "reading",
            "music_albums",
            DatabaseError::QueryFailure,
        ))?;
    Ok(names)
}

/// Each album's main artists, as the rows `(album_id, artist_id)` of `main_artists`: its album
/// artist, else the first artist of each of its tracks.
pub(crate) const MAIN_ARTISTS: &str = "WITH main_artists (album_id, artist_id) AS ( \
     SELECT id, album_artist_id FROM music_albums WHERE album_artist_id IS NOT NULL \
     UNION \
     SELECT tracks.album_id, links.artist_id FROM music_tracks AS tracks \
     JOIN music_track_artists AS links ON links.track_id = tracks.id AND links.position = 0 \
     JOIN music_albums AS albums ON albums.id = tracks.album_id \
     WHERE albums.album_artist_id IS NULL) ";

/// A track count and a length, in milliseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    pub track_count: i64,
    pub duration_ms: i64,
}

/// The albums of the library `library_id`'s directories.
pub fn albums_in_library(conn: &Connection, library_id: i64) -> Result<Vec<i64>, DatabaseError> {
    rows(
        conn,
        "SELECT albums.id FROM music_albums AS albums \
         JOIN directories ON directories.id = albums.directory_id \
         WHERE directories.library_id = ?1",
        [library_id],
        |row| row.get(0),
    )
}

/// The main artists of the library `library_id`'s albums, each with how many of them they are a
/// main artist of.
pub fn main_artists_in_library(
    conn: &Connection,
    library_id: i64,
) -> Result<HashMap<i64, i64>, DatabaseError> {
    let statement = format!(
        "{MAIN_ARTISTS}SELECT main.artist_id, COUNT(*) FROM main_artists AS main \
         JOIN music_albums AS albums ON albums.id = main.album_id \
         JOIN directories ON directories.id = albums.directory_id \
         WHERE directories.library_id = ?1 GROUP BY main.artist_id"
    );
    let counts = rows(conn, &statement, [library_id], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    Ok(counts.into_iter().collect())
}

/// How many albums the user `user_id` sees each of `artist_ids` is a main artist of, across the
/// server; an artist of none is left out.
pub fn main_album_counts(
    conn: &Connection,
    user_id: i64,
    artist_ids: &[i64],
) -> Result<HashMap<i64, i64>, DatabaseError> {
    if artist_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let statement = format!(
        "{MAIN_ARTISTS}SELECT main.artist_id, COUNT(*) FROM main_artists AS main \
         JOIN music_albums AS albums ON albums.id = main.album_id \
         WHERE main.artist_id IN ({}) AND albums.directory_id IN {} GROUP BY main.artist_id",
        placeholders(artist_ids.len()),
        directories_seen_by(&format!("?{}", artist_ids.len() + 1))
    );
    let values = artist_ids.iter().chain([&user_id]);
    let counts = rows(conn, &statement, params_from_iter(values), |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    Ok(counts.into_iter().collect())
}

/// The albums the user `user_id` sees that the artist `artist_id` is a main artist of — of the
/// library `library_id` alone, when one is given.
pub fn albums_of_artist(
    conn: &Connection,
    user_id: i64,
    artist_id: i64,
    library_id: Option<i64>,
) -> Result<Vec<i64>, DatabaseError> {
    let statement = format!(
        "{MAIN_ARTISTS}SELECT main.album_id FROM main_artists AS main \
         JOIN music_albums AS albums ON albums.id = main.album_id \
         JOIN directories ON directories.id = albums.directory_id \
         WHERE main.artist_id = ?1 AND (?2 IS NULL OR directories.library_id = ?2) \
         AND directories.id IN {}",
        directories_seen_by("?3")
    );
    rows(
        conn,
        &statement,
        params![artist_id, library_id, user_id],
        |row| row.get(0),
    )
}

/// The main artists of each of `album_ids` that has any.
pub fn main_artists_of_albums(
    conn: &Connection,
    album_ids: &[i64],
) -> Result<HashMap<i64, BTreeSet<i64>>, DatabaseError> {
    if album_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let statement = format!(
        "{MAIN_ARTISTS}SELECT album_id, artist_id FROM main_artists WHERE album_id IN ({})",
        placeholders(album_ids.len())
    );
    let pairs: Vec<(i64, i64)> = rows(conn, &statement, params_from_iter(album_ids), |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    let mut artists: HashMap<i64, BTreeSet<i64>> = HashMap::new();
    for (album_id, artist_id) in pairs {
        artists.entry(album_id).or_default().insert(artist_id);
    }
    Ok(artists)
}

/// How many tracks each of `album_ids` that has any holds, and their lengths together; a track
/// of no known length counts as none.
pub fn album_tallies(
    conn: &Connection,
    album_ids: &[i64],
) -> Result<HashMap<i64, Tally>, DatabaseError> {
    if album_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let statement = format!(
        "SELECT album_id, COUNT(*), COALESCE(SUM(duration_ms), 0) FROM music_tracks \
         WHERE album_id IN ({}) GROUP BY album_id",
        placeholders(album_ids.len())
    );
    let tallies = rows(conn, &statement, params_from_iter(album_ids), |row| {
        let tally = Tally {
            track_count: row.get(1)?,
            duration_ms: row.get(2)?,
        };
        Ok((row.get(0)?, tally))
    })?;
    Ok(tallies.into_iter().collect())
}

/// The artists of each of `track_ids` that has any, in their order: `(id, name)`.
pub fn artists_of_tracks(
    conn: &Connection,
    track_ids: &[i64],
) -> Result<HashMap<i64, Vec<(i64, String)>>, DatabaseError> {
    if track_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let statement = format!(
        "SELECT links.track_id, artists.id, artists.name FROM music_track_artists AS links \
         JOIN music_artists AS artists ON artists.id = links.artist_id \
         WHERE links.track_id IN ({}) ORDER BY links.track_id, links.position",
        placeholders(track_ids.len())
    );
    let found: Vec<(i64, i64, String)> =
        rows(conn, &statement, params_from_iter(track_ids), |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
    let mut artists: HashMap<i64, Vec<(i64, String)>> = HashMap::new();
    for (track_id, artist_id, name) in found {
        artists.entry(track_id).or_default().push((artist_id, name));
    }
    Ok(artists)
}

/// The tracks of the playlist `playlist_id`, in its order; one may come more than once.
pub fn playlist_tracks(conn: &Connection, playlist_id: i64) -> Result<Vec<i64>, DatabaseError> {
    rows(
        conn,
        "SELECT track_id FROM music_playlist_entries WHERE playlist_id = ?1 ORDER BY position",
        [playlist_id],
        |row| row.get(0),
    )
}

/// Makes `track_ids`, in this order, the tracks of the playlist `playlist_id`.
pub fn set_playlist_tracks(
    conn: &Connection,
    playlist_id: i64,
    track_ids: &[i64],
) -> Result<(), DatabaseError> {
    conn.execute(
        "DELETE FROM music_playlist_entries WHERE playlist_id = ?1",
        [playlist_id],
    )
    .map_err(logged(
        "deleting from",
        "music_playlist_entries",
        DatabaseError::QueryFailure,
    ))?;
    let mut insert = conn
        .prepare(
            "INSERT INTO music_playlist_entries (playlist_id, position, track_id) \
             VALUES (?1, ?2, ?3)",
        )
        .map_err(logged(
            "inserting into",
            "music_playlist_entries",
            DatabaseError::TaskPreparationFailure,
        ))?;
    for (position, track_id) in track_ids.iter().enumerate() {
        insert
            .execute(params![playlist_id, position as i64, track_id])
            .map_err(logged(
                "inserting into",
                "music_playlist_entries",
                DatabaseError::InsertionFailure,
            ))?;
    }
    Ok(())
}

/// How many tracks each of the user `user_id`'s playlists that holds any has, a track there twice
/// counted twice and one hidden from them left out, and their lengths together.
pub fn playlist_tallies(
    conn: &Connection,
    user_id: i64,
) -> Result<HashMap<i64, Tally>, DatabaseError> {
    let statement = format!(
        "SELECT entries.playlist_id, COUNT(*), COALESCE(SUM(tracks.duration_ms), 0) \
         FROM music_playlist_entries AS entries \
         JOIN music_playlists AS playlists ON playlists.id = entries.playlist_id \
         JOIN music_tracks AS tracks ON tracks.id = entries.track_id \
         WHERE playlists.user_id = ?1 AND tracks.directory_id IN {} \
         GROUP BY entries.playlist_id",
        directories_seen_by("?1")
    );
    let tallies = rows(conn, &statement, [user_id], |row| {
        let tally = Tally {
            track_count: row.get(1)?,
            duration_ms: row.get(2)?,
        };
        Ok((row.get(0)?, tally))
    })?;
    Ok(tallies.into_iter().collect())
}

/// Whether a library the album `album_id` lies in is sensitive.
pub fn album_is_sensitive(conn: &Connection, album_id: i64) -> Result<bool, DatabaseError> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM music_albums AS albums \
         JOIN directories ON directories.id = albums.directory_id \
         JOIN library ON library.id = directories.library_id \
         WHERE albums.id = ?1 AND library.is_sensitive)",
        [album_id],
        |row| row.get(0),
    )
    .map_err(logged(
        "reading",
        "music_albums",
        DatabaseError::QueryFailure,
    ))
}

/// The albums never matched to a MusicBrainz release, of the library `library_id` — of every
/// library when `None` — leaving out those in a sensitive library or in none, by id.
pub fn unmatched_albums(
    conn: &Connection,
    library_id: Option<i64>,
) -> Result<Vec<i64>, DatabaseError> {
    rows(
        conn,
        "SELECT albums.id FROM music_albums AS albums \
         JOIN directories ON directories.id = albums.directory_id \
         JOIN library ON library.id = directories.library_id \
         WHERE NOT library.is_sensitive AND (?1 IS NULL OR library.id = ?1) \
         AND NOT EXISTS (SELECT 1 FROM music_album_metadata WHERE album_id = albums.id) \
         ORDER BY albums.id",
        [library_id],
        |row| row.get(0),
    )
}

/// One numbered placeholder per value: `?1, ?2, ?3`.
pub(crate) fn placeholders(count: usize) -> String {
    (1..=count)
        .map(|number| format!("?{number}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Every row `statement` reads with `values`, each as `read` makes it.
pub(crate) fn rows<T>(
    conn: &Connection,
    statement: &str,
    values: impl rusqlite::Params,
    read: impl FnMut(&Row) -> rusqlite::Result<T>,
) -> Result<Vec<T>, DatabaseError> {
    let mut prepared = conn.prepare(statement).map_err(logged(
        "reading",
        "music's lists",
        DatabaseError::TaskPreparationFailure,
    ))?;
    let found = prepared
        .query_map(values, read)
        .and_then(|rows| rows.collect())
        .map_err(logged(
            "reading",
            "music's lists",
            DatabaseError::QueryFailure,
        ))?;
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookserver_core::test_support::migrated_with;

    fn music_database() -> Connection {
        migrated_with(&crate::test_support::music_modules())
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
    fn the_cover_names_are_those_the_albums_name() {
        let conn = music_database();
        let music = directory(&conn, "/music");
        for (title, cover) in [("a", Some("1.jpg")), ("b", None), ("c", Some("2.png"))] {
            let id = album(&conn, music, title, None);
            conn.execute(
                "UPDATE music_albums SET cover_image = ?1 WHERE id = ?2",
                params![cover, id],
            )
            .unwrap();
        }

        assert_eq!(
            cover_names(&conn).unwrap(),
            HashSet::from(["1.jpg".to_string(), "2.png".to_string()])
        );
    }

    #[test]
    fn musicbrainzs_covers_are_cover_names_too() {
        let conn = music_database();
        let music = directory(&conn, "/music");
        let own = album(&conn, music, "own", None);
        conn.execute(
            "UPDATE music_albums SET cover_image = 'own.jpg' WHERE id = ?1",
            [own],
        )
        .unwrap();
        for (title, cover) in [("matched", Some("mb.jpg")), ("bare", None)] {
            let id = album(&conn, music, title, None);
            conn.execute(
                "INSERT INTO music_album_metadata (album_id, release_id, cover_image, score, \
                 matched_by, matched_at) VALUES (?1, 'r', ?2, 100, 'admin', 0)",
                params![id, cover],
            )
            .unwrap();
        }

        assert_eq!(
            cover_names(&conn).unwrap(),
            HashSet::from(["own.jpg".to_string(), "mb.jpg".to_string()])
        );
    }

    /// A library `name`, sensitive or not, holding a directory at `path`: answers the directory.
    fn library_directory(conn: &Connection, path: &str, sensitive: bool) -> (i64, i64) {
        let library = insert(
            conn,
            "INSERT INTO library (library_name, library_type, is_sensitive) \
             VALUES (?1, 'music', ?2)",
            params![path, sensitive],
        );
        let directory = insert(
            conn,
            "INSERT INTO directories (path, library_id) VALUES (?1, ?2)",
            params![path, library],
        );
        (library, directory)
    }

    #[test]
    fn an_album_is_sensitive_when_its_library_is() {
        let conn = music_database();
        let (_, open) = library_directory(&conn, "/open", false);
        let (_, hidden) = library_directory(&conn, "/hidden", true);
        let loose = directory(&conn, "/loose");
        let [in_open, in_hidden, in_none] =
            [open, hidden, loose].map(|directory_id| album(&conn, directory_id, "a", None));

        assert!(!album_is_sensitive(&conn, in_open).unwrap());
        assert!(album_is_sensitive(&conn, in_hidden).unwrap());
        assert!(!album_is_sensitive(&conn, in_none).unwrap());
        assert!(!album_is_sensitive(&conn, 404).unwrap());
    }

    #[test]
    fn the_unmatched_albums_leave_out_matched_ones_and_those_of_a_sensitive_library_or_none() {
        let conn = music_database();
        let (first, first_directory) = library_directory(&conn, "/first", false);
        let (second, second_directory) = library_directory(&conn, "/second", false);
        let (hidden, hidden_directory) = library_directory(&conn, "/hidden", true);
        let loose = directory(&conn, "/loose");
        let a = album(&conn, first_directory, "a", None);
        let matched = album(&conn, first_directory, "matched", None);
        let b = album(&conn, second_directory, "b", None);
        album(&conn, hidden_directory, "hidden", None);
        album(&conn, loose, "loose", None);
        conn.execute(
            "INSERT INTO music_album_metadata (album_id, release_id, score, matched_by, \
             matched_at) VALUES (?1, 'r', 100, 'auto', 0)",
            [matched],
        )
        .unwrap();

        assert_eq!(unmatched_albums(&conn, None).unwrap(), [a, b]);
        assert_eq!(unmatched_albums(&conn, Some(first)).unwrap(), [a]);
        assert_eq!(unmatched_albums(&conn, Some(second)).unwrap(), [b]);
        assert!(unmatched_albums(&conn, Some(hidden)).unwrap().is_empty());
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
