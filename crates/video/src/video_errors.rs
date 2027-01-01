use std::time::Duration;

use axum::http::StatusCode;
use thiserror::Error;

use bookserver_core::{error_types::ModuleError, providers::ProviderError};

/// Starting, joining and steering a watch room.
#[derive(Error, Debug)]
pub enum WatchRoomError {
    #[error("No open room has this code or id, or the caller isn't in it")]
    NotFound,
    #[error("The room has as many members as it takes")]
    Full,
    #[error("Too many wrong room codes; try again after `retry_after`")]
    TooManyCodes { retry_after: Duration },
}

impl ModuleError for WatchRoomError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            WatchRoomError::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            WatchRoomError::Full => (StatusCode::CONFLICT, "room_full"),
            WatchRoomError::TooManyCodes { .. } => {
                (StatusCode::TOO_MANY_REQUESTS, "too_many_room_codes")
            }
        }
    }

    fn retry_after(&self) -> Option<Duration> {
        match self {
            WatchRoomError::TooManyCodes { retry_after } => Some(*retry_after),
            _ => None,
        }
    }
}

/// Looking a movie or a show up online.
#[derive(Error, Debug)]
pub enum VideoMetadataError {
    #[error(transparent)]
    Provider(#[from] ProviderError),
    #[error("The library is sensitive, so nothing of it is ever looked up online")]
    SensitiveLibrary,
    #[error("TMDB answers only with a key, and none is set")]
    KeyMissing,
    #[error("TVmaze is switched off")]
    SwitchedOff,
    #[error("A search needs 1 to 200 characters")]
    InvalidQuery,
    #[error("The source has no such entry")]
    NotFound,
    #[error("A bulk pass runs already")]
    PassInProgress,
}

impl ModuleError for VideoMetadataError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            VideoMetadataError::Provider(err) => err.status_and_key(),
            VideoMetadataError::SensitiveLibrary => (StatusCode::CONFLICT, "sensitive_library"),
            VideoMetadataError::KeyMissing => (StatusCode::CONFLICT, "provider_key_missing"),
            VideoMetadataError::SwitchedOff => (StatusCode::CONFLICT, "provider_switched_off"),
            VideoMetadataError::InvalidQuery => (StatusCode::BAD_REQUEST, "invalid_query"),
            VideoMetadataError::NotFound => (StatusCode::NOT_FOUND, "candidate_not_found"),
            VideoMetadataError::PassInProgress => {
                (StatusCode::CONFLICT, "metadata_scan_in_progress")
            }
        }
    }

    fn retry_after(&self) -> Option<Duration> {
        match self {
            VideoMetadataError::Provider(err) => err.retry_after(),
            _ => None,
        }
    }
}

/// Converting a video while it plays.
#[derive(Error, Debug)]
pub enum ConversionError {
    #[error("The playback is unknown, over or someone else's, or its stream has no such part")]
    NotFound,
    #[error("As many videos are converted as the admin allows, or as one user may have")]
    TooMany,
    #[error("This server doesn't convert the video's picture")]
    NotConverted,
    #[error("ffmpeg couldn't convert the video, or not in time")]
    Failed,
    #[error("The drive of the data folder is nearly full")]
    DriveFull,
    #[error("One to sixteen videos can be converted at once")]
    InvalidLimit,
}

impl ModuleError for ConversionError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            ConversionError::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            ConversionError::TooMany => (StatusCode::CONFLICT, "too_many_conversions"),
            ConversionError::NotConverted => (StatusCode::CONFLICT, "video_not_converted"),
            ConversionError::Failed => (StatusCode::BAD_GATEWAY, "conversion_failed"),
            ConversionError::DriveFull => {
                (StatusCode::INSUFFICIENT_STORAGE, "conversion_drive_full")
            }
            ConversionError::InvalidLimit => (StatusCode::BAD_REQUEST, "invalid_conversion_limit"),
        }
    }
}

/// What an admin uploads into a folder of movies or shows: see `UploadError` for the rest.
#[derive(Error, Debug)]
pub enum VideoUploadError {
    #[error("A scan leaves the file out: a sample, a trailer, another extra or a disc's part")]
    LeftOutOfScan,
    #[error("The video's name doesn't say which episode it is")]
    EpisodeNotRecognised,
}

impl ModuleError for VideoUploadError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            VideoUploadError::LeftOutOfScan => (StatusCode::BAD_REQUEST, "left_out_of_scan"),
            VideoUploadError::EpisodeNotRecognised => {
                (StatusCode::BAD_REQUEST, "episode_not_recognised")
            }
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
            WatchRoomError::NotFound.into(),
            StatusCode::NOT_FOUND,
            "not_found",
        ),
        (
            WatchRoomError::Full.into(),
            StatusCode::CONFLICT,
            "room_full",
        ),
        (
            WatchRoomError::TooManyCodes {
                retry_after: Duration::from_secs(6),
            }
            .into(),
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_room_codes",
        ),
        (
            VideoMetadataError::Provider(ProviderError::RateLimited {
                retry_after: Duration::from_secs(6),
            })
            .into(),
            StatusCode::SERVICE_UNAVAILABLE,
            "provider_rate_limited",
        ),
        (
            VideoMetadataError::Provider(ProviderError::Unavailable).into(),
            StatusCode::BAD_GATEWAY,
            "provider_unavailable",
        ),
        (
            VideoMetadataError::Provider(ProviderError::KeyRefused).into(),
            StatusCode::BAD_GATEWAY,
            "provider_key_refused",
        ),
        (
            VideoMetadataError::SensitiveLibrary.into(),
            StatusCode::CONFLICT,
            "sensitive_library",
        ),
        (
            VideoMetadataError::KeyMissing.into(),
            StatusCode::CONFLICT,
            "provider_key_missing",
        ),
        (
            VideoMetadataError::SwitchedOff.into(),
            StatusCode::CONFLICT,
            "provider_switched_off",
        ),
        (
            VideoMetadataError::InvalidQuery.into(),
            StatusCode::BAD_REQUEST,
            "invalid_query",
        ),
        (
            VideoMetadataError::NotFound.into(),
            StatusCode::NOT_FOUND,
            "candidate_not_found",
        ),
        (
            VideoMetadataError::PassInProgress.into(),
            StatusCode::CONFLICT,
            "metadata_scan_in_progress",
        ),
        (
            VideoUploadError::LeftOutOfScan.into(),
            StatusCode::BAD_REQUEST,
            "left_out_of_scan",
        ),
        (
            VideoUploadError::EpisodeNotRecognised.into(),
            StatusCode::BAD_REQUEST,
            "episode_not_recognised",
        ),
        (
            ConversionError::NotFound.into(),
            StatusCode::NOT_FOUND,
            "not_found",
        ),
        (
            ConversionError::TooMany.into(),
            StatusCode::CONFLICT,
            "too_many_conversions",
        ),
        (
            ConversionError::NotConverted.into(),
            StatusCode::CONFLICT,
            "video_not_converted",
        ),
        (
            ConversionError::Failed.into(),
            StatusCode::BAD_GATEWAY,
            "conversion_failed",
        ),
        (
            ConversionError::DriveFull.into(),
            StatusCode::INSUFFICIENT_STORAGE,
            "conversion_drive_full",
        ),
        (
            ConversionError::InvalidLimit.into(),
            StatusCode::BAD_REQUEST,
            "invalid_conversion_limit",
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
    fn too_many_room_codes_say_when_to_try_again_in_whole_seconds_rounded_up() {
        for (retry_after, expected) in [
            (Duration::from_secs(90), "90"),
            (Duration::from_millis(1500), "2"),
            (Duration::from_millis(1), "1"),
        ] {
            let error: AppErrors = WatchRoomError::TooManyCodes { retry_after }.into();
            let response = error.into_response();
            assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
            assert_eq!(response.headers()[RETRY_AFTER], expected);
        }

        let full: AppErrors = WatchRoomError::Full.into();
        assert!(
            !full.into_response().headers().contains_key(RETRY_AFTER),
            "only a 429 says when to retry"
        );
    }
}
