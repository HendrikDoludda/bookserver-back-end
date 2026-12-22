//! Music's test fixtures: a database with music's tables, a music library's directory, the core's
//! scan with music registered, music's routes and rows written as a scan writes them.

use std::{
    path::Path,
    sync::{Arc, OnceLock},
    time::SystemTime,
};

use axum::Router;
use rusqlite::{params, types::FromSql, Connection};

use crate::{metadata::MusicMetadata, music_module::MusicModule};
use bookserver_core::{
    data_models::{
        models::{Directory, LibraryMetadata, LibraryType},
        scan_model::{ScanProgress, ScanReport, ScanScope},
    },
    db::Database,
    error_types::AppErrors,
    modules::{Module, ModuleSwitches, Modules},
    providers::contact::Contact,
    routes::email_helper::Mailer,
    scanner::{cover_image_retriever::Covers, heartbeat::Heartbeat, scan},
    test_support::{add_session, insert_user, unix_now, TempDatabase},
};

/// Music as the server registers it, its MusicBrainz never asked: one is shared, so its clients
/// are built once.
pub fn music_module() -> MusicModule {
    static METADATA: OnceLock<MusicMetadata> = OnceLock::new();
    let metadata =
        METADATA.get_or_init(|| MusicMetadata::new(Contact::default()).expect("a client"));
    MusicModule::new(metadata.clone())
}

/// Music alone.
pub fn music_modules() -> Modules {
    Modules::new(vec![Arc::new(music_module())]).expect("music registers")
}

/// A temp-file database migrated with the core's and music's migrations.
pub fn music_database() -> TempDatabase {
    TempDatabase::open_with(&music_modules())
}

/// A music library of its own holding a scanned directory row for `folder`; answers the
/// directory's id.
pub fn add_music_directory(db: &Database, folder: &Path) -> i64 {
    let library_id = db
        .insert(&LibraryMetadata {
            name: folder.to_string_lossy().into_owned(),
            library_type: LibraryType::Music,
            description: None,
            is_sensitive: false,
        })
        .unwrap();
    db.insert(&Directory {
        path: folder.to_string_lossy().into_owned(),
        library_id: Some(library_id),
        scanned: true,
        created_at: SystemTime::now(),
    })
    .unwrap()
}

/// The core's scan of `scope`, music registered: how music's scanner tests run a scan.
pub fn scan_with_music(
    db: &Database,
    scope: &ScanScope,
    heartbeat: &Heartbeat,
    progress: &mut dyn FnMut(ScanProgress),
) -> Result<ScanReport, AppErrors> {
    let covers = Covers::unmade(db.folder().join("covers"));
    scan::scan(
        db,
        &covers,
        &music_modules(),
        &ModuleSwitches::default(),
        scope,
        heartbeat,
        progress,
    )
}

/// A scan of every directory that must succeed.
pub fn scan_all(db: &Database) -> ScanReport {
    scan_with_music(db, &ScanScope::All, &Heartbeat::default(), &mut |_| {}).unwrap()
}

/// The single column `statement` selects, of every row.
pub fn column<T: FromSql>(db: &Database, statement: &str) -> Vec<T> {
    db.read_now(|conn| {
        Ok(conn
            .prepare(statement)
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap())
    })
    .unwrap()
}

/// How many rows `table` holds.
pub fn count(db: &Database, table: &str) -> i64 {
    column(db, &format!("SELECT COUNT(*) FROM {table}"))[0]
}

/// Music's routes alone, mounted under `/api/v1/music` as the server mounts them.
pub fn music_app(temp: &TempDatabase) -> Router {
    let routes = music_module().router(&temp.core_state(Mailer::Disabled));
    Router::new().nest("/api/v1/music", routes)
}

/// As [`music_app`], MusicBrainz and the bulk pass `metadata`'s.
pub fn music_app_with(temp: &TempDatabase, metadata: MusicMetadata) -> Router {
    let routes = MusicModule::new(metadata).router(&temp.core_state(Mailer::Disabled));
    Router::new().nest("/api/v1/music", routes)
}

/// A user `name` with a live session whose token is their name; answers their id.
pub fn signed_in(temp: &TempDatabase, name: &'static str) -> i64 {
    let user = temp
        .db
        .setup_new_transaction(move |conn| Ok(insert_user(conn, name)))
        .unwrap();
    add_session(
        temp,
        user,
        "d1",
        name,
        &format!("{name}-refresh"),
        unix_now() + 600,
    );
    user
}

fn inserted(conn: &Connection, statement: &str, values: impl rusqlite::Params) -> i64 {
    conn.execute(statement, values).unwrap();
    conn.last_insert_rowid()
}

/// A library `name` of `library_type` with a directory at `path`: answers both ids.
pub fn library_with_directory(
    conn: &Connection,
    name: &str,
    library_type: &str,
    path: &str,
) -> (i64, i64) {
    let library = inserted(
        conn,
        "INSERT INTO library (library_name, library_type) VALUES (?1, ?2)",
        [name, library_type],
    );
    let directory = inserted(
        conn,
        "INSERT INTO directories (path, library_id) VALUES (?1, ?2)",
        params![path, library],
    );
    (library, directory)
}

pub fn artist(conn: &Connection, name: &str) -> i64 {
    inserted(
        conn,
        "INSERT INTO music_artists (name, match_key) VALUES (?1, lower(?1))",
        [name],
    )
}

/// An album as a scan stores one: in `directory`, titled `title`.
pub struct AlbumRow<'a> {
    pub directory: i64,
    pub title: &'a str,
    pub album_artist: Option<i64>,
    pub year: Option<i64>,
    pub cover: Option<&'a str>,
}

pub fn album(conn: &Connection, row: AlbumRow) -> i64 {
    inserted(
        conn,
        "INSERT INTO music_albums (directory_id, title, album_artist_id, match_key, year, \
         cover_image) VALUES (?1, ?2, ?3, ?2, ?4, ?5)",
        params![
            row.directory,
            row.title,
            row.album_artist,
            row.year,
            row.cover
        ],
    )
}

/// A track as a scan stores one: of `album` in `directory`, its file at `file_path`, its
/// `artists` in order.
pub struct TrackRow<'a> {
    pub album: i64,
    pub directory: i64,
    pub file_path: &'a str,
    pub title: &'a str,
    pub disc: Option<i64>,
    pub number: Option<i64>,
    pub duration_ms: Option<i64>,
    pub artists: &'a [i64],
}

pub fn track(conn: &Connection, row: TrackRow) -> i64 {
    let id = inserted(
        conn,
        "INSERT INTO music_tracks (album_id, directory_id, file_path, title, disc_number, \
         track_number, duration_ms, file_hash) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'hash')",
        params![
            row.album,
            row.directory,
            row.file_path,
            row.title,
            row.disc,
            row.number,
            row.duration_ms
        ],
    );
    for (position, artist) in row.artists.iter().enumerate() {
        conn.execute(
            "INSERT INTO music_track_artists (track_id, artist_id, position) VALUES (?1, ?2, ?3)",
            params![id, artist, position as i64],
        )
        .unwrap();
    }
    id
}
