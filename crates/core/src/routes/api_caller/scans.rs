//! Scanning the added folders, all of them or one, in the background, and the scan's status.

use std::sync::Arc;

use axum::{extract::State, http::StatusCode, Json};

use crate::{
    data_models::scan_model::{ScanScope, ScanStatus},
    db::Database,
    error_types::{AppErrors, DirectoryError, LibraryError},
    models::{Directory, LibraryMetadata},
    modules::{ModuleSwitches, Modules},
    scanner::scan_jobs::ScanJobs,
};

use super::extractors::{AdminSession, PathParams};

/// `POST /api/v1/scan`: scans every added folder in the background. Answers 202 and the status
/// that shows the scan waiting, or 409 `scan_in_progress` while a scan runs or waits.
pub async fn scan_all_directories(
    _admin: AdminSession,
    State(scans): State<ScanJobs>,
) -> Result<(StatusCode, Json<ScanStatus>), AppErrors> {
    Ok((StatusCode::ACCEPTED, Json(scans.request(ScanScope::All)?)))
}

/// `POST /api/v1/directories/{id}/scan`: scans one added folder in the background; answers as
/// `POST /api/v1/scan` does, 404 for a folder that isn't added, 409 `directory_not_scanned` for
/// one added unscanned and `module_off` for one whose module is switched off.
pub async fn scan_directory(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(scans): State<ScanJobs>,
    State(modules): State<Modules>,
    State(switches): State<ModuleSwitches>,
    PathParams(id): PathParams<i64>,
) -> Result<(StatusCode, Json<ScanStatus>), AppErrors> {
    let (directory, library_type) = db
        .read(move |conn| {
            let directory = Database::get_entry_with_connection::<Directory>(conn, id)?;
            let library = directory
                .library_id
                .map(|library| {
                    Database::get_entry_with_connection::<LibraryMetadata>(conn, library)
                })
                .transpose()?;
            Ok((directory, library.map(|library| library.library_type)))
        })
        .await?;
    if !directory.scanned {
        return Err(DirectoryError::NotScanned.into());
    }
    if switches.reader_is_off(&modules, library_type) {
        return Err(LibraryError::ModuleOff.into());
    }
    let status = scans.request(ScanScope::folder(directory.path))?;
    Ok((StatusCode::ACCEPTED, Json(status)))
}

/// `GET /api/v1/scan/status`: whether a scan runs and how far it got, the scan that waits, and
/// how the last one ended.
pub async fn scan_status(_admin: AdminSession, State(scans): State<ScanJobs>) -> Json<ScanStatus> {
    Json(scans.status())
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use crate::{
        modules::ModuleId,
        routes::email_helper::Mailer,
        scanner::folder_watch::FolderWatch,
        test_support::{authorized, call, json, TempDatabase, TempDir},
    };

    use crate::routes::api_routes::core_app;
    use crate::test_support::{canonical, logged_in};

    #[tokio::test]
    async fn a_scan_asked_for_while_another_waits_answers_409_json() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let directory = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO directories (path) VALUES ('/books')", [])
                    .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        // No worker, so the first scan waits for as long as the test runs.
        let mut state = temp.core_state(Mailer::Disabled);
        state.scans = crate::scanner::scan_jobs::ScanJobs::without_worker();
        let app = core_app(state);
        let one_folder = format!("/api/v1/directories/{directory}/scan");
        let waiting = serde_json::json!({
            "scope": { "folders": ["/books"] },
            "triggers": ["request"],
        });

        let (status, _, body) = call(&app, authorized("POST", &one_folder, &admin, None)).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(json(&body)["pending"], waiting);

        for uri in ["/api/v1/scan", one_folder.as_str()] {
            let (status, _, body) = call(&app, authorized("POST", uri, &admin, None)).await;
            assert_eq!(status, StatusCode::CONFLICT, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "scan_in_progress" }),
                "{uri}"
            );
        }
        let (status, _, body) = call(
            &app,
            authorized("POST", "/api/v1/directories/999/scan", &admin, None),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&body), serde_json::json!({ "error": "not_found" }));
        let (_, _, body) = call(&app, authorized("GET", "/api/v1/scan/status", &admin, None)).await;
        assert_eq!(json(&body)["pending"], waiting, "still the one scan");
    }

    #[tokio::test]
    async fn a_folder_whose_module_is_switched_off_is_not_scanned_alone() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let directory = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO directories (path) VALUES ('/books')", [])
                    .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let mut state = temp.core_state(Mailer::Disabled);
        state.scans = crate::scanner::scan_jobs::ScanJobs::without_worker();
        let switches = state.switches.clone();
        let app = core_app(state);
        let uri = format!("/api/v1/directories/{directory}/scan");

        switches.set(ModuleId::Books, false);
        let (status, _, body) = call(&app, authorized("POST", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(json(&body), serde_json::json!({ "error": "module_off" }));
        let (_, _, scans) =
            call(&app, authorized("GET", "/api/v1/scan/status", &admin, None)).await;
        assert_eq!(json(&scans)["pending"], serde_json::Value::Null);

        switches.set(ModuleId::Books, true);
        let (status, _, _) = call(&app, authorized("POST", &uri, &admin, None)).await;
        assert_eq!(
            status,
            StatusCode::ACCEPTED,
            "books reads a folder without a library"
        );
    }

    #[tokio::test]
    async fn a_folder_added_unscanned_is_neither_watched_nor_scanned_and_its_scan_is_refused() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        files.write("Media/Berserk v01.cbz", b"cbz");
        // No worker: a scan queued would wait in the status for as long as the test runs.
        let mut state = temp.core_state(Mailer::Disabled);
        state.scans = crate::scanner::scan_jobs::ScanJobs::without_worker();
        state.watch = FolderWatch::start(state.scans.clone(), []);
        let watch = state.watch.clone();
        let app = core_app(state);
        let folder = files.path().join("Media");

        let with_library = serde_json::json!({
            "path": folder.to_string_lossy(),
            "scanned": false,
            "create_library": true,
            "library_type": "comics",
        });
        let (status, _, body) = call(
            &app,
            authorized("POST", "/api/v1/directories", &admin, Some(with_library)),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "invalid_request" })
        );

        let body = serde_json::json!({
            "path": folder.to_string_lossy(),
            "scanned": false,
            "create_library": false,
        });
        let (status, _, added) = call(
            &app,
            authorized("POST", "/api/v1/directories", &admin, Some(body)),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let directory = json(&added)["id"].as_i64().unwrap();
        assert_eq!(
            json(&added),
            serde_json::json!({
                "id": directory,
                "path": canonical(&folder),
                "library_id": null,
                "library_type": null,
                "scanned": false,
                "watching": false,
            })
        );
        assert!(!watch.watching(directory));
        let (_, _, status) =
            call(&app, authorized("GET", "/api/v1/scan/status", &admin, None)).await;
        assert_eq!(
            json(&status)["pending"],
            serde_json::Value::Null,
            "no scan queued"
        );

        let uri = format!("/api/v1/directories/{directory}/scan");
        let (status, _, body) = call(&app, authorized("POST", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "directory_not_scanned" })
        );
        let (_, _, status) =
            call(&app, authorized("GET", "/api/v1/scan/status", &admin, None)).await;
        assert_eq!(json(&status)["pending"], serde_json::Value::Null);
    }
}
