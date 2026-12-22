//! What music's routes read from a request and answer.

use serde::{Deserialize, Serialize};

use crate::music_models::MatchedBy;
use bookserver_core::{listing::SortDirection, models::WithId, time_spent::SentSession};

/// `POST /music/listening_sessions`.
#[derive(Debug, Deserialize)]
pub struct ListeningSessions {
    pub sessions: Vec<ListeningSession>,
}

/// Time the track `track_id` played, as the app measured it.
#[derive(Debug, Deserialize)]
pub struct ListeningSession {
    pub track_id: i64,
    #[serde(flatten)]
    pub session: SentSession,
}

/// `GET /music/statistics`' query string.
#[derive(Debug, Deserialize)]
pub struct MusicStatisticsQuery {
    pub year: i32,
}

/// A user's year in music: the seconds they listened in each month, January first.
#[derive(Debug, PartialEq, Serialize)]
pub struct MusicStatistics {
    pub year: i32,
    /// The first year anything is kept of; `None` while nothing is.
    pub first_year: Option<i32>,
    pub listening_seconds: [i64; 12],
}

/// How `GET /music/libraries/{id}/artists` orders a library's artists, as its `sort` names it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtistOrder {
    /// By name, accents folded, `#` before A to Z.
    #[default]
    Name,
    /// By their number of albums in the library.
    Albums,
}

impl ArtistOrder {
    /// The direction it runs in when a request leaves `direction` out.
    pub fn start_direction(self) -> SortDirection {
        match self {
            ArtistOrder::Name => SortDirection::Asc,
            ArtistOrder::Albums => SortDirection::Desc,
        }
    }
}

/// `GET /music/libraries/{id}/artists`' query string: a field left out takes its default — by
/// name, in the order's start direction, the whole list.
// Each list names `limit` and `offset` itself: through `#[serde(flatten)]` a query string's values
// arrive as text, and a number then no longer parses.
#[derive(Debug, Default, Deserialize)]
pub struct ArtistListQuery {
    #[serde(default)]
    pub sort: ArtistOrder,
    pub direction: Option<SortDirection>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

/// How `GET /music/libraries/{id}/albums` orders a library's albums, as its `sort` names it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlbumOrder {
    /// By title, accents folded, `#` before A to Z.
    #[default]
    Title,
    /// By its one main artist's name; the albums of several or none last.
    Artist,
    /// By its year — its files', else MusicBrainz's; the albums without one last.
    Year,
    /// By when its first track was found.
    Added,
}

impl AlbumOrder {
    /// The direction it runs in when a request leaves `direction` out.
    pub fn start_direction(self) -> SortDirection {
        match self {
            AlbumOrder::Title | AlbumOrder::Artist => SortDirection::Asc,
            AlbumOrder::Year | AlbumOrder::Added => SortDirection::Desc,
        }
    }
}

/// `GET /music/libraries/{id}/albums`' query string: a field left out takes its default — by
/// title, in the order's start direction, the whole list.
#[derive(Debug, Default, Deserialize)]
pub struct AlbumListQuery {
    #[serde(default)]
    pub sort: AlbumOrder,
    pub direction: Option<SortDirection>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

/// `GET /music/artists/{id}/albums`' query string: only the albums of the library `library`, when
/// it is given.
#[derive(Debug, Default, Deserialize)]
pub struct ArtistAlbumsQuery {
    pub library: Option<i64>,
}

/// An artist as a list shows them; their id is beside it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ArtistEntry {
    pub name: String,
    /// `A` to `Z`, or `#`, as `listing::initial` files their name.
    pub initial: char,
    /// The albums they are a main artist of, in the list's library, or anywhere for a search.
    pub album_count: i64,
}

/// An artist as an album or a track names them.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ArtistName {
    pub id: i64,
    pub name: String,
}

/// An album as a list shows it; its id is beside it. What its files state wins over what
/// MusicBrainz states of it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AlbumEntry {
    pub title: String,
    /// `A` to `Z`, or `#`, as `listing::initial` files its title.
    pub initial: char,
    /// Its one main artist: its album artist, else the first artist all its tracks share.
    pub artist: Option<ArtistName>,
    /// No album artist, and its tracks' first artists are several.
    pub various_artists: bool,
    /// Its files', else MusicBrainz's.
    pub year: Option<i64>,
    /// MusicBrainz's, joined by ", ".
    pub genres: Option<String>,
    /// MusicBrainz's: `Album`, `Single`, `EP`, …
    pub release_type: Option<String>,
    pub track_count: i64,
    /// Its tracks' lengths together; a track of no known length counts as none.
    pub duration_ms: i64,
    /// Its files' cover, or MusicBrainz's.
    pub has_cover: bool,
    /// Who matched it to a MusicBrainz release: answered to an admin alone, once it is matched.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched: Option<MatchedBy>,
    /// How sure that match is, 0 to 100: answered as `matched` is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub score: Option<i64>,
}

/// A track as a list shows it; its id is beside it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TrackEntry {
    pub title: String,
    pub album_id: i64,
    pub disc_number: Option<i64>,
    pub track_number: Option<i64>,
    pub duration_ms: Option<i64>,
    /// In their order.
    pub artists: Vec<ArtistName>,
}

/// `GET /music/search?query=`'s query string.
#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    pub query: String,
}

/// What a search finds, best match first.
#[derive(Debug, Serialize)]
pub struct SearchResults {
    pub artists: Vec<WithId<ArtistEntry>>,
    pub albums: Vec<WithId<AlbumEntry>>,
    pub tracks: Vec<WithId<TrackEntry>>,
}

/// A playlist as the caller's list shows it; its id is beside it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlaylistEntry {
    pub name: String,
    /// A track there twice counts twice.
    pub track_count: i64,
    pub duration_ms: i64,
}

/// `POST /music/playlists`' and `PATCH /music/playlists/{id}`'s body.
#[derive(Debug, Deserialize)]
pub struct PlaylistName {
    pub name: String,
}

/// `PUT /music/playlists/{id}/tracks`' body: the playlist's whole new order.
#[derive(Debug, Deserialize)]
pub struct PlaylistTracks {
    pub tracks: Vec<i64>,
}

/// `GET /music/albums/{id}/metadata/candidates?query=`' query string: without `query`, the
/// album's title and artist are searched for.
#[derive(Debug, Default, Deserialize)]
pub struct CandidatesQuery {
    pub query: Option<String>,
}

/// A MusicBrainz release an admin may match an album to.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReleaseCandidate {
    pub release_id: String,
    pub title: String,
    pub artist: Option<String>,
    pub year: Option<i64>,
    pub country: Option<String>,
    pub format: Option<String>,
    pub track_count: Option<i64>,
    pub release_type: Option<String>,
    /// How well it matches the search, 0 to 100.
    pub score: Option<i64>,
    /// It holds as many tracks as the album.
    pub same_track_count: bool,
    /// The Cover Art Archive's address of its small front cover, which may answer 404.
    pub cover_url: String,
}

/// What `GET /music/albums/{id}/metadata/candidates` answers: what was searched for, and the
/// releases found, best first.
#[derive(Debug, Serialize)]
pub struct ReleaseCandidates {
    pub query: String,
    pub candidates: Vec<ReleaseCandidate>,
}

/// `PUT /music/albums/{id}/metadata_source`'s body.
#[derive(Debug, Deserialize)]
pub struct ReleaseChoice {
    pub release_id: String,
}

/// The albums a bulk pass looks up: those of every library, or of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AlbumPassScope {
    All,
    Library(i64),
}

/// How far a bulk pass got. An album deleted, or matched by an admin, while it ran is counted
/// under none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct AlbumPassProgress {
    /// The albums of its scope never matched, in libraries that aren't sensitive.
    pub albums: usize,
    /// Matched to the release its tags name, or to the one release a search found that has its
    /// title, its artist and its track count.
    pub matched: usize,
    /// No release, or more than one, has its title, its artist and its track count.
    pub unmatched: usize,
    /// MusicBrainz couldn't be asked, or the match couldn't be stored.
    pub failed: usize,
}

/// The bulk pass that runs now.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunningAlbumPass {
    pub scope: AlbumPassScope,
    /// Unix seconds.
    pub started_at: i64,
    #[serde(flatten)]
    pub progress: AlbumPassProgress,
}

/// How a bulk pass ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AlbumPassOutcome {
    /// It looked up every album in its scope.
    Completed,
    /// MusicBrainz failed five lookups in a row, so the pass stopped; the albums left count as
    /// failed.
    ProviderUnavailable,
    /// It stopped early: the database couldn't be read, or it panicked.
    Failed,
}

/// The last bulk pass that ended.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FinishedAlbumPass {
    pub scope: AlbumPassScope,
    /// Unix seconds.
    pub started_at: i64,
    /// Unix seconds.
    pub finished_at: i64,
    pub outcome: AlbumPassOutcome,
    #[serde(flatten)]
    pub progress: AlbumPassProgress,
}

/// What `GET /music/metadata/scan/status` answers: the bulk pass that runs, and the last one that
/// ended.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct AlbumPassStatus {
    pub current: Option<RunningAlbumPass>,
    pub last: Option<FinishedAlbumPass>,
}
