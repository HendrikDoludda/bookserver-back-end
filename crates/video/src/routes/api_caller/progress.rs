//! The handlers of a user's progress in movies and episodes.

use std::{sync::Arc, time::SystemTime};

use axum::{extract::State, http::StatusCode, Json};

use crate::{
    data_models::{
        browse_model::{EpisodeEntry, PlayableEntry},
        progress_model::{EpisodeGroup, Progress, ProgressChange, Watchable, WatchedMark},
    },
    routes::{
        progress,
        readers::{EpisodeReader, MovieReader, SeasonReader, ShowReader},
    },
};
use bookserver_core::{
    db::{convert_system_time_to_unix_time, Database},
    error_types::AppErrors,
    models::WithId,
    routes::api_caller::extractors::{AuthSession, JsonBody},
};

/// `PATCH /api/v1/video/movies/{id}/progress` with `{"position_ms", "file_id"?, "watched_at"?}` or
/// `{"watched", "watched_at"?}`: the caller's progress as stored after it.
pub async fn set_movie_progress(
    movie: MovieReader,
    State(db): State<Arc<Database>>,
    JsonBody(change): JsonBody<ProgressChange>,
) -> Result<Json<Progress>, AppErrors> {
    let item = Watchable::Movie(movie.id);
    Ok(Json(
        progress::save_progress(db, movie.user_id, item, change, now()).await?,
    ))
}

/// `PATCH /api/v1/video/episodes/{id}/progress`, as a movie's.
pub async fn set_episode_progress(
    episode: EpisodeReader,
    State(db): State<Arc<Database>>,
    JsonBody(change): JsonBody<ProgressChange>,
) -> Result<Json<Progress>, AppErrors> {
    let item = Watchable::Episode(episode.id);
    Ok(Json(
        progress::save_progress(db, episode.user_id, item, change, now()).await?,
    ))
}

/// `PATCH /api/v1/video/shows/{id}/progress` with `{"watched"}`: marks each of its episodes.
pub async fn set_show_progress(
    show: ShowReader,
    State(db): State<Arc<Database>>,
    JsonBody(mark): JsonBody<WatchedMark>,
) -> Result<StatusCode, AppErrors> {
    let group = EpisodeGroup::Show(show.id);
    progress::mark_group(db, show.user_id, group, mark.watched, now()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PATCH /api/v1/video/seasons/{id}/progress` with `{"watched"}`: marks each of its episodes.
pub async fn set_season_progress(
    season: SeasonReader,
    State(db): State<Arc<Database>>,
    JsonBody(mark): JsonBody<WatchedMark>,
) -> Result<StatusCode, AppErrors> {
    let group = EpisodeGroup::Season(season.id);
    progress::mark_group(db, season.user_id, group, mark.watched, now()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/video/shows/{id}/next_episode`: the episode the caller goes on with; `null` while
/// they watched none, and once none is left.
pub async fn get_next_episode(
    show: ShowReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<Option<WithId<EpisodeEntry>>>, AppErrors> {
    Ok(Json(
        progress::next_episode(db, show.user_id, show.id).await?,
    ))
}

/// `GET /api/v1/video/continue_watching`: the movies the caller stopped in and the next episode of
/// each show they watch, at most 20, each with its `kind`, the latest watched first.
pub async fn get_continue_watching(
    AuthSession(session): AuthSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<PlayableEntry>>, AppErrors> {
    Ok(Json(
        progress::continue_watching(db, session.user_id).await?,
    ))
}

fn now() -> i64 {
    convert_system_time_to_unix_time(SystemTime::now())
}

#[cfg(test)]
mod tests {
    use axum::{http::StatusCode, Router};
    use serde_json::{json, Value};

    use crate::test_support::{
        ask, episode, episodes_file, file, library_with_directory, listed_ids, movie, season, show,
        signed_in, video_app, video_modules,
    };
    use bookserver_core::{
        db::Database,
        test_support::{unix_now, TempDatabase},
    };

    const MINUTE: i64 = 60_000;

    struct Served {
        temp: TempDatabase,
        app: Router,
    }

    fn served() -> Served {
        let temp = TempDatabase::open_with(&video_modules());
        signed_in(&temp, "alice");
        signed_in(&temp, "bob");
        let app = video_app(&temp);
        Served { temp, app }
    }

    impl Served {
        async fn get(&self, uri: &str) -> Value {
            let (status, answer) = ask(&self.app, "alice", "GET", uri, None).await;
            assert_eq!(status, StatusCode::OK, "{uri}: {answer}");
            answer
        }

        async fn patch(&self, uri: &str, body: Value) -> (StatusCode, Value) {
            ask(&self.app, "alice", "PATCH", uri, Some(body)).await
        }

        /// The place and the mark stored after `body`.
        async fn saved(&self, uri: &str, body: Value) -> (Option<i64>, bool) {
            let (status, answer) = self.patch(uri, body.clone()).await;
            assert_eq!(status, StatusCode::OK, "{body}: {answer}");
            (
                answer["position_ms"].as_i64(),
                answer["watched"].as_bool().unwrap(),
            )
        }

        fn insert<T: Send + 'static>(
            &self,
            rows: impl FnOnce(&rusqlite::Connection) -> T + Send + 'static,
        ) -> T {
            self.temp
                .db
                .setup_new_transaction(|conn| Ok(rows(conn)))
                .unwrap()
        }

        /// A movie of 100 minutes, and where its progress goes.
        fn movie(&self, title: &'static str) -> (i64, String) {
            let id = self.insert(move |conn| {
                let path = format!("/{title}");
                let (_, directory) = library_with_directory(conn, title, "movies", &path);
                let id = movie(conn, directory, title, None);
                let path = format!("{path}/a.mkv");
                file(conn, directory, &path, Some(id), Some(100 * MINUTE));
                id
            });
            (id, format!("/movies/{id}/progress"))
        }

        /// A show whose season 1 has `count` episodes, each in a file of its own.
        fn show(&self, title: &'static str, count: i64) -> (i64, i64, Vec<i64>) {
            self.insert(move |conn| {
                let path = format!("/{title}");
                let (_, directory) = library_with_directory(conn, title, "shows", &path);
                let show = show(conn, directory, title, None);
                let season = season(conn, show, 1);
                let episodes = (1..=count)
                    .map(|number| {
                        let id = episode(conn, season, number, None);
                        episodes_file(conn, directory, &format!("{path}/{number}.mkv"), &[id]);
                        id
                    })
                    .collect();
                (show, season, episodes)
            })
        }
    }

    fn rows(db: &Database) -> i64 {
        db.read_now(|conn| {
            Ok(conn
                .query_row("SELECT COUNT(*) FROM video_progress", [], |row| row.get(0))
                .unwrap())
        })
        .unwrap()
    }

    #[tokio::test]
    async fn a_place_is_kept_from_a_minute_on_and_the_last_tenth_is_watched() {
        let served = served();
        let (id, uri) = served.movie("Heat");
        let place = |minutes: i64| json!({ "position_ms": minutes * MINUTE });

        assert_eq!(
            served
                .saved(&uri, json!({ "position_ms": MINUTE - 1 }))
                .await,
            (None, false)
        );
        assert_eq!(rows(&served.temp.db), 0, "a wrong click leaves nothing");
        assert_eq!(served.saved(&uri, place(1)).await, (Some(MINUTE), false));
        assert_eq!(
            served.saved(&uri, place(89)).await,
            (Some(89 * MINUTE), false)
        );
        let shown = served.get(&format!("/movies/{id}")).await;
        assert_eq!(shown["position_ms"], 89 * MINUTE);
        assert_eq!(
            served.saved(&uri, json!({ "position_ms": 0 })).await,
            (None, false),
            "started over"
        );
        served.saved(&uri, place(50)).await;
        assert_eq!(served.saved(&uri, place(90)).await, (None, true));
        assert_eq!(
            served.saved(&uri, place(30)).await,
            (Some(30 * MINUTE), true),
            "watched again, it stays watched"
        );
        assert_eq!(rows(&served.temp.db), 1);
    }

    #[tokio::test]
    async fn a_mark_by_hand_takes_the_place_along() {
        let served = served();
        let (_, uri) = served.movie("Heat");
        served
            .saved(&uri, json!({ "position_ms": 5 * MINUTE }))
            .await;

        for watched in [true, false] {
            assert_eq!(
                served.saved(&uri, json!({ "watched": watched })).await,
                (None, watched)
            );
        }
        assert_eq!(served.get("/continue_watching").await, json!([]));
    }

    #[tokio::test]
    async fn a_place_reached_offline_counts_only_while_nothing_later_is_stored() {
        let served = served();
        let (_, uri) = served.movie("Heat");
        let now = unix_now();
        let reached =
            |minutes: i64, at: i64| json!({ "position_ms": minutes * MINUTE, "watched_at": at });

        assert_eq!(
            served.saved(&uri, reached(10, now - 500)).await,
            (Some(10 * MINUTE), false)
        );
        assert_eq!(
            served.saved(&uri, reached(5, now - 900)).await,
            (Some(10 * MINUTE), false)
        );
        for older in [
            json!({ "position_ms": 0, "watched_at": now - 900 }),
            json!({ "watched": true, "watched_at": now - 900 }),
            reached(95, now - 900),
        ] {
            assert_eq!(
                served.saved(&uri, older.clone()).await,
                (Some(10 * MINUTE), false),
                "{older}"
            );
        }
        assert_eq!(
            served.saved(&uri, reached(20, now + 9_999)).await,
            (Some(20 * MINUTE), false),
            "a clock running ahead counts as now"
        );
        assert_eq!(
            served
                .saved(&uri, json!({ "position_ms": 15 * MINUTE }))
                .await,
            (Some(15 * MINUTE), false)
        );
    }

    #[tokio::test]
    async fn a_change_that_is_no_one_place_or_mark_is_refused() {
        let served = served();
        let (_, uri) = served.movie("Heat");
        for body in [
            json!({}),
            json!({ "position_ms": -1 }),
            json!({ "position_ms": 5, "watched": true }),
            json!({ "file_id": 1, "watched": true }),
            json!({ "file_id": 1 }),
            json!({ "watched_at": 5 }),
            json!({ "position_ms": 5, "watched_at": 0 }),
            json!({ "position_ms": "5" }),
        ] {
            let refused = json!({ "error": "invalid_request" });
            assert_eq!(
                served.patch(&uri, body.clone()).await,
                (StatusCode::BAD_REQUEST, refused),
                "{body}"
            );
        }
        assert_eq!(rows(&served.temp.db), 0);
    }

    #[tokio::test]
    async fn the_length_is_that_of_the_version_played() {
        let served = served();
        let (id, uri) = served.movie("Heat");
        let (longer, elsewhere) = served.insert(move |conn| {
            let directory = 1;
            let longer = file(
                conn,
                directory,
                "/Heat/extended.mkv",
                Some(id),
                Some(200 * MINUTE),
            );
            let other = movie(conn, directory, "Other", None);
            let elsewhere = file(
                conn,
                directory,
                "/Heat/other.mkv",
                Some(other),
                Some(500 * MINUTE),
            );
            (longer, elsewhere)
        });
        let at = |file: i64| json!({ "position_ms": 95 * MINUTE, "file_id": file });

        assert_eq!(
            served.saved(&uri, at(longer)).await,
            (Some(95 * MINUTE), false)
        );
        assert_eq!(
            served.saved(&uri, at(elsewhere)).await,
            (None, true),
            "a file of another movie, or one gone, counts as the one that plays by default"
        );
    }

    #[tokio::test]
    async fn the_end_of_a_file_marks_every_episode_it_holds() {
        let served = served();
        let (show, _, episodes) = served.show("Archer", 3);
        let double = served.insert({
            let episodes = episodes.clone();
            move |conn| episodes_file(conn, 1, "/Archer/1-2.mkv", &episodes[..2])
        });
        let uri = format!("/episodes/{}/progress", episodes[0]);

        let middle = json!({ "position_ms": 50 * MINUTE, "file_id": double });
        assert_eq!(served.saved(&uri, middle).await, (Some(50 * MINUTE), false));
        let next = served.get(&format!("/shows/{show}/next_episode")).await;
        assert_eq!(next["id"], episodes[0]);
        let end = json!({ "position_ms": 99 * MINUTE, "file_id": double });
        assert_eq!(served.saved(&uri, end).await, (None, true));

        let listed = served.get(&format!("/shows/{show}/episodes")).await;
        let watched: Vec<&Value> = (0..3).map(|at| &listed[at]["watched"]).collect();
        assert_eq!(watched, [true, true, false]);
        let next = served.get(&format!("/shows/{show}/next_episode")).await;
        assert_eq!(next["id"], episodes[2]);
    }

    #[tokio::test]
    async fn a_show_and_a_season_mark_all_their_episodes() {
        let served = served();
        let (show, season, episodes) = served.show("Archer", 2);
        let (_, _, others) = served.show("Broadchurch", 1);
        let counts = |show: Value| (show["watched_count"].clone(), show["episode_count"].clone());
        let begun = json!({ "position_ms": 5 * MINUTE });
        served
            .saved(&format!("/episodes/{}/progress", episodes[1]), begun)
            .await;

        for (group, watched, expected) in [
            (format!("/shows/{show}"), true, 2),
            (format!("/shows/{show}"), false, 0),
            (format!("/seasons/{season}"), true, 2),
        ] {
            let uri = format!("{group}/progress");
            let (status, _) = served.patch(&uri, json!({ "watched": watched })).await;
            assert_eq!(status, StatusCode::NO_CONTENT);
            let shown = served.get(&format!("/shows/{show}")).await;
            assert_eq!(counts(shown), (json!(expected), json!(2)), "{group}");
            let shown = served.get(&format!("/episodes/{}", episodes[1])).await;
            assert_eq!(shown["position_ms"], Value::Null);
        }
        let other = served.get(&format!("/episodes/{}", others[0])).await;
        assert_eq!(other["watched"], false);
        let (status, _) = served
            .patch(&format!("/shows/{show}/progress"), json!({}))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn continue_watching_mixes_movies_with_each_shows_next_episode_latest_first() {
        let served = served();
        let now = unix_now();
        let (heat, heat_uri) = served.movie("Heat");
        let (_, alien_uri) = served.movie("Alien");
        let (archer, _, episodes) = served.show("Archer", 3);
        let (_, _, finished) = served.show("Broadchurch", 1);
        let place = |ago: i64| json!({ "position_ms": 5 * MINUTE, "watched_at": now - ago });
        let end = |ago: i64| json!({ "position_ms": 99 * MINUTE, "watched_at": now - ago });
        served.saved(&heat_uri, place(300)).await;
        served.saved(&alien_uri, end(1)).await;
        for (episode, body) in [
            (episodes[0], end(200)),
            (episodes[1], place(100)),
            (finished[0], end(50)),
        ] {
            served
                .saved(&format!("/episodes/{episode}/progress"), body)
                .await;
        }

        let found = served.get("/continue_watching").await;
        assert_eq!(listed_ids(&found), [episodes[1], heat]);
        assert_eq!(found[0]["kind"], "episode");
        assert_eq!(found[0]["show"]["id"], archer);
        assert_eq!(found[1]["kind"], "movie");
        assert_eq!(found[1]["position_ms"], 5 * MINUTE);

        let (_, others) = ask(&served.app, "bob", "GET", "/continue_watching", None).await;
        assert_eq!(others, json!([]), "each user has their own");
        let (_, others) = ask(&served.app, "bob", "GET", &format!("/movies/{heat}"), None).await;
        assert_eq!(others["position_ms"], Value::Null);
    }

    #[tokio::test]
    async fn continue_watching_holds_twenty() {
        let served = served();
        served.insert(|conn| {
            let (_, films) = library_with_directory(conn, "Films", "movies", "/f");
            let (_, series) = library_with_directory(conn, "Series", "shows", "/s");
            for at in 1..=25 {
                let movie = movie(conn, films, &format!("Movie {at}"), None);
                let show = show(conn, series, &format!("Show {at}"), None);
                let season = season(conn, show, 1);
                let episode = episode(conn, season, 1, None);
                conn.execute(
                    "INSERT INTO video_progress \
                     (user_id, movie_id, position_ms, watched, last_watched_at) \
                     VALUES (1, ?1, 70000, 0, ?2 * 2)",
                    [movie, at],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO video_progress \
                     (user_id, episode_id, position_ms, watched, last_watched_at) \
                     VALUES (1, ?1, 70000, 0, ?2 * 2 + 1)",
                    [episode, at],
                )
                .unwrap();
            }
        });

        let found = served.get("/continue_watching").await;
        let found = found.as_array().unwrap();
        assert_eq!(found.len(), 20);
        assert_eq!(found[0]["show"]["title"], "Show 25");
        assert_eq!(found[1]["title"], "Movie 25");
        assert_eq!(found[19]["title"], "Movie 16");
    }

    #[tokio::test]
    async fn a_place_survives_a_better_file_and_goes_with_its_movie() {
        let served = served();
        let (id, uri) = served.movie("Heat");
        served
            .saved(&uri, json!({ "position_ms": 5 * MINUTE }))
            .await;

        served.insert(move |conn| {
            file(conn, 1, "/Heat/4k.mkv", Some(id), Some(100 * MINUTE));
            conn.execute(
                "DELETE FROM video_files WHERE file_path = '/Heat/a.mkv'",
                [],
            )
            .unwrap();
        });
        let shown = served.get(&format!("/movies/{id}")).await;
        assert_eq!(shown["position_ms"], 5 * MINUTE);

        served.insert(|conn| {
            conn.execute_batch("DELETE FROM video_files; DELETE FROM video_movies;")
                .unwrap();
        });
        assert_eq!(rows(&served.temp.db), 0);
    }
}
