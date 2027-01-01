//! What video's lists and items are asked with and answer. No answer names a path: what lies on
//! disk is fetched by its row's id.

use serde::{Deserialize, Serialize};

use crate::{
    data_models::{metadata_model::Details, progress_model::Progress},
    video_models::{Chapter, Container, Hdr, MatchedBy, TrackKind},
};
use bookserver_core::{listing::SortDirection, models::WithId};

/// How `GET /video/libraries/{id}/movies` orders them, as its `sort` names it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MovieOrder {
    /// By title, accents folded, `#` before A to Z.
    #[default]
    Title,
    /// Those without one last.
    Year,
    /// By when they were found.
    Added,
    /// By TMDB's rating, those without one last.
    Rating,
}

/// How `GET /video/libraries/{id}/shows` orders them: as [`MovieOrder`], or by when their newest
/// episode was found.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShowOrder {
    #[default]
    Title,
    Year,
    Added,
    LatestEpisode,
    Rating,
}

/// `GET /video/libraries/{id}/movies`' query string: a field left out takes its default — by
/// title, in the order's start direction, watched or not, the whole list.
#[derive(Debug, Default, Deserialize)]
pub struct MovieListQuery {
    #[serde(default)]
    pub sort: MovieOrder,
    pub direction: Option<SortDirection>,
    /// Only those watched, or only those not.
    pub watched: Option<bool>,
    /// Only those of this genre, by its id.
    pub genre: Option<i64>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

/// `GET /video/libraries/{id}/shows`' query string, as [`MovieListQuery`].
#[derive(Debug, Default, Deserialize)]
pub struct ShowListQuery {
    #[serde(default)]
    pub sort: ShowOrder,
    pub direction: Option<SortDirection>,
    /// Only those whose every episode is watched, or only the others.
    pub watched: Option<bool>,
    /// Only those of this genre, by its id.
    pub genre: Option<i64>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

/// `GET /video/search?query=`'s query string.
#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    pub query: String,
}

/// A movie as a list shows it; its id is beside it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MovieEntry {
    pub title: String,
    /// `A` to `Z`, or `#`, as `listing::initial` files its title.
    pub initial: char,
    pub year: Option<i64>,
    /// How long the file runs that plays by default.
    pub duration_ms: Option<i64>,
    /// TMDB's, 0 to 10, once enough people gave one.
    pub rating: Option<f64>,
    pub has_poster: bool,
    pub has_backdrop: bool,
    /// Another one once the picture is another: an app asks for the picture with it, and keeps
    /// what it got.
    pub poster_tag: Option<String>,
    pub backdrop_tag: Option<String>,
    /// Who matched it to its TMDB entry: answered to an admin alone, once it is matched.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched: Option<MatchedBy>,
    #[serde(flatten)]
    pub progress: Progress,
}

/// A show as a list shows it; its id is beside it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShowEntry {
    pub title: String,
    pub initial: char,
    pub year: Option<i64>,
    pub rating: Option<f64>,
    pub has_poster: bool,
    pub has_backdrop: bool,
    pub poster_tag: Option<String>,
    pub backdrop_tag: Option<String>,
    pub episode_count: i64,
    pub watched_count: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched: Option<MatchedBy>,
}

/// The show a season or an episode belongs to.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShowName {
    pub id: i64,
    pub title: String,
    pub has_poster: bool,
    pub has_backdrop: bool,
    pub poster_tag: Option<String>,
    pub backdrop_tag: Option<String>,
}

/// A season as its show lists it; its id is beside it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SeasonEntry {
    pub show: ShowName,
    /// 0 for the specials, the year for a show whose episodes go by date.
    pub number: i64,
    /// Its own name, when it has one.
    pub title: Option<String>,
    pub has_poster: bool,
    pub poster_tag: Option<String>,
    pub episode_count: i64,
    pub watched_count: i64,
}

/// An episode as a list shows it; its id is beside it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EpisodeEntry {
    pub show: ShowName,
    pub season_id: i64,
    pub season_number: i64,
    pub number: Option<i64>,
    /// `YYYY-MM-DD`, for an episode known by its day instead of a number.
    pub aired_on: Option<String>,
    pub title: Option<String>,
    /// How long the file runs that plays by default, with every episode it holds.
    pub duration_ms: Option<i64>,
    pub rating: Option<f64>,
    pub has_still: bool,
    pub still_tag: Option<String>,
    /// The files it plays from, the best picture first: two episodes naming one share it.
    pub file_ids: Vec<i64>,
    #[serde(flatten)]
    pub progress: Progress,
}

/// A movie or an episode of a list that holds both.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PlayableEntry {
    Movie(WithId<MovieEntry>),
    Episode(WithId<EpisodeEntry>),
}

/// What a search finds, best match first.
#[derive(Debug, Default, Serialize)]
pub struct SearchResults {
    pub movies: Vec<WithId<MovieEntry>>,
    pub shows: Vec<WithId<ShowEntry>>,
    pub episodes: Vec<WithId<EpisodeEntry>>,
}

/// A movie or an episode, `T` being how a list shows it and `D` what TMDB says of it — `None`
/// while it says nothing — with its files, the best picture first.
#[derive(Debug, Clone, Serialize)]
pub struct WithFiles<T: Serialize, D> {
    #[serde(flatten)]
    pub entry: WithId<T>,
    pub details: Option<D>,
    pub files: Vec<WithId<FileEntry>>,
}

/// A show with what TMDB says of it.
#[derive(Debug, Clone, Serialize)]
pub struct WithDetails {
    #[serde(flatten)]
    pub entry: WithId<ShowEntry>,
    pub details: Option<Details>,
}

/// A file a movie or an episode plays from; its id is beside it.
#[derive(Debug, Clone, Serialize)]
pub struct FileEntry {
    /// What its name tells it apart by, such as `4K`.
    pub version: Option<String>,
    pub container: Container,
    pub size: i64,
    pub duration_ms: Option<i64>,
    /// Bits a second.
    pub bitrate: Option<i64>,
    /// Its streams in their order, then the subtitle files beside it.
    pub tracks: Vec<WithId<TrackEntry>>,
    pub chapters: Vec<Chapter>,
}

/// A track of a file; its id is beside it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TrackEntry {
    pub kind: TrackKind,
    /// Its number among the file's streams; `None` for a subtitle file, which
    /// `GET /video/subtitles/{id}/file` sends.
    pub stream_index: Option<i64>,
    pub codec: String,
    pub profile: Option<String>,
    pub language: Option<String>,
    pub title: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub frame_rate: Option<f64>,
    pub interlaced: bool,
    pub hdr: Option<Hdr>,
    pub dolby_vision_profile: Option<i64>,
    pub dolby_vision_compatibility: Option<i64>,
    pub channels: Option<i64>,
    pub is_default: bool,
    pub is_forced: bool,
    pub is_hearing_impaired: bool,
}
