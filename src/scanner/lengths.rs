//! How long a flowing EPUB is in words: the text of its chapters, counted as word processors count
//! it — each run of text between spaces that holds a letter or a digit, and each Chinese or
//! Japanese character on its own, as those scripts put no spaces between words.

use quick_xml::{escape::resolve_predefined_entity, events::Event, Reader};

use crate::error_types::BookFileError;

/// The most of a book's chapters read in all, bounding the time one book can take: many times the
/// text of the longest novels.
pub(crate) const MAX_BOOK_TEXT_BYTES: u64 = 64 * 1024 * 1024;

/// Elements whose text a reader doesn't read as the book's: the document's head, its code, and the
/// reading aids of ruby text, which would count a Japanese word twice.
const UNREAD: [&[u8]; 5] = [b"head", b"script", b"style", b"rt", b"rp"];

/// Elements that set their text apart from what comes before and after, so a word ends at them.
const BLOCKS: [&[u8]; 35] = [
    b"address",
    b"article",
    b"aside",
    b"blockquote",
    b"body",
    b"br",
    b"caption",
    b"dd",
    b"div",
    b"dl",
    b"dt",
    b"figcaption",
    b"figure",
    b"footer",
    b"h1",
    b"h2",
    b"h3",
    b"h4",
    b"h5",
    b"h6",
    b"header",
    b"hr",
    b"li",
    b"main",
    b"nav",
    b"ol",
    b"p",
    b"pre",
    b"section",
    b"table",
    b"tbody",
    b"td",
    b"th",
    b"tr",
    b"ul",
];

/// The words of the XHTML document `xhtml`: its text outside the elements a reader doesn't read.
pub(crate) fn words_in_document(xhtml: &[u8]) -> Result<u64, BookFileError> {
    Ok(words_in(std::str::from_utf8(xhtml)?)?)
}

fn words_in(xhtml: &str) -> Result<u64, quick_xml::Error> {
    let mut reader = Reader::from_str(xhtml);
    // Chapters are often HTML with an XHTML name: an end tag that closes the wrong element must not
    // cost the book its count.
    reader.config_mut().check_end_names = false;
    let mut words = Words::default();
    // How many elements deep inside unread ones the reader is.
    let mut unread = 0usize;
    loop {
        match reader.read_event()? {
            Event::Start(element) => {
                let name = element.local_name();
                if UNREAD.contains(&name.as_ref()) {
                    unread += 1;
                } else if BLOCKS.contains(&name.as_ref()) {
                    words.end();
                }
            }
            Event::End(element) => {
                let name = element.local_name();
                if UNREAD.contains(&name.as_ref()) {
                    unread = unread.saturating_sub(1);
                } else if BLOCKS.contains(&name.as_ref()) {
                    words.end();
                }
            }
            Event::Empty(element) if BLOCKS.contains(&element.local_name().as_ref()) => words.end(),
            Event::Text(text) if unread == 0 => words.add(&text.decode()?),
            Event::CData(text) if unread == 0 => words.add(&text.decode()?),
            Event::GeneralRef(reference) if unread == 0 => {
                if let Some(character) = reference.resolve_char_ref()? {
                    words.add(character.encode_utf8(&mut [0; 4]));
                } else if let Some(entity) = resolve_predefined_entity(&reference.decode()?) {
                    words.add(entity);
                } else {
                    // XHTML's named entities, `&nbsp;` the most common, are mostly spaces.
                    words.end();
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    words.end();
    Ok(words.count)
}

/// Words counted so far, and whether the run of text being read holds a letter or a digit.
#[derive(Debug, Default)]
struct Words {
    count: u64,
    in_word: bool,
}

impl Words {
    fn add(&mut self, text: &str) {
        for character in text.chars() {
            if is_chinese_or_japanese(character) {
                self.end();
                self.count += 1;
            } else if character.is_whitespace() {
                self.end();
            } else if character.is_alphanumeric() {
                self.in_word = true;
            }
        }
    }

    /// The run of text ends: a word, when it held a letter or a digit.
    fn end(&mut self) {
        if self.in_word {
            self.count += 1;
            self.in_word = false;
        }
    }
}

/// A Chinese character or Japanese kana: a word of its own. Their punctuation is none.
fn is_chinese_or_japanese(character: char) -> bool {
    character.is_alphabetic()
        && matches!(
            character as u32,
            0x3040..=0x30FF       // Hiragana, Katakana
                | 0x31F0..=0x31FF // Katakana's phonetic extensions
                | 0x3400..=0x4DBF // CJK Unified Ideographs, extension A
                | 0x4E00..=0x9FFF // CJK Unified Ideographs
                | 0xF900..=0xFAFF // CJK Compatibility Ideographs
                | 0xFF66..=0xFF9F // Halfwidth Katakana
                | 0x20000..=0x3134F // CJK Unified Ideographs, extensions B to G
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(xhtml: &str) -> u64 {
        words_in_document(xhtml.as_bytes()).unwrap()
    }

    /// A chapter as EPUBs write one, its body holding `body`.
    fn chapter(body: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head><title>Chapter One: The Long Title</title>
<style>p {{ text-indent: 1em; }}</style>
<script>var counted = "not at all";</script></head>
<body>{body}</body>
</html>"#
        )
    }

    #[test]
    fn a_word_is_a_run_between_spaces_that_holds_a_letter_or_a_digit() {
        assert_eq!(
            words(&chapter("<p>It was 1925, and   the night—warm.</p>")),
            6
        );
        assert_eq!(words(&chapter("<p>Don't — stop … now!</p>")), 3);
        assert_eq!(words(&chapter("<p>* * *</p>")), 0);
        assert_eq!(words(&chapter("")), 0);
    }

    #[test]
    fn the_head_scripts_and_styles_are_not_the_books_text() {
        assert_eq!(words(&chapter("<p>Two words</p>")), 2);
        assert_eq!(
            words(&chapter(
                "<p>One</p><script>skip these words</script><style>.x{}</style>"
            )),
            1
        );
    }

    #[test]
    fn inline_markup_stays_inside_a_word_and_a_block_ends_it() {
        assert_eq!(words(&chapter("<p>Hel<b>lo</b> wor<i>ld</i></p>")), 2);
        assert_eq!(words(&chapter("<p>one</p><p>two</p><div>three</div>")), 3);
        assert_eq!(words(&chapter("<p>line<br/>break</p>")), 2);
        assert_eq!(words(&chapter("<ul><li>a</li><li>b</li></ul>")), 2);
    }

    #[test]
    fn entities_and_cdata_are_text_and_a_named_entity_a_space() {
        assert_eq!(words(&chapter("<p>Tom&amp;Jerry caf&#233;</p>")), 2);
        assert_eq!(words(&chapter("<p>no&nbsp;break</p>")), 2);
        assert_eq!(words(&chapter("<p><![CDATA[three more words]]></p>")), 3);
    }

    #[test]
    fn each_chinese_or_japanese_character_is_a_word_and_ruby_readings_are_not_counted() {
        assert_eq!(
            words(&chapter("<p>吾輩は猫である。</p>")),
            7,
            "the full stop is none"
        );
        assert_eq!(words(&chapter("<p>漢字とEnglish words</p>")), 5);
        assert_eq!(
            words(&chapter(
                "<p><ruby>漢<rp>(</rp><rt>かん</rt><rp>)</rp></ruby>字</p>"
            )),
            2
        );
        assert_eq!(
            words(&chapter("<p>한국어 문장</p>")),
            2,
            "Korean puts spaces"
        );
    }

    #[test]
    fn an_end_tag_closing_the_wrong_element_still_counts_and_broken_text_is_an_error() {
        assert_eq!(words(&chapter("<p>one <i>two</p> three")), 3);
        assert!(matches!(
            words_in_document(&[0xff, 0xfe, 0x3c, 0x00]),
            Err(BookFileError::NotUtf8(_))
        ));
        assert!(matches!(
            words_in_document(b"<p>unclosed <!-- comment"),
            Err(BookFileError::Xml(_))
        ));
    }
}
