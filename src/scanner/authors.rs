//! A book's author as its file names it: an EPUB's package document, or a CBZ's or an image
//! folder's `ComicInfo.xml`. A PDF's isn't read.

use std::path::Path;

use crate::{
    models::BookFormat,
    scanner::{comic_info, epub_package},
};

/// A file can name hundreds of contributors; past ten they are no longer a book's authors.
const MOST_AUTHORS: usize = 10;

/// Far longer than a name gets: anything beyond is no name.
const MAX_NAME_CHARS: usize = 200;

/// The authors the file at `path`, a book of `format`, names: joined with ", ", each once; `None`
/// when it names none, or its format isn't read.
pub fn in_file(format: &BookFormat, path: &Path) -> Option<String> {
    let names = match format {
        BookFormat::Epub => epub_package::creators(path)?,
        BookFormat::Cbz | BookFormat::ImageComic => comic_info::writers(format, path)?,
        // A PDF's Author field is as often whoever saved or exported the file.
        BookFormat::Pdf | BookFormat::None => return None,
    };
    joined(names)
}

/// `names` tidied — whitespace collapsed, blanks and overlong ones left out — each once, at most
/// `MOST_AUTHORS`, joined with ", ".
fn joined(names: Vec<String>) -> Option<String> {
    let mut kept: Vec<String> = Vec::new();
    for name in names {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() || name.chars().count() > MAX_NAME_CHARS || kept.contains(&name) {
            continue;
        }
        kept.push(name);
        if kept.len() == MOST_AUTHORS {
            break;
        }
    }
    (!kept.is_empty()).then(|| kept.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{package_document, TempDir};

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn names_are_tidied_kept_once_and_joined() {
        assert_eq!(
            joined(names(&[
                " Mike  Mignola ",
                "John\nArcudi",
                "Mike Mignola",
                "",
                "  "
            ]))
            .as_deref(),
            Some("Mike Mignola, John Arcudi")
        );
        assert_eq!(joined(vec![]), None);
        assert_eq!(joined(names(&[" ", "\t"])), None);
    }

    #[test]
    fn at_most_ten_names_of_at_most_200_characters_are_kept() {
        let many: Vec<String> = (1..=12).map(|number| format!("Writer {number}")).collect();
        assert_eq!(
            joined(many.clone()).unwrap(),
            many[..10].join(", "),
            "past ten they are no longer authors"
        );
        let long = "x".repeat(MAX_NAME_CHARS + 1);
        let longest = "y".repeat(MAX_NAME_CHARS);
        assert_eq!(
            joined(vec![long, longest.clone()]).as_deref(),
            Some(longest.as_str())
        );
    }

    #[test]
    fn an_epub_and_a_cbz_name_their_authors_and_a_pdf_none() {
        let dir = TempDir::new();
        let epub = dir.write_epub(
            "bell-jar.epub",
            "content.opf",
            &package_document("<dc:creator>Sylvia Plath</dc:creator>", ""),
            &[],
        );
        let cbz = dir.write_cbz(
            "hellboy.cbz",
            &[(
                "ComicInfo.xml",
                b"<ComicInfo><Writer>Mike Mignola,John Arcudi</Writer></ComicInfo>".as_slice(),
            )],
        );
        let pdf = dir.write("article.pdf", b"%PDF-1.4 /Author (Whoever saved it)");

        assert_eq!(
            in_file(&BookFormat::Epub, &epub).as_deref(),
            Some("Sylvia Plath")
        );
        assert_eq!(
            in_file(&BookFormat::Cbz, &cbz).as_deref(),
            Some("Mike Mignola, John Arcudi")
        );
        assert_eq!(in_file(&BookFormat::Pdf, &pdf), None);
        assert_eq!(in_file(&BookFormat::Epub, &pdf), None, "unreadable");
    }
}
