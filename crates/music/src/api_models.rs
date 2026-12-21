//! What music's routes read from a request and answer.

use serde::{Deserialize, Serialize};

use bookserver_core::{listing::SortDirection, models::WithId};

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
    /// By its year; the albums without one last.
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

/// An album as a list shows it; its id is beside it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AlbumEntry {
    pub title: String,
    /// `A` to `Z`, or `#`, as `listing::initial` files its title.
    pub initial: char,
    /// Its one main artist: its album artist, else the first artist all its tracks share.
    pub artist: Option<ArtistName>,
    /// No album artist, and its tracks' first artists are several.
    pub various_artists: bool,
    pub year: Option<i64>,
    pub track_count: i64,
    /// Its tracks' lengths together; a track of no known length counts as none.
    pub duration_ms: i64,
    pub has_cover: bool,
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
