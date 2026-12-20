//! The modules attached to the core, and the registry the core finds them in. A module reaches the
//! core only through [`Module`], so the core never names a module's own types.

use std::{fmt, sync::Arc};

use thiserror::Error;

use crate::models::LibraryType;

/// Which module a module is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleId {
    Books,
    Music,
    Video,
}

impl ModuleId {
    pub fn as_str(&self) -> &'static str {
        match self {
            ModuleId::Books => "books",
            ModuleId::Music => "music",
            ModuleId::Video => "video",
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

    /// The types of library whose folders this module reads.
    fn library_types(&self) -> &'static [LibraryType];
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

/// The registered modules: each id once, and each library type owned by one module at most.
#[derive(Clone)]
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

    /// The module that reads the folders of libraries of `library_type`, if one is registered.
    pub fn owner_of(&self, library_type: LibraryType) -> Option<&Arc<dyn Module>> {
        self.modules
            .iter()
            .find(|module| module.library_types().contains(&library_type))
    }
}

#[cfg(test)]
mod tests {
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
}
