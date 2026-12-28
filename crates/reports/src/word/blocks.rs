//! A Word document as the app edits it: its paragraphs, and what is only kept in its place.

use serde::{Deserialize, Serialize};

use crate::office::text::{emphasis_only, tidied};
pub use crate::office::text::{Kept, KeptKind, Paint, Span, TextLook, TextSpan};

pub const MAX_LEVEL: u8 = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Block {
    Paragraph(Paragraph),
    Kept(Kept),
    /// Sent as something kept, all that apps before API version 28 know a table as.
    #[serde(rename(serialize = "kept", deserialize = "table"))]
    Table(TableBlock),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TableBlock {
    /// Its number as [`Kept`] has it; `None` for a new one.
    #[serde(default)]
    pub kept: Option<usize>,
    #[serde(skip_deserializing, default = "table_kind")]
    pub kind: KeptKind,
    #[serde(default)]
    pub text: String,
    pub table: Table,
}

fn table_kind() -> KeptKind {
    KeptKind::Table
}

// As for `Kept`, `text` is for showing it alone.
impl PartialEq for TableBlock {
    fn eq(&self, other: &Self) -> bool {
        (self.kept, &self.table) == (other.kept, &other.table)
    }
}

impl Eq for TableBlock {}

/// A table whose cells can be edited. Its cells fill it without a gap.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Table {
    /// The width of each, in twentieths of a point as Word counts.
    pub columns: Vec<u32>,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    /// Its number in the document, from 0; `None` for a new one.
    #[serde(default)]
    pub row: Option<usize>,
    /// Those that begin in it: one a merged cell from above covers is left out.
    pub cells: Vec<Cell>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cell {
    /// Its number among the table's cells, from 0 in reading order; `None` for a new one.
    #[serde(default)]
    pub cell: Option<usize>,
    /// How many columns it covers, and how many rows.
    #[serde(default = "one")]
    pub columns: usize,
    #[serde(default = "one")]
    pub rows: usize,
    /// `None` where that is left to the table's style.
    #[serde(default)]
    pub fill: Option<Paint>,
    /// What is kept in them is numbered from 0 in each table. Never holds a [`Block::Table`].
    pub blocks: Vec<Block>,
}

fn one() -> usize {
    1
}

impl Table {
    pub fn cells(&self) -> impl Iterator<Item = &Cell> {
        self.rows.iter().flat_map(|row| &row.cells)
    }

    /// It with `change` made to what each of its cells holds.
    fn map(mut self, change: impl Fn(Block) -> Block) -> Table {
        for cell in self.rows.iter_mut().flat_map(|row| &mut row.cells) {
            let blocks = std::mem::take(&mut cell.blocks);
            cell.blocks = blocks.into_iter().map(&change).collect();
        }
        self
    }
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
    /// It with `change` made to every paragraph in it, those of a table's cells included.
    pub fn map(self, change: &impl Fn(Paragraph) -> Paragraph) -> Block {
        match self {
            Block::Paragraph(paragraph) => Block::Paragraph(change(paragraph)),
            Block::Table(block) => Block::Table(TableBlock {
                table: block.table.map(|inner| match inner {
                    Block::Paragraph(paragraph) => Block::Paragraph(change(paragraph)),
                    other => other,
                }),
                ..block
            }),
            kept => kept,
        }
    }

    pub fn tidied(self) -> Block {
        self.map(&Paragraph::tidied)
    }

    pub fn plain(self) -> Block {
        self.map(&Paragraph::plain)
    }
}

/// The paragraphs of `blocks`, those in tables included.
pub fn paragraphs(blocks: &[Block]) -> Vec<&Paragraph> {
    let mut found = Vec::new();
    for block in blocks {
        match block {
            Block::Paragraph(paragraph) => found.push(paragraph),
            Block::Table(block) => {
                for cell in block.table.cells() {
                    found.extend(cell.blocks.iter().filter_map(|block| match block {
                        Block::Paragraph(paragraph) => Some(paragraph),
                        _ => None,
                    }));
                }
            }
            Block::Kept(_) => {}
        }
    }
    found
}

/// `blocks` numbered anew from 0, tables' rows and cells too, as a document of them alone has it.
pub fn renumbered(mut blocks: Vec<Block>) -> Vec<Block> {
    let mut next = 0;
    let mut number = || {
        next += 1;
        next - 1
    };
    for block in &mut blocks {
        match block {
            Block::Kept(kept) => kept.kept = number(),
            Block::Paragraph(paragraph) => {
                for span in &mut paragraph.spans {
                    if let Span::Kept(kept) = span {
                        kept.kept = number();
                    }
                }
            }
            Block::Table(block) => {
                block.kept = Some(number());
                renumber_table(&mut block.table);
            }
        }
    }
    blocks
}

fn renumber_table(table: &mut Table) {
    for (number, row) in table.rows.iter_mut().enumerate() {
        row.row = Some(number);
    }
    let mut held = Vec::new();
    let cells = table.rows.iter_mut().flat_map(|row| &mut row.cells);
    for (number, cell) in cells.enumerate() {
        cell.cell = Some(number);
        held.push((cell.blocks.len(), std::mem::take(&mut cell.blocks)));
    }
    let (lengths, blocks): (Vec<usize>, Vec<Vec<Block>>) = held.into_iter().unzip();
    let mut blocks = renumbered(blocks.concat()).into_iter();
    let cells = table.rows.iter_mut().flat_map(|row| &mut row.cells);
    for (cell, length) in cells.zip(lengths) {
        cell.blocks = blocks.by_ref().take(length).collect();
    }
}
