//! The upload routes: the folders inside an added directory, what the scan will make of files
//! before they are sent, and storing one.

use std::sync::Arc;

use axum::{
    body::Body,
    extract::{FromRef, State},
    http::{HeaderMap, StatusCode},
    Json,
};

use crate::{
    app_state::CoreState,
    data_models::upload_model::{FolderQuery, UploadPreview, UploadPreviewRequest, UploadedFile},
    db::Database,
    error_types::AppErrors,
    routes::{
        api_caller::extractors::{AdminSession, JsonBody, PathParams, QueryParams},
        uploads::{self, Readers, Upload},
    },
};

/// `GET /api/v1/directories/{id}/folders?path=…`: the folders inside the directory's folder at
/// `path` — `/` between its names, left out for the directory's own — that an upload can go into,
/// in natural order.
pub async fn list_folders(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(readers): State<Readers>,
    PathParams(id): PathParams<i64>,
    QueryParams(query): QueryParams<FolderQuery>,
) -> Result<Json<Vec<String>>, AppErrors> {
    Ok(Json(
        uploads::folders_at(db, readers, id, &query.path).await?,
    ))
}

/// `POST /api/v1/directories/{id}/upload_previews` with `{"folder", "names"}`: what the scan will
/// make of each file once uploaded into that folder, or why its upload would be refused, and the
/// room left there.
pub async fn preview_uploads(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(readers): State<Readers>,
    PathParams(id): PathParams<i64>,
    JsonBody(request): JsonBody<UploadPreviewRequest>,
) -> Result<Json<UploadPreview>, AppErrors> {
    Ok(Json(uploads::preview(db, readers, id, request).await?))
}

/// `PUT /api/v1/directories/{id}/files/{*path}` with the file itself as the body and its
/// `Content-Length`: stores it at `path` inside the directory, making the folders missing on the
/// way; answers 201 with the path it took there. The body is no JSON, so no `JsonBody`: it is
/// streamed to disk as it arrives, never held whole.
pub async fn upload_file(
    AdminSession(session): AdminSession,
    State(core): State<CoreState>,
    PathParams((id, path)): PathParams<(i64, String)>,
    headers: HeaderMap,
    body: Body,
) -> Result<(StatusCode, Json<UploadedFile>), AppErrors> {
    let readers = Readers::from_ref(&core);
    let upload = Upload {
        admin_id: session.user_id,
        directory_id: id,
        path,
        length: uploads::declared_length(&headers)?,
    };
    let path = uploads::store(
        core.db,
        readers,
        core.watch,
        core.scans,
        upload,
        body.into_data_stream(),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(UploadedFile { path })))
}

#[cfg(test)]
mod tests {
    use axum::http::Request;

    use super::*;
    use crate::{
        models::LibraryType,
        modules::{ModuleId, Modules},
        routes::{api_routes::app, email_helper::Mailer},
        test_support::{
            authorized, call, canonical, json, logged_in, reader, TempDatabase, TempDir,
        },
    };

    /// The directory at `folder`, scanned for a library of `library_type` or not scanned; answers
    /// its id.
    fn directory(temp: &TempDatabase, folder: &TempDir, library_type: Option<&str>) -> i64 {
        let path = canonical(folder.path());
        temp.db
            .setup_new_transaction(|conn| {
                if let Some(library_type) = library_type {
                    conn.execute(
                        "INSERT INTO library (library_name, library_type) VALUES (?1, ?1)",
                        [library_type],
                    )
                    .unwrap();
                }
                let library = library_type.map(|_| conn.last_insert_rowid());
                conn.execute(
                    "INSERT INTO directories (path, library_id, scanned) VALUES (?1, ?2, ?3)",
                    (path, library, library_type.is_some()),
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap()
    }

    fn put(session: &str, uri: &str, bytes: &'static [u8]) -> Request<Body> {
        Request::builder()
            .method("PUT")
            .uri(uri)
            .header("authorization", format!("Bearer {session}"))
            .header("content-length", bytes.len())
            .body(Body::from(bytes))
            .unwrap()
    }

    #[tokio::test]
    async fn a_directory_the_server_does_not_scan_takes_uploads_without_any_module() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let files = TempDir::new();
        files.write("Movies/Other.mkv", b"mkv");
        let id = directory(&temp, &files, None);
        let app = app(temp.core_state(Mailer::Disabled));

        let folders = format!("/api/v1/directories/{id}/folders");
        let (status, _, body) = call(&app, authorized("GET", &folders, &admin, None)).await;
        assert_eq!(
            (status, json(&body)),
            (StatusCode::OK, serde_json::json!(["Movies"]))
        );

        let previews = format!("/api/v1/directories/{id}/upload_previews");
        let request = serde_json::json!({ "folder": "movies", "names": ["Heat.mkv", "Heat.cbz"] });
        let (status, _, body) =
            call(&app, authorized("POST", &previews, &admin, Some(request))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body)["files"],
            serde_json::json!([
                {
                    "name": "Heat.mkv",
                    "kind": "media",
                    "title": "Heat.mkv",
                    "series": null,
                    "volume": null,
                    "chapter": null,
                },
                { "name": "Heat.cbz", "problem": "not_a_media_file" },
            ]),
            "as the apps already released read it"
        );

        let file = format!("/api/v1/directories/{id}/files/movies/Heat.mkv");
        let (status, _, _) = call(&app, put(&member, &file, b"heat")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _, body) = call(&app, put(&admin, &file, b"heat")).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(
            json(&body),
            serde_json::json!({ "path": "Movies/Heat.mkv" })
        );
        assert_eq!(
            std::fs::read(files.path().join("Movies/Heat.mkv")).unwrap(),
            b"heat"
        );
    }

    #[tokio::test]
    async fn a_scanned_directory_takes_nothing_while_its_module_takes_none_or_is_missing() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        files.write("Album/Song.mp3", b"song");
        let id = directory(&temp, &files, Some("music"));

        for modules in [vec![], vec![reader(ModuleId::Music, &[LibraryType::Music])]] {
            let app = app(CoreState {
                modules: Modules::new(modules).unwrap(),
                ..temp.core_state(Mailer::Disabled)
            });
            let uri = format!("/api/v1/directories/{id}/files/Album/Other.mp3");
            let (status, _, body) = call(&app, put(&admin, &uri, b"song")).await;
            assert_eq!(status, StatusCode::CONFLICT);
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "uploads_not_supported" })
            );
        }
        assert!(!files.path().join("Album/Other.mp3").exists());
    }
}
