//! What an audio file's tags state, how long it plays and the chapters it marks, read with `lofty`
//! — an MP4's chapters with [`mp4_chapters`], which `lofty` doesn't read: the one place the server
//! parses an audio file.

use std::{
    error::Error,
    io::{Read, Seek},
    time::Duration,
};

use lofty::{
    aac::AacFile,
    config::ParseOptions,
    error::{FileParseError, UnknownFormatError},
    file::{AudioFile, FileType, TaggedFile, TaggedFileExt},
    flac::FlacFile,
    id3::v2::{Frame, Id3v2Tag},
    iff::{aiff::AiffFile, wav::WavFile},
    mp4::{AtomData, AtomIdent, Ilst, Mp4File},
    mpeg::MpegFile,
    ogg::{tag::VorbisComments, OpusFile, SpeexFile, VorbisFile},
    picture::{Picture, PictureType},
    probe::Probe,
    tag::{Accessor, ItemKey, Tag},
};

use thiserror::Error;
use tracing::warn;

use super::mp4_chapters;

/// `lofty` can't parse an audio file: the format, and what went wrong in it.
#[derive(Error, Debug)]
#[error("lofty can't read it: {0}")]
pub struct AudioError(String);

/// The most chapters one file's are read.
// A long audio book marks a few hundred; a crafted file could mark millions.
pub const MAX_CHAPTERS: usize = 2_000;

/// The most characters a chapter's name keeps.
pub const MAX_CHAPTER_NAME_CHARS: usize = 500;

/// The name of a Vorbis comment or an ID3v2 `TXXX` frame that holds a narrator, in any case.
const NARRATOR: &str = "NARRATOR";

/// MP4's narrator atom, `©nrt`.
const MP4_NARRATOR: AtomIdent<'static> = AtomIdent::Fourcc(*b"\xa9nrt");

/// What of an audio file is read: its tags, its length, the pictures its tags hold, and its
/// chapters — an MP3's only with its tags, which hold them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub tags: bool,
    pub length: bool,
    pub pictures: bool,
    pub chapters: bool,
}

/// A chapter a file marks: where it starts, from the file's start, and its name, if it has one.
#[derive(Debug, Clone, PartialEq)]
pub struct Chapter {
    pub start_ms: u64,
    pub name: Option<String>,
}

/// What an audio file's tags state, each as written, and how long it plays; empty or `None` for
/// what they don't state and what wasn't read.
#[derive(Debug, Default, PartialEq)]
pub struct AudioTags {
    pub album: Option<String>,
    pub title: Option<String>,
    /// Its album artists, else its artists.
    pub artists: Vec<String>,
    pub album_artists: Vec<String>,
    /// Its list of artists, as MusicBrainz Picard writes one, else its artists.
    pub track_artists: Vec<String>,
    /// Its disc's number, and its own number on that disc.
    pub disc: Option<u32>,
    pub track: Option<u32>,
    pub year: Option<u16>,
    pub genres: Vec<String>,
    pub comment: Option<String>,
    pub narrators: Vec<String>,
    /// Its release's MusicBrainz id, as Picard writes it (`MUSICBRAINZ_ALBUMID`); unchecked.
    pub release_id: Option<String>,
    /// Its front cover, else its first picture.
    pub picture: Option<Vec<u8>>,
    pub length: Option<Duration>,
    /// By their start.
    pub chapters: Vec<Chapter>,
}

/// What the audio file `reader` holds states, as `reading` asks: its format told by what it
/// holds, whatever its file is called.
pub fn read<R: Read + Seek>(reader: R, reading: Reading) -> Result<AudioTags, AudioError> {
    let options = ParseOptions::new()
        .read_tags(reading.tags)
        .read_properties(reading.length)
        .read_cover_art(reading.pictures);
    let probe = Probe::new(reader)
        .options(options)
        .guess_file_type()
        .map_err(|error| unparsable(error.into()))?;
    let Some(file_type) = probe.file_type() else {
        return Err(unparsable(UnknownFormatError.into()));
    };
    let mut reader = probe.into_inner();
    let reader = &mut reader;
    let (file, own) = match file_type {
        FileType::Flac => concrete(reader, options, |file: &FlacFile| {
            vorbis_own(file.vorbis_comments())
        }),
        FileType::Opus => concrete(reader, options, |file: &OpusFile| {
            vorbis_own(Some(file.vorbis_comments()))
        }),
        FileType::Vorbis => concrete(reader, options, |file: &VorbisFile| {
            vorbis_own(Some(file.vorbis_comments()))
        }),
        FileType::Speex => concrete(reader, options, |file: &SpeexFile| {
            vorbis_own(Some(file.vorbis_comments()))
        }),
        FileType::Mpeg => concrete(reader, options, |file: &MpegFile| id3v2_own(file.id3v2())),
        FileType::Aac => concrete(reader, options, |file: &AacFile| id3v2_own(file.id3v2())),
        FileType::Wav => concrete(reader, options, |file: &WavFile| id3v2_own(file.id3v2())),
        FileType::Aiff => concrete(reader, options, |file: &AiffFile| id3v2_own(file.id3v2())),
        FileType::Mp4 => concrete(reader, options, |file: &Mp4File| Own {
            narrators: mp4_narrators(file.ilst()),
            chapters: Vec::new(),
        }),
        other => Probe::with_file_type(&mut *reader, other)
            .options(options)
            .read()
            .map(|file| (file, Own::default())),
    }
    .map_err(unparsable)?;
    let chapters = match file_type {
        _ if !reading.chapters => Vec::new(),
        FileType::Mp4 => mp4_chapters_of(reader),
        _ => own.chapters,
    };
    let tag = file.primary_tag().or_else(|| file.first_tag());
    let album_artists = all(tag, ItemKey::AlbumArtist);
    let artists = if album_artists.is_empty() {
        all(tag, ItemKey::TrackArtist)
    } else {
        album_artists.clone()
    };
    let mut track_artists = all(tag, ItemKey::TrackArtists);
    if track_artists.is_empty() {
        track_artists = all(tag, ItemKey::TrackArtist);
    }
    Ok(AudioTags {
        album: first(tag, ItemKey::AlbumTitle),
        title: first(tag, ItemKey::TrackTitle),
        artists,
        album_artists,
        track_artists,
        disc: number(tag, ItemKey::DiscNumber),
        track: number(tag, ItemKey::TrackNumber),
        year: year(tag),
        genres: all(tag, ItemKey::Genre),
        comment: first(tag, ItemKey::Comment),
        narrators: own.narrators,
        release_id: first(tag, ItemKey::MusicBrainzReleaseId),
        picture: tag.and_then(|tag| cover(tag.pictures())),
        // lofty answers a length of zero for a file whose length it can't tell.
        length: Some(file.properties().duration()).filter(|length| !length.is_zero()),
        chapters,
    })
}

/// What a format's own tag states that its generic one drops: `lofty` has no `ItemKey` for a
/// narrator, and keeps an ID3v2 `CHAP` frame in the ID3v2 tag alone.
#[derive(Default)]
struct Own {
    narrators: Vec<String>,
    chapters: Vec<Chapter>,
}

/// The file `reader` holds read as an `F`, and what `own` finds in its own tags.
fn concrete<F: AudioFile, R: Read + Seek>(
    reader: &mut R,
    options: ParseOptions,
    own: impl FnOnce(&F) -> Own,
) -> Result<(TaggedFile, Own), FileParseError> {
    let file = F::read_from(reader, options)?;
    let own = own(&file);
    Ok((file.into(), own))
}

/// `name` as a chapter's name: trimmed, cut to [`MAX_CHAPTER_NAME_CHARS`]; none when blank.
pub fn chapter_name(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()).then(|| name.chars().take(MAX_CHAPTER_NAME_CHARS).collect())
}

/// The MP4 file `reader` holds's chapters, none — with a log line — when they can't be read: the
/// rest of what it states still holds.
fn mp4_chapters_of<R: Read + Seek>(reader: &mut R) -> Vec<Chapter> {
    mp4_chapters::read(reader).unwrap_or_else(|error| {
        warn!("an MP4's chapters can't be read: {error}");
        Vec::new()
    })
}

fn first(tag: Option<&Tag>, key: ItemKey) -> Option<String> {
    tag.and_then(|tag| tag.get_string(key)).map(str::to_owned)
}

fn all(tag: Option<&Tag>, key: ItemKey) -> Vec<String> {
    tag.map(|tag| tag.get_strings(key).map(str::to_owned).collect())
        .unwrap_or_default()
}

/// The number `key` holds, a total after a `/` left out; none for 0 or what isn't a number.
fn number(tag: Option<&Tag>, key: ItemKey) -> Option<u32> {
    // lofty splits "3/12" off an ID3v2 frame, but leaves a Vorbis comment as written.
    let text = tag?.get_string(key)?.split('/').next()?.trim();
    text.parse().ok().filter(|number| *number > 0)
}

/// The year of its recording date, else of its year tag; none for 0 or what isn't a date.
fn year(tag: Option<&Tag>) -> Option<u16> {
    tag?.date().map(|date| date.year).filter(|year| *year > 0)
}

/// The front cover among `pictures`, else the first of them.
fn cover(pictures: &[Picture]) -> Option<Vec<u8>> {
    pictures
        .iter()
        .find(|picture| picture.pic_type() == PictureType::CoverFront)
        .or_else(|| pictures.first())
        .map(|picture| picture.data().to_vec())
}

fn vorbis_own(comments: Option<&VorbisComments>) -> Own {
    Own {
        narrators: comments
            .map(|comments| comments.get_all(NARRATOR).map(str::to_owned).collect())
            .unwrap_or_default(),
        chapters: Vec::new(),
    }
}

fn id3v2_own(tag: Option<&Id3v2Tag>) -> Own {
    Own {
        narrators: id3v2_narrators(tag),
        chapters: id3v2_chapters(tag),
    }
}

/// The chapters an ID3v2 tag's `CHAP` frames mark, by their start, each named by its `TIT2`.
fn id3v2_chapters(tag: Option<&Id3v2Tag>) -> Vec<Chapter> {
    let mut chapters: Vec<Chapter> = tag
        .into_iter()
        .flatten()
        .filter_map(|frame| match frame {
            Frame::Chapter(chapter) => Some(Chapter {
                start_ms: u64::from(chapter.times.start),
                name: chapter.children.iter().find_map(|child| match child {
                    Frame::Text(text) if child.id_str() == "TIT2" => chapter_name(&text.value),
                    _ => None,
                }),
            }),
            _ => None,
        })
        .collect();
    chapters.sort_by_key(|chapter| chapter.start_ms);
    chapters.truncate(MAX_CHAPTERS);
    chapters
}

fn id3v2_narrators(tag: Option<&Id3v2Tag>) -> Vec<String> {
    tag.into_iter()
        .flatten()
        .filter_map(|frame| match frame {
            Frame::UserText(text) if text.description.eq_ignore_ascii_case(NARRATOR) => {
                Some(text.content.as_ref())
            }
            _ => None,
        })
        // ID3v2.4 separates the values of one frame with a NUL.
        .flat_map(|content| content.split('\0'))
        .map(str::to_owned)
        .collect()
}

fn mp4_narrators(ilst: Option<&Ilst>) -> Vec<String> {
    ilst.and_then(|ilst| ilst.get(&MP4_NARRATOR))
        .into_iter()
        .flat_map(|atom| atom.data())
        .filter_map(|data| match data {
            AtomData::UTF8(text) | AtomData::UTF16(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// `error` with what caused it: its own text names only the format.
fn unparsable(error: FileParseError) -> AudioError {
    let cause = error
        .source()
        .map(|cause| format!(": {cause}"))
        .unwrap_or_default();
    AudioError(format!("{error}{cause}"))
}

#[cfg(test)]
mod tests {
    use std::{
        fs::File,
        io::{BufReader, Cursor},
        path::Path,
    };

    use image::ImageFormat;
    use lofty::{
        id3::v2::{ChapterFrame, ExtendedTextFrame, FrameId, FrameList, TextInformationFrame},
        mp4::Atom,
        tag::TagType,
        TextEncoding,
    };

    use super::*;
    use crate::test_support::{write_audio, Chaptered, Silence, Tagging};
    use bookserver_core::test_support::{encoded_image, TempDir};

    const EVERYTHING: Reading = Reading {
        tags: true,
        length: true,
        pictures: true,
        chapters: true,
    };

    fn read_at(path: &Path, reading: Reading) -> Result<AudioTags, AudioError> {
        read(BufReader::new(File::open(path).unwrap()), reading)
    }

    fn png(width: u32) -> Vec<u8> {
        encoded_image(ImageFormat::Png, width, 3)
    }

    fn named(chapters: &[(u64, Option<&str>)]) -> Vec<Chapter> {
        chapters
            .iter()
            .map(|(start_ms, name)| Chapter {
                start_ms: *start_ms,
                name: name.map(str::to_string),
            })
            .collect()
    }

    fn text_frame(id: &str, text: &str) -> Frame<'static> {
        let id = FrameId::new(id.to_string()).unwrap();
        Frame::Text(TextInformationFrame::new(
            id,
            TextEncoding::UTF8,
            text.to_string(),
        ))
    }

    /// A `CHAP` frame of element `id`, a second long from `start` ms, holding `texts` frames.
    fn chapter_frame(id: &str, start: u32, texts: &[(&str, &str)]) -> Frame<'static> {
        let mut children = FrameList::new();
        for (frame, text) in texts {
            children.insert(text_frame(frame, text));
        }
        // An offset of all ones says the times alone place the chapter.
        let offsets = u32::MAX..u32::MAX;
        Frame::Chapter(ChapterFrame::new(
            id.to_string(),
            start..start + 1000,
            offsets,
            children,
        ))
    }

    #[test]
    fn a_flac_states_its_tags_narrators_front_cover_and_length() {
        let dir = TempDir::new();
        let front = png(2);
        let back = png(4);
        let flac = write_audio(
            dir.path(),
            "Dune 01.flac",
            Silence::Flac,
            &Tagging {
                items: &[
                    (ItemKey::AlbumTitle, "Dune"),
                    (ItemKey::TrackTitle, "Part One"),
                    (ItemKey::AlbumArtist, "Frank Herbert"),
                    (ItemKey::TrackArtist, "Not the author"),
                    (ItemKey::Comment, "Spice."),
                ],
                pictures: &[
                    (PictureType::CoverBack, &back),
                    (PictureType::CoverFront, &front),
                ],
                narrators: &["Scott Brick", "Simon Vance"],
            },
        );

        assert_eq!(
            read_at(&flac, EVERYTHING).unwrap(),
            AudioTags {
                album: Some("Dune".to_string()),
                title: Some("Part One".to_string()),
                artists: vec!["Frank Herbert".to_string()],
                album_artists: vec!["Frank Herbert".to_string()],
                track_artists: vec!["Not the author".to_string()],
                disc: None,
                track: None,
                year: None,
                genres: Vec::new(),
                comment: Some("Spice.".to_string()),
                narrators: vec!["Scott Brick".to_string(), "Simon Vance".to_string()],
                release_id: None,
                picture: Some(front),
                length: Some(Duration::from_secs(1)),
                chapters: Vec::new(),
            }
        );
    }

    #[test]
    fn without_an_album_artist_every_artist_counts_and_without_a_front_cover_the_first_picture() {
        let dir = TempDir::new();
        let first = png(2);
        let flac = write_audio(
            dir.path(),
            "Kizumonogatari.flac",
            Silence::Flac,
            &Tagging {
                items: &[
                    (ItemKey::TrackArtist, "NISIOISIN"),
                    (ItemKey::TrackArtist, "VOFAN"),
                ],
                pictures: &[(PictureType::Other, &first), (PictureType::Artist, &png(4))],
                narrators: &[],
            },
        );

        let tags = read_at(&flac, EVERYTHING).unwrap();

        assert_eq!(tags.artists, ["NISIOISIN", "VOFAN"]);
        assert_eq!(tags.picture, Some(first));
        assert_eq!((tags.album, tags.narrators), (None, Vec::<String>::new()));
    }

    #[test]
    fn an_mp3_states_its_narrator_in_a_txxx_frame_and_its_cover_in_an_apic_frame() {
        let dir = TempDir::new();
        let front = png(2);
        let mp3 = write_audio(
            dir.path(),
            "Track 1.mp3",
            Silence::Mp3,
            &Tagging {
                items: &[
                    (ItemKey::AlbumTitle, "Hyperion"),
                    (ItemKey::AlbumArtist, "Dan Simmons"),
                ],
                pictures: &[(PictureType::CoverFront, &front)],
                narrators: &["Marc Vietor", "Allyson Johnson"],
            },
        );

        let tags = read_at(&mp3, EVERYTHING).unwrap();

        assert_eq!(tags.album.as_deref(), Some("Hyperion"));
        assert_eq!(tags.artists, ["Dan Simmons"]);
        assert_eq!(tags.narrators, ["Marc Vietor", "Allyson Johnson"]);
        assert_eq!(tags.picture, Some(front));
        let length = tags.length.expect("a length").as_millis();
        // A lossy codec's length runs to its last whole frame, past the second of sound.
        assert!((1000..=1200).contains(&length), "{length} ms");
    }

    #[test]
    fn an_m4b_states_its_narrator_in_its_nrt_atom_and_its_cover_in_covr() {
        let dir = TempDir::new();
        let front = png(2);
        let m4b = write_audio(
            dir.path(),
            "The Hobbit.m4b",
            Silence::M4b,
            &Tagging {
                items: &[
                    (ItemKey::AlbumTitle, "The Hobbit"),
                    (ItemKey::TrackArtist, "J. R. R. Tolkien"),
                    (ItemKey::Comment, "There and back again."),
                ],
                pictures: &[(PictureType::CoverFront, &front)],
                narrators: &["Andy Serkis"],
            },
        );

        let tags = read_at(&m4b, EVERYTHING).unwrap();

        assert_eq!(tags.album.as_deref(), Some("The Hobbit"));
        assert_eq!(tags.artists, ["J. R. R. Tolkien"]);
        assert_eq!(tags.comment.as_deref(), Some("There and back again."));
        assert_eq!(tags.narrators, ["Andy Serkis"]);
        assert_eq!(tags.picture, Some(front));
        let length = tags.length.expect("a length").as_millis();
        // A lossy codec's length runs to its last whole frame, past the second of sound.
        assert!((1000..=1200).contains(&length), "{length} ms");
    }

    #[test]
    fn a_flac_an_mp3_and_an_m4b_state_album_artist_and_artist_apart_disc_track_year_and_genre() {
        let dir = TempDir::new();
        for silence in [Silence::Flac, Silence::Mp3, Silence::M4b] {
            let file = write_audio(
                dir.path(),
                &format!("{silence:?}"),
                silence,
                &Tagging {
                    items: &[
                        (ItemKey::AlbumArtist, "Massive Attack"),
                        (ItemKey::TrackArtist, "Elizabeth Fraser"),
                        (ItemKey::DiscNumber, "2"),
                        (ItemKey::TrackNumber, "3"),
                        (ItemKey::RecordingDate, "1998-04-20"),
                        (ItemKey::Genre, "Trip hop"),
                    ],
                    ..Tagging::default()
                },
            );

            let tags = read_at(&file, EVERYTHING).unwrap();

            assert_eq!(tags.album_artists, ["Massive Attack"], "{silence:?}");
            assert_eq!(tags.track_artists, ["Elizabeth Fraser"], "{silence:?}");
            assert_eq!(tags.artists, ["Massive Attack"], "{silence:?}: books' rule");
            assert_eq!((tags.disc, tags.track), (Some(2), Some(3)), "{silence:?}");
            assert_eq!(tags.year, Some(1998), "{silence:?}");
            assert_eq!(tags.genres, ["Trip hop"], "{silence:?}");
        }
    }

    #[test]
    fn a_flac_an_mp3_and_an_m4b_state_the_release_id_picard_writes() {
        let dir = TempDir::new();
        let id = "f4d4f2a5-0c7e-4f5e-9f5b-1a2b3c4d5e6f";
        for silence in [Silence::Flac, Silence::Mp3, Silence::M4b] {
            let file = write_audio(
                dir.path(),
                &format!("{silence:?}"),
                silence,
                &Tagging {
                    items: &[
                        (ItemKey::AlbumTitle, "Homogenic"),
                        (ItemKey::MusicBrainzReleaseId, id),
                    ],
                    ..Tagging::default()
                },
            );

            let tags = read_at(&file, EVERYTHING).unwrap();

            assert_eq!(tags.release_id.as_deref(), Some(id), "{silence:?}");
        }
    }

    #[test]
    fn picards_list_of_artists_comes_before_the_artist_tag_and_every_genre_is_read() {
        let dir = TempDir::new();
        for silence in [Silence::Flac, Silence::Mp3] {
            let file = write_audio(
                dir.path(),
                &format!("{silence:?}"),
                silence,
                &Tagging {
                    items: &[
                        (
                            ItemKey::TrackArtist,
                            "Massive Attack feat. Elizabeth Fraser",
                        ),
                        (ItemKey::TrackArtists, "Massive Attack"),
                        (ItemKey::TrackArtists, "Elizabeth Fraser"),
                        (ItemKey::Genre, "Trip hop"),
                        (ItemKey::Genre, "Electronic"),
                    ],
                    ..Tagging::default()
                },
            );

            let tags = read_at(&file, EVERYTHING).unwrap();

            assert_eq!(
                tags.track_artists,
                ["Massive Attack", "Elizabeth Fraser"],
                "{silence:?}"
            );
            assert_eq!(
                tags.artists,
                ["Massive Attack feat. Elizabeth Fraser"],
                "{silence:?}: books' rule, without an album artist"
            );
            assert!(tags.album_artists.is_empty(), "{silence:?}");
            assert_eq!(tags.genres, ["Trip hop", "Electronic"], "{silence:?}");
        }
    }

    #[test]
    fn a_number_stated_with_its_total_counts_as_the_number() {
        let dir = TempDir::new();
        let flac = write_audio(
            dir.path(),
            "1.flac",
            Silence::Flac,
            &Tagging {
                items: &[(ItemKey::TrackNumber, "3/12"), (ItemKey::DiscNumber, "1/2")],
                ..Tagging::default()
            },
        );
        // lofty writes an ID3v2 number and its total as one frame, "3/12".
        let mp3 = write_audio(
            dir.path(),
            "1.mp3",
            Silence::Mp3,
            &Tagging {
                items: &[
                    (ItemKey::TrackNumber, "3"),
                    (ItemKey::TrackTotal, "12"),
                    (ItemKey::DiscNumber, "1"),
                    (ItemKey::DiscTotal, "2"),
                ],
                ..Tagging::default()
            },
        );

        for file in [flac, mp3] {
            let tags = read_at(&file, EVERYTHING).unwrap();

            assert_eq!((tags.disc, tags.track), (Some(1), Some(3)), "{file:?}");
        }
    }

    #[test]
    fn a_number_is_none_when_it_is_zero_blank_or_no_number() {
        let number_of = |text: &str| {
            let mut tag = Tag::new(TagType::VorbisComments);
            tag.insert_text(ItemKey::TrackNumber, text.to_string());
            number(Some(&tag), ItemKey::TrackNumber)
        };

        assert_eq!(number_of("3"), Some(3));
        assert_eq!(number_of(" 07 / 12 "), Some(7));
        for text in ["0", "", " ", "/12", "A1", "-1", "three"] {
            assert_eq!(number_of(text), None, "{text:?}");
        }
        assert_eq!(number(None, ItemKey::TrackNumber), None);
    }

    #[test]
    fn a_year_is_its_recording_dates_else_its_year_tags_and_none_when_no_date() {
        let year_of = |items: &[(ItemKey, &str)]| {
            let mut tag = Tag::new(TagType::VorbisComments);
            for (key, text) in items {
                tag.insert_text(*key, text.to_string());
            }
            year(Some(&tag))
        };

        assert_eq!(
            year_of(&[(ItemKey::RecordingDate, "2003-05-01")]),
            Some(2003)
        );
        assert_eq!(year_of(&[(ItemKey::Year, "2003")]), Some(2003));
        assert_eq!(
            year_of(&[(ItemKey::RecordingDate, "1998"), (ItemKey::Year, "2003")]),
            Some(1998)
        );
        for text in ["unknown", "0000", ""] {
            assert_eq!(year_of(&[(ItemKey::RecordingDate, text)]), None, "{text:?}");
        }
        assert_eq!(year(None), None);
    }

    #[test]
    fn only_what_is_asked_for_is_read() {
        let dir = TempDir::new();
        let flac = write_audio(
            dir.path(),
            "Dune.flac",
            Silence::Flac,
            &Tagging {
                items: &[(ItemKey::AlbumTitle, "Dune")],
                pictures: &[(PictureType::CoverFront, &png(2))],
                narrators: &["Scott Brick"],
            },
        );

        let tags_only = read_at(
            &flac,
            Reading {
                tags: true,
                length: false,
                pictures: false,
                chapters: false,
            },
        )
        .unwrap();
        let length_only = read_at(
            &flac,
            Reading {
                tags: false,
                length: true,
                pictures: false,
                chapters: false,
            },
        )
        .unwrap();

        assert_eq!(tags_only.album.as_deref(), Some("Dune"));
        assert_eq!((tags_only.picture, tags_only.length), (None, None));
        assert_eq!(
            length_only,
            AudioTags {
                length: Some(Duration::from_secs(1)),
                ..AudioTags::default()
            }
        );
    }

    #[test]
    fn a_file_without_tags_states_nothing_but_its_length() {
        let dir = TempDir::new();
        for silence in [Silence::Flac, Silence::Mp3, Silence::M4b] {
            let file = write_audio(
                dir.path(),
                &format!("{silence:?}"),
                silence,
                &Tagging::default(),
            );

            let tags = read_at(&file, EVERYTHING).unwrap();

            assert!(tags.length.is_some(), "{silence:?}");
            assert_eq!(
                AudioTags {
                    length: None,
                    ..tags
                },
                AudioTags::default(),
                "{silence:?}"
            );
        }
    }

    #[test]
    fn what_is_no_audio_whatever_it_is_called_is_unparsable() {
        let dir = TempDir::new();
        for (name, bytes) in [
            ("text.m4b", b"plain text, no audio".as_slice()),
            ("empty.flac", b"".as_slice()),
            ("cut.flac", &Silence::Flac.bytes()[..60]),
        ] {
            let file = dir.write(name, bytes);

            assert!(
                matches!(read_at(&file, EVERYTHING), Err(AudioError(_))),
                "{name}"
            );
        }
    }

    #[test]
    fn a_vorbis_narrator_is_found_in_any_case_each_value_on_its_own() {
        let mut comments = VorbisComments::default();
        comments.push("Narrator".to_string(), "Scott Brick".to_string());
        comments.push("NARRATOR".to_string(), "Simon Vance".to_string());
        comments.push("NARRATORS".to_string(), "Not one".to_string());

        assert_eq!(
            vorbis_own(Some(&comments)).narrators,
            ["Scott Brick", "Simon Vance"]
        );
        assert!(vorbis_own(None).narrators.is_empty());
    }

    #[test]
    fn an_id3v2_narrator_is_a_txxx_frame_so_described_in_any_case_its_values_split_on_nul() {
        let mut tag = Id3v2Tag::new();
        for (description, content) in [
            ("narrator", "Marc Vietor\0Allyson Johnson"),
            ("NARRATOR", "Kevin Pariseau"),
            ("NARRATED BY", "Not one"),
        ] {
            tag.insert(Frame::UserText(ExtendedTextFrame::new(
                TextEncoding::UTF8,
                description,
                content,
            )));
        }

        assert_eq!(
            id3v2_narrators(Some(&tag)),
            ["Marc Vietor", "Allyson Johnson", "Kevin Pariseau"]
        );
        assert!(id3v2_narrators(None).is_empty());
    }

    #[test]
    fn an_mp4_narrator_is_each_text_of_its_nrt_atom() {
        let mut ilst = Ilst::new();
        ilst.insert(Atom::new(
            MP4_NARRATOR,
            AtomData::UTF8("Andy Serkis".to_string()),
        ));
        ilst.insert(Atom::new(
            MP4_NARRATOR,
            AtomData::UTF16("Rob Inglis".to_string()),
        ));
        ilst.insert(Atom::new(
            AtomIdent::Fourcc(*b"\xa9wrt"),
            AtomData::UTF8("Not one".to_string()),
        ));

        assert_eq!(mp4_narrators(Some(&ilst)), ["Andy Serkis", "Rob Inglis"]);
        assert!(mp4_narrators(None).is_empty());
    }

    #[test]
    fn an_m4b_and_an_mp3_state_their_chapters_by_start_each_named() {
        for chaptered in [Chaptered::M4b, Chaptered::Mp3] {
            let tags = read(Cursor::new(chaptered.bytes()), EVERYTHING).unwrap();

            assert_eq!(tags.chapters, Chaptered::chapters(), "{chaptered:?}");
            assert!(tags.length.is_some(), "{chaptered:?}");
        }
    }

    #[test]
    fn chapters_are_read_only_when_asked_for_an_mp3s_only_with_its_tags() {
        let chapters_only = Reading {
            tags: false,
            length: false,
            pictures: false,
            chapters: true,
        };
        let all_but_chapters = Reading {
            chapters: false,
            ..EVERYTHING
        };
        let chapters = |chaptered: Chaptered, reading| {
            read(Cursor::new(chaptered.bytes()), reading)
                .unwrap()
                .chapters
        };

        assert_eq!(
            chapters(Chaptered::M4b, chapters_only),
            Chaptered::chapters()
        );
        assert!(chapters(Chaptered::Mp3, chapters_only).is_empty());
        assert!(chapters(Chaptered::M4b, all_but_chapters).is_empty());
        assert!(chapters(Chaptered::Mp3, all_but_chapters).is_empty());
    }

    #[test]
    fn an_mp4_whose_chapters_cant_be_read_states_the_rest_and_no_chapters() {
        let mut m4b = Chaptered::M4b.bytes().to_vec();
        // The chapter track's time table, the last in the file, and the list that would stand in.
        for kind in [b"stts", b"chpl"] {
            let at = m4b.windows(4).rposition(|bytes| bytes == kind).unwrap();
            m4b[at + 3] = b'X';
        }

        let tags = read(Cursor::new(m4b.as_slice()), EVERYTHING).unwrap();

        assert!(mp4_chapters::read(&mut Cursor::new(m4b.as_slice())).is_err());
        assert!(tags.chapters.is_empty());
        assert!(tags.length.is_some());
    }

    #[test]
    fn an_id3v2_tags_chapters_come_by_start_each_named_by_its_title_frame() {
        let mut tag = Id3v2Tag::new();
        for frame in [
            chapter_frame("ch2", 2000, &[("TIT3", "A subtitle"), ("TIT2", "  Dune  ")]),
            chapter_frame("ch0", 0, &[("TIT2", "Opening")]),
            chapter_frame("ch1", 1000, &[]),
            chapter_frame("ch3", 3000, &[("TIT3", "A subtitle")]),
            chapter_frame("ch4", 4000, &[("TIT2", " ")]),
            text_frame("TIT2", "The book's title"),
        ] {
            tag.insert(frame);
        }

        assert_eq!(
            id3v2_chapters(Some(&tag)),
            named(&[
                (0, Some("Opening")),
                (1000, None),
                (2000, Some("Dune")),
                (3000, None),
                (4000, None),
            ])
        );
        assert!(id3v2_chapters(None).is_empty());
    }

    #[test]
    fn an_id3v2_tag_gives_its_earliest_chapters_up_to_the_cap() {
        let cap = u32::try_from(MAX_CHAPTERS).unwrap();
        let mut tag = Id3v2Tag::new();
        for number in (0..cap + 100).rev() {
            tag.insert(chapter_frame(&format!("ch{number}"), number * 10, &[]));
        }

        let starts: Vec<u64> = id3v2_chapters(Some(&tag))
            .iter()
            .map(|chapter| chapter.start_ms)
            .collect();

        assert_eq!(
            starts,
            (0..u64::from(cap)).map(|n| n * 10).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_chapter_name_is_trimmed_cut_to_its_cap_and_none_when_blank() {
        let cap = "é".repeat(MAX_CHAPTER_NAME_CHARS);

        assert_eq!(chapter_name("  Arrakis \n").as_deref(), Some("Arrakis"));
        assert_eq!(chapter_name(" \t\n"), None);
        assert_eq!(chapter_name(""), None);
        assert_eq!(chapter_name(&cap).as_deref(), Some(cap.as_str()));
        assert_eq!(
            chapter_name(&format!("{cap}é and more")).as_deref(),
            Some(cap.as_str())
        );
    }
}
