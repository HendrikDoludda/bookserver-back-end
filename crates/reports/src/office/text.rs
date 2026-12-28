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
    #[serde(flatten)]
    pub look: TextLook,
}

/// How a piece of text looks; `None` where that is left to its style. PowerPoint's has bold and
/// italic alone, always said.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextLook {
    #[serde(default)]
    pub bold: Option<bool>,
    #[serde(default)]
    pub italic: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub underline: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strikethrough: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Paint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub highlight: Option<Paint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    /// Its size, in half points as Word counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub half_points: Option<u16>,
}

impl TextLook {
    /// Bold and italic alone, on or off: all that PowerPoint texts and apps before API version 27
    /// know.
    pub fn emphasis(&self) -> TextLook {
        TextLook {
            bold: Some(self.is_bold()),
            italic: Some(self.is_italic()),
            ..TextLook::default()
        }
    }

    pub fn is_bold(&self) -> bool {
        self.bold == Some(true)
    }

    pub fn is_italic(&self) -> bool {
        self.italic == Some(true)
    }

    /// It with what it leaves open as `under` has it.
    pub fn over(self, under: &TextLook) -> TextLook {
        TextLook {
            bold: self.bold.or(under.bold),
            italic: self.italic.or(under.italic),
            underline: self.underline.or(under.underline),
            strikethrough: self.strikethrough.or(under.strikethrough),
            color: self.color.or(under.color),
            highlight: self.highlight.or(under.highlight),
            font: self.font.or_else(|| under.font.clone()),
            half_points: self.half_points.or(under.half_points),
        }
    }
}

/// A colour as `#rrggbb`, or `none` for the plain one whatever the style says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Paint {
    None,
    Rgb(u32),
}

impl Paint {
    /// The colour `hex`, six digits; `None` for anything else.
    pub fn of_hex(hex: &str) -> Option<Paint> {
        let is_hex = hex.len() == 6 && hex.bytes().all(|digit| digit.is_ascii_hexdigit());
        let value = u32::from_str_radix(hex, 16).ok().filter(|_| is_hex)?;
        Some(Paint::Rgb(value))
    }
}

impl TryFrom<String> for Paint {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Paint, Self::Error> {
        match text.strip_prefix('#') {
            Some(hex) => Paint::of_hex(hex),
            None => (text == "none").then_some(Paint::None),
        }
        .ok_or("a colour is #rrggbb or none")
    }
}

impl From<Paint> for String {
    fn from(paint: Paint) -> String {
        match paint {
            Paint::None => "none".to_string(),
            Paint::Rgb(value) => format!("#{value:06x}"),
        }
    }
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
            (Some(Span::Text(last)), Span::Text(new)) if last.look == new.look => {
                last.text.push_str(&new.text);
            }
            (_, span) => joined.push(span),
        }
    }
    joined
}

/// `spans` with bold and italic as their only looks: see [`TextLook::emphasis`].
pub fn emphasis_only(mut spans: Vec<Span>) -> Vec<Span> {
    for span in &mut spans {
        if let Span::Text(text) = span {
            text.look = text.look.emphasis();
        }
    }
    spans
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
