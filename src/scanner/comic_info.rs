//! What a CBZ's or an image folder's `ComicInfo.xml` states in ComicRack's schema: the reading
//! direction, in its `<Manga>` element, the writers, in its `<Writer>`, what the issue is about,
//! in its `<Summary>`, and the issue's own title, in its `<Title>`.

use std::{
    error::Error,
    fs::{self, File},
    io::{self, Read},
    path::Path,
};

use quick_xml::{escape::resolve_predefined_entity, events::Event, Reader};
use tracing::warn;

use crate::{
    book_pages,
    error_types::PageError,
    models::{BookFormat, ReadingDirection},
};

pub(crate) const FILE_NAME: &str = "ComicInfo.xml";

/// The largest `ComicInfo.xml` read: a real one is a few kilobytes.
const MAX_BYTES: u64 = 1024 * 1024;

/// The direction the `ComicInfo.xml` of the CBZ or image folder at `path` states; `None` for
/// another format, a book without one, and one that states none or can't be read.
pub fn reading_direction(format: &BookFormat, path: &Path) -> Option<ReadingDirection> {
    stated(format, path).unwrap_or_else(|error| {
        warn!("the ComicInfo.xml of {path:?} can't be read: {error}");
        None
    })
}

fn stated(format: &BookFormat, path: &Path) -> Result<Option<ReadingDirection>, Box<dyn Error>> {
    let Some(bytes) = comic_info_of(format, path)? else {
        return Ok(None);
    };
    let text = std::str::from_utf8(&bytes)?;
    Ok(direction_in(text)?)
}

/// The writers the `ComicInfo.xml` of the CBZ or image folder at `path` names in its `<Writer>`,
/// a list split at its commas; `None` for another format, or one that can't be read.
pub fn writers(format: &BookFormat, path: &Path) -> Option<Vec<String>> {
    let read = || -> Result<Vec<String>, Box<dyn Error>> {
        let Some(bytes) = comic_info_of(format, path)? else {
            return Ok(Vec::new());
        };
        let writer = element_text(std::str::from_utf8(&bytes)?, b"Writer")?;
        Ok(writer
            .map(|writer| writer.split(',').map(str::to_string).collect())
            .unwrap_or_default())
    };
    read()
        .inspect_err(|error| warn!("the ComicInfo.xml of {path:?} can't be read: {error}"))
        .ok()
}

/// What the `ComicInfo.xml` of the CBZ or image folder at `path` states in its `<Summary>`, as
/// written; `None` for another format, one that states none, or one that can't be read.
pub fn summary(format: &BookFormat, path: &Path) -> Option<String> {
    stated_text(format, path, b"Summary")
}

/// The title the `ComicInfo.xml` of the CBZ or image folder at `path` states in its `<Title>` — the
/// issue's own, which its `<Series>` is not — as written; `None` for another format, one that
/// states none, or one that can't be read.
pub fn title(format: &BookFormat, path: &Path) -> Option<String> {
    stated_text(format, path, b"Title")
}

/// The text of the element `name` right under `<ComicInfo>` in the `ComicInfo.xml` of the CBZ or
/// image folder at `path`, as written; `None` for another format, one that states none, or one that
/// can't be read.
fn stated_text(format: &BookFormat, path: &Path, name: &[u8]) -> Option<String> {
    let read = || -> Result<Option<String>, Box<dyn Error>> {
        let Some(bytes) = comic_info_of(format, path)? else {
            return Ok(None);
        };
        Ok(element_text(std::str::from_utf8(&bytes)?, name)?)
    };
    read()
        .inspect_err(|error| warn!("the ComicInfo.xml of {path:?} can't be read: {error}"))
        .ok()
        .flatten()
}

/// The bytes of the `ComicInfo.xml` of the CBZ or image folder at `path`; `None` for another
/// format, or a book without one.
fn comic_info_of(format: &BookFormat, path: &Path) -> Result<Option<Vec<u8>>, Box<dyn Error>> {
    Ok(match format {
        BookFormat::Cbz => from_archive(path)?,
        BookFormat::ImageComic => from_folder(path)?,
        BookFormat::Pdf | BookFormat::Epub | BookFormat::None => None,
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

/// The file at the archive's root, its name in any case.
fn from_archive(path: &Path) -> Result<Option<Vec<u8>>, PageError> {
    let mut archive = book_pages::open_archive(path)?;
    let Some(name) = archive
        .file_names()
        .find(|name| name.eq_ignore_ascii_case(FILE_NAME))
        .map(str::to_string)
    else {
        return Ok(None);
    };
    book_pages::read_entry(&mut archive, &name, MAX_BYTES).map(Some)
}

/// The file in the folder, its name in any case.
fn from_folder(folder: &Path) -> Result<Option<Vec<u8>>, io::Error> {
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        let named = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case(FILE_NAME));
        if !named || !path.is_file() {
            continue;
        }
        let mut bytes = Vec::new();
        // The size the folder lists can change before the read; the read itself is capped.
        File::open(&path)?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(io::Error::other(format!("larger than {MAX_BYTES} bytes")));
        }
        return Ok(Some(bytes));
    }
    Ok(None)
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
    use crate::test_support::TempDir;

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

    /// The direction a CBZ holding a page and `entry` at `name` states.
    fn in_cbz(dir: &TempDir, name: &str, entry: &str) -> Option<ReadingDirection> {
        static BOOKS: AtomicUsize = AtomicUsize::new(0);
        let cbz = dir.write_cbz(
            &format!("book-{}.cbz", BOOKS.fetch_add(1, Ordering::Relaxed)),
            &[("001.jpg", b"page"), (name, entry.as_bytes())],
        );
        reading_direction(&BookFormat::Cbz, &cbz)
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
        assert_eq!(reading_direction(&BookFormat::Cbz, &cbz), None);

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
            reading_direction(&BookFormat::ImageComic, &dir.path().join("rtl")),
            Some(ReadingDirection::Rtl)
        );
        assert_eq!(
            reading_direction(&BookFormat::ImageComic, &dir.path().join("plain")),
            None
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
    fn a_broken_or_oversized_comic_info_states_none() {
        let dir = TempDir::new();
        assert_eq!(
            in_cbz(
                &dir,
                "ComicInfo.xml",
                "<ComicInfo><Manga>YesAndRightToLeft</Series></ComicInfo>"
            ),
            None,
            "mismatched end tag"
        );
        let cbz = dir.write_cbz(
            "not-utf8.cbz",
            &[
                ("001.jpg", b"page"),
                ("ComicInfo.xml", &[0xff, 0xfe, 0x3c, 0x00]),
            ],
        );
        assert_eq!(reading_direction(&BookFormat::Cbz, &cbz), None, "not UTF-8");

        let padding = format!("<!--{}-->", "x".repeat(MAX_BYTES as usize));
        let oversized = format!("{padding}{}", comic_info("YesAndRightToLeft"));
        assert_eq!(in_cbz(&dir, "ComicInfo.xml", &oversized), None, "in a CBZ");
        dir.write("big/001.jpg", b"page");
        dir.write("big/ComicInfo.xml", oversized.as_bytes());
        assert_eq!(
            reading_direction(&BookFormat::ImageComic, &dir.path().join("big")),
            None,
            "in a folder"
        );
    }

    #[test]
    fn other_formats_and_missing_books_state_none() {
        let dir = TempDir::new();
        let pdf = dir.write("book.pdf", b"%PDF-1.7");
        for format in [BookFormat::Pdf, BookFormat::Epub, BookFormat::None] {
            assert_eq!(reading_direction(&format, &pdf), None);
        }
        assert_eq!(
            reading_direction(&BookFormat::Cbz, &dir.path().join("gone.cbz")),
            None
        );
        assert_eq!(
            reading_direction(&BookFormat::ImageComic, &dir.path().join("gone")),
            None
        );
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
            writers(&BookFormat::Cbz, &cbz),
            Some(vec!["Mike Mignola".to_string(), " John Arcudi".to_string()])
        );
        assert_eq!(
            writers(&BookFormat::ImageComic, &dir.path().join("folder")),
            Some(vec!["Tom & Jerry".to_string()])
        );
    }

    #[test]
    fn a_book_without_a_writer_or_comic_info_names_none_and_another_format_is_not_read() {
        let dir = TempDir::new();
        let without_writer = dir.write_cbz(
            "a.cbz",
            &[
                ("001.jpg", b"page"),
                ("ComicInfo.xml", comic_info("No").as_bytes()),
            ],
        );
        let without_info = dir.write_cbz("b.cbz", &[("001.jpg", b"page")]);
        let nested = dir.write_cbz(
            "c.cbz",
            &[(
                "ComicInfo.xml",
                b"<ComicInfo><Pages><Writer>Not here</Writer></Pages></ComicInfo>".as_slice(),
            )],
        );
        let broken = dir.write("d.cbz", b"not an archive");

        for book in [&without_writer, &without_info, &nested] {
            assert_eq!(writers(&BookFormat::Cbz, book), Some(vec![]), "{book:?}");
        }
        assert_eq!(writers(&BookFormat::Cbz, &broken), None);
        assert_eq!(writers(&BookFormat::Pdf, &without_writer), Some(vec![]));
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
        let broken = dir.write("broken.cbz", b"not an archive");

        assert_eq!(
            summary(&BookFormat::Cbz, &cbz).as_deref(),
            Some("Alana & Marko flee.")
        );
        assert_eq!(
            summary(&BookFormat::ImageComic, &dir.path().join("folder")).as_deref(),
            Some("<p>A war.</p>")
        );
        assert_eq!(summary(&BookFormat::Cbz, &silent), None);
        assert_eq!(summary(&BookFormat::Cbz, &broken), None);
        assert_eq!(
            summary(&BookFormat::Pdf, &cbz),
            None,
            "another format isn't read"
        );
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
        let broken = dir.write("broken.cbz", b"not an archive");

        assert_eq!(
            title(&BookFormat::Cbz, &cbz).as_deref(),
            Some("Lights & Out")
        );
        assert_eq!(
            title(&BookFormat::ImageComic, &dir.path().join("folder")).as_deref(),
            Some("The <b>Long</b> Night")
        );
        for book in [&series_only, &nested, &broken] {
            assert_eq!(title(&BookFormat::Cbz, book), None, "{book:?}");
        }
        assert_eq!(
            title(&BookFormat::Epub, &cbz),
            None,
            "another format isn't read"
        );
    }
}
