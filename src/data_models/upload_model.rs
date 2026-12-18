//! The bodies of the upload routes: the folders inside an added directory, and what the scan will
//! make of files before they are sent.

use serde::{Deserialize, Serialize};

/// `GET /directories/{id}/folders`' query string: the folder whose folders are listed, `/` between
/// its names; left out for the directory's own folder.
#[derive(Debug, Default, Deserialize)]
pub struct FolderQuery {
    #[serde(default)]
    pub path: String,
}

/// `POST /directories/{id}/upload_previews`' body: the folder the files go into, as
/// [`FolderQuery`]'s `path`, and their names.
#[derive(Debug, Deserialize)]
pub struct UploadPreviewRequest {
    #[serde(default)]
    pub folder: String,
    pub names: Vec<String>,
}

/// What the scan will make of each file of a preview, in the order they were sent, the folder they
/// go into, and the room uploads into it have.
#[derive(Debug, Serialize)]
pub struct UploadPreview {
    /// The folder as it will be on disk, `/` between its names: the existing ones spelled as the
    /// disk spells them, the rest as typed; empty for the directory's own folder.
    pub folder: String,
    /// The folders of `folder` an upload makes, from the outermost.
    pub new_folders: Vec<String>,
    /// The bytes uploads into the folder may still take on its drive.
    pub room: u64,
    pub files: Vec<FilePreview>,
}

/// One file of a preview: why its upload would be refused, or the book the scan will make of it —
/// in a directory the server doesn't scan, a media file named as sent.
#[derive(Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum FilePreview {
    Refused {
        name: String,
        /// The error key its upload would answer.
        problem: &'static str,
    },
    Accepted {
        name: String,
        kind: FileKind,
        /// The book's title as the scan reads it from the names; a new series is named after it. A
        /// media file's name.
        title: String,
        /// The series the book joins, under its current name; `None` when it starts a new one.
        series: Option<PreviewSeries>,
        volume: Option<i64>,
        chapter: Option<f64>,
    },
}

/// What a file is to the scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileKind {
    /// A PDF, EPUB, CBZ or M4B: a book of its own.
    Book,
    /// A page image: a page of its folder's book.
    Page,
    /// A folder of pages' `ComicInfo.xml`, read with its pages.
    ComicInfo,
    /// An audio file: a track of its folder's audio book.
    Track,
    /// A `cover` or `folder` image beside tracks: their book's cover.
    Cover,
    /// A video, subtitle, artwork or `.nfo` file, in a directory the server doesn't scan.
    Media,
}

/// `PUT /directories/{id}/files/{*path}`'s answer: where the file was stored inside its directory,
/// `/` between the names, the existing folders spelled as the disk spells them.
#[derive(Debug, Serialize)]
pub struct UploadedFile {
    pub path: String,
}

/// The series a previewed book joins.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PreviewSeries {
    pub id: i64,
    pub name: String,
}
