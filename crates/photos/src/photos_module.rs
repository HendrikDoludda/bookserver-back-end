//! Photos as a module of the core: the libraries of photos.

use bookserver_core::{
    models::LibraryType,
    modules::{Module, ModuleId},
};

/// Photos' part of the server.
pub struct PhotosModule;

impl Module for PhotosModule {
    fn id(&self) -> ModuleId {
        ModuleId::Photos
    }

    fn library_types(&self) -> &'static [LibraryType] {
        &[LibraryType::Photos]
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bookserver_core::modules::Modules;

    use super::*;

    #[test]
    fn photos_owns_photo_libraries_alone() {
        let modules = Modules::new(vec![Arc::new(PhotosModule)]).unwrap();

        for library_type in LibraryType::ALL {
            let owner = modules.owner_of(library_type).map(|module| module.id());
            let expected = (library_type == LibraryType::Photos).then_some(ModuleId::Photos);
            assert_eq!(owner, expected, "{library_type:?}");
        }
    }
}
