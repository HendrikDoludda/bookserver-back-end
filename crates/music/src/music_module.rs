//! The music module: the libraries of music, so far without tables, routes or a scanner of their
//! own.

use bookserver_core::{
    models::LibraryType,
    modules::{Module, ModuleId},
};

/// Music's part of the server.
pub struct MusicModule;

impl Module for MusicModule {
    fn id(&self) -> ModuleId {
        ModuleId::Music
    }

    fn library_types(&self) -> &'static [LibraryType] {
        &[LibraryType::Music]
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bookserver_core::modules::Modules;

    use super::*;

    #[test]
    fn music_owns_music_libraries_alone_and_brings_no_scanner_or_migrations() {
        let modules = Modules::new(vec![Arc::new(MusicModule)]).unwrap();

        for library_type in LibraryType::ALL {
            let owner = modules.owner_of(library_type).map(|module| module.id());
            let expected = (library_type == LibraryType::Music).then_some(ModuleId::Music);
            assert_eq!(owner, expected, "{library_type:?}");
        }
        assert!(MusicModule.scanner().is_none());
        assert!(MusicModule.migrations().is_empty());
    }
}
