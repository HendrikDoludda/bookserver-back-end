//! The bodies of the metadata routes.

use serde::{Deserialize, Serialize};

use crate::metadata::{contact::ContactSource, Candidate, MetadataProvider};
use bookserver_core::models::LibraryType;

/// One provider as `GET /api/v1/metadata/providers` lists it: its name, the library types whose
/// series it may describe, whether it answers only with the admin's own key, and whether one is
/// set — never the key.
#[derive(Debug, Serialize)]
pub struct ProviderSummary {
    pub name: MetadataProvider,
    pub library_types: Vec<LibraryType>,
    pub needs_key: bool,
    pub key_set: bool,
}

/// `PUT /api/v1/metadata/providers/{name}/key`: the key, as the admin copied it. No `Debug`: it is
/// a secret.
#[derive(Deserialize)]
pub struct ProviderKeyChange {
    pub key: String,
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

/// The query of `GET /api/v1/series/{id}/metadata/candidates`.
#[derive(Debug, Deserialize)]
pub struct CandidatesQuery {
    /// What to search for; absent means the series' name.
    pub query: Option<String>,
    /// Whom to ask; absent means the series' own provider.
    pub provider: Option<MetadataProvider>,
}

/// `PUT /api/v1/series/{id}/metadata_source`: the entry it is, of `provider` — absent, or `null`,
/// for the series' own.
#[derive(Debug, Deserialize)]
pub struct MetadataSourceChoice {
    pub external_id: String,
    #[serde(default)]
    pub provider: Option<MetadataProvider>,
}

/// `GET /api/v1/series/{id}/metadata/candidates`: the provider asked, the providers the series may
/// be looked up through — its own first — what it was asked for, and what it found, best first.
#[derive(Debug, Serialize)]
pub struct MetadataCandidates {
    pub provider: MetadataProvider,
    pub providers: Vec<MetadataProvider>,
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

/// What a bulk pass does with the series of its scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BulkPassMode {
    /// Looks up the series never matched, and fills only what they lack.
    FillGaps,
    /// Looks up every series an admin didn't match, asking the provider afresh, and replaces their
    /// details — not their covers.
    Rematch,
}

/// How far a bulk pass got. A series deleted, or matched by an admin, while it ran is counted
/// under none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct BulkPassProgress {
    /// The series of its scope it looks up, as its mode picks them.
    pub series: usize,
    /// Merged with the one candidate whose title matches the series' name best.
    pub matched: usize,
    /// No candidate's title, or more than one's, matches the series' name; a match it had stays.
    pub unmatched: usize,
    /// Sensitive, so never looked up.
    pub sensitive: usize,
    /// In no library of a type a provider covers.
    pub no_provider: usize,
    /// Its provider answers only with a key, and none is set.
    pub key_missing: usize,
    /// The provider couldn't be asked, or the match couldn't be stored.
    pub failed: usize,
}

/// The bulk pass that runs now.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunningBulkPass {
    pub scope: BulkPassScope,
    pub mode: BulkPassMode,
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
    /// It looked up every series in its scope, but a provider failed five lookups in a row, so the
    /// pass asked it no more.
    ProviderUnavailable,
    /// It stopped early — the database couldn't be read, or it panicked.
    Failed,
}

/// The last bulk pass that ended.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FinishedBulkPass {
    pub scope: BulkPassScope,
    pub mode: BulkPassMode,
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
