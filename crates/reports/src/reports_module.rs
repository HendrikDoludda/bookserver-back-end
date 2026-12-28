//! Reports as a module of the core: the libraries of markdown texts users write together.

use std::sync::Arc;

use axum::{
    extract::{DefaultBodyLimit, FromRef},
    routing::{get, post},
    Router,
};

use rusqlite::Connection;
use tokio::runtime::Handle;

use crate::{
    database_related_scripts::db_reports,
    file_writer, files,
    office::package::MAX_PART_BYTES,
    report_errors::ReportError,
    report_models::{Report, ReportColumns},
    routes::{
        api_caller::{
            create_report, delete_report, get_document, get_file, get_library_reports, get_picture,
            get_presentation, get_report, get_version, get_versions, get_workbook,
            get_workbook_results, rename_report, report_events, restore_version, save_document,
            save_presentation, save_workbook, send_ops,
        },
        live::OpenReports,
    },
    scanner::report_scanner,
};
use bookserver_core::{
    app_state::CoreState,
    data_models::scan_model::{ScanProgress, ScanReport},
    database_related_scripts::migrations::Migration,
    db::Database,
    error_types::AppErrors,
    models::{LibraryType, QuerySeparator, WithId},
    modules::{Module, ModuleId},
    scanner::{
        cover_image_retriever::Covers,
        heartbeat::Heartbeat,
        scan::{ScanTarget, Scanner},
    },
};

/// The state of reports' routes: the core's parts and the reports open somewhere.
#[derive(Clone)]
struct ReportsState {
    core: CoreState,
    open: OpenReports,
}

impl FromRef<ReportsState> for Arc<Database> {
    fn from_ref(state: &ReportsState) -> Self {
        Arc::clone(&state.core.db)
    }
}

impl FromRef<ReportsState> for OpenReports {
    fn from_ref(state: &ReportsState) -> Self {
        state.open.clone()
    }
}

/// Reports' part of the server.
#[derive(Clone, Default)]
pub struct ReportsModule {
    open: OpenReports,
}

/// Reports' migrations, numbered from 1; an applied one is never edited.
const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "reports",
        sql: include_str!("../migrations/0001_reports.sql"),
        step: None,
    },
    Migration {
        version: 2,
        name: "history_limit",
        sql: include_str!("../migrations/0002_history_limit.sql"),
        step: None,
    },
    Migration {
        version: 3,
        name: "libraries",
        sql: include_str!("../migrations/0003_libraries.sql"),
        step: None,
    },
    Migration {
        version: 4,
        name: "files",
        sql: include_str!("../migrations/0004_files.sql"),
        step: None,
    },
];

/// Reports' routes, as the core nests them under `/api/v1/reports`.
fn report_routes() -> Router<ReportsState> {
    Router::new()
        .route(
            "/libraries/{id}/items",
            get(get_library_reports).post(create_report),
        )
        .route(
            "/{id}",
            get(get_report).patch(rename_report).delete(delete_report),
        )
        .route(
            "/{id}/document",
            get(get_document)
                .put(save_document)
                // Axum takes 2 MB unless told otherwise, and a save sends the whole text.
                .layer(DefaultBodyLimit::max(MAX_PART_BYTES as usize)),
        )
        .route(
            "/{id}/workbook",
            get(get_workbook)
                .put(save_workbook)
                .layer(DefaultBodyLimit::max(MAX_PART_BYTES as usize)),
        )
        .route(
            "/{id}/workbook/results",
            post(get_workbook_results).layer(DefaultBodyLimit::max(MAX_PART_BYTES as usize)),
        )
        .route(
            "/{id}/presentation",
            get(get_presentation)
                .put(save_presentation)
                .layer(DefaultBodyLimit::max(MAX_PART_BYTES as usize)),
        )
        .route("/{id}/file", get(get_file))
        .route("/{id}/presentation/pictures/{number}", get(get_picture))
        .route("/{id}/ops", post(send_ops))
        .route("/{id}/events", get(report_events))
        .route("/{id}/versions", get(get_versions))
        .route("/{id}/versions/{revision}", get(get_version))
        .route("/{id}/restorations", post(restore_version))
}

impl Module for ReportsModule {
    fn id(&self) -> ModuleId {
        ModuleId::Reports
    }

    fn library_types(&self) -> &'static [LibraryType] {
        &[LibraryType::Reports]
    }

    // An admin would delete texts others wrote, for good; those in a folder stay there as files.
    fn leaving_library(&self, conn: &Connection, library_id: i64) -> Result<(), AppErrors> {
        match db_reports::count_of(conn, library_id)? {
            0 => Ok(()),
            _ => Err(ReportError::LibraryHasReports.into()),
        }
    }

    fn scanner(&self) -> Option<&dyn Scanner> {
        Some(self)
    }

    // A text its file lacks edits of is nowhere else: it stays, for the library's next folder.
    fn removing_directory(&self, conn: &Connection, directory_id: i64) -> Result<(), AppErrors> {
        let reports = Database::search_for_multiple_rows_with_id_with_connection::<Report>(
            conn,
            &[ReportColumns::DirectoryId],
            &[&directory_id],
            QuerySeparator::And,
        )?;
        for WithId { id, data } in reports {
            if data.waits_for_file() {
                files::unplace(conn, id)?;
            } else {
                Database::remove_entry_with_connection::<Report>(conn, id)?;
            }
        }
        Ok(())
    }

    fn router(&self, core: &CoreState) -> Router {
        // The routes are only built as a server starts, on its runtime.
        if let Ok(runtime) = Handle::try_current() {
            runtime.spawn(file_writer::run(core.clone(), self.open.clone()));
        }
        report_routes().with_state(ReportsState {
            core: core.clone(),
            open: self.open.clone(),
        })
    }

    // An open event stream would hold its connection, and so the stop, for the whole grace.
    fn stopping(&self) {
        self.open.files.stop();
        self.open.close_all();
    }

    // Its routes answer 404 from now on, so no stream left open could be opened again.
    fn switched_off(&self) {
        self.open.close_all();
    }

    fn migrations(&self) -> &'static [Migration] {
        MIGRATIONS
    }
}

impl Scanner for ReportsModule {
    fn scan(
        &self,
        db: &Database,
        _covers: &Covers,
        targets: &[ScanTarget],
        // A report outside every directory waits for one, and is no scan's to delete.
        _full: bool,
        heartbeat: &Heartbeat,
        progress: &mut dyn FnMut(ScanProgress),
    ) -> Result<ScanReport, AppErrors> {
        report_scanner::scan(db, &self.open, targets, heartbeat, progress)
    }
}

#[cfg(test)]
mod tests {
    use axum::{body::BodyDataStream, http::StatusCode};
    use futures::StreamExt;
    use serde_json::{json, Value};
    use tower::ServiceExt;

    use super::*;
    use crate::report_models::ReportKind;
    use crate::{
        routes::reports,
        test_support::{
            insert_reports_library, reports_app_of, reports_database, ReportFolder, LIBRARY,
        },
    };
    use bookserver_core::{
        modules::{ModuleSwitches, Modules},
        routes::libraries,
        test_support::{
            add_session, authorized, call, insert_user, json_object, logged_in, module_error,
            reader, unix_now, TempDatabase,
        },
    };

    /// Alice's report, open in a stream: the app, the report's path and the stream's frames.
    async fn opened(
        temp: &TempDatabase,
        module: &ReportsModule,
        expires_in: i64,
    ) -> (Router, String, BodyDataStream) {
        let user = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "alice")))
            .unwrap();
        add_session(
            temp,
            user,
            "d1",
            "alice",
            "refresh",
            unix_now() + expires_in,
        );
        add_session(temp, user, "d2", "phone", "refresh-2", unix_now() + 600);
        let app = reports_app_of(temp, module);
        let title = Some(json!({ "title": "Trip" }));
        let made = call(
            &app,
            authorized("POST", "/api/v1/reports/libraries/1/items", "phone", title),
        )
        .await;
        let made: Value = serde_json::from_slice(&made.2).unwrap();
        let one = format!("/api/v1/reports/{}", made["id"]);
        let events = authorized("GET", &format!("{one}/events?after=0"), "alice", None);
        let response = app.clone().oneshot(events).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-type"], "text/event-stream");
        assert_eq!(response.headers()["x-accel-buffering"], "no");
        let mut frames = response.into_body().into_data_stream();
        assert_eq!(
            next(&mut frames).await.as_deref(),
            Some(
                "event: title\ndata: {\"title\":\"Trip\",\"file\":null,\"file_failed\":false}\n\n"
            )
        );
        (app, one, frames)
    }

    /// The next frame's text; `None` once the stream ended.
    async fn next(frames: &mut BodyDataStream) -> Option<String> {
        let frame = frames.next().await?.unwrap();
        Some(String::from_utf8(frame.to_vec()).unwrap())
    }

    #[tokio::test(start_paused = true)]
    async fn a_stream_sends_another_devices_edits_keeps_alive_and_ends_with_the_session() {
        let temp = reports_database();
        let module = ReportsModule::default();
        let (app, one, mut frames) = opened(&temp, &module, 25).await;
        let started = tokio::time::Instant::now();
        let op = json!({ "type": "insert", "line": "a", "after": null, "text": "# Trip" });
        let sent = json!({ "based_on": 0, "ops": [{ "id": "1", "op": op }] });
        call(
            &app,
            authorized("POST", &format!("{one}/ops"), "phone", Some(sent)),
        )
        .await;

        let frame = next(&mut frames).await.unwrap();
        let data = frame
            .strip_prefix("event: ops\ndata: ")
            .unwrap_or_else(|| panic!("not edits: {frame}"));
        assert_eq!(
            serde_json::from_str::<Value>(data).unwrap(),
            json!({ "revision": 1, "ops": [{ "revision": 1, "op": op }] })
        );
        assert_eq!(next(&mut frames).await.as_deref(), Some(":\n\n"));
        assert_eq!(next(&mut frames).await.as_deref(), Some(":\n\n"));
        assert_eq!(next(&mut frames).await, None);
        let seconds = started.elapsed().as_secs();
        assert!((20..=25).contains(&seconds), "{seconds}");
    }

    #[tokio::test]
    async fn a_deleted_report_ends_its_stream_after_saying_so() {
        let temp = reports_database();
        let module = ReportsModule::default();
        let (app, one, mut frames) = opened(&temp, &module, 600).await;
        call(&app, authorized("DELETE", &one, "phone", None)).await;
        assert_eq!(
            next(&mut frames).await.as_deref(),
            Some("event: deleted\ndata: {}\n\n")
        );
        assert_eq!(next(&mut frames).await, None);
    }

    #[tokio::test]
    async fn the_servers_stop_and_the_module_switched_off_end_every_stream() {
        let end: [fn(&ReportsModule); 2] = [Module::stopping, Module::switched_off];
        for end in end {
            let temp = reports_database();
            let module = ReportsModule::default();
            let (_app, _, mut frames) = opened(&temp, &module, 600).await;
            end(&module);
            assert_eq!(next(&mut frames).await, None);
        }
    }

    #[tokio::test]
    async fn a_stream_from_a_revision_the_report_never_had_is_refused() {
        let temp = reports_database();
        let module = ReportsModule::default();
        let (app, one, _frames) = opened(&temp, &module, 600).await;
        for query in ["?after=1", "?after=-1", "?after=x", ""] {
            let uri = format!("{one}/events{query}");
            let (status, _, _) = call(&app, authorized("GET", &uri, "alice", None)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        }
    }

    #[test]
    fn the_history_limit_counts_the_edits_already_there() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE users (id INTEGER PRIMARY KEY); INSERT INTO users VALUES (1)",
        )
        .unwrap();
        conn.execute_batch(MIGRATIONS[0].sql).unwrap();
        conn.execute_batch(
            "INSERT INTO reports_documents (id, user_id, title, created_at, updated_at)
             VALUES (1, 1, 'Trip', 0, 0), (2, 1, 'Empty', 0, 0);
             INSERT INTO reports_ops VALUES (1, 1, 'a', 'é', 0), (1, 2, 'b', 'xyz', 0);",
        )
        .unwrap();
        conn.execute_batch(MIGRATIONS[1].sql).unwrap();
        let bytes: Vec<i64> = conn
            .prepare("SELECT history_bytes FROM reports_documents ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(bytes, [205, 0]);
    }

    #[test]
    fn the_move_into_libraries_deletes_the_reports_and_gives_no_id_out_again() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE users (id INTEGER PRIMARY KEY); INSERT INTO users VALUES (1);
             CREATE TABLE library (id INTEGER PRIMARY KEY); INSERT INTO library VALUES (1);",
        )
        .unwrap();
        for migration in &MIGRATIONS[..2] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.execute_batch(
            "INSERT INTO reports_documents (id, user_id, title, created_at, updated_at)
             VALUES (6, 1, 'Trip', 0, 0), (7, 1, 'Gone', 0, 0);
             DELETE FROM reports_documents WHERE id = 7;
             INSERT INTO reports_lines VALUES (6, 'a', NULL, 'x', 1, 0);
             INSERT INTO reports_ops VALUES (6, 1, 'a', 'x', 0);
             INSERT INTO reports_history_start VALUES (6, 0, 'a', 'x');",
        )
        .unwrap();
        conn.execute_batch("BEGIN").unwrap();
        conn.execute_batch(MIGRATIONS[2].sql).unwrap();
        conn.execute_batch("COMMIT").unwrap();

        for table in ["documents", "lines", "ops", "history_start"] {
            let count: i64 = conn
                .query_row(
                    &format!("SELECT COUNT(*) FROM reports_{table}"),
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(count, 0, "{table}");
        }
        conn.execute(
            "INSERT INTO reports_documents (library_id, title, created_at, updated_at)
             VALUES (1, 'New', 0, 0)",
            [],
        )
        .unwrap();
        assert_eq!(conn.last_insert_rowid(), 8);
    }

    #[test]
    fn the_move_into_files_keeps_every_report() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE users (id INTEGER PRIMARY KEY);
             CREATE TABLE directories (id INTEGER PRIMARY KEY);
             CREATE TABLE library (id INTEGER PRIMARY KEY); INSERT INTO library VALUES (1);",
        )
        .unwrap();
        for migration in &MIGRATIONS[..3] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.execute_batch(
            "INSERT INTO reports_documents (id, library_id, title, revision, created_at, updated_at)
             VALUES (6, 1, 'Trip', 1, 0, 0), (7, 1, 'Empty', 0, 0, 0);
             INSERT INTO reports_lines VALUES (6, 'a', NULL, 'x', 1, 0);",
        )
        .unwrap();
        conn.execute_batch("BEGIN").unwrap();
        conn.execute_batch(MIGRATIONS[3].sql).unwrap();
        conn.execute_batch("COMMIT").unwrap();

        for id in [6, 7] {
            let report = files::row(&conn, id).unwrap().unwrap();
            assert_eq!((&report.file_path, report.directory_id), (&None, None));
            assert!(report.waits_for_file() && report.form.final_break);
        }
        let lines = db_reports::lines(&conn, 6).unwrap().shown();
        assert_eq!(lines[0].text, "x");
    }

    #[tokio::test]
    async fn a_report_in_a_folder_is_made_renamed_and_deleted_through_the_api() {
        let files = ReportFolder::new();
        files.put("Trips/Rome.md", "one\n");
        files.scan();
        let app = reports_app_of(&files.temp, &ReportsModule::default());
        let admin = logged_in(&files.temp, "root", "admin");
        let alice = logged_in(&files.temp, "alice", "member");
        let send = async |method: &str, path: &str, token: &str, body: Option<Value>| {
            let uri = format!("/api/v1/reports{path}");
            let (status, _, body) = call(&app, authorized(method, &uri, token, body)).await;
            let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
            (status, body)
        };
        const ITEMS: &str = "/libraries/1/items";

        let new = Some(json!({ "title": "Paris", "folder": "Trips" }));
        let (status, made) = send("POST", ITEMS, &alice, new.clone()).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(made["file"], "Trips/Paris.md");
        assert_eq!(made["file_failed"], false);
        let (status, taken) = send("POST", ITEMS, &alice, new).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(taken["error"], "report_name_taken");

        let (_, list) = send("GET", ITEMS, &alice, None).await;
        let shown: Vec<(&str, bool)> = list
            .as_array()
            .unwrap()
            .iter()
            .map(|one| {
                let file = one["file"].as_str().unwrap();
                (file, one["can_manage"].as_bool().unwrap())
            })
            .collect();
        assert_eq!(shown.len(), 2);
        assert!(shown.contains(&("Trips/Paris.md", true)));
        assert!(
            shown.contains(&("Trips/Rome.md", false)),
            "a file the scan found is only an admin's to manage"
        );

        let rome = format!("/{}", files.id_of("Trips/Rome.md"));
        let title = || Some(json!({ "title": "Milan" }));
        for (method, body) in [("PATCH", title()), ("DELETE", None)] {
            let (status, refused) = send(method, &rome, &alice, body).await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert_eq!(refused["error"], "not_report_creator");
        }
        assert_eq!(files.read("Trips/Rome.md"), "one\n");
        let (status, renamed) = send("PATCH", &rome, &admin, title()).await;
        assert_eq!(
            (status, &renamed["file"]),
            (StatusCode::OK, &json!("Trips/Milan.md"))
        );
        assert_eq!(
            send("DELETE", &rome, &admin, None).await.0,
            StatusCode::NO_CONTENT
        );
        let paris = format!("/{}", made["id"]);
        assert_eq!(
            send("DELETE", &paris, &alice, None).await.0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(files.names(), ["Trips"]);
    }

    #[tokio::test]
    async fn a_library_is_deleted_or_retyped_only_once_it_holds_no_reports() {
        let temp = reports_database();
        let books = reader(ModuleId::Books, &[LibraryType::Books]);
        let modules = Modules::new(vec![books, Arc::new(ReportsModule::default())]).unwrap();
        let admin = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "root")))
            .unwrap();
        let db = || Arc::clone(&temp.db);
        let other = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_reports_library(conn, "Work")))
            .unwrap();
        let retype = |library: i64| {
            let body = json_object(json!({ "library_type": "books" }));
            let switches = ModuleSwitches::default();
            libraries::change_library(db(), modules.clone(), switches, admin, library, body)
        };
        let delete = |library: i64| libraries::delete_library(db(), modules.clone(), library);
        let report = reports::create(db(), admin, LIBRARY, "Trip", None, ReportKind::Markdown)
            .await
            .unwrap();

        let held = Some(&ReportError::LibraryHasReports);
        assert_eq!(module_error(&retype(LIBRARY).await), held);
        assert_eq!(module_error(&delete(LIBRARY).await), held);
        retype(other).await.unwrap();

        reports::delete(db(), OpenReports::default(), admin, report.id)
            .await
            .unwrap();
        delete(LIBRARY).await.unwrap();
    }
}
