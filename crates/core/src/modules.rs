//! The modules attached to the core, and the registry the core finds them in. A module reaches the
//! core only through [`Module`], so the core never names a module's own types.

use std::{
    collections::{HashMap, HashSet},
    fmt,
    sync::{Arc, Mutex},
};

use axum::Router;
use rusqlite::Connection;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

use crate::{
    app_state::CoreState,
    database_related_scripts::{db_modules, migrations::Migration},
    db::Database,
    error_types::AppErrors,
    models::{LibraryMetadata, LibraryType, WithId},
    providers::OfferedProvider,
    routes::uploads::Uploads,
    scanner::{cover_image_retriever::Covers, lock, scan::Scanner},
};

/// Which module a module is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModuleId {
    Books,
    Music,
    Video,
    Photos,
    Reports,
}

impl ModuleId {
    pub const ALL: [ModuleId; 5] = [
        ModuleId::Books,
        ModuleId::Music,
        ModuleId::Video,
        ModuleId::Photos,
        ModuleId::Reports,
    ];

    /// Whether the module's rows name cover files. Known here, not through `Module`, because it
    /// matters most when the module isn't compiled in to say so.
    pub fn names_covers(&self) -> bool {
        match self {
            ModuleId::Books | ModuleId::Music | ModuleId::Video => true,
            ModuleId::Photos | ModuleId::Reports => false,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            ModuleId::Books => "books",
            ModuleId::Music => "music",
            ModuleId::Video => "video",
            ModuleId::Photos => "photos",
            ModuleId::Reports => "reports",
        }
    }
}

impl fmt::Display for ModuleId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What a module tells the core about itself.
pub trait Module: Send + Sync {
    fn id(&self) -> ModuleId;

    /// The types of library this module fills and answers for.
    fn library_types(&self) -> &'static [LibraryType];

    /// The module's routes, their state given, as the server mounts them under `/api/v1`.
    fn router(&self, _core: &CoreState) -> Router {
        Router::new()
    }

    /// Told as the server stops, before it waits for the requests under way.
    fn stopping(&self) {}

    /// This module's part of each library's answer, by library id; `libraries` are of types it
    /// owns, and `user_id` is the caller.
    fn library_fields(
        &self,
        _conn: &Connection,
        _user_id: i64,
        _libraries: &[WithId<LibraryMetadata>],
    ) -> Result<HashMap<i64, Map<String, Value>>, AppErrors> {
        Ok(HashMap::new())
    }

    /// Checks and stores this module's fields of a change to a library of a type it owns,
    /// `library_type` the one it has after the change; it runs in the core's transaction, so an
    /// error undoes the whole change. Answers whether `body` named any of its fields.
    fn change_library(
        &self,
        _conn: &Connection,
        _library_id: i64,
        _library_type: LibraryType,
        _body: &Map<String, Value>,
    ) -> Result<bool, AppErrors> {
        Ok(false)
    }

    /// The library `library_id`, of a type this module owns, is about to be deleted or to go to
    /// another module; it runs in the core's transaction, so an error keeps the library as it is.
    fn leaving_library(&self, _conn: &Connection, _library_id: i64) -> Result<(), AppErrors> {
        Ok(())
    }

    /// This module's scanner, if it reads files of its directories.
    fn scanner(&self) -> Option<&dyn Scanner> {
        None
    }

    /// What this module says about files uploaded into the directories it reads; `None` while it
    /// takes none.
    fn uploads(&self) -> Option<Arc<dyn Uploads>> {
        None
    }

    /// Every cover file this module's rows name; a full scan deletes the files no module names.
    fn cover_names(&self, _conn: &Connection) -> Result<HashSet<String>, AppErrors> {
        Ok(HashSet::new())
    }

    /// This module's migrations, numbered from 1, run after the core's in the registry's order; a
    /// table one creates is named `<module id>_…`.
    fn migrations(&self) -> &'static [Migration] {
        &[]
    }

    /// The online providers this module looks its items up through, the most specialised first.
    fn metadata_providers(&self) -> Vec<OfferedProvider> {
        Vec::new()
    }

    /// A scan ended, or a provider got a key: there may be items to look up online. The module
    /// starts doing so in the background and returns at once; called only while it is on.
    fn may_look_up(&self, _db: &Arc<Database>, _covers: &Covers, _modules: &Modules) {}

    /// An admin switched this module off, its directories no longer watched: it ends what it holds
    /// open.
    fn switched_off(&self) {}

    /// Removes this module's rows of the directory `directory_id` as the core removes it: in the
    /// core's transaction, before the directory's row goes, so an error keeps the directory.
    fn removing_directory(&self, _conn: &Connection, _directory_id: i64) -> Result<(), AppErrors> {
        Ok(())
    }
}

/// `fields`, a struct, as the JSON object a part of an answer is.
pub fn fields_of(fields: &impl Serialize) -> Map<String, Value> {
    match serde_json::to_value(fields) {
        Ok(Value::Object(fields)) => fields,
        // A struct is always an object; only a map whose keys aren't strings fails.
        other => panic!("not a struct of fields: {other:?}"),
    }
}

/// Reads `T` from the fields of `body` it names, the others left alone; a field it can't read
/// answers 400 `invalid_request`, as a body `JsonBody` can't read does.
pub fn read_fields<T: DeserializeOwned>(body: &Map<String, Value>) -> Result<T, AppErrors> {
    serde_json::from_value(Value::Object(body.clone())).map_err(|_| AppErrors::InvalidRequest)
}

/// Why a set of modules can't be registered together.
#[derive(Debug, Error, PartialEq)]
pub enum ModuleConflict {
    #[error("two modules are both {0}")]
    IdTaken(ModuleId),
    #[error("{first} and {second} both claim {} libraries", library_type.as_str())]
    LibraryTypeTaken {
        library_type: LibraryType,
        first: ModuleId,
        second: ModuleId,
    },
}

/// The registered modules: each id once, and each library type owned by one module at most. The
/// default holds none.
#[derive(Clone, Default)]
pub struct Modules {
    modules: Arc<[Arc<dyn Module>]>,
}

impl Modules {
    pub fn new(modules: Vec<Arc<dyn Module>>) -> Result<Self, ModuleConflict> {
        for (index, module) in modules.iter().enumerate() {
            for earlier in &modules[..index] {
                if earlier.id() == module.id() {
                    return Err(ModuleConflict::IdTaken(module.id()));
                }
                let shared = module
                    .library_types()
                    .iter()
                    .find(|library_type| earlier.library_types().contains(library_type));
                if let Some(&library_type) = shared {
                    return Err(ModuleConflict::LibraryTypeTaken {
                        library_type,
                        first: earlier.id(),
                        second: module.id(),
                    });
                }
            }
        }
        Ok(Modules {
            modules: modules.into(),
        })
    }

    pub fn get(&self, id: ModuleId) -> Option<&Arc<dyn Module>> {
        self.modules.iter().find(|module| module.id() == id)
    }

    /// The module libraries of `library_type` belong to, if one is registered.
    pub fn owner_of(&self, library_type: LibraryType) -> Option<&Arc<dyn Module>> {
        self.modules
            .iter()
            .find(|module| module.library_types().contains(&library_type))
    }

    /// The module whose scanner reads a directory of a library of `library_type`, or of no
    /// library: `None` while no registered module owns the type.
    pub fn reader_of(&self, library_type: Option<LibraryType>) -> Option<ModuleId> {
        match library_type {
            Some(library_type) => self.owner_of(library_type).map(|module| module.id()),
            // Every directory was books' before there were modules, and adding one without a
            // library still makes it books'.
            None => Some(ModuleId::Books),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Arc<dyn Module>> {
        self.modules.iter()
    }

    /// Tells every module that is on that there may be items to look up online.
    pub fn may_look_up(&self, switches: &ModuleSwitches, db: &Arc<Database>, covers: &Covers) {
        for module in self.iter().filter(|module| switches.is_on(module.id())) {
            module.may_look_up(db, covers, self);
        }
    }

    /// Tells every module the server is stopping.
    pub fn stopping(&self) {
        for module in self.iter() {
            module.stopping();
        }
    }
}

/// The registered modules an admin switched off, as stored; every clone shares them.
#[derive(Clone, Default)]
pub struct ModuleSwitches {
    off: Arc<Mutex<HashSet<ModuleId>>>,
    /// Held through a change from its write to its last effect, so changes take hold in the order
    /// they were stored.
    changing: Arc<tokio::sync::Mutex<()>>,
}

impl ModuleSwitches {
    /// The switches `db` stores for `modules`; a row of a module not compiled in is kept, unread.
    pub fn load(db: &Database, modules: &Modules) -> Result<Self, AppErrors> {
        let names = db.read_now(|conn| Ok(db_modules::switched_off(conn)?))?;
        let off = modules
            .iter()
            .map(|module| module.id())
            .filter(|id| names.contains(id.as_str()))
            .collect();
        Ok(ModuleSwitches {
            off: Arc::new(Mutex::new(off)),
            changing: Arc::default(),
        })
    }

    pub fn is_on(&self, id: ModuleId) -> bool {
        !lock(&self.off).contains(&id)
    }

    /// Whether the module that reads a directory of a library of `library_type`, or of none
    /// (`Modules::reader_of`), is switched off.
    pub fn reader_is_off(&self, modules: &Modules, library_type: Option<LibraryType>) -> bool {
        modules
            .reader_of(library_type)
            .is_some_and(|id| !self.is_on(id))
    }

    pub(crate) fn set(&self, id: ModuleId, on: bool) {
        let mut off = lock(&self.off);
        if on {
            off.remove(&id);
        } else {
            off.insert(id);
        }
    }

    /// Waits for the change under way to take hold, and holds off the next until the guard drops.
    pub(crate) async fn changing(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.changing.lock().await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    struct Stub {
        id: ModuleId,
        library_types: &'static [LibraryType],
    }

    impl Module for Stub {
        fn id(&self) -> ModuleId {
            self.id
        }

        fn library_types(&self) -> &'static [LibraryType] {
            self.library_types
        }
    }

    fn stub(id: ModuleId, library_types: &'static [LibraryType]) -> Arc<dyn Module> {
        Arc::new(Stub { id, library_types })
    }

    fn id_of(module: Option<&Arc<dyn Module>>) -> Option<ModuleId> {
        module.map(|module| module.id())
    }

    #[test]
    fn a_library_type_is_found_with_the_module_that_owns_it() {
        let modules = Modules::new(vec![
            stub(ModuleId::Books, &[LibraryType::Books, LibraryType::Comics]),
            stub(ModuleId::Music, &[LibraryType::Manga]),
            stub(ModuleId::Video, &[]),
        ])
        .unwrap();

        assert_eq!(
            id_of(modules.owner_of(LibraryType::Books)),
            Some(ModuleId::Books)
        );
        assert_eq!(
            id_of(modules.owner_of(LibraryType::Comics)),
            Some(ModuleId::Books)
        );
        assert_eq!(
            id_of(modules.owner_of(LibraryType::Manga)),
            Some(ModuleId::Music)
        );
        assert_eq!(
            id_of(modules.owner_of(LibraryType::Others)),
            None,
            "no module owns it"
        );
    }

    #[test]
    fn a_directory_is_read_by_its_librarys_owner_and_one_without_a_library_by_books() {
        let modules = Modules::new(vec![
            stub(ModuleId::Music, &[LibraryType::Music]),
            stub(ModuleId::Books, &[LibraryType::Books]),
        ])
        .unwrap();

        assert_eq!(
            modules.reader_of(Some(LibraryType::Music)),
            Some(ModuleId::Music)
        );
        assert_eq!(
            modules.reader_of(Some(LibraryType::Books)),
            Some(ModuleId::Books)
        );
        assert_eq!(modules.reader_of(Some(LibraryType::Comics)), None);
        assert_eq!(modules.reader_of(None), Some(ModuleId::Books));
        assert_eq!(
            Modules::default().reader_of(None),
            Some(ModuleId::Books),
            "books' whether or not it is registered"
        );
    }

    #[test]
    fn a_directory_is_off_while_the_module_that_reads_it_is_switched_off() {
        let modules = Modules::new(vec![
            stub(ModuleId::Music, &[LibraryType::Music]),
            stub(ModuleId::Books, &[LibraryType::Books]),
        ])
        .unwrap();
        let switches = ModuleSwitches::default();
        let off = |library_type| switches.reader_is_off(&modules, library_type);

        switches.set(ModuleId::Music, false);
        assert!(off(Some(LibraryType::Music)));
        assert!(!off(Some(LibraryType::Books)));
        assert!(!off(None));
        assert!(!off(Some(LibraryType::Comics)), "no module reads it");

        switches.set(ModuleId::Books, false);
        switches.set(ModuleId::Music, true);
        assert!(off(None), "books reads a directory without a library");
        assert!(off(Some(LibraryType::Books)));
        assert!(!off(Some(LibraryType::Music)), "switched on again");
    }

    #[test]
    fn a_module_is_found_by_its_id() {
        let modules = Modules::new(vec![
            stub(ModuleId::Books, &[LibraryType::Books]),
            stub(ModuleId::Video, &[]),
        ])
        .unwrap();

        assert_eq!(id_of(modules.get(ModuleId::Books)), Some(ModuleId::Books));
        assert_eq!(id_of(modules.get(ModuleId::Video)), Some(ModuleId::Video));
        assert_eq!(id_of(modules.get(ModuleId::Music)), None, "not registered");
    }

    #[test]
    fn two_modules_of_one_id_are_refused() {
        let refused = Modules::new(vec![
            stub(ModuleId::Books, &[LibraryType::Books]),
            stub(ModuleId::Video, &[]),
            stub(ModuleId::Books, &[LibraryType::Comics]),
        ]);
        assert_eq!(
            refused.err(),
            Some(ModuleConflict::IdTaken(ModuleId::Books))
        );
    }

    #[test]
    fn a_library_type_two_modules_claim_is_refused_naming_both() {
        let refused = Modules::new(vec![
            stub(
                ModuleId::Books,
                &[LibraryType::Books, LibraryType::Audiobooks],
            ),
            stub(ModuleId::Music, &[LibraryType::Audiobooks]),
        ]);
        let conflict = refused.err().unwrap();
        assert_eq!(
            conflict,
            ModuleConflict::LibraryTypeTaken {
                library_type: LibraryType::Audiobooks,
                first: ModuleId::Books,
                second: ModuleId::Music,
            }
        );
        assert_eq!(
            conflict.to_string(),
            "books and music both claim audiobooks libraries"
        );
    }

    #[test]
    fn no_modules_own_nothing() {
        let modules = Modules::new(Vec::new()).unwrap();
        for library_type in LibraryType::ALL {
            assert_eq!(id_of(modules.owner_of(library_type)), None);
        }
        assert_eq!(id_of(modules.get(ModuleId::Books)), None);
    }

    /// A module that counts how often it was told the server is stopping.
    struct Stopping {
        id: ModuleId,
        told: Arc<AtomicUsize>,
    }

    impl Module for Stopping {
        fn id(&self) -> ModuleId {
            self.id
        }

        fn library_types(&self) -> &'static [LibraryType] {
            &[]
        }

        fn stopping(&self) {
            self.told.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn every_module_is_told_once_that_the_server_is_stopping() {
        let told: Vec<Arc<AtomicUsize>> = (0..2).map(|_| Arc::default()).collect();
        let modules = Modules::new(vec![
            Arc::new(Stopping {
                id: ModuleId::Books,
                told: Arc::clone(&told[0]),
            }),
            stub(ModuleId::Music, &[]),
            Arc::new(Stopping {
                id: ModuleId::Video,
                told: Arc::clone(&told[1]),
            }),
        ])
        .unwrap();

        modules.stopping();

        let counts: Vec<usize> = told
            .iter()
            .map(|told| told.load(Ordering::SeqCst))
            .collect();
        assert_eq!(counts, [1, 1]);
    }
}
