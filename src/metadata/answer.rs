//! Reading a provider's JSON answer: lists that may be `null` or hold `null`s, texts that may be
//! blank, names that may repeat.

use serde::{Deserialize, Deserializer};

/// A list that may be `null` itself and hold `null`s: the items that are there.
pub fn items<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    let list: Option<Vec<Option<T>>> = Option::deserialize(deserializer)?;
    Ok(list.into_iter().flatten().flatten().collect())
}

/// `text` trimmed; `None` when nothing is left.
pub fn trimmed(text: String) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// Adds `item` to `list` unless it is there already.
pub fn push_new(list: &mut Vec<String>, item: String) {
    if !list.contains(&item) {
        list.push(item);
    }
}

/// The whole number `text` writes in digits alone, leading zeros allowed: "012" is 12. `None` for
/// any other text — "1.5", "1A", "½", "Annual 1" — so an issue numbered so matches no volume.
pub fn whole_number(text: &str) -> Option<i64> {
    let digits = text.trim();
    // Nine digits always fit an i64, and no series runs to a billion issues.
    (1..=9).contains(&digits.len()).then_some(())?;
    digits
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| digits.parse().ok())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_number_is_digits_alone() {
        for (text, expected) in [
            ("12", Some(12)),
            (" 012 ", Some(12)),
            ("0", Some(0)),
            ("999999999", Some(999_999_999)),
            ("1000000000", None),
            ("1.5", None),
            ("1A", None),
            ("½", None),
            ("Annual 1", None),
            ("+3", None),
            ("-1", None),
            ("", None),
            ("  ", None),
        ] {
            assert_eq!(whole_number(text), expected, "{text:?}");
        }
    }
}
