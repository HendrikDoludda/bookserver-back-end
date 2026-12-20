use std::time::Duration;

use axum::http::StatusCode;
use thiserror::Error;

use crate::error_types::{ModuleError, INTERNAL};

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

    #[error("lofty can't read it: {0}")]
    Audio(String),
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

/// Changes an admin makes to series, books, chapters and checkpoints.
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
        }
    }
}

/// What an admin uploads into an added directory, and where it goes.
#[derive(Error, Debug)]
pub enum UploadError {
    #[error("A folder's name breaks the name rules, or the folders go too deep")]
    InvalidFolderName,
    #[error("The file's name breaks the name rules")]
    InvalidFileName,
    #[error("The file is of a kind the scan doesn't read")]
    UnsupportedFileType,
    #[error("The file is no media file, in a directory the server doesn't scan")]
    NotAMediaFile,
    #[error("The file's whole path would be longer than every system takes")]
    PathTooLong,
    #[error(
        "A page image or ComicInfo.xml would go into the directory's root, where it makes no book"
    )]
    PagesInRoot,
    #[error("A track would go into the directory's root, where it makes no book")]
    TracksInRoot,
    #[error("The file is empty")]
    EmptyFile,
    #[error("The file arrived shorter or longer than announced, or stopped arriving")]
    Incomplete,
    #[error("The folder the path names doesn't exist")]
    FolderNotFound,
    #[error("A name on the path is a file, not a folder")]
    NotAFolder,
    #[error("Several folders match a name once case and accents are folded")]
    FolderAmbiguous,
    #[error("A file of that name, case and accents folded, is there already")]
    FileTaken,
    #[error("The folder holds book files, so it takes no page images or tracks")]
    FolderHoldsBooks,
    #[error("The folder holds page images, so it takes no book files or tracks")]
    FolderHoldsPages,
    #[error("The folder holds tracks, so it takes no book files or page images but their cover")]
    FolderHoldsTracks,
    #[error("The server may not write into the folder")]
    FolderNotWritable,
    #[error("The upload didn't announce its length")]
    LengthRequired,
    #[error("The file is larger than the drive's file system takes")]
    FileTooLarge,
    #[error(
        "The directory's folder is missing, a symlink, or empty while the catalog holds its books"
    )]
    DirectoryUnavailable,
    #[error("The drive has no room left for the file")]
    InsufficientStorage,
    #[error("The work on the directory's folders didn't finish")]
    TaskFailed,
}

impl UploadError {
    /// The key the API answers this with: what an upload's preview names as a file's problem.
    pub(crate) fn key(&self) -> &'static str {
        self.status_and_key().1
    }
}

impl ModuleError for UploadError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            UploadError::InvalidFolderName => (StatusCode::BAD_REQUEST, "invalid_folder_name"),
            UploadError::InvalidFileName => (StatusCode::BAD_REQUEST, "invalid_file_name"),
            UploadError::UnsupportedFileType => (StatusCode::BAD_REQUEST, "unsupported_file_type"),
            UploadError::NotAMediaFile => (StatusCode::BAD_REQUEST, "not_a_media_file"),
            UploadError::PathTooLong => (StatusCode::BAD_REQUEST, "path_too_long"),
            UploadError::PagesInRoot => (StatusCode::BAD_REQUEST, "pages_in_root"),
            UploadError::TracksInRoot => (StatusCode::BAD_REQUEST, "tracks_in_root"),
            UploadError::EmptyFile => (StatusCode::BAD_REQUEST, "empty_file"),
            UploadError::Incomplete => (StatusCode::BAD_REQUEST, "upload_incomplete"),
            UploadError::FolderNotFound => (StatusCode::NOT_FOUND, "not_found"),
            UploadError::NotAFolder => (StatusCode::CONFLICT, "not_a_folder"),
            UploadError::FolderAmbiguous => (StatusCode::CONFLICT, "folder_ambiguous"),
            UploadError::FileTaken => (StatusCode::CONFLICT, "file_taken"),
            UploadError::FolderHoldsBooks => (StatusCode::CONFLICT, "folder_holds_books"),
            UploadError::FolderHoldsPages => (StatusCode::CONFLICT, "folder_holds_pages"),
            UploadError::FolderHoldsTracks => (StatusCode::CONFLICT, "folder_holds_tracks"),
            // Not 403, which the app reads as a role it lacks.
            UploadError::FolderNotWritable => (StatusCode::CONFLICT, "folder_not_writable"),
            UploadError::LengthRequired => (StatusCode::LENGTH_REQUIRED, "length_required"),
            UploadError::FileTooLarge => (StatusCode::PAYLOAD_TOO_LARGE, "file_too_large"),
            UploadError::DirectoryUnavailable => {
                (StatusCode::SERVICE_UNAVAILABLE, "directory_unavailable")
            }
            UploadError::InsufficientStorage => {
                (StatusCode::INSUFFICIENT_STORAGE, "insufficient_storage")
            }
            UploadError::TaskFailed => INTERNAL,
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
    #[error("No provider of this name takes a key")]
    NoKeyedProvider,
    #[error("A provider's key is 1 to 200 printable ASCII characters")]
    InvalidProviderKey,
    #[error("A provider's key could not be sealed")]
    KeyNotSealed,
    #[error("The provider refused its key")]
    ProviderKeyRefused,
    #[error("The provider answers only with a key, and none is set")]
    ProviderKeyMissing,
    #[error("A metadata contact is 1 to 200 printable ASCII characters")]
    InvalidContact,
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
            MetadataError::NoKeyedProvider => (StatusCode::NOT_FOUND, "not_found"),
            MetadataError::InvalidProviderKey => (StatusCode::BAD_REQUEST, "invalid_provider_key"),
            MetadataError::KeyNotSealed => (StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
            MetadataError::ProviderKeyRefused => (StatusCode::BAD_GATEWAY, "provider_key_refused"),
            MetadataError::ProviderKeyMissing => (StatusCode::CONFLICT, "provider_key_missing"),
            MetadataError::InvalidContact => (StatusCode::BAD_REQUEST, "invalid_metadata_contact"),
        }
    }

    fn retry_after(&self) -> Option<Duration> {
        match self {
            MetadataError::RateLimited { retry_after } => Some(*retry_after),
            _ => None,
        }
    }
}

/// Why a provider's cover wasn't fetched. Only logged: the entry is merged without it.
#[derive(Error, Debug)]
pub enum FetchedCoverError {
    #[error("its address isn't an https one on the provider's image host")]
    OffImageHost,
    #[error("the request failed: {0}")]
    RequestFailed(String),
    #[error("the image host answered {0}")]
    Status(u16),
    #[error("it is larger than a cover may be")]
    TooLarge,
    #[error("it is no JPEG, PNG or WebP")]
    NotAPicture,
}

#[cfg(test)]
pub(crate) mod tests {
    use axum::{http::header::RETRY_AFTER, response::IntoResponse};

    use super::*;
    use crate::{
        error_types::AppErrors,
        test_support::{assert_error_answers, assert_internal_answers},
    };

    /// Every error a client can get besides a 500, with its status and key.
    pub(crate) fn client_error_cases() -> Vec<(AppErrors, StatusCode, &'static str)> {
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
                UploadError::InvalidFolderName.into(),
                StatusCode::BAD_REQUEST,
                "invalid_folder_name",
            ),
            (
                UploadError::InvalidFileName.into(),
                StatusCode::BAD_REQUEST,
                "invalid_file_name",
            ),
            (
                UploadError::UnsupportedFileType.into(),
                StatusCode::BAD_REQUEST,
                "unsupported_file_type",
            ),
            (
                UploadError::NotAMediaFile.into(),
                StatusCode::BAD_REQUEST,
                "not_a_media_file",
            ),
            (
                UploadError::PagesInRoot.into(),
                StatusCode::BAD_REQUEST,
                "pages_in_root",
            ),
            (
                UploadError::TracksInRoot.into(),
                StatusCode::BAD_REQUEST,
                "tracks_in_root",
            ),
            (
                UploadError::EmptyFile.into(),
                StatusCode::BAD_REQUEST,
                "empty_file",
            ),
            (
                UploadError::Incomplete.into(),
                StatusCode::BAD_REQUEST,
                "upload_incomplete",
            ),
            (
                UploadError::FolderNotFound.into(),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                UploadError::NotAFolder.into(),
                StatusCode::CONFLICT,
                "not_a_folder",
            ),
            (
                UploadError::FolderAmbiguous.into(),
                StatusCode::CONFLICT,
                "folder_ambiguous",
            ),
            (
                UploadError::FileTaken.into(),
                StatusCode::CONFLICT,
                "file_taken",
            ),
            (
                UploadError::FolderHoldsBooks.into(),
                StatusCode::CONFLICT,
                "folder_holds_books",
            ),
            (
                UploadError::FolderHoldsPages.into(),
                StatusCode::CONFLICT,
                "folder_holds_pages",
            ),
            (
                UploadError::FolderHoldsTracks.into(),
                StatusCode::CONFLICT,
                "folder_holds_tracks",
            ),
            (
                UploadError::FolderNotWritable.into(),
                StatusCode::CONFLICT,
                "folder_not_writable",
            ),
            (
                UploadError::LengthRequired.into(),
                StatusCode::LENGTH_REQUIRED,
                "length_required",
            ),
            (
                UploadError::FileTooLarge.into(),
                StatusCode::PAYLOAD_TOO_LARGE,
                "file_too_large",
            ),
            (
                UploadError::DirectoryUnavailable.into(),
                StatusCode::SERVICE_UNAVAILABLE,
                "directory_unavailable",
            ),
            (
                UploadError::InsufficientStorage.into(),
                StatusCode::INSUFFICIENT_STORAGE,
                "insufficient_storage",
            ),
            (
                UploadError::PathTooLong.into(),
                StatusCode::BAD_REQUEST,
                "path_too_long",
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
                MetadataError::NoKeyedProvider.into(),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                MetadataError::InvalidProviderKey.into(),
                StatusCode::BAD_REQUEST,
                "invalid_provider_key",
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
                MetadataError::InvalidContact.into(),
                StatusCode::BAD_REQUEST,
                "invalid_metadata_contact",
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
            UploadError::TaskFailed.into(),
            MetadataError::KeyNotSealed.into(),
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
