use std::path::Path;

use serde::{Deserialize, Serialize, Serializer};

use super::present;
use crate::{
    book_models::{
        BookLibraryMetadata, BookMetadata, BookSeriesMetadata, HandEdited, ReadingMode,
        ReadingProgress,
    },
    db::checked_unix_time,
    metadata::{provider_of_library, MetadataProvider},
    models::{Directory, LibraryMetadata, LibraryType, WithId},
};

/// One library as the library list sends it, and how many series it holds — never its stored
/// cover path: covers are reached through `GET /covers/library/{id}`.
#[derive(Debug, Serialize)]
pub struct LibrarySummary {
    pub name: String,
    pub library_type: LibraryType,
    pub description: Option<String>,
    /// None of its series is looked up online.
    pub is_sensitive: bool,
    pub adult_metadata: bool,
    /// The provider its series are looked up through — the admin's choice, else its type's
    /// default; `None` for a type no provider covers.
    pub metadata_provider: Option<MetadataProvider>,
    pub series_count: i64,
}

impl LibrarySummary {
    pub fn new(library: LibraryMetadata, books: BookLibraryMetadata, series_count: i64) -> Self {
        LibrarySummary {
            name: library.name,
            library_type: library.library_type,
            description: library.description,
            is_sensitive: library.is_sensitive,
            adult_metadata: books.adult_metadata,
            metadata_provider: provider_of_library(library.library_type, books.metadata_provider),
            series_count,
        }
    }
}

/// One library as `GET /libraries` lists it: its summary, how many books its series hold, how
/// many of them the calling user finished, and the mode they chose for its series.
#[derive(Debug, Serialize)]
pub struct LibraryOverview {
    #[serde(flatten)]
    pub library: LibrarySummary,
    pub book_count: i64,
    pub finished_count: i64,
    /// `None` while the user has chosen none.
    pub reading_mode: Option<ReadingMode>,
}

/// One series as a library's series list sends it, and how many books it holds — never its
/// stored cover path: covers are reached through `GET /covers/series/{id}`.
#[derive(Debug, Serialize)]
pub struct SeriesSummary {
    pub name: String,
    pub description: Option<String>,
    pub start_release_year: Option<i64>,
    pub end_release_year: Option<i64>,
    pub book_count: i64,
}

impl SeriesSummary {
    pub fn new(series: BookSeriesMetadata, book_count: i64) -> Self {
        SeriesSummary {
            name: series.name,
            description: series.description,
            start_release_year: series.start_release_year,
            end_release_year: series.end_release_year,
            book_count,
        }
    }
}

/// One series as `GET /api/v1/series` lists it: its summary, its name folded as browse sorts it,
/// and the libraries it is in.
#[derive(Debug, Serialize)]
pub struct SeriesListing {
    #[serde(flatten)]
    pub series: SeriesSummary,
    pub folded_name: String,
    pub library_ids: Vec<i64>,
}

/// `POST /api/v1/libraries`.
#[derive(Debug, Deserialize)]
pub struct NewLibrary {
    pub name: String,
    pub library_type: LibraryType,
    pub description: Option<String>,
}

/// `PATCH /api/v1/libraries/{id}`: a field left out stays as it is, `"description": null` clears
/// the description, and `"metadata_provider": null` goes back to the type's default.
#[derive(Debug, Deserialize)]
pub struct LibraryChanges {
    pub name: Option<String>,
    pub library_type: Option<LibraryType>,
    #[serde(default, deserialize_with = "present")]
    pub description: Option<Option<String>>,
    pub is_sensitive: Option<bool>,
    pub adult_metadata: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    pub metadata_provider: Option<Option<MetadataProvider>>,
}

/// `PATCH /api/v1/series/{id}`: a field left out stays as it is, and `null` clears the
/// description or a release year.
#[derive(Debug, Deserialize)]
pub struct SeriesChanges {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub description: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub start_release_year: Option<Option<i64>>,
    #[serde(default, deserialize_with = "present")]
    pub end_release_year: Option<Option<i64>>,
    pub is_sensitive: Option<bool>,
}

/// `POST /api/v1/books/{id}/chapters`: a chapter's name, and the page it starts on, counted from 0.
#[derive(Debug, Deserialize)]
pub struct NewChapter {
    pub name: String,
    pub page: i64,
}

/// `PATCH /api/v1/chapters/{id}`: the name, the page or both; a field left out stays as it is.
#[derive(Debug, Default, Deserialize)]
pub struct ChapterChanges {
    pub name: Option<String>,
    pub page: Option<i64>,
}

/// `POST /api/v1/books/{id}/checkpoints`: a checkpoint's name, its description and the arc it is a
/// sub-arc of — both optional — and its place, counted from 0: a page, or a flowing EPUB's block
/// with the book's block count it is out of in `total`.
#[derive(Debug, Deserialize)]
pub struct NewCheckpoint {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub position: i64,
    #[serde(default)]
    pub total: Option<i64>,
    #[serde(default)]
    pub parent_id: Option<i64>,
}

/// `PATCH /api/v1/checkpoints/{id}`: a field left out stays as it is, and `null` clears the
/// description or the arc. `total` comes with `position`, as when it was added.
#[derive(Debug, Default, Deserialize)]
pub struct CheckpointChanges {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub description: Option<Option<String>>,
    pub position: Option<i64>,
    pub total: Option<i64>,
    #[serde(default, deserialize_with = "present")]
    pub parent_id: Option<Option<i64>>,
}

/// `PATCH /api/v1/books/{id}`: a field left out stays as it is, a value sets it by hand, and `null`
/// clears it.
#[derive(Debug, Default, Deserialize)]
pub struct BookChanges {
    #[serde(default, deserialize_with = "present")]
    pub display_title: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub authors: Option<Option<Vec<String>>>,
    #[serde(default, deserialize_with = "present")]
    pub description: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    pub tags: Option<Option<Vec<String>>>,
    #[serde(default, deserialize_with = "present")]
    pub volume_number: Option<Option<i64>>,
    #[serde(default, deserialize_with = "present")]
    pub chapter_number: Option<Option<f64>>,
}

/// `POST /api/v1/directories`: the folder's path on the server; whether the scans read it, `true`
/// when left out; and whether a library of its own receives its series — named `library_name`, else
/// after the folder, and typed `library_type`, which is required then.
#[derive(Debug, Deserialize)]
pub struct NewDirectory {
    pub path: String,
    #[serde(default = "scanned_unless_said")]
    pub scanned: bool,
    pub create_library: bool,
    pub library_type: Option<LibraryType>,
    pub library_name: Option<String>,
}

fn scanned_unless_said() -> bool {
    true
}

/// One added folder as an admin gets it: its canonical path, the library its series join, and
/// whether the scans read it.
#[derive(Debug, Serialize)]
pub struct DirectorySummary {
    pub path: String,
    pub library_id: Option<i64>,
    pub scanned: bool,
    /// Whether the system reports its changes; the route fills it in from `FolderWatch`.
    pub watching: bool,
}

impl From<Directory> for DirectorySummary {
    fn from(directory: Directory) -> Self {
        DirectorySummary {
            path: directory.path,
            library_id: directory.library_id,
            scanned: directory.scanned,
            watching: false,
        }
    }
}

/// `PUT /api/v1/series/{id}/cover`: the book whose cover the series shows.
#[derive(Debug, Deserialize)]
pub struct SeriesCoverChoice {
    pub book_id: i64,
}

/// `POST /api/v1/series/{id}/merges`: the series merged into it.
#[derive(Debug, Deserialize)]
pub struct SeriesMerge {
    pub series_id: i64,
}

/// `PUT /api/v1/libraries/{id}/cover`: the series whose cover the library shows.
#[derive(Debug, Deserialize)]
pub struct LibraryCoverChoice {
    pub series_id: i64,
}

/// One book as the app gets it — never the server's file path, the file's hash or the cover's
/// path: files and covers are reached by the book's id. Times are unix seconds.
#[derive(Debug, Serialize)]
pub struct BookSummary {
    /// Parsed from the file's name.
    pub title: String,
    /// The title the book's file or its online match gives it; `None` while nothing does.
    pub display_title: Option<String>,
    pub author: String,
    /// An audio book's narrators, as its tags state them; `None` for any other book.
    pub narrator: Option<String>,
    /// `pdf`, `epub`, `cbz`, `image_comic`, `audio`, `audio_folder` or `none`, as
    /// `BookFormat::as_str` writes it.
    pub format: String,
    pub tags: Vec<String>,
    /// Whether it has a description, which only `GET /books/{id}` sends: lists of hundreds of
    /// books would carry every one, which no list shows.
    pub has_description: bool,
    /// The language's code, such as `de`; `None` while it is unknown.
    pub language: Option<String>,
    pub page_count: Option<i32>,
    /// A flowing EPUB's words, where a PDF, a comic or a fixed-layout EPUB has its pages.
    pub word_count: Option<i64>,
    /// An audio book's length, where other books have their pages or words; `None` while it can't
    /// be read.
    pub duration_ms: Option<i64>,
    pub series: Option<i64>,
    pub volume_number: Option<i64>,
    /// A whole chapter goes out as an integer — `12`, not `12.0` — which app versions that read
    /// whole chapters only still accept.
    #[serde(serialize_with = "whole_as_integer")]
    pub chapter_number: Option<f64>,
    pub page_number: Option<i64>,
    pub last_modified: Option<i64>,
    pub file_size: Option<u64>,
}

fn whole_as_integer<S: Serializer>(number: &Option<f64>, serializer: S) -> Result<S::Ok, S::Error> {
    match *number {
        // Above 2^53 an `f64` no longer holds every whole number, so it stays one.
        Some(number) if number.fract() == 0.0 && number.abs() < 9_007_199_254_740_992.0 => {
            serializer.serialize_i64(number as i64)
        }
        Some(number) => serializer.serialize_f64(number),
        None => serializer.serialize_none(),
    }
}

/// One book as `GET /books/{id}` answers it: its summary, its file's name and its description, the
/// mode the calling user opens it in, and their progress in it.
#[derive(Debug, Serialize)]
pub struct BookDetails {
    #[serde(flatten)]
    pub book: BookSummary,
    /// The last part of its path — `Hellboy V1.cbz`, an image folder's own name — never a folder
    /// above it.
    pub file_name: Option<String>,
    pub description: Option<String>,
    /// Its fields an admin set by hand, by name.
    pub hand_edited: HandEdited,
    pub reading_mode: ReadingMode,
    pub progress: ReadingProgress,
}

/// The last part of `file_path` — a file's name, or an image folder's own — never a folder above
/// it.
pub fn file_name(file_path: &str) -> Option<String> {
    Path::new(file_path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

/// One book as `GET /series/{id}/books` lists it: its summary, and the calling user's progress in
/// it.
#[derive(Debug, Serialize)]
pub struct SeriesBook {
    #[serde(flatten)]
    pub book: BookSummary,
    pub progress: ReadingProgress,
}

/// One book as `GET /books/started` lists it: its summary, its series' name, and the calling user's
/// progress in it.
#[derive(Debug, Serialize)]
pub struct StartedBook {
    #[serde(flatten)]
    pub book: BookSummary,
    pub series_name: Option<String>,
    pub progress: ReadingProgress,
}

/// One series as `GET /libraries/{id}/series` lists it: its name, years and number of books, how
/// many of them the calling user finished, its matched entry's score, and the letter it is listed
/// under — never its description, which `GET /series/{id}` sends.
#[derive(Debug, Serialize)]
pub struct LibrarySeries {
    pub name: String,
    pub start_release_year: Option<i64>,
    pub end_release_year: Option<i64>,
    pub book_count: i64,
    pub finished_count: i64,
    /// 0 to 100, from its metadata provider's users; none without a match or a score.
    pub score: Option<i64>,
    /// `A` to `Z`, or `#`, as `browse::initial` files its name.
    pub initial: char,
    /// Whether it is on the calling user's plan to read.
    pub planned: bool,
}

/// `GET /api/v1/search?query=`: the words to look for.
#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    pub query: String,
}

/// One series as `GET /search` finds it and `GET /series/planned` lists it: as a library's series
/// list sends it, with the libraries it is in.
#[derive(Debug, Serialize)]
pub struct FoundSeries {
    #[serde(flatten)]
    pub series: LibrarySeries,
    pub library_ids: Vec<i64>,
}

/// `GET /search`'s answer: the series and the books a search found, best first.
#[derive(Debug, Serialize)]
pub struct SearchResults {
    pub series: Vec<WithId<FoundSeries>>,
    /// As `GET /books/started` sends a book: with its series' name and the caller's progress.
    pub books: Vec<WithId<StartedBook>>,
}

/// One series as `GET /series/{id}` answers it: its summary, how many of its books the calling user
/// finished, its match's provider and score, the users' own scores, its books' authors and tags,
/// whether the calling user plans to read it, and the letter and folded name a library's series
/// list files it by.
#[derive(Debug, Serialize)]
pub struct SeriesDetails {
    #[serde(flatten)]
    pub series: SeriesSummary,
    #[serde(flatten)]
    pub scores: SeriesScores,
    pub finished_count: i64,
    /// The provider its details came from, which the app credits; none without a match.
    pub metadata_provider: Option<MetadataProvider>,
    /// 0 to 100, from its metadata provider's users; none without a match or a score.
    pub score: Option<i64>,
    /// Each name once, in the order its books first name it; never `Unknown Author`.
    pub authors: Vec<String>,
    /// Each tag once, in the order its books first carry it.
    pub tags: Vec<String>,
    /// Its fields an admin set by hand, by name.
    pub hand_edited: HandEdited,
    /// Its own flag: never looked up online.
    pub is_sensitive: bool,
    /// Whether a library it is in is sensitive, which keeps it offline whatever its own flag says.
    pub library_sensitive: bool,
    /// Whether it is on the calling user's plan to read.
    pub planned: bool,
    /// `A` to `Z`, or `#`, as `browse::initial` files its name.
    pub initial: char,
    /// Its name folded as browse sorts it.
    pub folded_name: String,
}

/// The users' own scores for a series, as `GET /series/{id}` and `PUT`/`DELETE
/// /series/{id}/my_score` answer them.
#[derive(Debug, PartialEq, Serialize)]
pub struct SeriesScores {
    /// 1 to 10, the calling user's own; none until they score it.
    pub my_score: Option<i64>,
    /// Every user's score averaged, to one decimal; none while nobody scored it.
    pub average_score: Option<f64>,
    /// How many users scored it.
    pub score_count: i64,
}

/// `PUT /api/v1/series/{id}/my_score`'s body. A score outside 1 to 10 answers `invalid_score`; one
/// that isn't a whole number can't be read, and answers `invalid_request`.
#[derive(Debug, Deserialize)]
pub struct ScoreChange {
    pub score: i64,
}

/// How `GET /libraries/{id}/series` orders a library's series, as its `sort` names it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeriesOrder {
    /// By name, accents folded, `#` before A to Z.
    #[default]
    Name,
    /// By when its newest book was added; the series without books last.
    Added,
    /// By its first year of release; the series without one last.
    Year,
    /// By its number of books in the library.
    Books,
    /// By its score; the series without one last.
    Score,
    /// By the calling user's own score; the series they didn't score last.
    MyScore,
    /// By when its most recently changed book's file was last modified on disk; the series without
    /// such a time last.
    Modified,
}

impl SeriesOrder {
    /// The direction it runs in when a request leaves `direction` out.
    pub fn start_direction(self) -> SortDirection {
        match self {
            SeriesOrder::Name => SortDirection::Asc,
            SeriesOrder::Added
            | SeriesOrder::Year
            | SeriesOrder::Books
            | SeriesOrder::Score
            | SeriesOrder::MyScore
            | SeriesOrder::Modified => SortDirection::Desc,
        }
    }
}

/// How `GET /series/{id}/books` orders a series' books, as its `sort` names it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BookOrder {
    /// By volume, then chapter, then title.
    #[default]
    ReadingOrder,
    /// By title, accents folded; books of one title in reading order.
    Title,
    /// By when the book was added.
    Added,
    /// By when its file was last modified on disk; the books without such a time last, books of
    /// one time in reading order.
    Modified,
}

impl BookOrder {
    /// The direction it runs in when a request leaves `direction` out.
    pub fn start_direction(self) -> SortDirection {
        match self {
            BookOrder::ReadingOrder | BookOrder::Title => SortDirection::Asc,
            BookOrder::Added | BookOrder::Modified => SortDirection::Desc,
        }
    }
}

/// Which way a list's order runs, as its `direction` names it: `asc` from the front — A to Z, the
/// oldest, the smallest — `desc` from the back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    Asc,
    Desc,
}

/// `GET /libraries/{id}/series`'s query string: a field left out takes its default — by name, in
/// the order's start direction, no filter, the whole list.
// Each list names `limit` and `offset` itself: through `#[serde(flatten)]` a query string's values
// arrive as text, and a number then no longer parses.
#[derive(Debug, Default, Deserialize)]
pub struct SeriesListQuery {
    #[serde(default)]
    pub sort: SeriesOrder,
    pub direction: Option<SortDirection>,
    /// Only the series the calling user finished, or only the others.
    pub finished: Option<bool>,
    /// Only the series with a book that has this tag; empty counts as left out.
    pub tag: Option<String>,
    /// Only the series with a book by this author; empty counts as left out.
    pub author: Option<String>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

/// `GET /series/{id}/books`'s query string: a field left out takes its default — reading order, in
/// the order's start direction, no filter, the whole list.
#[derive(Debug, Default, Deserialize)]
pub struct BookListQuery {
    #[serde(default)]
    pub sort: BookOrder,
    pub direction: Option<SortDirection>,
    /// Only the books the calling user finished, or only the others.
    pub finished: Option<bool>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

/// `PUT /api/v1/series/{id}/reading_mode`'s body. The mode is text, checked in code: as an enum,
/// an unknown one would answer `invalid_request` instead of its own key.
#[derive(Debug, Deserialize)]
pub struct ReadingModeChange {
    pub mode: String,
}

/// `PUT /api/v1/series/{id}/reading_mode`'s answer: the mode as stored.
#[derive(Debug, Serialize)]
pub struct ReadingModeSetting {
    pub mode: ReadingMode,
}

/// `PATCH /api/v1/books/{id}/progress`: the caller's place — `position` and `total`, sent
/// together — and whether they finished the book; a field left out stays as it is. A place can't
/// be cleared, so `null` for it is refused rather than read as left out. `read_at` is when the
/// place was reached, in Unix seconds, for one the app kept while the server was out of reach; a
/// place without it was reached just now.
#[derive(Debug, Deserialize)]
pub struct ProgressChange {
    #[serde(default, deserialize_with = "present")]
    pub position: Option<Option<i64>>,
    #[serde(default, deserialize_with = "present")]
    pub total: Option<Option<i64>>,
    pub finished: Option<bool>,
    pub read_at: Option<i64>,
}

/// One entry of a book's page list. `width` and `height` are the image's pixels as stored (EXIF
/// rotation isn't applied), `None` when its header can't be read.
#[derive(Debug, Serialize)]
pub struct PageSummary {
    /// Counted from 1, as `GET /books/{id}/pages/{number}` takes it.
    pub number: usize,
    pub width: Option<usize>,
    pub height: Option<usize>,
}

/// An audio book's tracks in play order, and the chapters they mark by their start.
#[derive(Debug, PartialEq, Serialize)]
pub struct BookTracks {
    pub tracks: Vec<TrackSummary>,
    pub chapters: Vec<TrackChapter>,
}

/// One track of an audio book.
#[derive(Debug, PartialEq, Serialize)]
pub struct TrackSummary {
    /// Counted from 1, as `GET /books/{id}/tracks/{number}` takes it.
    pub number: usize,
    /// Its file's name, after its disc folder's in a book of discs: `CD1/01.flac`.
    pub file_name: String,
    /// `None` when its length can't be read.
    pub duration_ms: Option<u64>,
}

/// A chapter of an audio book: the track it starts in, and where from that track's start.
#[derive(Debug, PartialEq, Serialize)]
pub struct TrackChapter {
    pub track: usize,
    pub start_ms: u64,
    /// `None` for a chapter without a name, which the app names by its number.
    pub name: Option<String>,
}

impl From<BookMetadata> for BookSummary {
    fn from(book: BookMetadata) -> Self {
        let language = if book.language.is_unknown() {
            None
        } else {
            Some(book.language.to_code())
        };
        BookSummary {
            title: book.title,
            display_title: book.display_title,
            author: book.author,
            narrator: book.narrator,
            format: book.format.as_str().to_string(),
            tags: book.tags,
            has_description: book
                .description
                .as_deref()
                .is_some_and(|description| !description.trim().is_empty()),
            language,
            page_count: book.page_count,
            word_count: book.word_count,
            duration_ms: book.duration_ms,
            series: book.series,
            volume_number: book.volume_number,
            chapter_number: book.chapter_number,
            page_number: book.page_number,
            last_modified: book.last_modified.and_then(checked_unix_time),
            file_size: book.file_size,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use super::*;
    use crate::book_models::{BookFormat, BookLanguage, HandEdited};

    /// A book the way the scanner writes one when a file tells it nothing more.
    fn scanned_book() -> BookMetadata {
        BookMetadata {
            title: "The Long Road".to_string(),
            display_title: None,
            author: "Unknown Author".to_string(),
            cover_image: Some("./cover_images/abc.jpg".to_string()),
            format: BookFormat::ImageComic,
            tags: vec![],
            description: None,
            file_path: "/Users/someone/books/The Long Road".to_string(),
            language: BookLanguage::Other("Unknown".to_string()),
            page_count: None,
            word_count: None,
            duration_ms: None,
            narrator: None,
            series: Some(4),
            volume_number: Some(1),
            chapter_number: None,
            page_number: None,
            file_hash: Some("abc".to_string()),
            last_modified: Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
            file_size: Some(2048),
            reading_direction: None,
            directory_id: Some(2),
            fingerprint: Some("1234:5678".to_string()),
            details_version: 1,
            hand_edited: HandEdited::default(),
        }
    }

    #[test]
    fn a_scanned_book_has_no_language_and_its_format_as_the_database_stores_it() {
        let summary = BookSummary::from(scanned_book());

        assert_eq!(summary.format, "image_comic");
        assert_eq!(summary.language, None);
        assert_eq!(summary.last_modified, Some(1_700_000_000));
        assert_eq!(summary.file_size, Some(2048));
        assert_eq!(summary.series, Some(4));
        assert_eq!(summary.volume_number, Some(1));
    }

    #[test]
    fn the_placeholder_language_is_unknown_in_any_case_and_a_real_one_goes_out_as_its_code() {
        let with_language = |language: BookLanguage| {
            BookSummary::from(BookMetadata {
                language,
                ..scanned_book()
            })
            .language
        };

        // As the scanner writes it, and as `from_code` reads it back from the database.
        for placeholder in ["Unknown", "unknown"] {
            assert_eq!(
                with_language(BookLanguage::Other(placeholder.to_string())),
                None
            );
        }
        assert_eq!(with_language(BookLanguage::German).as_deref(), Some("de"));
        assert_eq!(
            with_language(BookLanguage::Other("ko".to_string())).as_deref(),
            Some("ko")
        );
    }

    #[test]
    fn an_audio_book_goes_out_with_its_length_and_narrator_and_other_books_without() {
        let audio = BookSummary::from(BookMetadata {
            format: BookFormat::AudioFolder,
            duration_ms: Some(1_440_806),
            narrator: Some("Scott Brick, Simon Vance".to_string()),
            ..scanned_book()
        });
        let comic = BookSummary::from(scanned_book());

        assert_eq!(audio.format, "audio_folder");
        assert_eq!(audio.duration_ms, Some(1_440_806));
        assert_eq!(audio.narrator.as_deref(), Some("Scott Brick, Simon Vance"));
        assert_eq!((comic.duration_ms, comic.narrator), (None, None));
    }

    #[test]
    fn a_file_time_before_1970_goes_out_as_unknown() {
        let summary = BookSummary::from(BookMetadata {
            last_modified: Some(UNIX_EPOCH - Duration::from_secs(60)),
            ..scanned_book()
        });
        assert_eq!(summary.last_modified, None);
    }

    fn library_changes(body: serde_json::Value) -> LibraryChanges {
        serde_json::from_value(body).unwrap()
    }

    #[test]
    fn a_summary_says_whether_its_book_is_described_and_a_blank_one_is_not() {
        for (description, expected) in [
            (None, false),
            (Some("  \n "), false),
            (Some("Guts returns."), true),
        ] {
            let summary = BookSummary::from(BookMetadata {
                description: description.map(str::to_string),
                ..scanned_book()
            });
            assert_eq!(summary.has_description, expected, "{description:?}");
        }
    }

    #[test]
    fn a_library_change_tells_a_left_out_description_from_a_cleared_one() {
        let left_out = library_changes(serde_json::json!({ "name": "Manga" }));
        assert_eq!(left_out.description, None);
        assert_eq!(left_out.name.as_deref(), Some("Manga"));

        let cleared = library_changes(serde_json::json!({ "description": null }));
        assert_eq!(cleared.description, Some(None));

        let written = library_changes(serde_json::json!({ "description": "Japanese comics" }));
        assert_eq!(
            written.description,
            Some(Some("Japanese comics".to_string()))
        );
    }

    #[test]
    fn a_library_change_reads_a_provider_by_its_name_and_null_as_back_to_the_default() {
        assert_eq!(
            library_changes(serde_json::json!({})).metadata_provider,
            None
        );
        assert_eq!(
            library_changes(serde_json::json!({ "metadata_provider": null })).metadata_provider,
            Some(None)
        );
        assert_eq!(
            library_changes(serde_json::json!({ "metadata_provider": "anilist" }))
                .metadata_provider,
            Some(Some(MetadataProvider::AniList))
        );
        for unknown in ["goodreads", "AniList"] {
            let refused = serde_json::from_value::<LibraryChanges>(
                serde_json::json!({ "metadata_provider": unknown }),
            );
            assert!(refused.is_err(), "{unknown}");
        }
    }

    #[test]
    fn a_library_change_reads_the_type_by_its_stored_name_only() {
        let changes = library_changes(serde_json::json!({ "library_type": "comics" }));
        assert_eq!(changes.library_type, Some(LibraryType::Comics));

        let unknown = serde_json::from_value::<LibraryChanges>(
            serde_json::json!({ "library_type": "novels" }),
        );
        assert!(unknown.is_err());
    }

    #[test]
    fn a_file_name_is_the_last_part_of_the_path_and_never_a_folder_above_it() {
        assert_eq!(
            file_name("/Users/someone/books/Hellboy/Hellboy V1.cbz").as_deref(),
            Some("Hellboy V1.cbz")
        );
        assert_eq!(
            file_name("/Users/someone/books/Pluto").as_deref(),
            Some("Pluto"),
            "an image folder's own name"
        );
        assert_eq!(file_name("/"), None);
    }

    #[test]
    fn a_summary_carries_the_word_count_beside_the_page_count() {
        let summary = serde_json::to_value(BookSummary::from(BookMetadata {
            word_count: Some(81_250),
            ..scanned_book()
        }))
        .unwrap();

        assert_eq!(summary["word_count"], 81_250);
        assert_eq!(summary["page_count"], serde_json::Value::Null);
    }

    #[test]
    fn a_summary_carries_the_display_title_beside_the_title_but_not_the_details_version() {
        let summary = serde_json::to_value(BookSummary::from(BookMetadata {
            display_title: Some("The Long Road, Part One: Dust".to_string()),
            ..scanned_book()
        }))
        .unwrap();

        assert_eq!(summary["title"], "The Long Road");
        assert_eq!(summary["display_title"], "The Long Road, Part One: Dust");
        assert!(summary.get("details_version").is_none());
        let untitled = serde_json::to_value(BookSummary::from(scanned_book())).unwrap();
        assert_eq!(untitled["display_title"], serde_json::Value::Null);
    }

    #[test]
    fn a_whole_chapter_goes_out_as_an_integer_and_a_decimal_one_as_it_is() {
        let chapter = |chapter_number: Option<f64>| {
            serde_json::to_value(BookSummary::from(BookMetadata {
                chapter_number,
                ..scanned_book()
            }))
            .unwrap()["chapter_number"]
                .clone()
        };

        assert!(chapter(Some(12.0)).is_i64(), "12, not 12.0");
        assert_eq!(chapter(Some(12.0)), serde_json::json!(12));
        assert_eq!(chapter(Some(1.5)), serde_json::json!(1.5));
        assert_eq!(chapter(None), serde_json::Value::Null);
    }
}
