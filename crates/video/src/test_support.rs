//! Video's test fixtures: a schema with video's tables, and rows to put in them.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, SystemTime},
};

use rusqlite::{types::ValueRef, Connection};
use serde_json::json;

use crate::{
    routes::watch_rooms::WatchRooms,
    scanner::ffprobe::{stand_in, Ffprobe},
    video_models::{Container, VideoFile, Work},
    video_module::VideoModule,
};
use bookserver_core::{
    data_models::scan_model::{ScanReport, ScanScope},
    db::Database,
    models::{Directory, LibraryMetadata, LibraryType},
    modules::{ModuleSwitches, Modules},
    scanner::{cover_image_retriever::Covers, heartbeat::Heartbeat, scan},
    test_support::{migrated_with, TempDatabase, TempDir},
};

/// Video alone.
pub fn video_modules() -> Modules {
    Modules::new(vec![Arc::new(VideoModule::new(WatchRooms::new()))]).expect("video registers")
}

/// An in-memory database with the core's and video's migrations, foreign keys on.
pub fn video_connection() -> Connection {
    migrated_with(&video_modules())
}

pub fn insert_directory(conn: &Connection, path: &str) -> i64 {
    conn.execute("INSERT INTO directories (path) VALUES (?1)", [path])
        .unwrap();
    conn.last_insert_rowid()
}

/// A movie's or show's row of which only the title is known.
pub fn work(directory_id: i64, title: &str) -> Work {
    Work {
        directory_id,
        title: title.to_string(),
        year: None,
        match_key: title.to_lowercase(),
        tmdb_id: None,
        tvdb_id: None,
        imdb_id: None,
        poster_image: None,
        backdrop_image: None,
        pictures_fingerprint: None,
    }
}

/// A file's row with everything its table needs.
pub fn sound_file(directory_id: i64, path: &str) -> VideoFile {
    VideoFile {
        directory_id,
        movie_id: None,
        file_path: path.to_string(),
        version: None,
        container: Container::Matroska,
        size: 1_000,
        duration_ms: Some(60_000),
        bitrate: Some(8_000),
        fingerprint: Some("1:2".to_string()),
        file_hash: "hash".to_string(),
    }
}

/// The ids in `table`, in order.
pub fn ids(conn: &Connection, table: &str) -> Vec<i64> {
    conn.prepare(&format!("SELECT id FROM {table} ORDER BY id"))
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// A folder scanned as a library of movies or of shows, and the database it is scanned into.
/// ffprobe is a stand-in, which takes every file for a film but one whose bytes are `broken`.
pub struct ScannedFolder {
    dir: TempDir,
    pub root: PathBuf,
    pub temp: TempDatabase,
    pub covers: Covers,
    pub directory: i64,
    asked: Arc<AtomicUsize>,
    modules: Modules,
}

impl ScannedFolder {
    pub fn of(library_type: LibraryType) -> Self {
        let asked = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&asked);
        let ffprobe = stand_in::answering(Duration::from_secs(20), move |path| {
            counted.fetch_add(1, Ordering::Relaxed);
            answer_for(path)
        });
        let modules = scanned_by(ffprobe);
        let temp = TempDatabase::open_with(&modules);
        let dir = TempDir::new();
        fs::create_dir_all(dir.path()).unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        ScannedFolder {
            directory: add_directory(&temp.db, &root, library_type),
            covers: Covers::unmade(temp.db.folder().join("covers")),
            dir,
            root,
            temp,
            asked,
            modules,
        }
    }

    pub fn write(&self, relative: &str, contents: impl AsRef<[u8]>) -> PathBuf {
        self.dir.write(relative, contents.as_ref());
        self.root.join(relative)
    }

    pub fn rename(&self, from: &str, to: &str) {
        let to = self.root.join(to);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::rename(self.root.join(from), to).unwrap();
    }

    pub fn remove(&self, relative: &str) {
        fs::remove_file(self.root.join(relative)).unwrap();
    }

    pub fn scan(&self) -> ScanReport {
        self.scan_by(&self.modules, &ScanScope::All)
    }

    /// A scan of the folders `relative` names alone.
    pub fn scan_folders(&self, relative: &[&str]) -> ScanReport {
        let folders = relative.iter().map(|folder| self.root.join(folder));
        self.scan_by(&self.modules, &ScanScope::Folders(folders.collect()))
    }

    pub fn scan_by(&self, modules: &Modules, scope: &ScanScope) -> ScanReport {
        scan::scan(
            &self.temp.db,
            &self.covers,
            modules,
            &ModuleSwitches::default(),
            scope,
            &Heartbeat::default(),
            &mut |_| {},
        )
        .unwrap()
    }

    /// How many videos ffprobe was asked about since this was last called.
    pub fn asked(&self) -> usize {
        self.asked.swap(0, Ordering::Relaxed)
    }

    /// Each row `query` answers, its columns as text joined by `|`, a NULL as `-`.
    pub fn rows(&self, query: &str) -> Vec<String> {
        self.temp
            .db
            .read_now(|conn| {
                let mut statement = conn.prepare(query).unwrap();
                let columns = statement.column_count();
                let rows = statement.query_map([], |row| {
                    let texts: Vec<String> = (0..columns)
                        .map(|at| match row.get_ref(at).unwrap() {
                            ValueRef::Null => "-".to_string(),
                            ValueRef::Integer(number) => number.to_string(),
                            ValueRef::Real(number) => number.to_string(),
                            ValueRef::Text(text) => String::from_utf8_lossy(text).into_owned(),
                            ValueRef::Blob(_) => panic!("video stores no blob"),
                        })
                        .collect();
                    Ok(texts.join("|"))
                });
                Ok(rows.unwrap().collect::<Result<_, _>>().unwrap())
            })
            .unwrap()
    }
}

/// Video alone, its scans reading through `ffprobe`.
pub fn scanned_by(ffprobe: Ffprobe) -> Modules {
    let video = VideoModule::new(WatchRooms::new()).with_ffprobe(ffprobe);
    Modules::new(vec![Arc::new(video)]).expect("video registers")
}

/// A library of `library_type` of its own holding a scanned directory for `folder`; answers the
/// directory's id.
pub fn add_directory(db: &Database, folder: &Path, library_type: LibraryType) -> i64 {
    let path = folder.to_string_lossy().into_owned();
    let library_id = db
        .insert(&LibraryMetadata {
            name: path.clone(),
            library_type,
            description: None,
            is_sensitive: false,
        })
        .unwrap();
    db.insert(&Directory {
        path,
        library_id: Some(library_id),
        scanned: true,
        created_at: SystemTime::now(),
    })
    .unwrap()
}

fn answer_for(path: &Path) -> Vec<u8> {
    let answer = match fs::read(path) {
        Ok(bytes) if bytes != b"broken" => json!({
            "format": { "format_name": "matroska,webm", "duration": "60.0", "bit_rate": "8000" },
            "streams": [
                { "index": 0, "codec_type": "video", "codec_name": "hevc" },
                { "index": 1, "codec_type": "audio", "codec_name": "aac" }
            ],
            "chapters": [{ "start_time": "0.0" }]
        }),
        _ => json!({ "error": { "string": "Invalid data found" } }),
    };
    answer.to_string().into_bytes()
}
