//! What a typed search becomes for SQLite's full-text search: every module's search index is FTS5,
//! and nothing a user types may reach it as FTS5 syntax.

use crate::error_types::AppErrors;

/// As long as a name the server keeps may be, so any name is a search.
pub const MAX_QUERY_CHARS: usize = 200;

/// Every word must match, so more than these narrow a search to nothing anyway.
pub const MOST_WORDS: usize = 10;

/// The FTS5 expression `query` stands for, once trimmed: its first words holding a letter or a
/// digit, each in double quotes — a quote in it doubled — so nothing typed is FTS5 syntax, and
/// each with `*` after it, so a word typed in part finds the whole, but a number or a single
/// character, which match whole. `None` when no word is left; 400 `invalid_request` for a query of
/// no or more than [`MAX_QUERY_CHARS`] characters.
pub fn expression(query: &str) -> Result<Option<String>, AppErrors> {
    let query = query.trim();
    if !(1..=MAX_QUERY_CHARS).contains(&query.chars().count()) {
        return Err(AppErrors::InvalidRequest);
    }
    let words: Vec<String> = query
        .split_whitespace()
        .filter(|word| word.chars().any(char::is_alphanumeric))
        .take(MOST_WORDS)
        .map(|word| {
            let quoted = format!("\"{}\"", word.replace('"', "\"\""));
            let letters: Vec<char> = word.chars().filter(|c| c.is_alphanumeric()).collect();
            let whole = letters.len() == 1 || letters.iter().all(char::is_ascii_digit);
            if whole {
                quoted
            } else {
                format!("{quoted}*")
            }
        })
        .collect();
    Ok((!words.is_empty()).then(|| words.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(query: &str) -> Option<String> {
        expression(query).unwrap()
    }

    #[test]
    fn each_word_is_quoted_and_begun_but_a_number_or_a_single_character() {
        assert_eq!(words("harr pot").as_deref(), Some(r#""harr"* "pot"*"#));
        assert_eq!(
            words("one piece 100").as_deref(),
            Some(r#""one"* "piece"* "100""#)
        );
        assert_eq!(words("x #12 v12").as_deref(), Some(r##""x" "#12" "v12"*"##));
        assert_eq!(
            words(r#"say "hi""#).as_deref(),
            Some(r#""say"* """hi"""*"#),
            "a quote is doubled inside its word"
        );
    }

    #[test]
    fn words_without_a_letter_or_digit_go_and_ten_words_stay() {
        assert_eq!(words(" - & Berserk ").as_deref(), Some(r#""Berserk"*"#));
        assert_eq!(words("?! -- ..."), None);
        let twelve: Vec<String> = (1..=12).map(|number| format!("w{number}")).collect();
        let kept = words(&twelve.join(" ")).unwrap();
        assert_eq!(kept.split(' ').count(), MOST_WORDS);
        assert!(kept.ends_with(r#""w10"*"#), "{kept}");
    }

    #[test]
    fn a_query_of_no_or_too_many_characters_once_trimmed_is_refused() {
        let longest = "ü".repeat(MAX_QUERY_CHARS);
        assert!(
            expression(&format!("  {longest}  ")).is_ok(),
            "counted in characters, trimmed"
        );
        for query in [String::new(), "   ".into(), format!("{longest}a")] {
            assert!(
                matches!(expression(&query), Err(AppErrors::InvalidRequest)),
                "{query:?}"
            );
        }
    }
}
