//! The audio tests' fixtures: silent files, tagged as a test needs.

use std::{
    fs,
    path::{Path, PathBuf},
};

use lofty::{
    config::WriteOptions,
    id3::v2::Id3v2Tag,
    mp4::{Atom, AtomData, AtomIdent, Ilst},
    ogg::tag::VorbisComments,
    picture::{Picture, PictureType},
    tag::{ItemKey, ItemValue, Tag, TagExt, TagItem, TagType},
};

use super::tags::Chapter;

/// One second of silence in a format the scan reads as audio, from `tests/fixtures/audio`.
#[derive(Debug, Clone, Copy)]
pub enum Silence {
    Flac,
    Mp3,
    M4b,
}

impl Silence {
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Silence::Flac => include_bytes!("../tests/fixtures/audio/silence.flac"),
            Silence::Mp3 => include_bytes!("../tests/fixtures/audio/silence.mp3"),
            Silence::M4b => include_bytes!("../tests/fixtures/audio/silence.m4b"),
        }
    }

    fn tag_type(self) -> TagType {
        match self {
            Silence::Flac => TagType::VorbisComments,
            Silence::Mp3 => TagType::Id3v2,
            Silence::M4b => TagType::Mp4Ilst,
        }
    }
}

/// Three seconds of silence that mark three chapters, from `tests/fixtures/audio`: an M4B's in a
/// QuickTime chapter track and a `chpl` list, an MP3's in `CHAP` frames.
#[derive(Debug, Clone, Copy)]
pub enum Chaptered {
    M4b,
    Mp3,
}

impl Chaptered {
    pub fn bytes(self) -> &'static [u8] {
        match self {
            Chaptered::M4b => include_bytes!("../tests/fixtures/audio/chapters.m4b"),
            Chaptered::Mp3 => include_bytes!("../tests/fixtures/audio/chapters.mp3"),
        }
    }

    /// The chapters each marks, by their start.
    pub fn chapters() -> Vec<Chapter> {
        [(0, "Opening"), (1000, "Arrakis"), (2000, "Dune")]
            .map(|(start_ms, name)| Chapter {
                start_ms,
                name: Some(name.to_string()),
            })
            .into()
    }
}

/// The tags `write_audio` gives an audio file: each item, each picture of its type, and
/// each narrator in the format's own field for one.
#[derive(Default)]
pub struct Tagging<'a> {
    pub items: &'a [(ItemKey, &'a str)],
    pub pictures: &'a [(PictureType, &'a [u8])],
    pub narrators: &'a [&'a str],
}

/// Writes `silence` to `relative` inside `folder`, making the folders on the way, tagged as
/// `tagging` says. Answers the file's path.
pub fn write_audio(folder: &Path, relative: &str, silence: Silence, tagging: &Tagging) -> PathBuf {
    let path = folder.join(relative);
    fs::create_dir_all(path.parent().expect("a file has a folder")).expect("make the folders");
    fs::write(&path, silence.bytes()).expect("write the file");
    let mut tag = Tag::new(silence.tag_type());
    for (key, value) in tagging.items {
        let item = TagItem::new(*key, ItemValue::Text(value.to_string()));
        assert!(tag.push(item), "{key:?} has a field in {silence:?}");
    }
    for (kind, bytes) in tagging.pictures {
        let mut picture = Picture::from_reader(&mut &bytes[..]).expect("a picture");
        picture.set_pic_type(*kind);
        tag.push_picture(picture);
    }
    let options = WriteOptions::default();
    match silence {
        Silence::Flac => {
            let mut comments = VorbisComments::from(tag);
            for narrator in tagging.narrators {
                comments.push("NARRATOR".to_string(), narrator.to_string());
            }
            comments.save_to_path(&path, options).expect("tag the FLAC");
        }
        Silence::Mp3 => {
            let mut frames = Id3v2Tag::from(tag);
            if !tagging.narrators.is_empty() {
                frames.insert_user_text("NARRATOR".to_string(), tagging.narrators.join("\0"));
            }
            frames.save_to_path(&path, options).expect("tag the MP3");
        }
        Silence::M4b => {
            let mut atoms = Ilst::from(tag);
            for narrator in tagging.narrators {
                atoms.insert(Atom::new(
                    AtomIdent::Fourcc(*b"\xa9nrt"),
                    AtomData::UTF8(narrator.to_string()),
                ));
            }
            atoms.save_to_path(&path, options).expect("tag the M4B");
        }
    }
    path
}
