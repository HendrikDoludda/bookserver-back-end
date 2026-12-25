//! A report, and what its log holds.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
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
}

pub enum ReportColumns {
    LibraryId,
    Title,
    Revision,
    UpdatedAt,
    HistoryStart,
    HistoryBytes,
}

impl AsRef<str> for ReportColumns {
    fn as_ref(&self) -> &str {
        match self {
            ReportColumns::LibraryId => "library_id",
            ReportColumns::Title => "title",
            ReportColumns::Revision => "revision",
            ReportColumns::UpdatedAt => "updated_at",
            ReportColumns::HistoryStart => "history_start",
            ReportColumns::HistoryBytes => "history_bytes",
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
