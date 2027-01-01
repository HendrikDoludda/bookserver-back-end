//! What the routes of playbacks and conversions are asked with and answer.

use serde::{Deserialize, Serialize};

use crate::conversion::encoders::Encoder;

/// What a device plays, by ffmpeg's names.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Device {
    /// As a file's `container` names them.
    pub containers: Vec<String>,
    pub video_codecs: Vec<String>,
    pub audio_codecs: Vec<String>,
    /// Those it shows from inside a file.
    pub subtitle_codecs: Vec<String>,
}

/// `POST /video/files/{id}/playbacks`' body.
#[derive(Debug, Clone, Deserialize)]
pub struct PlaybackRequest {
    pub device: Device,
    /// The sound to play; `None` for none.
    pub audio_track_id: Option<i64>,
    /// The subtitle to show; one beside the file is the device's own matter.
    pub subtitle_track_id: Option<i64>,
    /// Bits a second the connection takes; `None` for any.
    pub max_bitrate: Option<i64>,
    /// Asks for a picture that is easy to decode, whatever the device plays.
    #[serde(default)]
    pub convert: bool,
}

/// Why a file doesn't suit a playback as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Container,
    VideoCodec,
    AudioCodec,
    Bitrate,
    Subtitle,
    /// The device is too slow for it.
    Device,
}

/// How a file is played.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlaybackAnswer {
    /// The converted stream at `/video/playbacks/{id}/playlist.m3u8`; `None` for the file as it is.
    pub playback_id: Option<String>,
    /// Why it is converted.
    pub reasons: Vec<Reason>,
    /// What stays in the way, as this server doesn't convert it: the device may try.
    pub unmet: Vec<Reason>,
    /// Whether this server converts the file's picture, for a lower bitrate or a slow device.
    pub converts_picture: bool,
    /// Whether it converts a sound of the file that the device doesn't play.
    pub converts_sound: bool,
    /// The subtitle tracks inside a converted stream, in their order there.
    pub subtitle_track_ids: Vec<i64>,
    /// The subtitle drawn into a converted picture.
    pub drawn_subtitle_track_id: Option<i64>,
}

/// Whose picture is converted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pictures {
    Off,
    /// Files up to 1080p.
    Hd,
    All,
}

impl Pictures {
    pub const ALL: [Pictures; 3] = [Pictures::Off, Pictures::Hd, Pictures::All];

    pub fn as_str(&self) -> &'static str {
        match self {
            Pictures::Off => "off",
            Pictures::Hd => "hd",
            Pictures::All => "all",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversionSettings {
    pub pictures: Pictures,
    /// How many pictures are converted at a time.
    pub at_once: i64,
}

/// The settings with what this computer can do.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ConversionOverview {
    #[serde(flatten)]
    pub settings: ConversionSettings,
    /// `None` when nothing is converted here at all.
    pub encoder: Option<Encoder>,
    pub converts_hdr: bool,
}

/// A conversion under way.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RunningConversion {
    pub id: String,
    pub username: String,
    /// The movie's or the show's.
    pub title: String,
    pub season_number: Option<i64>,
    pub episode_number: Option<i64>,
    /// Whether the picture is converted, or only the sound.
    pub picture: bool,
    pub running_seconds: u64,
}
