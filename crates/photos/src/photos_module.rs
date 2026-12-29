//! Photos as a module of the core: the libraries of photos.

use axum::{routing::get, Router};

use crate::{
    routes::api_caller::{
        get_album, get_album_photos, get_library_albums, get_library_months, get_library_photos,
        get_photo, get_photo_file, get_photo_thumbnail,
    },
    scanner::photo_scanner,
};
use bookserver_core::{
    app_state::CoreState,
    data_models::scan_model::{ScanProgress, ScanReport},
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

/// Photos' part of the server.
#[derive(Default)]
pub struct PhotosModule {
    scan_threads: usize,
}

impl PhotosModule {
    /// Photos, a scan reading up to `scan_threads` of them at once; the default reads one.
    pub fn new(scan_threads: usize) -> Self {
        PhotosModule { scan_threads }
    }
}

/// Photos' migrations, numbered from 1; an applied one is never edited.
const MIGRATIONS: &[Migration] = &[Migration {
    version: 1,
    name: "library",
    sql: include_str!("../migrations/0001_library.sql"),
    step: None,
}];

/// Photos' routes, as the core nests them under `/api/v1/photos`.
fn photo_routes() -> Router<CoreState> {
    Router::new()
        .route("/libraries/{id}/months", get(get_library_months))
        .route("/libraries/{id}/items", get(get_library_photos))
        .route("/libraries/{id}/albums", get(get_library_albums))
        .route("/albums/{id}", get(get_album))
        .route("/albums/{id}/items", get(get_album_photos))
        .route("/items/{id}", get(get_photo))
        .route("/items/{id}/thumbnail", get(get_photo_thumbnail))
        .route("/items/{id}/file", get(get_photo_file))
}

impl Module for PhotosModule {
    fn id(&self) -> ModuleId {
        ModuleId::Photos
    }

    fn library_types(&self) -> &'static [LibraryType] {
        &[LibraryType::Photos]
    }

    fn router(&self, core: &CoreState) -> Router {
        photo_routes().with_state(core.clone())
    }

    fn scanner(&self) -> Option<&dyn Scanner> {
        Some(self)
    }

    fn migrations(&self) -> &'static [Migration] {
        MIGRATIONS
    }
}

impl Scanner for PhotosModule {
    fn scan(
        &self,
        db: &Database,
        _covers: &Covers,
        targets: &[ScanTarget],
        // Every photo lies in a directory, so a full scan finds none outside them to delete.
        _full: bool,
        heartbeat: &Heartbeat,
        progress: &mut dyn FnMut(ScanProgress),
    ) -> Result<ScanReport, AppErrors> {
        photo_scanner::scan(db, targets, self.scan_threads, heartbeat, progress)
    }
}

#[cfg(test)]
mod tests {
    use bookserver_core::test_support::migrated_with;
    use rusqlite::{params, Connection};

    use super::*;
    use crate::test_support::photos_modules;

    /// A database migrated with the core's and photos' migrations, foreign keys on.
    fn photos_database() -> Connection {
        migrated_with(&photos_modules())
    }

    fn insert_directory(conn: &Connection, path: &str) -> i64 {
        conn.execute("INSERT INTO directories (path) VALUES (?1)", [path])
            .unwrap();
        conn.last_insert_rowid()
    }

    fn insert_album(
        conn: &Connection,
        directory_id: i64,
        path: &str,
        parent_id: Option<i64>,
    ) -> rusqlite::Result<i64> {
        conn.execute(
            "INSERT INTO photos_albums (directory_id, path, parent_id) VALUES (?1, ?2, ?3)",
            params![directory_id, path, parent_id],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// The columns of a photo its table checks, as a sound one has them.
    struct Checked {
        format: &'static str,
        taken_at: &'static str,
        width: i64,
        height: i64,
        has_location: i64,
    }

    const SOUND: Checked = Checked {
        format: "jpeg",
        taken_at: "2024-05-01T10:00:00",
        width: 4032,
        height: 3024,
        has_location: 0,
    };

    fn insert_checked(
        conn: &Connection,
        album_id: i64,
        directory_id: i64,
        path: &str,
        checked: &Checked,
    ) -> rusqlite::Result<i64> {
        conn.execute(
            "INSERT INTO photos_items (album_id, directory_id, file_path, format, taken_at, \
             width, height, has_location, file_hash) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'hash')",
            params![
                album_id,
                directory_id,
                path,
                checked.format,
                checked.taken_at,
                checked.width,
                checked.height,
                checked.has_location
            ],
        )?;
        Ok(conn.last_insert_rowid())
    }

    fn insert_photo(
        conn: &Connection,
        album_id: i64,
        directory_id: i64,
        path: &str,
    ) -> rusqlite::Result<i64> {
        insert_checked(conn, album_id, directory_id, path, &SOUND)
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
    fn photos_owns_photo_libraries_alone() {
        let modules = photos_modules();

        for library_type in LibraryType::ALL {
            let owner = modules.owner_of(library_type).map(|module| module.id());
            let expected = (library_type == LibraryType::Photos).then_some(ModuleId::Photos);
            assert_eq!(owner, expected, "{library_type:?}");
        }
    }

    #[test]
    fn a_fresh_database_holds_photos_tables_and_records_the_migration_under_photos() {
        let conn = photos_database();

        for table in ["photos_albums", "photos_items"] {
            assert!(ids(&conn, table).is_empty(), "{table}");
        }
        let recorded: Vec<i64> = conn
            .prepare("SELECT version FROM schema_migrations WHERE module = 'photos'")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(recorded, [1]);
    }

    #[test]
    fn removing_a_directory_removes_its_nested_albums_and_photos_and_no_others() {
        let conn = photos_database();
        let removed = insert_directory(&conn, "/photos/a");
        let kept = insert_directory(&conn, "/photos/b");
        let trips = insert_album(&conn, removed, "/photos/a/Trips", None).unwrap();
        let rome = insert_album(&conn, removed, "/photos/a/Trips/Rome", Some(trips)).unwrap();
        insert_photo(&conn, trips, removed, "/photos/a/Trips/1.jpg").unwrap();
        insert_photo(&conn, rome, removed, "/photos/a/Trips/Rome/1.jpg").unwrap();
        let other = insert_album(&conn, kept, "/photos/b/Home", None).unwrap();
        let photo = insert_photo(&conn, other, kept, "/photos/b/Home/1.jpg").unwrap();

        conn.execute("DELETE FROM directories WHERE id = ?1", [removed])
            .unwrap();

        assert_eq!(ids(&conn, "photos_albums"), [other]);
        assert_eq!(ids(&conn, "photos_items"), [photo]);
    }

    #[test]
    fn an_album_that_still_holds_a_photo_or_an_album_cant_be_deleted() {
        let conn = photos_database();
        let directory = insert_directory(&conn, "/photos");
        let trips = insert_album(&conn, directory, "/photos/Trips", None).unwrap();
        let rome = insert_album(&conn, directory, "/photos/Trips/Rome", Some(trips)).unwrap();
        let photo = insert_photo(&conn, rome, directory, "/photos/Trips/Rome/1.jpg").unwrap();
        let delete = |album: i64| conn.execute("DELETE FROM photos_albums WHERE id = ?1", [album]);

        assert!(delete(trips).is_err(), "it holds an album");
        assert!(delete(rome).is_err(), "it holds a photo");

        conn.execute("DELETE FROM photos_items WHERE id = ?1", [photo])
            .unwrap();
        assert_eq!(delete(rome), Ok(1));
        assert_eq!(delete(trips), Ok(1), "empty once its album went");
    }

    #[test]
    fn a_path_is_stored_once() {
        let conn = photos_database();
        let directory = insert_directory(&conn, "/photos");
        let album = insert_album(&conn, directory, "/photos/Trips", None).unwrap();
        insert_photo(&conn, album, directory, "/photos/Trips/1.jpg").unwrap();

        assert!(insert_album(&conn, directory, "/photos/Trips", None).is_err());
        assert!(insert_photo(&conn, album, directory, "/photos/Trips/1.jpg").is_err());
        assert!(insert_photo(&conn, album, directory, "/photos/Trips/2.jpg").is_ok());
    }

    #[test]
    fn a_photo_lies_in_a_known_album_and_directory() {
        let conn = photos_database();
        let directory = insert_directory(&conn, "/photos");
        let album = insert_album(&conn, directory, "/photos/Trips", None).unwrap();

        assert!(insert_photo(&conn, album + 1, directory, "/photos/1.jpg").is_err());
        assert!(insert_photo(&conn, album, directory + 1, "/photos/1.jpg").is_err());
        assert!(insert_photo(&conn, album, directory, "/photos/1.jpg").is_ok());
    }

    #[test]
    fn a_photo_takes_each_format_the_scan_reads() {
        let conn = photos_database();
        let directory = insert_directory(&conn, "/photos");
        let album = insert_album(&conn, directory, "/photos", None).unwrap();

        for format in ["jpeg", "png", "webp", "gif", "heic"] {
            let checked = Checked { format, ..SOUND };
            let stored = insert_checked(&conn, album, directory, format, &checked);
            assert!(stored.is_ok(), "{format}: {stored:?}");
        }
    }

    #[test]
    fn a_photo_refuses_an_unknown_format_an_empty_size_and_a_date_in_another_form() {
        let conn = photos_database();
        let directory = insert_directory(&conn, "/photos");
        let album = insert_album(&conn, directory, "/photos", None).unwrap();
        let dated = |taken_at| Checked { taken_at, ..SOUND };

        for (wrong, checked) in [
            (
                "format",
                Checked {
                    format: "raw",
                    ..SOUND
                },
            ),
            ("width", Checked { width: 0, ..SOUND }),
            ("height", Checked { height: 0, ..SOUND }),
            (
                "has_location",
                Checked {
                    has_location: 2,
                    ..SOUND
                },
            ),
            ("unix seconds", dated("1714557600")),
            ("EXIF's form", dated("2024:05:01 10:00:00")),
            ("a time zone", dated("2024-05-01T10:00:00Z")),
        ] {
            let stored = insert_checked(&conn, album, directory, "/photos/1.jpg", &checked);
            let refused = stored.expect_err(wrong).to_string();
            assert!(refused.contains("CHECK"), "{wrong}: {refused}");
        }
    }
}
