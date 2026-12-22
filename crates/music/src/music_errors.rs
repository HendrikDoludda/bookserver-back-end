//! Music's error enum: looking an album up on MusicBrainz.

use std::time::Duration;

use axum::http::StatusCode;
use thiserror::Error;

use bookserver_core::{error_types::ModuleError, providers::ProviderError};

/// Looking an album up on MusicBrainz.
#[derive(Error, Debug)]
pub enum MusicMetadataError {
    #[error("The album's library is sensitive, so it is never looked up online")]
    SensitiveLibrary,
    #[error("A search needs 1 to 200 characters")]
    InvalidQuery,
    #[error("The release id is not in the form MusicBrainz uses")]
    InvalidReleaseId,
    #[error("MusicBrainz has no such release")]
    ReleaseNotFound,
    #[error("MusicBrainz answers only requests that name a contact, and none is set")]
    ContactMissing,
    #[error("A bulk pass runs already")]
    BulkPassInProgress,
    #[error(transparent)]
    Provider(#[from] ProviderError),
}

impl ModuleError for MusicMetadataError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            MusicMetadataError::SensitiveLibrary => (StatusCode::CONFLICT, "sensitive_library"),
            MusicMetadataError::InvalidQuery => (StatusCode::BAD_REQUEST, "invalid_query"),
            MusicMetadataError::InvalidReleaseId => {
                (StatusCode::BAD_REQUEST, "invalid_external_id")
            }
            MusicMetadataError::ReleaseNotFound => (StatusCode::NOT_FOUND, "candidate_not_found"),
            MusicMetadataError::ContactMissing => {
                (StatusCode::CONFLICT, "metadata_contact_missing")
            }
            MusicMetadataError::BulkPassInProgress => {
                (StatusCode::CONFLICT, "metadata_scan_in_progress")
            }
            MusicMetadataError::Provider(err) => err.status_and_key(),
        }
    }

    fn retry_after(&self) -> Option<Duration> {
        match self {
            MusicMetadataError::Provider(err) => err.retry_after(),
            _ => None,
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
            MusicMetadataError::SensitiveLibrary.into(),
            StatusCode::CONFLICT,
            "sensitive_library",
        ),
        (
            MusicMetadataError::InvalidQuery.into(),
            StatusCode::BAD_REQUEST,
            "invalid_query",
        ),
        (
            MusicMetadataError::InvalidReleaseId.into(),
            StatusCode::BAD_REQUEST,
            "invalid_external_id",
        ),
        (
            MusicMetadataError::ReleaseNotFound.into(),
            StatusCode::NOT_FOUND,
            "candidate_not_found",
        ),
        (
            MusicMetadataError::ContactMissing.into(),
            StatusCode::CONFLICT,
            "metadata_contact_missing",
        ),
        (
            MusicMetadataError::BulkPassInProgress.into(),
            StatusCode::CONFLICT,
            "metadata_scan_in_progress",
        ),
        (
            MusicMetadataError::Provider(ProviderError::RateLimited {
                retry_after: Duration::from_secs(30),
            })
            .into(),
            StatusCode::SERVICE_UNAVAILABLE,
            "provider_rate_limited",
        ),
        (
            MusicMetadataError::Provider(ProviderError::Unavailable).into(),
            StatusCode::BAD_GATEWAY,
            "provider_unavailable",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use axum::{http::header::RETRY_AFTER, response::IntoResponse};

    use super::*;
    use bookserver_core::{error_types::AppErrors, test_support::assert_error_answers};

    #[tokio::test]
    async fn client_errors_answer_with_their_own_status_and_key() {
        assert_error_answers(client_error_cases()).await;
    }

    #[test]
    fn musicbrainz_throttling_says_when_to_try_again() {
        let error: AppErrors = MusicMetadataError::Provider(ProviderError::RateLimited {
            retry_after: Duration::from_secs(60),
        })
        .into();

        let response = error.into_response();

        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()[RETRY_AFTER], "60");
    }
}
