//! Video's test fixtures: a schema with video's tables, and rows to put in them.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, SystemTime},
};

use axum::{
    body::to_bytes,
    http::{header::LOCATION, StatusCode},
    response::IntoResponse,
    Router,
};
use image::ImageFormat;
use rusqlite::{types::ValueRef, Connection};
use serde_json::{json, Value};
use tower::ServiceExt;

use crate::{
    database_related_scripts::db_video,
    metadata::VideoMetadata,
    routes::watch_rooms::WatchRooms,
    scanner::ffprobe::{stand_in, Ffprobe},
    video_models::{Container, Episode, Movie, Season, Show, VideoFile, Work},
    video_module::VideoModule,
};
use bookserver_core::{
    app_state::CoreState,
    data_models::scan_model::{ScanReport, ScanScope},
    database_related_scripts::db_providers,
    db::Database,
    models::{Directory, LibraryMetadata, LibraryType},
    modules::{Module, ModuleSwitches, Modules},
    providers::keys::ProviderKey,
    routes::email_helper::Mailer,
    scanner::{cover_image_retriever::Covers, heartbeat::Heartbeat, scan},
    test_support::{
        add_session, authorized, encoded_image, insert_user, migrated_with, test_provider_keys,
        unix_now, ProviderStub, TempDatabase, TempDir,
    },
};

/// Video alone.
pub fn video_modules() -> Modules {
    Modules::new(vec![Arc::new(VideoModule::new(
        WatchRooms::new(),
        VideoMetadata::offline(),
    ))])
    .expect("video registers")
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
    pub modules: Modules,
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
    let video = VideoModule::new(WatchRooms::new(), VideoMetadata::offline()).with_ffprobe(ffprobe);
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

/// Video's routes alone, mounted under `/api/v1` as the server mounts them.
pub fn video_app(temp: &TempDatabase) -> Router {
    video_app_asking(temp, VideoMetadata::offline())
}

/// As [`video_app`], looking up through `metadata`.
pub fn video_app_asking(temp: &TempDatabase, metadata: VideoMetadata) -> Router {
    let video = VideoModule::new(WatchRooms::new(), metadata);
    let core = CoreState {
        modules: video_modules(),
        ..temp.core_state(Mailer::Disabled)
    };
    Router::new().nest("/api/v1", video.router(&core))
}

/// A user `name` with a live session whose token is their name; answers their id.
pub fn signed_in(temp: &TempDatabase, name: &'static str) -> i64 {
    let user = temp
        .db
        .setup_new_transaction(move |conn| Ok(insert_user(conn, name)))
        .unwrap();
    let refresh = format!("{name}-refresh");
    add_session(temp, user, "d1", name, &refresh, unix_now() + 600);
    user
}

/// What `app` answers to `method` on `/api/v1/video{uri}` from the user `name`: its status and its
/// JSON, `Null` for no JSON.
pub async fn ask(
    app: &Router,
    name: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let request = authorized(method, &format!("/api/v1/video{uri}"), name, body);
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

/// The ids of the entries of `list`.
pub fn listed_ids(list: &Value) -> Vec<i64> {
    let entries = list.as_array().unwrap().iter();
    entries.map(|entry| entry["id"].as_i64().unwrap()).collect()
}

/// A library `name` of `library_type` with a directory at `path`: answers both ids.
pub fn library_with_directory(
    conn: &Connection,
    name: &str,
    library_type: &str,
    path: &str,
) -> (i64, i64) {
    conn.execute(
        "INSERT INTO library (library_name, library_type) VALUES (?1, ?2)",
        [name, library_type],
    )
    .unwrap();
    let library = conn.last_insert_rowid();
    let directory = insert_directory(conn, path);
    conn.execute(
        "UPDATE directories SET library_id = ?1 WHERE id = ?2",
        [library, directory],
    )
    .unwrap();
    (library, directory)
}

/// A movie of which only the title and the year are known, without a file.
pub fn movie(conn: &Connection, directory: i64, title: &str, year: Option<i64>) -> i64 {
    let row = Movie(Work {
        year,
        ..work(directory, title)
    });
    Database::insert_with_connection(conn, &row).unwrap()
}

pub fn show(conn: &Connection, directory: i64, title: &str, year: Option<i64>) -> i64 {
    let row = Show(Work {
        year,
        ..work(directory, title)
    });
    Database::insert_with_connection(conn, &row).unwrap()
}

pub fn season(conn: &Connection, show_id: i64, number: i64) -> i64 {
    let row = Season {
        show_id,
        number,
        poster_image: None,
        pictures_fingerprint: None,
    };
    Database::insert_with_connection(conn, &row).unwrap()
}

pub fn episode(conn: &Connection, season_id: i64, number: i64, title: Option<&str>) -> i64 {
    let row = Episode {
        season_id,
        number: Some(number),
        aired_on: None,
        title: title.map(str::to_string),
        still_image: None,
        pictures_fingerprint: None,
    };
    Database::insert_with_connection(conn, &row).unwrap()
}

/// A file at `path` that runs `duration_ms` and plays `movie`, when given.
pub fn file(
    conn: &Connection,
    directory: i64,
    path: &str,
    movie_id: Option<i64>,
    duration_ms: Option<i64>,
) -> i64 {
    let row = VideoFile {
        movie_id,
        duration_ms,
        ..sound_file(directory, path)
    };
    Database::insert_with_connection(conn, &row).unwrap()
}

/// A file of `episodes` that runs 100 minutes.
pub fn episodes_file(conn: &Connection, directory: i64, path: &str, episodes: &[i64]) -> i64 {
    let id = file(conn, directory, path, None, Some(6_000_000));
    db_video::set_episodes(conn, id, episodes).unwrap();
    id
}

/// A stand-in for TMDB or TVmaze: what it says of each address, by path and — where the language
/// matters — by `path?language`, or by the whole address. Anything else is a 404; every picture is
/// the same small JPEG.
pub struct SourceStub {
    pub stub: ProviderStub,
    answers: Arc<Mutex<HashMap<String, Value>>>,
    down: Arc<Mutex<Option<StatusCode>>>,
}

impl SourceStub {
    pub async fn start() -> Self {
        let answers: Arc<Mutex<HashMap<String, Value>>> = Arc::default();
        let down: Arc<Mutex<Option<StatusCode>>> = Arc::default();
        let (known, refusing) = (Arc::clone(&answers), Arc::clone(&down));
        let stub = ProviderStub::routing(move |uri| {
            if let Some(status) = *refusing.lock().unwrap() {
                return status.into_response();
            }
            let address = reqwest::Url::parse(&format!("http://source{uri}")).unwrap();
            let path = address.path();
            if path.starts_with("/t/p/") || path.starts_with("/uploads/") {
                return encoded_image(ImageFormat::Jpeg, 2, 3).into_response();
            }
            let language = address
                .query_pairs()
                .find(|(name, _)| name == "language")
                .map(|(_, language)| format!("{path}?{language}"))
                .unwrap_or_default();
            let known = known.lock().unwrap();
            let answer = known.get(uri).or_else(|| known.get(&language));
            match answer.or_else(|| known.get(path)) {
                Some(Value::String(address)) => {
                    (StatusCode::MOVED_PERMANENTLY, [(LOCATION, address)]).into_response()
                }
                Some(answer) => axum::Json(answer.clone()).into_response(),
                None => StatusCode::NOT_FOUND.into_response(),
            }
        })
        .await;
        SourceStub {
            stub,
            answers,
            down,
        }
    }

    /// Answers `answer` at `address` from now on; a text is an address it redirects to.
    pub fn says(&self, address: &str, answer: Value) -> &Self {
        self.answers
            .lock()
            .unwrap()
            .insert(address.to_string(), answer);
        self
    }

    /// Answers every request `status` from now on; `None` answers as before.
    pub fn refuse(&self, status: Option<StatusCode>) {
        *self.down.lock().unwrap() = status;
    }

    /// Video's metadata with this for TMDB, TVmaze out of reach.
    pub fn metadata(&self) -> VideoMetadata {
        VideoMetadata::at(&self.stub.url, test_provider_keys())
    }

    /// The paths asked for since this was last called, in order, without their queries.
    pub fn asked(&self) -> Vec<String> {
        self.stub
            .take_seen()
            .iter()
            .map(|request| request.uri.split('?').next().unwrap().to_string())
            .collect()
    }
}

/// Gives TMDB the key `key`.
pub fn set_tmdb_key(temp: &TempDatabase, key: &str) {
    let sealed = test_provider_keys()
        .seal("tmdb", &ProviderKey::new(key).unwrap())
        .unwrap();
    temp.db
        .setup_new_transaction(|conn| Ok(db_providers::keep_key(conn, "tmdb", &sealed, 1)?))
        .unwrap();
}

/// What TMDB answers to a search that finds `hits`, all of it on one page.
pub fn found(hits: &[Value]) -> Value {
    json!({ "page": 1, "total_pages": 1, "total_results": hits.len(), "results": hits })
}

/// A movie as a search finds it.
pub fn movie_hit(id: i64, title: &str, original: &str, released: &str) -> Value {
    json!({
        "id": id, "title": title, "original_title": original, "release_date": released,
        "overview": "A film.", "poster_path": "/hit.jpg", "popularity": 3.5
    })
}

/// What TMDB says of a movie, with all video keeps of it.
pub fn movie_answer(id: i64, title: &str) -> Value {
    json!({
        "id": id, "title": title, "original_title": title, "original_language": "en",
        "overview": format!("About {title}."), "tagline": "A tagline.",
        "release_date": "1995-12-15", "status": "Released",
        "vote_average": 7.9, "vote_count": 7000, "imdb_id": "tt0113277",
        "poster_path": format!("/poster{id}.jpg"), "backdrop_path": format!("/backdrop{id}.jpg"),
        "genres": [{ "id": 28, "name": "Action" }, { "id": 80, "name": "Crime" }],
        "production_companies": [{ "id": 508, "name": "Regency Enterprises" }],
        "credits": {
            "cast": [
                { "id": 380, "name": "Robert De Niro", "character": "Neil", "order": 1,
                  "profile_path": "/niro.jpg" },
                { "id": 1158, "name": "Al Pacino", "character": "Vincent", "order": 0,
                  "profile_path": "/pacino.jpg" }
            ],
            "crew": [
                { "id": 638, "name": "Michael Mann", "job": "Director", "profile_path": null },
                { "id": 638, "name": "Michael Mann", "job": "Writer", "profile_path": null },
                { "id": 99, "name": "Someone", "job": "Gaffer", "profile_path": null }
            ]
        },
        "release_dates": { "results": [
            { "iso_3166_1": "US", "release_dates": [{ "certification": "R" }] },
            { "iso_3166_1": "DE", "release_dates": [
                { "certification": "" }, { "certification": "16" }
            ] }
        ] },
        "translations": { "translations": [] }
    })
}

/// What TMDB says of a show of `seasons`, each with the day it began.
pub fn show_answer(id: i64, name: &str, seasons: &[(i64, &str)]) -> Value {
    json!({
        "id": id, "name": name, "original_name": name, "original_language": "en",
        "overview": format!("About {name}."), "tagline": "",
        "first_air_date": "2008-01-20", "last_air_date": "2013-09-29", "status": "Ended",
        "vote_average": 8.9, "vote_count": 12000,
        "poster_path": format!("/show{id}.jpg"), "backdrop_path": null,
        "genres": [{ "id": 18, "name": "Drama" }],
        "networks": [{ "id": 174, "name": "AMC" }],
        "created_by": [{ "id": 66633, "name": "Vince Gilligan", "profile_path": "/vince.jpg" }],
        "credits": { "cast": [], "crew": [] },
        "content_ratings": { "results": [{ "iso_3166_1": "US", "rating": "TV-MA" }] },
        "external_ids": { "imdb_id": "tt0903747", "tvdb_id": 81189 },
        "seasons": seasons.iter().map(|(number, day)| json!({
            "season_number": number, "air_date": day
        })).collect::<Vec<_>>()
    })
}

/// What TMDB says of the season `number`: episodes with their number, name, description and day.
pub fn season_answer(number: i64, episodes: &[(i64, &str, &str, &str)]) -> Value {
    json!({
        "season_number": number, "name": format!("Season {number}"), "overview": "",
        "poster_path": format!("/season{number}.jpg"), "air_date": "2008-01-20",
        "episodes": episodes.iter().map(|(number, name, overview, day)| json!({
            "episode_number": number, "name": name, "overview": overview, "air_date": day,
            "vote_average": 8.2, "vote_count": 40, "still_path": format!("/still{number}.jpg")
        })).collect::<Vec<_>>()
    })
}

/// What TVmaze answers to a search that finds `shows`.
pub fn tvmaze_found(shows: &[Value]) -> Value {
    shows
        .iter()
        .map(|show| json!({ "score": 0.9, "show": show }))
        .collect()
}

/// A show as TVmaze's search finds it.
pub fn tvmaze_hit(id: i64, name: &str, premiered: &str) -> Value {
    json!({
        "id": id, "name": name, "type": "Scripted", "language": "English", "genres": [],
        "status": "Ended", "premiered": premiered, "rating": { "average": null },
        "image": tvmaze_image(id), "summary": "<p>A <b>show</b>.</p>"
    })
}

fn tvmaze_image(id: i64) -> Value {
    let at = |size: &str| format!("https://static.tvmaze.com/uploads/images/{size}/0/{id}.jpg");
    json!({ "medium": at("medium_portrait"), "original": at("original_untouched") })
}

/// What TVmaze says of a show, with all video keeps of it; its seasons and episodes — season,
/// number, name and day — are embedded in the same answer.
pub fn tvmaze_show(id: i64, name: &str, episodes: &[(i64, Option<i64>, &str, &str)]) -> Value {
    let mut seasons: Vec<(i64, &str)> = Vec::new();
    for (season, _, _, day) in episodes {
        if seasons.iter().all(|(known, _)| known != season) {
            seasons.push((*season, day));
        }
    }
    json!({
        "id": id, "name": name, "type": "Scripted", "language": "English",
        "genres": ["Drama", "Crime", "Medical"], "status": "Ended",
        "premiered": "2008-01-20", "ended": "2013-09-29",
        "rating": { "average": 9.2 }, "weight": 100,
        "network": { "id": 20, "name": "AMC" }, "webChannel": null,
        "externals": { "tvrage": 18164, "thetvdb": 81189, "imdb": "tt0903747" },
        "image": tvmaze_image(id), "summary": format!("<p>About <b>{name}</b> &amp; more.</p>"),
        "_embedded": {
            "cast": [
                { "person": { "id": 1, "name": "Bryan Cranston", "image": tvmaze_image(101) },
                  "character": { "id": 5, "name": "Walter White" } },
                { "person": { "id": 1, "name": "Bryan Cranston", "image": tvmaze_image(101) },
                  "character": { "id": 6, "name": "Heisenberg" } },
                { "person": { "id": 2, "name": "Anna Gunn", "image": null },
                  "character": { "id": 7, "name": "Skyler White" } }
            ],
            "crew": [
                { "type": "Producer", "person": { "id": 9, "name": "Someone", "image": null } },
                { "type": "Creator", "person": { "id": 3, "name": "Vince Gilligan", "image": null } }
            ],
            "images": [
                { "type": "poster", "main": true,
                  "resolutions": { "original": { "url": tvmaze_image(id)["original"] } } },
                { "type": "background", "main": false,
                  "resolutions": { "original": { "url": tvmaze_image(102)["original"] } } }
            ],
            "seasons": seasons.iter().map(|(number, day)| json!({
                "id": number + 700, "number": number, "name": "", "premiereDate": day,
                "image": tvmaze_image(number + 200), "summary": null
            })).collect::<Vec<_>>(),
            "episodes": episodes.iter().map(|(season, number, name, day)| json!({
                "id": 1, "season": season, "number": number, "name": name, "type": "regular",
                "airdate": day, "rating": { "average": 8.2 }, "image": tvmaze_image(300),
                "summary": format!("<p>In {name}.</p>")
            })).collect::<Vec<_>>()
        }
    })
}
