//! Books as a module of the core: today's catalog, readers, metadata and uploads.

use crate::{
    models::LibraryType,
    modules::{Module, ModuleId},
};

pub struct BooksModule;

impl Module for BooksModule {
    fn id(&self) -> ModuleId {
        ModuleId::Books
    }

    // Listed rather than `LibraryType::ALL`, which also holds the types other modules own.
    fn library_types(&self) -> &'static [LibraryType] {
        &[
            LibraryType::Books,
            LibraryType::Audiobooks,
            LibraryType::Comics,
            LibraryType::Manga,
            LibraryType::Magazines,
            LibraryType::Documents,
            LibraryType::Others,
        ]
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::modules::Modules;

    #[test]
    fn books_owns_every_library_type() {
        let modules = Modules::new(vec![Arc::new(BooksModule)]).unwrap();
        for library_type in LibraryType::ALL {
            let owner = modules.owner_of(library_type).map(|module| module.id());
            assert_eq!(owner, Some(ModuleId::Books), "{library_type:?}");
        }
    }
}
