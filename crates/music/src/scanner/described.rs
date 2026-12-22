//! What a track's file and its place tell the scan, cleaned for storing: a track's title, numbers,
//! genres and length, its artists, and the album it belongs to.

use std::path::Path;

use crate::metadata::ReleaseId;
use bookserver_audio::{is_disc_name, tags::AudioTags};
use bookserver_core::{data_models::scan_model::relative_path, scanner::scan::match_key};

/// The most characters a text from a tag keeps.
// Tags are untrusted: a crafted file could carry a title of megabytes.
pub const MAX_TEXT_CHARS: usize = 500;

/// The most artists one track names.
// Every artist is a row of its own; a crafted file could name millions.
pub const MAX_ARTISTS: usize = 50;

/// Between the parts of an album's `match_key`. Tag texts lose their control characters, so it
/// never stands inside one.
const KEY_SEPARATOR: char = '\u{1f}';

/// A track as the scan stores it.
#[derive(Debug, Clone, PartialEq)]
pub struct Described {
    pub title: String,
    pub disc_number: Option<i64>,
    pub track_number: Option<i64>,
    /// Joined by ", ".
    pub genres: Option<String>,
    pub duration_ms: Option<i64>,
    pub year: Option<i64>,
    /// Its release's MusicBrainz id, when its tags name one in the form MusicBrainz uses.
    pub release_id: Option<ReleaseId>,
    /// Each once, in the tags' order.
    pub artists: Vec<String>,
    pub album: AlbumNamed,
}

/// The album a track names: found among its directory's albums by `match_key`.
#[derive(Debug, Clone, PartialEq)]
pub struct AlbumNamed {
    pub title: String,
    /// Its album artists joined by ", ".
    pub album_artist: Option<String>,
    pub match_key: String,
}

/// The track at `path` in the directory at `root`, as `tags` describe it — `None` for a file
/// lofty can't parse, which is then described by its name and folder alone.
pub fn describe(root: &Path, path: &Path, tags: Option<&AudioTags>) -> Described {
    let empty = AudioTags::default();
    let tags = tags.unwrap_or(&empty);
    let title = tags
        .title
        .as_deref()
        .and_then(text)
        .or_else(|| text(&path.file_stem()?.to_string_lossy()))
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let folder = album_folder(root, path);
    let album_title = tags
        .album
        .as_deref()
        .and_then(text)
        .or_else(|| text(&folder.file_name()?.to_string_lossy()))
        .unwrap_or_else(|| title.clone());
    let album_artist = joined(&tags.album_artists);
    let album_key = match &album_artist {
        Some(artist) => key(&["artist", &match_key(artist), &match_key(&album_title)]),
        None => key(&[
            "folder",
            &relative_path(root, folder),
            &match_key(&album_title),
        ]),
    };
    Described {
        title,
        disc_number: tags.disc.map(i64::from),
        track_number: tags.track.map(i64::from),
        genres: joined(&tags.genres),
        duration_ms: tags
            .length
            .and_then(|length| i64::try_from(length.as_millis()).ok()),
        year: tags.year.map(i64::from),
        release_id: tags.release_id.as_deref().and_then(ReleaseId::parse),
        artists: names(&tags.track_artists),
        album: AlbumNamed {
            title: album_title,
            album_artist,
            match_key: album_key,
        },
    }
}

/// The folder whose tracks make one album when no album artist ties them: the track's own, or
/// the one above it when that is a disc folder (`CD1`, `Disc 2`) inside `root`.
pub fn album_folder<'a>(root: &'a Path, path: &'a Path) -> &'a Path {
    let folder = path.parent().unwrap_or(root);
    let is_disc = folder != root
        && folder
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(is_disc_name);
    match folder.parent() {
        Some(above) if is_disc => above,
        _ => folder,
    }
}

/// `parts` as one key.
fn key(parts: &[&str]) -> String {
    parts.join(&KEY_SEPARATOR.to_string())
}

/// `raw` as a tag's text is stored: each control character a space, trimmed, cut to
/// [`MAX_TEXT_CHARS`]; `None` when nothing is left.
pub fn text(raw: &str) -> Option<String> {
    let spaced: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let cut: String = spaced.trim().chars().take(MAX_TEXT_CHARS).collect();
    let cut = cut.trim_end();
    (!cut.is_empty()).then(|| cut.to_string())
}

/// `raw`'s names as [`text`] stores them, each once by its [`match_key`], at most
/// [`MAX_ARTISTS`].
fn names(raw: &[String]) -> Vec<String> {
    let mut keys = Vec::new();
    let mut names = Vec::new();
    for name in raw.iter().filter_map(|name| text(name)) {
        let key = match_key(&name);
        if !keys.contains(&key) {
            keys.push(key);
            names.push(name);
        }
        if names.len() == MAX_ARTISTS {
            break;
        }
    }
    names
}

/// `raw`'s [`names`] joined by ", " into one text.
fn joined(raw: &[String]) -> Option<String> {
    text(&names(raw).join(", "))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn a_tagged_track_keeps_its_tags_cleaned() {
        let tags = AudioTags {
            title: Some("  Hunter \n".to_string()),
            album: Some("Homogenic".to_string()),
            album_artists: strings(&["Björk"]),
            track_artists: strings(&["Björk", "BJÖRK", "Mark Bell", " "]),
            disc: Some(1),
            track: Some(3),
            year: Some(1997),
            genres: strings(&["Electronic", "electronic", "Trip hop"]),
            length: Some(Duration::from_millis(255_123)),
            release_id: Some("C2B6E1A4-1B4F-4C1E-9D4B-7B2C1E0F3A5D".to_string()),
            ..AudioTags::default()
        };

        let described = describe(
            Path::new("/music"),
            Path::new("/music/Björk/Homogenic/03.flac"),
            Some(&tags),
        );

        assert_eq!(
            described,
            Described {
                title: "Hunter".to_string(),
                disc_number: Some(1),
                track_number: Some(3),
                genres: Some("Electronic, Trip hop".to_string()),
                duration_ms: Some(255_123),
                year: Some(1997),
                release_id: ReleaseId::parse("c2b6e1a4-1b4f-4c1e-9d4b-7b2c1e0f3a5d"),
                artists: strings(&["Björk", "Mark Bell"]),
                album: AlbumNamed {
                    title: "Homogenic".to_string(),
                    album_artist: Some("Björk".to_string()),
                    match_key: "artist\u{1f}björk\u{1f}homogenic".to_string(),
                },
            }
        );
    }

    #[test]
    fn an_untagged_track_is_named_by_its_file_and_its_album_by_its_folder() {
        let described = describe(
            Path::new("/music"),
            Path::new("/music/Mixes/Summer/01 Opening.mp3"),
            None,
        );

        assert_eq!(described.title, "01 Opening");
        assert!(described.artists.is_empty());
        assert_eq!(
            described.album,
            AlbumNamed {
                title: "Summer".to_string(),
                album_artist: None,
                match_key: "folder\u{1f}Mixes/Summer\u{1f}summer".to_string(),
            }
        );
    }

    #[test]
    fn a_disc_folder_counts_as_the_folder_above_it_but_never_as_the_directory_above_it() {
        let root = Path::new("/music");
        let first = describe(root, Path::new("/music/Live/CD1/01.mp3"), None);
        let second = describe(root, Path::new("/music/Live/Disc 2/01.mp3"), None);
        let in_root = describe(root, Path::new("/music/CD1/01.mp3"), None);
        let root_itself = describe(
            Path::new("/music/CD1"),
            Path::new("/music/CD1/01.mp3"),
            None,
        );

        assert_eq!(first.album.title, "Live");
        assert_eq!(first.album, second.album);
        assert_eq!(in_root.album.match_key, "folder\u{1f}\u{1f}music");
        assert_eq!(root_itself.album.title, "CD1");
    }

    #[test]
    fn a_release_id_not_in_musicbrainzs_form_is_dropped() {
        let tags = AudioTags {
            release_id: Some("not an id".to_string()),
            ..AudioTags::default()
        };

        let described = describe(Path::new("/m"), Path::new("/m/a/1.mp3"), Some(&tags));

        assert_eq!(described.release_id, None);
    }

    #[test]
    fn several_album_artists_are_one_joined_by_commas() {
        let tags = AudioTags {
            album: Some("Together".to_string()),
            album_artists: strings(&["Simon", "Garfunkel", "simon"]),
            ..AudioTags::default()
        };

        let described = describe(Path::new("/m"), Path::new("/m/a/1.mp3"), Some(&tags));

        assert_eq!(
            described.album.album_artist.as_deref(),
            Some("Simon, Garfunkel")
        );
        assert_eq!(
            described.album.match_key,
            "artist\u{1f}simon, garfunkel\u{1f}together"
        );
    }

    #[test]
    fn a_text_loses_its_control_characters_and_is_cut_and_a_blank_one_is_none() {
        assert_eq!(text("a\u{0}b\u{1f}c\td"), Some("a b c d".to_string()));
        assert_eq!(text(" \n\t "), None);
        assert_eq!(text(""), None);
        let long = "é".repeat(600);
        let cut = text(&long).unwrap();
        assert_eq!(cut.chars().count(), MAX_TEXT_CHARS);
        assert_eq!(
            text(&format!("{} x", "a".repeat(499))),
            Some("a".repeat(499))
        );
    }

    #[test]
    fn a_track_names_at_most_fifty_artists() {
        let many: Vec<String> = (0..80).map(|n| format!("Artist {n}")).collect();
        let tags = AudioTags {
            track_artists: many.clone(),
            ..AudioTags::default()
        };

        let described = describe(Path::new("/m"), Path::new("/m/1.mp3"), Some(&tags));

        assert_eq!(described.artists, many[..MAX_ARTISTS]);
    }

    #[test]
    fn a_tag_left_blank_falls_back_as_a_missing_one() {
        let tags = AudioTags {
            title: Some("  ".to_string()),
            album: Some("\u{0}".to_string()),
            album_artists: strings(&[" "]),
            ..AudioTags::default()
        };

        let described = describe(
            Path::new("/m"),
            Path::new("/m/Album/Song.flac"),
            Some(&tags),
        );

        assert_eq!(
            (described.title.as_str(), described.album.title.as_str()),
            ("Song", "Album")
        );
        assert_eq!(described.album.album_artist, None);
    }
}
