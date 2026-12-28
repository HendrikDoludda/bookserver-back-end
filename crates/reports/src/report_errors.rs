//! Reports' error enum.

use axum::http::StatusCode;
use thiserror::Error;

use bookserver_core::error_types::ModuleError;

#[derive(Error, Debug, PartialEq, Eq)]
pub enum ReportError {
    #[error("The library has as many reports as one may have")]
    TooManyReports,
    #[error("The report would hold more lines or text than one may")]
    Full,
    #[error("Only its creator and admins rename or delete a report")]
    NotCreator,
    #[error("The library still holds reports")]
    LibraryHasReports,
    #[error("The title can't name a file")]
    NameInvalid,
    #[error("The folder has an entry of this name")]
    NameTaken,
    #[error("The server's account can't write into the folder")]
    FolderNotWritable,
    #[error("The library's folder can't be reached")]
    FolderUnavailable,
    #[error("The drive has no room for the file")]
    NoRoom,
    #[error("The report is an Office document, not lines of text")]
    IsDocument,
    #[error("An Office document needs a folder to lie in")]
    NeedsFolder,
    #[error("The file was changed since it was opened")]
    Changed,
    #[error("The file is no document the server can read")]
    DocumentUnreadable,
    #[error("The document is larger than the server reads")]
    DocumentTooLarge,
    #[error("The document can only be read")]
    DocumentReadOnly,
    #[error("The changed document didn't read back as it was sent")]
    DocumentNotSaved,
    #[error("A formula sent isn't one Excel can read")]
    FormulaInvalid,
    #[error("Excel takes no such name for a sheet")]
    SheetNameInvalid,
    #[error("Another sheet of the workbook has this name")]
    SheetNameTaken,
    #[error("Something else in the workbook needs the sheet")]
    SheetInUse,
}

impl ModuleError for ReportError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            ReportError::TooManyReports => (StatusCode::CONFLICT, "too_many_reports"),
            ReportError::Full => (StatusCode::CONFLICT, "report_full"),
            // Not `forbidden`, which the app reads as an admin's role lost.
            ReportError::NotCreator => (StatusCode::FORBIDDEN, "not_report_creator"),
            ReportError::LibraryHasReports => (StatusCode::CONFLICT, "library_has_reports"),
            ReportError::NameInvalid => (StatusCode::BAD_REQUEST, "report_name_invalid"),
            ReportError::NameTaken => (StatusCode::CONFLICT, "report_name_taken"),
            // The upload's keys, for the same states of a folder.
            ReportError::FolderNotWritable => (StatusCode::CONFLICT, "folder_not_writable"),
            ReportError::FolderUnavailable => {
                (StatusCode::SERVICE_UNAVAILABLE, "directory_unavailable")
            }
            ReportError::NoRoom => (StatusCode::INSUFFICIENT_STORAGE, "insufficient_storage"),
            ReportError::IsDocument => (StatusCode::CONFLICT, "report_is_document"),
            ReportError::NeedsFolder => (StatusCode::CONFLICT, "report_needs_folder"),
            ReportError::Changed => (StatusCode::CONFLICT, "report_changed"),
            ReportError::DocumentUnreadable => (StatusCode::CONFLICT, "document_unreadable"),
            ReportError::DocumentTooLarge => (StatusCode::CONFLICT, "document_too_large"),
            ReportError::DocumentReadOnly => (StatusCode::CONFLICT, "document_read_only"),
            ReportError::DocumentNotSaved => (StatusCode::CONFLICT, "document_not_saved"),
            ReportError::FormulaInvalid => (StatusCode::BAD_REQUEST, "formula_invalid"),
            ReportError::SheetNameInvalid => (StatusCode::BAD_REQUEST, "sheet_name_invalid"),
            ReportError::SheetNameTaken => (StatusCode::CONFLICT, "sheet_name_taken"),
            ReportError::SheetInUse => (StatusCode::CONFLICT, "sheet_in_use"),
        }
    }
}

/// Every error a client can get besides a 500, with its status and key.
#[cfg(any(test, feature = "test-support"))]
pub fn client_error_cases() -> Vec<(
    bookserver_core::error_types::AppErrors,
    StatusCode,
    &'static str,
)> {
    vec![
        (
            ReportError::TooManyReports.into(),
            StatusCode::CONFLICT,
            "too_many_reports",
        ),
        (
            ReportError::Full.into(),
            StatusCode::CONFLICT,
            "report_full",
        ),
        (
            ReportError::NotCreator.into(),
            StatusCode::FORBIDDEN,
            "not_report_creator",
        ),
        (
            ReportError::LibraryHasReports.into(),
            StatusCode::CONFLICT,
            "library_has_reports",
        ),
        (
            ReportError::NameInvalid.into(),
            StatusCode::BAD_REQUEST,
            "report_name_invalid",
        ),
        (
            ReportError::NameTaken.into(),
            StatusCode::CONFLICT,
            "report_name_taken",
        ),
        (
            ReportError::FolderNotWritable.into(),
            StatusCode::CONFLICT,
            "folder_not_writable",
        ),
        (
            ReportError::FolderUnavailable.into(),
            StatusCode::SERVICE_UNAVAILABLE,
            "directory_unavailable",
        ),
        (
            ReportError::NoRoom.into(),
            StatusCode::INSUFFICIENT_STORAGE,
            "insufficient_storage",
        ),
        (
            ReportError::IsDocument.into(),
            StatusCode::CONFLICT,
            "report_is_document",
        ),
        (
            ReportError::NeedsFolder.into(),
            StatusCode::CONFLICT,
            "report_needs_folder",
        ),
        (
            ReportError::Changed.into(),
            StatusCode::CONFLICT,
            "report_changed",
        ),
        (
            ReportError::DocumentUnreadable.into(),
            StatusCode::CONFLICT,
            "document_unreadable",
        ),
        (
            ReportError::DocumentTooLarge.into(),
            StatusCode::CONFLICT,
            "document_too_large",
        ),
        (
            ReportError::DocumentReadOnly.into(),
            StatusCode::CONFLICT,
            "document_read_only",
        ),
        (
            ReportError::DocumentNotSaved.into(),
            StatusCode::CONFLICT,
            "document_not_saved",
        ),
        (
            ReportError::FormulaInvalid.into(),
            StatusCode::BAD_REQUEST,
            "formula_invalid",
        ),
        (
            ReportError::SheetNameInvalid.into(),
            StatusCode::BAD_REQUEST,
            "sheet_name_invalid",
        ),
        (
            ReportError::SheetNameTaken.into(),
            StatusCode::CONFLICT,
            "sheet_name_taken",
        ),
        (
            ReportError::SheetInUse.into(),
            StatusCode::CONFLICT,
            "sheet_in_use",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookserver_core::test_support::assert_error_answers;

    #[tokio::test]
    async fn client_errors_answer_with_their_own_status_and_key() {
        assert_error_answers(client_error_cases()).await;
    }
}
