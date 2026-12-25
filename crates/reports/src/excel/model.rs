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
#[derive(Debug, Clone, Deserialize)]
pub struct Change {
    /// The sheet's number, as [`SheetName`] has it.
    pub sheet: usize,
    pub cell: String,
    pub value: Option<Value>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Look {
    pub bold: bool,
    pub italic: bool,
    /// Of the text, as `#rrggbb`; `None` for the default, as `fill`.
    pub color: Option<String>,
    pub fill: Option<String>,
    /// `None` when it follows from the value.
    pub align: Option<Align>,
    pub format: FormatKind,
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

/// A cell that holds something, or has a colour.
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
