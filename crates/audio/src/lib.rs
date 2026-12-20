//! The audio code books and music share: what an audio file's tags state ([`tags`]), an MP4's
//! chapters ([`mp4_chapters`]), and the media type an audio file is served as. It imports nothing
//! of any module's.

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
}
