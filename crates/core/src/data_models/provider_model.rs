//! What the online providers' shared parts keep and answer: an answer kept so it isn't asked
//! twice, and the contact the providers that ask for one are told.

use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::providers::contact::ContactSource;

/// A provider's answer to one request, kept in `metadata_cache` so it isn't asked again.
#[derive(Debug, Clone)]
pub struct CachedAnswer {
    pub provider: String,
    pub request_key: String,
    /// The JSON of what the lookup answered.
    pub response: String,
    pub fetched_at: SystemTime,
}

pub enum CachedAnswerColumns {
    FetchedAt,
}

impl AsRef<str> for CachedAnswerColumns {
    fn as_ref(&self) -> &str {
        match self {
            CachedAnswerColumns::FetchedAt => "fetched_at",
        }
    }
}

/// `GET /api/v1/metadata/contact`: the contact the providers that ask for one are told, and where
/// it comes from — `app`, `server` for the start-up setting — both `null` without one.
#[derive(Debug, Serialize)]
pub struct MetadataContact {
    pub contact: Option<String>,
    pub from: Option<ContactSource>,
}

/// `PUT /api/v1/metadata/contact`: the contact the admin sets in the app.
#[derive(Debug, Deserialize)]
pub struct MetadataContactChange {
    pub contact: String,
}
