//! The subtitle files beside the videos: which video each belongs to, and what its name says of
//! its language. Only paths are read, never the disk.

use std::{
    collections::HashMap,
    ffi::OsStr,
    path::{Path, PathBuf},
};

use crate::{
    languages,
    scanner::names::has_extension,
    video_models::{Track, TrackKind, TrackSource},
};

/// The endings a subtitle file has, each with ffmpeg's name for what it holds.
const SUBTITLES: [(&str, &str); 7] = [
    ("srt", "subrip"),
    ("ass", "ass"),
    ("ssa", "ass"),
    ("vtt", "webvtt"),
    ("sup", "hdmv_pgs_subtitle"),
    // Text when it is alone, and the pictures an `.idx` lists when there is one.
    ("sub", "microdvd"),
    ("idx", "dvd_subtitle"),
];

const FOLDERS: [&str; 4] = ["subs", "sub", "subtitles", "untertitel"];

pub fn is_subtitle(path: &Path) -> bool {
    has_extension(path, &SUBTITLES.map(|(extension, _)| extension))
}

/// A subtitle file beside a video: the track it is, and every file it is made of.
#[derive(Debug, Clone, PartialEq)]
pub struct Subtitle {
    pub track: Track,
    pub files: Vec<PathBuf>,
}

/// The subtitle files `subtitles` by the video of `videos` each belongs to, in their order. One
/// that could belong to several videos belongs to none.
pub fn by_video(
    root: &Path,
    videos: &[PathBuf],
    subtitles: &[PathBuf],
) -> HashMap<PathBuf, Vec<Subtitle>> {
    let mut in_folder: HashMap<&Path, Vec<&Path>> = HashMap::new();
    for video in videos {
        let folder = video.parent().unwrap_or(root);
        in_folder.entry(folder).or_default().push(video);
    }
    let paired = Paired::of(subtitles);
    let mut found: HashMap<PathBuf, Vec<Subtitle>> = HashMap::new();
    for path in subtitles {
        let Some(files) = paired.files_of(path) else {
            continue;
        };
        if let Some((video, name)) = video_of(root, path, &in_folder) {
            let track = track(path, &name);
            let subtitle = Subtitle { track, files };
            found.entry(video.to_path_buf()).or_default().push(subtitle);
        }
    }
    found
}

/// The `.idx` and `.sub` files by their path without its ending: two of one name are one subtitle.
struct Paired<'a> {
    lists: HashMap<PathBuf, &'a Path>,
    pictures: HashMap<PathBuf, &'a Path>,
}

impl<'a> Paired<'a> {
    fn of(subtitles: &'a [PathBuf]) -> Self {
        let with = |extension: &str| {
            subtitles
                .iter()
                .filter(|path| has_extension(path, &[extension]))
                .map(|path| (path.with_extension(""), path.as_path()))
                .collect()
        };
        Paired {
            lists: with("idx"),
            pictures: with("sub"),
        }
    }

    /// The files the subtitle at `path` is made of; `None` when it is no subtitle of its own.
    fn files_of(&self, path: &Path) -> Option<Vec<PathBuf>> {
        let name = path.with_extension("");
        if has_extension(path, &["idx"]) {
            let pictures = self.pictures.get(&name)?;
            return Some(vec![path.to_path_buf(), pictures.to_path_buf()]);
        }
        if has_extension(path, &["sub"]) && self.lists.contains_key(&name) {
            return None;
        }
        Some(vec![path.to_path_buf()])
    }
}

/// The words a subtitle's name says of it.
enum Words {
    /// All that follows the video's name.
    All(String),
    /// Its whole name, of which only the end is sure to be about the subtitle.
    Last(String),
}

/// The video the subtitle at `path` belongs to: in its folder — or, for one in `Subs`, in the
/// folder above — the one whose name it starts with, or whose name its own folder in `Subs` has,
/// else the only one there.
fn video_of<'a>(
    root: &Path,
    path: &Path,
    in_folder: &HashMap<&Path, Vec<&'a Path>>,
) -> Option<(&'a Path, Words)> {
    let stem = text(path.file_stem());
    let own = path.parent()?;
    let is_subtitles = |folder: &Path| {
        folder != root && FOLDERS.contains(&text(folder.file_name()).to_lowercase().as_str())
    };
    if let Some(above) = own.parent().filter(|above| is_subtitles(above)) {
        let name = text(own.file_name());
        let videos = in_folder.get(above.parent()?)?;
        let video = videos
            .iter()
            .find(|video| text(video.file_stem()) == name)?;
        return Some((video, Words::Last(stem)));
    }
    let folder = match is_subtitles(own) {
        true => own.parent()?,
        false => own,
    };
    let videos = in_folder.get(folder)?;
    let named = videos
        .iter()
        .filter_map(|video| {
            let name = text(video.file_stem());
            let rest = stem.strip_prefix(&name)?;
            let ends = rest
                .chars()
                .next()
                .is_none_or(|next| !next.is_alphanumeric());
            ends.then(|| (name.len(), *video, rest.to_string()))
        })
        // "Heat 2.en.srt" starts with the names of both "Heat" and "Heat 2".
        .max_by_key(|(length, ..)| *length);
    if let Some((_, video, rest)) = named {
        return Some((video, Words::All(rest)));
    }
    match videos.as_slice() {
        // The directory itself holds films of any kind.
        [video] if folder != root => Some((video, Words::Last(stem))),
        _ => None,
    }
}

fn track(path: &Path, words: &Words) -> Track {
    let extension = text(path.extension()).to_lowercase();
    let codec = SUBTITLES
        .iter()
        .find(|(own, _)| *own == extension)
        .map_or(extension.as_str(), |(_, codec)| codec);
    let source = TrackSource::File(path.to_string_lossy().into_owned());
    let mut track = Track::new(TrackKind::Subtitle, source, codec.to_string());

    let (text, all) = match words {
        Words::All(text) => (text, true),
        Words::Last(text) => (text, false),
    };
    let words = text
        .split(|letter: char| !letter.is_alphanumeric())
        .filter(|word| !word.is_empty());
    let mut others = Vec::new();
    for word in words.rev() {
        if !says(&mut track, word) {
            if !all {
                break;
            }
            others.push(word);
        }
    }
    others.reverse();
    track.title = (!others.is_empty()).then(|| others.join(" "));
    track
}

/// Writes what `word` says of a subtitle into `track`; whether it says anything.
fn says(track: &mut Track, word: &str) -> bool {
    match word.to_lowercase().as_str() {
        "forced" | "foreign" => track.is_forced = true,
        "sdh" | "cc" => track.is_hearing_impaired = true,
        "default" => track.is_default = true,
        word => match languages::known(word) {
            Some(language) if track.language.is_none() => {
                track.language = Some(language.to_string());
            }
            // Read from the end, "en.hi" gives Hindi first: behind a language it means "hearing
            // impaired".
            Some(language) if track.language.as_deref() == Some("hi") => {
                track.language = Some(language.to_string());
                track.is_hearing_impaired = true;
            }
            _ => return false,
        },
    }
    true
}

fn text(name: Option<&OsStr>) -> String {
    name.unwrap_or_default().to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "/films";

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names
            .iter()
            .map(|name| Path::new(ROOT).join(name))
            .collect()
    }

    /// The video of `videos` the subtitle at `subtitle` belongs to, and its track.
    fn found(videos: &[&str], subtitle: &str) -> Option<(String, Track)> {
        let found = by_video(Path::new(ROOT), &paths(videos), &paths(&[subtitle]));
        let (video, mut subtitles) = found.into_iter().next()?;
        let video = video.strip_prefix(ROOT).unwrap().to_string_lossy();
        Some((video.into_owned(), subtitles.remove(0).track))
    }

    /// Language, title, forced and hearing-impaired of the subtitle `name` beside `Heat.mkv`.
    fn said(name: &str) -> (Option<String>, Option<String>, bool, bool) {
        let (_, track) = found(&["Heat/Heat.mkv"], &format!("Heat/{name}")).unwrap();
        (
            track.language,
            track.title,
            track.is_forced,
            track.is_hearing_impaired,
        )
    }

    #[test]
    fn a_subtitles_name_says_its_language_and_what_it_is_for() {
        let text = |text: &str| Some(text.to_string());
        for (name, expected) in [
            ("Heat.srt", (None, None, false, false)),
            ("Heat.en.srt", (text("en"), None, false, false)),
            ("Heat.ger.forced.srt", (text("de"), None, true, false)),
            ("Heat.forced.de.srt", (text("de"), None, true, false)),
            ("Heat - English [SDH].srt", (text("en"), None, false, true)),
            ("Heat.en.hi.srt", (text("en"), None, false, true)),
            ("Heat.hi.srt", (text("hi"), None, false, false)),
            (
                "Heat.en.Commentary.srt",
                (text("en"), text("Commentary"), false, false),
            ),
            ("Heat.klingon.srt", (None, text("klingon"), false, false)),
            // The only video there, so the name needn't be the video's.
            ("ht-95-eng.srt", (text("en"), None, false, false)),
            ("the.italian.cut.srt", (None, None, false, false)),
        ] {
            assert_eq!(said(name), expected, "{name}");
        }
        let (_, track) = found(&["Heat/Heat.mkv"], "Heat/Heat.default.en.srt").unwrap();
        assert!(track.is_default);
    }

    #[test]
    fn a_subtitle_belongs_to_the_video_its_name_or_folder_names() {
        let two = ["Lost/S1/Lost S01E01.mkv", "Lost/S1/Lost S01E02.mkv"];
        let video = |videos: &[&str], subtitle| found(videos, subtitle).map(|(video, _)| video);
        let second = Some(two[1].to_string());

        assert_eq!(video(&two, "Lost/S1/Lost S01E02.en.srt"), second);
        assert_eq!(video(&two, "Lost/S1/Subs/Lost S01E02.en.srt"), second);
        assert_eq!(
            video(&two, "Lost/S1/Subs/Lost S01E02/2_English.srt"),
            second
        );
        for of_none in [
            "Lost/S1/english.srt",
            "Lost/S1/Lost S01E021.srt",
            "Lost/S1/Subs/Lost S01E03/2_English.srt",
            "Lost/Lost S01E02.srt",
        ] {
            assert_eq!(video(&two, of_none), None, "{of_none}");
        }

        let alike = ["Heat/Heat.mkv", "Heat/Heat 2.mkv"];
        assert_eq!(
            video(&alike, "Heat/Heat 2.en.srt").as_deref(),
            Some(alike[1])
        );
        assert_eq!(video(&alike, "Heat/Heat.en.srt").as_deref(), Some(alike[0]));
        assert_eq!(
            video(&["Heat.mkv"], "joker.srt"),
            None,
            "in the directory itself"
        );
        assert_eq!(
            video(&["Heat.mkv"], "Heat.srt").as_deref(),
            Some("Heat.mkv")
        );
    }

    #[test]
    fn a_subtitle_in_a_subs_folder_says_its_language_at_the_end_of_its_name() {
        let (_, track) = found(&["Heat/Heat.mkv"], "Heat/Subs/2_English.srt").unwrap();

        assert_eq!(track.language.as_deref(), Some("en"));
        assert_eq!(track.title, None);
    }

    #[test]
    fn an_idx_and_its_sub_are_one_subtitle_and_an_idx_alone_is_none() {
        let videos = paths(&["Heat/Heat.mkv"]);
        let of = |subtitles: &[&str]| {
            by_video(Path::new(ROOT), &videos, &paths(subtitles))
                .remove(&videos[0])
                .unwrap_or_default()
        };

        let pair = of(&["Heat/Heat.de.idx", "Heat/Heat.de.sub"]);
        assert_eq!(pair.len(), 1);
        assert_eq!(pair[0].track.codec, "dvd_subtitle");
        assert_eq!(
            pair[0].files,
            paths(&["Heat/Heat.de.idx", "Heat/Heat.de.sub"])
        );
        assert_eq!(of(&["Heat/Heat.de.sub"])[0].track.codec, "microdvd");
        assert!(of(&["Heat/Heat.de.idx"]).is_empty());
    }

    #[test]
    fn every_ending_has_its_codec() {
        for (ending, codec) in [
            ("srt", "subrip"),
            ("SSA", "ass"),
            ("sup", "hdmv_pgs_subtitle"),
        ] {
            let (_, track) = found(&["Heat/Heat.mkv"], &format!("Heat/Heat.{ending}")).unwrap();
            assert_eq!(track.codec, codec);
            assert!(is_subtitle(Path::new(&format!("a.{ending}"))));
        }
        assert!(!is_subtitle(Path::new("a.txt")));
    }
}
