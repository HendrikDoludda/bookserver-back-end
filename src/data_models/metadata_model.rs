//! The bodies of the metadata routes.

use serde::{Deserialize, Serialize};

use crate::metadata::Candidate;

/// The query of `GET /api/v1/series/{id}/metadata/candidates`.
#[derive(Debug, Deserialize)]
pub struct CandidatesQuery {
    /// What to search for; absent means the series' name.
    pub query: Option<String>,
}

/// `PUT /api/v1/series/{id}/metadata_source`: the entry of the series' provider it is.
#[derive(Debug, Deserialize)]
pub struct MetadataSourceChoice {
    pub external_id: String,
}

/// `GET /api/v1/series/{id}/metadata/candidates`: the provider asked, what it was asked for, and
/// what it found, best first.
#[derive(Debug, Serialize)]
pub struct MetadataCandidates {
    pub provider: &'static str,
    pub query: String,
    pub candidates: Vec<CandidateMatch>,
}

/// One candidate, and whether one of its titles is exactly what was searched for.
#[derive(Debug, Serialize)]
pub struct CandidateMatch {
    #[serde(flatten)]
    pub candidate: Candidate,
    pub exact_match: bool,
}

/// The series a bulk pass looks up: those of every library, or of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BulkPassScope {
    All,
    Library(i64),
}

/// How far a bulk pass got. A series deleted, or matched by an admin, while it ran is counted
/// under none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct BulkPassProgress {
    /// The series in its scope that were never matched, which it looks up.
    pub series: usize,
    /// Merged with the one candidate whose title is exactly the series' name.
    pub matched: usize,
    /// No candidate's title, or more than one's, is exactly the series' name.
    pub unmatched: usize,
    /// Sensitive, so never looked up.
    pub sensitive: usize,
    /// In no library of a type a provider covers.
    pub no_provider: usize,
    /// The provider couldn't be asked, or the match couldn't be stored.
    pub failed: usize,
}

/// The bulk pass that runs now.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunningBulkPass {
    pub scope: BulkPassScope,
    /// Unix seconds.
    pub started_at: i64,
    #[serde(flatten)]
    pub progress: BulkPassProgress,
}

/// How a bulk pass ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BulkPassOutcome {
    /// It looked up every series in its scope.
    Completed,
    /// The provider failed five lookups in a row, so it stopped.
    ProviderUnavailable,
    /// It stopped early — the database couldn't be read, or it panicked.
    Failed,
}

/// The last bulk pass that ended.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FinishedBulkPass {
    pub scope: BulkPassScope,
    /// Unix seconds.
    pub started_at: i64,
    /// Unix seconds.
    pub finished_at: i64,
    pub outcome: BulkPassOutcome,
    #[serde(flatten)]
    pub progress: BulkPassProgress,
}

/// What `GET /api/v1/metadata/scan/status` answers: the bulk pass that runs, and the last one that
/// ended.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct BulkPassStatus {
    pub current: Option<RunningBulkPass>,
    pub last: Option<FinishedBulkPass>,
}
