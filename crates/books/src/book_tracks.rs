//! The tracks of an audio book — a folder's, or an `.m4b` as its one track — numbered from 1, and
//! the chapters they mark: the one listing behind the track routes.

use std::{
    fs::File,
    io::{self, BufReader},
    path::{Path, PathBuf},
};

use tracing::warn;

use crate::{
    audio_tracks,
    book_errors::TrackError,
    book_models::BookFormat,
    data_models::books_model::{BookTracks, TrackChapter, TrackSummary},
};
use bookserver_audio::tags::{chapter_name, AudioTags, Chapter, Reading, MAX_CHAPTERS};

/// What a track is read for: its title, its length and its chapters.
const LISTED: Reading = Reading {
    tags: true,
    length: true,
    pictures: false,
    chapters: true,
};

/// The tracks of the audio book of `format` at `path`, in play order: a folder's
/// ([`audio_tracks::folder_tracks`]), or the `.m4b` alone.
pub fn tracks(format: &BookFormat, path: &Path) -> Result<Vec<PathBuf>, TrackError> {
    match format {
        BookFormat::Audio => Ok(vec![path.to_path_buf()]),
        BookFormat::AudioFolder => {
            audio_tracks::folder_tracks(path).map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => TrackError::BookMissing,
                _ => TrackError::Unreadable(error),
            })
        }
        BookFormat::Pdf
        | BookFormat::Epub
        | BookFormat::Cbz
        | BookFormat::ImageComic
        | BookFormat::None => Err(TrackError::NotAnAudioBook),
    }
}

/// Track `number` of the book, counted from 1.
pub fn track(format: &BookFormat, path: &Path, number: usize) -> Result<PathBuf, TrackError> {
    let mut tracks = tracks(format, path)?;
    match number.checked_sub(1) {
        Some(index) if index < tracks.len() => Ok(tracks.swap_remove(index)),
        _ => Err(TrackError::NoSuchTrack),
    }
}

/// The book's tracks, each with its length, and the chapters they mark: each track's own, else one
/// at its start named by its title; at most [`MAX_CHAPTERS`] in all.
pub fn listing(format: &BookFormat, path: &Path) -> Result<BookTracks, TrackError> {
    let mut listing = BookTracks {
        tracks: Vec::new(),
        chapters: Vec::new(),
    };
    for (number, track) in (1..).zip(tracks(format, path)?) {
        let tags = read(&track);
        let duration_ms = tags
            .as_ref()
            .and_then(|tags| tags.length)
            .and_then(|length| u64::try_from(length.as_millis()).ok());
        let room = MAX_CHAPTERS - listing.chapters.len();
        let chapters = chapters(&track, tags).into_iter().take(room);
        listing
            .chapters
            .extend(chapters.map(|chapter| TrackChapter {
                track: number,
                start_ms: chapter.start_ms,
                name: chapter.name,
            }));
        listing.tracks.push(TrackSummary {
            number,
            file_name: name_in_book(&track, path),
            duration_ms,
        });
    }
    Ok(listing)
}

/// What the track at `path` states; `None`, logged, when it can't be opened or read.
fn read(track: &Path) -> Option<AudioTags> {
    let read = match File::open(track) {
        Ok(file) => bookserver_audio::tags::read(BufReader::new(file), LISTED)
            .map_err(|error| error.to_string()),
        Err(error) => Err(error.to_string()),
    };
    read.inspect_err(|error| warn!("{track:?} can't be read for its book's tracks: {error}"))
        .ok()
}

/// The chapters a track marks, by their start in it: its own, else one at its start named by its
/// title — none when the title only repeats the file's name, as many rippers write it.
fn chapters(track: &Path, tags: Option<AudioTags>) -> Vec<Chapter> {
    let (title, own) = tags.map_or((None, Vec::new()), |tags| (tags.title, tags.chapters));
    if !own.is_empty() {
        return own;
    }
    let stem = track.file_stem().and_then(|stem| stem.to_str());
    let name = title
        .as_deref()
        .and_then(chapter_name)
        .filter(|name| stem != Some(name.as_str()));
    vec![Chapter { start_ms: 0, name }]
}

/// `track`'s path below the folder of the book `book`, with `/` between its parts: `CD1/01.flac`;
/// an `.m4b`'s file name.
fn name_in_book(track: &Path, book: &Path) -> String {
    let relative = match track.strip_prefix(book) {
        Ok(relative) if !relative.as_os_str().is_empty() => relative,
        _ => Path::new(track.file_name().unwrap_or_default()),
    };
    relative
        .iter()
        .map(|part| part.to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use lofty::tag::ItemKey;

    use super::*;
    use crate::test_support::BookFiles;
    use bookserver_audio::test_support::{Chaptered, Silence, Tagging};
    use bookserver_core::test_support::TempDir;

    /// Writes `silence` to `relative` in `dir`, its title tag `title`.
    fn write_titled(dir: &TempDir, relative: &str, silence: Silence, title: &str) {
        let tagging = Tagging {
            items: &[(ItemKey::TrackTitle, title)],
            ..Tagging::default()
        };
        dir.write_audio(relative, silence, &tagging);
    }

    fn chapter(track: usize, start_ms: u64, name: Option<&str>) -> TrackChapter {
        TrackChapter {
            track,
            start_ms,
            name: name.map(str::to_string),
        }
    }

    fn file_names(listing: &BookTracks) -> Vec<(usize, &str)> {
        listing
            .tracks
            .iter()
            .map(|track| (track.number, track.file_name.as_str()))
            .collect()
    }

    #[test]
    fn a_folders_tracks_come_in_play_order_each_a_chapter_named_by_its_title() {
        let dir = TempDir::new();
        write_titled(&dir, "Dune/Track 10.flac", Silence::Flac, "Track 10");
        write_titled(&dir, "Dune/Track 2.mp3", Silence::Mp3, "Arrakis");
        write_titled(&dir, "Dune/Track 1.flac", Silence::Flac, "  Opening ");
        dir.write("Dune/cover.jpg", b"not a track");
        dir.write("Dune/Dune.cue", b"not a track either");
        let book = dir.path().join("Dune");

        let listing = listing(&BookFormat::AudioFolder, &book).unwrap();

        assert_eq!(
            file_names(&listing),
            [
                (1, "Track 1.flac"),
                (2, "Track 2.mp3"),
                (3, "Track 10.flac")
            ]
        );
        let lengths: Vec<_> = listing
            .tracks
            .iter()
            .map(|track| track.duration_ms)
            .collect();
        assert_eq!((lengths[0], lengths[2]), (Some(1000), Some(1000)));
        // A lossy codec's length runs to its last whole frame, past the second of sound.
        assert!(lengths[1].is_some_and(|length| (1000..=1200).contains(&length)));
        assert_eq!(
            listing.chapters,
            [
                chapter(1, 0, Some("Opening")),
                chapter(2, 0, Some("Arrakis")),
                chapter(3, 0, None),
            ]
        );
    }

    #[test]
    fn a_book_of_discs_names_each_track_after_its_disc() {
        let dir = TempDir::new();
        dir.write("Dune/CD2/01.flac", Silence::Flac.bytes());
        dir.write("Dune/CD1/01.flac", Silence::Flac.bytes());
        dir.write("Dune/CD1/02.flac", Silence::Flac.bytes());

        let listing = listing(&BookFormat::AudioFolder, &dir.path().join("Dune")).unwrap();

        assert_eq!(
            file_names(&listing),
            [(1, "CD1/01.flac"), (2, "CD1/02.flac"), (3, "CD2/01.flac")]
        );
        assert_eq!(
            listing.chapters,
            [
                chapter(1, 0, None),
                chapter(2, 0, None),
                chapter(3, 0, None)
            ]
        );
    }

    #[test]
    fn a_track_that_marks_chapters_gives_them_from_its_own_start() {
        let dir = TempDir::new();
        let m4b = dir.write("Dune.m4b", Chaptered::M4b.bytes());
        dir.write("Dune/1.mp3", Chaptered::Mp3.bytes());
        write_titled(&dir, "Dune/2.flac", Silence::Flac, "Two");
        let marked: Vec<_> = Chaptered::chapters()
            .into_iter()
            .map(|marked| TrackChapter {
                track: 1,
                start_ms: marked.start_ms,
                name: marked.name,
            })
            .collect();

        let single = listing(&BookFormat::Audio, &m4b).unwrap();
        let folder = listing(&BookFormat::AudioFolder, &dir.path().join("Dune")).unwrap();

        assert_eq!(file_names(&single), [(1, "Dune.m4b")]);
        assert!(single.tracks[0]
            .duration_ms
            .is_some_and(|length| (3000..=3200).contains(&length)));
        assert_eq!(single.chapters, marked);
        assert_eq!(
            folder.chapters,
            marked
                .into_iter()
                .chain([chapter(2, 0, Some("Two"))])
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_track_that_cant_be_read_is_listed_without_a_length_or_a_name() {
        let dir = TempDir::new();
        dir.write("Dune/1.flac", b"plain text, no audio");
        write_titled(&dir, "Dune/2.flac", Silence::Flac, "Two");

        let listing = listing(&BookFormat::AudioFolder, &dir.path().join("Dune")).unwrap();

        let lengths: Vec<_> = listing
            .tracks
            .iter()
            .map(|track| track.duration_ms)
            .collect();
        assert_eq!(lengths, [None, Some(1000)]);
        assert_eq!(
            listing.chapters,
            [chapter(1, 0, None), chapter(2, 0, Some("Two"))]
        );
    }

    #[test]
    fn a_books_chapters_stop_at_the_cap_its_tracks_dont() {
        let dir = TempDir::new();
        let count = MAX_CHAPTERS + 1;
        for number in 1..=count {
            dir.write(&format!("Long/{number}.flac"), Silence::Flac.bytes());
        }

        let listing = listing(&BookFormat::AudioFolder, &dir.path().join("Long")).unwrap();

        assert_eq!(listing.tracks.len(), count);
        assert_eq!(listing.chapters.len(), MAX_CHAPTERS);
        assert_eq!(listing.chapters.last().unwrap().track, MAX_CHAPTERS);
    }

    #[test]
    fn a_track_is_counted_from_1_and_none_lies_past_the_last() {
        let dir = TempDir::new();
        for name in ["1.flac", "2.flac", "3.flac"] {
            dir.write(&format!("Dune/{name}"), Silence::Flac.bytes());
        }
        let book = dir.path().join("Dune");
        let m4b = dir.write("Dune.m4b", Silence::M4b.bytes());

        assert_eq!(
            track(&BookFormat::AudioFolder, &book, 1).unwrap(),
            book.join("1.flac")
        );
        assert_eq!(
            track(&BookFormat::AudioFolder, &book, 3).unwrap(),
            book.join("3.flac")
        );
        assert_eq!(track(&BookFormat::Audio, &m4b, 1).unwrap(), m4b);
        for (format, path, number) in [
            (BookFormat::AudioFolder, &book, 0),
            (BookFormat::AudioFolder, &book, 4),
            (BookFormat::AudioFolder, &book, usize::MAX),
            (BookFormat::Audio, &m4b, 2),
        ] {
            assert!(
                matches!(track(&format, path, number), Err(TrackError::NoSuchTrack)),
                "{number}"
            );
        }
    }

    #[test]
    fn only_an_audio_book_has_tracks_and_one_whose_folder_is_gone_is_missing() {
        let dir = TempDir::new();
        let epub = dir.write("Dune.epub", b"not audio");
        let gone = dir.path().join("Gone");

        for format in [
            BookFormat::Pdf,
            BookFormat::Epub,
            BookFormat::Cbz,
            BookFormat::ImageComic,
            BookFormat::None,
        ] {
            assert!(matches!(
                listing(&format, &epub),
                Err(TrackError::NotAnAudioBook)
            ));
            assert!(matches!(
                track(&format, &epub, 1),
                Err(TrackError::NotAnAudioBook)
            ));
        }
        assert!(matches!(
            listing(&BookFormat::AudioFolder, &gone),
            Err(TrackError::BookMissing)
        ));
        assert!(matches!(
            track(&BookFormat::AudioFolder, &gone, 1),
            Err(TrackError::BookMissing)
        ));
    }
}
