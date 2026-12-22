//! The extractors of music's member routes: a valid session of a user who may see the album or the
//! track `{id}` of the path; 404 `not_found` otherwise, as for one that doesn't exist.

use std::sync::Arc;

use axum::{
    extract::{FromRef, FromRequestParts},
    http::request::Parts,
};

use crate::database_related_scripts::db_visibility;
use bookserver_core::{
    db::Database,
    error_types::AppErrors,
    routes::api_caller::extractors::{caller_seeing, PathId},
};

/// The caller sees the album `{id}`.
pub struct AlbumReader {
    pub id: i64,
}

impl<S> FromRequestParts<S> for AlbumReader
where
    S: Send + Sync,
    Arc<Database>: FromRef<S>,
{
    type Rejection = AppErrors;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let (_, PathId { id }) = caller_seeing(parts, state, |conn, user_id, path: &PathId| {
            db_visibility::sees_album(conn, user_id, path.id)
        })
        .await?;
        Ok(AlbumReader { id })
    }
}

/// The caller sees the track `{id}`.
pub struct TrackReader {
    pub id: i64,
}

impl<S> FromRequestParts<S> for TrackReader
where
    S: Send + Sync,
    Arc<Database>: FromRef<S>,
{
    type Rejection = AppErrors;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let (_, PathId { id }) = caller_seeing(parts, state, |conn, user_id, path: &PathId| {
            db_visibility::sees_track(conn, user_id, path.id)
        })
        .await?;
        Ok(TrackReader { id })
    }
}

#[cfg(test)]
mod tests {
    use axum::{http::StatusCode, Router};
    use serde_json::{json, Value};

    use crate::test_support::{
        album, artist, column, library_with_directory, music_app, music_database, signed_in, track,
        AlbumRow, TrackRow,
    };
    use bookserver_core::test_support::{authorized, call, restrict, TempDatabase, TempDir};

    struct Shelf {
        library: i64,
        artist: i64,
        album: i64,
        track: i64,
    }

    /// A music library `name` with one album by `artist`, both called `name`, holding one track.
    fn shelf(temp: &TempDatabase, folder: &TempDir, name: &str, shared: i64) -> Shelf {
        let file = folder.write(&format!("{name}/a.mp3"), b"sound");
        let path = bookserver_core::test_support::canonical(file.parent().unwrap());
        let file = bookserver_core::test_support::canonical(&file);
        temp.db
            .setup_new_transaction(|conn| {
                let (library, directory) = library_with_directory(conn, name, "music", &path);
                let own = artist(conn, name);
                let row = |title, album_artist| AlbumRow {
                    directory,
                    title,
                    album_artist: Some(album_artist),
                    year: None,
                    cover: None,
                };
                album(conn, row("Shared", shared));
                let album = album(conn, row(name, own));
                let track = track(
                    conn,
                    TrackRow {
                        album,
                        directory,
                        file_path: &file,
                        title: "Song",
                        disc: None,
                        number: None,
                        duration_ms: Some(1000),
                        artists: &[own],
                    },
                );
                Ok(Shelf {
                    library,
                    artist: own,
                    album,
                    track,
                })
            })
            .unwrap()
    }

    /// Two libraries, both with an album of the artist answered last, and the user `child`.
    fn shelves(temp: &TempDatabase, folder: &TempDir) -> (Shelf, Shelf, i64) {
        signed_in(temp, "child");
        let both = temp
            .db
            .setup_new_transaction(|conn| Ok(artist(conn, "Both")))
            .unwrap();
        (
            shelf(temp, folder, "Kids", both),
            shelf(temp, folder, "Adults", both),
            both,
        )
    }

    async fn send(
        app: &Router,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let uri = format!("/api/v1/music{uri}");
        let (status, _, body) = call(app, authorized(method, &uri, "child", body)).await;
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    fn ids(list: &Value) -> Vec<i64> {
        list.as_array()
            .unwrap()
            .iter()
            .map(|one| one["id"].as_i64().unwrap())
            .collect()
    }

    fn routes(shelf: &Shelf, both: i64) -> Vec<String> {
        vec![
            format!("/libraries/{}/artists", shelf.library),
            format!("/libraries/{}/albums", shelf.library),
            format!("/artists/{both}/albums?library={}", shelf.library),
            format!("/artists/{}/albums", shelf.artist),
            format!("/albums/{}/tracks", shelf.album),
            format!("/tracks/{}/file", shelf.track),
        ]
    }

    #[tokio::test]
    async fn every_member_route_answers_404_for_what_is_hidden_and_works_for_the_rest() {
        let (temp, folder) = (music_database(), TempDir::new());
        let (kids, adults, both) = shelves(&temp, &folder);
        let app = music_app(&temp);
        for uri in routes(&adults, both) {
            assert_eq!(
                send(&app, "GET", &uri, None).await.0,
                StatusCode::OK,
                "{uri}"
            );
        }

        restrict(&temp, "child", &[kids.library]);

        for uri in routes(&adults, both) {
            assert_eq!(
                send(&app, "GET", &uri, None).await,
                (StatusCode::NOT_FOUND, json!({ "error": "not_found" })),
                "{uri}"
            );
        }
        for uri in routes(&kids, both) {
            assert_eq!(
                send(&app, "GET", &uri, None).await.0,
                StatusCode::OK,
                "{uri}"
            );
        }
    }

    #[tokio::test]
    async fn a_hidden_albums_cover_answers_404() {
        let (temp, folder) = (music_database(), TempDir::new());
        let (kids, adults, _) = shelves(&temp, &folder);
        let covers = temp
            .core_state(bookserver_core::routes::email_helper::Mailer::Disabled)
            .covers
            .folder;
        std::fs::create_dir_all(&covers).unwrap();
        std::fs::write(covers.join("a.png"), b"png").unwrap();
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("UPDATE music_albums SET cover_image = 'a.png'", [])
                    .unwrap();
                Ok(())
            })
            .unwrap();
        let app = music_app(&temp);
        restrict(&temp, "child", &[kids.library]);

        for (album, expected) in [
            (kids.album, StatusCode::OK),
            (adults.album, StatusCode::NOT_FOUND),
        ] {
            let uri = format!("/albums/{album}/cover");
            assert_eq!(send(&app, "GET", &uri, None).await.0, expected);
        }
    }

    #[tokio::test]
    async fn an_artists_albums_their_count_and_the_search_leave_out_what_is_hidden() {
        let (temp, folder) = (music_database(), TempDir::new());
        let (kids, _, both) = shelves(&temp, &folder);
        let app = music_app(&temp);
        restrict(&temp, "child", &[kids.library]);

        let (_, albums) = send(&app, "GET", &format!("/artists/{both}/albums"), None).await;
        assert_eq!(ids(&albums).len(), 1);
        let (_, found) = send(&app, "GET", "/search?query=both", None).await;
        assert_eq!(ids(&found["artists"]), [both]);
        assert_eq!(found["artists"][0]["album_count"], 1);
        let (_, found) = send(&app, "GET", "/search?query=shared", None).await;
        assert_eq!(found["albums"].as_array().unwrap().len(), 1);
        let (_, found) = send(&app, "GET", "/search?query=song", None).await;
        assert_eq!(ids(&found["tracks"]), [kids.track]);
        let (_, found) = send(&app, "GET", "/search?query=adults", None).await;
        assert_eq!(found, json!({ "artists": [], "albums": [], "tracks": [] }));
    }

    #[tokio::test]
    async fn a_playlist_leaves_out_hidden_tracks_and_keeps_them_at_its_end() {
        let (temp, folder) = (music_database(), TempDir::new());
        let (kids, adults, _) = shelves(&temp, &folder);
        let app = music_app(&temp);
        let (_, made) = send(&app, "POST", "/playlists", Some(json!({ "name": "Mine" }))).await;
        let uri = format!("/playlists/{}/tracks", made["id"]);
        let order = json!({ "tracks": [adults.track, kids.track] });
        let (status, _) = send(&app, "PUT", &uri, Some(order.clone())).await;
        assert_eq!(status, StatusCode::OK);

        restrict(&temp, "child", &[kids.library]);

        let (_, seen) = send(&app, "GET", &uri, None).await;
        assert_eq!(ids(&seen), [kids.track]);
        let (_, listed) = send(&app, "GET", "/playlists", None).await;
        assert_eq!(listed[0]["track_count"], 1);
        assert_eq!(listed[0]["duration_ms"], 1000);
        let (status, _) = send(&app, "PUT", &uri, Some(order)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "a hidden track is unknown");

        let twice = json!({ "tracks": [kids.track, kids.track] });
        let (status, seen) = send(&app, "PUT", &uri, Some(twice)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(ids(&seen), [kids.track, kids.track]);
        assert_eq!(
            column::<i64>(
                &temp.db,
                "SELECT track_id FROM music_playlist_entries ORDER BY position"
            ),
            [kids.track, kids.track, adults.track]
        );
    }
}
