//! What the routes of video's metadata are asked with and answer.

use serde::{Deserialize, Serialize};

use crate::video_models::{CreditKind, ShowStatus};

/// What TMDB says of a movie or a show, beyond its list entry.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Details {
    /// Who says it, which its page has to name.
    pub source: &'static str,
    pub tmdb_id: i64,
    pub imdb_id: Option<String>,
    pub original_title: Option<String>,
    pub overview: Option<String>,
    pub tagline: Option<String>,
    pub content_rating: Option<String>,
    /// `YYYY-MM-DD`: a movie's release, a show's first episode.
    pub released_on: Option<String>,
    /// A show's last episode, once it ended.
    pub ended_on: Option<String>,
    pub status: Option<ShowStatus>,
    /// A movie's studios, a show's networks.
    pub studios: Vec<String>,
    pub genres: Vec<Genre>,
    /// A show's creators, the directors, the writers, then the cast.
    pub people: Vec<Person>,
}

/// What TMDB says of an episode, beyond its list entry.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EpisodeDetails {
    pub source: &'static str,
    pub overview: Option<String>,
    /// `YYYY-MM-DD`.
    pub released_on: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Genre {
    pub id: i64,
    pub name: String,
}

/// Someone who made or played in a title.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Person {
    /// `GET /video/people/{id}/portrait` sends their picture.
    pub id: i64,
    pub name: String,
    pub kind: CreditKind,
    /// The character an actor plays.
    pub role: Option<String>,
    /// As a poster's tag; `None` without a portrait.
    pub portrait_tag: Option<String>,
}

/// `GET /video/movies/{id}/metadata/candidates`' query string: without `query`, the title and
/// year of its files are searched for.
#[derive(Debug, Default, Deserialize)]
pub struct CandidateQuery {
    pub query: Option<String>,
}

/// What a search for a movie's or a show's entry finds: what was searched for, and the entries,
/// best first.
#[derive(Debug, Serialize)]
pub struct Candidates {
    pub query: String,
    pub candidates: Vec<Candidate>,
}

#[derive(Debug, Serialize)]
pub struct Candidate {
    pub tmdb_id: i64,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<i64>,
    pub overview: Option<String>,
    /// A small picture, at TMDB's image host.
    pub poster_url: Option<String>,
}

/// `PUT /video/movies/{id}/metadata_source`'s body.
#[derive(Debug, Deserialize)]
pub struct ChosenEntry {
    pub tmdb_id: i64,
}

/// A movie or a show that is matched to no entry.
#[derive(Debug, PartialEq, Serialize)]
pub struct UnmatchedTitle {
    pub kind: TitleKind,
    pub id: i64,
    pub title: String,
    pub year: Option<i64>,
    pub library_id: Option<i64>,
    /// An admin forgot its match, so no pass looks it up.
    pub left_alone: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TitleKind {
    Movie,
    Show,
}

/// `GET` and `PUT /video/metadata/settings`: the language TMDB is asked in, such as `de` or
/// `pt-BR`.
#[derive(Debug, Serialize, Deserialize)]
pub struct MetadataSettings {
    pub language: String,
}

/// How far a bulk pass got. A title deleted, or changed by an admin, while it ran is counted under
/// none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct PassProgress {
    /// The movies and shows it has to look up, in libraries that aren't sensitive.
    pub titles: usize,
    /// What TMDB says of them is here and up to date.
    pub matched: usize,
    /// TMDB has no entry, or more than one, that may be theirs.
    pub unmatched: usize,
    /// TMDB couldn't be asked, or its answer couldn't be stored.
    pub failed: usize,
}

/// The bulk pass that runs now.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunningPass {
    /// Unix seconds.
    pub started_at: i64,
    #[serde(flatten)]
    pub progress: PassProgress,
}

/// How a bulk pass ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PassOutcome {
    /// It looked up every title it had to.
    Completed,
    /// TMDB failed five titles in a row, so the pass stopped; the titles left count as failed.
    ProviderUnavailable,
    /// It stopped early: the database couldn't be read, or it panicked.
    Failed,
}

/// The last bulk pass that ended.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FinishedPass {
    /// Unix seconds.
    pub started_at: i64,
    /// Unix seconds.
    pub finished_at: i64,
    pub outcome: PassOutcome,
    #[serde(flatten)]
    pub progress: PassProgress,
}

/// What `GET /video/metadata/scan/status` answers: the bulk pass that runs, and the last one that
/// ended.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PassStatus {
    pub current: Option<RunningPass>,
    pub last: Option<FinishedPass>,
}
