use std::time::Duration;

use axum::http::StatusCode;
use thiserror::Error;

use bookserver_core::{
    error_types::{ModuleError, INTERNAL},
    providers::ProviderError,
};

/// Reading what a book's file states and holds, for the scan: each is logged, and the book stored
/// without what couldn't be read.
#[derive(Error, Debug)]
pub enum BookFileError {
    #[error(transparent)]
    Pages(#[from] PageError),

    #[error("an XML file of the book isn't UTF-8: {0}")]
    NotUtf8(#[from] std::str::Utf8Error),

    #[error("an XML file of the book can't be read: {0}")]
    Xml(#[from] quick_xml::Error),

    #[error("the EPUB's container.xml names no package document")]
    EpubWithoutPackage,

    #[error("the EPUB's cover href {0:?} names no file inside the book")]
    EpubCoverHref(String),

    #[error("its ComicInfo.xml is larger than {0} bytes")]
    ComicInfoTooLarge(u64),

    #[error("its chapters hold more than {0} bytes")]
    TextTooLong(u64),

    #[error("it is no JPEG, PNG, WebP or GIF")]
    NoPicture,

    #[error("PDFium can't read it: {0}")]
    Pdf(String),
}

/// Reading the pages of an image-folder or CBZ book.
#[derive(Error, Debug)]
pub enum PageError {
    #[error("the book is not an image folder or a CBZ")]
    NotAnImageBook,

    #[error("the book has no page with this number")]
    NoSuchPage,

    #[error("the book's folder or archive is gone")]
    BookMissing,

    #[error("reading the book's folder or archive failed: {0}")]
    Unreadable(std::io::Error),

    #[error("the book's archive can't be read: {0}")]
    Archive(zip::result::ZipError),

    #[error("page {name} is larger than {max_bytes} bytes")]
    PageTooLarge { name: String, max_bytes: u64 },

    #[error("the page-reading task did not finish")]
    TaskFailed,
}

impl ModuleError for PageError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            PageError::NotAnImageBook | PageError::NoSuchPage | PageError::BookMissing => {
                (StatusCode::NOT_FOUND, "not_found")
            }
            PageError::Unreadable(_)
            | PageError::Archive(_)
            | PageError::PageTooLarge { .. }
            | PageError::TaskFailed => INTERNAL,
        }
    }
}

/// Listing and serving the tracks of an audio book.
#[derive(Error, Debug)]
pub enum TrackError {
    #[error("the book is no audio book")]
    NotAnAudioBook,

    #[error("the book has no track with this number")]
    NoSuchTrack,

    #[error("the book's folder is gone")]
    BookMissing,

    #[error("reading the book's folder failed: {0}")]
    Unreadable(std::io::Error),

    #[error("the track-reading task did not finish")]
    TaskFailed,
}

impl ModuleError for TrackError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            TrackError::NotAnAudioBook | TrackError::NoSuchTrack | TrackError::BookMissing => {
                (StatusCode::NOT_FOUND, "not_found")
            }
            TrackError::Unreadable(_) | TrackError::TaskFailed => INTERNAL,
        }
    }
}

#[derive(Error, Debug)]
pub enum ReadingModeError {
    #[error("The reading mode is not rtl, ltr or continuous")]
    InvalidReadingMode,
}

impl ModuleError for ReadingModeError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            ReadingModeError::InvalidReadingMode => {
                (StatusCode::BAD_REQUEST, "invalid_reading_mode")
            }
        }
    }
}

#[derive(Error, Debug)]
pub enum ScoreError {
    #[error("The score is not a whole number from 1 to 10")]
    InvalidScore,
}

impl ModuleError for ScoreError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            ScoreError::InvalidScore => (StatusCode::BAD_REQUEST, "invalid_score"),
        }
    }
}

/// Changes an admin makes to series, books, chapters and checkpoints, and a user to what they
/// marked in a PDF.
#[derive(Error, Debug)]
pub enum CatalogError {
    #[error("A release year is outside 1 to 9999, or the first comes after the last")]
    InvalidReleaseYears,
    #[error("The series still has books")]
    SeriesNotEmpty,
    #[error("A merge would put audio books and other books into one series")]
    MixedSeries,
    #[error("A book's details are past their limits, or a number is below 0")]
    InvalidBookDetails,
    #[error(
        "A chapter's page lies outside its book, or the book is a flowing EPUB or an audio book"
    )]
    InvalidChapterPage,
    #[error("A checkpoint's description is longer than 300 characters")]
    InvalidCheckpointDescription,
    #[error(
        "A checkpoint's place lies outside its book, or a flowing EPUB's comes without its block \
         count, or another book's with one, or the book is an audio book"
    )]
    InvalidCheckpointPosition,
    #[error(
        "A checkpoint's arc doesn't exist, lies in another series, is a sub-arc itself, or is the \
         checkpoint; or the checkpoint has sub-arcs of its own"
    )]
    InvalidCheckpointParent,
    #[error("The annotated book is no PDF, or the marked place lies outside its pages")]
    InvalidAnnotation,
    #[error("An annotation's comment is longer than 5000 characters")]
    AnnotationTooLong,
}

impl ModuleError for CatalogError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            CatalogError::InvalidReleaseYears => (StatusCode::BAD_REQUEST, "invalid_release_years"),
            CatalogError::SeriesNotEmpty => (StatusCode::CONFLICT, "series_not_empty"),
            CatalogError::MixedSeries => (StatusCode::CONFLICT, "mixed_series"),
            CatalogError::InvalidBookDetails => (StatusCode::BAD_REQUEST, "invalid_book_details"),
            CatalogError::InvalidChapterPage => (StatusCode::BAD_REQUEST, "invalid_chapter_page"),
            CatalogError::InvalidCheckpointDescription => {
                (StatusCode::BAD_REQUEST, "invalid_checkpoint_description")
            }
            CatalogError::InvalidCheckpointPosition => {
                (StatusCode::BAD_REQUEST, "invalid_checkpoint_position")
            }
            CatalogError::InvalidCheckpointParent => {
                (StatusCode::BAD_REQUEST, "invalid_checkpoint_parent")
            }
            CatalogError::InvalidAnnotation => (StatusCode::BAD_REQUEST, "invalid_annotation"),
            CatalogError::AnnotationTooLong => (StatusCode::BAD_REQUEST, "annotation_too_long"),
        }
    }
}

/// Books' own rules for what an admin uploads into a folder: see `UploadError` for the rest.
#[derive(Error, Debug)]
pub enum BookFolderError {
    #[error(
        "A page image or ComicInfo.xml would go into the directory's root, where it makes no book"
    )]
    PagesInRoot,
    #[error("A track would go into the directory's root, where it makes no book")]
    TracksInRoot,
    #[error("The folder holds book files, so it takes no page images or tracks")]
    FolderHoldsBooks,
    #[error("The folder holds page images, so it takes no book files or tracks")]
    FolderHoldsPages,
    #[error("The folder holds tracks, so it takes no book files or page images but their cover")]
    FolderHoldsTracks,
}

impl ModuleError for BookFolderError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            BookFolderError::PagesInRoot => (StatusCode::BAD_REQUEST, "pages_in_root"),
            BookFolderError::TracksInRoot => (StatusCode::BAD_REQUEST, "tracks_in_root"),
            BookFolderError::FolderHoldsBooks => (StatusCode::CONFLICT, "folder_holds_books"),
            BookFolderError::FolderHoldsPages => (StatusCode::CONFLICT, "folder_holds_pages"),
            BookFolderError::FolderHoldsTracks => (StatusCode::CONFLICT, "folder_holds_tracks"),
        }
    }
}

/// Looking a series up online.
#[derive(Error, Debug)]
pub enum MetadataError {
    #[error("The series or a library it is in is sensitive, so it is never looked up online")]
    SensitiveItem,
    #[error("None of the series' libraries is of a type a metadata provider covers")]
    NoProvider,
    #[error("A search needs 1 to 200 characters")]
    InvalidQuery,
    #[error("The external id is not in the form its provider uses")]
    InvalidExternalId,
    #[error("The provider has no such entry, or none the series may be matched to")]
    CandidateNotFound,
    #[error("The provider's next turn is {retry_after:?} away")]
    RateLimited { retry_after: Duration },
    #[error("The provider could not be reached, or its answer could not be read")]
    ProviderUnavailable,
    #[error("A bulk pass runs already")]
    BulkPassInProgress,
    #[error("The provider doesn't describe series of this library type")]
    InvalidProvider,
    #[error("The provider refused its key")]
    ProviderKeyRefused,
    #[error("The provider answers only with a key, and none is set")]
    ProviderKeyMissing,
}

impl From<ProviderError> for MetadataError {
    fn from(err: ProviderError) -> Self {
        match err {
            ProviderError::RateLimited { retry_after } => {
                MetadataError::RateLimited { retry_after }
            }
            ProviderError::Unavailable => MetadataError::ProviderUnavailable,
            ProviderError::KeyRefused => MetadataError::ProviderKeyRefused,
        }
    }
}

impl ModuleError for MetadataError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            MetadataError::SensitiveItem => (StatusCode::CONFLICT, "sensitive_item"),
            MetadataError::NoProvider => (StatusCode::CONFLICT, "no_metadata_provider"),
            MetadataError::InvalidQuery => (StatusCode::BAD_REQUEST, "invalid_query"),
            MetadataError::InvalidExternalId => (StatusCode::BAD_REQUEST, "invalid_external_id"),
            MetadataError::CandidateNotFound => (StatusCode::NOT_FOUND, "candidate_not_found"),
            MetadataError::RateLimited { .. } => {
                (StatusCode::SERVICE_UNAVAILABLE, "provider_rate_limited")
            }
            MetadataError::ProviderUnavailable => (StatusCode::BAD_GATEWAY, "provider_unavailable"),
            MetadataError::BulkPassInProgress => {
                (StatusCode::CONFLICT, "metadata_scan_in_progress")
            }
            MetadataError::InvalidProvider => {
                (StatusCode::BAD_REQUEST, "invalid_metadata_provider")
            }
            MetadataError::ProviderKeyRefused => (StatusCode::BAD_GATEWAY, "provider_key_refused"),
            MetadataError::ProviderKeyMissing => (StatusCode::CONFLICT, "provider_key_missing"),
        }
    }

    fn retry_after(&self) -> Option<Duration> {
        match self {
            MetadataError::RateLimited { retry_after } => Some(*retry_after),
            _ => None,
        }
    }
}

/// Every error a client can get besides a 500, with its status and key.
#[cfg(any(test, feature = "test-support"))]
pub fn client_error_cases() -> Vec<(
    bookserver_core::error_types::AppErrors,
    StatusCode,
    &'static str,
)> {
    vec![
        (
            PageError::NotAnImageBook.into(),
            StatusCode::NOT_FOUND,
            "not_found",
        ),
        (
            PageError::NoSuchPage.into(),
            StatusCode::NOT_FOUND,
            "not_found",
        ),
        (
            PageError::BookMissing.into(),
            StatusCode::NOT_FOUND,
            "not_found",
        ),
        (
            ReadingModeError::InvalidReadingMode.into(),
            StatusCode::BAD_REQUEST,
            "invalid_reading_mode",
        ),
        (
            ScoreError::InvalidScore.into(),
            StatusCode::BAD_REQUEST,
            "invalid_score",
        ),
        (
            CatalogError::InvalidReleaseYears.into(),
            StatusCode::BAD_REQUEST,
            "invalid_release_years",
        ),
        (
            CatalogError::SeriesNotEmpty.into(),
            StatusCode::CONFLICT,
            "series_not_empty",
        ),
        (
            CatalogError::MixedSeries.into(),
            StatusCode::CONFLICT,
            "mixed_series",
        ),
        (
            CatalogError::InvalidBookDetails.into(),
            StatusCode::BAD_REQUEST,
            "invalid_book_details",
        ),
        (
            CatalogError::InvalidChapterPage.into(),
            StatusCode::BAD_REQUEST,
            "invalid_chapter_page",
        ),
        (
            CatalogError::InvalidCheckpointDescription.into(),
            StatusCode::BAD_REQUEST,
            "invalid_checkpoint_description",
        ),
        (
            CatalogError::InvalidCheckpointPosition.into(),
            StatusCode::BAD_REQUEST,
            "invalid_checkpoint_position",
        ),
        (
            CatalogError::InvalidCheckpointParent.into(),
            StatusCode::BAD_REQUEST,
            "invalid_checkpoint_parent",
        ),
        (
            CatalogError::InvalidAnnotation.into(),
            StatusCode::BAD_REQUEST,
            "invalid_annotation",
        ),
        (
            CatalogError::AnnotationTooLong.into(),
            StatusCode::BAD_REQUEST,
            "annotation_too_long",
        ),
        (
            BookFolderError::PagesInRoot.into(),
            StatusCode::BAD_REQUEST,
            "pages_in_root",
        ),
        (
            BookFolderError::TracksInRoot.into(),
            StatusCode::BAD_REQUEST,
            "tracks_in_root",
        ),
        (
            BookFolderError::FolderHoldsBooks.into(),
            StatusCode::CONFLICT,
            "folder_holds_books",
        ),
        (
            BookFolderError::FolderHoldsPages.into(),
            StatusCode::CONFLICT,
            "folder_holds_pages",
        ),
        (
            BookFolderError::FolderHoldsTracks.into(),
            StatusCode::CONFLICT,
            "folder_holds_tracks",
        ),
        (
            MetadataError::SensitiveItem.into(),
            StatusCode::CONFLICT,
            "sensitive_item",
        ),
        (
            MetadataError::NoProvider.into(),
            StatusCode::CONFLICT,
            "no_metadata_provider",
        ),
        (
            MetadataError::InvalidQuery.into(),
            StatusCode::BAD_REQUEST,
            "invalid_query",
        ),
        (
            MetadataError::InvalidExternalId.into(),
            StatusCode::BAD_REQUEST,
            "invalid_external_id",
        ),
        (
            MetadataError::CandidateNotFound.into(),
            StatusCode::NOT_FOUND,
            "candidate_not_found",
        ),
        (
            MetadataError::RateLimited {
                retry_after: Duration::from_secs(30),
            }
            .into(),
            StatusCode::SERVICE_UNAVAILABLE,
            "provider_rate_limited",
        ),
        (
            MetadataError::ProviderUnavailable.into(),
            StatusCode::BAD_GATEWAY,
            "provider_unavailable",
        ),
        (
            MetadataError::BulkPassInProgress.into(),
            StatusCode::CONFLICT,
            "metadata_scan_in_progress",
        ),
        (
            MetadataError::InvalidProvider.into(),
            StatusCode::BAD_REQUEST,
            "invalid_metadata_provider",
        ),
        (
            MetadataError::ProviderKeyRefused.into(),
            StatusCode::BAD_GATEWAY,
            "provider_key_refused",
        ),
        (
            MetadataError::ProviderKeyMissing.into(),
            StatusCode::CONFLICT,
            "provider_key_missing",
        ),
        (
            TrackError::NotAnAudioBook.into(),
            StatusCode::NOT_FOUND,
            "not_found",
        ),
        (
            TrackError::NoSuchTrack.into(),
            StatusCode::NOT_FOUND,
            "not_found",
        ),
        (
            TrackError::BookMissing.into(),
            StatusCode::NOT_FOUND,
            "not_found",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use axum::{http::header::RETRY_AFTER, response::IntoResponse};

    use super::*;
    use bookserver_core::{
        error_types::AppErrors,
        test_support::{assert_error_answers, assert_internal_answers},
    };

    #[tokio::test]
    async fn client_errors_answer_with_their_own_status_and_key() {
        assert_error_answers(client_error_cases()).await;
    }

    #[tokio::test]
    async fn internal_failures_answer_500_without_their_detail() {
        assert_internal_answers(vec![
            PageError::Unreadable(std::io::ErrorKind::PermissionDenied.into()).into(),
            PageError::PageTooLarge {
                name: "001.png".to_string(),
                max_bytes: 1,
            }
            .into(),
            PageError::TaskFailed.into(),
            TrackError::TaskFailed.into(),
            TrackError::Unreadable(std::io::ErrorKind::PermissionDenied.into()).into(),
        ])
        .await;
    }

    #[test]
    fn a_rate_limited_provider_answers_503_with_its_wait_in_whole_seconds_rounded_up() {
        let error: AppErrors = MetadataError::RateLimited {
            retry_after: Duration::from_millis(29_200),
        }
        .into();
        let response = error.into_response();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers()[RETRY_AFTER], "30");

        let unavailable: AppErrors = MetadataError::ProviderUnavailable.into();
        assert!(
            !unavailable
                .into_response()
                .headers()
                .contains_key(RETRY_AFTER),
            "a provider that is down names no time"
        );
    }
}
