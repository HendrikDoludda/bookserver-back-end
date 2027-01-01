//! What the routes of video's metadata are asked with and answer.

use serde::{Deserialize, Serialize};

use crate::{
    metadata::described::EntryId,
    video_models::{CreditKind, ShowStatus, Source},
};

/// What its source says of a movie or a show, beyond its list entry.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Details {
    /// Who says it, which its page has to name.
    pub source: Source,
    /// Its number there.
    pub entry_id: i64,
    /// The same when that is TMDB, for apps that know no other source.
    pub tmdb_id: Option<i64>,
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

/// What its show's source says of an episode, beyond its list entry.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EpisodeDetails {
    pub source: Source,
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
    /// Who is asked; TMDB without it.
    pub source: Option<Source>,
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
    pub source: Source,
    pub entry_id: i64,
    /// As in [`Details`].
    pub tmdb_id: Option<i64>,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<i64>,
    pub overview: Option<String>,
    /// A small picture, at the source's image host.
    pub poster_url: Option<String>,
}

/// `PUT /video/movies/{id}/metadata_source`'s body: `source` and `entry_id`, or `tmdb_id` alone,
/// as apps send it that know no other source.
#[derive(Debug, Deserialize)]
pub struct ChosenEntry {
    source: Option<Source>,
    entry_id: Option<i64>,
    tmdb_id: Option<i64>,
}

impl ChosenEntry {
    /// `None` for a body that names none, or two.
    pub fn entry(&self) -> Option<EntryId> {
        match (self.source, self.entry_id, self.tmdb_id) {
            (Some(source), Some(id), None) => Some(EntryId { source, id }),
            (None, None, Some(id)) => Some(EntryId::tmdb(id)),
            _ => None,
        }
    }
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

/// What `GET` and `PUT /video/metadata/settings` answer.
#[derive(Debug, Serialize)]
pub struct MetadataSettings {
    /// What TMDB is asked in, such as `de` or `pt-BR`.
    pub language: String,
    /// Whether TVmaze is asked for the shows TMDB has no certain entry for.
    pub tvmaze: bool,
    /// The sources that can be asked for a show now, in the order a pass does.
    pub shows_from: Vec<Source>,
}

/// `PUT /video/metadata/settings`' body; without `tvmaze`, its switch stays.
#[derive(Debug, Deserialize)]
pub struct ChangedSettings {
    pub language: String,
    pub tvmaze: Option<bool>,
}

/// How far a bulk pass got. A title deleted, or changed by an admin, while it ran is counted under
/// none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct PassProgress {
    /// The movies and shows it has to look up, in libraries that aren't sensitive.
    pub titles: usize,
    /// What their source says of them is here and up to date.
    pub matched: usize,
    /// No source has an entry that is certainly theirs.
    pub unmatched: usize,
    /// A source couldn't be asked, or its answer couldn't be stored.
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
    /// A source failed five titles in a row, so the pass stopped; the titles left count as failed.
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
