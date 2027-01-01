//! Books as a module of the core: today's catalog, readers, metadata and uploads, their state,
//! their routes and their scanner.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use axum::{
    extract::FromRef,
    routing::{get, patch, post, put},
    Router,
};
use rusqlite::Connection;
use serde_json::{Map, Value};

use crate::scanner::pdf_helpers::PdfHelpers;
use crate::{
    database_related_scripts::db_books,
    metadata::{metadata_jobs::MetadataJobs, provider_keys::ProviderKeyCipher, MetadataProviders},
    routes::{
        api_caller::{
            library::{
                add_annotation, add_chapter, add_checkpoint, add_reading_sessions,
                add_series_to_library, choose_library_cover, choose_series_cover,
                clear_library_reading_mode, delete_annotation, delete_chapter, delete_checkpoint,
                delete_series, get_cover, get_current_book, get_goals, get_library_authors,
                get_library_tags, get_next_book, get_page, get_pages, get_progress, get_series,
                get_series_children, get_series_in_library, get_statistics, get_track, get_tracks,
                list_annotations, list_chapters, list_checkpoints, list_series, merge_series,
                plan_series, planned_series, remove_goal, remove_series_from_library,
                remove_series_score, request_file, reset_library_cover, reset_series_cover,
                retrieve_metadata, save_progress, search_catalog, set_goal,
                set_library_reading_mode, set_reading_mode, set_series_score, started_books,
                unplan_series, update_annotation, update_book, update_chapter, update_checkpoint,
                update_series,
            },
            metadata::{
                choose_metadata_source, get_metadata_candidates, list_metadata_providers,
                metadata_scan_status, rematch_library_metadata, remove_provider_key,
                scan_all_metadata, scan_library_metadata, set_provider_key,
            },
            uploads::{list_folders, preview_uploads, upload_file},
        },
        library_management,
    },
    scanner::folder_scanner,
};
use bookserver_core::{
    app_state::CoreState,
    data_models::scan_model::{ScanProgress, ScanReport},
    db::Database,
    error_types::AppErrors,
    models::{LibraryMetadata, LibraryType, WithId},
    modules::{Module, ModuleId},
    scanner::{
        cover_image_retriever::Covers,
        folder_watch::FolderWatch,
        heartbeat::Heartbeat,
        scan::{ScanTarget, Scanner},
        scan_jobs::ScanJobs,
    },
};

/// The state of books' routes: the core's parts and books' own.
#[derive(Clone)]
pub struct BooksState {
    pub core: CoreState,
    pub provider_keys: ProviderKeyCipher,
    pub metadata: MetadataProviders,
    pub metadata_jobs: MetadataJobs,
}

impl FromRef<BooksState> for Arc<Database> {
    fn from_ref(state: &BooksState) -> Self {
        Arc::clone(&state.core.db)
    }
}

impl FromRef<BooksState> for Covers {
    fn from_ref(state: &BooksState) -> Self {
        state.core.covers.clone()
    }
}

impl FromRef<BooksState> for ScanJobs {
    fn from_ref(state: &BooksState) -> Self {
        state.core.scans.clone()
    }
}

impl FromRef<BooksState> for FolderWatch {
    fn from_ref(state: &BooksState) -> Self {
        state.core.watch.clone()
    }
}

impl FromRef<BooksState> for ProviderKeyCipher {
    fn from_ref(state: &BooksState) -> Self {
        state.provider_keys.clone()
    }
}

impl FromRef<BooksState> for MetadataProviders {
    fn from_ref(state: &BooksState) -> Self {
        state.metadata.clone()
    }
}

impl FromRef<BooksState> for MetadataJobs {
    fn from_ref(state: &BooksState) -> Self {
        state.metadata_jobs.clone()
    }
}

/// The types of library books reads.
// Listed rather than `LibraryType::ALL`, which also holds the types other modules own.
pub const LIBRARY_TYPES: &[LibraryType] = &[
    LibraryType::Books,
    LibraryType::Audiobooks,
    LibraryType::Comics,
    LibraryType::Manga,
    LibraryType::Magazines,
    LibraryType::Documents,
    LibraryType::Others,
];

/// Books' routes, relative to `/api/v1`.
fn books_routes() -> Router<BooksState> {
    Router::new()
        .route("/libraries/{id}/series", get(get_series_in_library))
        .route("/libraries/{id}/tags", get(get_library_tags))
        .route("/libraries/{id}/authors", get(get_library_authors))
        .route(
            "/libraries/{id}/series/{series_id}",
            put(add_series_to_library).delete(remove_series_from_library),
        )
        .route(
            "/libraries/{id}/cover",
            put(choose_library_cover).delete(reset_library_cover),
        )
        .route(
            "/libraries/{id}/reading_mode",
            put(set_library_reading_mode).delete(clear_library_reading_mode),
        )
        .route("/libraries/{id}/metadata/scan", post(scan_library_metadata))
        .route(
            "/libraries/{id}/metadata/rematch",
            post(rematch_library_metadata),
        )
        .route("/series", get(list_series))
        .route("/series/planned", get(planned_series))
        .route(
            "/series/{id}",
            get(get_series).patch(update_series).delete(delete_series),
        )
        .route("/series/{id}/books", get(get_series_children))
        .route("/series/{id}/current_book", get(get_current_book))
        .route("/series/{id}/checkpoints", get(list_checkpoints))
        .route("/series/{id}/merges", post(merge_series))
        .route(
            "/series/{id}/cover",
            put(choose_series_cover).delete(reset_series_cover),
        )
        .route("/series/{id}/reading_mode", put(set_reading_mode))
        .route(
            "/series/{id}/planned",
            put(plan_series).delete(unplan_series),
        )
        .route(
            "/series/{id}/my_score",
            put(set_series_score).delete(remove_series_score),
        )
        .route(
            "/series/{id}/metadata/candidates",
            get(get_metadata_candidates),
        )
        .route("/series/{id}/metadata_source", put(choose_metadata_source))
        .route("/books/started", get(started_books))
        .route("/reading_sessions", post(add_reading_sessions))
        .route("/account/statistics", get(get_statistics))
        .route("/account/goals", get(get_goals))
        .route("/account/goals/{period}", put(set_goal).delete(remove_goal))
        .route("/books/{id}", get(retrieve_metadata).patch(update_book))
        .route("/books/{id}/next", get(get_next_book))
        .route("/books/{id}/file", get(request_file))
        .route("/books/{id}/pages", get(get_pages))
        .route("/books/{id}/pages/{number}", get(get_page))
        .route("/books/{id}/tracks", get(get_tracks))
        .route("/books/{id}/tracks/{number}", get(get_track))
        .route(
            "/books/{id}/progress",
            get(get_progress).patch(save_progress),
        )
        .route("/books/{id}/chapters", get(list_chapters).post(add_chapter))
        .route(
            "/chapters/{id}",
            patch(update_chapter).delete(delete_chapter),
        )
        .route("/books/{id}/checkpoints", post(add_checkpoint))
        .route(
            "/checkpoints/{id}",
            patch(update_checkpoint).delete(delete_checkpoint),
        )
        .route(
            "/books/{id}/annotations",
            get(list_annotations).post(add_annotation),
        )
        .route(
            "/annotations/{id}",
            patch(update_annotation).delete(delete_annotation),
        )
        .route("/covers/{kind}/{id}", get(get_cover))
        .route("/directories/{id}/folders", get(list_folders))
        .route("/directories/{id}/upload_previews", post(preview_uploads))
        .route("/directories/{id}/files/{*path}", put(upload_file))
        .route("/metadata/scan", post(scan_all_metadata))
        .route("/metadata/scan/status", get(metadata_scan_status))
        .route("/metadata/providers", get(list_metadata_providers))
        .route(
            "/metadata/providers/{name}/key",
            put(set_provider_key).delete(remove_provider_key),
        )
        .route("/search", get(search_catalog))
}

pub struct BooksModule {
    provider_keys: ProviderKeyCipher,
    metadata: MetadataProviders,
    metadata_jobs: MetadataJobs,
    /// What renders a PDF's cover and counts its pages; without helpers a PDF gets neither, but
    /// still its row.
    pdf_helpers: PdfHelpers,
    /// How many books a scan reads at once.
    scan_threads: usize,
}

impl BooksModule {
    pub fn new(
        provider_keys: ProviderKeyCipher,
        metadata: MetadataProviders,
        metadata_jobs: MetadataJobs,
    ) -> Self {
        BooksModule {
            provider_keys,
            metadata,
            metadata_jobs,
            pdf_helpers: PdfHelpers::none(),
            scan_threads: 1,
        }
    }

    /// The same module, its scanner reading PDFs with `pdf_helpers`; none without this.
    pub fn with_pdf_helpers(self, pdf_helpers: PdfHelpers) -> Self {
        BooksModule {
            pdf_helpers,
            ..self
        }
    }

    /// The same module, its scanner reading up to `scan_threads` books at once; one without this.
    pub fn with_scan_threads(self, scan_threads: usize) -> Self {
        BooksModule {
            scan_threads,
            ..self
        }
    }
}

impl Module for BooksModule {
    fn id(&self) -> ModuleId {
        ModuleId::Books
    }

    fn library_types(&self) -> &'static [LibraryType] {
        LIBRARY_TYPES
    }

    fn router(&self, core: &CoreState) -> Router {
        books_routes().with_state(BooksState {
            core: core.clone(),
            provider_keys: self.provider_keys.clone(),
            metadata: self.metadata.clone(),
            metadata_jobs: self.metadata_jobs.clone(),
        })
    }

    fn library_fields(
        &self,
        conn: &Connection,
        user_id: i64,
        libraries: &[WithId<LibraryMetadata>],
    ) -> Result<HashMap<i64, Map<String, Value>>, AppErrors> {
        library_management::library_fields(conn, user_id, libraries)
    }

    fn change_library(
        &self,
        conn: &Connection,
        library_id: i64,
        library_type: LibraryType,
        body: &Map<String, Value>,
    ) -> Result<bool, AppErrors> {
        library_management::change_library_fields(conn, library_id, library_type, body)
    }

    fn scanner(&self) -> Option<&dyn Scanner> {
        Some(self)
    }

    fn cover_names(&self, conn: &Connection) -> Result<HashSet<String>, AppErrors> {
        Ok(db_books::cover_names(conn)?)
    }

    fn removing_directory(&self, conn: &Connection, directory_id: i64) -> Result<(), AppErrors> {
        library_management::remove_directory_books(conn, directory_id)
    }
}

impl Scanner for BooksModule {
    fn scan(
        &self,
        db: &Database,
        covers: &Covers,
        targets: &[ScanTarget],
        full: bool,
        heartbeat: &Heartbeat,
        progress: &mut dyn FnMut(ScanProgress),
    ) -> Result<ScanReport, AppErrors> {
        folder_scanner::scan(
            db,
            covers,
            &self.pdf_helpers,
            targets,
            full,
            self.scan_threads,
            heartbeat,
            progress,
        )
    }
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use std::time::Duration;

    use crate::{
        metadata::MetadataProviders,
        test_support::{test_provider_keys, BookFiles, BooksDatabase},
    };
    use bookserver_core::{
        routes::email_helper::Mailer,
        scanner::folder_watch::FolderWatch,
        test_support::{authorized, call, json, unused_port, TempDatabase, TempDir},
    };

    use crate::test_support::books_app;
    use crate::test_support::{scanned_book, scanned_series};
    use bookserver_core::test_support::{canonical, logged_in};

    use super::*;
    use bookserver_core::modules::Modules;

    #[test]
    fn books_owns_every_library_type_but_those_of_the_other_modules() {
        let metadata = MetadataProviders::at(
            &format!("http://127.0.0.1:{}", unused_port()),
            Duration::from_secs(5),
        );
        let books = BooksModule::new(test_provider_keys(), metadata, MetadataJobs::new());
        let modules = Modules::new(vec![Arc::new(books)]).unwrap();
        for library_type in LibraryType::ALL {
            let owner = modules.owner_of(library_type).map(|module| module.id());
            let expected = (!matches!(
                library_type,
                LibraryType::Music
                    | LibraryType::Photos
                    | LibraryType::Reports
                    | LibraryType::Movies
                    | LibraryType::Shows
            ))
            .then_some(ModuleId::Books);
            assert_eq!(owner, expected, "{library_type:?}");
        }
    }

    #[tokio::test]
    async fn books_routes_under_a_library_another_module_reads_answer_404() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let (music, series) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Albums', 'music')",
                    [],
                )
                .unwrap();
                let music = conn.last_insert_rowid();
                conn.execute("INSERT INTO series (name) VALUES ('Saga')", [])
                    .unwrap();
                Ok((music, conn.last_insert_rowid()))
            })
            .unwrap();
        let app = books_app(temp.state(Mailer::Disabled));
        let under = |rest: &str| format!("/api/v1/libraries/{music}{rest}");

        for (method, uri, body) in [
            ("GET", under("/series"), None),
            ("GET", under("/tags"), None),
            ("GET", under("/authors"), None),
            ("PUT", under(&format!("/series/{series}")), None),
            ("DELETE", under(&format!("/series/{series}")), None),
            (
                "PUT",
                under("/cover"),
                Some(serde_json::json!({ "series_id": series })),
            ),
            ("DELETE", under("/cover"), None),
            (
                "PUT",
                under("/reading_mode"),
                Some(serde_json::json!({ "mode": "paged" })),
            ),
            ("DELETE", under("/reading_mode"), None),
            ("POST", under("/metadata/scan"), None),
            ("POST", under("/metadata/rematch"), None),
        ] {
            let (status, _, answer) = call(&app, authorized(method, &uri, &admin, body)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "not_found" }),
                "{method} {uri}"
            );
        }
        let linked: i64 = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row("SELECT COUNT(*) FROM library_elements", [], |row| {
                        row.get(0)
                    })
                    .unwrap())
            })
            .unwrap();
        assert_eq!(linked, 0, "the series is not put into the library");
    }

    #[tokio::test]
    async fn an_admin_adds_a_folder_lists_it_and_removes_it_over_http() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        let file = files.write("Manga/Berserk v01.cbz", b"cbz");
        let mut state = temp.state(Mailer::Disabled);
        // No worker: the scan adding the folder asks for would otherwise store the file's book
        // while the test reads the library.
        state.core.scans = bookserver_core::scanner::scan_jobs::ScanJobs::without_worker();
        state.core.watch = FolderWatch::start(state.core.scans.clone(), []);
        let watch = state.core.watch.clone();
        let app = books_app(state);
        let folder = files.path().join("Manga");

        let body = serde_json::json!({
            "path": folder.to_string_lossy(),
            "create_library": true,
            "library_type": "comics",
        });
        let (status, _, added) = call(
            &app,
            authorized("POST", "/api/v1/directories", &admin, Some(body)),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let directory = json(&added)["id"].as_i64().unwrap();
        let library = json(&added)["library_id"].as_i64().unwrap();
        let expected = serde_json::json!([{
            "id": directory,
            "path": canonical(&folder),
            "library_id": library,
            "scanned": true,
            "watching": true,
        }]);
        assert_eq!(json(&added), expected[0]);

        let (status, _, listed) =
            call(&app, authorized("GET", "/api/v1/directories", &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&listed), expected);
        let (_, _, libraries) =
            call(&app, authorized("GET", "/api/v1/libraries", &admin, None)).await;
        assert_eq!(
            json(&libraries),
            serde_json::json!([{
                "id": library,
                "name": "Manga",
                "library_type": "comics",
                "description": null,
                "is_sensitive": false,
                "adult_metadata": false,
                "metadata_provider": "wikidata",
                "series_count": 0,
                "book_count": 0,
                "finished_count": 0,
                "reading_mode": null,
            }]),
            "adding the folder stores no books: its scan does"
        );
        let berserk = scanned_series(&temp, "Berserk");
        scanned_book(&temp, berserk, &canonical(&file));
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("UPDATE books SET directory_id = ?1", [directory])
                    .unwrap();
                Ok(())
            })
            .unwrap();

        let uri = format!("/api/v1/directories/{directory}");
        let (status, _, body) = call(&app, authorized("DELETE", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(body.is_empty());
        assert!(!watch.watching(directory));
        let (_, _, listed) =
            call(&app, authorized("GET", "/api/v1/directories", &admin, None)).await;
        assert_eq!(json(&listed), serde_json::json!([]));
        let (_, _, series) = call(&app, authorized("GET", "/api/v1/series", &admin, None)).await;
        assert_eq!(
            json(&series),
            serde_json::json!([]),
            "its book left, and its emptied series with it"
        );
        assert!(file.exists(), "the file stays");

        let (status, _, body) = call(&app, authorized("DELETE", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&body), serde_json::json!({ "error": "not_found" }));
    }

    #[tokio::test]
    async fn only_an_admin_scans_or_deletes_a_library() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let admin = logged_in(&temp, "alice", "admin");
        let library = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('books', 'books')",
                    [],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let state = temp.state(Mailer::Disabled);
        let scans = state.core.scans.clone();
        let app = books_app(state);
        let delete = format!("/api/v1/libraries/{library}");
        let libraries = |temp: &TempDatabase| -> i64 {
            temp.db
                .setup_new_transaction(|conn| {
                    Ok(conn
                        .query_row("SELECT COUNT(*) FROM library", [], |row| row.get(0))
                        .unwrap())
                })
                .unwrap()
        };

        for (method, uri) in [
            ("POST", "/api/v1/scan"),
            ("GET", "/api/v1/scan/status"),
            ("POST", "/api/v1/directories/1/scan"),
            ("DELETE", delete.as_str()),
        ] {
            let (status, _, body) = call(&app, authorized(method, uri, &member, None)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            assert_eq!(json(&body), serde_json::json!({ "error": "forbidden" }));
        }
        assert_eq!(libraries(&temp), 1, "a member deletes nothing");

        let folder = TempDir::new();
        folder.write("Berserk v01.cbz", b"not an archive");
        let gone = TempDir::new();
        let gone_directory = temp
            .db
            .setup_new_transaction(|conn| {
                for path in [folder.path(), gone.path()] {
                    conn.execute(
                        "INSERT INTO directories (path) VALUES (?1)",
                        [path.to_string_lossy()],
                    )
                    .unwrap();
                }
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let (status, _, body) = call(&app, authorized("POST", "/api/v1/scan", &admin, None)).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(
            json(&body),
            serde_json::json!({
                "state": "idle",
                "current": null,
                "pending": { "scope": "all", "triggers": ["request"] },
                "last": null,
            }),
            "answered while the scan still waits"
        );

        scans.idle().await;
        let (status, _, body) =
            call(&app, authorized("GET", "/api/v1/scan/status", &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        let status = json(&body);
        assert_eq!(
            (&status["state"], &status["current"], &status["pending"]),
            (
                &serde_json::json!("idle"),
                &serde_json::Value::Null,
                &serde_json::Value::Null
            )
        );
        let last = &status["last"];
        for (field, expected) in [
            ("scope", serde_json::json!("all")),
            ("triggers", serde_json::json!(["request"])),
            ("outcome", serde_json::json!("completed")),
            ("added", serde_json::json!(1)),
            ("unchanged", serde_json::json!(0)),
            ("failure_count", serde_json::json!(1)),
            (
                "failures",
                serde_json::json!([{
                    "directory_id": gone_directory,
                    "relative_path": "",
                    "error_key": "directory_missing"
                }]),
            ),
        ] {
            assert_eq!(last[field], expected, "{field}");
        }
        assert!(last["finished_at"].as_i64() >= last["started_at"].as_i64());
        let measures = &last["measures"];
        for step in ["walk_ms", "hash_ms", "details_ms", "store_ms"] {
            assert!(measures[step].is_u64(), "{step}: {measures}");
        }
        assert_eq!(measures["bytes_hashed"], 14, "the whole file, once");
        let slowest = &measures["slowest"];
        assert_eq!(slowest.as_array().map(Vec::len), Some(1), "{slowest}");
        assert_eq!(
            (
                &slowest[0]["relative_path"],
                &slowest[0]["format"],
                &slowest[0]["size"]
            ),
            (
                &serde_json::json!("Berserk v01.cbz"),
                &serde_json::json!("cbz"),
                &serde_json::json!(14)
            )
        );
        assert!(slowest[0]["directory_id"].is_i64() && slowest[0]["ms"].is_u64());
        assert_eq!(libraries(&temp), 1, "a scan makes no library");

        let (status, _, _) = call(&app, authorized("DELETE", &delete, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(libraries(&temp), 0);
    }

    #[tokio::test]
    async fn an_added_folder_is_scanned_by_itself() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let files = TempDir::new();
        files.write_cbz("Manga/Berserk v01.cbz", &[("001.jpg", b"not a picture")]);
        let state = temp.state(Mailer::Disabled);
        let scans = state.core.scans.clone();
        let app = books_app(state);
        let body = serde_json::json!({
            "path": files.path().join("Manga").to_string_lossy(),
            "create_library": true,
            "library_type": "comics",
        });

        let (status, _, added) = call(
            &app,
            authorized("POST", "/api/v1/directories", &admin, Some(body)),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(
            json(&added)["watching"],
            false,
            "nothing watches in this state"
        );
        scans.idle().await;

        let (_, _, libraries) =
            call(&app, authorized("GET", "/api/v1/libraries", &admin, None)).await;
        assert_eq!(json(&libraries)[0]["series_count"], 1, "its book's series");
        let (_, _, status) =
            call(&app, authorized("GET", "/api/v1/scan/status", &admin, None)).await;
        let last = &json(&status)["last"];
        assert_eq!(
            (&last["scope"], &last["triggers"], &last["added"]),
            (
                &serde_json::json!({ "folders": [json(&added)["path"]] }),
                &serde_json::json!(["directory_added"]),
                &serde_json::json!(1)
            )
        );
    }
}
