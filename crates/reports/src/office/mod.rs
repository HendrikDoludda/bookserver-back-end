//! What Word, Excel and PowerPoint files share: a zip of XML parts, untrusted and possibly hostile.

pub mod package;
pub mod text;
pub mod theme;
pub mod xml;

use serde::Serialize;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum OfficeError {
    /// Broken, encrypted, or no document of its kind at all.
    #[error("The file is no document the server can read")]
    Unreadable,
    #[error("The document is larger than the server reads")]
    TooLarge,
    /// What was sent can't be an edit of this document.
    #[error("The changes don't fit the document")]
    Misfit,
    #[error("A formula sent isn't one Excel can read")]
    Formula,
    #[error("Excel takes no such name for a sheet")]
    SheetName,
    #[error("Another sheet has this name")]
    SheetNameTaken,
    /// Something else in the file needs the sheet, or names it where the server can't follow.
    #[error("The sheet can't be changed without the rest of the file")]
    SheetInUse,
}

/// Why a document can only be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadOnly {
    /// Any change breaks its signature.
    Signed,
    /// Its author limited what may be changed.
    Protected,
    /// It is in the strict variant of the format.
    Strict,
}
