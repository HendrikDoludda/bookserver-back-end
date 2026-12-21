//! Music's test fixtures: a database with music's tables, a music library's directory, and the
//! core's scan with music registered.

use std::{path::Path, sync::Arc, time::SystemTime};

use rusqlite::types::FromSql;

use crate::music_module::MusicModule;
use bookserver_core::{
    data_models::{
        models::{Directory, LibraryMetadata, LibraryType},
        scan_model::{ScanProgress, ScanReport, ScanScope},
    },
    db::Database,
    error_types::AppErrors,
    modules::{ModuleSwitches, Modules},
    scanner::{cover_image_retriever::Covers, heartbeat::Heartbeat, scan},
    test_support::TempDatabase,
};

/// Music alone.
pub fn music_modules() -> Modules {
    Modules::new(vec![Arc::new(MusicModule)]).expect("music registers")
}

/// A temp-file database migrated with the core's and music's migrations.
pub fn music_database() -> TempDatabase {
    TempDatabase::open_with(&music_modules())
}

/// A music library of its own holding a scanned directory row for `folder`; answers the
/// directory's id.
pub fn add_music_directory(db: &Database, folder: &Path) -> i64 {
    let library_id = db
        .insert(&LibraryMetadata {
            name: folder.to_string_lossy().into_owned(),
            library_type: LibraryType::Music,
            description: None,
            is_sensitive: false,
        })
        .unwrap();
    db.insert(&Directory {
        path: folder.to_string_lossy().into_owned(),
        library_id: Some(library_id),
        scanned: true,
        created_at: SystemTime::now(),
    })
    .unwrap()
}

/// The core's scan of `scope`, music registered: how music's scanner tests run a scan.
pub fn scan_with_music(
    db: &Database,
    scope: &ScanScope,
    heartbeat: &Heartbeat,
    progress: &mut dyn FnMut(ScanProgress),
) -> Result<ScanReport, AppErrors> {
    let covers = Covers::unmade(db.folder().join("covers"));
    scan::scan(
        db,
        &covers,
        &music_modules(),
        &ModuleSwitches::default(),
        scope,
        heartbeat,
        progress,
    )
}

/// A scan of every directory that must succeed.
pub fn scan_all(db: &Database) -> ScanReport {
    scan_with_music(db, &ScanScope::All, &Heartbeat::default(), &mut |_| {}).unwrap()
}

/// The single column `statement` selects, of every row.
pub fn column<T: FromSql>(db: &Database, statement: &str) -> Vec<T> {
    db.read_now(|conn| {
        Ok(conn
            .prepare(statement)
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap())
    })
    .unwrap()
}

/// How many rows `table` holds.
pub fn count(db: &Database, table: &str) -> i64 {
    column(db, &format!("SELECT COUNT(*) FROM {table}"))[0]
}
