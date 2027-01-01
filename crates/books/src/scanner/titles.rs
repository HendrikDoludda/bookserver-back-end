//! A book's title as its file states it — an EPUB's `dc:title`, a ComicInfo.xml's `<Title>` —
//! tidied for the catalog.

use bookserver_core::providers::plain_text::plain_text;

/// Far longer than a book's title gets; a file stating more holds something else there.
pub(crate) const MAX_TITLE_CHARS: usize = 500;

/// The title `stated`, as a file wrote it, as plain text on one line — HTML tags and entities gone,
/// each run of whitespace one space — cut to `MAX_TITLE_CHARS`; `None` when nothing is left.
pub fn tidied(stated: &str) -> Option<String> {
    let line = plain_text(stated)?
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

    #[test]
    fn a_title_is_plain_text_on_one_line_and_a_blank_one_is_none() {
        assert_eq!(
            tidied("The Lantern Keepers, Volume 1: The First Wick").as_deref(),
            Some("The Lantern Keepers, Volume 1: The First Wick")
        );
        assert_eq!(tidied("<i>Lights</i> Out").as_deref(), Some("Lights Out"));
        assert_eq!(
            tidied("  The Long\n  Night<br/>Part\tTwo  ").as_deref(),
            Some("The Long Night Part Two")
        );
        assert_eq!(tidied(" <br/> "), None);
        assert_eq!(tidied(""), None);
    }

    #[test]
    fn a_long_title_is_cut_to_500_characters() {
        let long = format!("{}ü tail", "a".repeat(MAX_TITLE_CHARS - 1));

        let cut = tidied(&long).unwrap();

        assert_eq!(cut.chars().count(), MAX_TITLE_CHARS);
        assert!(cut.ends_with('ü'), "cut at a character, not inside one");
    }
}
