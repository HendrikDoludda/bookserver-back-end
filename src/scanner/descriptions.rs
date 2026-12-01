//! A book's description as its file states it: an EPUB's package document, or a CBZ's or an image
//! folder's `ComicInfo.xml`. A PDF's isn't read.

use std::path::Path;

use crate::{
    metadata::plain_text::plain_text,
    models::BookFormat,
    scanner::{comic_info, epub_package},
};

/// A volume's summary runs to a few paragraphs; a file stating more holds something else there.
const MAX_DESCRIPTION_CHARS: usize = 10_000;

/// What the file at `path`, a book of `format`, states the book is about, as plain text — HTML
/// tags and entities gone — cut to `MAX_DESCRIPTION_CHARS`; `None` when it states nothing, or its
/// format isn't read.
pub fn in_file(format: &BookFormat, path: &Path) -> Option<String> {
    let stated = match format {
        BookFormat::Epub => epub_package::description(path)?,
        BookFormat::Cbz | BookFormat::ImageComic => comic_info::summary(format, path)?,
        // A PDF has no field for one: its Subject is as often a category or a file's purpose.
        BookFormat::Pdf | BookFormat::None => return None,
    };
    let text = plain_text(&stated)?;
    Some(match text.char_indices().nth(MAX_DESCRIPTION_CHARS) {
        Some((cut, _)) => text[..cut].trim_end().to_string(),
        None => text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{package_document, TempDir};

    #[test]
    fn an_epub_and_a_cbz_state_their_description_as_plain_text_and_a_pdf_none() {
        let dir = TempDir::new();
        let epub = dir.write_epub(
            "dune.epub",
            "content.opf",
            &package_document(
                "<dc:description>&lt;p&gt;Paul &amp;amp; the &lt;b&gt;spice&lt;/b&gt;.&lt;/p&gt;</dc:description>",
                "",
            ),
            &[],
        );
        let cbz = dir.write_cbz(
            "saga.cbz",
            &[(
                "ComicInfo.xml",
                b"<ComicInfo><Summary>  Alana and Marko flee.  </Summary></ComicInfo>".as_slice(),
            )],
        );
        let pdf = dir.write("article.pdf", b"%PDF-1.4 /Subject (Physics)");

        assert_eq!(
            in_file(&BookFormat::Epub, &epub).as_deref(),
            Some("Paul & the spice.")
        );
        assert_eq!(
            in_file(&BookFormat::Cbz, &cbz).as_deref(),
            Some("Alana and Marko flee.")
        );
        assert_eq!(in_file(&BookFormat::Pdf, &pdf), None);
        assert_eq!(in_file(&BookFormat::Epub, &pdf), None, "unreadable");
    }

    #[test]
    fn a_blank_description_is_none_and_a_long_one_is_cut_to_10_000_characters() {
        let dir = TempDir::new();
        let blank = dir.write_cbz(
            "blank.cbz",
            &[(
                "ComicInfo.xml",
                b"<ComicInfo><Summary> <br/> </Summary></ComicInfo>".as_slice(),
            )],
        );
        let long = format!(
            "<ComicInfo><Summary>{}ü tail</Summary></ComicInfo>",
            "a".repeat(MAX_DESCRIPTION_CHARS - 1)
        );
        let long = dir.write_cbz("long.cbz", &[("ComicInfo.xml", long.as_bytes())]);

        assert_eq!(in_file(&BookFormat::Cbz, &blank), None);
        let cut = in_file(&BookFormat::Cbz, &long).unwrap();
        assert_eq!(cut.chars().count(), MAX_DESCRIPTION_CHARS);
        assert!(cut.ends_with('ü'), "cut at a character, not inside one");
    }
}
