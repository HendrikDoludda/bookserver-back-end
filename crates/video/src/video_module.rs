//! Video as a module of the core: the watch rooms, their state and their routes.

use std::sync::Arc;

use axum::{
    extract::FromRef,
    routing::{delete, get, post},
    Router,
};

use crate::routes::{
    api_caller::watch_rooms::{
        get_watch_room, join_watch_room, leave_watch_room, send_room_command, start_watch_room,
        watch_room_events,
    },
    watch_rooms::WatchRooms,
};
use bookserver_core::{
    app_state::CoreState,
    db::Database,
    models::LibraryType,
    modules::{Module, ModuleId},
};

/// The state of video's routes: the core's parts and the rooms.
#[derive(Clone)]
pub struct VideoState {
    pub core: CoreState,
    pub rooms: WatchRooms,
}

impl FromRef<VideoState> for Arc<Database> {
    fn from_ref(state: &VideoState) -> Self {
        Arc::clone(&state.core.db)
    }
}

impl FromRef<VideoState> for WatchRooms {
    fn from_ref(state: &VideoState) -> Self {
        state.rooms.clone()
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
}

pub struct VideoModule {
    rooms: WatchRooms,
}

impl VideoModule {
    pub fn new(rooms: WatchRooms) -> Self {
        VideoModule { rooms }
    }
}

impl Module for VideoModule {
    fn id(&self) -> ModuleId {
        ModuleId::Video
    }

    // A watch room plays an item from an outside media server, so video reads no folder.
    fn library_types(&self) -> &'static [LibraryType] {
        &[]
    }

    fn router(&self, core: &CoreState) -> Router {
        video_routes().with_state(VideoState {
            core: core.clone(),
            rooms: self.rooms.clone(),
        })
    }

    // An open event stream would hold its connection, and so the stop, for the whole grace.
    fn stopping(&self) {
        self.rooms.close_all();
    }

    // Its routes answer 404 from now on, so no member could reach a room left open.
    fn switched_off(&self) {
        self.rooms.close_all();
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use axum::http::{HeaderMap, StatusCode};
    use tower::ServiceExt;

    use super::*;
    use bookserver_core::{
        modules::Modules,
        routes::email_helper::Mailer,
        test_support::{add_session, authorized, call, insert_user, json, unix_now, TempDatabase},
    };

    #[test]
    fn video_owns_no_library_type() {
        let modules = Modules::new(vec![Arc::new(VideoModule::new(WatchRooms::new()))]).unwrap();
        for library_type in LibraryType::ALL {
            assert!(modules.owner_of(library_type).is_none(), "{library_type:?}");
        }
        let video = modules.get(ModuleId::Video).map(|module| module.id());
        assert_eq!(video, Some(ModuleId::Video));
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
        let app = video_app(&temp, &VideoModule::new(WatchRooms::new()));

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
        let app = video_app(&temp, &VideoModule::new(WatchRooms::new()));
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
        let app = video_app(&temp, &VideoModule::new(WatchRooms::new()));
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
        let video = VideoModule::new(WatchRooms::new());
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
        let video = VideoModule::new(WatchRooms::new());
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
        let video = VideoModule::new(WatchRooms::new());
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
