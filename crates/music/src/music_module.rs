//! The music module: the libraries of music, their tracks, albums and artists read by its
//! scanner, the routes that list, find and stream them, and what MusicBrainz states of an album.

use std::{
    collections::{BTreeSet, HashSet},
    sync::Arc,
};

use axum::{
    extract::FromRef,
    routing::{get, patch, post, put},
    Router,
};
use rusqlite::Connection;

use crate::{
    database_related_scripts::db_music,
    metadata::MusicMetadata,
    music_models::{MusicAlbum, MusicAlbumColumns, MusicTrack, MusicTrackColumns},
    routes::api_caller::{
        add_listening_sessions, album_scan_status, choose_album_release, create_playlist,
        delete_playlist, forget_album_release, get_album_candidates, get_album_cover,
        get_album_tracks, get_artist_albums, get_library_albums, get_library_artists,
        get_music_statistics, get_playlist_tracks, get_playlists, get_track_file, rename_playlist,
        scan_all_albums, scan_library_albums, search_music, set_playlist_tracks,
    },
    scanner::music_scanner,
};
use bookserver_core::{
    app_state::CoreState,
    data_models::{
        models::{Comparison, QuerySeparator},
        scan_model::{ScanProgress, ScanReport},
    },
    database_related_scripts::migrations::Migration,
    db::Database,
    error_types::AppErrors,
    models::LibraryType,
    modules::{Module, ModuleId},
    scanner::{
        cover_image_retriever::Covers,
        heartbeat::Heartbeat,
        scan::{ScanTarget, Scanner},
    },
};

/// Music's part of the server.
pub struct MusicModule {
    metadata: MusicMetadata,
}

impl MusicModule {
    pub fn new(metadata: MusicMetadata) -> Self {
        MusicModule { metadata }
    }
}

/// The state of music's routes: the core's parts and music's own.
#[derive(Clone)]
pub struct MusicState {
    pub core: CoreState,
    pub metadata: MusicMetadata,
}

impl FromRef<MusicState> for Arc<Database> {
    fn from_ref(state: &MusicState) -> Self {
        Arc::clone(&state.core.db)
    }
}

impl FromRef<MusicState> for Covers {
    fn from_ref(state: &MusicState) -> Self {
        state.core.covers.clone()
    }
}

impl FromRef<MusicState> for MusicMetadata {
    fn from_ref(state: &MusicState) -> Self {
        state.metadata.clone()
    }
}

/// Music's migrations, numbered from 1; an applied one is never edited.
const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "library",
        sql: include_str!("../migrations/0001_library.sql"),
        step: None,
    },
    Migration {
        version: 2,
        name: "playlists",
        sql: include_str!("../migrations/0002_playlists.sql"),
        step: None,
    },
    Migration {
        version: 3,
        name: "search",
        sql: include_str!("../migrations/0003_search.sql"),
        step: None,
    },
    Migration {
        version: 4,
        name: "metadata",
        sql: include_str!("../migrations/0004_metadata.sql"),
        step: None,
    },
    Migration {
        version: 5,
        name: "listening",
        sql: include_str!("../migrations/0005_listening.sql"),
        step: None,
    },
];

/// Music's routes, as the core nests them under `/api/v1/music`.
fn music_routes() -> Router<MusicState> {
    Router::new()
        .route("/libraries/{id}/artists", get(get_library_artists))
        .route("/libraries/{id}/albums", get(get_library_albums))
        .route("/libraries/{id}/metadata/scan", post(scan_library_albums))
        .route("/artists/{id}/albums", get(get_artist_albums))
        .route("/albums/{id}/tracks", get(get_album_tracks))
        .route("/albums/{id}/cover", get(get_album_cover))
        .route(
            "/albums/{id}/metadata/candidates",
            get(get_album_candidates),
        )
        .route(
            "/albums/{id}/metadata_source",
            put(choose_album_release).delete(forget_album_release),
        )
        .route("/metadata/scan", post(scan_all_albums))
        .route("/metadata/scan/status", get(album_scan_status))
        .route("/tracks/{id}/file", get(get_track_file))
        .route("/search", get(search_music))
        .route("/listening_sessions", post(add_listening_sessions))
        .route("/statistics", get(get_music_statistics))
        .route("/playlists", get(get_playlists).post(create_playlist))
        .route(
            "/playlists/{id}",
            patch(rename_playlist).delete(delete_playlist),
        )
        .route(
            "/playlists/{id}/tracks",
            get(get_playlist_tracks).put(set_playlist_tracks),
        )
}

impl Module for MusicModule {
    fn id(&self) -> ModuleId {
        ModuleId::Music
    }

    fn library_types(&self) -> &'static [LibraryType] {
        &[LibraryType::Music]
    }

    fn router(&self, core: &CoreState) -> Router {
        music_routes().with_state(MusicState {
            core: core.clone(),
            metadata: self.metadata.clone(),
        })
    }

    fn scanner(&self) -> Option<&dyn Scanner> {
        Some(self)
    }

    fn cover_names(&self, conn: &Connection) -> Result<HashSet<String>, AppErrors> {
        Ok(db_music::cover_names(conn)?)
    }

    fn migrations(&self) -> &'static [Migration] {
        MIGRATIONS
    }

    fn removing_directory(&self, conn: &Connection, directory_id: i64) -> Result<(), AppErrors> {
        let artists = db_music::artists_in_directory(conn, directory_id)?;
        Database::remove_entries_where_with_connection::<MusicTrack>(
            conn,
            &[(MusicTrackColumns::DirectoryId, Comparison::Equal)],
            &[&directory_id],
            QuerySeparator::And,
        )?;
        Database::remove_entries_where_with_connection::<MusicAlbum>(
            conn,
            &[(MusicAlbumColumns::DirectoryId, Comparison::Equal)],
            &[&directory_id],
            QuerySeparator::And,
        )?;
        db_music::remove_emptied(conn, &BTreeSet::new(), &artists)?;
        Ok(())
    }
}

impl Scanner for MusicModule {
    fn scan(
        &self,
        db: &Database,
        covers: &Covers,
        targets: &[ScanTarget],
        // Every track lies in a directory, so a full scan finds no track outside them to delete.
        _full: bool,
        heartbeat: &Heartbeat,
        progress: &mut dyn FnMut(ScanProgress),
    ) -> Result<ScanReport, AppErrors> {
        music_scanner::scan(db, covers, targets, heartbeat, progress)
    }
}

#[cfg(test)]
mod tests {
    use bookserver_core::test_support::{insert_user, migrated_with};
    use rusqlite::{params, Connection};

    use super::*;
    use crate::test_support::music_module;

    #[test]
    fn music_owns_music_libraries_alone_and_brings_migrations_and_a_scanner() {
        let modules = crate::test_support::music_modules();

        for library_type in LibraryType::ALL {
            let owner = modules.owner_of(library_type).map(|module| module.id());
            let expected = (library_type == LibraryType::Music).then_some(ModuleId::Music);
            assert_eq!(owner, expected, "{library_type:?}");
        }
        assert!(music_module().scanner().is_some());
        let versions: Vec<i64> = music_module()
            .migrations()
            .iter()
            .map(|m| m.version)
            .collect();
        assert_eq!(versions, [1, 2, 3, 4, 5]);
    }

    /// A database migrated with the core's and music's migrations, foreign keys on.
    fn music_database() -> Connection {
        migrated_with(&crate::test_support::music_modules())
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
    fn a_fresh_database_holds_musics_tables_and_records_its_migrations_under_music() {
        let conn = music_database();

        for table in [
            "music_artists",
            "music_albums",
            "music_tracks",
            "music_track_artists",
            "music_playlists",
            "music_playlist_entries",
            "music_album_metadata",
            "music_artists_fts",
            "music_albums_fts",
            "music_tracks_fts",
            "music_tracks_search_text",
        ] {
            assert_eq!(count(&conn, table), 0, "{table}");
        }
        let recorded: Vec<(String, i64)> = conn
            .prepare(
                "SELECT module, version FROM schema_migrations WHERE module = 'music' \
                 ORDER BY version",
            )
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let music = |version| ("music".to_string(), version);
        assert_eq!(recorded, [music(1), music(2), music(3), music(4), music(5)]);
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

    fn insert_playlist(conn: &Connection, user_id: i64, name: &str) -> rusqlite::Result<i64> {
        conn.execute(
            "INSERT INTO music_playlists (user_id, name) VALUES (?1, ?2)",
            params![user_id, name],
        )?;
        Ok(conn.last_insert_rowid())
    }

    fn add_entry(
        conn: &Connection,
        playlist_id: i64,
        position: i64,
        track_id: i64,
    ) -> rusqlite::Result<usize> {
        conn.execute(
            "INSERT INTO music_playlist_entries (playlist_id, position, track_id) \
             VALUES (?1, ?2, ?3)",
            params![playlist_id, position, track_id],
        )
    }

    /// The tracks of `playlist_id`, in its order.
    fn entries(conn: &Connection, playlist_id: i64) -> Vec<i64> {
        conn.prepare(
            "SELECT track_id FROM music_playlist_entries WHERE playlist_id = ?1 \
             ORDER BY position",
        )
        .unwrap()
        .query_map([playlist_id], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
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
    fn removing_a_directory_takes_its_rows_and_playlist_places_and_the_artists_only_it_named() {
        let conn = music_database();
        let removed = insert_directory(&conn, "/music/a");
        let kept = insert_directory(&conn, "/music/b");
        let [band, solo, shared] = ["Band", "Solo", "Shared"].map(|n| insert_artist(&conn, n));
        let album = insert_album(&conn, removed, "gone", Some(band)).unwrap();
        let track = insert_track(&conn, album, removed, "/music/a/1.flac");
        link_artist(&conn, track, solo, 0).unwrap();
        link_artist(&conn, track, shared, 1).unwrap();
        let other_album = insert_album(&conn, kept, "kept", None).unwrap();
        let other_track = insert_track(&conn, other_album, kept, "/music/b/1.flac");
        link_artist(&conn, other_track, shared, 0).unwrap();
        let alice = insert_user(&conn, "alice");
        let playlist = insert_playlist(&conn, alice, "Mixed").unwrap();
        add_entry(&conn, playlist, 0, track).unwrap();
        add_entry(&conn, playlist, 1, other_track).unwrap();

        music_module().removing_directory(&conn, removed).unwrap();

        assert_eq!(ids(&conn, "music_tracks"), [other_track]);
        assert_eq!(ids(&conn, "music_albums"), [other_album]);
        assert_eq!(ids(&conn, "music_artists"), [shared]);
        assert_eq!(entries(&conn, playlist), [other_track]);
        conn.execute("DELETE FROM directories WHERE id = ?1", [removed])
            .unwrap();
    }

    #[test]
    fn removing_a_directory_without_music_changes_nothing() {
        let (conn, tracks) = with_tracks(1);
        let empty = insert_directory(&conn, "/elsewhere");
        insert_artist(&conn, "Unnamed");

        music_module().removing_directory(&conn, empty).unwrap();

        assert_eq!(ids(&conn, "music_tracks"), tracks);
        assert_eq!(count(&conn, "music_albums"), 1);
        assert_eq!(
            count(&conn, "music_artists"),
            1,
            "only an artist it named would go"
        );
    }

    /// A database with one album of `count` tracks, and their ids.
    fn with_tracks(count: usize) -> (Connection, Vec<i64>) {
        let conn = music_database();
        let directory = insert_directory(&conn, "/music");
        let album = insert_album(&conn, directory, "mezzanine", None).unwrap();
        let tracks = (1..=count)
            .map(|n| insert_track(&conn, album, directory, &format!("/music/{n}.flac")))
            .collect();
        (conn, tracks)
    }

    #[test]
    fn deleting_a_user_deletes_their_playlists_with_their_entries_and_keeps_anothers() {
        let (conn, tracks) = with_tracks(1);
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        let alices = insert_playlist(&conn, alice, "Late night").unwrap();
        let bobs = insert_playlist(&conn, bob, "Late night").unwrap();
        add_entry(&conn, alices, 0, tracks[0]).unwrap();
        add_entry(&conn, bobs, 0, tracks[0]).unwrap();

        conn.execute("DELETE FROM users WHERE id = ?1", [alice])
            .unwrap();

        let left: Vec<i64> = conn
            .prepare("SELECT id FROM music_playlists")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(left, [bobs]);
        assert!(entries(&conn, alices).is_empty());
        assert_eq!(entries(&conn, bobs), [tracks[0]]);
        assert_eq!(count(&conn, "music_tracks"), 1, "the track stays");
    }

    #[test]
    fn deleting_a_playlist_deletes_its_entries_and_a_track_its_entries_in_every_playlist() {
        let (conn, tracks) = with_tracks(2);
        let alice = insert_user(&conn, "alice");
        let first = insert_playlist(&conn, alice, "One").unwrap();
        let second = insert_playlist(&conn, alice, "Two").unwrap();
        for playlist in [first, second] {
            add_entry(&conn, playlist, 0, tracks[0]).unwrap();
            add_entry(&conn, playlist, 1, tracks[1]).unwrap();
        }

        conn.execute("DELETE FROM music_tracks WHERE id = ?1", [tracks[0]])
            .unwrap();

        assert_eq!(entries(&conn, first), [tracks[1]]);
        assert_eq!(entries(&conn, second), [tracks[1]]);

        conn.execute("DELETE FROM music_playlists WHERE id = ?1", [first])
            .unwrap();

        assert!(entries(&conn, first).is_empty());
        assert_eq!(entries(&conn, second), [tracks[1]]);
    }

    #[test]
    fn a_playlists_entries_come_in_their_order_one_to_a_place_a_track_more_than_once() {
        let (conn, tracks) = with_tracks(2);
        let alice = insert_user(&conn, "alice");
        let playlist = insert_playlist(&conn, alice, "Workout").unwrap();
        add_entry(&conn, playlist, 2, tracks[0]).unwrap();
        add_entry(&conn, playlist, 0, tracks[1]).unwrap();
        add_entry(&conn, playlist, 1, tracks[0]).unwrap();

        assert!(
            add_entry(&conn, playlist, 1, tracks[1]).is_err(),
            "place taken"
        );
        assert!(add_entry(&conn, playlist, -1, tracks[1]).is_err());
        assert_eq!(entries(&conn, playlist), [tracks[1], tracks[0], tracks[0]]);
    }

    #[test]
    fn a_users_playlists_may_share_a_name() {
        let conn = music_database();
        let alice = insert_user(&conn, "alice");

        insert_playlist(&conn, alice, "Mix").unwrap();
        insert_playlist(&conn, alice, "Mix").unwrap();

        assert_eq!(count(&conn, "music_playlists"), 2);
    }

    #[test]
    fn a_playlist_needs_a_known_user_and_an_entry_a_known_playlist_and_track() {
        let (conn, tracks) = with_tracks(1);
        let alice = insert_user(&conn, "alice");
        let playlist = insert_playlist(&conn, alice, "Mix").unwrap();

        assert!(
            insert_playlist(&conn, alice + 1, "Mix").is_err(),
            "no such user"
        );
        assert!(
            add_entry(&conn, playlist + 1, 0, tracks[0]).is_err(),
            "no such playlist"
        );
        assert!(
            add_entry(&conn, playlist, 0, tracks[0] + 1).is_err(),
            "no such track"
        );
        assert!(entries(&conn, playlist).is_empty());
    }
}
