//! Movies' and shows' details from TMDB: which entry each is, what TMDB says of it, and the
//! upkeep TMDB's terms demand, kept apart from what the files state.

pub mod bulk_pass;
pub mod clear;
pub mod look_up;
pub mod pass_jobs;
pub mod pictures;
pub mod tmdb;
pub mod upkeep;

use bookserver_core::providers::keys::ProviderKeyCipher;
use pass_jobs::PassJobs;
use tmdb::Tmdb;

/// A movie or a show, by its row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WorkId {
    Movie(i64),
    Show(i64),
}

impl WorkId {
    pub fn row(self) -> i64 {
        match self {
            WorkId::Movie(id) | WorkId::Show(id) => id,
        }
    }

    /// The column of `video_metadata` that names it.
    pub fn column(self) -> &'static str {
        match self {
            WorkId::Movie(_) => "movie_id",
            WorkId::Show(_) => "show_id",
        }
    }

    /// Its own table.
    pub fn table(self) -> &'static str {
        match self {
            WorkId::Movie(_) => "video_movies",
            WorkId::Show(_) => "video_shows",
        }
    }
}

/// Video's metadata as its module and routes reach it: TMDB, and the bulk pass. Clones share both.
#[derive(Clone)]
pub struct VideoMetadata {
    pub tmdb: Tmdb,
    pub jobs: PassJobs,
}

impl VideoMetadata {
    /// TMDB, its key opened through `keys`; no pass running.
    pub fn new(keys: ProviderKeyCipher) -> reqwest::Result<Self> {
        Ok(VideoMetadata {
            tmdb: Tmdb::new(keys)?,
            jobs: PassJobs::new(),
        })
    }

    /// TMDB out of reach, for what never asks it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn offline() -> Self {
        // Port 9 discards what it gets, where anything listens at all.
        Self::at(
            "http://127.0.0.1:9",
            ProviderKeyCipher::from_signing_key(&[0; 32]),
        )
    }

    /// A stand-in for TMDB at `url`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn at(url: &str, keys: ProviderKeyCipher) -> Self {
        VideoMetadata {
            tmdb: Tmdb::at(url, keys),
            jobs: PassJobs::new(),
        }
    }
}
