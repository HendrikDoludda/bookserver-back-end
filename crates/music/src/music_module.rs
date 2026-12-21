//! The music module: the libraries of music, so far with its tables but without routes or a
//! scanner of their own.

use bookserver_core::{
    database_related_scripts::migrations::Migration,
    models::LibraryType,
    modules::{Module, ModuleId},
};

/// Music's part of the server.
pub struct MusicModule;

/// Music's migrations, numbered from 1; an applied one is never edited.
const MIGRATIONS: &[Migration] = &[Migration {
    version: 1,
    name: "library",
    sql: include_str!("../migrations/0001_library.sql"),
    step: None,
}];

impl Module for MusicModule {
    fn id(&self) -> ModuleId {
        ModuleId::Music
    }

    fn library_types(&self) -> &'static [LibraryType] {
        &[LibraryType::Music]
    }

    fn migrations(&self) -> &'static [Migration] {
        MIGRATIONS
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bookserver_core::{modules::Modules, test_support::migrated_with};
    use rusqlite::{params, Connection};

    use super::*;

    #[test]
    fn music_owns_music_libraries_alone_and_brings_migrations_but_no_scanner() {
        let modules = Modules::new(vec![Arc::new(MusicModule)]).unwrap();

        for library_type in LibraryType::ALL {
            let owner = modules.owner_of(library_type).map(|module| module.id());
            let expected = (library_type == LibraryType::Music).then_some(ModuleId::Music);
            assert_eq!(owner, expected, "{library_type:?}");
        }
        assert!(MusicModule.scanner().is_none());
        let versions: Vec<i64> = MusicModule.migrations().iter().map(|m| m.version).collect();
        assert_eq!(versions, [1]);
    }

    /// A database migrated with the core's and music's migrations, foreign keys on.
    fn music_database() -> Connection {
        migrated_with(&Modules::new(vec![Arc::new(MusicModule)]).unwrap())
    }

    fn insert_directory(conn: &Connection, path: &str) -> i64 {
        conn.execute("INSERT INTO directories (path) VALUES (?1)", [path])
            .unwrap();
        conn.last_insert_rowid()
    }

    fn insert_artist(conn: &Connection, name: &str) -> i64 {
        conn.execute(
            "INSERT INTO music_artists (name, match_key) VALUES (?1, lower(?1))",
            [name],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn insert_album(
        conn: &Connection,
        directory_id: i64,
        match_key: &str,
        album_artist_id: Option<i64>,
    ) -> rusqlite::Result<i64> {
        conn.execute(
            "INSERT INTO music_albums (directory_id, title, album_artist_id, match_key) \
             VALUES (?1, ?2, ?3, ?2)",
            params![directory_id, match_key, album_artist_id],
        )?;
        Ok(conn.last_insert_rowid())
    }

    fn insert_track(conn: &Connection, album_id: i64, directory_id: i64, path: &str) -> i64 {
        conn.execute(
            "INSERT INTO music_tracks (album_id, directory_id, file_path, title) \
             VALUES (?1, ?2, ?3, ?3)",
            params![album_id, directory_id, path],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn link_artist(
        conn: &Connection,
        track_id: i64,
        artist_id: i64,
        position: i64,
    ) -> rusqlite::Result<usize> {
        conn.execute(
            "INSERT INTO music_track_artists (track_id, artist_id, position) VALUES (?1, ?2, ?3)",
            params![track_id, artist_id, position],
        )
    }

    fn count(conn: &Connection, table: &str) -> i64 {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
    }

    #[test]
    fn a_fresh_database_holds_musics_tables_and_records_its_migration_under_music() {
        let conn = music_database();

        for table in [
            "music_artists",
            "music_albums",
            "music_tracks",
            "music_track_artists",
        ] {
            assert_eq!(count(&conn, table), 0, "{table}");
        }
        let recorded: Vec<(String, i64)> = conn
            .prepare("SELECT module, version FROM schema_migrations WHERE module = 'music'")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(recorded, [("music".to_string(), 1)]);
    }

    #[test]
    fn an_artist_is_one_row_per_match_key_across_the_server() {
        let conn = music_database();
        insert_artist(&conn, "Björk");

        let again = conn.execute(
            "INSERT INTO music_artists (name, match_key) VALUES ('BJÖRK', 'björk')",
            [],
        );

        assert!(again.is_err());
        assert_eq!(count(&conn, "music_artists"), 1);
    }

    #[test]
    fn an_albums_match_key_is_unique_within_its_directory_only() {
        let conn = music_database();
        let first = insert_directory(&conn, "/music/a");
        let second = insert_directory(&conn, "/music/b");
        insert_album(&conn, first, "homogenic", None).unwrap();

        assert!(insert_album(&conn, first, "homogenic", None).is_err());
        assert!(insert_album(&conn, second, "homogenic", None).is_ok());
        assert!(insert_album(&conn, first, "post", None).is_ok());
    }

    #[test]
    fn removing_a_directory_removes_its_albums_tracks_and_their_artist_links_and_keeps_artists() {
        let conn = music_database();
        let removed = insert_directory(&conn, "/music/a");
        let kept = insert_directory(&conn, "/music/b");
        let artist = insert_artist(&conn, "Björk");
        let album = insert_album(&conn, removed, "homogenic", Some(artist)).unwrap();
        let track = insert_track(&conn, album, removed, "/music/a/1.flac");
        link_artist(&conn, track, artist, 0).unwrap();
        let other_album = insert_album(&conn, kept, "post", Some(artist)).unwrap();
        let other_track = insert_track(&conn, other_album, kept, "/music/b/1.flac");
        link_artist(&conn, other_track, artist, 0).unwrap();

        conn.execute("DELETE FROM directories WHERE id = ?1", [removed])
            .unwrap();

        let albums: Vec<i64> = conn
            .prepare("SELECT id FROM music_albums")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(albums, [other_album]);
        assert_eq!(count(&conn, "music_tracks"), 1);
        assert_eq!(count(&conn, "music_track_artists"), 1);
        assert_eq!(
            count(&conn, "music_artists"),
            1,
            "the artist's other album holds them"
        );
    }

    #[test]
    fn an_album_or_an_artist_still_named_by_a_row_cant_be_deleted() {
        let conn = music_database();
        let directory = insert_directory(&conn, "/music");
        let album_artist = insert_artist(&conn, "Massive Attack");
        let track_artist = insert_artist(&conn, "Elizabeth Fraser");
        let album = insert_album(&conn, directory, "mezzanine", Some(album_artist)).unwrap();
        let track = insert_track(&conn, album, directory, "/music/Teardrop.flac");
        link_artist(&conn, track, track_artist, 0).unwrap();

        let delete = |table: &str, id: i64| {
            conn.execute(&format!("DELETE FROM {table} WHERE id = ?1"), [id])
        };
        assert!(delete("music_albums", album).is_err(), "its track names it");
        assert!(
            delete("music_artists", album_artist).is_err(),
            "its album names them"
        );
        assert!(
            delete("music_artists", track_artist).is_err(),
            "a track names them"
        );

        delete("music_tracks", track).unwrap();
        assert_eq!(
            count(&conn, "music_track_artists"),
            0,
            "gone with its track"
        );
        delete("music_albums", album).unwrap();
        delete("music_artists", album_artist).unwrap();
        delete("music_artists", track_artist).unwrap();
    }

    #[test]
    fn a_tracks_artists_keep_their_order_and_none_is_named_twice() {
        let conn = music_database();
        let directory = insert_directory(&conn, "/music");
        let album = insert_album(&conn, directory, "mezzanine", None).unwrap();
        let track = insert_track(&conn, album, directory, "/music/Teardrop.flac");
        let fraser = insert_artist(&conn, "Elizabeth Fraser");
        let massive = insert_artist(&conn, "Massive Attack");
        link_artist(&conn, track, massive, 0).unwrap();
        link_artist(&conn, track, fraser, 1).unwrap();

        assert!(link_artist(&conn, track, fraser, 2).is_err(), "named twice");
        assert!(
            link_artist(&conn, track, insert_artist(&conn, "Tricky"), 1).is_err(),
            "place taken"
        );
        assert!(link_artist(&conn, track, insert_artist(&conn, "Horace Andy"), -1).is_err());
        let in_order: Vec<String> = conn
            .prepare(
                "SELECT name FROM music_track_artists JOIN music_artists ON id = artist_id \
                 WHERE track_id = ?1 ORDER BY position",
            )
            .unwrap()
            .query_map([track], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(in_order, ["Massive Attack", "Elizabeth Fraser"]);
    }

    #[test]
    fn a_track_refuses_a_negative_length_and_a_number_below_one() {
        let conn = music_database();
        let directory = insert_directory(&conn, "/music");
        let album = insert_album(&conn, directory, "mezzanine", None).unwrap();
        let track = insert_track(&conn, album, directory, "/music/Angel.flac");
        let set = |column: &str, value: i64| {
            conn.execute(
                &format!("UPDATE music_tracks SET {column} = ?1 WHERE id = ?2"),
                params![value, track],
            )
        };

        assert!(set("duration_ms", -1).is_err());
        assert!(set("track_number", 0).is_err());
        assert!(set("disc_number", 0).is_err());
        set("duration_ms", 0).unwrap();
        set("track_number", 1).unwrap();
        set("disc_number", 1).unwrap();
        assert!(conn
            .execute("UPDATE music_albums SET year = 0 WHERE id = ?1", [album])
            .is_err());
    }

    #[test]
    fn a_track_lies_in_a_known_album_and_directory_its_path_once() {
        let conn = music_database();
        let directory = insert_directory(&conn, "/music");
        let album = insert_album(&conn, directory, "mezzanine", None).unwrap();
        insert_track(&conn, album, directory, "/music/Angel.flac");
        let insert = |album: i64, directory: i64, path: &str| {
            conn.execute(
                "INSERT INTO music_tracks (album_id, directory_id, file_path, title) \
                 VALUES (?1, ?2, ?3, 'Angel')",
                params![album, directory, path],
            )
        };

        assert!(
            insert(album, directory, "/music/Angel.flac").is_err(),
            "path taken"
        );
        assert!(
            insert(album + 1, directory, "/music/2.flac").is_err(),
            "no such album"
        );
        assert!(
            insert(album, directory + 1, "/music/3.flac").is_err(),
            "no such directory"
        );
    }
}
