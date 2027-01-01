//! Video's rows: movies, shows, seasons, episodes, and the files they play from with their tracks
//! and chapters.

use serde::{Deserialize, Serialize};

/// What a movie's and a show's row both hold, in a table each.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Work {
    pub directory_id: i64,
    pub title: String,
    pub year: Option<i64>,
    pub match_key: String,
    pub tmdb_id: Option<i64>,
    pub tvdb_id: Option<i64>,
    pub imdb_id: Option<String>,
    pub poster_image: Option<String>,
    pub backdrop_image: Option<String>,
    pub pictures_fingerprint: Option<String>,
}

pub enum WorkColumns {
    DirectoryId,
    Title,
    Year,
    MatchKey,
    TmdbId,
    TvdbId,
    ImdbId,
    PosterImage,
    BackdropImage,
    PicturesFingerprint,
}

impl AsRef<str> for WorkColumns {
    fn as_ref(&self) -> &str {
        match self {
            WorkColumns::DirectoryId => "directory_id",
            WorkColumns::Title => "title",
            WorkColumns::Year => "year",
            WorkColumns::MatchKey => "match_key",
            WorkColumns::TmdbId => "tmdb_id",
            WorkColumns::TvdbId => "tvdb_id",
            WorkColumns::ImdbId => "imdb_id",
            WorkColumns::PosterImage => "poster_image",
            WorkColumns::BackdropImage => "backdrop_image",
            WorkColumns::PicturesFingerprint => "pictures_fingerprint",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Movie(pub Work);

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Show(pub Work);

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Season {
    pub show_id: i64,
    /// 0 for the specials.
    pub number: i64,
    pub poster_image: Option<String>,
    pub pictures_fingerprint: Option<String>,
}

pub enum SeasonColumns {
    ShowId,
    Number,
    PosterImage,
    PicturesFingerprint,
}

impl AsRef<str> for SeasonColumns {
    fn as_ref(&self) -> &str {
        match self {
            SeasonColumns::ShowId => "show_id",
            SeasonColumns::Number => "number",
            SeasonColumns::PosterImage => "poster_image",
            SeasonColumns::PicturesFingerprint => "pictures_fingerprint",
        }
    }
}

/// An episode, known by its number or by the day it aired, never both.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Episode {
    pub season_id: i64,
    pub number: Option<i64>,
    /// `YYYY-MM-DD`.
    pub aired_on: Option<String>,
    pub title: Option<String>,
    pub still_image: Option<String>,
    pub pictures_fingerprint: Option<String>,
}

pub enum EpisodeColumns {
    SeasonId,
    Number,
    AiredOn,
    Title,
    StillImage,
    PicturesFingerprint,
}

impl AsRef<str> for EpisodeColumns {
    fn as_ref(&self) -> &str {
        match self {
            EpisodeColumns::SeasonId => "season_id",
            EpisodeColumns::Number => "number",
            EpisodeColumns::AiredOn => "aired_on",
            EpisodeColumns::Title => "title",
            EpisodeColumns::StillImage => "still_image",
            EpisodeColumns::PicturesFingerprint => "pictures_fingerprint",
        }
    }
}

/// How a file holds its streams, whatever its name says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Container {
    /// `.mkv` and `.webm`.
    Matroska,
    /// `.mp4`, `.m4v` and `.mov`.
    Mp4,
    Avi,
    /// `.ts` and `.m2ts`.
    MpegTs,
}

impl Container {
    pub const ALL: [Container; 4] = [
        Container::Matroska,
        Container::Mp4,
        Container::Avi,
        Container::MpegTs,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Container::Matroska => "matroska",
            Container::Mp4 => "mp4",
            Container::Avi => "avi",
            Container::MpegTs => "mpegts",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VideoFile {
    pub directory_id: i64,
    /// `None` for a file of episodes.
    pub movie_id: Option<i64>,
    pub file_path: String,
    pub version: Option<String>,
    pub container: Container,
    pub size: i64,
    pub duration_ms: Option<i64>,
    /// Bits a second.
    pub bitrate: Option<i64>,
    pub fingerprint: Option<String>,
    pub file_hash: String,
}

pub enum VideoFileColumns {
    DirectoryId,
    MovieId,
    FilePath,
    Version,
    Container,
    Size,
    DurationMs,
    Bitrate,
    Fingerprint,
    FileHash,
}

impl AsRef<str> for VideoFileColumns {
    fn as_ref(&self) -> &str {
        match self {
            VideoFileColumns::DirectoryId => "directory_id",
            VideoFileColumns::MovieId => "movie_id",
            VideoFileColumns::FilePath => "file_path",
            VideoFileColumns::Version => "version",
            VideoFileColumns::Container => "container",
            VideoFileColumns::Size => "size",
            VideoFileColumns::DurationMs => "duration_ms",
            VideoFileColumns::Bitrate => "bitrate",
            VideoFileColumns::Fingerprint => "fingerprint",
            VideoFileColumns::FileHash => "file_hash",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TrackKind {
    Video,
    Audio,
    Subtitle,
}

impl TrackKind {
    pub const ALL: [TrackKind; 3] = [TrackKind::Video, TrackKind::Audio, TrackKind::Subtitle];

    pub fn as_str(&self) -> &'static str {
        match self {
            TrackKind::Video => "video",
            TrackKind::Audio => "audio",
            TrackKind::Subtitle => "subtitle",
        }
    }
}

/// The high dynamic range a picture is in, Dolby Vision apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Hdr {
    Hdr10,
    Hlg,
}

impl Hdr {
    pub const ALL: [Hdr; 2] = [Hdr::Hdr10, Hdr::Hlg];

    pub fn as_str(&self) -> &'static str {
        match self {
            Hdr::Hdr10 => "hdr10",
            Hdr::Hlg => "hlg",
        }
    }
}

/// Where a track lies.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackSource {
    /// Inside the video file, by its number among the streams.
    Stream(i64),
    /// A subtitle file beside it, by its path.
    File(String),
}

/// A video, audio or subtitle track, without the file it belongs to.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Track {
    pub kind: TrackKind,
    pub source: TrackSource,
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

impl Track {
    /// A track of `kind` at `source` in `codec`, of which nothing else is known.
    pub fn new(kind: TrackKind, source: TrackSource, codec: String) -> Self {
        Track {
            kind,
            source,
            codec,
            profile: None,
            language: None,
            title: None,
            width: None,
            height: None,
            frame_rate: None,
            interlaced: false,
            hdr: None,
            dolby_vision_profile: None,
            dolby_vision_compatibility: None,
            channels: None,
            is_default: false,
            is_forced: false,
            is_hearing_impaired: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Chapter {
    pub start_ms: i64,
    pub title: Option<String>,
}

/// Where the details of a movie or a show come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Tmdb,
    /// Shows only, in English only.
    TvMaze,
}

impl Source {
    /// In the order they are asked.
    pub const ALL: [Source; 2] = [Source::Tmdb, Source::TvMaze];

    pub const fn as_str(&self) -> &'static str {
        match self {
            Source::Tmdb => "tmdb",
            Source::TvMaze => "tvmaze",
        }
    }
}

/// Who matched a movie or a show to its entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MatchedBy {
    /// An admin; no pass changes it.
    Admin,
    /// A pass, which was certain.
    Auto,
}

impl MatchedBy {
    pub const ALL: [MatchedBy; 2] = [MatchedBy::Admin, MatchedBy::Auto];

    pub fn as_str(&self) -> &'static str {
        match self {
            MatchedBy::Admin => "admin",
            MatchedBy::Auto => "auto",
        }
    }
}

/// Whether a show still gets new episodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ShowStatus {
    Running,
    Ended,
}

impl ShowStatus {
    pub const ALL: [ShowStatus; 2] = [ShowStatus::Running, ShowStatus::Ended];

    pub fn as_str(&self) -> &'static str {
        match self {
            ShowStatus::Running => "running",
            ShowStatus::Ended => "ended",
        }
    }
}

/// What someone did for a movie or a show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CreditKind {
    Actor,
    Director,
    Writer,
    /// Who thought a show up.
    Creator,
}

impl CreditKind {
    pub const ALL: [CreditKind; 4] = [
        CreditKind::Actor,
        CreditKind::Director,
        CreditKind::Writer,
        CreditKind::Creator,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            CreditKind::Actor => "actor",
            CreditKind::Director => "director",
            CreditKind::Writer => "writer",
            CreditKind::Creator => "creator",
        }
    }
}
