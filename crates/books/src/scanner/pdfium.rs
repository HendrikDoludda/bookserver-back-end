//! Books' PDF renderer: the PDFium library, bound once at start, through which books' scanner
//! renders a PDF's first page as its cover and counts its pages.

use std::path::PathBuf;

use pdfium_render::prelude::*;

use bookserver_core::config;

/// Binds the PDFium library once: from the binary's folder, else the working directory, else the
/// system's library path. `None`, with a warning, when none has it; a library that is there but
/// can't be loaded is warned about too.
// `Pdfium::default()` tries only the last two places, and panics when both fail.
pub fn bind_pdfium() -> Option<Pdfium> {
    bind_in(&config::shipped_folders()).or_else(bind_system)
}

/// PDFium from the first of `folders` whose library loads; one that is there but doesn't load
/// is warned about.
fn bind_in(folders: &[PathBuf]) -> Option<Pdfium> {
    for folder in folders {
        let path = Pdfium::pdfium_platform_library_name_at_path(folder);
        if !path.is_file() {
            continue;
        }
        match Pdfium::bind_to_library(&path) {
            Ok(bindings) => {
                tracing::info!("PDFium loaded from {}", path.display());
                return Some(Pdfium::new(bindings));
            }
            Err(error) => tracing::warn!("PDFium at {} can't be loaded: {error:?}", path.display()),
        }
    }
    None
}

fn bind_system() -> Option<Pdfium> {
    match Pdfium::bind_to_system_library() {
        Ok(bindings) => {
            tracing::info!("PDFium loaded from the system's library path");
            Some(Pdfium::new(bindings))
        }
        Err(error) => {
            tracing::warn!("The PDFium library can't be loaded, so PDFs get no cover: {error:?}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use bookserver_core::test_support::{capture_logs, TempDir};

    #[test]
    fn a_folder_without_pdfium_is_passed_over_without_a_warning() {
        let empty = TempDir::new();
        fs::create_dir_all(empty.path()).unwrap();

        let mut bound = None;
        let logs = capture_logs(|| bound = bind_in(&[empty.path().to_path_buf()]));

        assert!(bound.is_none());
        assert!(!logs.contains("PDFium"), "{logs}");
    }

    #[test]
    fn a_pdfium_library_that_does_not_load_is_warned_about_and_passed_over() {
        let broken = TempDir::new();
        let library = broken.write(
            &Pdfium::pdfium_platform_library_name().to_string_lossy(),
            b"not a library",
        );

        let mut bound = None;
        let logs = capture_logs(|| bound = bind_in(&[broken.path().to_path_buf()]));

        assert!(bound.is_none());
        assert!(
            logs.contains(&format!("PDFium at {} can't be loaded", library.display())),
            "{logs}"
        );
    }
}
