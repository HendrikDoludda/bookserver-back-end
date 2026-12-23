//! Photos' rows: albums and photos, each with the columns a change to it names.

use serde::Serialize;

/// A folder with a photo in it or below it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PhotoAlbum {
    pub directory_id: i64,
    pub path: String,
    /// `None` for a top album.
    pub parent_id: Option<i64>,
}

pub enum PhotoAlbumColumns {
    DirectoryId,
    Path,
    ParentId,
}

impl AsRef<str> for PhotoAlbumColumns {
    fn as_ref(&self) -> &str {
        match self {
            PhotoAlbumColumns::DirectoryId => "directory_id",
            PhotoAlbumColumns::Path => "path",
            PhotoAlbumColumns::ParentId => "parent_id",
        }
    }
}

/// What a photo's file holds, whatever its name says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PhotoFormat {
    Jpeg,
    Png,
    WebP,
    Gif,
    Heic,
}

impl PhotoFormat {
    pub const ALL: [PhotoFormat; 5] = [
        PhotoFormat::Jpeg,
        PhotoFormat::Png,
        PhotoFormat::WebP,
        PhotoFormat::Gif,
        PhotoFormat::Heic,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            PhotoFormat::Jpeg => "jpeg",
            PhotoFormat::Png => "png",
            PhotoFormat::WebP => "webp",
            PhotoFormat::Gif => "gif",
            PhotoFormat::Heic => "heic",
        }
    }

    pub fn media_type(&self) -> &'static str {
        match self {
            PhotoFormat::Jpeg => "image/jpeg",
            PhotoFormat::Png => "image/png",
            PhotoFormat::WebP => "image/webp",
            PhotoFormat::Gif => "image/gif",
            PhotoFormat::Heic => "image/heic",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Photo {
    pub album_id: i64,
    pub directory_id: i64,
    pub file_path: String,
    pub format: PhotoFormat,
    /// `YYYY-MM-DDTHH:MM:SS`, as the camera's clock showed it.
    pub taken_at: String,
    /// As shown, once turned upright.
    pub width: i64,
    pub height: i64,
    pub camera: Option<String>,
    /// Whether the file names a place; the place itself stays in the file.
    pub has_location: bool,
    pub fingerprint: Option<String>,
    pub file_hash: String,
}

pub enum PhotoColumns {
    AlbumId,
    DirectoryId,
    FilePath,
    Format,
    TakenAt,
    Width,
    Height,
    Camera,
    HasLocation,
    Fingerprint,
    FileHash,
}

impl AsRef<str> for PhotoColumns {
    fn as_ref(&self) -> &str {
        match self {
            PhotoColumns::AlbumId => "album_id",
            PhotoColumns::DirectoryId => "directory_id",
            PhotoColumns::FilePath => "file_path",
            PhotoColumns::Format => "format",
            PhotoColumns::TakenAt => "taken_at",
            PhotoColumns::Width => "width",
            PhotoColumns::Height => "height",
            PhotoColumns::Camera => "camera",
            PhotoColumns::HasLocation => "has_location",
            PhotoColumns::Fingerprint => "fingerprint",
            PhotoColumns::FileHash => "file_hash",
        }
    }
}
