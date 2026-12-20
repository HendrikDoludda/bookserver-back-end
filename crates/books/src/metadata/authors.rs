//! Who a series' books are written by, as names compared word for word: what tells two entries of
//! one title apart.

use std::collections::BTreeSet;

use rusqlite::Connection;

use crate::{
    book_models::{BookMetadata, UNKNOWN_AUTHOR},
    database_related_scripts::db_books,
    scanner::folder_scanner::match_key,
};
use bookserver_core::{db::Database, error_types::AppErrors};

/// The names the series' books are written by, each as the set of its words: a book's whole author
/// and each of its comma-separated parts, without `Unknown Author`.
pub(super) fn written_by(
    conn: &Connection,
    series_id: i64,
) -> Result<Vec<BTreeSet<String>>, AppErrors> {
    let book_ids = db_books::books_in_series(conn, series_id)?;
    let mut names = Vec::new();
    for book in Database::get_entries_batch_with_connection::<BookMetadata>(conn, &book_ids)? {
        let author = book.data.author;
        if author == UNKNOWN_AUTHOR {
            continue;
        }
        for name in std::iter::once(author.as_str()).chain(author.split(',')) {
            let name = words(name);
            if !name.is_empty() && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    Ok(names)
}

/// A name as the set of its words — lowercased and composed as a match key, split at whatever
/// isn't a letter or a digit — so "Scott F. Fitzgerald" and "Fitzgerald, F. Scott" are one.
pub(super) fn words(name: &str) -> BTreeSet<String> {
    match_key(name)
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_string)
        .collect()
}

/// Whether `author` holds every word of `name`, as "幸村誠 (Makoto Yukimura)" holds "Makoto
/// Yukimura".
pub(super) fn holds(author: &str, name: &BTreeSet<String>) -> bool {
    !name.is_empty() && name.is_subset(&words(author))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_the_same_in_any_order_case_or_punctuation_and_another_name_is_not() {
        let fitzgerald = words("F. Scott Fitzgerald");
        for same in [
            "Scott F. Fitzgerald",
            "Fitzgerald, F. Scott",
            "  f scott FITZGERALD ",
        ] {
            assert_eq!(words(same), fitzgerald, "{same:?}");
        }
        for other in [
            "Zelda Fitzgerald",
            "Scott Fitzgerald",
            "F. Scott Fitzgerald Jr.",
        ] {
            assert_ne!(words(other), fitzgerald, "{other:?}");
        }
        assert!(words(" , . ").is_empty());
    }

    #[test]
    fn an_author_holds_a_name_whose_every_word_it_has_in_any_order_and_writing() {
        let yukimura = words("Makoto Yukimura");
        for holding in [
            "幸村誠 (Makoto Yukimura)",
            "Yukimura, Makoto",
            "MAKOTO YUKIMURA",
        ] {
            assert!(holds(holding, &yukimura), "{holding:?}");
        }
        for other in ["Makoto", "Makoto Shinkai", "Yukimura-Makotoya", ""] {
            assert!(!holds(other, &yukimura), "{other:?}");
        }
        assert!(
            !holds("Anyone", &BTreeSet::new()),
            "a name without words is no one's"
        );
    }
}
