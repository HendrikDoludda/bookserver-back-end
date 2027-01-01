//! The bodies of the core's `/directories` routes.

use serde::{Deserialize, Serialize};

use crate::models::{Directory, LibraryType};

/// `POST /api/v1/directories`: the folder's path on the server; whether the scans read it, `true`
/// when left out; and whether a library of its own receives its series — named `library_name`, else
/// after the folder, and typed `library_type`, which is required then. `library_id` names a library
/// there already is instead: one of a type with one folder, that has none.
#[derive(Debug, Deserialize)]
pub struct NewDirectory {
    pub path: String,
    #[serde(default = "scanned_unless_said")]
    pub scanned: bool,
    pub create_library: bool,
    pub library_type: Option<LibraryType>,
    pub library_name: Option<String>,
    pub library_id: Option<i64>,
}

fn scanned_unless_said() -> bool {
    true
}

/// One added folder as an admin gets it: its canonical path, the library its series join with its
/// type, and whether the scans read it.
#[derive(Debug, Serialize)]
pub struct DirectorySummary {
    pub path: String,
    pub library_id: Option<i64>,
    pub library_type: Option<LibraryType>,
    pub scanned: bool,
    /// Whether the system reports its changes; the route fills it in from `FolderWatch`.
    pub watching: bool,
}

impl DirectorySummary {
    /// `directory`, whose library has the type `library_type`; not watched yet.
    pub fn new(directory: Directory, library_type: Option<LibraryType>) -> Self {
        DirectorySummary {
            path: directory.path,
            library_id: directory.library_id,
            library_type,
            scanned: directory.scanned,
            watching: false,
        }
    }
}
