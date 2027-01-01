//! The extractor of video's member routes: a valid session of a user who may see what the path's
//! `{id}` names; 404 `not_found` otherwise, as for one that doesn't exist.

use std::{marker::PhantomData, sync::Arc};

use axum::{
    extract::{FromRef, FromRequestParts},
    http::request::Parts,
};

use crate::{
    database_related_scripts::db_visibility::{self, InDirectory},
    video_models::{Episode, Movie, Season, Show, Track, VideoFile},
};
use bookserver_core::{
    db::Database,
    error_types::AppErrors,
    routes::api_caller::extractors::{caller_seeing, PathId},
};

/// The caller sees the one of `T` that `{id}` names.
pub struct Reader<T> {
    pub user_id: i64,
    pub id: i64,
    of: PhantomData<T>,
}

pub type MovieReader = Reader<Movie>;
pub type ShowReader = Reader<Show>;
pub type SeasonReader = Reader<Season>;
pub type EpisodeReader = Reader<Episode>;
pub type FileReader = Reader<VideoFile>;
pub type SubtitleReader = Reader<Track>;

/// The caller sees a movie or a show that the person `{id}` is credited in.
pub struct PersonReader {
    pub id: i64,
}

impl<S> FromRequestParts<S> for PersonReader
where
    S: Send + Sync,
    Arc<Database>: FromRef<S>,
{
    type Rejection = AppErrors;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let (_, PathId { id }) = caller_seeing(parts, state, |conn, user_id, path: &PathId| {
            db_visibility::sees_person(conn, user_id, path.id)
        })
        .await?;
        Ok(PersonReader { id })
    }
}

impl<T, S> FromRequestParts<S> for Reader<T>
where
    T: InDirectory,
    S: Send + Sync,
    Arc<Database>: FromRef<S>,
{
    type Rejection = AppErrors;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let (user_id, PathId { id }) =
            caller_seeing(parts, state, |conn, user_id, path: &PathId| {
                db_visibility::sees::<T>(conn, user_id, path.id)
            })
            .await?;
        Ok(Reader {
            user_id,
            id,
            of: PhantomData,
        })
    }
}

#[cfg(test)]
mod tests {
    use axum::{http::StatusCode, Router};
    use serde_json::{json, Value};

    use crate::{
        database_related_scripts::db_video::{set_tracks, tracks_of},
        test_support::{
            ask, episode, episodes_file, file, library_with_directory, listed_ids, movie, season,
            show, signed_in, video_app, video_modules,
        },
        video_models::{Track, TrackKind, TrackSource},
    };
    use bookserver_core::{
        scanner::cover_image_retriever::Covers,
        test_support::{canonical, restrict, TempDatabase, TempDir},
    };

    /// A library of movies and one of shows, with every row a route may name.
    struct Shelf {
        libraries: [i64; 2],
        movie: i64,
        show: i64,
        /// Each route that answers something of it: the method, the path and the body.
        routes: Vec<(&'static str, String, Option<Value>)>,
    }

    /// Everything is called `name`, in files that are there, with pictures that are too.
    fn shelf(temp: &TempDatabase, folder: &TempDir, name: &'static str) -> Shelf {
        let root = folder.write(&format!("{name}/a.mkv"), b"film");
        folder.write(&format!("{name}/a.srt"), b"text");
        folder.write(&format!("{name}/b.mkv"), b"episode");
        let root = canonical(root.parent().unwrap());
        temp.db
            .setup_new_transaction(|conn| {
                let (films, directory) = library_with_directory(conn, name, "movies", &root);
                let series_path = format!("{root}/series");
                let (series, shows) = library_with_directory(conn, name, "shows", &series_path);
                let movie = movie(conn, directory, name, None);
                let film_path = format!("{root}/a.mkv");
                let film = file(conn, directory, &film_path, Some(movie), Some(6_000_000));
                let beside = TrackSource::File(format!("{root}/a.srt"));
                let beside = Track::new(TrackKind::Subtitle, beside, "subrip".to_string());
                set_tracks(conn, film, &[beside])?;
                let subtitle = tracks_of(conn, film)?[0].id;
                let show = show(conn, shows, name, None);
                let season = season(conn, show, 1);
                let episode = episode(conn, season, 1, Some(name));
                episodes_file(conn, shows, &format!("{root}/b.mkv"), &[episode]);
                conn.execute_batch(
                    "UPDATE video_movies SET poster_image = 'p.png', backdrop_image = 'p.png'; \
                     UPDATE video_shows SET poster_image = 'p.png', backdrop_image = 'p.png'; \
                     UPDATE video_seasons SET poster_image = 'p.png'; \
                     UPDATE video_episodes SET still_image = 'p.png';",
                )
                .unwrap();
                // Someone credited in this shelf's movie alone.
                conn.execute_batch(&format!(
                    "INSERT INTO video_people \
                     (id, name, portrait_path, portrait_image, portrait_fetched_at) \
                     VALUES ({movie}, '{name}', '/a.jpg', 'p.png', 5); \
                     INSERT INTO video_metadata (movie_id, entry_id, matched_by, matched_at, \
                     matched_name, fetched_at, language, title) \
                     VALUES ({movie}, 7, 'auto', 5, 'x', 5, 'en', '{name}'); \
                     INSERT INTO video_credits (metadata_id, position, person_id, kind) \
                     VALUES (last_insert_rowid(), 0, {movie}, 'actor');",
                ))
                .unwrap();
                let mut routes: Vec<_> = [
                    format!("/libraries/{films}/movies"),
                    format!("/libraries/{films}/genres"),
                    format!("/libraries/{series}/genres"),
                    format!("/people/{movie}/portrait"),
                    format!("/libraries/{series}/shows"),
                    format!("/movies/{movie}"),
                    format!("/movies/{movie}/poster"),
                    format!("/movies/{movie}/backdrop"),
                    format!("/shows/{show}"),
                    format!("/shows/{show}/seasons"),
                    format!("/shows/{show}/episodes"),
                    format!("/shows/{show}/next_episode"),
                    format!("/shows/{show}/poster"),
                    format!("/shows/{show}/backdrop"),
                    format!("/seasons/{season}/episodes"),
                    format!("/seasons/{season}/poster"),
                    format!("/episodes/{episode}"),
                    format!("/episodes/{episode}/still"),
                    format!("/files/{film}/file"),
                    format!("/subtitles/{subtitle}/file"),
                ]
                .map(|uri| ("GET", uri, None))
                .into();
                routes.extend(
                    [
                        format!("/shows/{show}/progress"),
                        format!("/seasons/{season}/progress"),
                        format!("/episodes/{episode}/progress"),
                        format!("/movies/{movie}/progress"),
                    ]
                    .map(|uri| ("PATCH", uri, Some(json!({ "watched": false })))),
                );
                Ok(Shelf {
                    libraries: [films, series],
                    movie,
                    show,
                    routes,
                })
            })
            .unwrap()
    }

    async fn statuses(app: &Router, shelf: &Shelf) -> Vec<(String, StatusCode, Value)> {
        let mut found = Vec::new();
        for (method, uri, body) in &shelf.routes {
            let (status, answer) = ask(app, "child", method, uri, body.clone()).await;
            found.push((format!("{method} {uri}"), status, answer));
        }
        found
    }

    #[tokio::test]
    async fn every_route_answers_404_for_what_is_hidden_and_works_for_the_rest() {
        let (temp, folder) = (TempDatabase::open_with(&video_modules()), TempDir::new());
        signed_in(&temp, "child");
        let app = video_app(&temp);
        let covers: Covers = temp
            .core_state(bookserver_core::routes::email_helper::Mailer::Disabled)
            .covers;
        std::fs::write(covers.path_of("p.png"), b"png").unwrap();
        let (kids, adults) = (
            shelf(&temp, &folder, "Kids"),
            shelf(&temp, &folder, "Adults"),
        );
        for (route, status, answer) in statuses(&app, &adults).await {
            assert!(status.is_success(), "{route}: {status} {answer}");
        }

        restrict(&temp, "child", &kids.libraries);

        for (route, status, answer) in statuses(&app, &adults).await {
            let hidden = (StatusCode::NOT_FOUND, json!({ "error": "not_found" }));
            assert_eq!((status, answer), hidden, "{route}");
        }
        for (route, status, answer) in statuses(&app, &kids).await {
            assert!(status.is_success(), "{route}: {status} {answer}");
        }
    }

    #[tokio::test]
    async fn search_and_continue_watching_leave_out_what_is_hidden() {
        let (temp, folder) = (TempDatabase::open_with(&video_modules()), TempDir::new());
        signed_in(&temp, "child");
        let app = video_app(&temp);
        let (kids, adults) = (
            shelf(&temp, &folder, "Kids"),
            shelf(&temp, &folder, "Adults"),
        );
        for shelf in [&kids, &adults] {
            let uri = format!("/movies/{}/progress", shelf.movie);
            let place = Some(json!({ "position_ms": 70_000 }));
            ask(&app, "child", "PATCH", &uri, place).await;
            temp.db
                .setup_new_transaction(|conn| {
                    conn.execute(
                        "INSERT INTO video_progress \
                         (user_id, episode_id, position_ms, watched, last_watched_at) \
                         SELECT 1, episodes.id, 70000, 0, 5 FROM video_episodes AS episodes \
                         JOIN video_seasons AS seasons ON seasons.id = episodes.season_id \
                         WHERE seasons.show_id = ?1",
                        [shelf.show],
                    )
                    .unwrap();
                    Ok(())
                })
                .unwrap();
        }
        let counts = |answer: &Value| {
            ["movies", "shows", "episodes"].map(|kind| listed_ids(&answer[kind]).len())
        };
        let (_, all) = ask(&app, "child", "GET", "/continue_watching", None).await;
        assert_eq!(listed_ids(&all).len(), 4);
        let (_, all) = ask(&app, "child", "GET", "/search?query=adults", None).await;
        assert_eq!(counts(&all), [1, 1, 1]);

        restrict(&temp, "child", &kids.libraries);

        let (_, seen) = ask(&app, "child", "GET", "/continue_watching", None).await;
        assert_eq!(listed_ids(&seen).len(), 2);
        assert!(!seen.to_string().contains("Adults"), "{seen}");
        let (_, seen) = ask(&app, "child", "GET", "/search?query=adults", None).await;
        assert_eq!(counts(&seen), [0, 0, 0]);
        let (_, seen) = ask(&app, "child", "GET", "/search?query=kids", None).await;
        assert_eq!(counts(&seen), [1, 1, 1]);
    }

    #[tokio::test]
    async fn what_does_not_exist_answers_404_to_a_user_who_sees_everything_too() {
        let temp = TempDatabase::open_with(&video_modules());
        signed_in(&temp, "child");
        let app = video_app(&temp);
        for uri in [
            "/movies/9",
            "/shows/9",
            "/seasons/9/episodes",
            "/episodes/9",
            "/files/9/file",
            "/people/9/portrait",
            "/libraries/9/genres",
        ] {
            let (status, _) = ask(&app, "child", "GET", uri, None).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        }
        let (status, _) = ask(&app, "child", "GET", "/movies/heat", None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}
