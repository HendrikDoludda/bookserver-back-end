//! What every module's browse lists share: which way an order runs, the page a request asks for,
//! and how names and titles fold, sort and file under the A–Z bar.

use std::cmp::Ordering;

use serde::Deserialize;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

use crate::error_types::AppErrors;

/// The most entries a page holds.
// Many screens of covers in one answer, while a page of series with long descriptions stays under
// a megabyte.
pub const MAX_PAGE: u32 = 500;

/// Which way a list's order runs, as its `direction` names it: `asc` from the front — A to Z, the
/// oldest, the smallest — `desc` from the back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    Asc,
    Desc,
}

/// The part of a list a request asks for: from `offset` on, at most `limit` entries — every one
/// without a limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    offset: usize,
    limit: Option<usize>,
}

impl Page {
    /// The page `limit` and `offset` name; 400 `invalid_request` for a limit of 0 or over
    /// [`MAX_PAGE`].
    pub fn new(limit: Option<u32>, offset: Option<u32>) -> Result<Self, AppErrors> {
        if limit.is_some_and(|limit| !(1..=MAX_PAGE).contains(&limit)) {
            return Err(AppErrors::InvalidRequest);
        }
        Ok(Page {
            offset: offset.unwrap_or(0) as usize,
            limit: limit.map(|limit| limit as usize),
        })
    }

    /// The entries of `items` on this page, in their order.
    pub fn cut<T>(self, items: Vec<T>) -> Vec<T> {
        let from_offset = items.into_iter().skip(self.offset);
        match self.limit {
            Some(limit) => from_offset.take(limit).collect(),
            None => from_offset.collect(),
        }
    }
}

/// `text` as names and titles sort: lowercased, decomposed, its accents and other marks dropped —
/// "Über" sorts as "uber".
pub fn folded(text: &str) -> String {
    text.to_lowercase()
        .nfd()
        .filter(|character| !is_combining_mark(*character))
        .collect()
}

/// The letter the A–Z bar lists `name` under: `A` to `Z` by its folded first character, `#` for
/// anything else — a digit, a sign, another script.
pub fn initial(name: &str) -> char {
    initial_of_folded(&folded(name))
}

/// [`initial`] of a name [`folded`] already.
pub fn initial_of_folded(folded: &str) -> char {
    match folded.chars().next() {
        Some(letter @ 'a'..='z') => letter.to_ascii_uppercase(),
        _ => '#',
    }
}

/// How a name sorts: the names under `#` first, then by the folded name; `id` puts equal names in
/// one order.
pub fn name_order(name: &str, id: i64) -> (bool, String, i64) {
    let folded = folded(name);
    (initial_of_folded(&folded) != '#', folded, id)
}

/// A sort key read in `direction`: [`SortDirection::Desc`] puts the largest first.
#[derive(PartialEq, Eq)]
pub struct Directed<K> {
    pub key: K,
    pub direction: SortDirection,
}

impl<K: Ord> Ord for Directed<K> {
    fn cmp(&self, other: &Self) -> Ordering {
        match self.direction {
            SortDirection::Asc => self.key.cmp(&other.key),
            SortDirection::Desc => other.key.cmp(&self.key),
        }
    }
}

impl<K: Ord> PartialOrd for Directed<K> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_folds_its_case_and_its_accents_away() {
        assert_eq!(folded("Über Alles"), "uber alles");
        assert_eq!(folded("ÉLAN"), "elan");
        assert_eq!(folded("Ōkami"), "okami");
        // As older macOS disks store it: the "U" and its mark apart.
        assert_eq!(folded("U\u{308}ber"), "uber");
        assert_eq!(folded("İstanbul"), "istanbul");
        assert_eq!(folded("Straße"), "straße");
    }

    #[test]
    fn a_name_is_listed_under_its_folded_first_letter_or_else_under_hash() {
        for (name, letter) in [
            ("Berserk", 'B'),
            ("berserk", 'B'),
            ("Über Alles", 'U'),
            ("élan", 'E'),
            ("20th Century Boys", '#'),
            (".hack//Sign", '#'),
            ("ベルセルク", '#'),
            ("", '#'),
        ] {
            assert_eq!(initial(name), letter, "{name}");
        }
    }

    #[test]
    fn by_name_order_the_hash_names_come_first_then_folded_names_then_ids() {
        let mut names = [
            name_order("Zelda", 1),
            name_order("Über Alles", 2),
            name_order("apfel", 3),
            name_order("20th Century Boys", 4),
            name_order("APFEL", 0),
        ];
        names.sort();

        let ids: Vec<i64> = names.iter().map(|(_, _, id)| *id).collect();
        assert_eq!(ids, [4, 0, 3, 2, 1]);
    }

    #[test]
    fn a_directed_key_runs_either_way() {
        let mut keys = [2, 3, 1].map(|key| Directed {
            key,
            direction: SortDirection::Desc,
        });
        keys.sort();
        assert_eq!(keys.map(|one| one.key), [3, 2, 1]);
        let mut keys = [2, 3, 1].map(|key| Directed {
            key,
            direction: SortDirection::Asc,
        });
        keys.sort();
        assert_eq!(keys.map(|one| one.key), [1, 2, 3]);
    }

    #[test]
    fn a_page_holds_at_most_its_limit_from_its_offset_on() {
        let cut = |limit, offset| {
            Page::new(limit, offset)
                .unwrap()
                .cut(vec!['a', 'b', 'c', 'd'])
        };

        assert_eq!(cut(None, None), ['a', 'b', 'c', 'd']);
        assert_eq!(cut(Some(2), None), ['a', 'b']);
        assert_eq!(cut(Some(2), Some(1)), ['b', 'c']);
        assert_eq!(cut(Some(2), Some(3)), ['d']);
        assert_eq!(cut(None, Some(2)), ['c', 'd']);
        assert_eq!(cut(Some(MAX_PAGE), None), ['a', 'b', 'c', 'd']);
        assert!(cut(Some(2), Some(9)).is_empty());
    }

    #[test]
    fn a_page_of_nothing_or_of_more_than_max_page_is_refused() {
        for limit in [0, MAX_PAGE + 1, u32::MAX] {
            assert!(
                matches!(Page::new(Some(limit), None), Err(AppErrors::InvalidRequest)),
                "{limit}"
            );
        }
    }
}
