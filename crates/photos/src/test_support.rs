//! Photos' test fixtures: a database with photos' tables, a photo library's directory, the core's
//! scan with photos registered, and pictures with an EXIF block of their own.

use std::{fs, io::Cursor, path::Path, path::PathBuf, sync::Arc, time::SystemTime};

use axum::{http::StatusCode, Router};
use exif::{experimental::Writer, Field, In, Rational, Tag, Value};
use image::{
    codecs::{jpeg::JpegEncoder, png::PngEncoder, webp::WebPEncoder},
    ExtendedColorType, ImageEncoder,
};
use rusqlite::{params, types::FromSql};

use crate::photos_module::PhotosModule;
use bookserver_core::{
    data_models::{
        models::{Directory, LibraryMetadata, LibraryType},
        scan_model::{ScanProgress, ScanReport, ScanScope},
    },
    db::Database,
    error_types::AppErrors,
    modules::{Module, ModuleSwitches, Modules},
    routes::email_helper::Mailer,
    scanner::{cover_image_retriever::Covers, heartbeat::Heartbeat, scan},
    test_support::{authorized, call, json, TempDatabase, TempDir},
};

/// An upright HEIC of 64 by 48 without EXIF, made from a generated picture.
pub const PLAIN_HEIC: &[u8] = include_bytes!("../tests/fixtures/plain.heic");
/// The same picture turned by 90°, its EXIF made up: a camera, a date and a place.
pub const TURNED_HEIC: &[u8] = include_bytes!("../tests/fixtures/turned.heic");

/// Photos alone.
pub fn photos_modules() -> Modules {
    Modules::new(vec![Arc::new(PhotosModule::default())]).expect("photos registers")
}

/// A temp-file database migrated with the core's and photos' migrations.
pub fn photos_database() -> TempDatabase {
    TempDatabase::open_with(&photos_modules())
}

/// `dir`'s folder, made and canonical: a directory's path as the core stores it.
pub fn root(dir: &TempDir) -> PathBuf {
    fs::create_dir_all(dir.path()).unwrap();
    fs::canonicalize(dir.path()).unwrap()
}

/// A photo library of its own holding a scanned directory row for `folder`; answers the
/// directory's id.
pub fn add_photo_directory(db: &Database, folder: &Path) -> i64 {
    let library_id = db
        .insert(&LibraryMetadata {
            name: folder.to_string_lossy().into_owned(),
            library_type: LibraryType::Photos,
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

/// The core's scan of `scope`, photos registered. It reads one photo at a time.
pub fn scan_with_photos(
    db: &Database,
    scope: &ScanScope,
    heartbeat: &Heartbeat,
    progress: &mut dyn FnMut(ScanProgress),
) -> Result<ScanReport, AppErrors> {
    scan_with_threads(1, db, scope, heartbeat, progress)
}

/// [`scan_with_photos`], reading up to `threads` photos at once.
pub fn scan_with_threads(
    threads: usize,
    db: &Database,
    scope: &ScanScope,
    heartbeat: &Heartbeat,
    progress: &mut dyn FnMut(ScanProgress),
) -> Result<ScanReport, AppErrors> {
    let covers = Covers::unmade(db.folder().join("covers"));
    scan::scan(
        db,
        &covers,
        &Modules::new(vec![Arc::new(PhotosModule::new(threads))]).expect("photos registers"),
        &ModuleSwitches::default(),
        scope,
        heartbeat,
        progress,
    )
}

/// A scan of every directory that must succeed.
pub fn scan_all(db: &Database) -> ScanReport {
    scan_with_photos(db, &ScanScope::All, &Heartbeat::default(), &mut |_| {}).unwrap()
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

/// An EXIF text field.
pub fn text(tag: Tag, text: &str) -> Field {
    Field {
        tag,
        ifd_num: In::PRIMARY,
        value: Value::Ascii(vec![text.as_bytes().to_vec()]),
    }
}

pub fn orientation(turn: u16) -> Field {
    Field {
        tag: Tag::Orientation,
        ifd_num: In::PRIMARY,
        value: Value::Short(vec![turn]),
    }
}

/// A latitude or a longitude, as `tag` says.
pub fn degrees(tag: Tag, degrees: u32) -> Field {
    let value = [degrees, 30, 0].map(|num| Rational { num, denom: 1 });
    Field {
        tag,
        ifd_num: In::PRIMARY,
        value: Value::Rational(value.to_vec()),
    }
}

/// An EXIF block of `fields`.
pub fn exif_block(fields: &[Field]) -> Vec<u8> {
    let mut writer = Writer::new();
    for field in fields {
        writer.push_field(field);
    }
    let mut block = Cursor::new(Vec::new());
    writer.write(&mut block, false).unwrap();
    block.into_inner()
}

fn encoded(mut encoder: impl ImageEncoder, width: u32, height: u32, exif: Option<Vec<u8>>) {
    if let Some(block) = exif {
        encoder.set_exif_metadata(block).unwrap();
    }
    let pixels = vec![90; (width * height * 3) as usize];
    encoder
        .write_image(&pixels, width, height, ExtendedColorType::Rgb8)
        .unwrap();
}

/// A JPEG of this size, its EXIF block `exif`.
pub fn jpeg_with(width: u32, height: u32, exif: Vec<u8>) -> Vec<u8> {
    let mut bytes = Vec::new();
    encoded(JpegEncoder::new(&mut bytes), width, height, Some(exif));
    bytes
}

pub fn png_with(width: u32, height: u32, exif: Vec<u8>) -> Vec<u8> {
    let mut bytes = Vec::new();
    encoded(PngEncoder::new(&mut bytes), width, height, Some(exif));
    bytes
}

pub fn webp_with(width: u32, height: u32, exif: Vec<u8>) -> Vec<u8> {
    let mut bytes = Vec::new();
    let encoder = WebPEncoder::new_lossless(&mut bytes);
    encoded(encoder, width, height, Some(exif));
    bytes
}

/// A JPEG of this size without EXIF. Each size has contents of its own.
pub fn jpeg(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    encoded(JpegEncoder::new(&mut bytes), width, height, None);
    bytes
}

/// A JPEG whose header claims this size, whatever its few bytes could hold.
pub fn jpeg_claiming(width: u16, height: u16) -> Vec<u8> {
    let mut bytes = jpeg(8, 8);
    let frame = bytes
        .windows(2)
        .position(|marker| marker == [0xff, 0xc0])
        .expect("a frame header");
    bytes[frame + 5..frame + 7].copy_from_slice(&height.to_be_bytes());
    bytes[frame + 7..frame + 9].copy_from_slice(&width.to_be_bytes());
    bytes
}

/// Photos' routes alone, mounted under `/api/v1/photos` as the server mounts them.
pub fn photos_app(temp: &TempDatabase) -> Router {
    let routes = PhotosModule::default().router(&temp.core_state(Mailer::Disabled));
    Router::new().nest("/api/v1/photos", routes)
}

/// What `GET /api/v1/photos<uri>` answers the session `token`.
pub async fn get(app: &Router, token: &str, uri: &str) -> (StatusCode, serde_json::Value) {
    let uri = format!("/api/v1/photos{uri}");
    let (status, _, body) = call(app, authorized("GET", &uri, token, None)).await;
    (status, json(&body))
}

/// A library `name` of `library_type`; answers its id.
pub fn insert_library(temp: &TempDatabase, name: &str, library_type: &str) -> i64 {
    inserted(
        temp,
        "INSERT INTO library (library_name, library_type) VALUES (?1, ?2)",
        params![name, library_type],
    )
}

pub fn insert_directory(temp: &TempDatabase, path: &str, library: Option<i64>) -> i64 {
    inserted(
        temp,
        "INSERT INTO directories (path, library_id) VALUES (?1, ?2)",
        params![path, library],
    )
}

pub fn insert_album(temp: &TempDatabase, directory: i64, path: &str, parent: Option<i64>) -> i64 {
    inserted(
        temp,
        "INSERT INTO photos_albums (directory_id, path, parent_id) VALUES (?1, ?2, ?3)",
        params![directory, path, parent],
    )
}

/// A photo at `path` of 40 by 30 pixels in `album`, its hash its path's last part.
pub fn insert_photo(
    temp: &TempDatabase,
    album: i64,
    path: &str,
    format: &str,
    taken_at: &str,
) -> i64 {
    inserted(
        temp,
        "INSERT INTO photos_items (album_id, directory_id, file_path, format, taken_at, width, \
         height, camera, has_location, file_hash) \
         SELECT id, directory_id, ?2, ?3, ?4, 40, 30, 'Testmaker', 1, ?5 \
         FROM photos_albums WHERE id = ?1",
        params![
            album,
            path,
            format,
            taken_at,
            Path::new(path).file_name().unwrap().to_str()
        ],
    )
}

fn inserted(temp: &TempDatabase, statement: &str, values: impl rusqlite::Params) -> i64 {
    temp.db
        .setup_new_transaction(|conn| {
            assert_eq!(conn.execute(statement, values).unwrap(), 1);
            Ok(conn.last_insert_rowid())
        })
        .unwrap()
}
