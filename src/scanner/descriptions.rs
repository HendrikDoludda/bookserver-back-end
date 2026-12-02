//! A book's description as its file states it — an EPUB's `dc:description`, a ComicInfo.xml's
//! `<Summary>` — tidied for the catalog.

use crate::metadata::plain_text::plain_text;

/// A volume's summary runs to a few paragraphs; a file stating more holds something else there.
pub(crate) const MAX_DESCRIPTION_CHARS: usize = 10_000;

/// The description `stated`, as a file wrote it, as plain text — HTML tags and entities gone — cut
/// to `MAX_DESCRIPTION_CHARS`; `None` when nothing is left.
pub fn tidied(stated: &str) -> Option<String> {
    let text = plain_text(stated)?;
    Some(match text.char_indices().nth(MAX_DESCRIPTION_CHARS) {
        Some((cut, _)) => text[..cut].trim_end().to_string(),
        None => text,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_description_is_plain_text() {
        assert_eq!(
            tidied("<p>Paul &amp; the <b>spice</b>.</p>").as_deref(),
            Some("Paul & the spice.")
        );
        assert_eq!(
            tidied("  Alana and Marko flee.  ").as_deref(),
            Some("Alana and Marko flee.")
        );
    }

    #[test]
    fn a_blank_description_is_none_and_a_long_one_is_cut_to_10_000_characters() {
        let long = format!("{}ü tail", "a".repeat(MAX_DESCRIPTION_CHARS - 1));

        assert_eq!(tidied(" <br/> "), None);
        let cut = tidied(&long).unwrap();
        assert_eq!(cut.chars().count(), MAX_DESCRIPTION_CHARS);
        assert!(cut.ends_with('ü'), "cut at a character, not inside one");
    }
}
