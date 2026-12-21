//! Music's models as the operation traits see them: each one's table and key, how a row reads and
//! how it is inserted, updated, searched and deleted.

use rusqlite::{params, Connection, Row};

use crate::music_models::{
    MusicAlbum, MusicAlbumColumns, MusicArtist, MusicArtistColumns, MusicPlaylist,
    MusicPlaylistColumns, MusicTrack, MusicTrackColumns,
};
use bookserver_core::{
    database_related_scripts::{
        db::logged,
        db_delete::Delete,
        db_from_row::FromRow,
        db_search::Search,
        db_update::Update,
        extract::Extract,
        insert::Insert,
        table::{Keyed, Table},
    },
    error_types::DatabaseError,
};

// === Tables and keys =========================================================

impl Table for MusicArtist {
    const TABLE: &'static str = "music_artists";
}

impl Keyed for MusicArtist {
    const KEY: &'static str = "id";
}

impl Table for MusicAlbum {
    const TABLE: &'static str = "music_albums";
}

impl Keyed for MusicAlbum {
    const KEY: &'static str = "id";
}

impl Table for MusicTrack {
    const TABLE: &'static str = "music_tracks";
}

impl Keyed for MusicTrack {
    const KEY: &'static str = "id";
}

impl Table for MusicPlaylist {
    const TABLE: &'static str = "music_playlists";
}

impl Keyed for MusicPlaylist {
    const KEY: &'static str = "id";
}

// === Rows read ===============================================================

impl FromRow for MusicArtist {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            name: row.get("name")?,
            match_key: row.get("match_key")?,
        })
    }
}

impl FromRow for MusicAlbum {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            directory_id: row.get("directory_id")?,
            title: row.get("title")?,
            album_artist_id: row.get("album_artist_id")?,
            match_key: row.get("match_key")?,
            year: row.get("year")?,
            cover_image: row.get("cover_image")?,
        })
    }
}

impl FromRow for MusicTrack {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            album_id: row.get("album_id")?,
            directory_id: row.get("directory_id")?,
            file_path: row.get("file_path")?,
            title: row.get("title")?,
            disc_number: row.get("disc_number")?,
            track_number: row.get("track_number")?,
            genres: row.get("genres")?,
            duration_ms: row.get("duration_ms")?,
            fingerprint: row.get("fingerprint")?,
            file_hash: row.get("file_hash")?,
        })
    }
}

impl FromRow for MusicPlaylist {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            user_id: row.get("user_id")?,
            name: row.get("name")?,
        })
    }
}

// === Rows read by key ========================================================

impl Extract for MusicArtist {
    const COLUMNS: &'static str = "id, name, match_key";
}

impl Extract for MusicAlbum {
    const COLUMNS: &'static str =
        "id, directory_id, title, album_artist_id, match_key, year, cover_image";
}

impl Extract for MusicTrack {
    const COLUMNS: &'static str = "id, album_id, directory_id, file_path, title, disc_number, \
        track_number, genres, duration_ms, fingerprint, file_hash";
}

impl Extract for MusicPlaylist {
    const COLUMNS: &'static str = "id, user_id, name";
}

// === Inserts =================================================================

impl Insert for MusicArtist {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO music_artists (name, match_key) VALUES (?1, ?2)";
        conn.execute(query, params![self.name, self.match_key])
            .map_err(logged(
                "inserting into",
                "music_artists",
                DatabaseError::InsertionFailure,
            ))?;
        Ok(conn.last_insert_rowid())
    }
}

impl Insert for MusicAlbum {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO music_albums (directory_id, title, album_artist_id, match_key, \
            year, cover_image) VALUES (?1, ?2, ?3, ?4, ?5, ?6)";
        let params = params![
            self.directory_id,
            self.title,
            self.album_artist_id,
            self.match_key,
            self.year,
            self.cover_image
        ];
        conn.execute(query, params).map_err(logged(
            "inserting into",
            "music_albums",
            DatabaseError::InsertionFailure,
        ))?;
        Ok(conn.last_insert_rowid())
    }
}

impl Insert for MusicTrack {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO music_tracks (album_id, directory_id, file_path, title, \
            disc_number, track_number, genres, duration_ms, fingerprint, file_hash) \
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)";
        let params = params![
            self.album_id,
            self.directory_id,
            self.file_path,
            self.title,
            self.disc_number,
            self.track_number,
            self.genres,
            self.duration_ms,
            self.fingerprint,
            self.file_hash
        ];
        conn.execute(query, params).map_err(logged(
            "inserting into",
            "music_tracks",
            DatabaseError::InsertionFailure,
        ))?;
        Ok(conn.last_insert_rowid())
    }
}

impl Insert for MusicPlaylist {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO music_playlists (user_id, name) VALUES (?1, ?2)";
        conn.execute(query, params![self.user_id, self.name])
            .map_err(logged(
                "inserting into",
                "music_playlists",
                DatabaseError::InsertionFailure,
            ))?;
        Ok(conn.last_insert_rowid())
    }
}

// === Updates, searches and deletes ===========================================

impl Update for MusicArtist {
    type Column = MusicArtistColumns;
}

impl Update for MusicAlbum {
    type Column = MusicAlbumColumns;
}

impl Update for MusicTrack {
    type Column = MusicTrackColumns;
}

impl Update for MusicPlaylist {
    type Column = MusicPlaylistColumns;
}

impl Search for MusicArtist {
    type Column = MusicArtistColumns;
}

impl Search for MusicAlbum {
    type Column = MusicAlbumColumns;
}

impl Search for MusicTrack {
    type Column = MusicTrackColumns;
}

impl Search for MusicPlaylist {
    type Column = MusicPlaylistColumns;
}

impl Delete for MusicArtist {
    type Column = MusicArtistColumns;
}

impl Delete for MusicAlbum {
    type Column = MusicAlbumColumns;
}

impl Delete for MusicTrack {
    type Column = MusicTrackColumns;
}

impl Delete for MusicPlaylist {
    type Column = MusicPlaylistColumns;
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::music_module::MusicModule;
    use bookserver_core::{
        database_related_scripts::db::Database,
        models::QuerySeparator,
        modules::Modules,
        test_support::{assert_tables_and_keys_in, insert_user, keyed, migrated_with},
    };

    fn music_database() -> Connection {
        migrated_with(&Modules::new(vec![Arc::new(MusicModule)]).unwrap())
    }

    fn insert_directory(conn: &Connection) -> i64 {
        conn.execute("INSERT INTO directories (path) VALUES ('/music')", [])
            .unwrap();
        conn.last_insert_rowid()
    }

    #[test]
    fn every_music_models_table_exists_and_its_key_is_the_tables_primary_key() {
        assert_tables_and_keys_in(
            &music_database(),
            &[
                keyed::<MusicArtist>(),
                keyed::<MusicAlbum>(),
                keyed::<MusicTrack>(),
                keyed::<MusicPlaylist>(),
            ],
        );
    }

    #[test]
    fn an_artist_an_album_and_a_track_read_back_as_inserted_and_by_any_column() {
        let conn = music_database();
        let directory_id = insert_directory(&conn);
        let artist = MusicArtist {
            name: "Björk".to_string(),
            match_key: "björk".to_string(),
        };
        let artist_id = Database::insert_with_connection(&conn, &artist).unwrap();
        let album = MusicAlbum {
            directory_id,
            title: "Homogenic".to_string(),
            album_artist_id: Some(artist_id),
            match_key: "artist\u{1f}björk\u{1f}homogenic".to_string(),
            year: Some(1997),
            cover_image: Some("abc.jpg".to_string()),
        };
        let album_id = Database::insert_with_connection(&conn, &album).unwrap();
        let track = MusicTrack {
            album_id,
            directory_id,
            file_path: "/music/Homogenic/01 Hunter.flac".to_string(),
            title: "Hunter".to_string(),
            disc_number: Some(1),
            track_number: Some(1),
            genres: Some("Electronic, Trip hop".to_string()),
            duration_ms: Some(255_000),
            fingerprint: Some("10:20".to_string()),
            file_hash: Some("hash".to_string()),
        };
        let track_id = Database::insert_with_connection(&conn, &track).unwrap();

        assert_eq!(
            Database::get_entry_with_connection::<MusicArtist>(&conn, artist_id).unwrap(),
            artist
        );
        assert_eq!(
            Database::get_entry_with_connection::<MusicAlbum>(&conn, album_id).unwrap(),
            album
        );
        assert_eq!(
            Database::get_entry_with_connection::<MusicTrack>(&conn, track_id).unwrap(),
            track
        );
        let found = Database::search_for_single_row_with_id_with_connection::<MusicAlbum>(
            &conn,
            &[MusicAlbumColumns::DirectoryId, MusicAlbumColumns::MatchKey],
            &[&directory_id, &album.match_key],
            QuerySeparator::And,
        )
        .unwrap()
        .unwrap();
        assert_eq!((found.id, found.data), (album_id, album));
        let found = Database::search_for_single_row_with_id_with_connection::<MusicTrack>(
            &conn,
            &[MusicTrackColumns::FilePath],
            &[&track.file_path],
            QuerySeparator::And,
        )
        .unwrap()
        .unwrap();
        assert_eq!(found.id, track_id);
    }

    #[test]
    fn a_playlist_reads_back_as_inserted_is_found_by_its_user_and_renamed() {
        let conn = music_database();
        let alice = insert_user(&conn, "alice");
        let playlist = MusicPlaylist {
            user_id: alice,
            name: "Mix".to_string(),
        };
        let id = Database::insert_with_connection(&conn, &playlist).unwrap();

        assert_eq!(
            Database::get_entry_with_connection::<MusicPlaylist>(&conn, id).unwrap(),
            playlist
        );
        let mine = Database::search_for_multiple_rows_with_id_with_connection::<MusicPlaylist>(
            &conn,
            &[MusicPlaylistColumns::UserId],
            &[&alice],
            QuerySeparator::And,
        )
        .unwrap();
        assert_eq!(mine.iter().map(|one| one.id).collect::<Vec<_>>(), [id]);
        Database::update_value_with_connection::<MusicPlaylist>(
            &conn,
            MusicPlaylistColumns::Name,
            &"Road trip",
            id,
        )
        .unwrap();
        let read = Database::get_entry_with_connection::<MusicPlaylist>(&conn, id).unwrap();
        assert_eq!(read.name, "Road trip");
    }

    #[test]
    fn a_tracks_columns_update_by_name() {
        let conn = music_database();
        let directory_id = insert_directory(&conn);
        conn.execute(
            "INSERT INTO music_albums (directory_id, title, match_key) VALUES (?1, 'A', 'a')",
            [directory_id],
        )
        .unwrap();
        let album_id = conn.last_insert_rowid();
        let track = MusicTrack {
            album_id,
            directory_id,
            file_path: "/music/a.mp3".to_string(),
            title: "a".to_string(),
            disc_number: None,
            track_number: None,
            genres: None,
            duration_ms: None,
            fingerprint: None,
            file_hash: None,
        };
        let id = Database::insert_with_connection(&conn, &track).unwrap();

        Database::update_multiple_values_with_connection::<MusicTrack>(
            &conn,
            &[
                MusicTrackColumns::Title,
                MusicTrackColumns::TrackNumber,
                MusicTrackColumns::Fingerprint,
            ],
            &[&"b", &3, &"1:2"],
            id,
        )
        .unwrap();

        let read = Database::get_entry_with_connection::<MusicTrack>(&conn, id).unwrap();
        assert_eq!(
            (read.title.as_str(), read.track_number, read.fingerprint),
            ("b", Some(3), Some("1:2".to_string()))
        );
    }
}
