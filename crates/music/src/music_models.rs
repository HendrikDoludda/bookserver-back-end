//! Music's rows: artists, albums, tracks, playlists and what MusicBrainz states of an album, each
//! with the columns a change to it names.

use serde::Serialize;

/// An artist: one row per name across the server, found by its `match_key`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MusicArtist {
    /// As first found.
    pub name: String,
    pub match_key: String,
}

pub enum MusicArtistColumns {
    Name,
    MatchKey,
}

impl AsRef<str> for MusicArtistColumns {
    fn as_ref(&self) -> &str {
        match self {
            MusicArtistColumns::Name => "name",
            MusicArtistColumns::MatchKey => "match_key",
        }
    }
}

/// An album of one added directory, found there by its `match_key`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MusicAlbum {
    pub directory_id: i64,
    /// As its first found track names it.
    pub title: String,
    pub album_artist_id: Option<i64>,
    pub match_key: String,
    pub year: Option<i64>,
    pub cover_image: Option<String>,
    /// The MusicBrainz release its tracks' tags name, as the first track naming one names it.
    pub tagged_release_id: Option<String>,
}

pub enum MusicAlbumColumns {
    DirectoryId,
    Title,
    AlbumArtistId,
    MatchKey,
    Year,
    CoverImage,
    TaggedReleaseId,
}

impl AsRef<str> for MusicAlbumColumns {
    fn as_ref(&self) -> &str {
        match self {
            MusicAlbumColumns::DirectoryId => "directory_id",
            MusicAlbumColumns::Title => "title",
            MusicAlbumColumns::AlbumArtistId => "album_artist_id",
            MusicAlbumColumns::MatchKey => "match_key",
            MusicAlbumColumns::Year => "year",
            MusicAlbumColumns::CoverImage => "cover_image",
            MusicAlbumColumns::TaggedReleaseId => "tagged_release_id",
        }
    }
}

/// An audio file of an added directory; its artists, in order, are `music_track_artists`'.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MusicTrack {
    pub album_id: i64,
    pub directory_id: i64,
    pub file_path: String,
    pub title: String,
    pub disc_number: Option<i64>,
    pub track_number: Option<i64>,
    pub genres: Option<String>,
    pub duration_ms: Option<i64>,
    pub fingerprint: Option<String>,
    pub file_hash: Option<String>,
}

pub enum MusicTrackColumns {
    AlbumId,
    DirectoryId,
    FilePath,
    Title,
    DiscNumber,
    TrackNumber,
    Genres,
    DurationMs,
    Fingerprint,
    FileHash,
}

impl AsRef<str> for MusicTrackColumns {
    fn as_ref(&self) -> &str {
        match self {
            MusicTrackColumns::AlbumId => "album_id",
            MusicTrackColumns::DirectoryId => "directory_id",
            MusicTrackColumns::FilePath => "file_path",
            MusicTrackColumns::Title => "title",
            MusicTrackColumns::DiscNumber => "disc_number",
            MusicTrackColumns::TrackNumber => "track_number",
            MusicTrackColumns::Genres => "genres",
            MusicTrackColumns::DurationMs => "duration_ms",
            MusicTrackColumns::Fingerprint => "fingerprint",
            MusicTrackColumns::FileHash => "file_hash",
        }
    }
}

/// A user's playlist; its tracks, in order, are `music_playlist_entries`'.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MusicPlaylist {
    pub user_id: i64,
    pub name: String,
}

pub enum MusicPlaylistColumns {
    UserId,
    Name,
}

impl AsRef<str> for MusicPlaylistColumns {
    fn as_ref(&self) -> &str {
        match self {
            MusicPlaylistColumns::UserId => "user_id",
            MusicPlaylistColumns::Name => "name",
        }
    }
}

/// Who matched an album to its MusicBrainz release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchedBy {
    Admin,
    /// The bulk pass.
    Auto,
}

impl MatchedBy {
    /// The name it is stored and answered under.
    pub fn as_str(self) -> &'static str {
        match self {
            MatchedBy::Admin => "admin",
            MatchedBy::Auto => "auto",
        }
    }
}

/// What MusicBrainz states of an album matched to one of its releases, kept apart from the
/// album's own row, which its files' tags fill.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MusicAlbumMetadata {
    pub album_id: i64,
    pub release_id: String,
    pub year: Option<i64>,
    /// Joined by ", ".
    pub genres: Option<String>,
    /// Its release group's primary type: `Album`, `Single`, `EP`, …
    pub release_type: Option<String>,
    pub cover_image: Option<String>,
    /// 0 to 100.
    pub score: i64,
    pub matched_by: MatchedBy,
    pub matched_at: i64,
}

pub enum MusicAlbumMetadataColumns {
    AlbumId,
    ReleaseId,
    Year,
    Genres,
    ReleaseType,
    CoverImage,
    Score,
    MatchedBy,
    MatchedAt,
}

impl AsRef<str> for MusicAlbumMetadataColumns {
    fn as_ref(&self) -> &str {
        match self {
            MusicAlbumMetadataColumns::AlbumId => "album_id",
            MusicAlbumMetadataColumns::ReleaseId => "release_id",
            MusicAlbumMetadataColumns::Year => "year",
            MusicAlbumMetadataColumns::Genres => "genres",
            MusicAlbumMetadataColumns::ReleaseType => "release_type",
            MusicAlbumMetadataColumns::CoverImage => "cover_image",
            MusicAlbumMetadataColumns::Score => "score",
            MusicAlbumMetadataColumns::MatchedBy => "matched_by",
            MusicAlbumMetadataColumns::MatchedAt => "matched_at",
        }
    }
}
