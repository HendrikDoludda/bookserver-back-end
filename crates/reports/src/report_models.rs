//! A report, and what its log holds.

use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    pub library_id: i64,
    /// `None` once that account is deleted.
    pub created_by: Option<i64>,
    pub title: String,
    /// The revision of the last edit in its log; 0 for a report never written in.
    pub revision: i64,
    /// Unix seconds, as `updated_at`.
    pub created_at: i64,
    pub updated_at: i64,
    /// The revision its log starts after: what came before was dropped.
    pub history_start: i64,
    /// What its log takes up, as [`crate::database_related_scripts::db_reports`] counts it.
    pub history_bytes: i64,
    /// The folder its file lies in; `None`, as `file_path`, while its library has none.
    pub directory_id: Option<i64>,
    pub file_path: Option<String>,
    pub file: FileState,
    /// The revision its file holds.
    pub file_revision: i64,
    /// The hash and the revision of a write under way.
    pub pending: Option<(String, i64)>,
    /// The last write failed.
    pub file_failed: bool,
    pub form: TextForm,
}

/// What a report's file is, by its ending.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportKind {
    #[default]
    Markdown,
    Word,
    Excel,
    #[serde(rename = "powerpoint")]
    PowerPoint,
}

impl ReportKind {
    /// The kind of the file at `path`; `None` for one that is no report.
    pub fn of(path: &Path) -> Option<ReportKind> {
        let ending = path.extension()?.to_str()?.to_ascii_lowercase();
        match ending.as_str() {
            "md" | "markdown" => Some(ReportKind::Markdown),
            // Beside a document that is open, Office keeps a file of this name that says by whom.
            _ if path.file_name()?.to_str()?.starts_with("~$") => None,
            "docx" => Some(ReportKind::Word),
            "xlsx" => Some(ReportKind::Excel),
            "pptx" => Some(ReportKind::PowerPoint),
            _ => None,
        }
    }

    /// Whether the app makes new ones.
    pub fn starts_empty(self) -> bool {
        self != ReportKind::PowerPoint
    }

    pub fn ending(self) -> &'static str {
        match self {
            ReportKind::Markdown => "md",
            ReportKind::Word => "docx",
            ReportKind::Excel => "xlsx",
            ReportKind::PowerPoint => "pptx",
        }
    }

    pub fn media_type(self) -> &'static str {
        match self {
            ReportKind::Markdown => "text/markdown; charset=utf-8",
            ReportKind::Word => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            }
            ReportKind::Excel => {
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
            }
            ReportKind::PowerPoint => {
                "application/vnd.openxmlformats-officedocument.presentationml.presentation"
            }
        }
    }
}

impl Report {
    /// One without a file is Markdown: a document is nowhere but in its file.
    pub fn kind(&self) -> ReportKind {
        self.file_path
            .as_ref()
            .and_then(|path| ReportKind::of(Path::new(path)))
            .unwrap_or_default()
    }

    /// Whether its file lacks edits, or isn't there yet.
    pub fn waits_for_file(&self) -> bool {
        self.revision != self.file_revision || self.file.fingerprint.is_none()
    }
}

/// A file as it was last read or written.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct FileState {
    /// `None` while the file isn't there.
    pub fingerprint: Option<String>,
    pub hash: Option<String>,
}

/// What a text file holds besides its lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TextForm {
    /// Its lines end as on Windows.
    pub crlf: bool,
    /// Its last line ends with a line break too.
    pub final_break: bool,
    /// It starts with a byte order mark.
    pub bom: bool,
}

impl Default for TextForm {
    fn default() -> Self {
        TextForm {
            crlf: false,
            final_break: true,
            bom: false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum ReportColumns {
    LibraryId,
    CreatedBy,
    Title,
    Revision,
    UpdatedAt,
    HistoryStart,
    HistoryBytes,
    DirectoryId,
    FilePath,
    Fingerprint,
    FileHash,
    FileRevision,
    PendingHash,
    PendingRevision,
    FileFailed,
    Crlf,
    FinalBreak,
    Bom,
}

impl AsRef<str> for ReportColumns {
    fn as_ref(&self) -> &str {
        match self {
            ReportColumns::LibraryId => "library_id",
            ReportColumns::CreatedBy => "created_by",
            ReportColumns::Title => "title",
            ReportColumns::Revision => "revision",
            ReportColumns::UpdatedAt => "updated_at",
            ReportColumns::HistoryStart => "history_start",
            ReportColumns::HistoryBytes => "history_bytes",
            ReportColumns::DirectoryId => "directory_id",
            ReportColumns::FilePath => "file_path",
            ReportColumns::Fingerprint => "fingerprint",
            ReportColumns::FileHash => "file_hash",
            ReportColumns::FileRevision => "file_revision",
            ReportColumns::PendingHash => "pending_hash",
            ReportColumns::PendingRevision => "pending_revision",
            ReportColumns::FileFailed => "file_failed",
            ReportColumns::Crlf => "crlf",
            ReportColumns::FinalBreak => "final_break",
            ReportColumns::Bom => "bom",
        }
    }
}

/// What came of an edit, as the log stores it and the devices are sent it. It names only lines
/// the report shows at that point, so a device that never saw the deleted ones can follow it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Op {
    /// The new line `line` directly below `after`, or as the first.
    Insert {
        line: String,
        after: Option<String>,
        text: String,
    },
    Edit {
        line: String,
        text: String,
    },
    Delete {
        line: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LogEntry {
    pub revision: i64,
    pub op: Op,
}
