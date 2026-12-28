//! What reports' routes read from a request and answer.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{
    excel::model::{Edits, SheetChange, SheetName, SheetView},
    office::ReadOnly,
    powerpoint::model::{Shape, Slide, TextChange},
    report_models::{LogEntry, Op, Report, ReportKind},
    word::blocks::{Block, ParagraphStyle},
};
use bookserver_core::data_models::scan_model::relative_path;

/// `POST …/items`: the report's title, and the folder it goes into by its path inside the
/// library's; that one itself when left out.
#[derive(Debug, Deserialize)]
pub struct NewReport {
    pub title: String,
    pub folder: Option<String>,
    #[serde(default)]
    pub kind: ReportKind,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ReportTitle {
    pub title: String,
}

/// A report as its library's list shows it to the caller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReportEntry {
    pub library_id: i64,
    pub kind: ReportKind,
    pub title: String,
    pub created_at: i64,
    pub updated_at: i64,
    /// Whether the caller may rename and delete it.
    pub can_manage: bool,
    /// Its file's path inside its library's folder, `/` between the names; `None` while it has none.
    pub file: Option<String>,
    /// Its file lacks edits because the last write failed.
    pub file_failed: bool,
}

impl ReportEntry {
    /// `root` is the folder of the report's library.
    pub fn new(report: Report, root: Option<&Path>, can_manage: bool) -> Self {
        ReportEntry {
            library_id: report.library_id,
            kind: report.kind(),
            title: report.title,
            created_at: report.created_at,
            updated_at: report.updated_at,
            can_manage,
            file: root
                .zip(report.file_path)
                .map(|(root, path)| relative_path(root, Path::new(&path))),
            file_failed: report.file_failed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LineEntry {
    pub id: String,
    pub text: String,
}

/// A report opened: its lines in order, as they are at `revision`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReportText {
    #[serde(flatten)]
    pub entry: ReportEntry,
    pub revision: i64,
    pub lines: Vec<LineEntry>,
}

/// A Word document opened, as its file is at `revision`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReportDocument {
    #[serde(flatten)]
    pub entry: ReportEntry,
    pub revision: i64,
    /// Why it can't be saved into; `None` when it can.
    pub read_only: Option<ReadOnly>,
    /// How wide its text is, in the unit of a table's columns.
    pub text_width: u32,
    pub blocks: Vec<Block>,
    /// The styles its paragraphs can have.
    pub styles: Vec<ParagraphStyle>,
}

/// An Excel file opened, as it is at `revision`, with one of its sheets.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReportWorkbook {
    #[serde(flatten)]
    pub entry: ReportEntry,
    pub revision: i64,
    /// Why it can't be saved into; `None` when it can.
    pub read_only: Option<ReadOnly>,
    pub sheets: Vec<SheetName>,
    /// Its author locked which sheets it has, and their names.
    pub sheets_locked: bool,
    pub sheet: SheetView,
}

/// What the formulas of the sheet `sheet` come to with changes that aren't saved.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReportResults {
    pub sheet: usize,
    pub results: Vec<CellResult>,
}

/// As the cell of a [`SheetView`] has them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CellResult {
    pub cell: String,
    pub shown: String,
    pub numeric: bool,
    pub outdated: bool,
}

/// Which sheet a device asks for, the first when left out, and the language its numbers show in.
#[derive(Debug, Default, Deserialize)]
pub struct SheetQuery {
    pub sheet: Option<usize>,
    pub language: Option<String>,
}

/// The cells changed in an Excel file as it was at `based_on`; the rest as [`SheetQuery`].
#[derive(Debug, Deserialize)]
pub struct EditedWorkbook {
    pub based_on: i64,
    #[serde(flatten)]
    pub edits: Edits,
    /// Never together with `edits`.
    #[serde(default)]
    pub sheet_change: Option<SheetChange>,
    pub sheet: Option<usize>,
    pub language: Option<String>,
}

/// A PowerPoint file opened, as it is at `revision`. Its slides' lengths are in points.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReportPresentation {
    #[serde(flatten)]
    pub entry: ReportEntry,
    pub revision: i64,
    /// Why it can't be saved into; `None` when it can.
    pub read_only: Option<ReadOnly>,
    pub width: f64,
    pub height: f64,
    /// The shapes that stand behind slides, named by their place here.
    pub backdrops: Vec<Vec<Shape>>,
    pub slides: Vec<ShownSlide>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShownSlide {
    /// What it stands on; `None` for a slide without its master's shapes.
    pub backdrop: Option<usize>,
    #[serde(flatten)]
    pub slide: Slide,
}

/// The texts changed in a PowerPoint file as it was at `based_on`.
#[derive(Debug, Deserialize)]
pub struct EditedPresentation {
    pub based_on: i64,
    pub changes: Vec<TextChange>,
}

#[derive(Debug, Deserialize)]
pub struct PictureQuery {
    /// The revision of the presentation that numbers the picture so.
    pub revision: i64,
}

/// All of a Word document's blocks, edited on the document as it was at `based_on`.
#[derive(Debug, Deserialize)]
pub struct EditedDocument {
    pub based_on: i64,
    pub blocks: Vec<Block>,
    /// Whether `blocks` say how all of the text looks. Without it they come from an app that knows
    /// bold, italic, headings and lists alone, and every other look stays as it is.
    #[serde(default)]
    pub looks: bool,
}

/// A device's edits, made on the report as it was at `based_on`.
#[derive(Debug, Deserialize)]
pub struct EditBatch {
    pub based_on: i64,
    pub ops: Vec<SentOp>,
}

/// One edit, under an id the device made up: sent again, it isn't applied again.
#[derive(Debug, Clone, Deserialize)]
pub struct SentOp {
    pub id: String,
    pub op: Op,
}

/// The report's revision after a batch, and the log from the batch's `based_on` on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BatchAnswer {
    pub revision: i64,
    /// The oldest first, and at most `MAX_ENTRIES`: a device that gets fewer than lead to
    /// `revision`, none among them when the log starts later, reads the report anew.
    pub ops: Vec<LogEntry>,
}

/// What a report's stream tells of it besides its text, as [`ReportEntry`] has it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReportState {
    pub title: String,
    pub file: Option<String>,
    pub file_failed: bool,
}

#[derive(Debug, Deserialize)]
pub struct EventsQuery {
    /// The revision the device has.
    pub after: i64,
}

/// A stretch of writing in a report's history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Version {
    /// Its last edit.
    pub revision: i64,
    /// When that was made, in unix seconds.
    pub created_at: i64,
}

/// A report's lines as they were at `revision`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VersionText {
    pub revision: i64,
    pub lines: Vec<LineEntry>,
}

#[derive(Debug, Deserialize)]
pub struct Restoration {
    pub revision: i64,
}
