//! Movies' and shows' details from TMDB, and shows' from TVmaze where TMDB has none: which entry
//! each is, what its source says of it, and the upkeep TMDB's terms demand, kept apart from what
//! the files state.

pub mod bulk_pass;
pub mod clear;
pub mod described;
pub mod look_up;
pub mod pass_jobs;
pub mod pictures;
pub mod tmdb;
pub mod tvmaze;
pub mod upkeep;

use bookserver_core::providers::keys::ProviderKeyCipher;
use pass_jobs::PassJobs;
use tmdb::Tmdb;
use tvmaze::TvMaze;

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

/// Video's metadata as its module and routes reach it: its sources, and the bulk pass. Clones share
/// all of it.
#[derive(Clone)]
pub struct VideoMetadata {
    pub tmdb: Tmdb,
    pub tvmaze: TvMaze,
    pub jobs: PassJobs,
}

impl VideoMetadata {
    /// Both sources, TMDB's key opened through `keys`; no pass running.
    pub fn new(keys: ProviderKeyCipher) -> reqwest::Result<Self> {
        Ok(VideoMetadata {
            tmdb: Tmdb::new(keys)?,
            tvmaze: TvMaze::new()?,
            jobs: PassJobs::new(),
        })
    }

    /// Both sources out of reach, for what never asks them.
    #[cfg(any(test, feature = "test-support"))]
    pub fn offline() -> Self {
        // Port 9 discards what it gets, where anything listens at all.
        Self::at(
            "http://127.0.0.1:9",
            ProviderKeyCipher::from_signing_key(&[0; 32]),
        )
    }

    /// A stand-in for TMDB at `url`, TVmaze out of reach.
    #[cfg(any(test, feature = "test-support"))]
    pub fn at(url: &str, keys: ProviderKeyCipher) -> Self {
        VideoMetadata {
            tmdb: Tmdb::at(url, keys),
            tvmaze: TvMaze::at("http://127.0.0.1:9"),
            jobs: PassJobs::new(),
        }
    }

    /// The same, with a stand-in for TVmaze at `url`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_tvmaze_at(self, url: &str) -> Self {
        VideoMetadata {
            tvmaze: TvMaze::at(url),
            ..self
        }
    }
}
