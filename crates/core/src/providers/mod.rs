//! What every module's online lookups share: the HTTP client's rules and each provider's pace
//! (`http`, `rate_limit`), the contact the providers that ask for one are told (`contact`), their
//! answers kept for 30 days (`cache`), and the covers they point to (`cover`).

pub mod cache;
pub mod contact;
pub mod cover;
pub mod http;
pub mod rate_limit;

use std::time::Duration;

use axum::http::StatusCode;
use thiserror::Error;

use crate::error_types::ModuleError;

/// What asking a provider can end in besides its answer.
#[derive(Error, Debug)]
pub enum ProviderError {
    #[error("The provider's next turn is {retry_after:?} away")]
    RateLimited { retry_after: Duration },
    #[error("The provider could not be reached, or its answer could not be read")]
    Unavailable,
    #[error("The provider refused its key")]
    KeyRefused,
}

impl ModuleError for ProviderError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            ProviderError::RateLimited { .. } => {
                (StatusCode::SERVICE_UNAVAILABLE, "provider_rate_limited")
            }
            ProviderError::Unavailable => (StatusCode::BAD_GATEWAY, "provider_unavailable"),
            ProviderError::KeyRefused => (StatusCode::BAD_GATEWAY, "provider_key_refused"),
        }
    }

    fn retry_after(&self) -> Option<Duration> {
        match self {
            ProviderError::RateLimited { retry_after } => Some(*retry_after),
            _ => None,
        }
    }
}
