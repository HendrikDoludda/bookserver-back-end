//! The handlers of video's lists, items and search.

use std::sync::Arc;

use axum::{extract::State, Json};

use crate::{
    data_models::{
        browse_model::{
            EpisodeEntry, MovieEntry, MovieListQuery, SearchQuery, SearchResults, SeasonEntry,
            ShowEntry, ShowListQuery, WithDetails, WithFiles,
        },
        metadata_model::{Details, EpisodeDetails, Genre},
    },
    routes::{
        browse,
        readers::{EpisodeReader, MovieReader, SeasonReader, ShowReader},
        search,
    },
};
use bookserver_core::{
    db::Database,
    error_types::AppErrors,
    models::WithId,
    routes::api_caller::extractors::{AuthSession, LibraryReader, QueryParams},
};

/// `GET /api/v1/video/libraries/{id}/movies?sort=&direction=&watched=&genre=&limit=&offset=`: the
/// library's movies with the caller's progress — by title unless `sort` is `year`, `added` or
/// `rating`, `direction` `asc` or `desc`, every one unless `limit` asks for a page; 404 `not_found` for a
/// library that holds no movies.
pub async fn get_library_movies(
    library: LibraryReader,
    State(db): State<Arc<Database>>,
    QueryParams(query): QueryParams<MovieListQuery>,
) -> Result<Json<Vec<WithId<MovieEntry>>>, AppErrors> {
    Ok(Json(
        browse::movies_of_library(db, library.user_id, library.id, query).await?,
    ))
}

/// `GET /api/v1/video/libraries/{id}/shows?sort=&direction=&watched=&genre=&limit=&offset=`: the
/// library's shows, as the movies, also by `latest_episode`.
pub async fn get_library_shows(
    library: LibraryReader,
    State(db): State<Arc<Database>>,
    QueryParams(query): QueryParams<ShowListQuery>,
) -> Result<Json<Vec<WithId<ShowEntry>>>, AppErrors> {
    Ok(Json(
        browse::shows_of_library(db, library.user_id, library.id, query).await?,
    ))
}

/// `GET /api/v1/video/libraries/{id}/genres`: the genres TMDB gives the library's movies or shows,
/// by name; 404 `not_found` for a library of another type.
pub async fn get_library_genres(
    library: LibraryReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<Genre>>, AppErrors> {
    Ok(Json(browse::genres_of_library(db, library.id).await?))
}

/// `GET /api/v1/video/movies/{id}`: the movie with what TMDB says of it — its people, genres and
/// texts — and its files, the best picture first, each with its tracks and chapters.
pub async fn get_movie(
    movie: MovieReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<WithFiles<MovieEntry, Details>>, AppErrors> {
    Ok(Json(browse::movie(db, movie.user_id, movie.id).await?))
}

/// `GET /api/v1/video/shows/{id}`: the show with what TMDB says of it, as a movie.
pub async fn get_show(
    show: ShowReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<WithDetails>, AppErrors> {
    Ok(Json(browse::show(db, show.user_id, show.id).await?))
}

/// `GET /api/v1/video/shows/{id}/seasons`: in order, the specials — season 0 — first.
pub async fn get_show_seasons(
    show: ShowReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<WithId<SeasonEntry>>>, AppErrors> {
    Ok(Json(
        browse::seasons_of_show(db, show.user_id, show.id).await?,
    ))
}

/// `GET /api/v1/video/shows/{id}/episodes`: season by season, each in order.
pub async fn get_show_episodes(
    show: ShowReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<WithId<EpisodeEntry>>>, AppErrors> {
    Ok(Json(
        browse::episodes_of_show(db, show.user_id, show.id).await?,
    ))
}

/// `GET /api/v1/video/seasons/{id}/episodes`: in order.
pub async fn get_season_episodes(
    season: SeasonReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<WithId<EpisodeEntry>>>, AppErrors> {
    Ok(Json(
        browse::episodes_of_season(db, season.user_id, season.id).await?,
    ))
}

/// `GET /api/v1/video/episodes/{id}`: the episode with its files, as a movie.
pub async fn get_episode(
    episode: EpisodeReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<WithFiles<EpisodeEntry, EpisodeDetails>>, AppErrors> {
    Ok(Json(
        browse::episode(db, episode.user_id, episode.id).await?,
    ))
}

/// `GET /api/v1/video/search?query=`: the movies, shows and episodes the words of `query` find, at
/// most 50 each, best first; 400 `invalid_request` for a query of no or more than 200 characters
/// once trimmed.
pub async fn search_video(
    AuthSession(session): AuthSession,
    State(db): State<Arc<Database>>,
    QueryParams(query): QueryParams<SearchQuery>,
) -> Result<Json<SearchResults>, AppErrors> {
    Ok(Json(
        search::search(db, session.user_id, &query.query).await?,
    ))
}

#[cfg(test)]
mod tests {
    use axum::{http::StatusCode, Router};
    use serde_json::{json, Value};

    use crate::{
        database_related_scripts::db_video::{set_chapters, set_tracks},
        test_support::{
            ask, episode, episodes_file, file, library_with_directory, listed_ids, movie, season,
            show, signed_in, video_app, video_modules,
        },
        video_models::{Chapter, Hdr, Track, TrackKind, TrackSource},
    };
    use bookserver_core::test_support::TempDatabase;

    async fn get(app: &Router, uri: &str) -> (StatusCode, Value) {
        ask(app, "alice", "GET", uri, None).await
    }

    fn served() -> (TempDatabase, Router) {
        let temp = TempDatabase::open_with(&video_modules());
        signed_in(&temp, "alice");
        let app = video_app(&temp);
        (temp, app)
    }

    fn picture(width: i64, height: i64) -> Track {
        Track {
            width: Some(width),
            height: Some(height),
            ..Track::new(TrackKind::Video, TrackSource::Stream(0), "hevc".to_string())
        }
    }

    /// The ids `uri` lists for each `(query, expected)`.
    async fn assert_lists(app: &Router, uri: &str, cases: &[(&str, &[i64])]) {
        for (query, expected) in cases {
            let (status, list) = get(app, &format!("{uri}?{query}")).await;
            assert_eq!(status, StatusCode::OK, "{query}");
            assert_eq!(listed_ids(&list), *expected, "{query}");
        }
    }

    #[tokio::test]
    async fn a_librarys_movies_sort_filter_and_page() {
        let (temp, app) = served();
        let (library, [zodiac, alien, untold, uber]) = temp
            .db
            .setup_new_transaction(|conn| {
                let (library, directory) = library_with_directory(conn, "Films", "movies", "/f");
                let (_, other) = library_with_directory(conn, "More", "movies", "/g");
                movie(conn, other, "Elsewhere", None);
                let movies = [
                    movie(conn, directory, "Zodiac", Some(2007)),
                    movie(conn, directory, "Alien", Some(1979)),
                    movie(conn, directory, "Untold", None),
                    movie(conn, directory, "Über alles", Some(2007)),
                ];
                conn.execute(
                    "INSERT INTO video_progress (user_id, movie_id, watched, last_watched_at) \
                     VALUES (1, ?1, 1, 5)",
                    [movies[1]],
                )
                .unwrap();
                Ok((library, movies))
            })
            .unwrap();
        let uri = format!("/libraries/{library}/movies");

        assert_lists(
            &app,
            &uri,
            &[
                ("", &[alien, uber, untold, zodiac]),
                ("direction=desc", &[zodiac, untold, uber, alien]),
                ("sort=year", &[uber, zodiac, alien, untold]),
                ("sort=year&direction=asc", &[alien, uber, zodiac, untold]),
                ("sort=added", &[uber, untold, alien, zodiac]),
                ("sort=added&direction=asc", &[zodiac, alien, untold, uber]),
                ("watched=true", &[alien]),
                ("watched=false", &[uber, untold, zodiac]),
                ("watched=false&limit=1&offset=1", &[untold]),
                ("limit=2", &[alien, uber]),
                ("offset=9", &[]),
            ],
        )
        .await;
        for query in [
            "limit=0",
            "limit=501",
            "sort=latest_episode",
            "direction=up",
            "watched=maybe",
        ] {
            let answer = get(&app, &format!("{uri}?{query}")).await;
            let refused = json!({ "error": "invalid_request" });
            assert_eq!(answer, (StatusCode::BAD_REQUEST, refused), "{query}");
        }
    }

    #[tokio::test]
    async fn a_librarys_shows_sort_by_their_newest_episode_and_count_as_watched_whole() {
        let (temp, app) = served();
        let (library, [first, second]) = temp
            .db
            .setup_new_transaction(|conn| {
                let (library, directory) = library_with_directory(conn, "Series", "shows", "/s");
                let shows = [
                    show(conn, directory, "Archer", Some(2009)),
                    show(conn, directory, "Broadchurch", Some(2013)),
                ];
                let seasons = shows.map(|show| season(conn, show, 1));
                let watched = [
                    episode(conn, seasons[0], 1, None),
                    episode(conn, seasons[1], 1, None),
                ];
                episode(conn, seasons[0], 2, None);
                for episode in watched {
                    conn.execute(
                        "INSERT INTO video_progress \
                         (user_id, episode_id, watched, last_watched_at) VALUES (1, ?1, 1, 5)",
                        [episode],
                    )
                    .unwrap();
                }
                Ok((library, shows))
            })
            .unwrap();
        let uri = format!("/libraries/{library}/shows");

        assert_lists(
            &app,
            &uri,
            &[
                ("", &[first, second]),
                ("sort=year", &[second, first]),
                ("sort=added", &[second, first]),
                ("sort=latest_episode", &[first, second]),
                ("sort=latest_episode&direction=asc", &[second, first]),
                ("watched=true", &[second]),
                ("watched=false", &[first]),
                ("limit=1&offset=1", &[second]),
            ],
        )
        .await;
        let (_, one) = get(&app, &format!("/shows/{first}")).await;
        assert_eq!(
            one,
            json!({
                "id": first, "title": "Archer", "initial": "A", "year": 2009, "rating": null,
                "has_poster": false, "has_backdrop": false, "poster_tag": null,
                "backdrop_tag": null, "episode_count": 2, "watched_count": 1, "details": null
            })
        );
    }

    #[tokio::test]
    async fn a_library_of_another_type_or_none_answers_404() {
        let (temp, app) = served();
        let (films, series) = temp
            .db
            .setup_new_transaction(|conn| {
                let (films, _) = library_with_directory(conn, "Films", "movies", "/f");
                let (series, _) = library_with_directory(conn, "Series", "shows", "/s");
                Ok((films, series))
            })
            .unwrap();

        for uri in [
            format!("/libraries/{films}/shows"),
            format!("/libraries/{series}/movies"),
            "/libraries/99/movies".to_string(),
        ] {
            let not_found = json!({ "error": "not_found" });
            assert_eq!(get(&app, &uri).await, (StatusCode::NOT_FOUND, not_found));
        }
        let empty = get(&app, &format!("/libraries/{films}/movies")).await;
        assert_eq!(empty, (StatusCode::OK, json!([])));
    }

    #[tokio::test]
    async fn a_movie_answers_its_files_best_picture_first_and_names_no_path() {
        let (temp, app) = served();
        let (heat, full_hd, dark, bright) = temp
            .db
            .setup_new_transaction(|conn| {
                let (_, directory) = library_with_directory(conn, "Films", "movies", "/secret");
                let heat = movie(conn, directory, "Heat", Some(1995));
                let full_hd = file(conn, directory, "/secret/a.mkv", Some(heat), Some(1_000));
                let dark = file(conn, directory, "/secret/b.mkv", Some(heat), Some(2_000));
                let bright = file(conn, directory, "/secret/c.mkv", Some(heat), Some(3_000));
                conn.execute(
                    "UPDATE video_files SET bitrate = 90000, version = '4K' WHERE id = ?1",
                    [bright],
                )
                .unwrap();
                let beside = Track {
                    language: Some("de".to_string()),
                    ..Track::new(
                        TrackKind::Subtitle,
                        TrackSource::File("/secret/c.de.srt".to_string()),
                        "subrip".to_string(),
                    )
                };
                let hdr = Track {
                    hdr: Some(Hdr::Hdr10),
                    ..picture(3840, 1600)
                };
                set_tracks(conn, full_hd, &[picture(1920, 1080)]).unwrap();
                set_tracks(conn, dark, &[picture(3840, 1600)]).unwrap();
                set_tracks(conn, bright, &[hdr, beside]).unwrap();
                let chapter = Chapter {
                    start_ms: 500,
                    title: None,
                };
                set_chapters(conn, bright, &[chapter]).unwrap();
                Ok((heat, full_hd, dark, bright))
            })
            .unwrap();

        let (status, answer) = get(&app, &format!("/movies/{heat}")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(listed_ids(&answer["files"]), [bright, dark, full_hd]);
        assert_eq!(answer["id"], heat);
        assert_eq!(answer["duration_ms"], 3_000, "the best file's");
        assert_eq!(answer["position_ms"], Value::Null);
        assert_eq!(answer["watched"], false);
        let best = &answer["files"][0];
        assert_eq!(best["version"], "4K");
        assert_eq!(best["container"], "matroska");
        assert_eq!(best["chapters"], json!([{"start_ms": 500, "title": null}]));
        let tracks = &best["tracks"];
        assert_eq!(
            (&tracks[0]["stream_index"], &tracks[0]["hdr"]),
            (&json!(0), &json!("hdr10"))
        );
        assert_eq!(
            (&tracks[1]["stream_index"], &tracks[1]["language"]),
            (&Value::Null, &json!("de"))
        );
        assert!(tracks[1]["id"].is_i64());
        assert!(!answer.to_string().contains("secret"), "{answer}");
    }

    #[tokio::test]
    async fn a_shows_seasons_and_episodes_come_in_order_with_what_they_share() {
        let (temp, app) = served();
        let (one, seasons, episodes, double) = temp
            .db
            .setup_new_transaction(|conn| {
                let (_, directory) = library_with_directory(conn, "Series", "shows", "/s");
                let one = show(conn, directory, "Archer", None);
                let second = season(conn, one, 2);
                let specials = season(conn, one, 0);
                let first = season(conn, one, 1);
                let later = episode(conn, second, 1, None);
                let ten = episode(conn, first, 10, None);
                let nine = episode(conn, first, 9, Some("Mole Hunt"));
                let special = episode(conn, specials, 1, None);
                let double = episodes_file(conn, directory, "/s/9-10.mkv", &[nine, ten]);
                Ok((
                    one,
                    [specials, first, second],
                    [special, nine, ten, later],
                    double,
                ))
            })
            .unwrap();

        let (_, found) = get(&app, &format!("/shows/{one}/seasons")).await;
        assert_eq!(listed_ids(&found), seasons);
        assert_eq!(found[1]["number"], 1);
        assert_eq!(found[1]["episode_count"], 2);
        assert_eq!(found[1]["show"]["title"], "Archer");
        let (_, found) = get(&app, &format!("/shows/{one}/episodes")).await;
        assert_eq!(listed_ids(&found), episodes);
        let (_, found) = get(&app, &format!("/seasons/{}/episodes", seasons[1])).await;
        assert_eq!(
            found[0],
            json!({
                "id": episodes[1],
                "show": {
                    "id": one, "title": "Archer", "has_poster": false, "has_backdrop": false,
                    "poster_tag": null, "backdrop_tag": null
                },
                "season_id": seasons[1], "season_number": 1, "number": 9, "aired_on": null,
                "title": "Mole Hunt", "duration_ms": 6_000_000, "has_still": false,
                "rating": null, "still_tag": null,
                "file_ids": [double], "position_ms": null, "watched": false
            })
        );
        assert_eq!(found[1]["file_ids"], json!([double]));
        let (_, found) = get(&app, &format!("/episodes/{}", episodes[2])).await;
        assert_eq!(found["number"], 10);
        assert_eq!(listed_ids(&found["files"]), [double]);
    }

    #[tokio::test]
    async fn a_search_finds_movies_shows_and_episodes_by_their_titles() {
        let (temp, app) = served();
        let (movie, show, episode) = temp
            .db
            .setup_new_transaction(|conn| {
                let (_, films) = library_with_directory(conn, "Films", "movies", "/f");
                let (_, series) = library_with_directory(conn, "Series", "shows", "/s");
                let movie = movie(conn, films, "Amélie in Paris", None);
                let show = show(conn, series, "Paris Nights", None);
                let season = season(conn, show, 1);
                episode(conn, season, 1, None);
                let episode = episode(conn, season, 2, Some("Leaving Paris"));
                Ok((movie, show, episode))
            })
            .unwrap();
        let found =
            |answer: &Value| ["movies", "shows", "episodes"].map(|kind| listed_ids(&answer[kind]));

        let nothing: [Vec<i64>; 3] = Default::default();

        let (_, all) = get(&app, "/search?query=PAR").await;
        assert_eq!(found(&all), [vec![movie], vec![show], vec![episode]]);
        let (_, one) = get(&app, "/search?query=amelie%20par").await;
        assert_eq!(found(&one), [vec![movie], vec![], vec![]]);
        let (status, none) = get(&app, "/search?query=!!").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(found(&none), nothing);
        let (status, _) = get(&app, "/search?query=%20").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("UPDATE video_movies SET title = 'Amélie'", [])
                    .unwrap();
                conn.execute("DELETE FROM video_shows", []).unwrap();
                Ok(())
            })
            .unwrap();
        let (_, left) = get(&app, "/search?query=paris").await;
        assert_eq!(found(&left), nothing, "renamed and deleted");
    }
}
