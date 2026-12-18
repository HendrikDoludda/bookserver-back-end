//! What an audio file's tags state and how long it plays, read with `lofty`: the one place the
//! server parses an audio file.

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
    tag::{ItemKey, Tag},
};

use crate::error_types::BookFileError;

/// The name of a Vorbis comment or an ID3v2 `TXXX` frame that holds a narrator, in any case.
const NARRATOR: &str = "NARRATOR";

/// MP4's narrator atom, `©nrt`.
const MP4_NARRATOR: AtomIdent<'static> = AtomIdent::Fourcc(*b"\xa9nrt");

/// What of an audio file is read: its tags, its length, and the pictures its tags hold.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub tags: bool,
    pub length: bool,
    pub pictures: bool,
}

/// What an audio file's tags state, each as written, and how long it plays; empty or `None` for
/// what they don't state and what wasn't read.
#[derive(Debug, Default, PartialEq)]
pub struct AudioTags {
    pub album: Option<String>,
    pub title: Option<String>,
    /// Its album artists, else its artists.
    pub artists: Vec<String>,
    pub comment: Option<String>,
    pub narrators: Vec<String>,
    /// Its front cover, else its first picture.
    pub picture: Option<Vec<u8>>,
    pub length: Option<Duration>,
}

/// What the audio file `reader` holds states, as `reading` asks: its format told by what it
/// holds, whatever its file is called.
pub fn read<R: Read + Seek>(reader: R, reading: Reading) -> Result<AudioTags, BookFileError> {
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
    let (file, narrators) = match file_type {
        FileType::Flac => concrete(reader, options, |file: &FlacFile| {
            vorbis_narrators(file.vorbis_comments())
        }),
        FileType::Opus => concrete(reader, options, |file: &OpusFile| {
            vorbis_narrators(Some(file.vorbis_comments()))
        }),
        FileType::Vorbis => concrete(reader, options, |file: &VorbisFile| {
            vorbis_narrators(Some(file.vorbis_comments()))
        }),
        FileType::Speex => concrete(reader, options, |file: &SpeexFile| {
            vorbis_narrators(Some(file.vorbis_comments()))
        }),
        FileType::Mpeg => concrete(reader, options, |file: &MpegFile| {
            id3v2_narrators(file.id3v2())
        }),
        FileType::Aac => concrete(reader, options, |file: &AacFile| {
            id3v2_narrators(file.id3v2())
        }),
        FileType::Wav => concrete(reader, options, |file: &WavFile| {
            id3v2_narrators(file.id3v2())
        }),
        FileType::Aiff => concrete(reader, options, |file: &AiffFile| {
            id3v2_narrators(file.id3v2())
        }),
        FileType::Mp4 => concrete(reader, options, |file: &Mp4File| mp4_narrators(file.ilst())),
        other => Probe::with_file_type(reader, other)
            .options(options)
            .read()
            .map(|file| (file, Vec::new())),
    }
    .map_err(unparsable)?;
    let tag = file.primary_tag().or_else(|| file.first_tag());
    let mut artists = all(tag, ItemKey::AlbumArtist);
    if artists.is_empty() {
        artists = all(tag, ItemKey::TrackArtist);
    }
    Ok(AudioTags {
        album: first(tag, ItemKey::AlbumTitle),
        title: first(tag, ItemKey::TrackTitle),
        artists,
        comment: first(tag, ItemKey::Comment),
        narrators,
        picture: tag.and_then(|tag| cover(tag.pictures())),
        // lofty answers a length of zero for a file whose length it can't tell.
        length: Some(file.properties().duration()).filter(|length| !length.is_zero()),
    })
}

/// The file `reader` holds read as an `F`, and the narrators `narrators` finds in its own tags:
/// its generic tag drops every key `lofty` has no `ItemKey` for, the narrator's among them.
fn concrete<F: AudioFile, R: Read + Seek>(
    reader: &mut R,
    options: ParseOptions,
    narrators: impl FnOnce(&F) -> Vec<String>,
) -> Result<(TaggedFile, Vec<String>), FileParseError> {
    let file = F::read_from(reader, options)?;
    let narrators = narrators(&file);
    Ok((file.into(), narrators))
}

fn first(tag: Option<&Tag>, key: ItemKey) -> Option<String> {
    tag.and_then(|tag| tag.get_string(key)).map(str::to_owned)
}

fn all(tag: Option<&Tag>, key: ItemKey) -> Vec<String> {
    tag.map(|tag| tag.get_strings(key).map(str::to_owned).collect())
        .unwrap_or_default()
}

/// The front cover among `pictures`, else the first of them.
fn cover(pictures: &[Picture]) -> Option<Vec<u8>> {
    pictures
        .iter()
        .find(|picture| picture.pic_type() == PictureType::CoverFront)
        .or_else(|| pictures.first())
        .map(|picture| picture.data().to_vec())
}

fn vorbis_narrators(comments: Option<&VorbisComments>) -> Vec<String> {
    comments
        .map(|comments| comments.get_all(NARRATOR).map(str::to_owned).collect())
        .unwrap_or_default()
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
fn unparsable(error: FileParseError) -> BookFileError {
    let cause = error
        .source()
        .map(|cause| format!(": {cause}"))
        .unwrap_or_default();
    BookFileError::Audio(format!("{error}{cause}"))
}

#[cfg(test)]
mod tests {
    use std::{fs::File, io::BufReader, path::Path};

    use image::ImageFormat;
    use lofty::{id3::v2::ExtendedTextFrame, mp4::Atom, TextEncoding};

    use super::*;
    use crate::test_support::{encoded_image, Silence, Tagging, TempDir};

    const EVERYTHING: Reading = Reading {
        tags: true,
        length: true,
        pictures: true,
    };

    fn read_at(path: &Path, reading: Reading) -> Result<AudioTags, BookFileError> {
        read(BufReader::new(File::open(path).unwrap()), reading)
    }

    fn png(width: u32) -> Vec<u8> {
        encoded_image(ImageFormat::Png, width, 3)
    }

    #[test]
    fn a_flac_states_its_tags_narrators_front_cover_and_length() {
        let dir = TempDir::new();
        let front = png(2);
        let back = png(4);
        let flac = dir.write_audio(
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
                comment: Some("Spice.".to_string()),
                narrators: vec!["Scott Brick".to_string(), "Simon Vance".to_string()],
                picture: Some(front),
                length: Some(Duration::from_secs(1)),
            }
        );
    }

    #[test]
    fn without_an_album_artist_every_artist_counts_and_without_a_front_cover_the_first_picture() {
        let dir = TempDir::new();
        let first = png(2);
        let flac = dir.write_audio(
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
        let mp3 = dir.write_audio(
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
        let m4b = dir.write_audio(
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
    fn only_what_is_asked_for_is_read() {
        let dir = TempDir::new();
        let flac = dir.write_audio(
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
            },
        )
        .unwrap();
        let length_only = read_at(
            &flac,
            Reading {
                tags: false,
                length: true,
                pictures: false,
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
            let file = dir.write_audio(&format!("{silence:?}"), silence, &Tagging::default());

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
                matches!(read_at(&file, EVERYTHING), Err(BookFileError::Audio(_))),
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
            vorbis_narrators(Some(&comments)),
            ["Scott Brick", "Simon Vance"]
        );
        assert!(vorbis_narrators(None).is_empty());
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
}
