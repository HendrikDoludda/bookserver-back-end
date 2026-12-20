//! The upload routes: the folders inside an added directory, what the scan will make of files
//! before they are sent, and storing one.

use std::sync::Arc;

use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};

use crate::{
    data_models::upload_model::{FolderQuery, UploadPreview, UploadPreviewRequest, UploadedFile},
    routes::uploads::{self, Upload},
};
use bookserver_core::{
    db::Database,
    error_types::AppErrors,
    scanner::{folder_watch::FolderWatch, scan_jobs::ScanJobs},
};

use bookserver_core::routes::api_caller::extractors::{
    AdminSession, JsonBody, PathParams, QueryParams,
};

/// `GET /api/v1/directories/{id}/folders?path=…`: the folders inside the directory's folder at
/// `path` — `/` between its names, left out for the directory's own — that an upload can go into,
/// in natural order.
pub async fn list_folders(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    QueryParams(query): QueryParams<FolderQuery>,
) -> Result<Json<Vec<String>>, AppErrors> {
    Ok(Json(uploads::folders_at(db, id, &query.path).await?))
}

/// `POST /api/v1/directories/{id}/upload_previews` with `{"folder", "names"}`: what the scan will
/// make of each file once uploaded into that folder, or why its upload would be refused, and the
/// room left there.
pub async fn preview_uploads(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(request): JsonBody<UploadPreviewRequest>,
) -> Result<Json<UploadPreview>, AppErrors> {
    Ok(Json(uploads::preview(db, id, request).await?))
}

/// `PUT /api/v1/directories/{id}/files/{*path}` with the file itself as the body and its
/// `Content-Length`: stores it at `path` inside the directory, making the folders missing on the
/// way; answers 201 with the path it took there. The body is no JSON, so no `JsonBody`: it is
/// streamed to disk as it arrives, never held whole.
pub async fn upload_file(
    AdminSession(session): AdminSession,
    State(db): State<Arc<Database>>,
    State(watch): State<FolderWatch>,
    State(scans): State<ScanJobs>,
    PathParams((id, path)): PathParams<(i64, String)>,
    headers: HeaderMap,
    body: Body,
) -> Result<(StatusCode, Json<UploadedFile>), AppErrors> {
    let upload = Upload {
        admin_id: session.user_id,
        directory_id: id,
        path,
        length: uploads::declared_length(&headers)?,
    };
    let path = uploads::store(db, watch, scans, upload, body.into_data_stream()).await?;
    Ok((StatusCode::CREATED, Json(UploadedFile { path })))
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };

    use std::time::Duration;

    use crate::test_support::BooksDatabase;
    use bookserver_core::{
        routes::email_helper::Mailer,
        test_support::{authorized, call, json, TempDatabase, TempDir},
    };

    use crate::test_support::books_app;
    use bookserver_core::test_support::{canonical, logged_in};

    /// A directory row for `folder`, canonical as adding it stores it; answers its id.
    fn added_directory(temp: &TempDatabase, folder: &std::path::Path) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO directories (path) VALUES (?1)",
                    [canonical(folder)],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap()
    }

    #[tokio::test]
    async fn an_admin_browses_a_directory_s_folders_in_natural_order() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let files = TempDir::new();
        for name in [
            "Berserk/Vol 10/001.jpg",
            "Berserk/Vol 2/001.jpg",
            "Berserk/.hidden/001.jpg",
            "Dune/Dune.epub",
            "Saga v01.cbz",
        ] {
            files.write(name, b"file");
        }
        let directory = added_directory(&temp, files.path());
        let app = books_app(temp.state(Mailer::Disabled));
        let folders = |query: &str| format!("/api/v1/directories/{directory}/folders{query}");

        for (query, expected) in [
            ("", serde_json::json!(["Berserk", "Dune"])),
            ("?path=berserk", serde_json::json!(["Vol 2", "Vol 10"])),
            ("?path=Berserk%2FVol%202", serde_json::json!([])),
        ] {
            let (status, _, body) =
                call(&app, authorized("GET", &folders(query), &admin, None)).await;
            assert_eq!(status, StatusCode::OK, "{query}");
            assert_eq!(json(&body), expected, "{query}");
        }
        for (uri, expected_status, key) in [
            (
                folders("?path=Vagabond"),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                folders("?path=.."),
                StatusCode::BAD_REQUEST,
                "invalid_folder_name",
            ),
            (
                folders("?path=Saga%20v01.cbz"),
                StatusCode::CONFLICT,
                "not_a_folder",
            ),
            (
                format!("/api/v1/directories/{}/folders", directory + 1),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
        ] {
            let (status, _, body) = call(&app, authorized("GET", &uri, &admin, None)).await;
            assert_eq!(status, expected_status, "{uri}");
            assert_eq!(json(&body), serde_json::json!({ "error": key }), "{uri}");
        }
        let (status, _, body) = call(&app, authorized("GET", &folders(""), &member, None)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(json(&body), serde_json::json!({ "error": "forbidden" }));
    }

    #[tokio::test]
    async fn an_admin_previews_uploads_and_each_file_answers_on_its_own() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let files = TempDir::new();
        let stored = files.write("Berserk/Berserk v01.cbz", b"cbz");
        let directory = added_directory(&temp, files.path());
        let berserk = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO series (name, match_key) VALUES ('Berserk (Dark Horse)', 'berserk')",
                    [],
                )
                .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, series, \
                     directory_id) VALUES ('Berserk', 'Unknown Author', 'cbz', 'Unknown', '', ?1, ?2, ?3)",
                    rusqlite::params![canonical(&stored), series, directory],
                )
                .unwrap();
                Ok(series)
            })
            .unwrap();
        let app = books_app(temp.state(Mailer::Disabled));
        let uri = format!("/api/v1/directories/{directory}/upload_previews");
        let preview = |folder: &str, names: serde_json::Value| {
            Some(serde_json::json!({ "folder": folder, "names": names }))
        };

        let (status, _, answer) = call(
            &app,
            authorized(
                "POST",
                &uri,
                &admin,
                preview(
                    "Berserk",
                    serde_json::json!(["Berserk v02 c10.5.cbz", "berserk V01.CBZ", "001.jpg"]),
                ),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let answer = json(&answer);
        assert!(answer["room"].is_u64(), "{answer}");
        assert_eq!(answer["folder"], "Berserk");
        assert_eq!(answer["new_folders"], serde_json::json!([]));
        assert_eq!(
            answer["files"],
            serde_json::json!([
                {
                    "name": "Berserk v02 c10.5.cbz",
                    "kind": "book",
                    "title": "Berserk",
                    "series": { "id": berserk, "name": "Berserk (Dark Horse)" },
                    "volume": 2,
                    "chapter": 10.5,
                },
                { "name": "berserk V01.CBZ", "problem": "file_taken" },
                { "name": "001.jpg", "problem": "folder_holds_books" },
            ])
        );

        let (status, _, answer) = call(
            &app,
            authorized(
                "POST",
                &uri,
                &admin,
                preview("Vinland Saga", serde_json::json!(["v01.cbz"])),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let answer = json(&answer);
        assert_eq!(answer["folder"], "Vinland Saga");
        assert_eq!(answer["new_folders"], serde_json::json!(["Vinland Saga"]));
        assert_eq!(
            answer["files"],
            serde_json::json!([{
                "name": "v01.cbz",
                "kind": "book",
                "title": "Vinland Saga",
                "series": null,
                "volume": 1,
                "chapter": null,
            }])
        );
        assert!(
            !files.path().join("Vinland Saga").exists(),
            "a preview makes no folder"
        );

        let (status, _, answer) = call(
            &app,
            authorized(
                "POST",
                &uri,
                &admin,
                preview("berserk/Extras", serde_json::json!([])),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let answer = json(&answer);
        assert_eq!(answer["folder"], "Berserk/Extras", "as the disk spells it");
        assert_eq!(answer["new_folders"], serde_json::json!(["Extras"]));
        assert_eq!(answer["files"], serde_json::json!([]));

        let too_many = serde_json::json!(vec!["v01.cbz"; 501]);
        for (uri, body, expected_status, key) in [
            (
                uri.clone(),
                preview("..", serde_json::json!([])),
                StatusCode::BAD_REQUEST,
                "invalid_folder_name",
            ),
            (
                uri.clone(),
                preview("", too_many),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                uri.clone(),
                Some(serde_json::json!({ "folder": "Berserk" })),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                format!("/api/v1/directories/{}/upload_previews", directory + 1),
                preview("", serde_json::json!([])),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
        ] {
            let (status, _, answer) = call(&app, authorized("POST", &uri, &admin, body)).await;
            assert_eq!(status, expected_status, "{key}");
            assert_eq!(json(&answer), serde_json::json!({ "error": key }));
        }
        let (status, _, answer) = call(
            &app,
            authorized(
                "POST",
                &uri,
                &member,
                preview("", serde_json::json!(["v01.cbz"])),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(json(&answer), serde_json::json!({ "error": "forbidden" }));
    }

    /// A `PUT` of an upload's `body` by the session `token`, announcing `length` when given.
    fn upload_request(uri: &str, token: &str, length: Option<&str>, body: Body) -> Request<Body> {
        let mut request = Request::put(uri).header("authorization", format!("Bearer {token}"));
        if let Some(length) = length {
            request = request.header("content-length", length);
        }
        request.body(body).unwrap()
    }

    /// `bytes` as a body arriving in pieces of 64 KiB, as a network delivers it.
    fn arriving(bytes: &[u8]) -> Body {
        let pieces: Vec<Result<axum::body::Bytes, std::io::Error>> = bytes
            .chunks(64 * 1024)
            .map(|piece| Ok(axum::body::Bytes::copy_from_slice(piece)))
            .collect();
        Body::from_stream(futures::stream::iter(pieces))
    }

    /// A body that brings nothing until its sender sends: an upload held under way.
    fn held_body() -> (
        futures::channel::mpsc::UnboundedSender<Result<axum::body::Bytes, std::io::Error>>,
        Body,
    ) {
        let (sender, receiver) = futures::channel::mpsc::unbounded();
        (sender, Body::from_stream(receiver))
    }

    fn staging_files_in(folder: &std::path::Path) -> usize {
        std::fs::read_dir(folder)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|entry| {
                        entry
                            .file_name()
                            .to_string_lossy()
                            .starts_with(crate::routes::uploads::STAGING_PREFIX)
                    })
                    .count()
            })
            .unwrap_or(0)
    }

    fn upload_notes(temp: &TempDatabase) -> Vec<String> {
        temp.db
            .read_now(|conn| {
                Ok(
                    crate::database_related_scripts::db_upload_staging::noted_before(
                        conn,
                        i64::MAX,
                    )?,
                )
            })
            .unwrap()
    }

    /// Every path inside `folder`, in order.
    fn everything_under(folder: &std::path::Path) -> Vec<std::path::PathBuf> {
        walkdir::WalkDir::new(folder)
            .sort_by_file_name()
            .into_iter()
            .flatten()
            .map(|entry| entry.into_path())
            .collect()
    }

    /// Waits up to 10 s for `condition`, which the work under way makes true.
    async fn until(condition: impl Fn() -> bool) {
        for _ in 0..1000 {
            if condition() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("not within 10 s");
    }

    #[tokio::test]
    async fn an_admin_previews_and_uploads_media_files_where_the_server_does_not_scan() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        files.write("Other (2001)/Other (2001).mkv", b"mkv");
        let directory = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO directories (path, scanned) VALUES (?1, 0)",
                    [canonical(files.path())],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let root = std::fs::canonicalize(files.path()).unwrap();
        let mut state = temp.state(Mailer::Disabled);
        state.core.scans = bookserver_core::scanner::scan_jobs::ScanJobs::without_worker();
        let app = books_app(state.clone());

        let (status, _, answer) = call(
            &app,
            authorized(
                "POST",
                &format!("/api/v1/directories/{directory}/upload_previews"),
                &admin,
                Some(serde_json::json!({
                    "folder": "Berserk (1997)",
                    "names": ["Berserk (1997).mkv", "Berserk v01.cbz"],
                })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&answer)["files"],
            serde_json::json!([
                {
                    "name": "Berserk (1997).mkv",
                    "kind": "media",
                    "title": "Berserk (1997).mkv",
                    "series": null,
                    "volume": null,
                    "chapter": null,
                },
                { "name": "Berserk v01.cbz", "problem": "not_a_media_file" },
            ])
        );

        let (status, _, answer) = call(
            &app,
            upload_request(
                &format!(
                    "/api/v1/directories/{directory}/files/Berserk%20(1997)/Berserk%20(1997).en.srt"
                ),
                &admin,
                Some("8"),
                arriving(b"subtitle"),
            ),
        )
        .await;

        assert_eq!(status, StatusCode::CREATED, "{}", json(&answer));
        assert_eq!(
            json(&answer),
            serde_json::json!({ "path": "Berserk (1997)/Berserk (1997).en.srt" })
        );
        assert_eq!(
            std::fs::read(root.join("Berserk (1997)/Berserk (1997).en.srt")).unwrap(),
            b"subtitle"
        );
        assert!(
            state.core.scans.status().pending.is_none(),
            "no scan queued"
        );
    }

    #[tokio::test]
    async fn an_admin_uploads_a_file_into_the_folder_typed_and_its_folder_is_queued_for_a_scan() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        files.write("Berserk/Berserk v01.cbz", b"cbz");
        let directory = added_directory(&temp, files.path());
        let root = std::fs::canonicalize(files.path()).unwrap();
        let mut state = temp.state(Mailer::Disabled);
        state.core.scans = bookserver_core::scanner::scan_jobs::ScanJobs::without_worker();
        let app = books_app(state.clone());
        // Three pieces of 1 MiB and a few bytes more.
        let bytes: Vec<u8> = (0..3 * 1024 * 1024 + 17)
            .map(|at| (at % 251) as u8)
            .collect();

        let (status, _, answer) = call(
            &app,
            upload_request(
                &format!("/api/v1/directories/{directory}/files/berserk/Extras/Berserk%20v02.cbz"),
                &admin,
                Some(&bytes.len().to_string()),
                arriving(&bytes),
            ),
        )
        .await;

        assert_eq!(status, StatusCode::CREATED, "{}", json(&answer));
        assert_eq!(
            json(&answer),
            serde_json::json!({ "path": "Berserk/Extras/Berserk v02.cbz" }),
            "as the disk spells the folder typed `berserk`"
        );
        assert_eq!(
            std::fs::read(root.join("Berserk/Extras/Berserk v02.cbz")).unwrap(),
            bytes
        );
        assert_eq!(staging_files_in(&root.join("Berserk/Extras")), 0);
        assert!(upload_notes(&temp).is_empty());
        let pending = state.core.scans.status().pending.expect("a scan waits");
        assert_eq!(
            pending.scope,
            bookserver_core::data_models::scan_model::ScanScope::folder(
                root.join("Berserk/Extras")
            )
        );
        assert_eq!(
            pending.triggers,
            std::collections::BTreeSet::from([
                bookserver_core::data_models::scan_model::ScanTrigger::Watcher
            ])
        );

        let (status, _, answer) = call(
            &app,
            upload_request(
                &format!("/api/v1/directories/{directory}/files/Saga%20v01.cbz"),
                &admin,
                Some("3"),
                Body::from("cbz"),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(json(&answer), serde_json::json!({ "path": "Saga v01.cbz" }));
        assert_eq!(std::fs::read(root.join("Saga v01.cbz")).unwrap(), b"cbz");
    }

    #[tokio::test]
    async fn an_upload_is_refused_before_a_byte_of_it_is_read_and_leaves_nothing() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let files = TempDir::new();
        files.write("Berserk/berserk v01.cbz", b"old");
        files.write("Dune/v01/001.jpg", b"page");
        let directory = added_directory(&temp, files.path());
        let root = std::fs::canonicalize(files.path()).unwrap();
        let before = everything_under(&root);
        let app = books_app(temp.state(Mailer::Disabled));
        let read = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let unread = || {
            let read = std::sync::Arc::clone(&read);
            Body::from_stream(futures::stream::once(async move {
                read.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"cbz"))
            }))
        };
        let huge = (u64::MAX / 2).to_string();

        for (directory, path, token, length, encoding, expected_status, key) in [
            (
                directory,
                "Berserk/Berserk%20V01.CBZ",
                &admin,
                Some("3"),
                None,
                StatusCode::CONFLICT,
                "file_taken",
            ),
            (
                directory,
                "Berserk/Berserk%20v02.cbz",
                &admin,
                None,
                None,
                StatusCode::LENGTH_REQUIRED,
                "length_required",
            ),
            (
                directory,
                "Berserk/Berserk%20v02.cbz",
                &admin,
                Some("0"),
                None,
                StatusCode::BAD_REQUEST,
                "empty_file",
            ),
            (
                directory,
                "Berserk/Berserk%20v02.cbz",
                &admin,
                Some("3"),
                Some("gzip"),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                directory,
                "New/Berserk%20v02.cbz",
                &admin,
                Some(huge.as_str()),
                None,
                StatusCode::INSUFFICIENT_STORAGE,
                "insufficient_storage",
            ),
            (
                directory,
                "001.jpg",
                &admin,
                Some("3"),
                None,
                StatusCode::BAD_REQUEST,
                "pages_in_root",
            ),
            (
                directory,
                "Berserk/001.jpg",
                &admin,
                Some("3"),
                None,
                StatusCode::CONFLICT,
                "folder_holds_books",
            ),
            (
                directory,
                "Dune/v01/Dune%20v01.cbz",
                &admin,
                Some("3"),
                None,
                StatusCode::CONFLICT,
                "folder_holds_pages",
            ),
            (
                directory,
                "Berserk/berserk%20v01.cbz/Berserk%20v02.cbz",
                &admin,
                Some("3"),
                None,
                StatusCode::CONFLICT,
                "not_a_folder",
            ),
            (
                directory,
                "Berserk/%2E%2E/Saga%20v01.cbz",
                &admin,
                Some("3"),
                None,
                StatusCode::BAD_REQUEST,
                "invalid_folder_name",
            ),
            (
                directory,
                "Berserk/.Berserk%20v02.cbz",
                &admin,
                Some("3"),
                None,
                StatusCode::BAD_REQUEST,
                "invalid_file_name",
            ),
            (
                directory,
                "New/Berserk%20v02.cbr",
                &admin,
                Some("3"),
                None,
                StatusCode::BAD_REQUEST,
                "unsupported_file_type",
            ),
            (
                directory + 1000,
                "Saga%20v01.cbz",
                &admin,
                Some("3"),
                None,
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                directory,
                "Saga%20v01.cbz",
                &member,
                Some("3"),
                None,
                StatusCode::FORBIDDEN,
                "forbidden",
            ),
        ] {
            let mut request = upload_request(
                &format!("/api/v1/directories/{directory}/files/{path}"),
                token,
                length,
                unread(),
            );
            if let Some(encoding) = encoding {
                request
                    .headers_mut()
                    .insert("content-encoding", encoding.parse().unwrap());
            }
            let (status, _, answer) = call(&app, request).await;
            assert_eq!(status, expected_status, "{path}");
            assert_eq!(json(&answer), serde_json::json!({ "error": key }), "{path}");
        }
        assert!(
            !read.load(std::sync::atomic::Ordering::SeqCst),
            "no refusal read a byte"
        );
        assert_eq!(everything_under(&root), before, "nor left anything behind");
        assert_eq!(
            std::fs::read(root.join("Berserk/berserk v01.cbz")).unwrap(),
            b"old"
        );
        assert!(upload_notes(&temp).is_empty());
    }

    #[tokio::test]
    async fn an_upload_that_breaks_off_runs_short_or_runs_long_leaves_nothing_behind() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        files.write("Berserk/Berserk v01.cbz", b"cbz");
        let directory = added_directory(&temp, files.path());
        let root = std::fs::canonicalize(files.path()).unwrap();
        let before = everything_under(&root);
        let app = books_app(temp.state(Mailer::Disabled));
        let uri = format!("/api/v1/directories/{directory}/files/New/Deeper/Saga%20v01.cbz");
        let broken = Body::from_stream(futures::stream::iter([
            Ok(axum::body::Bytes::from_static(b"half")),
            Err(std::io::Error::other("the client left")),
        ]));

        for (length, body) in [
            ("100", broken),
            ("100", Body::from("half")),
            ("4", Body::from("a whole lot more")),
        ] {
            let (status, _, answer) =
                call(&app, upload_request(&uri, &admin, Some(length), body)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "upload_incomplete" })
            );
            assert_eq!(
                everything_under(&root),
                before,
                "no file, no staging file and no folder made"
            );
            assert!(upload_notes(&temp).is_empty());
        }
    }

    #[tokio::test]
    async fn uploads_racing_for_one_name_or_one_folder_store_one_and_refuse_the_other() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        files.write("Berserk/Berserk v01.cbz", b"cbz");
        let directory = added_directory(&temp, files.path());
        let root = std::fs::canonicalize(files.path()).unwrap();
        let app = books_app(temp.state(Mailer::Disabled));

        for (folder, names, refusals) in [
            (
                "Saga",
                ["Saga%20v01.cbz", "Saga%20v01.cbz"],
                ["file_taken", "file_taken"],
            ),
            (
                "Dune/v02",
                ["001.jpg", "Dune%20v02.cbz"],
                ["folder_holds_books", "folder_holds_pages"],
            ),
        ] {
            let mut senders = Vec::new();
            let mut calls = Vec::new();
            for name in names {
                let (sender, body) = held_body();
                senders.push(sender);
                let request = upload_request(
                    &format!("/api/v1/directories/{directory}/files/{folder}/{name}"),
                    &admin,
                    Some("3"),
                    body,
                );
                let app = app.clone();
                calls.push(tokio::spawn(async move { call(&app, request).await }));
            }
            // Both checked and staged before either is placed.
            until(|| staging_files_in(&root.join(folder)) == 2).await;
            for sender in senders {
                sender
                    .unbounded_send(Ok(axum::body::Bytes::from_static(b"cbz")))
                    .unwrap();
            }

            let mut outcomes = Vec::new();
            for call in calls {
                let (status, _, answer) = call.await.unwrap();
                outcomes.push((status, json(&answer)));
            }
            outcomes.sort_by_key(|(status, _)| *status);
            assert_eq!(outcomes[0].0, StatusCode::CREATED, "{folder}: {outcomes:?}");
            assert_eq!(
                outcomes[1].0,
                StatusCode::CONFLICT,
                "{folder}: {outcomes:?}"
            );
            assert!(
                refusals
                    .iter()
                    .any(|key| outcomes[1].1 == serde_json::json!({ "error": key })),
                "{folder}: {outcomes:?}"
            );
            assert_eq!(staging_files_in(&root.join(folder)), 0);
            assert_eq!(
                std::fs::read_dir(root.join(folder)).unwrap().count(),
                1,
                "{folder}: one file, in a folder still there"
            );
        }
        assert!(upload_notes(&temp).is_empty());
    }

    #[tokio::test]
    async fn an_upload_whose_directory_is_removed_meanwhile_answers_404_and_keeps_nothing() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        files.write("Berserk/Berserk v01.cbz", b"cbz");
        let directory = added_directory(&temp, files.path());
        let root = std::fs::canonicalize(files.path()).unwrap();
        let before = everything_under(&root);
        let app = books_app(temp.state(Mailer::Disabled));
        let (sender, body) = held_body();
        let request = upload_request(
            &format!("/api/v1/directories/{directory}/files/Saga/Saga%20v01.cbz"),
            &admin,
            Some("3"),
            body,
        );
        let upload = {
            let app = app.clone();
            tokio::spawn(async move { call(&app, request).await })
        };
        until(|| staging_files_in(&root.join("Saga")) == 1).await;

        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("DELETE FROM directories WHERE id = ?1", [directory])
                    .unwrap();
                Ok(())
            })
            .unwrap();
        sender
            .unbounded_send(Ok(axum::body::Bytes::from_static(b"cbz")))
            .unwrap();
        // The body ends with its sender, as a request's ends after its last byte.
        drop(sender);
        let (status, _, answer) = upload.await.unwrap();

        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&answer), serde_json::json!({ "error": "not_found" }));
        assert_eq!(everything_under(&root), before);
        assert!(upload_notes(&temp).is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_uploaded_file_gets_the_permissions_of_a_copied_one() {
        use std::os::unix::fs::PermissionsExt;
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        let copied = files.write("copied.txt", b"copied");
        let directory = added_directory(&temp, files.path());
        let root = std::fs::canonicalize(files.path()).unwrap();
        let app = books_app(temp.state(Mailer::Disabled));

        let (status, _, _) = call(
            &app,
            upload_request(
                &format!("/api/v1/directories/{directory}/files/Saga%20v01.cbz"),
                &admin,
                Some("3"),
                Body::from("cbz"),
            ),
        )
        .await;

        assert_eq!(status, StatusCode::CREATED);
        let mode =
            |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode(&root.join("Saga v01.cbz")),
            mode(&copied),
            "0666 less the umask, as other accounts and file shares read it"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_upload_into_a_folder_the_server_may_not_write_to_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        files.write("Berserk/Berserk v01.cbz", b"cbz");
        let directory = added_directory(&temp, files.path());
        let root = std::fs::canonicalize(files.path()).unwrap();
        let berserk = root.join("Berserk");
        std::fs::set_permissions(&berserk, std::fs::Permissions::from_mode(0o555)).unwrap();
        if std::fs::write(berserk.join("probe"), b"").is_ok() {
            // Running as root, which writes anywhere.
            std::fs::set_permissions(&berserk, std::fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }
        let app = books_app(temp.state(Mailer::Disabled));

        for path in [
            "Berserk/Berserk%20v02.cbz",
            "Berserk/Extras/Berserk%20v02.cbz",
        ] {
            let (status, _, answer) = call(
                &app,
                upload_request(
                    &format!("/api/v1/directories/{directory}/files/{path}"),
                    &admin,
                    Some("3"),
                    Body::from("cbz"),
                ),
            )
            .await;
            assert_eq!(status, StatusCode::CONFLICT, "{path}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "folder_not_writable" })
            );
        }
        assert!(upload_notes(&temp).is_empty());
        std::fs::set_permissions(&berserk, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[tokio::test]
    async fn a_directory_whose_library_another_module_reads_takes_no_upload() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        files.write("Albums/cover.jpg", b"image");
        let directory = added_directory(&temp, files.path());
        let set_type = |library_type: &str| {
            temp.db
                .setup_new_transaction(|conn| {
                    conn.execute(
                        "INSERT INTO library (library_name, library_type) VALUES ('Shelf', ?1)",
                        [library_type],
                    )
                    .unwrap();
                    conn.execute(
                        "UPDATE directories SET library_id = ?1 WHERE id = ?2",
                        [conn.last_insert_rowid(), directory],
                    )
                    .unwrap();
                    Ok(())
                })
                .unwrap()
        };
        set_type("music");
        let root = std::fs::canonicalize(files.path()).unwrap();
        let before = everything_under(&root);
        let app = books_app(temp.state(Mailer::Disabled));
        let previews = format!("/api/v1/directories/{directory}/upload_previews");
        let preview = || serde_json::json!({ "folder": "", "names": ["Saga v01.cbz"] });

        for request in [
            authorized(
                "GET",
                &format!("/api/v1/directories/{directory}/folders"),
                &admin,
                None,
            ),
            authorized("POST", &previews, &admin, Some(preview())),
            upload_request(
                &format!("/api/v1/directories/{directory}/files/Saga%20v01.cbz"),
                &admin,
                Some("3"),
                Body::from("cbz"),
            ),
        ] {
            let label = format!("{} {}", request.method(), request.uri());
            let (status, _, answer) = call(&app, request).await;
            assert_eq!(status, StatusCode::CONFLICT, "{label}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "uploads_not_supported" }),
                "{label}"
            );
        }
        assert_eq!(everything_under(&root), before, "nothing is written");

        set_type("manga");
        let (status, _, _) =
            call(&app, authorized("POST", &previews, &admin, Some(preview()))).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "a library books reads takes uploads"
        );
    }
}
