//! The audio code books and music share: what an audio file's tags state ([`tags`]), an MP4's
//! chapters ([`mp4_chapters`]), the media type an audio file is served as, which folder holds one
//! disc of an album or an audio book, and which image beside the tracks is their cover. It imports
//! nothing of any module's.

use std::path::Path;

pub mod mp4_chapters;
pub mod tags;
// `cfg(test)` is set only for this crate's own tests; books' tests reach these fixtures through the
// `test-support` feature their dev-dependency turns on.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

/// The media type an audio file is served as, by its extension in any case; `None` for any other
/// file.
pub fn media_type(path: &Path) -> Option<&'static str> {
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

/// Whether `name` is a disc folder's: `cd`, `disc` or `disk` in any case, a space, `_`, `-` or `.`
/// or nothing, then one to three digits — `CD1`, `Disc 2`, `disk_03` — and nothing more.
pub fn is_disc_name(name: &str) -> bool {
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

/// Whether `file_name` is a folder of tracks' cover image: `cover` or `folder`, in any case, as a
/// JPEG, PNG or WebP; never a hidden one such as macOS's `._` copies.
pub fn is_cover_image(file_name: &str) -> bool {
    if file_name.starts_with('.') {
        return false;
    }
    let path = Path::new(file_name);
    let is_image = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["jpg", "jpeg", "png", "webp"]
                .iter()
                .any(|image| extension.eq_ignore_ascii_case(image))
        });
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default();
    is_image && (stem.eq_ignore_ascii_case("cover") || stem.eq_ignore_ascii_case("folder"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_audio_file_has_a_standard_audio_media_type_in_any_case() {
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
            "._cover.jpg",
            "cover",
        ] {
            assert!(!is_cover_image(name), "{name}");
        }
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
}
