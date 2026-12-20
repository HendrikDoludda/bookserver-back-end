//! Video as a module of the core: the watch rooms.

use crate::{
    models::LibraryType,
    modules::{Module, ModuleId},
};

pub struct VideoModule;

impl Module for VideoModule {
    fn id(&self) -> ModuleId {
        ModuleId::Video
    }

    // A watch room plays an item from an outside media server, so video reads no folder.
    fn library_types(&self) -> &'static [LibraryType] {
        &[]
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::modules::Modules;

    #[test]
    fn video_owns_no_library_type() {
        let modules = Modules::new(vec![Arc::new(VideoModule)]).unwrap();
        for library_type in LibraryType::ALL {
            assert!(modules.owner_of(library_type).is_none(), "{library_type:?}");
        }
        let video = modules.get(ModuleId::Video).map(|module| module.id());
        assert_eq!(video, Some(ModuleId::Video));
    }
}
