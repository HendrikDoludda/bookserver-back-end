//! A Word document as the app edits it: its paragraphs, and what is only kept in its place.

use serde::{Deserialize, Serialize};

use crate::office::text::tidied;
pub use crate::office::text::{Kept, KeptKind, Span, TextSpan};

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

impl Paragraph {
    /// It as any other that looks the same is: see [`tidied`].
    pub fn tidied(self) -> Paragraph {
        Paragraph {
            heading: self.heading,
            list: self.list.filter(|_| self.heading.is_none()),
            spans: tidied(self.spans),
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
