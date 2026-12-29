use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, time::SystemTime};

use crate::metadata::MetadataProvider;

// === Book format model =======================================================
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BookFormat {
    Pdf,
    Epub,
    Cbz,
    ImageComic,
    /// One `.m4b` file.
    Audio,
    /// A folder of tracks (`audio_tracks.rs`).
    AudioFolder,
    None,
}

impl BookFormat {
    #[allow(
        clippy::should_implement_trait,
        reason = "infallible: unknown values map to `None`, so `FromStr` doesn't fit"
    )]
    pub fn from_str(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "pdf" => BookFormat::Pdf,
            "epub" => BookFormat::Epub,
            "cbz" => BookFormat::Cbz,
            "image_comic" => BookFormat::ImageComic,
            "audio" => BookFormat::Audio,
            "audio_folder" => BookFormat::AudioFolder,
            _ => BookFormat::None,
        }
    }
    pub fn as_str(&self) -> &str {
        match self {
            BookFormat::Pdf => "pdf",
            BookFormat::Epub => "epub",
            BookFormat::Cbz => "cbz",
            BookFormat::ImageComic => "image_comic",
            BookFormat::Audio => "audio",
            BookFormat::AudioFolder => "audio_folder",
            BookFormat::None => "none",
        }
    }

    /// Whether the book is listened to rather than read.
    pub fn is_audio(&self) -> bool {
        matches!(self, BookFormat::Audio | BookFormat::AudioFolder)
    }
}

// === Book language model =====================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BookLanguage {
    English,
    German,
    French,
    Spanish,
    Portuguese,
    Italian,
    Russian,
    Chinese,
    Japanese,
    // Catch-all for any other language
    Other(String),
}

impl BookLanguage {
    pub fn from_code(code: &str) -> Self {
        match code.to_lowercase().as_str() {
            "en" => BookLanguage::English,
            "de" => BookLanguage::German,
            "fr" => BookLanguage::French,
            "es" => BookLanguage::Spanish,
            "pt" => BookLanguage::Portuguese,
            "it" => BookLanguage::Italian,
            "ru" => BookLanguage::Russian,
            "zh" => BookLanguage::Chinese,
            "ja" => BookLanguage::Japanese,
            other => BookLanguage::Other(other.to_string()),
        }
    }

    pub fn to_code(&self) -> String {
        match self {
            BookLanguage::English => "en".to_string(),
            BookLanguage::German => "de".to_string(),
            BookLanguage::French => "fr".to_string(),
            BookLanguage::Spanish => "es".to_string(),
            BookLanguage::Portuguese => "pt".to_string(),
            BookLanguage::Italian => "it".to_string(),
            BookLanguage::Russian => "ru".to_string(),
            BookLanguage::Chinese => "zh".to_string(),
            BookLanguage::Japanese => "ja".to_string(),
            BookLanguage::Other(lang) => lang.clone(),
        }
    }

    /// Whether this is the scanner's placeholder for a file that names no language.
    pub fn is_unknown(&self) -> bool {
        matches!(self, BookLanguage::Other(code) if code.eq_ignore_ascii_case("unknown"))
    }
}

// === Reading direction and mode ==============================================

/// The direction a book's own file says it is read in; stored as text in
/// `books.reading_direction`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadingDirection {
    Rtl,
    Ltr,
}

impl ReadingDirection {
    pub fn as_str(&self) -> &'static str {
        match self {
            ReadingDirection::Rtl => "rtl",
            ReadingDirection::Ltr => "ltr",
        }
    }
}

/// How a user reads a series' books: page by page right to left or left to right, or the pages
/// in one scrolling column; stored as text in `reading_modes.mode`, and sent as `"rtl"` / `"ltr"` /
/// `"continuous"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadingMode {
    Rtl,
    Ltr,
    Continuous,
}

impl ReadingMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            ReadingMode::Rtl => "rtl",
            ReadingMode::Ltr => "ltr",
            ReadingMode::Continuous => "continuous",
        }
    }

    /// The mode `name` names, as [`as_str`](Self::as_str) writes it; `None` for any other text.
    pub fn from_name(name: &str) -> Option<Self> {
        [Self::Rtl, Self::Ltr, Self::Continuous]
            .into_iter()
            .find(|mode| mode.as_str() == name)
    }
}

impl From<ReadingDirection> for ReadingMode {
    fn from(direction: ReadingDirection) -> Self {
        match direction {
            ReadingDirection::Rtl => ReadingMode::Rtl,
            ReadingDirection::Ltr => ReadingMode::Ltr,
        }
    }
}

/// A user's progress in a book: their place, as its reader counts it — a page, or a flowing EPUB's
/// block, from 0 — out of `total`, and whether they finished it. Without a place for a book they
/// never opened, or only marked by hand.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ReadingProgress {
    pub position: Option<i64>,
    pub total: Option<i64>,
    pub finished: bool,
}

/// A place in a book: `position`, from 0, of the `total` its reader counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub position: i64,
    pub total: i64,
}

// === Book metadata model =====================================================
/// The author of a book the scanner found no author for.
pub const UNKNOWN_AUTHOR: &str = "Unknown Author";

/// A field of a book or a series an admin can set by hand, by the name the API gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandField {
    DisplayTitle,
    Authors,
    Description,
    Tags,
    VolumeNumber,
    ChapterNumber,
    StartReleaseYear,
    EndReleaseYear,
    Cover,
}

impl HandField {
    const ALL: [HandField; 9] = [
        HandField::DisplayTitle,
        HandField::Authors,
        HandField::Description,
        HandField::Tags,
        HandField::VolumeNumber,
        HandField::ChapterNumber,
        HandField::StartReleaseYear,
        HandField::EndReleaseYear,
        HandField::Cover,
    ];

    /// The name it is stored and sent under.
    pub fn as_str(self) -> &'static str {
        match self {
            HandField::DisplayTitle => "display_title",
            HandField::Authors => "authors",
            HandField::Description => "description",
            HandField::Tags => "tags",
            HandField::VolumeNumber => "volume_number",
            HandField::ChapterNumber => "chapter_number",
            HandField::StartReleaseYear => "start_release_year",
            HandField::EndReleaseYear => "end_release_year",
            HandField::Cover => "cover",
        }
    }
}

/// The fields of a book or a series set by hand, which no scan or online match writes. Stored as
/// their names joined by ",", as `tags` are; a name this version doesn't know is left out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandEdited(BTreeSet<HandField>);

impl HandEdited {
    pub fn contains(&self, field: HandField) -> bool {
        self.0.contains(&field)
    }

    /// Marks `field` set by hand, or unmarks it when `by_hand` is false.
    pub fn set(&mut self, field: HandField, by_hand: bool) {
        if by_hand {
            self.0.insert(field);
        } else {
            self.0.remove(&field);
        }
    }

    /// As a `hand_edited` column stores it.
    pub fn stored(&self) -> String {
        self.0
            .iter()
            .map(|field| field.as_str())
            .collect::<Vec<_>>()
            .join(",")
    }

    /// The fields `stored`, a `hand_edited` column, names.
    pub fn read(stored: &str) -> Self {
        HandEdited(
            stored
                .split(',')
                .filter_map(|name| {
                    HandField::ALL
                        .into_iter()
                        .find(|field| field.as_str() == name.trim())
                })
                .collect(),
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookMetadata {
    /// Parsed from the file's name: it decides the book's series and numbers.
    pub title: String,
    /// The title its file or its online match gives it; `None` while nothing does.
    pub display_title: Option<String>,
    /// `UNKNOWN_AUTHOR` until something names one.
    pub author: String,
    pub cover_image: Option<String>,
    pub format: BookFormat,
    pub tags: Vec<String>,
    pub description: Option<String>,
    pub file_path: String,
    pub language: BookLanguage,
    pub page_count: Option<i32>,
    /// A flowing EPUB's words; `None` for any other book, or one not counted yet.
    pub word_count: Option<i64>,
    /// An audio book's length in milliseconds, over all its tracks; `None` for any other book.
    pub duration_ms: Option<i64>,
    /// An audio book's narrator, as its tags state one; `None` for any other book.
    pub narrator: Option<String>,
    pub series: Option<i64>,
    pub volume_number: Option<i64>,
    pub chapter_number: Option<f64>,
    pub page_number: Option<i64>,
    pub file_hash: Option<String>,
    pub last_modified: Option<SystemTime>,
    pub file_size: Option<u64>,
    /// The direction the file states; `None` when it states none.
    pub reading_direction: Option<ReadingDirection>,
    /// The scanned folder the file lies in; `None` for a book scanned before folders were stored,
    /// which the next full scan deletes.
    pub directory_id: Option<i64>,
    /// What the file looked like when it was last read, to tell a changed one apart without
    /// reading it; never sent to clients.
    pub fingerprint: Option<String>,
    /// The scanner's `DETAILS_VERSION` when it last read the file's details; 0 before any did.
    pub details_version: i64,
    /// Its fields an admin set by hand.
    pub hand_edited: HandEdited,
}

/// A book's author and tags, with the series it is in: what the browse filters match.
#[derive(Debug, Clone, PartialEq)]
pub struct AuthorAndTags {
    pub series_id: i64,
    /// As stored: several names joined by ", ".
    pub author: String,
    pub tags: Vec<String>,
}

pub enum BookDatabaseColumns {
    Title,
    DisplayTitle,
    Author,
    CoverImage,
    Format,
    Tags,
    Description,
    FilePath,
    Language,
    PageCount,
    WordCount,
    DurationMs,
    Narrator,
    Series,
    VolumeNumber,
    ChapterNumber,
    PageNumber,
    FileHash,
    LastModified,
    FileSize,
    ReadingDirection,
    DirectoryId,
    Fingerprint,
    DetailsVersion,
    HandEdited,
}

impl AsRef<str> for BookDatabaseColumns {
    fn as_ref(&self) -> &str {
        match self {
            BookDatabaseColumns::Title => "title",
            BookDatabaseColumns::DisplayTitle => "display_title",
            BookDatabaseColumns::Author => "author",
            BookDatabaseColumns::CoverImage => "cover_image",
            BookDatabaseColumns::Format => "format",
            BookDatabaseColumns::Tags => "tags",
            BookDatabaseColumns::Description => "description",
            BookDatabaseColumns::FilePath => "file_path",
            BookDatabaseColumns::Language => "language",
            BookDatabaseColumns::PageCount => "page_count",
            BookDatabaseColumns::WordCount => "word_count",
            BookDatabaseColumns::DurationMs => "duration_ms",
            BookDatabaseColumns::Narrator => "narrator",
            BookDatabaseColumns::Series => "series",
            BookDatabaseColumns::VolumeNumber => "volume_number",
            BookDatabaseColumns::ChapterNumber => "chapter_number",
            BookDatabaseColumns::PageNumber => "page_number",
            BookDatabaseColumns::FileHash => "file_hash",
            BookDatabaseColumns::LastModified => "last_modified",
            BookDatabaseColumns::FileSize => "file_size",
            BookDatabaseColumns::ReadingDirection => "reading_direction",
            BookDatabaseColumns::DirectoryId => "directory_id",
            BookDatabaseColumns::Fingerprint => "fingerprint",
            BookDatabaseColumns::DetailsVersion => "details_version",
            BookDatabaseColumns::HandEdited => "hand_edited",
        }
    }
}

// === Book series metadata model ==============================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookSeriesMetadata {
    pub name: String,
    /// What the scanner finds the series by: the name it was first found under, lowercased. A
    /// rename leaves it as it is.
    pub match_key: String,
    pub description: Option<String>,
    pub cover_image: Option<String>,
    pub start_release_year: Option<i64>,
    pub end_release_year: Option<i64>,
    /// Never looked up online, nor is any series of a sensitive library.
    pub is_sensitive: bool,
    /// Its fields an admin set by hand.
    pub hand_edited: HandEdited,
}

pub enum SeriesDatabaseColumns {
    Name,
    Description,
    CoverImage,
    StartReleaseYear,
    EndReleaseYear,
    IsSensitive,
    HandEdited,
}

impl AsRef<str> for SeriesDatabaseColumns {
    fn as_ref(&self) -> &str {
        match self {
            SeriesDatabaseColumns::Name => "name",
            SeriesDatabaseColumns::Description => "description",
            SeriesDatabaseColumns::CoverImage => "cover_image",
            SeriesDatabaseColumns::StartReleaseYear => "start_release_year",
            SeriesDatabaseColumns::EndReleaseYear => "end_release_year",
            SeriesDatabaseColumns::IsSensitive => "is_sensitive",
            SeriesDatabaseColumns::HandEdited => "hand_edited",
        }
    }
}

// === Books' library model ===================================================
/// Books' fields of a library row, whose core fields are `LibraryMetadata`'s. The default is a
/// new library's: its columns' defaults.
///
/// It has no `Delete`, so it can't remove the core's row by id:
///
/// ```compile_fail
/// # use bookserver_books::book_models::BookLibraryMetadata;
/// # use bookserver_core::db::Database;
/// # fn remove(conn: &rusqlite::Connection) {
/// Database::remove_entry_with_connection::<BookLibraryMetadata>(conn, 1);
/// # }
/// ```
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BookLibraryMetadata {
    /// The cover an admin chose for it; `None` shows its first series' cover.
    pub cover_image: Option<String>,
    /// Online lookups of its series include entries a provider marks adult.
    pub adult_metadata: bool,
    /// The provider its series are looked up through, chosen by an admin; `None` for its type's
    /// default (`provider_of_library`).
    pub metadata_provider: Option<MetadataProvider>,
}

pub enum BookLibraryDatabaseColumns {
    CoverImage,
    AdultMetadata,
    MetadataProvider,
}

impl AsRef<str> for BookLibraryDatabaseColumns {
    fn as_ref(&self) -> &str {
        match self {
            BookLibraryDatabaseColumns::CoverImage => "cover_image",
            BookLibraryDatabaseColumns::AdultMetadata => "adult_metadata",
            BookLibraryDatabaseColumns::MetadataProvider => "metadata_provider",
        }
    }
}

// === Book chapter model ======================================================
/// A chapter an admin added to a book by hand: its name, and the page it starts on, counted from 0.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BookChapter {
    pub book_id: i64,
    pub name: String,
    pub page: i64,
}

pub enum BookChapterDatabaseColumns {
    BookId,
    Name,
    Page,
}

impl AsRef<str> for BookChapterDatabaseColumns {
    fn as_ref(&self) -> &str {
        match self {
            BookChapterDatabaseColumns::BookId => "book_id",
            BookChapterDatabaseColumns::Name => "name",
            BookChapterDatabaseColumns::Page => "page",
        }
    }
}

// === Checkpoint model ========================================================
/// A place an admin marked in a book where an arc of its series, or a sub-arc of one, starts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Checkpoint {
    pub book_id: i64,
    /// Counted from 0, as read state counts a place: a page, or a flowing EPUB's block.
    pub position: i64,
    /// A flowing EPUB's block count when the place was set; `None` for a book with pages.
    pub total: Option<i64>,
    pub name: String,
    pub description: Option<String>,
    /// The arc it is a sub-arc of.
    pub parent_id: Option<i64>,
}

pub enum CheckpointDatabaseColumns {
    BookId,
    Position,
    Total,
    Name,
    Description,
    ParentId,
}

impl AsRef<str> for CheckpointDatabaseColumns {
    fn as_ref(&self) -> &str {
        match self {
            CheckpointDatabaseColumns::BookId => "book_id",
            CheckpointDatabaseColumns::Position => "position",
            CheckpointDatabaseColumns::Total => "total",
            CheckpointDatabaseColumns::Name => "name",
            CheckpointDatabaseColumns::Description => "description",
            CheckpointDatabaseColumns::ParentId => "parent_id",
        }
    }
}

// === PDF annotation model ====================================================
/// What a user marked in a PDF: a highlight, or with a comment a commented one.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PdfAnnotation {
    /// Never answered: a user reads only their own.
    #[serde(skip)]
    pub user_id: i64,
    pub book_id: i64,
    /// Counted from 0.
    pub page: i64,
    /// Each `[left, top, right, bottom]`, from 0 to 1 of the page as shown, from its top left.
    pub rects: Vec<[f64; 4]>,
    pub comment: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

pub enum PdfAnnotationDatabaseColumns {
    UserId,
    BookId,
    Comment,
    UpdatedAt,
}

impl AsRef<str> for PdfAnnotationDatabaseColumns {
    fn as_ref(&self) -> &str {
        match self {
            PdfAnnotationDatabaseColumns::UserId => "user_id",
            PdfAnnotationDatabaseColumns::BookId => "book_id",
            PdfAnnotationDatabaseColumns::Comment => "comment",
            PdfAnnotationDatabaseColumns::UpdatedAt => "updated_at",
        }
    }
}

// === Series-Library connection model =========================================
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeriesLibraryConnection {
    pub series_id: i64,
    pub library_id: i64,
}

pub enum SeriesLibraryConnectionDatabaseColumns {
    SeriesId,
    LibraryId,
}

impl AsRef<str> for SeriesLibraryConnectionDatabaseColumns {
    fn as_ref(&self) -> &str {
        match self {
            SeriesLibraryConnectionDatabaseColumns::SeriesId => "series_id",
            SeriesLibraryConnectionDatabaseColumns::LibraryId => "library_id",
        }
    }
}

// === Series match key model ==================================================
/// A key the series answers to besides its own `match_key`: one of a series merged into it.
#[derive(Debug, Clone)]
pub struct SeriesMatchKey {
    pub series_id: i64,
    pub match_key: String,
}

// === Parsed Name model =======================================================
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParsedName {
    pub title: String,
    pub volume_number: Option<i64>,
    pub chapter_number: Option<f64>,
    pub page_number: Option<i64>,
}
