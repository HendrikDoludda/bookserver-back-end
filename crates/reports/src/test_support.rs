//! Reports' test fixtures: a database with reports' tables, reports' routes, edits, and a log
//! played back as a device does.

use std::sync::Arc;

use axum::Router;
use rusqlite::Connection;

use crate::{api_models::LineEntry, report_models::Op, reports_module::ReportsModule};
use bookserver_core::{
    modules::{Module, Modules},
    routes::email_helper::Mailer,
    test_support::TempDatabase,
};

/// Reports alone.
pub fn reports_modules() -> Modules {
    Modules::new(vec![Arc::new(ReportsModule::default())]).expect("reports registers")
}

/// A temp-file database migrated with the core's and reports' migrations, and a reports library.
pub fn reports_database() -> TempDatabase {
    let temp = TempDatabase::open_with(&reports_modules());
    let library = temp
        .db
        .setup_new_transaction(|conn| Ok(insert_reports_library(conn, "Family")))
        .expect("the library is stored");
    assert_eq!(library, LIBRARY);
    temp
}

/// The reports library [`reports_database`] starts with.
pub const LIBRARY: i64 = 1;

pub fn insert_reports_library(conn: &Connection, name: &str) -> i64 {
    conn.execute(
        "INSERT INTO library (library_name, library_type) VALUES (?1, 'reports')",
        [name],
    )
    .expect("the library is stored");
    conn.last_insert_rowid()
}

/// Reports' routes alone, mounted as the server mounts them.
pub fn reports_app(temp: &TempDatabase) -> Router {
    reports_app_of(temp, &ReportsModule::default())
}

/// [`reports_app`] of `module`, for a test that also steers it.
pub fn reports_app_of(temp: &TempDatabase, module: &ReportsModule) -> Router {
    Router::new().nest(
        "/api/v1/reports",
        module.router(&temp.core_state(Mailer::Disabled)),
    )
}

pub fn insert(line: &str, after: Option<&str>, text: &str) -> Op {
    Op::Insert {
        line: line.to_string(),
        after: after.map(str::to_string),
        text: text.to_string(),
    }
}

pub fn edit(line: &str, text: &str) -> Op {
    Op::Edit {
        line: line.to_string(),
        text: text.to_string(),
    }
}

pub fn delete(line: &str) -> Op {
    Op::Delete {
        line: line.to_string(),
    }
}

/// The lines `log` leads to from none, by a list that knows nothing of deleted lines.
pub fn replay(log: &[Op]) -> Vec<LineEntry> {
    let mut lines: Vec<LineEntry> = Vec::new();
    for op in log {
        let at = |id: &str| {
            lines
                .iter()
                .position(|line| line.id == id)
                .unwrap_or_else(|| panic!("the log names a line not shown: {id}"))
        };
        match op {
            Op::Insert { line, after, text } => {
                let place = after.as_deref().map_or(0, |id| at(id) + 1);
                lines.insert(
                    place,
                    LineEntry {
                        id: line.clone(),
                        text: text.clone(),
                    },
                );
            }
            Op::Edit { line, text } => {
                let place = at(line);
                lines[place].text = text.clone();
            }
            Op::Delete { line } => {
                let place = at(line);
                lines.remove(place);
            }
        }
    }
    lines
}
