//! What a preview says about a book's file before it is sent.

use serde::Serialize;

/// The book the scan will make of a file, beside its name in a preview.
#[derive(Debug, Serialize)]
pub struct BookPreview {
    pub kind: FileKind,
    /// The book's title as the scan reads it from the names; a new series is named after it.
    pub title: String,
    /// The series the book joins, under its current name; `None` when it starts a new one.
    pub series: Option<PreviewSeries>,
    pub volume: Option<i64>,
    pub chapter: Option<f64>,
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
}

/// The series a previewed book joins.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PreviewSeries {
    pub id: i64,
    pub name: String,
}
