//! Reports' test fixtures: a database with reports' tables, reports' routes, edits, and a log
//! played back as a device does.

use std::{fs, path::PathBuf, sync::Arc};

use axum::Router;
use rusqlite::Connection;

use crate::{
    api_models::{EditBatch, LineEntry, SentOp},
    database_related_scripts::db_reports,
    files::{self, Folder, Written},
    report_models::{Op, Report},
    reports_module::ReportsModule,
    routes::{live::OpenReports, reports},
};
use bookserver_core::{
    data_models::scan_model::{ScanReport, ScanScope},
    modules::{Module, ModuleSwitches, Modules},
    routes::email_helper::Mailer,
    scanner::{cover_image_retriever::Covers, heartbeat::Heartbeat, scan},
    test_support::{insert_user, TempDatabase, TempDir},
};
use uuid::Uuid;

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

/// Reports' routes alone, mounted as the server mounts them; a test that needs the task writing
/// reports' files takes [`reports_app_of`].
pub fn reports_app(temp: &TempDatabase) -> Router {
    let module = ReportsModule::default();
    // That task writes what waits as it starts, and would compete with the test for the file.
    module.stopping();
    reports_app_of(temp, &module)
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

/// [`LIBRARY`] with a folder on the disk, and a user who writes in it.
pub struct ReportFolder {
    pub temp: TempDatabase,
    /// Holds the library's folder, so a test can move that one away.
    pub dir: TempDir,
    pub root: PathBuf,
    pub library: i64,
    pub user: i64,
}

impl ReportFolder {
    pub fn new() -> Self {
        let temp = reports_database();
        let dir = TempDir::new();
        fs::create_dir_all(dir.path().join("reports")).unwrap();
        let root = fs::canonicalize(dir.path().join("reports")).unwrap();
        let user = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO directories (path, library_id) VALUES (?1, ?2)",
                    rusqlite::params![root.to_str().unwrap(), LIBRARY],
                )
                .unwrap();
                Ok(insert_user(conn, "writer"))
            })
            .unwrap();
        ReportFolder {
            temp,
            dir,
            root,
            library: LIBRARY,
            user,
        }
    }

    pub fn sql<T>(&self, run: impl FnOnce(&Connection) -> T) -> T {
        self.temp
            .db
            .setup_new_transaction(|conn| Ok(run(conn)))
            .unwrap()
    }

    /// Writes `text` into the file at `relative`, its folders made; answers its path.
    pub fn put(&self, relative: &str, text: &str) -> PathBuf {
        let path = self.root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    pub fn read(&self, relative: &str) -> String {
        fs::read_to_string(self.root.join(relative)).unwrap()
    }

    /// Everything in the folder, by its path in it.
    pub fn names(&self) -> Vec<String> {
        let mut names = Vec::new();
        let mut folders = vec![self.root.clone()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                let relative = path.strip_prefix(&self.root).unwrap();
                names.push(relative.to_str().unwrap().to_string());
                if path.is_dir() {
                    folders.push(path);
                }
            }
        }
        names.sort();
        names
    }

    pub fn scan(&self) -> ScanReport {
        self.scan_as(&ReportsModule::default())
    }

    /// The core's full scan, with `module` as reports.
    pub fn scan_as(&self, module: &ReportsModule) -> ScanReport {
        self.scan_of(module, &ScanScope::All)
    }

    pub fn scan_of(&self, module: &ReportsModule, scope: &ScanScope) -> ScanReport {
        let modules = Modules::new(vec![Arc::new(module.clone())]).unwrap();
        scan::scan(
            &self.temp.db,
            &Covers::unmade(self.temp.db.folder().join("covers")),
            &modules,
            &ModuleSwitches::default(),
            scope,
            &Heartbeat::default(),
            &mut |_| {},
        )
        .unwrap()
    }

    pub fn folder(&self) -> Folder {
        self.sql(|conn| Folder::of_library(conn, self.library).unwrap().unwrap())
    }

    pub fn write(&self, id: i64) -> Written {
        files::write(&self.temp.db, id).unwrap()
    }

    /// Writes every file that waits.
    pub fn write_all(&self) {
        for id in self.sql(|conn| db_reports::waiting_for_files(conn).unwrap()) {
            self.write(id);
        }
    }

    /// The report whose file lies at `relative`.
    pub fn id_of(&self, relative: &str) -> i64 {
        let path = self.root.join(relative);
        self.sql(|conn| files::at_path(conn, path.to_str().unwrap()).unwrap())
            .unwrap_or_else(|| panic!("no report at {relative}"))
            .id
    }

    pub fn report(&self, id: i64) -> Report {
        self.sql(|conn| files::row(conn, id).unwrap().unwrap())
    }

    pub fn text(&self, id: i64) -> Vec<String> {
        let lines = self.sql(|conn| db_reports::lines(conn, id).unwrap().shown());
        lines.into_iter().map(|line| line.text).collect()
    }

    /// The id of the line that says `text`.
    pub fn line(&self, id: i64, text: &str) -> String {
        let lines = self.sql(|conn| db_reports::lines(conn, id).unwrap().shown());
        let line = lines.into_iter().find(|line| line.text == text);
        line.unwrap_or_else(|| panic!("no line says {text}")).id
    }

    /// Has a device make the line that says `text` say `new`.
    pub async fn edit_line(&self, id: i64, text: &str, new: &str) {
        self.send(id, edit(&self.line(id, text), new)).await;
    }

    pub async fn append(&self, id: i64, text: &str) {
        let last = self.sql(|conn| db_reports::lines(conn, id).unwrap().shown());
        let last = last.last().map(|line| line.id.as_str());
        self.send(id, insert(&Uuid::new_v4().to_string(), last, text))
            .await;
    }

    async fn send(&self, id: i64, op: Op) {
        let batch = EditBatch {
            based_on: self.report(id).revision,
            ops: vec![SentOp {
                id: Uuid::new_v4().to_string(),
                op,
            }],
        };
        let db = Arc::clone(&self.temp.db);
        reports::apply(db, OpenReports::default(), self.user, id, batch)
            .await
            .unwrap();
    }
}
