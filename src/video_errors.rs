use std::time::Duration;

use axum::http::StatusCode;
use thiserror::Error;

use crate::error_types::ModuleError;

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

#[cfg(test)]
pub(crate) mod tests {
    use axum::{http::header::RETRY_AFTER, response::IntoResponse};

    use super::*;
    use crate::{error_types::AppErrors, test_support::assert_error_answers};

    /// Every error a client can get besides a 500, with its status and key.
    pub(crate) fn client_error_cases() -> Vec<(AppErrors, StatusCode, &'static str)> {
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
        ]
    }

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
