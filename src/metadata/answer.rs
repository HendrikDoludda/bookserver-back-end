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
