//! The handlers of playbacks, which may be converted streams, and of what an admin sets and sees
//! of conversions.

use axum::{
    body::Body,
    extract::State,
    http::{header, Request, Response, StatusCode},
    response::IntoResponse,
    Json,
};
use serde::Deserialize;

use crate::{
    conversion::sessions::Part,
    data_models::conversion_model::{
        ConversionOverview, ConversionSettings, PlaybackAnswer, PlaybackRequest, RunningConversion,
    },
    routes::{
        conversion::{Playbacks, Viewer},
        readers::FileReader,
    },
    video_errors::ConversionError,
};
use bookserver_core::{
    error_types::AppErrors,
    routes::api_caller::extractors::{AdminSession, AuthSession, JsonBody, PathParams},
    stream_reader::serve_file,
};

const HEAD_TYPE: &str = "video/mp4";

#[derive(Deserialize)]
pub struct PlaybackPath {
    id: String,
}

#[derive(Deserialize)]
pub struct PartPath {
    id: String,
    /// `<number>.m4s`: some players go by the ending.
    name: String,
}

/// `POST /api/v1/video/files/{id}/playbacks` with what the device plays ([`PlaybackRequest`]): how
/// the file is played. With a `playback_id`, a converted stream has started; one the device had
/// before has ended. 409 `video_not_converted` when asked to convert a picture this server doesn't,
/// 409 `too_many_conversions`, 507 `conversion_drive_full`.
pub async fn start_playback(
    file: FileReader,
    AuthSession(session): AuthSession,
    State(playbacks): State<Playbacks>,
    JsonBody(request): JsonBody<PlaybackRequest>,
) -> Result<Json<PlaybackAnswer>, AppErrors> {
    let viewer = Viewer {
        user_id: file.user_id,
        session_id: session.session_id,
    };
    Ok(Json(playbacks.play(viewer, file.id, request).await?))
}

/// `GET /api/v1/video/playbacks/{id}/playlist.m3u8`: the HLS playlist of a converted stream; 404
/// `not_found` for another user's, as every route of a playback.
pub async fn get_playlist(
    AuthSession(session): AuthSession,
    State(playbacks): State<Playbacks>,
    PathParams(PlaybackPath { id }): PathParams<PlaybackPath>,
) -> Result<Response<Body>, AppErrors> {
    let playlist = playbacks.playlist(&id, session.user_id).await?;
    let kind = [(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")];
    Ok((kind, playlist).into_response())
}

/// `GET /api/v1/video/playbacks/{id}/init.mp4`: what a player reads before any part.
pub async fn get_stream_head(
    AuthSession(session): AuthSession,
    State(playbacks): State<Playbacks>,
    PathParams(PlaybackPath { id }): PathParams<PlaybackPath>,
) -> Result<Response<Body>, AppErrors> {
    let head = playbacks.head(&id, session.user_id).await?;
    Ok(([(header::CONTENT_TYPE, HEAD_TYPE)], head).into_response())
}

/// `GET /api/v1/video/playbacks/{id}/parts/{number}.m4s`: a part of the stream, once it is
/// converted; 502 `conversion_failed` when it can't be, or not in time.
pub async fn get_part(
    AuthSession(session): AuthSession,
    State(playbacks): State<Playbacks>,
    PathParams(PartPath { id, name }): PathParams<PartPath>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    let number = name
        .strip_suffix(".m4s")
        .and_then(|number| number.parse().ok())
        .ok_or(ConversionError::NotFound)?;
    match playbacks.part(&id, session.user_id, number).await? {
        Part::File(path) => Ok(serve_file(&path, Some(HEAD_TYPE), request).await),
        Part::Nothing => Ok([(header::CONTENT_TYPE, HEAD_TYPE)].into_response()),
    }
}

/// `DELETE /api/v1/video/playbacks/{id}`: ends the stream and what converts it.
pub async fn stop_playback(
    AuthSession(session): AuthSession,
    State(playbacks): State<Playbacks>,
    PathParams(PlaybackPath { id }): PathParams<PlaybackPath>,
) -> Result<StatusCode, AppErrors> {
    playbacks.stop(&id, session.user_id)?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/video/conversion_settings`: whose picture is converted, and what this server can.
pub async fn get_conversion_settings(
    _admin: AdminSession,
    State(playbacks): State<Playbacks>,
) -> Result<Json<ConversionOverview>, AppErrors> {
    Ok(Json(playbacks.overview().await?))
}

/// `PUT /api/v1/video/conversion_settings` with `{"pictures": "off" | "hd" | "all", "at_once"}`:
/// for playbacks from now on; 400 `invalid_conversion_limit` unless 1 to 16 at once.
pub async fn set_conversion_settings(
    _admin: AdminSession,
    State(playbacks): State<Playbacks>,
    JsonBody(settings): JsonBody<ConversionSettings>,
) -> Result<Json<ConversionOverview>, AppErrors> {
    Ok(Json(playbacks.change_settings(settings).await?))
}

/// `GET /api/v1/video/conversions`: those under way, the oldest first.
pub async fn get_conversions(
    _admin: AdminSession,
    State(playbacks): State<Playbacks>,
) -> Result<Json<Vec<RunningConversion>>, AppErrors> {
    Ok(Json(playbacks.running().await?))
}

/// `DELETE /api/v1/video/conversions/{id}`: ends one, whoever plays it.
pub async fn stop_conversion(
    _admin: AdminSession,
    State(playbacks): State<Playbacks>,
    PathParams(PlaybackPath { id }): PathParams<PlaybackPath>,
) -> Result<StatusCode, AppErrors> {
    playbacks.stop_anyones(&id)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use axum::{
        body::to_bytes,
        http::{HeaderMap, StatusCode},
        Router,
    };
    use serde_json::{json, Value};
    use tower::ServiceExt;

    use crate::{
        conversion::{
            fragments::made,
            sessions::{
                stand_in::{converter, Asked, Manner, FILM_MS},
                Conversions,
            },
        },
        database_related_scripts::db_video::{set_tracks, tracks_of},
        metadata::VideoMetadata,
        routes::watch_rooms::WatchRooms,
        scanner::ffprobe::Ffprobe,
        test_support::{
            ask, episode, episodes_file, file, library_with_directory, movie, season, show,
            signed_in, video_modules,
        },
        video_models::{Track, TrackKind, TrackSource},
        video_module::VideoModule,
    };
    use bookserver_core::{
        app_state::CoreState,
        modules::Module,
        routes::email_helper::Mailer,
        test_support::{authorized, canonical, TempDatabase, TempDir},
    };

    /// A server with an admin, two members who see its films, and one who sees none.
    struct Served {
        temp: TempDatabase,
        app: Router,
        asked: Asked,
        conversions: Conversions,
        folder: TempDir,
        /// A film in H.264 and 1080p, with sound in AC3 and TrueHD and two subtitles.
        film: i64,
        tracks: Vec<i64>,
    }

    fn film_tracks() -> Vec<Track> {
        let track = |kind, stream, codec: &str| {
            Track::new(kind, TrackSource::Stream(stream), codec.to_string())
        };
        vec![
            Track {
                width: Some(1920),
                height: Some(1080),
                ..track(TrackKind::Video, 0, "h264")
            },
            track(TrackKind::Audio, 1, "ac3"),
            track(TrackKind::Audio, 2, "truehd"),
            track(TrackKind::Subtitle, 3, "subrip"),
            track(TrackKind::Subtitle, 4, "hdmv_pgs_subtitle"),
        ]
    }

    fn served() -> Served {
        let temp = TempDatabase::open_with(&video_modules());
        for name in ["admin", "alice", "bob", "eve"] {
            signed_in(&temp, name);
        }
        let folder = TempDir::new();
        folder.write("films/a.mkv", b"film");
        let path = canonical(&folder.path().join("films"));
        let (film, tracks) = temp
            .db
            .setup_new_transaction(|conn| {
                let (_, directory) = library_with_directory(conn, "Films", "movies", &path);
                let heat = movie(conn, directory, "Heat", Some(1995));
                let path = format!("{path}/a.mkv");
                let film = file(conn, directory, &path, Some(heat), Some(FILM_MS));
                conn.execute("UPDATE video_files SET bitrate = 8000000", [])
                    .unwrap();
                set_tracks(conn, film, &film_tracks())?;
                let tracks = tracks_of(conn, film)?
                    .iter()
                    .map(|track| track.id)
                    .collect();
                conn.execute(
                    "UPDATE users SET role = 'admin' WHERE username = 'admin'",
                    [],
                )
                .unwrap();
                conn.execute(
                    "UPDATE users SET all_libraries = 0 WHERE username = 'eve'",
                    [],
                )
                .unwrap();
                Ok((film, tracks))
            })
            .unwrap();
        let (converter, asked) = converter(Manner::Works);
        let conversions =
            Conversions::in_folder(folder.path().join("conversions"), converter).unwrap();
        let video = VideoModule::new(WatchRooms::new(), VideoMetadata::offline())
            .with_ffprobe(Ffprobe::of(Some(folder.path().join("none"))))
            .with_conversions(conversions.clone());
        let core = CoreState {
            modules: video_modules(),
            ..temp.core_state(Mailer::Disabled)
        };
        let app = Router::new().nest("/api/v1", video.router(&core));
        Served {
            temp,
            app,
            asked,
            conversions,
            folder,
            film,
            tracks,
        }
    }

    impl Served {
        /// What a phone asks for the film, with `more`.
        fn request(&self, more: Value) -> Value {
            let mut request = json!({
                "device": {
                    "containers": ["matroska", "mp4"],
                    "video_codecs": ["h264", "hevc"],
                    "audio_codecs": ["aac", "ac3"],
                    "subtitle_codecs": ["subrip"]
                },
                "audio_track_id": self.tracks[1]
            });
            let fields = request.as_object_mut().unwrap();
            fields.extend(more.as_object().unwrap().clone());
            request
        }

        async fn play(&self, name: &str, more: Value) -> (StatusCode, Value) {
            let uri = format!("/files/{}/playbacks", self.film);
            ask(&self.app, name, "POST", &uri, Some(self.request(more))).await
        }

        /// The id of a stream `name` plays at a lower bitrate.
        async fn stream(&self, name: &str) -> String {
            let (status, answer) = self.play(name, json!({ "max_bitrate": 4_000_000 })).await;
            assert_eq!(status, StatusCode::OK, "{answer}");
            answer["playback_id"].as_str().unwrap().to_string()
        }

        async fn get(&self, name: &str, uri: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
            let request = authorized("GET", &format!("/api/v1/video{uri}"), name, None);
            let response = self.app.clone().oneshot(request).await.unwrap();
            let (status, headers) = (response.status(), response.headers().clone());
            let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
            (status, headers, body.to_vec())
        }
    }

    fn refused(status: StatusCode, key: &str) -> (StatusCode, Value) {
        (status, json!({ "error": key }))
    }

    #[tokio::test]
    async fn a_film_the_device_plays_is_sent_as_it_is() {
        let served = served();

        let (status, answer) = served.play("alice", json!({})).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            answer,
            json!({
                "playback_id": null, "reasons": [], "unmet": [], "converts_picture": true,
                "converts_sound": true,
                "subtitle_track_ids": [], "drawn_subtitle_track_id": null
            })
        );
        assert!(served.asked.starts().is_empty());
    }

    #[tokio::test]
    async fn a_converted_film_is_a_playlist_a_head_and_its_parts() {
        let served = served();

        let (_, answer) = served
            .play("alice", json!({ "max_bitrate": 4_000_000 }))
            .await;
        assert_eq!(answer["reasons"], json!(["bitrate"]));
        assert_eq!(answer["subtitle_track_ids"], json!([served.tracks[3]]));
        let id = answer["playback_id"].as_str().unwrap();

        let (status, headers, body) = served
            .get("alice", &format!("/playbacks/{id}/playlist.m3u8"))
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers["content-type"], "application/vnd.apple.mpegurl");
        let playlist = String::from_utf8(body).unwrap();
        assert!(playlist.contains("URI=\"init.mp4\""), "{playlist}");
        assert!(playlist.contains("\nparts/199.m4s\n"), "{playlist}");

        let (status, headers, body) = served
            .get("alice", &format!("/playbacks/{id}/init.mp4"))
            .await;
        assert_eq!((status, body), (StatusCode::OK, made::head()));
        assert_eq!(headers["content-type"], "video/mp4");
        let (status, headers, body) = served
            .get("alice", &format!("/playbacks/{id}/parts/3.m4s"))
            .await;
        assert_eq!((status, body.last()), (StatusCode::OK, Some(&3)));
        assert_eq!(headers["content-type"], "video/mp4");
        assert_eq!(served.asked.starts(), [0]);

        for wrong in ["200.m4s", "10", "x.m4s", "-1.m4s", "..%2F10.m4s"] {
            let uri = format!("/playbacks/{id}/parts/{wrong}");
            assert_eq!(
                served.get("alice", &uri).await.0,
                StatusCode::NOT_FOUND,
                "{wrong}"
            );
        }
    }

    #[tokio::test]
    async fn a_stopped_playback_is_gone() {
        let served = served();
        let id = served.stream("alice").await;
        let uri = format!("/playbacks/{id}");

        let (status, _) = ask(&served.app, "alice", "DELETE", &uri, None).await;

        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            ask(&served.app, "alice", "DELETE", &uri, None).await,
            refused(StatusCode::NOT_FOUND, "not_found")
        );
        assert!(served.conversions.running().is_empty());
    }

    #[tokio::test]
    async fn a_playback_is_its_users_alone_and_only_while_they_see_the_film() {
        let served = served();
        let id = served.stream("alice").await;
        let uris = ["playlist.m3u8", "init.mp4", "parts/0.m4s"]
            .map(|name| format!("/playbacks/{id}/{name}"));

        for uri in &uris {
            for name in ["bob", "admin"] {
                let (status, ..) = served.get(name, uri).await;
                assert_eq!(status, StatusCode::NOT_FOUND, "{name} {uri}");
            }
        }
        let uri = format!("/playbacks/{id}");
        let (status, _) = ask(&served.app, "bob", "DELETE", &uri, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(served.get("alice", &uris[2]).await.0, StatusCode::OK);
        assert_eq!(
            served.play("eve", json!({})).await,
            refused(StatusCode::NOT_FOUND, "not_found")
        );

        served
            .temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .execute("UPDATE users SET all_libraries = 0", [])
                    .unwrap())
            })
            .unwrap();
        for uri in &uris {
            let (status, ..) = served.get("alice", uri).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        }
        assert!(served.conversions.running().is_empty(), "it ends as well");
    }

    #[tokio::test]
    async fn only_tracks_of_the_film_can_be_asked_for() {
        let served = served();
        for field in ["audio_track_id", "subtitle_track_id"] {
            assert_eq!(
                served.play("alice", json!({ field: 9_999 })).await,
                refused(StatusCode::NOT_FOUND, "not_found")
            );
        }
    }

    #[tokio::test]
    async fn sound_alone_needs_the_films_keyframes_and_without_them_the_film_stays_as_it_is() {
        let served = served();

        // This server's ffprobe is missing.
        let (status, answer) = served
            .play("alice", json!({ "audio_track_id": served.tracks[2] }))
            .await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(answer["playback_id"], Value::Null);
        assert_eq!(answer["unmet"], json!(["audio_codec"]));
    }

    #[tokio::test]
    async fn an_admin_says_what_is_converted_and_members_neither_see_nor_change_it() {
        let served = served();
        let uri = "/conversion_settings";
        let (_, before) = ask(&served.app, "admin", "GET", uri, None).await;
        assert_eq!(
            before,
            json!({
                "pictures": "hd", "at_once": 2, "encoder": "video_toolbox", "converts_hdr": true
            })
        );

        for at_once in [0, 17, -1] {
            let wrong = json!({ "pictures": "all", "at_once": at_once });
            assert_eq!(
                ask(&served.app, "admin", "PUT", uri, Some(wrong)).await,
                refused(StatusCode::BAD_REQUEST, "invalid_conversion_limit")
            );
        }
        let off = json!({ "pictures": "off", "at_once": 1 });
        let (status, answer) = ask(&served.app, "admin", "PUT", uri, Some(off.clone())).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            (&answer["pictures"], &answer["at_once"]),
            (&json!("off"), &json!(1))
        );
        assert_eq!(ask(&served.app, "admin", "GET", uri, None).await.1, answer);

        let (_, answer) = served
            .play("alice", json!({ "max_bitrate": 1_000_000 }))
            .await;
        assert_eq!(
            (&answer["playback_id"], &answer["unmet"]),
            (&Value::Null, &json!(["bitrate"]))
        );
        assert_eq!(answer["converts_picture"], false);
        assert_eq!(
            served.play("alice", json!({ "convert": true })).await,
            refused(StatusCode::CONFLICT, "video_not_converted")
        );

        for (method, uri, body) in [
            ("GET", uri, None),
            ("PUT", uri, Some(off)),
            ("GET", "/conversions", None),
            ("DELETE", "/conversions/1", None),
        ] {
            let (status, _) = ask(&served.app, "alice", method, uri, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
        }
    }

    #[tokio::test]
    async fn an_admin_sees_what_runs_and_ends_it() {
        let served = served();
        let id = served.stream("alice").await;
        let lost = served
            .temp
            .db
            .setup_new_transaction(|conn| {
                let directory = conn
                    .query_row("SELECT id FROM directories", [], |row| row.get(0))
                    .unwrap();
                let lost = show(conn, directory, "Lost", None);
                let season = season(conn, lost, 2);
                let episodes = [5, 6].map(|number| episode(conn, season, number, None));
                let film: String = conn
                    .query_row("SELECT file_path FROM video_files", [], |row| row.get(0))
                    .unwrap();
                let path = film.replace("a.mkv", "b.mkv");
                let id = episodes_file(conn, directory, &path, &episodes);
                set_tracks(conn, id, &film_tracks())?;
                Ok(id)
            })
            .unwrap();
        std::fs::write(served.folder.path().join("films/b.mkv"), b"episode").unwrap();
        let mut request = served.request(json!({ "convert": true }));
        request["audio_track_id"] = Value::Null;
        let uri = format!("/files/{lost}/playbacks");
        let (status, answer) = ask(&served.app, "bob", "POST", &uri, Some(request)).await;
        assert_eq!(status, StatusCode::OK, "{answer}");

        let (_, mut running) = ask(&served.app, "admin", "GET", "/conversions", None).await;
        for one in running.as_array_mut().unwrap() {
            assert!(one["running_seconds"].as_u64().unwrap() < 60);
            one.as_object_mut().unwrap().remove("running_seconds");
        }
        assert_eq!(
            running,
            json!([
                {
                    "id": id, "username": "alice", "title": "Heat", "season_number": null,
                    "episode_number": null, "picture": true
                },
                {
                    "id": answer["playback_id"], "username": "bob", "title": "Lost",
                    "season_number": 2, "episode_number": 5, "picture": true
                }
            ])
        );
        assert_eq!(
            served.play("admin", json!({ "convert": true })).await,
            refused(StatusCode::CONFLICT, "too_many_conversions")
        );

        let uri = format!("/conversions/{id}");
        let (status, _) = ask(&served.app, "admin", "DELETE", &uri, None).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) = ask(&served.app, "admin", "DELETE", &uri, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let uri = format!("/playbacks/{id}/parts/0.m4s");
        assert_eq!(served.get("alice", &uri).await.0, StatusCode::NOT_FOUND);
        let (status, _) = served.play("admin", json!({ "convert": true })).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn a_film_outside_its_directory_is_not_converted() {
        let served = served();
        served.folder.write("secret.mkv", b"secret");
        served
            .temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn.execute(
                    "UPDATE video_files SET file_path = replace(file_path, 'a.mkv', '../secret.mkv')",
                    [],
                )
                .unwrap())
            })
            .unwrap();

        assert_eq!(
            served.play("alice", json!({ "convert": true })).await,
            refused(StatusCode::NOT_FOUND, "not_found")
        );
        assert!(served.asked.starts().is_empty());
    }

    #[tokio::test]
    async fn switched_off_or_stopping_video_ends_every_conversion() {
        let served = served();
        for end in [Module::stopping as fn(&VideoModule), Module::switched_off] {
            served.stream("alice").await;
            let video = VideoModule::new(WatchRooms::new(), VideoMetadata::offline())
                .with_conversions(served.conversions.clone());

            end(&video);

            assert!(served.conversions.running().is_empty());
            let started = Instant::now();
            while served.asked.alive.load(std::sync::atomic::Ordering::SeqCst) > 0 {
                assert!(started.elapsed() < Duration::from_secs(20));
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    }

    #[tokio::test]
    async fn a_server_without_ffmpeg_converts_nothing_and_says_so() {
        let served = served();
        let app = crate::test_support::video_app(&served.temp);
        let uri = format!("/files/{}/playbacks", served.film);

        let request = served.request(json!({ "max_bitrate": 1_000_000 }));
        let (status, answer) = ask(&app, "alice", "POST", &uri, Some(request)).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(answer["converts_picture"], false);
        assert_eq!(answer["converts_sound"], false);
        let (_, settings) = ask(&app, "admin", "GET", "/conversion_settings", None).await;
        assert_eq!(
            settings,
            json!({ "pictures": "off", "at_once": 2, "encoder": null, "converts_hdr": false })
        );
        let (_, running) = ask(&app, "admin", "GET", "/conversions", None).await;
        assert_eq!(running, json!([]));
        for (method, uri) in [
            ("GET", "/playbacks/a/playlist.m3u8"),
            ("DELETE", "/playbacks/a"),
        ] {
            let (status, _) = ask(&app, "alice", method, uri, None).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
        }
    }
}
