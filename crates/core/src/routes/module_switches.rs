//! Switching a module compiled into the server off and on, and what follows: an off module's
//! directories are not watched and its open things end; switched on, they are watched and scanned.

use std::{path::PathBuf, sync::Arc};

use rusqlite::Connection;

use crate::{
    app_state::CoreState,
    data_models::{
        module_model::ModuleAnswer,
        scan_model::{ScanScope, ScanTrigger},
    },
    database_related_scripts::db_modules,
    db::Database,
    error_types::{AppErrors, DatabaseError},
    models::{Directory, LibraryMetadata, LibraryType, WithId},
    modules::{ModuleId, ModuleSwitches, Modules},
};

/// Every module compiled into the server, in the registry's order, and whether it is on.
pub fn all_modules(modules: &Modules, switches: &ModuleSwitches) -> Vec<ModuleAnswer> {
    modules
        .iter()
        .map(|module| answer(module.id(), switches))
        .collect()
}

/// Switches the module `name` on or off and answers it; 404 `not_found` for one not compiled in.
/// Switched off, its directories are no longer watched and it is told (`Module::switched_off`);
/// switched on, they are watched again and scanned. A switch to what it is changes nothing.
pub async fn switch(
    core: &CoreState,
    name: &str,
    enabled: bool,
) -> Result<ModuleAnswer, AppErrors> {
    let module = core
        .modules
        .iter()
        .find(|module| module.id().as_str() == name)
        .ok_or(DatabaseError::EntryNotFound)?;
    let id = module.id();
    let _changing = core.switches.changing().await;
    if core.switches.is_on(id) == enabled {
        return Ok(answer(id, &core.switches));
    }
    Arc::clone(&core.db)
        .transact(move |conn| Ok(db_modules::set_enabled(conn, id.as_str(), enabled)?))
        .await?;
    core.switches.set(id, enabled);

    let modules = core.modules.clone();
    let directories = Arc::clone(&core.db)
        .read(move |conn| directories_read_by(conn, &modules, id))
        .await?;
    if enabled {
        for (directory_id, root) in &directories {
            core.watch.watch(*directory_id, root.clone()).await;
        }
        if !directories.is_empty() {
            let folders = directories.into_iter().map(|(_, root)| root).collect();
            core.scans
                .queue(ScanScope::Folders(folders), ScanTrigger::Request);
        }
    } else {
        for (directory_id, _) in &directories {
            core.watch.unwatch(*directory_id).await;
        }
        module.switched_off();
    }
    Ok(answer(id, &core.switches))
}

/// The scanned directories to watch: each but those whose module is switched off.
pub fn watched_directories(
    conn: &Connection,
    modules: &Modules,
    switches: &ModuleSwitches,
) -> Result<Vec<(i64, PathBuf)>, AppErrors> {
    Ok(scanned_directories(conn)?
        .into_iter()
        .filter(|(_, library_type)| !switches.reader_is_off(modules, *library_type))
        .map(|(directory, _)| (directory.id, PathBuf::from(directory.data.path)))
        .collect())
}

/// The scanned directories module `id` reads.
fn directories_read_by(
    conn: &Connection,
    modules: &Modules,
    id: ModuleId,
) -> Result<Vec<(i64, PathBuf)>, AppErrors> {
    Ok(scanned_directories(conn)?
        .into_iter()
        .filter(|(_, library_type)| modules.reader_of(*library_type) == Some(id))
        .map(|(directory, _)| (directory.id, PathBuf::from(directory.data.path)))
        .collect())
}

/// A scanned directory, with the type of its library.
type Scanned = (WithId<Directory>, Option<LibraryType>);

/// Every scanned directory.
fn scanned_directories(conn: &Connection) -> Result<Vec<Scanned>, AppErrors> {
    let libraries = Database::get_all_entries_with_connection::<LibraryMetadata>(conn)?;
    let type_of = |library_id: i64| {
        libraries
            .iter()
            .find(|library| library.id == library_id)
            .map(|library| library.data.library_type)
    };
    Ok(
        Database::get_all_entries_with_connection::<Directory>(conn)?
            .into_iter()
            .filter(|directory| directory.data.scanned)
            .map(|directory| {
                let library_type = directory.data.library_id.and_then(type_of);
                (directory, library_type)
            })
            .collect(),
    )
}

fn answer(id: ModuleId, switches: &ModuleSwitches) -> ModuleAnswer {
    ModuleAnswer {
        name: id.as_str(),
        enabled: switches.is_on(id),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeSet,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use super::*;
    use crate::{
        modules::Module,
        routes::email_helper::Mailer,
        scanner::{folder_watch::FolderWatch, scan_jobs::ScanJobs},
        test_support::{canonical, reader, TempDatabase, TempDir},
    };

    /// Video, then books owning books, both counting what they are told.
    #[derive(Default)]
    struct Counting {
        id: Option<ModuleId>,
        told: AtomicUsize,
    }

    impl Module for Counting {
        fn id(&self) -> ModuleId {
            self.id.unwrap_or(ModuleId::Video)
        }

        fn library_types(&self) -> &'static [LibraryType] {
            match self.id {
                Some(ModuleId::Books) => &[LibraryType::Books],
                _ => &[],
            }
        }

        fn switched_off(&self) {
            self.told.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct Server {
        core: CoreState,
        video: Arc<Counting>,
        books: Arc<Counting>,
    }

    /// The core with video and books registered, a watch of its own and a scan worker that runs
    /// nothing, so a queued scan waits in the status.
    fn server(temp: &TempDatabase) -> Server {
        let video = Arc::new(Counting::default());
        let books = Arc::new(Counting {
            id: Some(ModuleId::Books),
            ..Counting::default()
        });
        let modules = Modules::new(vec![
            Arc::clone(&video) as Arc<dyn Module>,
            Arc::clone(&books) as Arc<dyn Module>,
        ])
        .unwrap();
        let scans = ScanJobs::without_worker();
        let core = CoreState {
            switches: ModuleSwitches::load(&temp.db, &modules).unwrap(),
            modules,
            watch: FolderWatch::start(scans.clone(), []),
            scans,
            ..temp.core_state(Mailer::Disabled)
        };
        Server { core, video, books }
    }

    fn listed(core: &CoreState) -> Vec<(&'static str, bool)> {
        all_modules(&core.modules, &core.switches)
            .into_iter()
            .map(|module| (module.name, module.enabled))
            .collect()
    }

    /// A scanned directory at `folder`, in a new library of `library_type` or in none.
    fn add_directory(
        temp: &TempDatabase,
        folder: &std::path::Path,
        library_type: Option<&str>,
    ) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                let library = library_type.map(|library_type| {
                    conn.execute(
                        "INSERT INTO library (library_name, library_type) VALUES (?1, ?1)",
                        [library_type],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                });
                conn.execute(
                    "INSERT INTO directories (path, library_id) VALUES (?1, ?2)",
                    rusqlite::params![canonical(folder), library],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap()
    }

    #[tokio::test]
    async fn every_module_starts_on_and_is_listed_in_the_registrys_order() {
        let temp = TempDatabase::open();
        let server = server(&temp);

        assert_eq!(listed(&server.core), [("video", true), ("books", true)]);
    }

    #[tokio::test]
    async fn a_switch_holds_at_once_and_after_a_restart() {
        let temp = TempDatabase::open();
        let server = server(&temp);
        let core = &server.core;

        let off = switch(core, "video", false).await.unwrap();
        assert_eq!(
            off,
            ModuleAnswer {
                name: "video",
                enabled: false
            }
        );
        assert!(!core.switches.is_on(ModuleId::Video));
        assert!(core.switches.is_on(ModuleId::Books));
        let restarted = ModuleSwitches::load(&temp.db, &core.modules).unwrap();
        assert!(!restarted.is_on(ModuleId::Video));

        switch(core, "video", true).await.unwrap();
        assert!(core.switches.is_on(ModuleId::Video));
        let restarted = ModuleSwitches::load(&temp.db, &core.modules).unwrap();
        assert!(restarted.is_on(ModuleId::Video));
    }

    #[tokio::test]
    async fn a_module_switched_off_is_told_once_and_one_switched_to_what_it_is_not_at_all() {
        let temp = TempDatabase::open();
        let server = server(&temp);
        let core = &server.core;

        switch(core, "video", true).await.unwrap();
        switch(core, "video", false).await.unwrap();
        switch(core, "video", false).await.unwrap();
        switch(core, "video", true).await.unwrap();

        assert_eq!(server.video.told.load(Ordering::SeqCst), 1);
        assert_eq!(server.books.told.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn switched_off_a_modules_directories_are_left_unwatched_and_on_again_watched_and_scanned(
    ) {
        let temp = TempDatabase::open();
        let server = server(&temp);
        let core = &server.core;
        let files = TempDir::new();
        for folder in ["Books", "Inbox", "Music"] {
            files.write(&format!("{folder}/a.txt"), b"a");
        }
        let books = add_directory(&temp, &files.path().join("Books"), Some("books"));
        let inbox = add_directory(&temp, &files.path().join("Inbox"), None);
        let music = add_directory(&temp, &files.path().join("Music"), Some("music"));
        let watched = Arc::clone(&temp.db)
            .read({
                let (modules, switches) = (core.modules.clone(), core.switches.clone());
                move |conn| watched_directories(conn, &modules, &switches)
            })
            .await
            .unwrap();
        assert_eq!(
            watched.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            [books, inbox, music],
            "a directory no registered module reads is watched as before"
        );
        for (id, root) in watched {
            assert!(core.watch.watch(id, root).await);
        }

        switch(core, "books", false).await.unwrap();
        assert!(!core.watch.watching(books));
        assert!(
            !core.watch.watching(inbox),
            "one without a library is books'"
        );
        assert!(core.watch.watching(music));
        let restarted = ModuleSwitches::load(&temp.db, &core.modules).unwrap();
        let watched_at_start = temp
            .db
            .read_now(|conn| watched_directories(conn, &core.modules, &restarted))
            .unwrap();
        assert_eq!(
            watched_at_start
                .iter()
                .map(|(id, _)| *id)
                .collect::<Vec<_>>(),
            [music]
        );
        assert_eq!(core.scans.status().pending, None, "nothing is scanned");

        switch(core, "books", true).await.unwrap();
        assert!(core.watch.watching(books));
        assert!(core.watch.watching(inbox));
        let pending = core.scans.status().pending.expect("a scan waits");
        assert_eq!(
            pending.scope,
            ScanScope::Folders(BTreeSet::from([
                PathBuf::from(canonical(&files.path().join("Books"))),
                PathBuf::from(canonical(&files.path().join("Inbox"))),
            ]))
        );
        assert_eq!(pending.triggers, BTreeSet::from([ScanTrigger::Request]));
    }

    #[tokio::test]
    async fn a_module_not_compiled_in_is_not_found_and_its_stored_switch_is_not_read() {
        let temp = TempDatabase::open();
        let server = server(&temp);
        let core = &server.core;

        for name in ["music", "photos", "Video", ""] {
            let refused = switch(core, name, false).await;
            assert!(
                matches!(
                    refused,
                    Err(AppErrors::Database(DatabaseError::EntryNotFound))
                ),
                "{name:?}"
            );
        }
        let stored: i64 = temp
            .db
            .read_now(|conn| {
                conn.execute(
                    "INSERT INTO modules (name, enabled) VALUES ('music', 0)",
                    [],
                )
                .unwrap();
                Ok(conn
                    .query_row("SELECT COUNT(*) FROM modules", [], |row| row.get(0))
                    .unwrap())
            })
            .unwrap();
        assert_eq!(stored, 1, "a refused switch stores nothing");

        let with_music = Modules::new(vec![reader(ModuleId::Music, &[])]).unwrap();
        assert!(!ModuleSwitches::load(&temp.db, &with_music)
            .unwrap()
            .is_on(ModuleId::Music));
        let restarted = ModuleSwitches::load(&temp.db, &core.modules).unwrap();
        assert!(restarted.is_on(ModuleId::Video) && restarted.is_on(ModuleId::Books));
    }
}
