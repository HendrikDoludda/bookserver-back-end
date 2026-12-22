//! The album and artists a track names, found among the stored ones or made.

use rusqlite::Connection;

use crate::{
    music_models::{MusicAlbum, MusicAlbumColumns, MusicArtist, MusicArtistColumns},
    scanner::described::AlbumNamed,
};
use bookserver_core::{
    data_models::models::QuerySeparator, db::Database, error_types::DatabaseError,
    scanner::scan::match_key,
};

/// The artist `name` names: the one of its [`match_key`] across the server, else a new one under
/// this name.
pub fn artist_for(conn: &Connection, name: &str) -> Result<i64, DatabaseError> {
    let key = match_key(name);
    let found = Database::search_for_single_row_with_id_with_connection::<MusicArtist>(
        conn,
        &[MusicArtistColumns::MatchKey],
        &[&key],
        QuerySeparator::And,
    )?;
    match found {
        Some(artist) => Ok(artist.id),
        None => Database::insert_with_connection(
            conn,
            &MusicArtist {
                name: name.to_string(),
                match_key: key,
            },
        ),
    }
}

/// The artists `names` name, in their order.
pub fn artists_for(conn: &Connection, names: &[String]) -> Result<Vec<i64>, DatabaseError> {
    names.iter().map(|name| artist_for(conn, name)).collect()
}

/// The album `named` names in the directory `directory_id`: the one of its key there, given
/// `year`, `release_id` — the MusicBrainz release its tags name — and `cover` — a cover file's
/// name — each while it has none; else a new one, with its album artist made or found.
pub fn album_for(
    conn: &Connection,
    directory_id: i64,
    named: &AlbumNamed,
    year: Option<i64>,
    release_id: Option<&str>,
    cover: Option<&str>,
) -> Result<i64, DatabaseError> {
    let found = Database::search_for_single_row_with_id_with_connection::<MusicAlbum>(
        conn,
        &[MusicAlbumColumns::DirectoryId, MusicAlbumColumns::MatchKey],
        &[&directory_id, &named.match_key],
        QuerySeparator::And,
    )?;
    if let Some(album) = found {
        if let (None, Some(year)) = (album.data.year, year) {
            Database::update_value_with_connection::<MusicAlbum>(
                conn,
                MusicAlbumColumns::Year,
                &year,
                album.id,
            )?;
        }
        if let (None, Some(release_id)) = (&album.data.tagged_release_id, release_id) {
            Database::update_value_with_connection::<MusicAlbum>(
                conn,
                MusicAlbumColumns::TaggedReleaseId,
                &release_id,
                album.id,
            )?;
        }
        if let (None, Some(cover)) = (&album.data.cover_image, cover) {
            Database::update_value_with_connection::<MusicAlbum>(
                conn,
                MusicAlbumColumns::CoverImage,
                &cover,
                album.id,
            )?;
        }
        return Ok(album.id);
    }
    let album_artist_id = named
        .album_artist
        .as_deref()
        .map(|name| artist_for(conn, name))
        .transpose()?;
    Database::insert_with_connection(
        conn,
        &MusicAlbum {
            directory_id,
            title: named.title.clone(),
            album_artist_id,
            match_key: named.match_key.clone(),
            year,
            cover_image: cover.map(String::from),
            tagged_release_id: release_id.map(String::from),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookserver_core::test_support::migrated_with;

    fn music_database() -> Connection {
        let conn = migrated_with(&crate::test_support::music_modules());
        conn.execute("INSERT INTO directories (path) VALUES ('/a'), ('/b')", [])
            .unwrap();
        conn
    }

    fn named(title: &str, album_artist: Option<&str>, key: &str) -> AlbumNamed {
        AlbumNamed {
            title: title.to_string(),
            album_artist: album_artist.map(String::from),
            match_key: key.to_string(),
        }
    }

    fn albums(conn: &Connection) -> Vec<(i64, String, Option<i64>, Option<i64>)> {
        conn.prepare("SELECT directory_id, title, album_artist_id, year FROM music_albums")
            .unwrap()
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn an_artist_is_one_row_per_key_named_as_first_found() {
        let conn = music_database();
        let decomposed = "Bjo\u{308}rk";

        let first = artist_for(&conn, "Björk").unwrap();
        let ids = artists_for(&conn, &["BJÖRK".to_string(), decomposed.to_string()]).unwrap();
        let other = artist_for(&conn, "Bjork").unwrap();

        assert_eq!(ids, [first, first]);
        assert_ne!(other, first);
        let name: String = conn
            .query_row(
                "SELECT name FROM music_artists WHERE id = ?1",
                [first],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(name, "Björk");
    }

    #[test]
    fn an_album_is_found_by_its_key_in_its_directory_alone_and_its_year_filled_once() {
        let conn = music_database();
        let homogenic = named("Homogenic", Some("Björk"), "k");

        let first = album_for(&conn, 1, &homogenic, None, None, None).unwrap();
        let again = album_for(
            &conn,
            1,
            &named("HOMOGENIC", None, "k"),
            Some(1997),
            None,
            None,
        )
        .unwrap();
        let later = album_for(&conn, 1, &homogenic, Some(2001), None, None).unwrap();
        let elsewhere = album_for(&conn, 2, &homogenic, None, None, None).unwrap();

        assert_eq!((again, later), (first, first));
        assert_ne!(elsewhere, first);
        let artist = artist_for(&conn, "björk").unwrap();
        assert_eq!(
            albums(&conn),
            [
                (1, "Homogenic".to_string(), Some(artist), Some(1997)),
                (2, "Homogenic".to_string(), Some(artist), None),
            ]
        );
    }

    #[test]
    fn an_albums_cover_is_given_with_it_or_later_and_then_kept() {
        let conn = music_database();
        let cover = |id: i64| -> Option<String> {
            conn.query_row(
                "SELECT cover_image FROM music_albums WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap()
        };
        let summer = named("Summer", None, "summer");
        let winter = named("Winter", None, "winter");

        let with_one = album_for(&conn, 1, &summer, None, None, Some("a.jpg")).unwrap();
        let without = album_for(&conn, 1, &winter, None, None, None).unwrap();
        assert_eq!(cover(with_one).as_deref(), Some("a.jpg"));
        assert_eq!(cover(without), None);

        album_for(&conn, 1, &summer, None, None, Some("b.png")).unwrap();
        album_for(&conn, 1, &winter, None, None, Some("c.png")).unwrap();
        album_for(&conn, 1, &winter, None, None, Some("d.png")).unwrap();
        assert_eq!(cover(with_one).as_deref(), Some("a.jpg"));
        assert_eq!(cover(without).as_deref(), Some("c.png"));
    }

    #[test]
    fn an_albums_tagged_release_is_given_with_it_or_later_and_then_kept() {
        let conn = music_database();
        let release = |id: i64| -> Option<String> {
            conn.query_row(
                "SELECT tagged_release_id FROM music_albums WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap()
        };
        let summer = named("Summer", None, "summer");
        let winter = named("Winter", None, "winter");

        let with_one = album_for(&conn, 1, &summer, None, Some("a"), None).unwrap();
        let without = album_for(&conn, 1, &winter, None, None, None).unwrap();
        assert_eq!(release(with_one).as_deref(), Some("a"));
        assert_eq!(release(without), None);

        album_for(&conn, 1, &summer, None, Some("b"), None).unwrap();
        album_for(&conn, 1, &winter, None, Some("c"), None).unwrap();
        album_for(&conn, 1, &winter, None, Some("d"), None).unwrap();
        assert_eq!(release(with_one).as_deref(), Some("a"));
        assert_eq!(release(without).as_deref(), Some("c"));
    }

    #[test]
    fn an_album_without_an_album_artist_makes_no_artist() {
        let conn = music_database();

        album_for(&conn, 1, &named("Summer", None, "folder"), None, None, None).unwrap();

        let artists: i64 = conn
            .query_row("SELECT COUNT(*) FROM music_artists", [], |row| row.get(0))
            .unwrap();
        assert_eq!(artists, 0);
        assert_eq!(albums(&conn), [(1, "Summer".to_string(), None, None)]);
    }
}
