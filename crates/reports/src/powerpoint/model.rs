//! A presentation as the app shows and edits it. Lengths are in points, colours are ARGB.

use serde::{Deserialize, Serialize};

use crate::office::text::{emphasis_only, tidied, Span};

/// The deepest a paragraph goes, the outermost level being 0.
pub const MAX_LEVEL: u8 = 8;

/// A paragraph as it is edited.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Paragraph {
    #[serde(default)]
    pub level: u8,
    pub spans: Vec<Span>,
}

impl Paragraph {
    pub fn tidied(self) -> Paragraph {
        Paragraph {
            level: self.level,
            spans: tidied(emphasis_only(self.spans)),
        }
    }
}

/// `paragraphs`, one text's, with what is kept in them numbered anew from 0.
pub fn renumbered(mut paragraphs: Vec<Paragraph>) -> Vec<Paragraph> {
    let spans = paragraphs.iter_mut().flat_map(|one| &mut one.spans);
    let kept = spans.filter_map(|span| match span {
        Span::Kept(kept) => Some(kept),
        Span::Text(_) => None,
    });
    for (number, kept) in kept.enumerate() {
        kept.kept = number;
    }
    paragraphs
}

/// All of a text's paragraphs, in place of those it had.
#[derive(Debug, Clone, Deserialize)]
pub struct TextChange {
    /// The slide, counted from 0.
    pub slide: usize,
    /// The number of the text among the slide's.
    pub text: usize,
    pub paragraphs: Vec<Paragraph>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Slide {
    /// Left out when the presentation is shown.
    pub hidden: bool,
    pub background: u32,
    pub background_picture: Option<usize>,
    /// The lowest first.
    pub shapes: Vec<Shape>,
    pub notes: Option<TextBox>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Shape {
    pub frame: Frame,
    pub form: Form,
    pub fill: Option<u32>,
    pub line: Option<Line>,
    /// Its number among the presentation's pictures.
    pub picture: Option<usize>,
    /// Whether the picture shows only a part of itself.
    pub cropped: bool,
    pub text: Option<TextBox>,
    pub table: Option<Table>,
    /// What it is, when the app can only name it.
    pub placeholder: Option<Placeholder>,
}

/// Where a shape is before it is turned around its middle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// Clockwise, in degrees.
    pub rotation: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    #[default]
    Rectangle,
    Rounded,
    Ellipse,
    /// From the upper left to the lower right.
    Falling,
    /// From the lower left to the upper right.
    Rising,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Line {
    pub color: u32,
    pub width: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Placeholder {
    Chart,
    Diagram,
    Picture,
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Table {
    pub columns: Vec<f64>,
    /// The least each row is high.
    pub rows: Vec<f64>,
    pub cells: Vec<Cell>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Cell {
    pub row: usize,
    pub column: usize,
    /// How many rows and columns it covers.
    pub rows: usize,
    pub columns: usize,
    pub fill: Option<u32>,
    pub text: TextBox,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TextBox {
    /// What a change names it by; `None` for one that isn't edited.
    pub number: Option<usize>,
    pub anchor: Anchor,
    /// Left, top, right and bottom.
    pub insets: [f64; 4],
    /// Whether its lines break at its sides.
    pub wraps: bool,
    pub paragraphs: Vec<ShownParagraph>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    #[default]
    Top,
    Middle,
    Bottom,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShownParagraph {
    pub level: u8,
    pub align: Align,
    /// How far in its text stands, and its first line from there.
    pub margin: f64,
    pub indent: f64,
    /// The room above it.
    pub before: f64,
    /// Its lines' height, 1 being single.
    pub line: f64,
    /// Its bullet or number.
    pub bullet: Option<String>,
    pub numbered: bool,
    /// The look of a text typed into it.
    pub look: Look,
    pub spans: Vec<ShownSpan>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Look {
    pub size: f64,
    pub color: u32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub underline: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShownSpan {
    #[serde(flatten)]
    pub span: Span,
    #[serde(flatten)]
    pub look: Look,
}

impl ShownParagraph {
    /// It as it is edited.
    pub fn plain(&self) -> Paragraph {
        Paragraph {
            level: self.level,
            spans: self.spans.iter().map(|shown| shown.span.clone()).collect(),
        }
        .tidied()
    }
}
