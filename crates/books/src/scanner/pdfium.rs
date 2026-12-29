//! Finding the PDFium library, as each PDF helper does when it starts.

use std::path::{Path, PathBuf};

use pdfium_render::prelude::*;

use bookserver_core::config;

/// PDFium, and where it was loaded from.
pub struct Bound {
    pub pdfium: Pdfium,
    /// With the libraries that are there but don't load, if any came before it.
    pub place: String,
}

/// Loads the PDFium library: from the binary's folder, else the working directory, else the
/// system's library path; else why none was. Once in a process.
// `Pdfium::default()` tries only the last two places, and panics when both fail.
pub fn bind_pdfium() -> Result<Bound, String> {
    let mut refused = Vec::new();
    let bound = bind_in(&config::shipped_folders(), &mut refused).or_else(|| {
        match Pdfium::bind_to_system_library() {
            Ok(bindings) => Some((Pdfium::new(bindings), "the system's library path".into())),
            Err(error) => {
                refused.push(format!("no PDFium library can be loaded ({error:?})"));
                None
            }
        }
    });
    let refused = refused.join("; ");
    match bound {
        Some((pdfium, place)) if refused.is_empty() => Ok(Bound { pdfium, place }),
        Some((pdfium, place)) => Ok(Bound {
            pdfium,
            place: format!("{place}, as {refused}"),
        }),
        None => Err(refused),
    }
}

/// PDFium from the first of `folders` whose library loads, and that library; one that is there but
/// doesn't load is added to `refused`.
fn bind_in(folders: &[PathBuf], refused: &mut Vec<String>) -> Option<(Pdfium, String)> {
    for folder in folders {
        let path = Pdfium::pdfium_platform_library_name_at_path(folder);
        let path: &Path = path.as_ref();
        if !path.is_file() {
            continue;
        }
        match Pdfium::bind_to_library(path) {
            Ok(bindings) => return Some((Pdfium::new(bindings), path.display().to_string())),
            Err(error) => refused.push(format!(
                "the PDFium at {} can't be loaded ({error:?})",
                path.display()
            )),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use bookserver_core::test_support::TempDir;

    #[test]
    fn a_folder_without_pdfium_is_passed_over_without_a_word() {
        let empty = TempDir::new();
        fs::create_dir_all(empty.path()).unwrap();
        let mut refused = Vec::new();

        let bound = bind_in(&[empty.path().to_path_buf()], &mut refused);

        assert!(bound.is_none());
        assert!(refused.is_empty(), "{refused:?}");
    }

    #[test]
    fn a_pdfium_library_that_does_not_load_is_named_and_passed_over() {
        let broken = TempDir::new();
        let library = broken.write(
            &Pdfium::pdfium_platform_library_name().to_string_lossy(),
            b"not a library",
        );
        let mut refused = Vec::new();

        let bound = bind_in(&[broken.path().to_path_buf()], &mut refused);

        assert!(bound.is_none());
        let named = format!("the PDFium at {} can't be loaded", library.display());
        assert!(refused[0].starts_with(&named), "{refused:?}");
    }
}
