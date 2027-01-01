//! The handlers that send files: videos, the subtitles beside them, and pictures, each with HTTP
//! range support.

use std::sync::Arc;

use axum::{
    body::Body,
    extract::State,
    http::{Request, Response},
};

use crate::{
    database_related_scripts::db_video_metadata::PictureSlot,
    metadata::WorkId,
    routes::{
        readers::{
            EpisodeReader, FileReader, MovieReader, PersonReader, SeasonReader, ShowReader,
            SubtitleReader,
        },
        served_files::{picture_file, subtitle_file, video_file},
    },
};
use bookserver_core::{
    db::Database, error_types::AppErrors, scanner::cover_image_retriever::Covers,
    stream_reader::serve_file,
};

/// `GET /api/v1/video/files/{id}/file`: the video as it is.
pub async fn get_video_file(
    file: FileReader,
    State(db): State<Arc<Database>>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    let (path, media_type) = video_file(db, file.id).await?;
    Ok(serve_file(&path, Some(media_type), request).await)
}

/// `GET /api/v1/video/subtitles/{id}/file`: the subtitle file that is the track `{id}`; 404
/// `not_found` for a track inside a video.
pub async fn get_subtitle_file(
    track: SubtitleReader,
    State(db): State<Arc<Database>>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    let path = subtitle_file(db, track.id).await?;
    // Its bytes are nothing a browser may open as a page, whatever the file holds.
    Ok(serve_file(&path, Some("application/octet-stream"), request).await)
}

/// `GET /api/v1/video/movies/{id}/poster`; 404 `not_found` without one, as every picture.
pub async fn get_movie_poster(
    movie: MovieReader,
    State(db): State<Arc<Database>>,
    State(covers): State<Covers>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    send_picture(
        db,
        covers,
        PictureSlot::WorkPoster(WorkId::Movie(movie.id)),
        request,
    )
    .await
}

/// `GET /api/v1/video/movies/{id}/backdrop`.
pub async fn get_movie_backdrop(
    movie: MovieReader,
    State(db): State<Arc<Database>>,
    State(covers): State<Covers>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    send_picture(
        db,
        covers,
        PictureSlot::WorkBackdrop(WorkId::Movie(movie.id)),
        request,
    )
    .await
}

/// `GET /api/v1/video/shows/{id}/poster`.
pub async fn get_show_poster(
    show: ShowReader,
    State(db): State<Arc<Database>>,
    State(covers): State<Covers>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    send_picture(
        db,
        covers,
        PictureSlot::WorkPoster(WorkId::Show(show.id)),
        request,
    )
    .await
}

/// `GET /api/v1/video/shows/{id}/backdrop`.
pub async fn get_show_backdrop(
    show: ShowReader,
    State(db): State<Arc<Database>>,
    State(covers): State<Covers>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    send_picture(
        db,
        covers,
        PictureSlot::WorkBackdrop(WorkId::Show(show.id)),
        request,
    )
    .await
}

/// `GET /api/v1/video/seasons/{id}/poster`.
pub async fn get_season_poster(
    season: SeasonReader,
    State(db): State<Arc<Database>>,
    State(covers): State<Covers>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    send_picture(db, covers, PictureSlot::SeasonPoster(season.id), request).await
}

/// `GET /api/v1/video/episodes/{id}/still`.
pub async fn get_episode_still(
    episode: EpisodeReader,
    State(db): State<Arc<Database>>,
    State(covers): State<Covers>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    send_picture(db, covers, PictureSlot::EpisodeStill(episode.id), request).await
}

/// `GET /api/v1/video/people/{id}/portrait`: TMDB's picture of someone credited in a movie or a
/// show the caller may see.
pub async fn get_portrait(
    person: PersonReader,
    State(db): State<Arc<Database>>,
    State(covers): State<Covers>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    send_picture(db, covers, PictureSlot::Portrait(person.id), request).await
}

async fn send_picture(
    db: Arc<Database>,
    covers: Covers,
    picture: PictureSlot,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    let path = picture_file(db, &covers, picture).await?;
    Ok(serve_file(&path, None, request).await)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use axum::{
        body::{to_bytes, Body},
        http::{header, HeaderMap, Request, StatusCode},
        Router,
    };
    use tower::ServiceExt;

    use crate::{
        database_related_scripts::db_video::{set_tracks, tracks_of},
        test_support::{file, library_with_directory, movie, signed_in, video_app, video_modules},
        video_models::{Track, TrackKind, TrackSource},
    };
    use bookserver_core::test_support::{canonical, TempDatabase, TempDir};

    struct Served {
        temp: TempDatabase,
        folder: TempDir,
        app: Router,
        directory: i64,
    }

    /// A library of movies whose folder is `folder`'s `films`.
    fn served() -> Served {
        let temp = TempDatabase::open_with(&video_modules());
        signed_in(&temp, "alice");
        let folder = TempDir::new();
        fs::create_dir_all(folder.path().join("films")).unwrap();
        let path = canonical(&folder.path().join("films"));
        let (_, directory) = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(library_with_directory(conn, "Films", "movies", &path))
            })
            .unwrap();
        let app = video_app(&temp);
        Served {
            temp,
            folder,
            app,
            directory,
        }
    }

    impl Served {
        fn path(&self, name: &str) -> String {
            format!("{}/films/{name}", canonical(self.folder.path()))
        }

        /// The row of the movie file `name`, and where its file is asked for.
        fn film(&self, name: &str) -> (i64, String) {
            let path = self.path(name);
            let id = self
                .temp
                .db
                .setup_new_transaction(|conn| {
                    let movie = movie(conn, self.directory, name, None);
                    Ok(file(conn, self.directory, &path, Some(movie), None))
                })
                .unwrap();
            (id, format!("/api/v1/video/files/{id}/file"))
        }

        async fn get(&self, uri: &str, range: Option<&str>) -> (StatusCode, HeaderMap, Vec<u8>) {
            let mut request = Request::get(uri).header("authorization", "Bearer alice");
            if let Some(range) = range {
                request = request.header(header::RANGE, range);
            }
            let request = request.body(Body::empty()).unwrap();
            let response = self.app.clone().oneshot(request).await.unwrap();
            let (status, headers) = (response.status(), response.headers().clone());
            let body = to_bytes(response.into_body(), 4096).await.unwrap();
            (status, headers, body.to_vec())
        }
    }

    #[tokio::test]
    async fn a_video_is_sent_whole_or_by_range_as_its_containers_type() {
        let served = served();
        served.folder.write("films/a.mkv", b"0123456789");
        let (id, uri) = served.film("a.mkv");

        let (status, headers, body) = served.get(&uri, None).await;
        assert_eq!(
            (status, body.as_slice()),
            (StatusCode::OK, &b"0123456789"[..])
        );
        assert_eq!(headers[header::CONTENT_TYPE], "video/x-matroska");
        let (status, headers, body) = served.get(&uri, Some("bytes=3-5")).await;
        assert_eq!(
            (status, body.as_slice()),
            (StatusCode::PARTIAL_CONTENT, &b"345"[..])
        );
        assert_eq!(headers[header::CONTENT_RANGE], "bytes 3-5/10");
        let (status, _, body) = served.get(&uri, Some("bytes=8-")).await;
        assert_eq!(
            (status, body.as_slice()),
            (StatusCode::PARTIAL_CONTENT, &b"89"[..])
        );
        let (status, _, _) = served.get(&uri, Some("bytes=10-")).await;
        assert_eq!(status, StatusCode::RANGE_NOT_SATISFIABLE);

        for (container, expected) in [
            ("mp4", "video/mp4"),
            ("avi", "video/x-msvideo"),
            ("mpegts", "video/mp2t"),
        ] {
            served
                .temp
                .db
                .setup_new_transaction(|conn| {
                    conn.execute(
                        "UPDATE video_files SET container = ?1 WHERE id = ?2",
                        rusqlite::params![container, id],
                    )
                    .unwrap();
                    Ok(())
                })
                .unwrap();
            let (_, headers, _) = served.get(&uri, None).await;
            assert_eq!(headers[header::CONTENT_TYPE], expected);
        }
    }

    #[tokio::test]
    async fn a_file_that_is_gone_or_leads_out_of_its_folder_answers_404() {
        let served = served();
        let outside = served.folder.write("outside.mkv", b"secret");
        std::os::unix::fs::symlink(&outside, served.path("link.mkv")).unwrap();

        for name in ["gone.mkv", "link.mkv", "../outside.mkv"] {
            let (_, uri) = served.film(name);
            let (status, _, body) = served.get(&uri, None).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{name}");
            assert_eq!(body, br#"{"error":"not_found"}"#, "{name}");
        }
    }

    #[tokio::test]
    async fn a_subtitle_beside_a_video_is_sent_and_a_track_inside_it_is_not() {
        let served = served();
        served.folder.write("films/a.en.srt", b"1\nHello");
        served.folder.write("outside.srt", b"secret");
        let (film, _) = served.film("a.mkv");
        let track = |source| Track::new(TrackKind::Subtitle, source, "subrip".to_string());
        let tracks = [
            track(TrackSource::Stream(2)),
            track(TrackSource::File(served.path("../outside.srt"))),
            track(TrackSource::File(served.path("a.en.srt"))),
        ];
        let found = served
            .temp
            .db
            .setup_new_transaction(|conn| {
                set_tracks(conn, film, &tracks)?;
                Ok(tracks_of(conn, film)?)
            })
            .unwrap();
        let uri = |id: i64| format!("/api/v1/video/subtitles/{id}/file");

        for stored in found {
            let (status, headers, body) = served.get(&uri(stored.id), None).await;
            if stored.data.source == TrackSource::File(served.path("a.en.srt")) {
                assert_eq!(
                    (status, body.as_slice()),
                    (StatusCode::OK, &b"1\nHello"[..])
                );
                assert_eq!(headers[header::CONTENT_TYPE], "application/octet-stream");
            } else {
                assert_eq!(status, StatusCode::NOT_FOUND, "{:?}", stored.data.source);
            }
        }
    }

    #[tokio::test]
    async fn a_picture_is_sent_and_what_has_none_answers_404() {
        let served = served();
        served.film("a.mkv");
        let poster = "/api/v1/video/movies/1/poster";
        assert_eq!(served.get(poster, None).await.0, StatusCode::NOT_FOUND);
        fs::write(served.temp.covers.path().join("p.png"), b"png").unwrap();
        served
            .temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("UPDATE video_movies SET poster_image = 'p.png'", [])
                    .unwrap();
                Ok(())
            })
            .unwrap();

        let (status, headers, body) = served.get(poster, None).await;

        assert_eq!((status, body.as_slice()), (StatusCode::OK, &b"png"[..]));
        assert_eq!(headers[header::CONTENT_TYPE], "image/png");
        let backdrop = "/api/v1/video/movies/1/backdrop";
        assert_eq!(served.get(backdrop, None).await.0, StatusCode::NOT_FOUND);
    }
}
