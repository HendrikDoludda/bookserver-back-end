//! Reports as a module of the core: the markdown texts users write.

use std::sync::Arc;

use axum::{
    extract::FromRef,
    routing::{get, post},
    Router,
};

use crate::routes::{
    api_caller::{
        create_report, delete_report, get_report, get_reports, get_version, get_versions,
        rename_report, report_events, restore_version, send_ops,
    },
    live::OpenReports,
};
use bookserver_core::{
    app_state::CoreState,
    database_related_scripts::migrations::Migration,
    db::Database,
    models::LibraryType,
    modules::{Module, ModuleId},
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
#[derive(Default)]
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
];

/// Reports' routes, as the core nests them under `/api/v1/reports`.
fn report_routes() -> Router<ReportsState> {
    Router::new()
        .route("/", get(get_reports).post(create_report))
        .route(
            "/{id}",
            get(get_report).patch(rename_report).delete(delete_report),
        )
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

    // Reports are written in the app, so no folder is read.
    fn library_types(&self) -> &'static [LibraryType] {
        &[]
    }

    fn router(&self, core: &CoreState) -> Router {
        report_routes().with_state(ReportsState {
            core: core.clone(),
            open: self.open.clone(),
        })
    }

    // An open event stream would hold its connection, and so the stop, for the whole grace.
    fn stopping(&self) {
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

#[cfg(test)]
mod tests {
    use axum::{body::BodyDataStream, http::StatusCode};
    use futures::StreamExt;
    use serde_json::{json, Value};
    use tower::ServiceExt;

    use super::*;
    use crate::test_support::{reports_app_of, reports_database};
    use bookserver_core::test_support::{
        add_session, authorized, call, insert_user, unix_now, TempDatabase,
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
        let made = call(&app, authorized("POST", "/api/v1/reports", "phone", title)).await;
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
            Some("event: title\ndata: {\"title\":\"Trip\"}\n\n")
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
}
