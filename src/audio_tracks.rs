//! The tracks of an audio book made of a folder of audio files, in natural order — its own, or
//! those of its disc folders — and which of its images is its cover. The scan and the folder's
//! fingerprint share these rules.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use crate::{
    book_pages::{natural_order, page_media_type},
    scanner::folder_scanner::is_hidden,
};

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

/// The media type an audio file is served as, by its extension in any case: a track's, or an
/// `.m4b`'s; `None` for any other file.
pub(crate) fn media_type(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    // `mime_guess` answers `audio/m4b` or `audio/m4a`, which browsers and players don't know.
    Some(match extension.as_str() {
        "m4a" | "m4b" => "audio/mp4",
        "mp3" => "audio/mpeg",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "aiff" | "aif" => "audio/aiff",
        _ => return None,
    })
}

/// The tracks of the book `folder` is, in natural order: those directly in it, else its
/// [`disc_folders`]' one disc after the other. Any other subfolder is a book of its own.
pub(crate) fn folder_tracks(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let own = files_in(folder, is_track)?;
    if !own.is_empty() {
        return Ok(own);
    }
    let mut tracks = Vec::new();
    for disc in discs(folder)? {
        tracks.extend(files_in(&disc, is_track)?);
    }
    Ok(tracks)
}

/// The first of `folder`'s cover images in natural order, else the first a disc of it holds.
pub(crate) fn folder_cover(folder: &Path) -> io::Result<Option<PathBuf>> {
    if let Some(cover) = files_in(folder, is_cover_image)?.into_iter().next() {
        return Ok(Some(cover));
    }
    for disc in disc_folders(folder)? {
        if let Some(cover) = files_in(&disc, is_cover_image)?.into_iter().next() {
            return Ok(Some(cover));
        }
    }
    Ok(None)
}

/// The disc folders that make `folder` one book, in natural order: it holds no tracks itself,
/// every subfolder of it has a disc name ([`is_disc_name`]), and one of them holds tracks. None
/// for any other folder.
pub(crate) fn disc_folders(folder: &Path) -> io::Result<Vec<PathBuf>> {
    // Subfolders first: most folders have none, which ends it after one read.
    let discs = discs(folder)?;
    if discs.is_empty() || !files_in(folder, is_track)?.is_empty() {
        return Ok(Vec::new());
    }
    Ok(discs)
}

/// Whether `folder` is a book of disc folders, so its discs are no books of their own.
pub(crate) fn holds_discs(folder: &Path) -> bool {
    disc_folders(folder).is_ok_and(|discs| !discs.is_empty())
}

/// [`disc_folders`] without the check of `folder`'s own tracks.
fn discs(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut discs = Vec::new();
    for entry in fs::read_dir(folder)?.filter_map(|entry| entry.ok()) {
        let name = entry.file_name();
        // A symlink leads to no disc: what it names may lie outside the book's directory.
        if is_hidden(&name) || !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        if !name.to_str().is_some_and(is_disc_name) {
            return Ok(Vec::new());
        }
        discs.push(entry.path());
    }
    if !discs.iter().any(|disc| holds_tracks(disc)) {
        return Ok(Vec::new());
    }
    discs.sort_by(|a, b| natural_order(file_name(a), file_name(b)));
    Ok(discs)
}

/// Whether `name` is a disc folder's: `cd`, `disc` or `disk` in any case, a space, `_`, `-` or `.`
/// or nothing, then one to three digits — `CD1`, `Disc 2`, `disk_03` — and nothing more.
pub(crate) fn is_disc_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some(rest) = ["cd", "disc", "disk"]
        .iter()
        .find_map(|word| lower.strip_prefix(word))
    else {
        return false;
    };
    let digits = rest.strip_prefix([' ', '_', '-', '.']).unwrap_or(rest);
    (1..=3).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit())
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
    files_in(folder, is_track).is_ok_and(|tracks| !tracks.is_empty())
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
    fn every_track_and_an_m4b_has_a_standard_audio_media_type_in_any_case() {
        for (name, expected) in [
            ("1.m4a", "audio/mp4"),
            ("Dune.M4B", "audio/mp4"),
            ("1.mp3", "audio/mpeg"),
            ("1.aac", "audio/aac"),
            ("1.Flac", "audio/flac"),
            ("1.ogg", "audio/ogg"),
            ("1.oga", "audio/ogg"),
            ("1.opus", "audio/ogg"),
            ("1.wav", "audio/wav"),
            ("1.aiff", "audio/aiff"),
            ("1.AIF", "audio/aiff"),
        ] {
            assert_eq!(media_type(Path::new(name)), Some(expected), "{name}");
        }
        for extension in TRACK_EXTENSIONS {
            let name = format!("1.{extension}");
            assert!(media_type(Path::new(&name)).is_some(), "{name}");
        }
        for name in ["Dune.epub", "cover.jpg", "flac", "Dune", "1.wma"] {
            assert_eq!(media_type(Path::new(name)), None, "{name}");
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
    fn a_disc_name_is_cd_disc_or_disk_and_up_to_three_digits() {
        for name in [
            "CD1", "cd 2", "Disc 3", "DISC_04", "disk-5", "Disk.6", "cd100", "CD 001",
        ] {
            assert!(is_disc_name(name), "{name}");
        }
        for name in [
            "CD",
            "Disc",
            "CD 1000",
            "CD1 Extras",
            "CD A",
            "CD  1",
            "CD_-1",
            "Bonus CD1",
            "1",
            "Disco 1",
            "CDs 1",
            "CD 1.5",
            "CD１",
        ] {
            assert!(!is_disc_name(name), "{name}");
        }
    }

    #[test]
    fn a_folder_of_disc_folders_is_one_book_of_their_tracks_disc_after_disc() {
        let dir = TempDir::new();
        for name in [
            "book/CD10/1.flac",
            "book/CD2/2.flac",
            "book/CD2/1.flac",
            "book/CD2/rip.log",
            "book/CD1/1.flac",
            "book/CD1/notes/0.flac",
            "book/cover.jpg",
            "book/booklet.pdf",
            "book/.hidden/1.flac",
            "book/@eaDir/1.flac",
        ] {
            dir.write(name, name.as_bytes());
        }
        let book = dir.path().join("book");

        assert_eq!(names(&disc_folders(&book).unwrap()), ["CD1", "CD2", "CD10"]);
        assert!(holds_discs(&book));
        assert!(!holds_tracks(&book), "its tracks lie on its discs");
        let tracks: Vec<String> = folder_tracks(&book)
            .unwrap()
            .iter()
            .map(|track| {
                track
                    .strip_prefix(&book)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect();
        assert_eq!(
            tracks,
            ["CD1/1.flac", "CD2/1.flac", "CD2/2.flac", "CD10/1.flac"],
            "a disc's own subfolder and other files are no tracks"
        );
        assert_eq!(
            disc_folders(&book.join("CD1")).unwrap(),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn a_folder_with_tracks_of_its_own_or_another_subfolder_or_no_disc_tracks_has_no_discs() {
        let dir = TempDir::new();
        for name in [
            "own tracks/intro.mp3",
            "own tracks/CD1/1.mp3",
            "other folder/CD1/1.mp3",
            "other folder/Extras/1.mp3",
            "series/Book 1/1.mp3",
            "series/Book 2/1.mp3",
            "empty discs/CD1/notes.txt",
            "empty discs/CD2/cover.jpg",
            "pages/CD1/1.jpg",
        ] {
            dir.write(name, name.as_bytes());
        }

        for name in [
            "own tracks",
            "other folder",
            "series",
            "empty discs",
            "pages",
        ] {
            let folder = dir.path().join(name);
            assert_eq!(
                disc_folders(&folder).unwrap(),
                Vec::<PathBuf>::new(),
                "{name}"
            );
            assert!(!holds_discs(&folder), "{name}");
        }
        assert_eq!(
            names(&folder_tracks(&dir.path().join("own tracks")).unwrap()),
            ["intro.mp3"]
        );
        assert!(disc_folders(&dir.path().join("gone")).is_err());
        assert!(!holds_discs(&dir.path().join("gone")));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_beside_disc_folders_is_no_disc_and_no_obstacle() {
        let dir = TempDir::new();
        dir.write("book/CD1/1.flac", b"one");
        dir.write("elsewhere/CD2/2.flac", b"outside");
        dir.write("elsewhere/Extras/3.flac", b"outside");
        let book = dir.path().join("book");
        std::os::unix::fs::symlink(dir.path().join("elsewhere/CD2"), book.join("CD2")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("elsewhere/Extras"), book.join("Extras"))
            .unwrap();

        assert_eq!(names(&disc_folders(&book).unwrap()), ["CD1"]);
        assert_eq!(names(&folder_tracks(&book).unwrap()), ["1.flac"]);
    }

    #[test]
    fn a_book_of_discs_takes_its_own_cover_else_the_first_a_disc_holds() {
        let dir = TempDir::new();
        for name in [
            "own/cover.jpg",
            "own/CD1/1.flac",
            "own/CD1/cover.jpg",
            "from disc/CD1/1.flac",
            "from disc/CD2/2.flac",
            "from disc/CD2/folder.png",
            "from disc/CD10/cover.jpg",
        ] {
            dir.write(name, name.as_bytes());
        }

        let cover = |name: &str| folder_cover(&dir.path().join(name)).unwrap();

        assert_eq!(cover("own"), Some(dir.path().join("own/cover.jpg")));
        assert_eq!(
            cover("from disc"),
            Some(dir.path().join("from disc/CD2/folder.png"))
        );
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
