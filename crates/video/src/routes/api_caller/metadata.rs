//! The handlers about what TMDB and TVmaze say of movies and shows, all for admins.

use std::{sync::Arc, time::SystemTime};

use axum::{
    extract::{FromRef, FromRequestParts, State},
    http::{request::Parts, StatusCode},
    Json,
};

use crate::{
    data_models::{
        browse_model::{MovieEntry, WithDetails, WithFiles},
        metadata_model::{
            CandidateQuery, Candidates, ChangedSettings, ChosenEntry, Details, MetadataSettings,
            PassStatus, UnmatchedTitle,
        },
    },
    metadata::{VideoMetadata, WorkId},
    routes::{
        browse,
        metadata::{self, Desk},
    },
    video_module::VideoState,
};
use bookserver_core::{
    db::Database,
    error_types::AppErrors,
    modules::Modules,
    routes::api_caller::extractors::{AdminSession, JsonBody, PathParams, QueryParams},
    scanner::cover_image_retriever::Covers,
};

impl FromRequestParts<VideoState> for Desk {
    type Rejection = AppErrors;

    async fn from_request_parts(_: &mut Parts, state: &VideoState) -> Result<Self, AppErrors> {
        Ok(Desk {
            db: Arc::<Database>::from_ref(state),
            covers: Covers::from_ref(state),
            modules: Modules::from_ref(state),
            metadata: VideoMetadata::from_ref(state),
        })
    }
}

/// `GET /api/v1/video/movies/{id}/metadata/candidates?query=`: the entries TMDB finds for the
/// movie, best first — for the title and year of its files unless `query` says otherwise. 404
/// `not_found` for an unknown movie, 409 `sensitive_library` in a sensitive library and
/// `provider_key_missing` without a key, 400 `invalid_query` for a query of no or more than 200
/// characters, 502 `provider_key_refused` for a key TMDB doesn't take.
pub async fn get_movie_candidates(
    _admin: AdminSession,
    desk: Desk,
    PathParams(id): PathParams<i64>,
    QueryParams(query): QueryParams<CandidateQuery>,
) -> Result<Json<Candidates>, AppErrors> {
    let found = desk.candidates(WorkId::Movie(id), query, SystemTime::now());
    Ok(Json(found.await?))
}

/// `GET /api/v1/video/shows/{id}/metadata/candidates?query=&source=`, as for a movie, of the source
/// `source` names, TMDB without one; 409 `provider_switched_off` for TVmaze while it is off.
pub async fn get_show_candidates(
    _admin: AdminSession,
    desk: Desk,
    PathParams(id): PathParams<i64>,
    QueryParams(query): QueryParams<CandidateQuery>,
) -> Result<Json<Candidates>, AppErrors> {
    let found = desk.candidates(WorkId::Show(id), query, SystemTime::now());
    Ok(Json(found.await?))
}

/// `PUT /api/v1/video/movies/{id}/metadata_source` with `{"source", "entry_id"}`, or `{"tmdb_id"}`
/// as apps before version 38 send it: the movie matched to that entry, as `GET /video/movies/{id}` answers it; its portraits follow in the background. 404
/// `candidate_not_found` for an entry TMDB doesn't have, otherwise as the candidates refuse.
pub async fn choose_movie_entry(
    AdminSession(admin): AdminSession,
    desk: Desk,
    PathParams(id): PathParams<i64>,
    JsonBody(chosen): JsonBody<ChosenEntry>,
) -> Result<Json<WithFiles<MovieEntry, Details>>, AppErrors> {
    desk.choose(WorkId::Movie(id), chosen, SystemTime::now())
        .await?;
    Ok(Json(browse::movie(desk.db, admin.user_id, id).await?))
}

/// `PUT /api/v1/video/shows/{id}/metadata_source`, as for a movie; its seasons follow too.
pub async fn choose_show_entry(
    AdminSession(admin): AdminSession,
    desk: Desk,
    PathParams(id): PathParams<i64>,
    JsonBody(chosen): JsonBody<ChosenEntry>,
) -> Result<Json<WithDetails>, AppErrors> {
    desk.choose(WorkId::Show(id), chosen, SystemTime::now())
        .await?;
    Ok(Json(browse::show(desk.db, admin.user_id, id).await?))
}

/// `DELETE /api/v1/video/movies/{id}/metadata_source`: all that was said of the movie is forgotten, and
/// no pass looks it up again until an admin chooses an entry; answers the movie as it is now.
pub async fn forget_movie_entry(
    AdminSession(admin): AdminSession,
    desk: Desk,
    PathParams(id): PathParams<i64>,
) -> Result<Json<WithFiles<MovieEntry, Details>>, AppErrors> {
    desk.forget(WorkId::Movie(id), SystemTime::now()).await?;
    Ok(Json(browse::movie(desk.db, admin.user_id, id).await?))
}

/// `DELETE /api/v1/video/shows/{id}/metadata_source`, as for a movie.
pub async fn forget_show_entry(
    AdminSession(admin): AdminSession,
    desk: Desk,
    PathParams(id): PathParams<i64>,
) -> Result<Json<WithDetails>, AppErrors> {
    desk.forget(WorkId::Show(id), SystemTime::now()).await?;
    Ok(Json(browse::show(desk.db, admin.user_id, id).await?))
}

/// `GET /api/v1/video/metadata/unmatched`: the movies, then the shows that are matched to no
/// entry, by title, those of sensitive libraries left out.
pub async fn get_unmatched(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<UnmatchedTitle>>, AppErrors> {
    Ok(Json(metadata::unmatched(db).await?))
}

/// `POST /api/v1/video/metadata/scan`: 202 with the status of the bulk pass started; 409
/// `provider_key_missing` while no source may be asked, `metadata_scan_in_progress` while a pass runs.
pub async fn scan_videos(
    _admin: AdminSession,
    desk: Desk,
) -> Result<(StatusCode, Json<PassStatus>), AppErrors> {
    Ok((StatusCode::ACCEPTED, Json(desk.scan().await?)))
}

/// `GET /api/v1/video/metadata/scan/status`.
pub async fn video_scan_status(
    _admin: AdminSession,
    State(metadata): State<VideoMetadata>,
) -> Json<PassStatus> {
    Json(metadata.jobs.status())
}

/// `GET /api/v1/video/metadata/settings`: the language TMDB is asked in, whether TVmaze is on, and
/// the sources that can be asked for a show now.
pub async fn get_metadata_settings(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<MetadataSettings>, AppErrors> {
    Ok(Json(metadata::settings(db).await?))
}

/// `PUT /api/v1/video/metadata/settings` with `{"language", "tvmaze"}`: TMDB is asked in it from now
/// on, and all is fetched again in the background; without `tvmaze`, its switch stays; 400 `invalid_request` for what is neither like `de` nor
/// like `pt-BR`.
pub async fn set_metadata_settings(
    _admin: AdminSession,
    desk: Desk,
    JsonBody(changed): JsonBody<ChangedSettings>,
) -> Result<Json<MetadataSettings>, AppErrors> {
    Ok(Json(desk.change_settings(changed).await?))
}

#[cfg(test)]
mod tests {
    use axum::{http::StatusCode, Router};
    use serde_json::{json, Value};

    use crate::{
        database_related_scripts::db_video_metadata,
        metadata::{VideoMetadata, WorkId},
        test_support::{
            ask, episode, found, library_with_directory, listed_ids, movie, movie_answer,
            movie_hit, season, season_answer, set_tmdb_key, show, show_answer, signed_in,
            tvmaze_found, tvmaze_hit, tvmaze_show, video_app_asking, video_modules, SourceStub,
        },
    };
    use bookserver_core::{
        routes::email_helper::Mailer,
        test_support::{encoded_image, TempDatabase},
    };

    /// A server with an admin, a member, a film and a show, TMDB and TVmaze being stand-ins.
    struct Served {
        temp: TempDatabase,
        app: Router,
        tmdb: SourceStub,
        tvmaze: SourceStub,
        metadata: VideoMetadata,
        films: i64,
        film: i64,
        series: i64,
        episode: i64,
    }

    impl Served {
        async fn new() -> Served {
            let temp = TempDatabase::open_with(&video_modules());
            signed_in(&temp, "admin");
            signed_in(&temp, "member");
            set_tmdb_key(&temp, "a-long-token-of-tmdbs");
            let (films, film, series, episode) = temp
                .db
                .setup_new_transaction(|conn| {
                    conn.execute("UPDATE users SET role = 'admin' WHERE id = 1", [])
                        .unwrap();
                    let (films, folder) = library_with_directory(conn, "Films", "movies", "/films");
                    let (_, shows) = library_with_directory(conn, "Shows", "shows", "/shows");
                    let film = movie(conn, folder, "Hitze", Some(1995));
                    let series = show(conn, shows, "Breaking Bad", None);
                    let one = season(conn, series, 1);
                    Ok((films, film, series, episode(conn, one, 1, None)))
                })
                .unwrap();
            let tmdb = SourceStub::start().await;
            tmdb.says("/movie/949", movie_answer(949, "Heat"))
                .says("/tv/1396", show_answer(1396, "Breaking Bad", &[]))
                .says(
                    "/tv/1396/season/1",
                    season_answer(1, &[(1, "Pilot", "He cooks.", "2008-01-20")]),
                );
            let tvmaze = SourceStub::start().await;
            tvmaze.says(
                "/shows/169",
                tvmaze_show(169, "Breaking Bad", &[(1, Some(1), "Pilot", "2008-01-20")]),
            );
            let metadata = tmdb.metadata().with_tvmaze_at(&tvmaze.stub.url);
            Served {
                app: video_app_asking(&temp, metadata.clone()),
                temp,
                tmdb,
                tvmaze,
                metadata,
                films,
                film,
                series,
                episode,
            }
        }

        async fn admin(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
            ask(&self.app, "admin", method, uri, body).await
        }

        async fn get(&self, name: &str, uri: &str) -> Value {
            let (status, answer) = ask(&self.app, name, "GET", uri, None).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {answer}");
            answer
        }

        fn sql(&self, statement: &str) {
            self.temp
                .db
                .setup_new_transaction(|conn| {
                    conn.execute_batch(statement).unwrap();
                    Ok(())
                })
                .unwrap();
        }
    }

    fn refused(status: StatusCode, key: &str) -> (StatusCode, Value) {
        (status, json!({ "error": key }))
    }

    #[tokio::test]
    async fn every_route_about_tmdb_is_an_admins_alone() {
        let served = Served::new().await;
        let (film, series) = (served.film, served.series);
        for (method, uri, body) in [
            ("GET", format!("/movies/{film}/metadata/candidates"), None),
            ("GET", format!("/shows/{series}/metadata/candidates"), None),
            (
                "PUT",
                format!("/movies/{film}/metadata_source"),
                Some(json!({ "tmdb_id": 949 })),
            ),
            (
                "PUT",
                format!("/shows/{series}/metadata_source"),
                Some(json!({ "tmdb_id": 1396 })),
            ),
            ("DELETE", format!("/movies/{film}/metadata_source"), None),
            ("DELETE", format!("/shows/{series}/metadata_source"), None),
            ("GET", "/metadata/unmatched".to_string(), None),
            ("POST", "/metadata/scan".to_string(), None),
            ("GET", "/metadata/scan/status".to_string(), None),
            ("GET", "/metadata/settings".to_string(), None),
            (
                "PUT",
                "/metadata/settings".to_string(),
                Some(json!({ "language": "de" })),
            ),
        ] {
            let (status, _) = ask(&served.app, "member", method, &uri, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
        }
        assert!(served.tmdb.asked().is_empty());
    }

    #[tokio::test]
    async fn candidates_are_those_of_the_title_and_year_then_of_the_title_or_of_the_admins_words() {
        let served = Served::new().await;
        let uri = format!("/movies/{}/metadata/candidates", served.film);
        served.tmdb.says(
            "/search/movie",
            found(&[movie_hit(949, "Heat", "Heat", "1995-12-15")]),
        );

        let (status, answer) = served.admin("GET", &uri, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            answer,
            json!({ "query": "Hitze", "candidates": [{
                "source": "tmdb", "entry_id": 949,
                "tmdb_id": 949, "title": "Heat", "original_title": "Heat", "year": 1995,
                "overview": "A film.",
                "poster_url": "https://image.tmdb.org/t/p/w342/hit.jpg"
            }] })
        );
        let (_, answer) = served
            .admin("GET", &format!("{uri}?query=%20Heat%202%20"), None)
            .await;
        assert_eq!(answer["query"], "Heat 2");
        let seen = served.tmdb.stub.take_seen();
        assert!(seen[0].uri.contains("primary_release_year=1995"));
        assert!(!seen[1].uri.contains("primary_release_year"));

        served.sql("DELETE FROM metadata_cache");
        served.tmdb.says("/search/movie", found(&[]));
        served.admin("GET", &uri, None).await;
        let seen = served.tmdb.stub.take_seen();
        assert_eq!(seen.len(), 2, "without the year once it found nothing");
        assert!(!seen[1].uri.contains("primary_release_year"));
    }

    #[tokio::test]
    async fn a_search_says_why_it_is_refused() {
        let served = Served::new().await;
        let uri = format!("/movies/{}/metadata/candidates", served.film);
        for query in ["", "%20", &"x".repeat(201)] {
            assert_eq!(
                served
                    .admin("GET", &format!("{uri}?query={query}"), None)
                    .await,
                refused(StatusCode::BAD_REQUEST, "invalid_query")
            );
        }
        assert_eq!(
            served
                .admin("GET", "/movies/99/metadata/candidates", None)
                .await,
            refused(StatusCode::NOT_FOUND, "not_found")
        );
        served.tmdb.refuse(Some(StatusCode::UNAUTHORIZED));
        assert_eq!(
            served.admin("GET", &uri, None).await,
            refused(StatusCode::BAD_GATEWAY, "provider_key_refused")
        );
        served.sql("DELETE FROM metadata_provider_keys");
        assert_eq!(
            served.admin("GET", &uri, None).await,
            refused(StatusCode::CONFLICT, "provider_key_missing")
        );
        served.sql("UPDATE library SET is_sensitive = 1");
        assert_eq!(
            served.admin("GET", &uri, None).await,
            refused(StatusCode::CONFLICT, "sensitive_library")
        );
    }

    #[tokio::test]
    async fn a_chosen_movie_answers_all_tmdb_says_and_only_an_admin_sees_who_matched_it() {
        let served = Served::new().await;
        let uri = format!("/movies/{}", served.film);
        let source = format!("{uri}/metadata_source");

        let (status, answer) = served
            .admin("PUT", &source, Some(json!({ "tmdb_id": 949 })))
            .await;

        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["title"], "Heat", "TMDB's title is shown");
        assert_eq!(answer["matched"], "admin");
        assert_eq!(answer["rating"], 7.9);
        assert_eq!(answer["has_poster"], true, "it is here already");
        let details = &answer["details"];
        assert_eq!(details["source"], "tmdb");
        assert_eq!(details["imdb_id"], "tt0113277");
        assert_eq!(details["overview"], "About Heat.");
        assert_eq!(details["released_on"], "1995-12-15");
        assert_eq!(details["studios"], json!(["Regency Enterprises"]));
        assert_eq!(
            details["genres"],
            json!([{ "id": 28, "name": "Action" }, { "id": 80, "name": "Crime" }])
        );
        assert_eq!(details["people"][0]["kind"], "director");
        assert_eq!(details["people"][2]["role"], "Vincent");

        served.metadata.jobs.idle().await;
        let seen = served.get("member", &uri).await;
        assert_eq!(seen.get("matched"), None, "a member isn't told");
        let tag = seen["details"]["people"][2]["portrait_tag"].as_str();
        assert_eq!(tag.map(str::len), Some(16), "the pass fetched the portrait");
        for (at, expected) in [
            (2, StatusCode::OK),
            // There is none of the director.
            (0, StatusCode::NOT_FOUND),
        ] {
            let portrait = format!("/people/{}/portrait", seen["details"]["people"][at]["id"]);
            let (status, _) = ask(&served.app, "member", "GET", &portrait, None).await;
            assert_eq!(status, expected);
        }
        for word in ["hitze", "heat"] {
            let found = served.get("member", &format!("/search?query={word}")).await;
            assert_eq!(listed_ids(&found["movies"]), [served.film], "{word}");
        }

        assert_eq!(
            served
                .admin("PUT", &source, Some(json!({ "tmdb_id": 5 })))
                .await,
            refused(StatusCode::NOT_FOUND, "candidate_not_found")
        );
        assert_eq!(served.get("member", &uri).await["title"], "Heat");
    }

    #[tokio::test]
    async fn a_chosen_shows_seasons_follow_in_the_background() {
        let served = Served::new().await;
        let source = format!("/shows/{}/metadata_source", served.series);

        let (status, answer) = served
            .admin("PUT", &source, Some(json!({ "tmdb_id": 1396 })))
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["details"]["status"], "ended");
        assert_eq!(answer["details"]["ended_on"], "2013-09-29");
        assert_eq!(answer["year"], 2008, "its files give none");

        served.metadata.jobs.idle().await;
        let seen = served
            .get("member", &format!("/episodes/{}", served.episode))
            .await;
        assert_eq!(seen["title"], "Pilot");
        assert_eq!(seen["rating"], 8.2);
        assert_eq!(seen["has_still"], true);
        assert_eq!(
            seen["details"],
            json!({ "source": "tmdb", "overview": "He cooks.", "released_on": "2008-01-20" })
        );
        assert_eq!(seen["aired_on"], Value::Null, "it is known by its number");
        let seasons = served
            .get("member", &format!("/shows/{}/seasons", served.series))
            .await;
        assert_eq!(
            seasons[0]["title"],
            Value::Null,
            "\"Season 1\" says nothing"
        );
        assert_eq!(seasons[0]["has_poster"], true);
    }

    #[tokio::test]
    async fn a_forgotten_match_leaves_what_the_files_say_and_is_listed() {
        let served = Served::new().await;
        let source = format!("/movies/{}/metadata_source", served.film);
        served
            .admin("PUT", &source, Some(json!({ "tmdb_id": 949 })))
            .await;
        served.metadata.jobs.idle().await;

        let (status, answer) = served.admin("DELETE", &source, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(answer["title"], "Hitze");
        assert_eq!(answer["details"], Value::Null);
        assert_eq!(answer["has_poster"], false);
        assert_eq!(answer.get("matched"), None);

        let (_, listed) = served.admin("GET", "/metadata/unmatched", None).await;
        assert_eq!(
            listed[0],
            json!({
                "kind": "movie", "id": served.film, "title": "Hitze", "year": 1995,
                "library_id": served.films, "left_alone": true
            })
        );
        assert_eq!(listed[1]["kind"], "show");
        assert_eq!(listed[1]["left_alone"], false);

        // Also where nothing may be looked up: forgetting asks nobody.
        served.sql("UPDATE library SET is_sensitive = 1");
        let (status, _) = served.admin("DELETE", &source, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            served
                .admin("DELETE", "/movies/99/metadata_source", None)
                .await,
            refused(StatusCode::NOT_FOUND, "not_found")
        );
    }

    #[tokio::test]
    async fn a_pass_is_started_by_hand_and_says_how_it_went() {
        let served = Served::new().await;
        let (_, idle) = served.admin("GET", "/metadata/scan/status", None).await;
        assert_eq!(idle, json!({ "current": null, "last": null }));

        let (status, started) = served.admin("POST", "/metadata/scan", None).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(started["current"]["titles"], 0);
        served.metadata.jobs.idle().await;
        let (_, ended) = served.admin("GET", "/metadata/scan/status", None).await;
        assert_eq!(ended["last"]["outcome"], "completed");
        assert_eq!(ended["last"]["titles"], 2);

        served.sql("DELETE FROM metadata_provider_keys");
        assert_eq!(
            served.admin("POST", "/metadata/scan", None).await,
            refused(StatusCode::CONFLICT, "provider_key_missing")
        );
    }

    #[tokio::test]
    async fn the_language_is_changed_and_all_is_fetched_again_in_it() {
        let served = Served::new().await;
        let source = format!("/movies/{}/metadata_source", served.film);
        served
            .admin("PUT", &source, Some(json!({ "tmdb_id": 949 })))
            .await;
        served.metadata.jobs.idle().await;
        served
            .tmdb
            .says("/movie/949?de", movie_answer(949, "Auf Deutsch"));
        let settings = "/metadata/settings";
        let (_, before) = served.admin("GET", settings, None).await;
        assert_eq!(
            before,
            json!({ "language": "en", "tvmaze": false, "shows_from": ["tmdb"] })
        );

        for wrong in ["", "german", "de&x=y", "DE"] {
            assert_eq!(
                served
                    .admin("PUT", settings, Some(json!({ "language": wrong })))
                    .await,
                refused(StatusCode::BAD_REQUEST, "invalid_request")
            );
        }
        let body = Some(json!({ "language": "de" }));
        let (status, answer) = served.admin("PUT", settings, body).await;
        let german = json!({ "language": "de", "tvmaze": false, "shows_from": ["tmdb"] });
        assert_eq!((status, answer), (StatusCode::OK, german.clone()));
        assert_eq!(served.admin("GET", settings, None).await.1, german);
        served.metadata.jobs.idle().await;
        let film = served
            .get("member", &format!("/movies/{}", served.film))
            .await;
        assert_eq!(film["title"], "Auf Deutsch");
    }

    #[tokio::test]
    async fn a_library_lists_its_genres_and_keeps_to_one_and_orders_by_rating() {
        let served = Served::new().await;
        let more = served
            .temp
            .db
            .setup_new_transaction(|conn| {
                Ok([
                    movie(conn, 1, "Alien", None),
                    movie(conn, 1, "Unrated", None),
                ])
            })
            .unwrap();
        let mut few = movie_answer(5, "Few votes");
        few["vote_count"] = json!(9);
        few["vote_average"] = json!(10.0);
        few["genres"] = json!([{ "id": 99, "name": "Ärzte" }]);
        let mut alien = movie_answer(348, "Alien");
        alien["vote_average"] = json!(8.2);
        alien["genres"] = json!([{ "id": 27, "name": "Horror" }]);
        served.tmdb.says("/movie/348", alien).says("/movie/5", few);
        for (film, entry) in [(served.film, 949), (more[0], 348), (more[1], 5)] {
            let uri = format!("/movies/{film}/metadata_source");
            let chosen = Some(json!({ "tmdb_id": entry }));
            assert_eq!(served.admin("PUT", &uri, chosen).await.0, StatusCode::OK);
        }

        let library = format!("/libraries/{}", served.films);
        let genres = served.get("member", &format!("{library}/genres")).await;
        let names: Vec<&str> = genres
            .as_array()
            .unwrap()
            .iter()
            .map(|genre| genre["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["Action", "Ärzte", "Crime", "Horror"]);
        let listed = |query: &str| {
            let uri = format!("{library}/movies?{query}");
            let served = &served;
            async move { listed_ids(&served.get("member", &uri).await) }
        };
        assert_eq!(listed("genre=27").await, [more[0]]);
        assert!(listed("genre=12345").await.is_empty());
        assert_eq!(
            listed("sort=rating").await,
            [more[0], served.film, more[1]],
            "nine votes are no rating"
        );
        assert_eq!(
            listed("sort=rating&direction=asc").await,
            [served.film, more[0], more[1]]
        );
    }

    #[tokio::test]
    async fn the_own_poster_is_sent_before_tmdbs_and_its_tag_changes_with_it() {
        let served = Served::new().await;
        let uri = format!("/movies/{}", served.film);
        served
            .admin(
                "PUT",
                &format!("{uri}/metadata_source"),
                Some(json!({ "tmdb_id": 949 })),
            )
            .await;
        let tmdbs = served.get("member", &uri).await["poster_tag"].clone();
        assert!(tmdbs.is_string());

        let own = encoded_image(image::ImageFormat::Png, 4, 4);
        let covers = served.temp.core_state(Mailer::Disabled).covers;
        std::fs::write(covers.path_of("0123456789abcdef0123.png"), own).unwrap();
        served.sql("UPDATE video_movies SET poster_image = '0123456789abcdef0123.png'");

        assert_eq!(
            served.get("member", &uri).await["poster_tag"],
            "0123456789abcdef"
        );
        let shown = served
            .temp
            .db
            .read_now(|conn| {
                Ok(db_video_metadata::shown_picture(
                    conn,
                    db_video_metadata::PictureSlot::WorkPoster(WorkId::Movie(served.film)),
                )?)
            })
            .unwrap();
        assert_eq!(shown.as_deref(), Some("0123456789abcdef0123.png"));
    }

    #[tokio::test]
    async fn tvmaze_is_asked_only_once_an_admin_switched_it_on() {
        let served = Served::new().await;
        let settings = "/metadata/settings";
        let show = format!("/shows/{}", served.series);
        let candidates = format!("{show}/metadata/candidates?source=tvmaze");
        let source = format!("{show}/metadata_source");
        let entry = json!({ "source": "tvmaze", "entry_id": 169 });
        let off = refused(StatusCode::CONFLICT, "provider_switched_off");
        assert_eq!(served.admin("GET", &candidates, None).await, off);
        assert_eq!(served.admin("PUT", &source, Some(entry.clone())).await, off);
        served.admin("POST", "/metadata/scan", None).await;
        served.metadata.jobs.idle().await;
        assert!(served.tvmaze.asked().is_empty());

        let on = Some(json!({ "language": "de", "tvmaze": true }));
        let (_, answer) = served.admin("PUT", settings, on).await;
        assert_eq!(
            answer,
            json!({ "language": "de", "tvmaze": true, "shows_from": ["tmdb", "tvmaze"] })
        );
        // An app that knows no switch leaves it as it is.
        let old = Some(json!({ "language": "en" }));
        let (_, answer) = served.admin("PUT", settings, old).await;
        assert_eq!(answer["tvmaze"], true);
        served.metadata.jobs.idle().await;
        served.tvmaze.asked();

        served.tvmaze.says(
            "/search/shows?q=Bad",
            tvmaze_found(&[tvmaze_hit(169, "Breaking Bad", "2008-01-20")]),
        );
        let (status, answer) = served
            .admin("GET", &format!("{candidates}&query=Bad"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(
            answer["candidates"],
            json!([{
                "source": "tvmaze", "entry_id": 169, "tmdb_id": null, "title": "Breaking Bad",
                "original_title": null, "year": 2008, "overview": "A show.",
                "poster_url": "https://static.tvmaze.com/uploads/images/medium_portrait/0/169.jpg"
            }])
        );

        let (status, answer) = served.admin("PUT", &source, Some(entry)).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["rating"], 9.2, "though nobody knows of how many");
        assert_eq!(answer["has_poster"], true);
        let details = &answer["details"];
        assert_eq!(details["source"], "tvmaze");
        assert_eq!(details["entry_id"], 169);
        assert_eq!(details["tmdb_id"], Value::Null);
        served.metadata.jobs.idle().await;
        let uri = format!("/episodes/{}", served.episode);
        let episode = served.get("member", &uri).await;
        assert_eq!(episode["title"], "Pilot");
        assert_eq!(episode["rating"], 8.2);
        assert_eq!(episode["has_still"], true);
        assert_eq!(episode["details"]["source"], "tvmaze");

        served.tvmaze.refuse(Some(StatusCode::TOO_MANY_REQUESTS));
        let (status, answer) = served
            .admin("GET", &format!("{candidates}&query=More"), None)
            .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(answer["error"], "provider_rate_limited");
    }

    #[tokio::test]
    async fn an_entry_is_chosen_by_source_and_number_or_by_tmdbs_number_alone() {
        let served = Served::new().await;
        served
            .sql("INSERT INTO video_metadata_settings (id, language, tvmaze) VALUES (1, 'en', 1)");
        let film = format!("/movies/{}", served.film);
        let source = format!("{film}/metadata_source");
        let invalid = refused(StatusCode::BAD_REQUEST, "invalid_request");
        for wrong in [
            json!({}),
            json!({ "source": "tmdb" }),
            json!({ "entry_id": 949 }),
            json!({ "source": "tmdb", "entry_id": 949, "tmdb_id": 5 }),
            json!({ "source": "elsewhere", "entry_id": 949 }),
            // It has no movies.
            json!({ "source": "tvmaze", "entry_id": 169 }),
        ] {
            let answer = served.admin("PUT", &source, Some(wrong.clone())).await;
            assert_eq!(answer, invalid, "{wrong}");
        }
        let candidates = format!("{film}/metadata/candidates?source=tvmaze");
        assert_eq!(served.admin("GET", &candidates, None).await, invalid);
        for right in [
            json!({ "source": "tmdb", "entry_id": 949 }),
            json!({ "tmdb_id": 949 }),
        ] {
            let (status, answer) = served.admin("PUT", &source, Some(right)).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(answer["details"]["entry_id"], 949);
            assert_eq!(answer["details"]["tmdb_id"], 949);
        }
        assert!(served
            .tvmaze
            .asked()
            .iter()
            .all(|path| path != "/shows/169"));
    }

    #[tokio::test]
    async fn without_tmdbs_key_tvmaze_alone_can_be_asked_and_only_for_shows() {
        let served = Served::new().await;
        served.sql(
            "INSERT INTO video_metadata_settings (id, language, tvmaze) VALUES (1, 'en', 1); \
             DELETE FROM metadata_provider_keys;",
        );
        let (_, settings) = served.admin("GET", "/metadata/settings", None).await;
        assert_eq!(settings["shows_from"], json!(["tvmaze"]));
        let missing = refused(StatusCode::CONFLICT, "provider_key_missing");
        for uri in [
            format!("/movies/{}/metadata/candidates", served.film),
            format!("/shows/{}/metadata/candidates", served.series),
        ] {
            assert_eq!(served.admin("GET", &uri, None).await, missing, "{uri}");
        }
        let (status, _) = served.admin("POST", "/metadata/scan", None).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        served.metadata.jobs.idle().await;
        let (_, ended) = served.admin("GET", "/metadata/scan/status", None).await;
        assert_eq!(ended["last"]["titles"], 1, "the show, not the film");
        assert!(served.tmdb.asked().is_empty());
    }
}
