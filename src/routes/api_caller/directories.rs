use std::{path::PathBuf, sync::Arc};

use axum::{extract::State, http::StatusCode, Json};

use crate::{
    data_models::{
        directory_model::{DirectorySummary, NewDirectory},
        scan_model::{ScanScope, ScanTrigger},
    },
    db::Database,
    error_types::AppErrors,
    models::WithId,
    modules::Modules,
    routes::directory_management,
    scanner::{cover_image_retriever::Covers, folder_watch::FolderWatch, scan_jobs::ScanJobs},
};

use super::extractors::{AdminSession, JsonBody, PathParams};

/// `GET /api/v1/directories`: every added folder by path, with the library its series join,
/// whether the scans read it and whether its changes are watched.
pub async fn list_directories(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(watch): State<FolderWatch>,
) -> Result<Json<Vec<WithId<DirectorySummary>>>, AppErrors> {
    let mut directories = directory_management::all_directories(db).await?;
    for directory in &mut directories {
        directory.data.watching = watch.watching(directory.id);
    }
    Ok(Json(directories))
}

/// `POST /api/v1/directories` with `{"path", "scanned"?, "create_library", "library_type"?,
/// "library_name"?}`: answers 201 and the folder, its path as stored; one the scans read is
/// watched from then on and its first scan queued.
pub async fn add_directory(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(covers): State<Covers>,
    State(scans): State<ScanJobs>,
    State(watch): State<FolderWatch>,
    JsonBody(new): JsonBody<NewDirectory>,
) -> Result<(StatusCode, Json<WithId<DirectorySummary>>), AppErrors> {
    let mut directory = directory_management::add_directory(db, covers.folder, new).await?;
    if directory.data.scanned {
        // Watched before its first scan starts, so a file copied in meanwhile is not missed.
        directory.data.watching = watch
            .watch(directory.id, PathBuf::from(&directory.data.path))
            .await;
        scans.queue(
            ScanScope::folder(&directory.data.path),
            ScanTrigger::DirectoryAdded,
        );
    }
    Ok((StatusCode::CREATED, Json(directory)))
}

/// `DELETE /api/v1/directories/{id}`: what each module holds of it goes with it — books' its books
/// and the series they leave without books; the files stay, and are no longer watched.
pub async fn remove_directory(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(modules): State<Modules>,
    State(watch): State<FolderWatch>,
    PathParams(id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    directory_management::remove_directory(db, modules, id).await?;
    watch.unwatch(id).await;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use crate::{
        routes::email_helper::Mailer,
        test_support::{authorized, call, json, TempDatabase, TempDir},
    };

    use crate::routes::api_routes::core_app;
    use crate::test_support::logged_in;

    #[tokio::test]
    async fn adding_a_folder_answers_its_refusals_as_json() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        files.write("Manga/Berserk v01.cbz", b"cbz");
        let app = core_app(temp.core_state(Mailer::Disabled));
        let path = |relative: &str| files.path().join(relative).to_string_lossy().into_owned();
        let (status, _, _) = call(
            &app,
            authorized(
                "POST",
                "/api/v1/directories",
                &admin,
                Some(serde_json::json!({ "path": path("Manga"), "create_library": false })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        for (body, expected_status, key) in [
            (
                serde_json::json!({ "path": path("Missing"), "create_library": false }),
                StatusCode::BAD_REQUEST,
                "directory_not_found",
            ),
            (
                serde_json::json!({ "path": path("Manga/"), "create_library": false }),
                StatusCode::CONFLICT,
                "directory_taken",
            ),
            (
                serde_json::json!({ "path": path(""), "create_library": false }),
                StatusCode::CONFLICT,
                "directory_overlaps",
            ),
            (
                serde_json::json!({ "path": path("Manga"), "create_library": true }),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                serde_json::json!({ "path": path("Manga") }),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                serde_json::json!({
                    "path": path("Manga"),
                    "create_library": true,
                    "library_type": "comics",
                    "library_name": " ",
                }),
                StatusCode::BAD_REQUEST,
                "invalid_name",
            ),
        ] {
            let label = body.to_string();
            let (status, _, answer) = call(
                &app,
                authorized("POST", "/api/v1/directories", &admin, Some(body)),
            )
            .await;
            assert_eq!(status, expected_status, "{label}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": key }),
                "{label}"
            );
        }
    }

    #[tokio::test]
    async fn only_an_admin_adds_lists_or_removes_folders() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let files = TempDir::new();
        files.write("Manga/Berserk v01.cbz", b"cbz");
        let directory = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO directories (path) VALUES ('/books')", [])
                    .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let app = core_app(temp.core_state(Mailer::Disabled));

        for (method, uri, body) in [
            ("GET", "/api/v1/directories".to_string(), None),
            (
                "POST",
                "/api/v1/directories".to_string(),
                Some(serde_json::json!({
                    "path": files.path().join("Manga").to_string_lossy(),
                    "create_library": false,
                })),
            ),
            ("DELETE", format!("/api/v1/directories/{directory}"), None),
        ] {
            let (status, _, answer) = call(&app, authorized(method, &uri, &member, body)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            assert_eq!(json(&answer), serde_json::json!({ "error": "forbidden" }));
        }
        let paths: Vec<String> = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .prepare("SELECT path FROM directories")
                    .unwrap()
                    .query_map([], |row| row.get(0))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap())
            })
            .unwrap();
        assert_eq!(paths, ["/books"], "a member adds and removes nothing");
    }
}
