//! Reports as a module of the core: the markdown texts users write.

use axum::{
    routing::{get, post},
    Router,
};

use crate::routes::api_caller::{
    create_report, delete_report, get_report, get_reports, rename_report, send_ops,
};
use bookserver_core::{
    app_state::CoreState,
    database_related_scripts::migrations::Migration,
    models::LibraryType,
    modules::{Module, ModuleId},
};

/// Reports' part of the server.
pub struct ReportsModule;

/// Reports' migrations, numbered from 1; an applied one is never edited.
const MIGRATIONS: &[Migration] = &[Migration {
    version: 1,
    name: "reports",
    sql: include_str!("../migrations/0001_reports.sql"),
    step: None,
}];

/// Reports' routes, as the core nests them under `/api/v1/reports`.
fn report_routes() -> Router<CoreState> {
    Router::new()
        .route("/", get(get_reports).post(create_report))
        .route(
            "/{id}",
            get(get_report).patch(rename_report).delete(delete_report),
        )
        .route("/{id}/ops", post(send_ops))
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
        report_routes().with_state(core.clone())
    }

    fn migrations(&self) -> &'static [Migration] {
        MIGRATIONS
    }
}
