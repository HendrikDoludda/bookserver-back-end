//! A Word document as the app edits it: its paragraphs, and what is only kept in its place.

use serde::{Deserialize, Serialize};

use crate::office::text::{emphasis_only, tidied};
pub use crate::office::text::{Kept, KeptKind, Span, TextLook, TextSpan};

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
    /// Its style's id; `None` for the document's default one.
    #[serde(default)]
    pub style: Option<String>,
    /// `None` where that is left to its style.
    #[serde(default)]
    pub alignment: Option<Alignment>,
    pub spans: Vec<Span>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Alignment {
    Left,
    Center,
    Right,
    Justify,
}

/// A style paragraphs can have, with all it makes of them, what it builds on included.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ParagraphStyle {
    pub id: String,
    /// As the file has it: Word shows those it brings along in the user's language.
    pub name: String,
    /// Whether paragraphs that name no style have this one.
    pub is_default: bool,
    /// 1 to 6.
    pub heading: Option<u8>,
    pub list: Option<List>,
    /// The style of the paragraph Enter begins after one of this; `None` for the same again.
    pub next: Option<String>,
    pub alignment: Option<Alignment>,
    #[serde(flatten)]
    pub look: TextLook,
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

impl Paragraph {
    /// It as any other that looks the same is: see [`tidied`].
    pub fn tidied(self) -> Paragraph {
        Paragraph {
            heading: self.heading,
            list: self.list.filter(|_| self.heading.is_none()),
            spans: tidied(self.spans),
            ..self
        }
    }

    /// It with no more than apps before API version 27 know of a paragraph.
    fn plain(self) -> Paragraph {
        Paragraph {
            style: None,
            alignment: None,
            spans: emphasis_only(self.spans),
            ..self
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

    pub fn plain(self) -> Block {
        match self {
            Block::Paragraph(paragraph) => Block::Paragraph(paragraph.plain()),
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
