//! What a CBZ's or an image folder's `ComicInfo.xml` states in ComicRack's schema: the issue's own
//! title, in its `<Title>`, the writers, in its `<Writer>`, what the issue is about, in its
//! `<Summary>`, and the reading direction, in its `<Manga>` element.

use std::{
    borrow::Cow,
    fs,
    io::{self, Read, Seek},
    path::{Path, PathBuf},
};

use quick_xml::{escape::resolve_predefined_entity, events::Event, Reader};
use zip::ZipArchive;

use crate::{book_errors::BookFileError, book_models::ReadingDirection, book_pages};

pub(crate) const FILE_NAME: &str = "ComicInfo.xml";

/// The largest `ComicInfo.xml` read: a real one is a few kilobytes.
pub(crate) const MAX_BYTES: u64 = 1024 * 1024;

/// What a `ComicInfo.xml` states, each as written.
#[derive(Debug, Default, PartialEq)]
pub struct ComicInfo {
    /// The issue's own title, which its `<Series>` is not.
    pub title: Option<String>,
    /// Its `<Writer>`, a list split at its commas.
    pub writers: Vec<String>,
    pub summary: Option<String>,
    pub direction: Option<ReadingDirection>,
}

/// What the `ComicInfo.xml` at the root of `archive`, its name in any case, states; `None` without
/// one.
pub(crate) fn in_archive<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
) -> Result<Option<ComicInfo>, BookFileError> {
    let Some(name) = archive
        .file_names()
        // A name zip can't decode couldn't be opened by name either.
        .filter_map(Result::ok)
        .find(|name| name.eq_ignore_ascii_case(FILE_NAME))
        .map(Cow::into_owned)
    else {
        return Ok(None);
    };
    let bytes = book_pages::read_entry(archive, &name, MAX_BYTES)?;
    parse(&bytes).map(Some)
}

/// The `ComicInfo.xml` directly in `folder`, its name in any case; `None` without one.
pub(crate) fn file_in(folder: &Path) -> io::Result<Option<PathBuf>> {
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        let named = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case(FILE_NAME));
        if named && path.is_file() {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

/// What `bytes`, a `ComicInfo.xml`, states.
pub(crate) fn parse(bytes: &[u8]) -> Result<ComicInfo, BookFileError> {
    let xml = std::str::from_utf8(bytes)?;
    Ok(ComicInfo {
        title: element_text(xml, b"Title")?,
        writers: element_text(xml, b"Writer")?
            .map(|writer| writer.split(',').map(str::to_string).collect())
            .unwrap_or_default(),
        summary: element_text(xml, b"Summary")?,
        direction: direction_in(xml)?,
    })
}

/// The text of the element `name` right under `<ComicInfo>`, its entities resolved and its CDATA
/// kept.
fn element_text(xml: &str, name: &[u8]) -> Result<Option<String>, quick_xml::Error> {
    let mut reader = Reader::from_str(xml);
    let mut path: Vec<Vec<u8>> = Vec::new();
    let mut text = String::new();
    let inside = |path: &[Vec<u8>]| matches!(path, [root, element] if root == b"ComicInfo" && element == name);
    loop {
        match reader.read_event()? {
            Event::Start(element) => path.push(element.local_name().as_ref().to_vec()),
            Event::Text(part) if inside(&path) => text.push_str(&part.decode()?),
            Event::CData(part) if inside(&path) => text.push_str(&part.decode()?),
            Event::GeneralRef(reference) if inside(&path) => {
                if let Some(character) = reference.resolve_char_ref()? {
                    text.push(character);
                } else if let Some(entity) = resolve_predefined_entity(&reference.decode()?) {
                    text.push_str(entity);
                }
            }
            Event::End(_) if inside(&path) => return Ok(Some(text)),
            Event::End(_) => {
                path.pop();
            }
            Event::Eof => return Ok(None),
            _ => {}
        }
    }
}

/// The direction the `<Manga>` element right under `<ComicInfo>` names: `YesAndRightToLeft` is
/// right to left and `No` left to right, in any case; `Yes` and `Unknown` name none.
fn direction_in(xml: &str) -> Result<Option<ReadingDirection>, quick_xml::Error> {
    let mut reader = Reader::from_str(xml);
    // The names of the elements the reader is in, from the root down.
    let mut path: Vec<Vec<u8>> = Vec::new();
    let mut manga = String::new();
    loop {
        match reader.read_event()? {
            Event::Start(element) => path.push(element.local_name().as_ref().to_vec()),
            Event::Text(text) if is_manga(&path) => manga.push_str(&text.decode()?),
            Event::End(_) if is_manga(&path) => {
                let value = manga.trim();
                return Ok(if value.eq_ignore_ascii_case("YesAndRightToLeft") {
                    Some(ReadingDirection::Rtl)
                } else if value.eq_ignore_ascii_case("No") {
                    Some(ReadingDirection::Ltr)
                } else {
                    None
                });
            }
            Event::End(_) => {
                path.pop();
            }
            Event::Eof => return Ok(None),
            _ => {}
        }
    }
}

fn is_manga(path: &[Vec<u8>]) -> bool {
    matches!(path, [root, element] if root == b"ComicInfo" && element == b"Manga")
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::test_support::BookFiles;
    use bookserver_core::test_support::TempDir;

    /// A `ComicInfo.xml` as ComicRack writes one, its `<Manga>` holding `manga`.
    fn comic_info(manga: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<ComicInfo xmlns:xsd="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
  <Series>Berserk</Series>
  <Manga>{manga}</Manga>
</ComicInfo>"#
        )
    }

    /// What the CBZ at `path` states; `None` without a `ComicInfo.xml`, or when it can't be read.
    fn stated_in(path: &Path) -> Option<ComicInfo> {
        let mut archive = book_pages::open_archive(path).ok()?;
        in_archive(&mut archive).ok().flatten()
    }

    /// What the image folder at `folder` states, as `stated_in`.
    fn stated_in_folder(folder: &Path) -> Option<ComicInfo> {
        let file = file_in(folder).ok().flatten()?;
        parse(&fs::read(file).ok()?).ok()
    }

    /// The direction a CBZ holding a page and `entry` at `name` states.
    fn in_cbz(dir: &TempDir, name: &str, entry: &str) -> Option<ReadingDirection> {
        static BOOKS: AtomicUsize = AtomicUsize::new(0);
        let cbz = dir.write_cbz(
            &format!("book-{}.cbz", BOOKS.fetch_add(1, Ordering::Relaxed)),
            &[("001.jpg", b"page"), (name, entry.as_bytes())],
        );
        stated_in(&cbz)?.direction
    }

    #[test]
    fn manga_right_to_left_or_no_states_a_direction_and_anything_else_none() {
        let dir = TempDir::new();
        for (manga, expected) in [
            ("YesAndRightToLeft", Some(ReadingDirection::Rtl)),
            ("  yesandrighttoleft\n", Some(ReadingDirection::Rtl)),
            ("No", Some(ReadingDirection::Ltr)),
            ("Yes", None),
            ("Unknown", None),
            ("", None),
        ] {
            assert_eq!(
                in_cbz(&dir, "ComicInfo.xml", &comic_info(manga)),
                expected,
                "{manga:?}"
            );
        }
    }

    #[test]
    fn a_cbz_without_comic_info_or_without_manga_states_none() {
        let dir = TempDir::new();
        let cbz = dir.write_cbz("plain.cbz", &[("001.jpg", b"page")]);
        assert_eq!(stated_in(&cbz), None);

        assert_eq!(
            in_cbz(
                &dir,
                "ComicInfo.xml",
                "<ComicInfo><Series>Berserk</Series></ComicInfo>"
            ),
            None
        );
    }

    #[test]
    fn the_file_is_found_by_its_name_in_any_case_but_only_at_the_root() {
        let dir = TempDir::new();
        let rtl = comic_info("YesAndRightToLeft");
        for name in ["comicinfo.xml", "COMICINFO.XML"] {
            assert_eq!(
                in_cbz(&dir, name, &rtl),
                Some(ReadingDirection::Rtl),
                "{name}"
            );
        }
        assert_eq!(in_cbz(&dir, "extras/ComicInfo.xml", &rtl), None);
    }

    #[test]
    fn manga_counts_only_right_under_comic_info() {
        let dir = TempDir::new();
        for xml in [
            "<ComicInfo><Pages><Manga>YesAndRightToLeft</Manga></Pages></ComicInfo>",
            "<Other><Manga>YesAndRightToLeft</Manga></Other>",
        ] {
            assert_eq!(in_cbz(&dir, "ComicInfo.xml", xml), None, "{xml}");
        }
    }

    #[test]
    fn an_image_folder_states_its_direction_in_its_own_comic_info() {
        let dir = TempDir::new();
        dir.write("rtl/001.jpg", b"page");
        dir.write(
            "rtl/comicinfo.xml",
            comic_info("YesAndRightToLeft").as_bytes(),
        );
        dir.write("plain/001.jpg", b"page");

        assert_eq!(
            stated_in_folder(&dir.path().join("rtl")).and_then(|info| info.direction),
            Some(ReadingDirection::Rtl)
        );
        assert_eq!(stated_in_folder(&dir.path().join("plain")), None);
        assert!(
            file_in(&dir.path().join("gone")).is_err(),
            "a folder that can't be listed is an error, not a folder without one"
        );
    }

    #[test]
    fn a_byte_order_mark_before_the_xml_is_skipped() {
        let dir = TempDir::new();
        let with_mark = format!("\u{feff}{}", comic_info("No"));
        assert_eq!(
            in_cbz(&dir, "ComicInfo.xml", &with_mark),
            Some(ReadingDirection::Ltr)
        );
    }

    #[test]
    fn a_broken_or_oversized_comic_info_is_an_error() {
        let dir = TempDir::new();
        let read = |entry: &[u8]| {
            static BOOKS: AtomicUsize = AtomicUsize::new(0);
            let cbz = dir.write_cbz(
                &format!("broken-{}.cbz", BOOKS.fetch_add(1, Ordering::Relaxed)),
                &[("001.jpg", b"page"), ("ComicInfo.xml", entry)],
            );
            in_archive(&mut book_pages::open_archive(&cbz).unwrap())
        };

        assert!(
            matches!(
                read(b"<ComicInfo><Manga>YesAndRightToLeft</Series></ComicInfo>"),
                Err(BookFileError::Xml(_))
            ),
            "mismatched end tag"
        );
        assert!(matches!(
            read(&[0xff, 0xfe, 0x3c, 0x00]),
            Err(BookFileError::NotUtf8(_))
        ));
        let padding = format!("<!--{}-->", "x".repeat(MAX_BYTES as usize));
        let oversized = format!("{padding}{}", comic_info("YesAndRightToLeft"));
        assert!(matches!(
            read(oversized.as_bytes()),
            Err(BookFileError::Pages(_))
        ));
    }

    /// A `ComicInfo.xml` as ComicRack writes one, its `<Writer>` holding `writer`.
    fn written_by(writer: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<ComicInfo>
  <Series>Hellboy</Series>
  <Writer>{writer}</Writer>
  <Penciller>Not a writer</Penciller>
</ComicInfo>"#
        )
    }

    #[test]
    fn the_writers_of_a_cbz_and_of_an_image_folder_are_its_writer_list() {
        let dir = TempDir::new();
        let cbz = dir.write_cbz(
            "hellboy.cbz",
            &[
                ("001.jpg", b"page"),
                (
                    "comicinfo.xml",
                    written_by("Mike Mignola, John Arcudi").as_bytes(),
                ),
            ],
        );
        dir.write("folder/001.jpg", b"page");
        dir.write(
            "folder/ComicInfo.xml",
            written_by("Tom &amp; Jerry").as_bytes(),
        );

        assert_eq!(
            stated_in(&cbz).unwrap().writers,
            ["Mike Mignola", " John Arcudi"]
        );
        assert_eq!(
            stated_in_folder(&dir.path().join("folder"))
                .unwrap()
                .writers,
            ["Tom & Jerry"]
        );
    }

    #[test]
    fn a_comic_info_without_a_writer_names_none() {
        let dir = TempDir::new();
        let without_writer = dir.write_cbz(
            "a.cbz",
            &[
                ("001.jpg", b"page"),
                ("ComicInfo.xml", comic_info("No").as_bytes()),
            ],
        );
        let nested = dir.write_cbz(
            "c.cbz",
            &[(
                "ComicInfo.xml",
                b"<ComicInfo><Pages><Writer>Not here</Writer></Pages></ComicInfo>".as_slice(),
            )],
        );

        for book in [&without_writer, &nested] {
            assert!(stated_in(book).unwrap().writers.is_empty(), "{book:?}");
        }
    }

    #[test]
    fn the_summary_of_a_cbz_and_of_an_image_folder_is_read_with_its_entities_and_cdata() {
        let dir = TempDir::new();
        let cbz = dir.write_cbz(
            "saga.cbz",
            &[(
                "ComicInfo.xml",
                b"<ComicInfo><Summary>Alana &amp; Marko flee.</Summary></ComicInfo>".as_slice(),
            )],
        );
        dir.write("folder/001.jpg", b"page");
        dir.write(
            "folder/ComicInfo.xml",
            b"<ComicInfo><Summary><![CDATA[<p>A war.</p>]]></Summary></ComicInfo>",
        );
        let silent = dir.write_cbz(
            "silent.cbz",
            &[("ComicInfo.xml", written_by("X").as_bytes())],
        );

        assert_eq!(
            stated_in(&cbz).unwrap().summary.as_deref(),
            Some("Alana & Marko flee.")
        );
        assert_eq!(
            stated_in_folder(&dir.path().join("folder"))
                .unwrap()
                .summary
                .as_deref(),
            Some("<p>A war.</p>")
        );
        assert_eq!(stated_in(&silent).unwrap().summary, None);
    }

    #[test]
    fn the_title_of_a_cbz_and_of_an_image_folder_is_the_issues_own_not_its_series() {
        let dir = TempDir::new();
        let cbz = dir.write_cbz(
            "moth patrol 1.cbz",
            &[(
                "ComicInfo.xml",
                b"<ComicInfo><Series>Moth Patrol</Series><Title>Lights &amp; Out</Title>\
                  <Number>1</Number></ComicInfo>"
                    .as_slice(),
            )],
        );
        dir.write("folder/001.jpg", b"page");
        dir.write(
            "folder/ComicInfo.xml",
            b"<ComicInfo><Title><![CDATA[The <b>Long</b> Night]]></Title></ComicInfo>",
        );
        let series_only = dir.write_cbz(
            "series only.cbz",
            &[(
                "ComicInfo.xml",
                b"<ComicInfo><Series>Moth Patrol</Series></ComicInfo>".as_slice(),
            )],
        );
        let nested = dir.write_cbz(
            "nested.cbz",
            &[(
                "ComicInfo.xml",
                b"<ComicInfo><Pages><Title>Not here</Title></Pages></ComicInfo>".as_slice(),
            )],
        );

        assert_eq!(
            stated_in(&cbz).unwrap().title.as_deref(),
            Some("Lights & Out")
        );
        assert_eq!(
            stated_in_folder(&dir.path().join("folder"))
                .unwrap()
                .title
                .as_deref(),
            Some("The <b>Long</b> Night")
        );
        for book in [&series_only, &nested] {
            assert_eq!(stated_in(book).unwrap().title, None, "{book:?}");
        }
    }
}
