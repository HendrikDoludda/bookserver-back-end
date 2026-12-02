//! A book's title as its file states it: an EPUB's package document, or a CBZ's or an image
//! folder's `ComicInfo.xml`. A PDF's isn't read.

use std::path::Path;

use crate::{
    metadata::plain_text::plain_text,
    models::BookFormat,
    scanner::{comic_info, epub_package},
};

/// Far longer than a book's title gets; a file stating more holds something else there.
const MAX_TITLE_CHARS: usize = 500;

/// The title the file at `path`, a book of `format`, states, as plain text on one line — HTML tags
/// and entities gone, each run of whitespace one space — cut to `MAX_TITLE_CHARS`; `None` when it
/// states none, or its format isn't read.
pub fn in_file(format: &BookFormat, path: &Path) -> Option<String> {
    let stated = match format {
        BookFormat::Epub => epub_package::title(path)?,
        BookFormat::Cbz | BookFormat::ImageComic => comic_info::title(format, path)?,
        // A PDF's Title field is as often the name of the document it was exported from.
        BookFormat::Pdf | BookFormat::None => return None,
    };
    let line = plain_text(&stated)?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    Some(match line.char_indices().nth(MAX_TITLE_CHARS) {
        Some((cut, _)) => line[..cut].trim_end().to_string(),
        None => line,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{package_document, TempDir};

    fn cbz_titled(dir: &TempDir, name: &str, title: &str) -> std::path::PathBuf {
        let comic_info = format!("<ComicInfo><Title>{title}</Title></ComicInfo>");
        dir.write_cbz(name, &[("ComicInfo.xml", comic_info.as_bytes())])
    }

    #[test]
    fn an_epub_a_cbz_and_an_image_folder_state_their_title_as_plain_text_and_a_pdf_none() {
        let dir = TempDir::new();
        let epub = dir.write_epub(
            "lantern keepers 1.epub",
            "content.opf",
            &package_document(
                "<dc:title>The Lantern Keepers, Volume 1: The First Wick</dc:title>",
                "",
            ),
            &[],
        );
        let cbz = cbz_titled(&dir, "moth patrol 1.cbz", "&lt;i&gt;Lights&lt;/i&gt; Out");
        dir.write("folder/001.jpg", b"page");
        dir.write(
            "folder/ComicInfo.xml",
            b"<ComicInfo><Title>The Long Night</Title></ComicInfo>",
        );
        let pdf = dir.write("article.pdf", b"%PDF-1.4 /Title (report-final-v2.docx)");

        assert_eq!(
            in_file(&BookFormat::Epub, &epub).as_deref(),
            Some("The Lantern Keepers, Volume 1: The First Wick")
        );
        assert_eq!(
            in_file(&BookFormat::Cbz, &cbz).as_deref(),
            Some("Lights Out")
        );
        assert_eq!(
            in_file(&BookFormat::ImageComic, &dir.path().join("folder")).as_deref(),
            Some("The Long Night")
        );
        assert_eq!(in_file(&BookFormat::Pdf, &pdf), None);
        assert_eq!(in_file(&BookFormat::Epub, &pdf), None, "unreadable");
    }

    #[test]
    fn a_title_on_several_lines_is_one_and_a_blank_one_is_none() {
        let dir = TempDir::new();
        let lines = cbz_titled(
            &dir,
            "lines.cbz",
            "  The Long\n  Night&lt;br/&gt;Part\tTwo  ",
        );
        let blank = cbz_titled(&dir, "blank.cbz", " &lt;br/&gt; &#32; ");

        assert_eq!(
            in_file(&BookFormat::Cbz, &lines).as_deref(),
            Some("The Long Night Part Two")
        );
        assert_eq!(in_file(&BookFormat::Cbz, &blank), None);
    }

    #[test]
    fn a_long_title_is_cut_to_500_characters() {
        let dir = TempDir::new();
        let long = format!("{}ü tail", "a".repeat(MAX_TITLE_CHARS - 1));
        let cbz = cbz_titled(&dir, "long.cbz", &long);

        let cut = in_file(&BookFormat::Cbz, &cbz).unwrap();

        assert_eq!(cut.chars().count(), MAX_TITLE_CHARS);
        assert!(cut.ends_with('ü'), "cut at a character, not inside one");
    }
}
