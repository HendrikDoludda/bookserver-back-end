//! The tracks of an audio book made of a folder of audio files, in natural order, and which of its
//! images is its cover. The scan and the folder's fingerprint share these rules.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use crate::book_pages::{natural_order, page_media_type};

/// The extensions of a track, in any case. An `.m4b` is never a track: it is a book of its own.
const TRACK_EXTENSIONS: [&str; 10] = [
    "m4a", "mp3", "aac", "flac", "ogg", "oga", "opus", "wav", "aiff", "aif",
];

/// Whether `file_name` is a track's: an audio file by its extension, never a hidden one such as
/// macOS's `._` copies.
pub(crate) fn is_track(file_name: &str) -> bool {
    if file_name.starts_with('.') {
        return false;
    }
    Path::new(file_name)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            TRACK_EXTENSIONS
                .iter()
                .any(|track| extension.eq_ignore_ascii_case(track))
        })
}

/// The tracks directly in `folder`, in natural order; its subfolders are books of their own.
pub(crate) fn folder_tracks(folder: &Path) -> io::Result<Vec<PathBuf>> {
    files_in(folder, is_track)
}

/// The first of `folder`'s cover images in natural order, if it holds one.
pub(crate) fn folder_cover(folder: &Path) -> io::Result<Option<PathBuf>> {
    Ok(files_in(folder, is_cover_image)?.into_iter().next())
}

/// The files directly in `folder` whose name `keeps`, in natural order.
fn files_in(folder: &Path, keeps: fn(&str) -> bool) -> io::Result<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = fs::read_dir(folder)?
        .filter_map(|entry| entry.ok())
        // A symlink is never a track or a cover: it could lead out of the book's directory.
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .filter(|path| keeps(file_name(path)))
        .collect();
    files.sort_by(|a, b| natural_order(file_name(a), file_name(b)));
    Ok(files)
}

/// Whether `folder` holds tracks directly, so is an audio book.
pub(crate) fn holds_tracks(folder: &Path) -> bool {
    folder_tracks(folder).is_ok_and(|tracks| !tracks.is_empty())
}

/// Whether `file_name` is a folder of tracks' cover image: `cover` or `folder`, in any case, as a
/// JPEG, PNG or WebP; never a hidden one.
pub(crate) fn is_cover_image(file_name: &str) -> bool {
    let stem = Path::new(file_name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default();
    page_media_type(file_name).is_some()
        && (stem.eq_ignore_ascii_case("cover") || stem.eq_ignore_ascii_case("folder"))
}

fn file_name(path: &Path) -> &str {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    fn names(tracks: &[PathBuf]) -> Vec<&str> {
        tracks.iter().map(|track| file_name(track)).collect()
    }

    #[test]
    fn a_folders_tracks_are_its_audio_files_in_natural_order() {
        let dir = TempDir::new();
        for name in [
            "Track 10.flac",
            "Track 2.FLAC",
            "Track 1.mp3",
            "intro.m4a",
            "cover.jpg",
            "notes.txt",
            "Whole Book.m4b",
            ".hidden.flac",
            "._Track 3.flac",
            "CD2/Track 4.flac",
        ] {
            dir.write(&format!("book/{name}"), name.as_bytes());
        }

        assert_eq!(
            names(&folder_tracks(&dir.path().join("book")).unwrap()),
            ["intro.m4a", "Track 1.mp3", "Track 2.FLAC", "Track 10.flac"]
        );
    }

    #[test]
    fn every_track_extension_counts_in_any_case() {
        for name in [
            "a.m4a", "a.mp3", "a.aac", "a.flac", "a.ogg", "a.oga", "a.opus", "a.wav", "a.aiff",
            "a.aif", "a.OPUS", "a.Mp3",
        ] {
            assert!(is_track(name), "{name}");
        }
        for name in [
            "a.m4b", "a.wma", "a.jpg", "a.cue", "flac", ".flac", "._a.flac",
        ] {
            assert!(!is_track(name), "{name}");
        }
    }

    #[test]
    fn a_cover_image_is_named_cover_or_folder_in_any_case() {
        for name in ["cover.jpg", "Cover.JPEG", "folder.png", "FOLDER.webp"] {
            assert!(is_cover_image(name), "{name}");
        }
        for name in [
            "scan.jpg",
            "cover.gif",
            "cover.flac",
            "back cover.jpg",
            ".cover.jpg",
            "cover",
        ] {
            assert!(!is_cover_image(name), "{name}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_in_a_folder_is_no_track_wherever_it_leads() {
        let dir = TempDir::new();
        dir.write("book/1.flac", b"one");
        let outside = dir.write("elsewhere/2.flac", b"outside");
        let book = dir.path().join("book");
        std::os::unix::fs::symlink(&outside, book.join("2.flac")).unwrap();
        std::os::unix::fs::symlink(book.join("1.flac"), book.join("3.flac")).unwrap();

        assert_eq!(names(&folder_tracks(&book).unwrap()), ["1.flac"]);
    }

    #[test]
    fn a_folders_cover_is_its_first_cover_image_in_natural_order() {
        let dir = TempDir::new();
        for name in ["folder.png", "Cover.jpg", "back.jpg", "1.flac"] {
            dir.write(&format!("book/{name}"), name.as_bytes());
        }
        dir.write("no cover/back.jpg", b"back");
        dir.write("hidden/.cover.jpg", b"hidden");
        dir.write("nested/covers/cover.jpg", b"a folder down");

        let cover = |name: &str| folder_cover(&dir.path().join(name)).unwrap();

        assert_eq!(cover("book"), Some(dir.path().join("book/Cover.jpg")));
        for name in ["no cover", "hidden", "nested"] {
            assert_eq!(cover(name), None, "{name}");
        }
        assert!(folder_cover(&dir.path().join("gone")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_in_a_folder_is_no_cover_wherever_it_leads() {
        let dir = TempDir::new();
        let outside = dir.write("elsewhere/secret.jpg", b"outside");
        dir.write("book/1.flac", b"one");
        let book = dir.path().join("book");
        std::os::unix::fs::symlink(&outside, book.join("cover.jpg")).unwrap();

        assert_eq!(folder_cover(&book).unwrap(), None);
    }

    #[test]
    fn a_folder_without_tracks_or_that_is_gone_holds_none() {
        let dir = TempDir::new();
        dir.write("pages/1.jpg", b"page");
        dir.write("only m4b/Dune.m4b", b"book");

        assert!(!holds_tracks(&dir.path().join("pages")));
        assert!(!holds_tracks(&dir.path().join("only m4b")));
        assert!(!holds_tracks(&dir.path().join("gone")));
        assert!(folder_tracks(&dir.path().join("gone")).is_err());
    }
}
