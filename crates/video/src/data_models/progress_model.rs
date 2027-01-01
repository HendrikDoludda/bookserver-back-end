//! A user's place in a movie or an episode: what the routes read, answer and store.

use serde::{Deserialize, Serialize};

/// What a user has a place in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Watchable {
    Movie(i64),
    Episode(i64),
}

/// What holds episodes that are marked together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpisodeGroup {
    Show(i64),
    Season(i64),
}

/// A user's progress in a movie or an episode; `default()` is that of one never played.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Progress {
    /// Where they stopped; also in a watched one, while it is watched again.
    pub position_ms: Option<i64>,
    pub watched: bool,
}

/// `PATCH /video/movies/{id}/progress`' and `/video/episodes/{id}/progress`' body: a place or a
/// mark, never both.
#[derive(Debug, Default, Deserialize)]
pub struct ProgressChange {
    pub position_ms: Option<i64>,
    /// The file the place is in, whose length tells whether its end is reached; without it, or
    /// once that file is gone, the one that plays by default.
    pub file_id: Option<i64>,
    pub watched: Option<bool>,
    /// When it was reached, in Unix seconds, for one kept while the server was out of reach.
    pub watched_at: Option<i64>,
}

/// `PATCH /video/shows/{id}/progress`' and `/video/seasons/{id}/progress`' body.
#[derive(Debug, Deserialize)]
pub struct WatchedMark {
    pub watched: bool,
}
