//! The bodies of the upload routes: the folders inside an added directory, and what the scan will
//! make of files before they are sent.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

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

/// One file of a preview: why its upload would be refused, or what the scan will make of it.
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
        /// What the module that reads the directory says of it, beside its name; in a directory the
        /// server doesn't scan, a [`MediaPreview`].
        #[serde(flatten)]
        fields: Map<String, Value>,
    },
}

/// A video, subtitle, artwork or `.nfo` file in a directory the server doesn't scan: it is no book,
/// its title is its name.
// The apps already released read a book's fields here too.
#[derive(Debug, Serialize)]
pub struct MediaPreview<'a> {
    kind: &'static str,
    title: &'a str,
    series: Option<()>,
    volume: Option<()>,
    chapter: Option<()>,
}

impl<'a> MediaPreview<'a> {
    pub fn named(name: &'a str) -> Self {
        MediaPreview {
            kind: "media",
            title: name,
            series: None,
            volume: None,
            chapter: None,
        }
    }
}

/// `PUT /directories/{id}/files/{*path}`'s answer: where the file was stored inside its directory,
/// `/` between the names, the existing folders spelled as the disk spells them.
#[derive(Debug, Serialize)]
pub struct UploadedFile {
    pub path: String,
}
