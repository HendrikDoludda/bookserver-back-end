//! Video as a module of the core: the libraries of movies and of shows, and the watch rooms with
//! their state and routes.

use std::{collections::HashSet, sync::Arc};

use axum::{
    extract::FromRef,
    routing::{delete, get, patch, post, put},
    Router,
};
use rusqlite::Connection;
use serde_json::{Map, Value};

use crate::{
    conversion::sessions::Conversions,
    database_related_scripts::db_video,
    metadata::{bulk_pass, tmdb, tvmaze, VideoMetadata},
    routes::{
        api_caller::{
            browse::{
                get_episode, get_library_genres, get_library_movies, get_library_shows, get_movie,
                get_season_episodes, get_show, get_show_episodes, get_show_seasons, search_video,
            },
            conversion::{
                get_conversion_settings, get_conversions, get_part, get_playlist, get_stream_head,
                set_conversion_settings, start_playback, stop_conversion, stop_playback,
            },
            files::{
                get_episode_still, get_movie_backdrop, get_movie_poster, get_portrait,
                get_season_poster, get_show_backdrop, get_show_poster, get_subtitle_file,
                get_video_file,
            },
            metadata::{
                choose_movie_entry, choose_show_entry, forget_movie_entry, forget_show_entry,
                get_metadata_settings, get_movie_candidates, get_show_candidates, get_unmatched,
                scan_videos, set_metadata_settings, video_scan_status,
            },
            progress::{
                get_continue_watching, get_next_episode, set_episode_progress, set_movie_progress,
                set_season_progress, set_show_progress,
            },
            watch_rooms::{
                get_watch_room, join_watch_room, leave_watch_room, send_room_command,
                start_watch_room, watch_room_events,
            },
        },
        conversion::Playbacks,
        watch_rooms::WatchRooms,
    },
    scanner::{ffprobe::Ffprobe, video_scanner},
    uploads::VideoUploads,
    video_models::{Movie, Show},
};
use bookserver_core::{
    app_state::CoreState,
    data_models::scan_model::{ScanProgress, ScanReport},
    database_related_scripts::migrations::Migration,
    db::Database,
    error_types::{AppErrors, LibraryError},
    models::LibraryType,
    modules::{Module, ModuleId, Modules},
    providers::OfferedProvider,
    routes::uploads::Uploads,
    scanner::{
        cover_image_retriever::Covers,
        heartbeat::Heartbeat,
        scan::{ScanTarget, Scanner},
    },
};

/// The state of video's routes: the core's parts, the rooms, and what playbacks need.
#[derive(Clone)]
pub struct VideoState {
    pub core: CoreState,
    pub rooms: WatchRooms,
    pub metadata: VideoMetadata,
    pub playbacks: Playbacks,
}

impl FromRef<VideoState> for Arc<Database> {
    fn from_ref(state: &VideoState) -> Self {
        Arc::clone(&state.core.db)
    }
}

impl FromRef<VideoState> for Covers {
    fn from_ref(state: &VideoState) -> Self {
        state.core.covers.clone()
    }
}

impl FromRef<VideoState> for WatchRooms {
    fn from_ref(state: &VideoState) -> Self {
        state.rooms.clone()
    }
}

impl FromRef<VideoState> for VideoMetadata {
    fn from_ref(state: &VideoState) -> Self {
        state.metadata.clone()
    }
}

impl FromRef<VideoState> for Playbacks {
    fn from_ref(state: &VideoState) -> Self {
        state.playbacks.clone()
    }
}

impl FromRef<VideoState> for Modules {
    fn from_ref(state: &VideoState) -> Self {
        state.core.modules.clone()
    }
}

fn video_routes() -> Router<VideoState> {
    Router::new()
        .route("/watch_rooms", post(start_watch_room))
        .route("/watch_rooms/{id}", get(get_watch_room))
        .route("/watch_rooms/{id}/events", get(watch_room_events))
        .route("/watch_rooms/{id}/commands", post(send_room_command))
        .route("/watch_rooms/{id}/my_membership", delete(leave_watch_room))
        .route("/watch_room_memberships", post(join_watch_room))
        .route("/video/libraries/{id}/movies", get(get_library_movies))
        .route("/video/libraries/{id}/shows", get(get_library_shows))
        .route("/video/libraries/{id}/genres", get(get_library_genres))
        .route("/video/movies/{id}", get(get_movie))
        .route(
            "/video/movies/{id}/metadata/candidates",
            get(get_movie_candidates),
        )
        .route(
            "/video/movies/{id}/metadata_source",
            put(choose_movie_entry).delete(forget_movie_entry),
        )
        .route("/video/movies/{id}/progress", patch(set_movie_progress))
        .route("/video/movies/{id}/poster", get(get_movie_poster))
        .route("/video/movies/{id}/backdrop", get(get_movie_backdrop))
        .route("/video/shows/{id}", get(get_show))
        .route(
            "/video/shows/{id}/metadata/candidates",
            get(get_show_candidates),
        )
        .route(
            "/video/shows/{id}/metadata_source",
            put(choose_show_entry).delete(forget_show_entry),
        )
        .route("/video/shows/{id}/seasons", get(get_show_seasons))
        .route("/video/shows/{id}/episodes", get(get_show_episodes))
        .route("/video/shows/{id}/next_episode", get(get_next_episode))
        .route("/video/shows/{id}/progress", patch(set_show_progress))
        .route("/video/shows/{id}/poster", get(get_show_poster))
        .route("/video/shows/{id}/backdrop", get(get_show_backdrop))
        .route("/video/seasons/{id}/episodes", get(get_season_episodes))
        .route("/video/seasons/{id}/progress", patch(set_season_progress))
        .route("/video/seasons/{id}/poster", get(get_season_poster))
        .route("/video/episodes/{id}", get(get_episode))
        .route("/video/episodes/{id}/progress", patch(set_episode_progress))
        .route("/video/episodes/{id}/still", get(get_episode_still))
        .route("/video/people/{id}/portrait", get(get_portrait))
        .route("/video/metadata/unmatched", get(get_unmatched))
        .route("/video/metadata/scan", post(scan_videos))
        .route("/video/metadata/scan/status", get(video_scan_status))
        .route(
            "/video/metadata/settings",
            get(get_metadata_settings).put(set_metadata_settings),
        )
        .route("/video/files/{id}/file", get(get_video_file))
        .route("/video/files/{id}/playbacks", post(start_playback))
        .route("/video/playbacks/{id}", delete(stop_playback))
        .route("/video/playbacks/{id}/playlist.m3u8", get(get_playlist))
        .route("/video/playbacks/{id}/init.mp4", get(get_stream_head))
        .route("/video/playbacks/{id}/parts/{name}", get(get_part))
        .route(
            "/video/conversion_settings",
            get(get_conversion_settings).put(set_conversion_settings),
        )
        .route("/video/conversions", get(get_conversions))
        .route("/video/conversions/{id}", delete(stop_conversion))
        .route("/video/subtitles/{id}/file", get(get_subtitle_file))
        .route("/video/continue_watching", get(get_continue_watching))
        .route("/video/search", get(search_video))
}

/// Video's migrations, numbered from 1; an applied one is never edited.
const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "library",
        sql: include_str!("../migrations/0001_library.sql"),
        step: None,
    },
    Migration {
        version: 2,
        name: "progress",
        sql: include_str!("../migrations/0002_progress.sql"),
        step: None,
    },
    Migration {
        version: 3,
        name: "metadata",
        sql: include_str!("../migrations/0003_metadata.sql"),
        step: None,
    },
    Migration {
        version: 4,
        name: "conversion",
        sql: include_str!("../migrations/0004_conversion.sql"),
        step: None,
    },
    Migration {
        version: 5,
        name: "sources",
        sql: include_str!("../migrations/0005_sources.sql"),
        step: None,
    },
];

/// Those of a database from before video knew TMDB.
#[cfg(test)]
pub(crate) fn migrations_before_metadata() -> &'static [Migration] {
    &MIGRATIONS[..2]
}

/// As it was while TMDB was the only source of details.
#[cfg(test)]
pub(crate) fn migrations_before_sources() -> &'static [Migration] {
    &MIGRATIONS[..4]
}

pub struct VideoModule {
    rooms: WatchRooms,
    metadata: VideoMetadata,
    ffprobe: Ffprobe,
    conversions: Option<Conversions>,
    scan_threads: usize,
}

impl VideoModule {
    /// Video with the ffprobe this computer has, a scan reading one video at a time; `metadata`
    /// describes what it finds.
    pub fn new(rooms: WatchRooms, metadata: VideoMetadata) -> Self {
        VideoModule {
            rooms,
            metadata,
            ffprobe: Ffprobe::of(None),
            conversions: None,
            scan_threads: 1,
        }
    }

    /// The same module, its scans reading videos through `ffprobe`.
    pub fn with_ffprobe(self, ffprobe: Ffprobe) -> Self {
        VideoModule { ffprobe, ..self }
    }

    /// The same module, converting what a device can't play; without, it converts nothing.
    pub fn with_conversions(self, conversions: Conversions) -> Self {
        VideoModule {
            conversions: Some(conversions),
            ..self
        }
    }

    /// The same module, a scan reading up to `scan_threads` videos at once.
    pub fn with_scan_threads(self, scan_threads: usize) -> Self {
        VideoModule {
            scan_threads,
            ..self
        }
    }
}

impl VideoModule {
    fn end_all(&self) {
        self.rooms.close_all();
        if let Some(conversions) = &self.conversions {
            conversions.end_all();
        }
    }
}

impl Module for VideoModule {
    fn id(&self) -> ModuleId {
        ModuleId::Video
    }

    fn library_types(&self) -> &'static [LibraryType] {
        &[LibraryType::Movies, LibraryType::Shows]
    }

    fn router(&self, core: &CoreState) -> Router {
        video_routes().with_state(VideoState {
            core: core.clone(),
            rooms: self.rooms.clone(),
            metadata: self.metadata.clone(),
            playbacks: Playbacks {
                db: Arc::clone(&core.db),
                ffprobe: self.ffprobe.clone(),
                conversions: self.conversions.clone(),
            },
        })
    }

    // The core lets a library go from one of video's types to the other, as both are read here; its
    // rows would stay those of the old type, which no scan of the new one would touch.
    fn change_library(
        &self,
        conn: &Connection,
        library_id: i64,
        library_type: LibraryType,
        _body: &Map<String, Value>,
    ) -> Result<bool, AppErrors> {
        let holds_others = match library_type {
            LibraryType::Movies => db_video::library_holds::<Show>(conn, library_id)?,
            LibraryType::Shows => db_video::library_holds::<Movie>(conn, library_id)?,
            _ => false,
        };
        if holds_others {
            return Err(LibraryError::HasDirectories.into());
        }
        Ok(false)
    }

    fn cover_names(&self, conn: &Connection) -> Result<HashSet<String>, AppErrors> {
        Ok(db_video::cover_names(conn)?)
    }

    fn metadata_providers(&self) -> Vec<OfferedProvider> {
        vec![
            OfferedProvider {
                name: tmdb::PROVIDER,
                library_types: self.library_types().to_vec(),
                needs_key: true,
            },
            OfferedProvider {
                name: tvmaze::PROVIDER,
                library_types: vec![LibraryType::Shows],
                needs_key: false,
            },
        ]
    }

    fn may_look_up(&self, db: &Arc<Database>, covers: &Covers, modules: &Modules) {
        let (metadata, db) = (self.metadata.clone(), Arc::clone(db));
        let (covers, modules) = (covers.clone(), modules.clone());
        tokio::spawn(async move {
            bulk_pass::queue(&metadata, &db, &covers, &modules).await;
        });
    }

    fn scanner(&self) -> Option<&dyn Scanner> {
        Some(self)
    }

    fn uploads(&self) -> Option<Arc<dyn Uploads>> {
        Some(Arc::new(VideoUploads))
    }

    fn migrations(&self) -> &'static [Migration] {
        MIGRATIONS
    }

    // An open event stream would hold its connection, and so the stop, for the whole grace; an
    // ffmpeg left running would outlive the server.
    fn stopping(&self) {
        self.end_all();
    }

    // Its routes answer 404 from now on, so no member could reach a room or a stream left open.
    fn switched_off(&self) {
        self.end_all();
    }
}

impl Scanner for VideoModule {
    fn scan(
        &self,
        db: &Database,
        covers: &Covers,
        targets: &[ScanTarget],
        // Every video lies in a directory, so a full scan finds none outside them to delete.
        _full: bool,
        heartbeat: &Heartbeat,
        progress: &mut dyn FnMut(ScanProgress),
    ) -> Result<ScanReport, AppErrors> {
        let threads = self.scan_threads;
        video_scanner::scan(
            db,
            covers,
            &self.ffprobe,
            targets,
            threads,
            heartbeat,
            progress,
        )
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use axum::http::{HeaderMap, StatusCode};
    use tower::ServiceExt;

    use super::*;
    use bookserver_core::{
        routes::email_helper::Mailer,
        test_support::{add_session, authorized, call, insert_user, json, unix_now, TempDatabase},
    };

    #[test]
    fn video_owns_movie_and_show_libraries_alone() {
        let modules = Modules::new(vec![Arc::new(VideoModule::new(
            WatchRooms::new(),
            VideoMetadata::offline(),
        ))])
        .unwrap();
        for library_type in LibraryType::ALL {
            let owner = modules.owner_of(library_type).map(|module| module.id());
            let expected = matches!(library_type, LibraryType::Movies | LibraryType::Shows)
                .then_some(ModuleId::Video);
            assert_eq!(owner, expected, "{library_type:?}");
        }
    }

    #[tokio::test]
    async fn a_library_takes_videos_other_type_only_while_it_holds_nothing_of_its_own() {
        use crate::{
            test_support::{video_modules, work},
            video_models::Movie,
        };
        use bookserver_core::{
            modules::ModuleSwitches, routes::libraries, test_support::json_object,
        };
        let temp = TempDatabase::open_with(&video_modules());
        let (user, library, directory) = temp
            .db
            .setup_new_transaction(|conn| {
                let user = insert_user(conn, "alice");
                conn.execute_batch(
                    "INSERT INTO library (id, library_name, library_type) \
                     VALUES (7, 'Films', 'movies'); \
                     INSERT INTO directories (id, path, library_id) VALUES (3, '/films', 7);",
                )
                .unwrap();
                Ok((user, 7, 3))
            })
            .unwrap();
        let retype = |to: &str| {
            libraries::change_library(
                Arc::clone(&temp.db),
                video_modules(),
                ModuleSwitches::default(),
                user,
                library,
                json_object(serde_json::json!({ "library_type": to })),
            )
        };

        retype("shows").await.expect("an empty one changes");
        retype("movies").await.expect("and back");
        temp.db.insert(&Movie(work(directory, "Heat"))).unwrap();
        let refused = retype("shows").await.expect_err("it holds a movie");

        assert!(matches!(
            refused,
            AppErrors::Library(LibraryError::HasDirectories)
        ));
        let stored: LibraryType = temp
            .db
            .get_entry::<bookserver_core::models::LibraryMetadata>(library)
            .unwrap()
            .library_type;
        assert_eq!(stored, LibraryType::Movies, "the change was undone");
    }

    /// Video's routes alone, mounted under `/api/v1` as the server mounts them.
    fn video_app(temp: &TempDatabase, video: &VideoModule) -> Router {
        Router::new().nest("/api/v1", video.router(&temp.core_state(Mailer::Disabled)))
    }

    /// Users with a live session each, their tokens their names; their ids in the same order.
    fn viewers(temp: &TempDatabase, names: &[&'static str], expires_in: i64) -> Vec<i64> {
        names
            .iter()
            .map(|name| {
                let user = temp
                    .db
                    .setup_new_transaction(move |conn| Ok(insert_user(conn, name)))
                    .unwrap();
                let refresh = format!("{name}-refresh");
                add_session(temp, user, "d1", name, &refresh, unix_now() + expires_in);
                user
            })
            .collect()
    }

    fn new_room_body() -> serde_json::Value {
        serde_json::json!({
            "server_id": "jf-1",
            "server_name": "Home",
            "item": {"id": "m1", "kind": "movie", "title": "A Movie"},
            "position_ms": 12_000,
        })
    }

    /// Starts a room as `token`: its id and code.
    async fn start_room(app: &Router, token: &str) -> (String, String) {
        let request = authorized("POST", "/api/v1/watch_rooms", token, Some(new_room_body()));
        let (status, _, body) = call(app, request).await;
        assert_eq!(status, StatusCode::CREATED);
        let room = json(&body);
        (
            room["id"].as_str().unwrap().to_string(),
            room["code"].as_str().unwrap().to_string(),
        )
    }

    async fn join_room(app: &Router, token: &str, code: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
        let body = serde_json::json!({ "code": code });
        let uri = "/api/v1/watch_room_memberships";
        call(app, authorized("POST", uri, token, Some(body))).await
    }

    fn unix_ms_now() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    }

    #[tokio::test]
    async fn two_people_start_join_steer_and_leave_a_room() {
        let temp = TempDatabase::open();
        let ids = viewers(&temp, &["alice", "bob"], 600);
        let app = video_app(
            &temp,
            &VideoModule::new(WatchRooms::new(), VideoMetadata::offline()),
        );

        let request = authorized(
            "POST",
            "/api/v1/watch_rooms",
            "alice",
            Some(new_room_body()),
        );
        let (status, headers, body) = call(&app, request).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(
            headers["cache-control"], "no-store",
            "the answer holds the code"
        );
        let room = json(&body);
        let id = room["id"].as_str().unwrap().to_string();
        let code = room["code"].as_str().unwrap().to_string();
        assert_eq!(room["server_id"], "jf-1");
        assert_eq!(room["server_name"], "Home");
        let state = &room["state"];
        assert_eq!(
            state["item"],
            serde_json::json!({"id": "m1", "kind": "movie", "title": "A Movie", "show_title": null})
        );
        assert_eq!(
            (
                &state["playing"],
                &state["waiting"],
                &state["position_ms"],
                &state["revision"]
            ),
            (
                &serde_json::json!(false),
                &serde_json::json!(false),
                &serde_json::json!(12_000),
                &serde_json::json!(1)
            )
        );
        assert_eq!(
            room["members"],
            serde_json::json!([
                {"user_id": ids[0], "username": "alice", "ready": false, "connected": false}
            ])
        );
        let server_time = room["server_time_ms"].as_i64().unwrap();
        assert!(
            (server_time - unix_ms_now()).abs() < 60_000,
            "{server_time}"
        );

        let (status, _, body) = join_room(&app, "bob", &code.to_lowercase()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body)["members"][1]["username"], "bob");

        let pause = serde_json::json!({"action": "pause", "position_ms": 30_000});
        let uri = format!("/api/v1/watch_rooms/{id}/commands");
        let (status, _, body) = call(&app, authorized("POST", &uri, "bob", Some(pause))).await;
        assert_eq!(status, StatusCode::OK);
        let paused = json(&body)["state"].clone();
        assert_eq!(paused["playing"], false);
        assert_eq!(paused["position_ms"], 30_000);
        assert_eq!(paused["revision"], 2);

        let room_uri = format!("/api/v1/watch_rooms/{id}");
        let (status, _, body) = call(&app, authorized("GET", &room_uri, "alice", None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body)["state"], paused);

        for command in [
            serde_json::json!({"action": "rewind"}),
            serde_json::json!({"action": "seek"}),
            serde_json::json!({"action": "seek", "position_ms": -1}),
        ] {
            let (status, _, body) = call(
                &app,
                authorized("POST", &uri, "alice", Some(command.clone())),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{command}");
            assert_eq!(json(&body), serde_json::json!({"error": "invalid_request"}));
        }

        let leave = format!("/api/v1/watch_rooms/{id}/my_membership");
        let (status, _, _) = call(&app, authorized("DELETE", &leave, "bob", None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _, _) = call(&app, authorized("GET", &room_uri, "bob", None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (_, _, body) = call(&app, authorized("GET", &room_uri, "alice", None)).await;
        assert_eq!(json(&body)["members"].as_array().unwrap().len(), 1);

        let (status, _, _) = call(&app, authorized("DELETE", &leave, "alice", None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _, body) = call(&app, authorized("GET", &room_uri, "alice", None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&body), serde_json::json!({"error": "not_found"}));
    }

    #[tokio::test]
    async fn a_room_is_hidden_from_everyone_outside_it_and_turns_the_eleventh_away() {
        let temp = TempDatabase::open();
        let names = [
            "alice", "bob", "carol", "dave", "erin", "frank", "grace", "heidi", "ivan", "judy",
            "mallory",
        ];
        viewers(&temp, &names, 600);
        let app = video_app(
            &temp,
            &VideoModule::new(WatchRooms::new(), VideoMetadata::offline()),
        );
        let (id, code) = start_room(&app, "alice").await;

        for (method, uri, body) in [
            ("GET", format!("/api/v1/watch_rooms/{id}"), None),
            ("GET", format!("/api/v1/watch_rooms/{id}/events"), None),
            (
                "POST",
                format!("/api/v1/watch_rooms/{id}/commands"),
                Some(serde_json::json!({"action": "play", "position_ms": 0})),
            ),
            (
                "DELETE",
                format!("/api/v1/watch_rooms/{id}/my_membership"),
                None,
            ),
        ] {
            let (status, _, answer) = call(&app, authorized(method, &uri, "mallory", body)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}");
            assert_eq!(json(&answer), serde_json::json!({"error": "not_found"}));
        }

        for name in &names[1..10] {
            let (status, _, _) = join_room(&app, name, &code).await;
            assert_eq!(status, StatusCode::OK, "{name}");
        }
        let (status, _, body) = join_room(&app, "mallory", &code).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(json(&body), serde_json::json!({"error": "room_full"}));
    }

    #[tokio::test]
    async fn wrong_room_codes_answer_404_then_429_with_retry_after() {
        let temp = TempDatabase::open();
        viewers(&temp, &["alice", "mallory"], 600);
        let app = video_app(
            &temp,
            &VideoModule::new(WatchRooms::new(), VideoMetadata::offline()),
        );
        let (_, code) = start_room(&app, "alice").await;
        let wrong = if code == "AAAAAAAA" {
            "BBBBBBBB"
        } else {
            "AAAAAAAA"
        };

        for _ in 0..10 {
            let (status, _, body) = join_room(&app, "mallory", wrong).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
            assert_eq!(json(&body), serde_json::json!({"error": "not_found"}));
        }
        let (status, headers, body) = join_room(&app, "mallory", &code).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(headers["retry-after"], "6");
        assert_eq!(
            json(&body),
            serde_json::json!({"error": "too_many_room_codes"})
        );
    }

    /// The event's name and its data, or `None` for a keep-alive.
    fn sse_event(frame: &[u8]) -> Option<(String, serde_json::Value)> {
        let text = std::str::from_utf8(frame).unwrap();
        if text == ":\n\n" {
            return None;
        }
        let name = text.lines().find_map(|line| line.strip_prefix("event: "));
        let data = text.lines().find_map(|line| line.strip_prefix("data: "));
        Some((
            name.unwrap().to_string(),
            serde_json::from_str(data.unwrap()).unwrap(),
        ))
    }

    /// The stream's next frame as [`sse_event`] reads it; `None` once the stream ended.
    async fn next_sse(
        frames: &mut axum::body::BodyDataStream,
    ) -> Option<Option<(String, serde_json::Value)>> {
        use futures::StreamExt;
        let frame = frames.next().await?;
        Some(sse_event(&frame.unwrap()))
    }

    #[tokio::test(start_paused = true)]
    async fn a_rooms_events_stream_its_changes_keep_alive_and_end_with_the_session() {
        let temp = TempDatabase::open();
        viewers(&temp, &["alice"], 25);
        viewers(&temp, &["bob"], 600);
        let video = VideoModule::new(WatchRooms::new(), VideoMetadata::offline());
        let app = video_app(&temp, &video);
        let (id, code) = start_room(&app, "alice").await;

        let uri = format!("/api/v1/watch_rooms/{id}/events");
        let response = app
            .clone()
            .oneshot(authorized("GET", &uri, "alice", None))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let headers = response.headers();
        assert_eq!(headers["content-type"], "text/event-stream");
        assert_eq!(headers["cache-control"], "no-cache");
        assert_eq!(headers["x-accel-buffering"], "no");
        let mut frames = response.into_body().into_data_stream();

        let started = tokio::time::Instant::now();
        let (name, first) = next_sse(&mut frames).await.unwrap().unwrap();
        assert_eq!(
            (name.as_str(), &first["revision"]),
            ("state", &serde_json::json!(1))
        );
        let (name, members) = next_sse(&mut frames).await.unwrap().unwrap();
        assert_eq!(name, "members");
        assert_eq!(members[0]["connected"], true);

        join_room(&app, "bob", &code).await;
        let (name, members) = next_sse(&mut frames).await.unwrap().unwrap();
        assert_eq!(
            (name.as_str(), members[1]["username"].as_str()),
            ("members", Some("bob"))
        );

        let commands = format!("/api/v1/watch_rooms/{id}/commands");
        let play = serde_json::json!({"action": "play", "position_ms": 90_000});
        call(&app, authorized("POST", &commands, "bob", Some(play))).await;
        let (name, sought) = next_sse(&mut frames).await.unwrap().unwrap();
        assert_eq!(
            (name.as_str(), &sought["position_ms"]),
            ("state", &serde_json::json!(90_000))
        );

        assert_eq!(sought["waiting"], true);

        let ready = serde_json::json!({"action": "ready", "revision": sought["revision"]});
        call(&app, authorized("POST", &commands, "alice", Some(ready))).await;
        let (name, members) = next_sse(&mut frames).await.unwrap().unwrap();
        assert_eq!(
            (name.as_str(), &members[0]["ready"]),
            ("members", &serde_json::json!(true))
        );
        let (name, playing) = next_sse(&mut frames).await.unwrap().unwrap();
        assert_eq!(
            (name.as_str(), &playing["waiting"]),
            ("state", &serde_json::json!(false)),
            "bob has no stream open, so alice is everyone the wait waits for"
        );

        for seconds in [10, 20] {
            assert_eq!(next_sse(&mut frames).await, Some(None), "a keep-alive");
            assert_eq!(started.elapsed().as_secs(), seconds);
        }
        assert!(
            next_sse(&mut frames).await.is_none(),
            "the stream ends with alice's session, 25 s in"
        );
        assert!(
            started.elapsed() <= Duration::from_secs(25),
            "{:?}",
            started.elapsed()
        );
        // As the server does once a body has ended.
        drop(frames);
        let members = video
            .rooms
            .view(&id, 2, crate::routes::watch_rooms::Now::current())
            .unwrap()
            .members;
        assert!(!members[0].connected, "and stops counting her as connected");
    }

    #[tokio::test]
    async fn closing_every_room_ends_its_streams_with_ended() {
        use futures::StreamExt;

        let temp = TempDatabase::open();
        viewers(&temp, &["alice"], 600);
        let video = VideoModule::new(WatchRooms::new(), VideoMetadata::offline());
        let app = video_app(&temp, &video);
        let (id, _) = start_room(&app, "alice").await;
        let uri = format!("/api/v1/watch_rooms/{id}/events");
        let response = app
            .oneshot(authorized("GET", &uri, "alice", None))
            .await
            .unwrap();
        let mut frames = response.into_body().into_data_stream();
        frames.next().await;
        frames.next().await;

        video.stopping();
        let ended = frames.next().await.unwrap().unwrap();
        assert_eq!(
            sse_event(&ended),
            Some(("ended".to_string(), serde_json::json!({})))
        );
        assert!(frames.next().await.is_none());
    }

    #[tokio::test]
    async fn switching_video_off_ends_its_rooms_and_a_room_starts_after_it_is_on_again() {
        use futures::StreamExt;

        let temp = TempDatabase::open();
        viewers(&temp, &["alice"], 600);
        let video = VideoModule::new(WatchRooms::new(), VideoMetadata::offline());
        let app = video_app(&temp, &video);
        let (id, _) = start_room(&app, "alice").await;
        let uri = format!("/api/v1/watch_rooms/{id}/events");
        let response = app
            .clone()
            .oneshot(authorized("GET", &uri, "alice", None))
            .await
            .unwrap();
        let mut frames = response.into_body().into_data_stream();
        frames.next().await;
        frames.next().await;

        video.switched_off();
        let ended = frames.next().await.unwrap().unwrap();
        assert_eq!(
            sse_event(&ended),
            Some(("ended".to_string(), serde_json::json!({})))
        );
        assert!(frames.next().await.is_none());
        let room = format!("/api/v1/watch_rooms/{id}");
        let (status, _, _) = call(&app, authorized("GET", &room, "alice", None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "the room is gone");

        start_room(&app, "alice").await;
    }
}
