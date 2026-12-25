//! A Word document as the app edits it: its paragraphs, and what is only kept in its place.

use serde::{Deserialize, Serialize};

pub const MAX_LEVEL: u8 = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Block {
    Paragraph(Paragraph),
    Kept(Kept),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Paragraph {
    /// 1 to 6.
    pub heading: Option<u8>,
    /// Always `None` for a heading, numbered or not.
    pub list: Option<List>,
    pub spans: Vec<Span>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct List {
    pub kind: ListKind,
    /// 0 for the outermost, at most [`MAX_LEVEL`].
    pub level: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListKind {
    Bullet,
    Number,
}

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

/// Why a document can only be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadOnly {
    /// Any change breaks its signature.
    Signed,
    /// Its author limited what may be changed.
    Protected,
    /// It is in the strict variant of the format.
    Strict,
}

impl Paragraph {
    /// It with neighbouring pieces of one look joined and empty ones left out, so that two
    /// paragraphs that look the same are equal.
    pub fn tidied(self) -> Paragraph {
        let mut spans: Vec<Span> = Vec::with_capacity(self.spans.len());
        for span in self.spans {
            match (spans.last_mut(), span) {
                (_, Span::Text(new)) if new.text.is_empty() => {}
                (Some(Span::Text(last)), Span::Text(new))
                    if (last.bold, last.italic) == (new.bold, new.italic) =>
                {
                    last.text.push_str(&new.text);
                }
                (_, span) => spans.push(span),
            }
        }
        Paragraph {
            heading: self.heading,
            list: self.list.filter(|_| self.heading.is_none()),
            spans,
        }
    }
}

impl Block {
    pub fn tidied(self) -> Block {
        match self {
            Block::Paragraph(paragraph) => Block::Paragraph(paragraph.tidied()),
            kept => kept,
        }
    }
}

/// `blocks` with what is kept in them numbered anew from 0, as a document of them alone has it.
pub fn renumbered(mut blocks: Vec<Block>) -> Vec<Block> {
    let mut next = 0;
    let mut number = |kept: &mut Kept| {
        kept.kept = next;
        next += 1;
    };
    for block in &mut blocks {
        match block {
            Block::Kept(kept) => number(kept),
            Block::Paragraph(paragraph) => {
                for span in &mut paragraph.spans {
                    if let Span::Kept(kept) = span {
                        number(kept);
                    }
                }
            }
        }
    }
    blocks
}
