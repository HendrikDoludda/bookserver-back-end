//! What photos' routes read from a request and answer.

use serde::{Deserialize, Serialize};

use crate::photo_models::PhotoFormat;
use bookserver_core::models::WithId;

/// Which photos a count or an album is asked for.
#[derive(Debug, Deserialize)]
pub struct HeicQuery {
    /// `false` leaves HEIC photos out, for a device that can't show them.
    pub heic: Option<bool>,
}

/// A page of photos.
#[derive(Debug, Deserialize)]
pub struct PhotoListQuery {
    /// As [`HeicQuery::heic`].
    pub heic: Option<bool>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

/// `GET /photos/libraries/{id}/months`: the library's photos, counted.
#[derive(Debug, PartialEq, Serialize)]
pub struct PhotoMonths {
    /// Every photo, those a request leaves out too.
    pub photo_count: i64,
    /// The photos the library's list holds.
    pub listed_count: i64,
    /// Each month with a listed photo, the newest first: summed up, the offset in the list at
    /// which a month starts.
    pub months: Vec<MonthCount>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct MonthCount {
    /// `YYYY-MM`.
    pub month: String,
    pub count: i64,
}

/// A photo in a list: what lays it out before its picture arrives.
#[derive(Debug, PartialEq, Serialize)]
pub struct PhotoEntry {
    /// `YYYY-MM-DDTHH:MM:SS`, as the camera's clock showed it.
    pub taken_at: String,
    /// As shown, once turned upright.
    pub width: i64,
    pub height: i64,
    pub format: PhotoFormat,
}

/// `GET /photos/items/{id}`.
#[derive(Debug, PartialEq, Serialize)]
pub struct PhotoItem {
    #[serde(flatten)]
    pub entry: PhotoEntry,
    /// Its file's name, never where it lies.
    pub file_name: String,
    pub album_id: i64,
    pub album_name: String,
    pub camera: Option<String>,
    /// Whether the original names a place; the place itself is never answered.
    pub has_location: bool,
}

/// An album in a list.
#[derive(Debug, PartialEq, Serialize)]
pub struct AlbumEntry {
    /// Its folder's name, never where it lies.
    pub name: String,
    /// The photos in it and in every album below it.
    pub total_photo_count: i64,
    /// Whose thumbnail stands for it: its earliest photo, else the earliest below it.
    pub cover_photo_id: Option<i64>,
}

/// `GET /photos/albums/{id}`.
#[derive(Debug, Serialize)]
pub struct AlbumDetails {
    pub name: String,
    /// `None` for a top album.
    pub parent_id: Option<i64>,
    /// Every photo directly in it, those a request leaves out too.
    pub photo_count: i64,
    /// The photos the album's list holds.
    pub listed_count: i64,
    pub albums: Vec<WithId<AlbumEntry>>,
}
