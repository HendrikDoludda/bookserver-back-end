//! A workbook as the app shows and edits it.

use serde::{Deserialize, Serialize};

fn is_false(value: &bool) -> bool {
    !value
}

/// What a cell holds, apart from how it shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Value {
    Empty,
    Text {
        text: String,
    },
    Number {
        number: f64,
        /// Typed with a `%`: it shows as one, even in a cell whose format doesn't.
        #[serde(default, skip_serializing_if = "is_false")]
        percent: bool,
    },
    /// As [`super::shown::date_of`] writes it.
    Date {
        date: String,
    },
    Bool {
        bool: bool,
    },
    /// Without the `=`.
    Formula {
        formula: String,
    },
    /// Such as `#N/A`; read, never taken.
    Error {
        error: String,
    },
}

/// What a device changed in one cell; what is left out stays.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Change {
    /// The sheet's number, as [`SheetName`] has it.
    pub sheet: usize,
    pub cell: String,
    pub value: Option<Value>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strikethrough: Option<bool>,
    /// In points, by halves.
    pub size: Option<f64>,
    pub color: Option<Paint>,
    pub fill: Option<Paint>,
    pub align: Option<AlignChoice>,
    pub vertical: Option<VerticalAlign>,
    pub wrap: Option<bool>,
    pub borders: Option<BorderChange>,
}

impl Change {
    pub fn is_only_borders(&self) -> bool {
        // Named one by one, so that a new field can't be forgotten here.
        let Change {
            sheet: _,
            cell: _,
            value: None,
            bold: None,
            italic: None,
            underline: None,
            strikethrough: None,
            size: None,
            color: None,
            fill: None,
            align: None,
            vertical: None,
            wrap: None,
            borders: _,
        } = self
        else {
            return false;
        };
        true
    }
}

/// The lines to give a cell's sides; what is left out stays.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Deserialize)]
pub struct BorderChange {
    pub left: Option<LineChoice>,
    pub right: Option<LineChoice>,
    pub top: Option<LineChoice>,
    pub bottom: Option<LineChoice>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineChoice {
    None,
    Thin,
    Thick,
}

/// A colour to give a cell: `#rrggbb`, or `none` for the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub enum Paint {
    None,
    Rgb(u32),
}

impl TryFrom<String> for Paint {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Paint, Self::Error> {
        if text == "none" {
            return Ok(Paint::None);
        }
        let digits = text.strip_prefix('#').filter(|digits| {
            digits.len() == 6 && digits.bytes().all(|digit| digit.is_ascii_hexdigit())
        });
        digits
            .and_then(|digits| u32::from_str_radix(digits, 16).ok())
            .map(Paint::Rgb)
            .ok_or("neither #rrggbb nor none")
    }
}

impl Paint {
    /// As a [`Look`] has it.
    pub fn shown(self) -> Option<String> {
        match self {
            Paint::None => None,
            Paint::Rgb(rgb) => Some(format!("#{rgb:06x}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlignChoice {
    /// It follows from the value.
    Auto,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SheetName {
    /// Its place among all of the workbook's, hidden ones counted.
    pub sheet: usize,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct SheetView {
    pub sheet: usize,
    /// Its author locked it: it can only be read.
    pub protected: bool,
    /// How many rows and columns stay in place as it scrolls.
    pub frozen_rows: u32,
    pub frozen_columns: u32,
    pub default_width: Option<f64>,
    /// Of the text, in points.
    pub default_size: f64,
    pub columns: Vec<Columns>,
    pub rows: Vec<Row>,
    /// Areas shown as the one cell at their top left, such as `A1:C1`.
    pub merged: Vec<String>,
    pub locked: Vec<Locked>,
    pub looks: Vec<Look>,
    pub cells: Vec<Cell>,
}

/// Columns of one width.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Columns {
    pub first: u32,
    pub last: u32,
    /// In characters; `None` for the default.
    pub width: Option<f64>,
    pub hidden: bool,
}

/// A row that isn't like the others.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    pub row: u32,
    /// In points; `None` for the default.
    pub height: Option<f64>,
    pub hidden: bool,
}

/// Cells that are shown but not edited.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Locked {
    pub area: String,
    pub why: Lock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Lock {
    /// One formula fills several cells.
    Array,
    /// The header or the totals of a table, which its definition repeats.
    Table,
    Pivot,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Look {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    /// In points; `None` for the sheet's `default_size`.
    pub size: Option<f64>,
    /// Of the text, as `#rrggbb`; `None` for the default, as `fill`.
    pub color: Option<String>,
    pub fill: Option<String>,
    /// `None` when it follows from the value.
    pub align: Option<Align>,
    pub vertical: VerticalAlign,
    /// A long text goes on in a new line instead of beyond the cell.
    pub wrap: bool,
    #[serde(skip_serializing_if = "Borders::is_none")]
    pub borders: Borders,
    pub format: FormatKind,
}

/// The lines at a cell's own sides; the cell beside it may have one at the same place.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Borders {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<Line>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right: Option<Line>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top: Option<Line>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bottom: Option<Line>,
}

impl Borders {
    pub fn is_none(&self) -> bool {
        *self == Borders::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Line {
    pub width: LineWidth,
    /// As `#rrggbb`; `None` for the default.
    pub color: Option<String>,
}

/// The nearest to Excel's kinds of lines, dashed and double ones among them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LineWidth {
    Thin,
    Medium,
    Thick,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerticalAlign {
    Top,
    Center,
    #[default]
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    Left,
    Center,
    Right,
}

/// What a typed number becomes in a cell of this format.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FormatKind {
    #[default]
    Number,
    Date,
    Percent,
    Text,
}

/// A cell that holds something, or has a look of its own.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Cell {
    pub cell: String,
    pub value: Value,
    /// Left out when it shows the text it holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shown: Option<String>,
    /// Its number in the sheet's `looks`.
    pub look: usize,
    /// It shows a number, which stands at the right.
    #[serde(skip_serializing_if = "is_false")]
    pub numeric: bool,
    /// Its result has to be worked out by a program that calculates.
    #[serde(skip_serializing_if = "is_false")]
    pub outdated: bool,
}
