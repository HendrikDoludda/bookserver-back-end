//! Text with looks as Word and PowerPoint files share it: a paragraph's pieces, and which letters
//! of an edited one were there before.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use similar::{capture_diff_slices_deadline, Algorithm, DiffOp};

/// How long one comparison takes at most: past it the rest counts as changed, which keeps the text
/// right but may lose a font.
const DIFF_LIMIT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Span {
    Text(TextSpan),
    Kept(Kept),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextSpan {
    pub text: String,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
}

/// Something the app shows but doesn't edit.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Kept {
    /// Its number among all of the document's, counted from 0 in reading order.
    pub kept: usize,
    #[serde(default)]
    pub kind: KeptKind,
    #[serde(default)]
    pub text: String,
}

// A device sends back the number alone; the rest is for showing it.
impl PartialEq for Kept {
    fn eq(&self, other: &Self) -> bool {
        self.kept == other.kept
    }
}

impl Eq for Kept {}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeptKind {
    Table,
    Picture,
    Link,
    Field,
    Note,
    LineBreak,
    PageBreak,
    Change,
    #[default]
    #[serde(other)]
    Other,
}

/// `spans` with neighbouring pieces of one look joined and empty ones left out, so that two
/// paragraphs that look the same are equal.
pub fn tidied(spans: Vec<Span>) -> Vec<Span> {
    let mut joined: Vec<Span> = Vec::with_capacity(spans.len());
    for span in spans {
        match (joined.last_mut(), span) {
            (_, Span::Text(new)) if new.text.is_empty() => {}
            (Some(Span::Text(last)), Span::Text(new))
                if (last.bold, last.italic) == (new.bold, new.italic) =>
            {
                last.text.push_str(&new.text);
            }
            (_, span) => joined.push(span),
        }
    }
    joined
}

/// Whether XML can hold `character`, and a paragraph too: a line break would be another paragraph.
pub fn is_allowed(character: char) -> bool {
    character == '\t' || (character >= ' ' && !matches!(character, '\u{fffe}' | '\u{ffff}'))
}

pub fn compare<T: std::hash::Hash + Eq + Ord>(old: &[T], new: &[T]) -> Vec<DiffOp> {
    let deadline = Some(Instant::now() + DIFF_LIMIT);
    capture_diff_slices_deadline(Algorithm::Myers, old, new, deadline)
}

/// The place among `old` of each of `new` that was there before.
pub fn stayed<T: std::hash::Hash + Eq + Ord>(old: &[T], new: &[T]) -> Vec<Option<usize>> {
    let mut was = vec![None; new.len()];
    for step in compare(old, new) {
        if let DiffOp::Equal {
            old_index,
            new_index,
            len,
        } = step
        {
            for offset in 0..len {
                was[new_index + offset] = Some(old_index + offset);
            }
        }
    }
    was
}

/// Puts `part` behind the last of `before` in `parts`: Office refuses a file with them out of order.
pub fn insert_after(parts: &mut Vec<(String, String)>, before: &[&str], part: (String, String)) {
    let at = parts
        .iter()
        .rposition(|(name, _)| before.contains(&name.as_str()))
        .map_or(0, |last| last + 1);
    parts.insert(at, part);
}
