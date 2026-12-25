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
}

impl ModuleError for ReportError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            ReportError::TooManyReports => (StatusCode::CONFLICT, "too_many_reports"),
            ReportError::Full => (StatusCode::CONFLICT, "report_full"),
            // Not `forbidden`, which the app reads as an admin's role lost.
            ReportError::NotCreator => (StatusCode::FORBIDDEN, "not_report_creator"),
            ReportError::LibraryHasReports => (StatusCode::CONFLICT, "library_has_reports"),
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
