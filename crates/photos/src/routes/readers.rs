//! The extractors of photos' routes: a valid session of a user who may see the album or the photo
//! `{id}` of the path; 404 `not_found` otherwise, as for one that doesn't exist.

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
pub struct PhotoAlbumReader {
    pub id: i64,
}

impl<S> FromRequestParts<S> for PhotoAlbumReader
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
        Ok(PhotoAlbumReader { id })
    }
}

/// The caller sees the photo `{id}`.
pub struct PhotoReader {
    pub id: i64,
}

impl<S> FromRequestParts<S> for PhotoReader
where
    S: Send + Sync,
    Arc<Database>: FromRef<S>,
{
    type Rejection = AppErrors;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let (_, PathId { id }) = caller_seeing(parts, state, |conn, user_id, path: &PathId| {
            db_visibility::sees_photo(conn, user_id, path.id)
        })
        .await?;
        Ok(PhotoReader { id })
    }
}

#[cfg(test)]
mod tests {
    use axum::{http::StatusCode, Router};
    use serde_json::json;

    use crate::test_support::{
        get, insert_album, insert_directory, insert_library, insert_photo, photos_app,
        photos_database,
    };
    use bookserver_core::test_support::{
        authorized, call, canonical, logged_in, restrict, TempDatabase, TempDir,
    };

    struct Shelf {
        library: i64,
        album: i64,
        photo: i64,
    }

    /// A photo library `name` with one album of one photo, its file and its thumbnail there.
    fn shelf(temp: &TempDatabase, folder: &TempDir, name: &str) -> Shelf {
        let file = folder.write(&format!("{name}/Trips/{name}.jpg"), b"photo");
        let trips = file.parent().unwrap();
        let library = insert_library(temp, name, "photos");
        let root = canonical(trips.parent().unwrap());
        let directory = insert_directory(temp, &root, Some(library));
        let album = insert_album(temp, directory, &canonical(trips), None);
        let taken_at = "2024-05-01T10:00:00";
        let photo = insert_photo(temp, album, &canonical(&file), "jpeg", taken_at);
        let thumbnails = temp.db.folder().join("photos_thumbnails");
        std::fs::create_dir_all(&thumbnails).unwrap();
        std::fs::write(thumbnails.join(format!("{name}.jpg.jpg")), b"small").unwrap();
        Shelf {
            library,
            album,
            photo,
        }
    }

    /// Every route of photos', for these ids.
    fn routes(library: i64, album: i64, photo: i64) -> [String; 8] {
        [
            format!("/libraries/{library}/months"),
            format!("/libraries/{library}/items"),
            format!("/libraries/{library}/albums"),
            format!("/albums/{album}"),
            format!("/albums/{album}/items"),
            format!("/items/{photo}"),
            format!("/items/{photo}/thumbnail"),
            format!("/items/{photo}/file"),
        ]
    }

    async fn all_answer(app: &Router, token: &str, shelf: &Shelf) {
        for uri in routes(shelf.library, shelf.album, shelf.photo) {
            let request = authorized("GET", &format!("/api/v1/photos{uri}"), token, None);
            assert_eq!(call(app, request).await.0, StatusCode::OK, "{uri}");
        }
    }

    async fn none_is_found(app: &Router, token: &str, uris: &[String]) {
        for uri in uris {
            assert_eq!(
                get(app, token, uri).await,
                (StatusCode::NOT_FOUND, json!({ "error": "not_found" })),
                "{uri}"
            );
        }
    }

    #[tokio::test]
    async fn a_hidden_library_answers_every_route_as_an_unknown_one_does() {
        let (temp, folder) = (photos_database(), TempDir::new());
        let family = shelf(&temp, &folder, "Family");
        let private = shelf(&temp, &folder, "Private");
        let app = photos_app(&temp);
        let admin = logged_in(&temp, "alice", "admin");
        let child = logged_in(&temp, "child", "member");
        all_answer(&app, &child, &private).await;

        restrict(&temp, "child", &[family.library]);

        all_answer(&app, &child, &family).await;
        let hidden = routes(private.library, private.album, private.photo);
        none_is_found(&app, &child, &hidden).await;
        let unknown = routes(999, 999, 999);
        none_is_found(&app, &child, &unknown).await;

        all_answer(&app, &admin, &private).await;
        none_is_found(&app, &admin, &unknown).await;
    }

    #[tokio::test]
    async fn a_library_that_holds_no_photos_is_not_found() {
        let temp = photos_database();
        let app = photos_app(&temp);
        let admin = logged_in(&temp, "alice", "admin");

        for library_type in ["comics", "music"] {
            let library = insert_library(&temp, library_type, library_type);
            none_is_found(&app, &admin, &routes(library, 1, 1)[..3]).await;
        }
    }

    #[tokio::test]
    async fn photos_in_no_library_are_seen_only_by_those_who_see_everything() {
        let (temp, folder) = (photos_database(), TempDir::new());
        let family = shelf(&temp, &folder, "Family");
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("UPDATE directories SET library_id = NULL", [])
                    .unwrap();
                Ok(())
            })
            .unwrap();
        let app = photos_app(&temp);
        let admin = logged_in(&temp, "alice", "admin");
        let child = logged_in(&temp, "child", "member");
        restrict(&temp, "child", &[family.library]);

        let uris = &routes(family.library, family.album, family.photo)[3..];
        none_is_found(&app, &child, uris).await;
        for uri in uris {
            let request = authorized("GET", &format!("/api/v1/photos{uri}"), &admin, None);
            assert_eq!(call(&app, request).await.0, StatusCode::OK, "{uri}");
        }
    }
}
