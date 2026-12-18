use std::{fmt::Display, time::Duration};

use axum::{
    body::Body,
    http::{header::RETRY_AFTER, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Serialize;
use thiserror::Error;

/// The body of every error answer: a stable key the app translates through the catalog.
#[derive(Serialize)]
struct ErrorBody {
    error: &'static str,
}

const INTERNAL: (StatusCode, &str) = (StatusCode::INTERNAL_SERVER_ERROR, "internal_error");

pub fn error_response(status: StatusCode, key: &'static str) -> Response<Body> {
    (status, Json(ErrorBody { error: key })).into_response()
}

/// A 500 never tells the client why; the detail goes to the server log instead.
fn respond(status_and_key: (StatusCode, &'static str), detail: &dyn Display) -> Response<Body> {
    let (status, key) = status_and_key;
    if status == StatusCode::INTERNAL_SERVER_ERROR {
        tracing::error!("request failed: {detail}");
    }
    error_response(status, key)
}

/// The answer for a failure whose error type has no `IntoResponse` (e.g. `anyhow`);
/// the caller logs the detail.
pub fn internal_error_response() -> Response<Body> {
    error_response(INTERNAL.0, INTERNAL.1)
}

#[derive(Error, Debug)]
pub enum DatabaseError {
    #[error("Could not initialize the database")]
    DatabaseInitializationFailure,

    #[error("Could not establish a connection to the database")]
    FailedToConnectToDatabase,

    #[error("Failed creation of the database connection pool")]
    ConnectionPoolFailure,

    #[error("Failed getting a connection from the pool")]
    PoolConnectionRetrievalFailure,

    #[error("Failed inserting metadata for one item")]
    InsertionFailure,

    #[error("Failed updating an already existing entry in the database")]
    UpdatingFailure,

    #[error("Tried to delete by key from a table without a single key column")]
    NoSingleKeyColumn,

    #[error("Entry in database is not found")]
    EntryNotFound,

    #[error("Connection executable task has failed")]
    ConnectionExecutableFailure,

    #[error("connection task preparation has failed")]
    TaskPreparationFailure,

    #[error("Failed to get next row from database table")]
    NextRowFailure,

    #[error("Statement Query has failed")]
    QueryFailure,

    #[error("Failed to create a transaction")]
    TransactionFailure,

    #[error("Failed to create a new operation")]
    OperationFailure,

    #[error("Failed to commit the created operation to the transaction")]
    OperationCommitFailure,

    #[error("number of paramaters did not match the number of columns")]
    InvalidParameters,

    #[error(
        "The database's schema is version {found}, newer than this server's {known}: start the \
         newer server again, or restore a backup from the data folder's backups folder"
    )]
    SchemaTooNew { found: i64, known: i64 },

    #[error("Could not back up the database before migrating it")]
    BackupFailure,
}

impl DatabaseError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            DatabaseError::EntryNotFound => (StatusCode::NOT_FOUND, "not_found"),
            DatabaseError::DatabaseInitializationFailure
            | DatabaseError::FailedToConnectToDatabase
            | DatabaseError::ConnectionPoolFailure
            | DatabaseError::PoolConnectionRetrievalFailure
            | DatabaseError::InsertionFailure
            | DatabaseError::UpdatingFailure
            | DatabaseError::NoSingleKeyColumn
            | DatabaseError::ConnectionExecutableFailure
            | DatabaseError::TaskPreparationFailure
            | DatabaseError::NextRowFailure
            | DatabaseError::QueryFailure
            | DatabaseError::TransactionFailure
            | DatabaseError::OperationFailure
            | DatabaseError::OperationCommitFailure
            | DatabaseError::InvalidParameters
            | DatabaseError::SchemaTooNew { .. }
            | DatabaseError::BackupFailure => INTERNAL,
        }
    }
}

impl IntoResponse for DatabaseError {
    fn into_response(self) -> Response<Body> {
        respond(self.status_and_key(), &self)
    }
}

/// Asking for a scan of the added folders. What a scan couldn't read goes into its report, not
/// here.
#[derive(Error, Debug)]
pub enum ScanError {
    #[error("A scan runs or waits already")]
    InProgress,

    #[error("the scan was given up on: it stalled")]
    GivenUp,
}

impl ScanError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            ScanError::InProgress => (StatusCode::CONFLICT, "scan_in_progress"),
            ScanError::GivenUp => INTERNAL,
        }
    }
}

#[derive(Error, Debug)]
pub enum CoverImageError {
    #[error("General error")]
    GeneralError,

    #[error("failed creating the cover")]
    CoverCreationFailed,
}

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

impl PageError {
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

impl TrackError {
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
pub enum RoutingErrors {
    #[error("Failed to start Axum")]
    AxumInitializationFailed(#[source] std::io::Error),
    #[error("Creating TcpListener failed")]
    TcpListenerCreationFailed(#[source] std::io::Error),
}

/// Why the certificate files can't serve HTTPS; each names the setting to fix.
#[derive(Error, Debug)]
pub enum CertificateError {
    #[error("the file {0} names can't be read: {1}")]
    Unreadable(&'static str, std::io::Error),
    #[error("the file TLS_CERT_FILE names holds no certificate in PEM format")]
    NoCertificate,
    #[error("the file TLS_KEY_FILE names holds no private key in PEM format")]
    NoKey,
    #[error("the key in TLS_KEY_FILE can't serve the certificate in TLS_CERT_FILE: {0}")]
    Unusable(rustls::Error),
}

#[derive(Error, Debug)]
pub enum AuthenticationError {
    #[error("Username already taken")]
    UsernameTaken,
    #[error("Email already taken")]
    EmailTaken,
    /// With the account the name belongs to, if any, for the audit log; no answer carries it.
    #[error("Wrong email/username or password")]
    IncorrectCredentials(Option<i64>),
    #[error("Expired Session and Refresh Token")]
    ExpiredSession,
    #[error("Unauthorized session")]
    UnauthorizedSession,
    #[error("Invalid validation code")]
    InvalidValidationCode,
    #[error("Searching the database produced an error")]
    DatabaseSearchFailure,
    #[error("Mismatching passwords")]
    MismatchingPasswords,
    #[error("Failed to store data properly")]
    FailedDataStoring,
    #[error("Failed to create a new randomly generated value")]
    RngCreatorFailed,
    #[error("Hashing sensitive data failed")]
    ErrorHashingData,
    #[error("Failed to calculate the lifetime for tokens")]
    TokenLifetimeCalculationFailed,
    #[error("Failed to convert string into PasswordHash type")]
    StringToPasswordHashConversionFailed,
    #[error("You do not have permission to perform this action")]
    Forbidden,
    #[error("The new password is too short")]
    PasswordTooShort,
    #[error("The new password is too long")]
    PasswordTooLong,
    #[error("Too many failed tries; wait a while before trying again")]
    TooManyAttempts { retry_after: Duration },
    #[error("The email address is not verified yet")]
    EmailNotVerified,
    #[error("The email address is not valid")]
    InvalidEmail,
    #[error("The username is not valid")]
    InvalidUsername,
    #[error("The first sign-up's setup code is missing or wrong")]
    InvalidSetupCode,
    #[error("The current password is wrong")]
    IncorrectPassword,
    #[error("The new password is the current one")]
    PasswordUnchanged,
    #[error("The new email address is the current one")]
    EmailUnchanged,
    #[error("Two-factor authentication is already on")]
    TotpAlreadyEnabled,
    #[error("There is no two-factor setup waiting to be confirmed")]
    TotpSetupNotPending,
    #[error("Two-factor authentication is not on")]
    TotpNotEnabled,
    #[error("A TOTP secret could not be made, encrypted or read")]
    TotpFailure,
    #[error("The last admin can't be made a member")]
    LastAdmin,
    #[error("An admin disabled the account")]
    AccountDisabled,
    #[error("An admin can't do this to their own account")]
    OwnAccount,
    #[error("The listener passed no client address, so the request can't be counted against its client's limit")]
    NoClientAddress,
    #[error("Sign-up is by invite only, and no invite code was given")]
    InviteRequired,
    #[error("The invite code is unknown, used up or expired")]
    InvalidInvite,
    #[error("There is no unused invite with this id")]
    InviteNotFound,
}

impl AuthenticationError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            AuthenticationError::UsernameTaken => (StatusCode::CONFLICT, "username_taken"),
            AuthenticationError::EmailTaken => (StatusCode::CONFLICT, "email_taken"),
            AuthenticationError::IncorrectCredentials(_) => {
                (StatusCode::UNAUTHORIZED, "incorrect_credentials")
            }
            AuthenticationError::ExpiredSession | AuthenticationError::UnauthorizedSession => {
                (StatusCode::UNAUTHORIZED, "unauthorized")
            }
            AuthenticationError::InvalidValidationCode => {
                (StatusCode::BAD_REQUEST, "invalid_or_expired_code")
            }
            AuthenticationError::MismatchingPasswords => {
                (StatusCode::BAD_REQUEST, "passwords_do_not_match")
            }
            AuthenticationError::PasswordTooShort => {
                (StatusCode::BAD_REQUEST, "password_too_short")
            }
            AuthenticationError::PasswordTooLong => (StatusCode::BAD_REQUEST, "password_too_long"),
            AuthenticationError::TooManyAttempts { .. } => {
                (StatusCode::TOO_MANY_REQUESTS, "too_many_attempts")
            }
            AuthenticationError::EmailNotVerified => (StatusCode::FORBIDDEN, "email_not_verified"),
            AuthenticationError::InvalidEmail => (StatusCode::BAD_REQUEST, "invalid_email"),
            AuthenticationError::InvalidUsername => (StatusCode::BAD_REQUEST, "invalid_username"),
            AuthenticationError::InvalidSetupCode => (StatusCode::FORBIDDEN, "invalid_setup_code"),
            AuthenticationError::IncorrectPassword => {
                (StatusCode::BAD_REQUEST, "incorrect_password")
            }
            AuthenticationError::PasswordUnchanged => {
                (StatusCode::BAD_REQUEST, "password_unchanged")
            }
            AuthenticationError::EmailUnchanged => (StatusCode::BAD_REQUEST, "email_unchanged"),
            AuthenticationError::TotpAlreadyEnabled => {
                (StatusCode::CONFLICT, "totp_already_enabled")
            }
            AuthenticationError::TotpSetupNotPending => {
                (StatusCode::CONFLICT, "totp_setup_not_pending")
            }
            AuthenticationError::TotpNotEnabled => (StatusCode::CONFLICT, "totp_not_enabled"),
            AuthenticationError::LastAdmin => (StatusCode::CONFLICT, "last_admin"),
            AuthenticationError::AccountDisabled => (StatusCode::FORBIDDEN, "account_disabled"),
            AuthenticationError::OwnAccount => (StatusCode::CONFLICT, "own_account"),
            AuthenticationError::InviteRequired => (StatusCode::FORBIDDEN, "invite_required"),
            AuthenticationError::InvalidInvite => (StatusCode::FORBIDDEN, "invalid_invite"),
            AuthenticationError::InviteNotFound => (StatusCode::NOT_FOUND, "invite_not_found"),
            AuthenticationError::Forbidden => (StatusCode::FORBIDDEN, "forbidden"),
            AuthenticationError::DatabaseSearchFailure
            | AuthenticationError::FailedDataStoring
            | AuthenticationError::RngCreatorFailed
            | AuthenticationError::ErrorHashingData
            | AuthenticationError::TokenLifetimeCalculationFailed
            | AuthenticationError::StringToPasswordHashConversionFailed
            | AuthenticationError::TotpFailure
            | AuthenticationError::NoClientAddress => INTERNAL,
        }
    }
}

#[derive(Error, Debug)]
pub enum EmailErrors {
    #[error("Email is not set up")]
    EmailSetUpNotFound,
    #[error("Could not set up the smtp connection")]
    SMTPConnectionFailed,
    #[error("Could not create a smtp client builder")]
    ClientBuilderFailed,
    #[error("Failed to send the email")]
    SendingFailure,
    #[error("The SMTP password could not be sealed")]
    PasswordNotSealed,
    #[error("The SMTP host is not a host name or address")]
    InvalidSmtpHost,
    #[error("The SMTP port is not 1 to 65535")]
    InvalidSmtpPort,
    #[error("The sender's address is not an email address")]
    InvalidSenderAddress,
    #[error("The sender's name is empty, too long or has control characters")]
    InvalidSenderName,
    #[error(
        "The SMTP login is too long or has control characters, or a password came without one"
    )]
    InvalidSmtpLogin,
    #[error("The SMTP password is empty, too long or has control characters")]
    InvalidSmtpPassword,
    #[error("An SMTP login came without a password and none is kept")]
    SmtpPasswordMissing,
    #[error("An SMTP login needs an encrypted connection")]
    PlaintextSmtpLogin,
    #[error("Too many test mails; the next one in {retry_after:?}")]
    TestMailTooSoon { retry_after: Duration },
    #[error("The test mail's SMTP server could not be reached")]
    SmtpUnreachable,
    #[error("The test mail's SMTP server gave no encrypted connection")]
    SmtpTlsFailed,
    #[error("The test mail's SMTP server refused the login")]
    SmtpLoginRefused,
    #[error("The test mail's SMTP server refused the mail")]
    SmtpMailRefused,
}

impl EmailErrors {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            EmailErrors::EmailSetUpNotFound => {
                (StatusCode::SERVICE_UNAVAILABLE, "email_not_configured")
            }
            EmailErrors::SMTPConnectionFailed
            | EmailErrors::ClientBuilderFailed
            | EmailErrors::SendingFailure
            | EmailErrors::PasswordNotSealed => INTERNAL,
            EmailErrors::InvalidSmtpHost => (StatusCode::BAD_REQUEST, "invalid_smtp_host"),
            EmailErrors::InvalidSmtpPort => (StatusCode::BAD_REQUEST, "invalid_smtp_port"),
            EmailErrors::InvalidSenderAddress => {
                (StatusCode::BAD_REQUEST, "invalid_sender_address")
            }
            EmailErrors::InvalidSenderName => (StatusCode::BAD_REQUEST, "invalid_sender_name"),
            EmailErrors::InvalidSmtpLogin => (StatusCode::BAD_REQUEST, "invalid_smtp_login"),
            EmailErrors::InvalidSmtpPassword => (StatusCode::BAD_REQUEST, "invalid_smtp_password"),
            EmailErrors::SmtpPasswordMissing => (StatusCode::BAD_REQUEST, "smtp_password_missing"),
            EmailErrors::PlaintextSmtpLogin => (StatusCode::BAD_REQUEST, "plaintext_smtp_login"),
            EmailErrors::TestMailTooSoon { .. } => {
                (StatusCode::TOO_MANY_REQUESTS, "test_mail_too_soon")
            }
            EmailErrors::SmtpUnreachable => (StatusCode::BAD_GATEWAY, "smtp_connect_failed"),
            EmailErrors::SmtpTlsFailed => (StatusCode::BAD_GATEWAY, "smtp_tls_failed"),
            EmailErrors::SmtpLoginRefused => (StatusCode::BAD_GATEWAY, "smtp_login_failed"),
            EmailErrors::SmtpMailRefused => (StatusCode::BAD_GATEWAY, "smtp_send_failed"),
        }
    }
}

#[derive(Error, Debug)]
pub enum SettingsError {
    #[error("The locale is not a language the server offers")]
    InvalidLocale,
}

impl SettingsError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            SettingsError::InvalidLocale => (StatusCode::BAD_REQUEST, "invalid_locale"),
        }
    }
}

#[derive(Error, Debug)]
pub enum ReadingModeError {
    #[error("The reading mode is not rtl, ltr or continuous")]
    InvalidReadingMode,
}

impl ReadingModeError {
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

impl ScoreError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            ScoreError::InvalidScore => (StatusCode::BAD_REQUEST, "invalid_score"),
        }
    }
}

/// Changes an admin makes to libraries and series.
#[derive(Error, Debug)]
pub enum LibraryError {
    #[error("The name is empty or longer than 200 characters")]
    InvalidName,
    #[error("A release year is outside 1 to 9999, or the first comes after the last")]
    InvalidReleaseYears,
    #[error("The series still has books")]
    SeriesNotEmpty,
    #[error("A merge would put audio books and other books into one series")]
    MixedSeries,
    #[error("A book's details are past their limits, or a number is below 0")]
    InvalidBookDetails,
    #[error("A library's or a series' description is longer than 10 000 characters")]
    InvalidDescription,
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

impl LibraryError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            LibraryError::InvalidName => (StatusCode::BAD_REQUEST, "invalid_name"),
            LibraryError::InvalidReleaseYears => (StatusCode::BAD_REQUEST, "invalid_release_years"),
            LibraryError::SeriesNotEmpty => (StatusCode::CONFLICT, "series_not_empty"),
            LibraryError::MixedSeries => (StatusCode::CONFLICT, "mixed_series"),
            LibraryError::InvalidBookDetails => (StatusCode::BAD_REQUEST, "invalid_book_details"),
            LibraryError::InvalidDescription => (StatusCode::BAD_REQUEST, "invalid_description"),
            LibraryError::InvalidChapterPage => (StatusCode::BAD_REQUEST, "invalid_chapter_page"),
            LibraryError::InvalidCheckpointDescription => {
                (StatusCode::BAD_REQUEST, "invalid_checkpoint_description")
            }
            LibraryError::InvalidCheckpointPosition => {
                (StatusCode::BAD_REQUEST, "invalid_checkpoint_position")
            }
            LibraryError::InvalidCheckpointParent => {
                (StatusCode::BAD_REQUEST, "invalid_checkpoint_parent")
            }
        }
    }
}

/// Adding a folder for the scanner to read.
#[derive(Error, Debug)]
pub enum DirectoryError {
    #[error("The path is not absolute, or names no existing folder")]
    NotFound,
    #[error("The folder has been added already")]
    Taken,
    #[error("The folder lies inside or around another folder, the cover folder or the database's")]
    Overlaps,
    #[error("Looking at the folder on disk did not finish")]
    TaskFailed,
    #[error("The folder was added for uploads alone, and is never scanned")]
    NotScanned,
}

impl DirectoryError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            DirectoryError::NotFound => (StatusCode::BAD_REQUEST, "directory_not_found"),
            DirectoryError::Taken => (StatusCode::CONFLICT, "directory_taken"),
            DirectoryError::Overlaps => (StatusCode::CONFLICT, "directory_overlaps"),
            DirectoryError::TaskFailed => INTERNAL,
            DirectoryError::NotScanned => (StatusCode::CONFLICT, "directory_not_scanned"),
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

impl MetadataError {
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

/// A shipped translation file that breaks a rule: the server doesn't start with one. `file` is
/// the path under `translations/`, `key` the dotted name inside the file.
#[derive(Debug, Error, PartialEq)]
pub enum ShippedTranslationError {
    #[error(
        "{file}: not <language>/language.json or <language>/frontend|backend/<namespace>.json"
    )]
    UnexpectedFile { file: String },
    #[error("{file}: {code} is not a language code such as de or pt-BR")]
    BadLanguageCode { file: String, code: String },
    #[error("{file}: {reason}")]
    InvalidJson { file: String, reason: String },
    #[error("{file}: the file must hold one JSON object")]
    NotAnObject { file: String },
    #[error("{file}: {key}: a value must be a text or an object of texts")]
    NotText { file: String, key: String },
    #[error("{file}: {key}: names use only a-z, 0-9 and _")]
    BadName { file: String, key: String },
    #[error("{file}: {key}: the text is empty")]
    EmptyText { file: String, key: String },
    #[error("{file}: {key}: a hint needs a text of the same name next to it")]
    HintWithoutText { file: String, key: String },
    #[error("{file}: {key}: hints belong in the English files")]
    HintOutsideSource { file: String, key: String },
    #[error("translations/{code}/language.json is missing")]
    MissingLanguageFile { code: String },
    #[error("{file}: {namespace} is in frontend/ in one file and in backend/ in another")]
    SideMismatch { file: String, namespace: String },
    #[error("{file}: {key}: the English files have no such key")]
    UnknownKey { file: String, key: String },
    #[error("{file}: {key}: the placeholders must be the English text's: {expected}")]
    PlaceholdersDiffer {
        file: String,
        key: String,
        expected: String,
    },
}

/// The catalog as the apps read it, and as admins change it.
#[derive(Error, Debug)]
pub enum TranslationError {
    #[error("The server doesn't offer this language")]
    UnknownLocale,
    #[error("The catalog has no text for {key}")]
    MissingText { key: String },
    #[error("The code isn't shaped like a language's: de, fil or pt-BR")]
    InvalidLanguageCode,
    #[error("A language with this code exists already")]
    LanguageTaken,
    #[error("The language's name is empty or longer than 200 characters")]
    InvalidName,
    #[error("The language's icon is empty or longer than 32 characters")]
    InvalidIcon,
    #[error("The default language would be one the server doesn't offer")]
    DefaultLanguageDisabled,
    #[error("English is the source of every text, so its texts aren't changed here")]
    SourceReadOnly,
    #[error("The text's placeholders aren't those of its English text")]
    PlaceholderMismatch,
    #[error("The catalog has no such key, nor is it a count form of one it has")]
    UnknownKey,
    #[error("The shipped translations could not be read")]
    ShippedUnreadable,
}

impl TranslationError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            TranslationError::UnknownLocale => (StatusCode::NOT_FOUND, "not_found"),
            TranslationError::MissingText { .. } => INTERNAL,
            TranslationError::InvalidLanguageCode => {
                (StatusCode::BAD_REQUEST, "invalid_language_code")
            }
            TranslationError::LanguageTaken => (StatusCode::CONFLICT, "language_taken"),
            TranslationError::InvalidName => (StatusCode::BAD_REQUEST, "invalid_name"),
            TranslationError::InvalidIcon => (StatusCode::BAD_REQUEST, "invalid_icon"),
            TranslationError::DefaultLanguageDisabled => {
                (StatusCode::CONFLICT, "default_language_disabled")
            }
            TranslationError::SourceReadOnly => (StatusCode::CONFLICT, "source_language_read_only"),
            TranslationError::PlaceholderMismatch => {
                (StatusCode::BAD_REQUEST, "placeholder_mismatch")
            }
            TranslationError::UnknownKey => (StatusCode::NOT_FOUND, "not_found"),
            TranslationError::ShippedUnreadable => INTERNAL,
        }
    }
}

/// Starting, joining and steering a watch room.
#[derive(Error, Debug)]
pub enum WatchRoomError {
    #[error("No open room has this code or id, or the caller isn't in it")]
    NotFound,
    #[error("The room has as many members as it takes")]
    Full,
    #[error("Too many wrong room codes; try again after `retry_after`")]
    TooManyCodes { retry_after: Duration },
}

impl WatchRoomError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            WatchRoomError::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            WatchRoomError::Full => (StatusCode::CONFLICT, "room_full"),
            WatchRoomError::TooManyCodes { .. } => {
                (StatusCode::TOO_MANY_REQUESTS, "too_many_room_codes")
            }
        }
    }
}

#[derive(Debug, Error)]
pub enum AppErrors {
    #[error(transparent)]
    Database(#[from] DatabaseError),
    #[error(transparent)]
    Authentication(#[from] AuthenticationError),
    #[error(transparent)]
    Email(#[from] EmailErrors),
    #[error(transparent)]
    Settings(#[from] SettingsError),
    #[error(transparent)]
    Translation(#[from] TranslationError),
    #[error(transparent)]
    Pages(#[from] PageError),
    #[error(transparent)]
    Tracks(#[from] TrackError),
    #[error(transparent)]
    ReadingMode(#[from] ReadingModeError),
    #[error(transparent)]
    Score(#[from] ScoreError),
    #[error(transparent)]
    Library(#[from] LibraryError),
    #[error(transparent)]
    Directory(#[from] DirectoryError),
    #[error(transparent)]
    Upload(#[from] UploadError),
    #[error(transparent)]
    Scan(#[from] ScanError),
    #[error(transparent)]
    Metadata(#[from] MetadataError),
    #[error(transparent)]
    WatchRoom(#[from] WatchRoomError),
    #[error("The request's body, path or query could not be read")]
    InvalidRequest,
}

impl AppErrors {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            AppErrors::Database(err) => err.status_and_key(),
            AppErrors::Authentication(err) => err.status_and_key(),
            AppErrors::Email(err) => err.status_and_key(),
            AppErrors::Settings(err) => err.status_and_key(),
            AppErrors::Translation(err) => err.status_and_key(),
            AppErrors::Pages(err) => err.status_and_key(),
            AppErrors::Tracks(err) => err.status_and_key(),
            AppErrors::ReadingMode(err) => err.status_and_key(),
            AppErrors::Score(err) => err.status_and_key(),
            AppErrors::Library(err) => err.status_and_key(),
            AppErrors::Directory(err) => err.status_and_key(),
            AppErrors::Upload(err) => err.status_and_key(),
            AppErrors::Scan(err) => err.status_and_key(),
            AppErrors::Metadata(err) => err.status_and_key(),
            AppErrors::WatchRoom(err) => err.status_and_key(),
            AppErrors::InvalidRequest => (StatusCode::BAD_REQUEST, "invalid_request"),
        }
    }

    /// How long the client should wait before it tries again, sent as `Retry-After`.
    fn retry_after(&self) -> Option<Duration> {
        match self {
            AppErrors::Authentication(AuthenticationError::TooManyAttempts { retry_after })
            | AppErrors::Email(EmailErrors::TestMailTooSoon { retry_after })
            | AppErrors::Metadata(MetadataError::RateLimited { retry_after })
            | AppErrors::WatchRoom(WatchRoomError::TooManyCodes { retry_after }) => {
                Some(*retry_after)
            }
            _ => None,
        }
    }
}

impl IntoResponse for AppErrors {
    fn into_response(self) -> Response<Body> {
        let mut response = respond(self.status_and_key(), &self);
        if let Some(retry_after) = self.retry_after() {
            response.headers_mut().insert(
                RETRY_AFTER,
                HeaderValue::from(whole_seconds_rounded_up(retry_after)),
            );
        }
        response
    }
}

/// Rounded up, so a client that waits exactly this long finds the lock open.
fn whole_seconds_rounded_up(duration: Duration) -> u64 {
    duration.as_secs() + u64::from(duration.subsec_nanos() > 0)
}

#[derive(Error, Debug)]
pub enum ApplicationSetUpErrors {
    #[error("Failed creating directory")]
    DirectoryCreationFailure,
    #[error("Failed filling bytes")]
    SysRngFailure,
    #[error("Failed to convert secrets to toml string")]
    SecretConversionFailure,
    #[error("Failed to write to document")]
    DocumentWritingFailure,
    #[error("Failed to read from document")]
    DocumentReadingFailure,
    #[error("Deserializing the secret has failed")]
    SecretDeserializingError,
    #[error("this system names no folder for application data; set DATA_DIR")]
    NoDataFolder,
    #[error("Renaming file failed")]
    RenamingFileFailure,
    #[error("the setting {0} is missing; it is required when SMTP_HOST is set")]
    MissingSetting(&'static str),
    #[error("the setting {0} has an invalid value")]
    InvalidSetting(&'static str),
    #[error("SMTP_USERNAME and SMTP_PASSWORD must be set together")]
    IncompleteSmtpLogin,
    #[error("SMTP_TLS=none would send the SMTP password unencrypted")]
    PlaintextSmtpLogin,
    #[error("the signing key in secrets.toml is not 32 base64-encoded bytes")]
    InvalidSigningKey,
    #[error("secrets.toml could not be restricted to its owner")]
    SecretsPermissionFailure,
    #[error("TLS_CERT_FILE and TLS_KEY_FILE must be set together")]
    IncompleteTlsSettings,
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::database_related_scripts::translation_seed;
    use serde_json::{json, Value};

    async fn answer(response: Response<Body>) -> (StatusCode, Value) {
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    /// Every error a client can get besides a 500, with its status and key.
    fn client_error_cases() -> Vec<(AppErrors, StatusCode, &'static str)> {
        use AuthenticationError as Auth;
        vec![
            (
                Auth::IncorrectCredentials(Some(1)).into(),
                StatusCode::UNAUTHORIZED,
                "incorrect_credentials",
            ),
            (
                Auth::UnauthorizedSession.into(),
                StatusCode::UNAUTHORIZED,
                "unauthorized",
            ),
            (
                Auth::ExpiredSession.into(),
                StatusCode::UNAUTHORIZED,
                "unauthorized",
            ),
            (Auth::Forbidden.into(), StatusCode::FORBIDDEN, "forbidden"),
            (Auth::EmailTaken.into(), StatusCode::CONFLICT, "email_taken"),
            (
                Auth::UsernameTaken.into(),
                StatusCode::CONFLICT,
                "username_taken",
            ),
            (
                Auth::InvalidValidationCode.into(),
                StatusCode::BAD_REQUEST,
                "invalid_or_expired_code",
            ),
            (
                Auth::InvalidEmail.into(),
                StatusCode::BAD_REQUEST,
                "invalid_email",
            ),
            (
                Auth::InvalidUsername.into(),
                StatusCode::BAD_REQUEST,
                "invalid_username",
            ),
            (
                Auth::InvalidSetupCode.into(),
                StatusCode::FORBIDDEN,
                "invalid_setup_code",
            ),
            (
                Auth::IncorrectPassword.into(),
                StatusCode::BAD_REQUEST,
                "incorrect_password",
            ),
            (
                Auth::PasswordUnchanged.into(),
                StatusCode::BAD_REQUEST,
                "password_unchanged",
            ),
            (
                Auth::EmailUnchanged.into(),
                StatusCode::BAD_REQUEST,
                "email_unchanged",
            ),
            (
                Auth::TotpAlreadyEnabled.into(),
                StatusCode::CONFLICT,
                "totp_already_enabled",
            ),
            (
                Auth::TotpSetupNotPending.into(),
                StatusCode::CONFLICT,
                "totp_setup_not_pending",
            ),
            (
                Auth::TotpNotEnabled.into(),
                StatusCode::CONFLICT,
                "totp_not_enabled",
            ),
            (Auth::LastAdmin.into(), StatusCode::CONFLICT, "last_admin"),
            (
                Auth::AccountDisabled.into(),
                StatusCode::FORBIDDEN,
                "account_disabled",
            ),
            (Auth::OwnAccount.into(), StatusCode::CONFLICT, "own_account"),
            (
                Auth::InviteRequired.into(),
                StatusCode::FORBIDDEN,
                "invite_required",
            ),
            (
                Auth::InvalidInvite.into(),
                StatusCode::FORBIDDEN,
                "invalid_invite",
            ),
            (
                Auth::InviteNotFound.into(),
                StatusCode::NOT_FOUND,
                "invite_not_found",
            ),
            (
                Auth::MismatchingPasswords.into(),
                StatusCode::BAD_REQUEST,
                "passwords_do_not_match",
            ),
            (
                Auth::PasswordTooShort.into(),
                StatusCode::BAD_REQUEST,
                "password_too_short",
            ),
            (
                Auth::PasswordTooLong.into(),
                StatusCode::BAD_REQUEST,
                "password_too_long",
            ),
            (
                Auth::TooManyAttempts {
                    retry_after: Duration::from_secs(60),
                }
                .into(),
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_attempts",
            ),
            (
                Auth::EmailNotVerified.into(),
                StatusCode::FORBIDDEN,
                "email_not_verified",
            ),
            (
                EmailErrors::EmailSetUpNotFound.into(),
                StatusCode::SERVICE_UNAVAILABLE,
                "email_not_configured",
            ),
            (
                EmailErrors::InvalidSmtpHost.into(),
                StatusCode::BAD_REQUEST,
                "invalid_smtp_host",
            ),
            (
                EmailErrors::InvalidSmtpPort.into(),
                StatusCode::BAD_REQUEST,
                "invalid_smtp_port",
            ),
            (
                EmailErrors::InvalidSenderAddress.into(),
                StatusCode::BAD_REQUEST,
                "invalid_sender_address",
            ),
            (
                EmailErrors::InvalidSenderName.into(),
                StatusCode::BAD_REQUEST,
                "invalid_sender_name",
            ),
            (
                EmailErrors::InvalidSmtpLogin.into(),
                StatusCode::BAD_REQUEST,
                "invalid_smtp_login",
            ),
            (
                EmailErrors::InvalidSmtpPassword.into(),
                StatusCode::BAD_REQUEST,
                "invalid_smtp_password",
            ),
            (
                EmailErrors::SmtpPasswordMissing.into(),
                StatusCode::BAD_REQUEST,
                "smtp_password_missing",
            ),
            (
                EmailErrors::PlaintextSmtpLogin.into(),
                StatusCode::BAD_REQUEST,
                "plaintext_smtp_login",
            ),
            (
                EmailErrors::TestMailTooSoon {
                    retry_after: Duration::from_secs(60),
                }
                .into(),
                StatusCode::TOO_MANY_REQUESTS,
                "test_mail_too_soon",
            ),
            (
                EmailErrors::SmtpUnreachable.into(),
                StatusCode::BAD_GATEWAY,
                "smtp_connect_failed",
            ),
            (
                EmailErrors::SmtpTlsFailed.into(),
                StatusCode::BAD_GATEWAY,
                "smtp_tls_failed",
            ),
            (
                EmailErrors::SmtpLoginRefused.into(),
                StatusCode::BAD_GATEWAY,
                "smtp_login_failed",
            ),
            (
                EmailErrors::SmtpMailRefused.into(),
                StatusCode::BAD_GATEWAY,
                "smtp_send_failed",
            ),
            (
                SettingsError::InvalidLocale.into(),
                StatusCode::BAD_REQUEST,
                "invalid_locale",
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
                LibraryError::InvalidName.into(),
                StatusCode::BAD_REQUEST,
                "invalid_name",
            ),
            (
                LibraryError::InvalidReleaseYears.into(),
                StatusCode::BAD_REQUEST,
                "invalid_release_years",
            ),
            (
                LibraryError::SeriesNotEmpty.into(),
                StatusCode::CONFLICT,
                "series_not_empty",
            ),
            (
                LibraryError::MixedSeries.into(),
                StatusCode::CONFLICT,
                "mixed_series",
            ),
            (
                LibraryError::InvalidBookDetails.into(),
                StatusCode::BAD_REQUEST,
                "invalid_book_details",
            ),
            (
                LibraryError::InvalidDescription.into(),
                StatusCode::BAD_REQUEST,
                "invalid_description",
            ),
            (
                LibraryError::InvalidChapterPage.into(),
                StatusCode::BAD_REQUEST,
                "invalid_chapter_page",
            ),
            (
                LibraryError::InvalidCheckpointDescription.into(),
                StatusCode::BAD_REQUEST,
                "invalid_checkpoint_description",
            ),
            (
                LibraryError::InvalidCheckpointPosition.into(),
                StatusCode::BAD_REQUEST,
                "invalid_checkpoint_position",
            ),
            (
                LibraryError::InvalidCheckpointParent.into(),
                StatusCode::BAD_REQUEST,
                "invalid_checkpoint_parent",
            ),
            (
                DirectoryError::NotFound.into(),
                StatusCode::BAD_REQUEST,
                "directory_not_found",
            ),
            (
                DirectoryError::Taken.into(),
                StatusCode::CONFLICT,
                "directory_taken",
            ),
            (
                DirectoryError::Overlaps.into(),
                StatusCode::CONFLICT,
                "directory_overlaps",
            ),
            (
                DirectoryError::NotScanned.into(),
                StatusCode::CONFLICT,
                "directory_not_scanned",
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
                ScanError::InProgress.into(),
                StatusCode::CONFLICT,
                "scan_in_progress",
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
                DatabaseError::EntryNotFound.into(),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                TranslationError::UnknownLocale.into(),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                TranslationError::InvalidLanguageCode.into(),
                StatusCode::BAD_REQUEST,
                "invalid_language_code",
            ),
            (
                TranslationError::LanguageTaken.into(),
                StatusCode::CONFLICT,
                "language_taken",
            ),
            (
                TranslationError::InvalidName.into(),
                StatusCode::BAD_REQUEST,
                "invalid_name",
            ),
            (
                TranslationError::InvalidIcon.into(),
                StatusCode::BAD_REQUEST,
                "invalid_icon",
            ),
            (
                TranslationError::DefaultLanguageDisabled.into(),
                StatusCode::CONFLICT,
                "default_language_disabled",
            ),
            (
                TranslationError::SourceReadOnly.into(),
                StatusCode::CONFLICT,
                "source_language_read_only",
            ),
            (
                TranslationError::PlaceholderMismatch.into(),
                StatusCode::BAD_REQUEST,
                "placeholder_mismatch",
            ),
            (
                TranslationError::UnknownKey.into(),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                WatchRoomError::NotFound.into(),
                StatusCode::NOT_FOUND,
                "not_found",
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
            (
                WatchRoomError::Full.into(),
                StatusCode::CONFLICT,
                "room_full",
            ),
            (
                WatchRoomError::TooManyCodes {
                    retry_after: Duration::from_secs(6),
                }
                .into(),
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_room_codes",
            ),
            (
                AppErrors::InvalidRequest,
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
        ]
    }

    #[tokio::test]
    async fn client_errors_answer_with_their_own_status_and_key() {
        for (error, expected_status, expected_key) in client_error_cases() {
            let label = error.to_string();
            let (status, body) = answer(error.into_response()).await;
            assert_eq!(status, expected_status, "{label}");
            assert_eq!(body, json!({ "error": expected_key }), "{label}");
        }
    }

    #[test]
    fn the_english_error_texts_cover_exactly_the_keys_the_api_answers() {
        let mut answered: BTreeSet<&str> = client_error_cases()
            .iter()
            .map(|(_, _, key)| *key)
            .collect();
        // Answered outside the error enums: every 500, and the router's own answers (`helpers.rs`).
        answered.extend([
            "internal_error",
            "not_found",
            "method_not_allowed",
            "not_implemented",
        ]);

        let catalog = translation_seed::shipped().unwrap();
        let texts: BTreeSet<&str> = catalog
            .keys
            .keys()
            .filter(|key| key.namespace == "errors")
            .map(|key| key.name.as_str())
            .collect();
        assert_eq!(texts, answered);
    }

    #[tokio::test]
    async fn internal_failures_answer_500_without_their_detail() {
        use AuthenticationError as Auth;
        let cases: Vec<AppErrors> = vec![
            Auth::DatabaseSearchFailure.into(),
            Auth::FailedDataStoring.into(),
            Auth::RngCreatorFailed.into(),
            MetadataError::KeyNotSealed.into(),
            Auth::ErrorHashingData.into(),
            Auth::TokenLifetimeCalculationFailed.into(),
            Auth::StringToPasswordHashConversionFailed.into(),
            Auth::TotpFailure.into(),
            Auth::NoClientAddress.into(),
            EmailErrors::SMTPConnectionFailed.into(),
            EmailErrors::ClientBuilderFailed.into(),
            EmailErrors::SendingFailure.into(),
            DatabaseError::DatabaseInitializationFailure.into(),
            DatabaseError::FailedToConnectToDatabase.into(),
            DatabaseError::ConnectionPoolFailure.into(),
            DatabaseError::PoolConnectionRetrievalFailure.into(),
            DatabaseError::InsertionFailure.into(),
            DatabaseError::UpdatingFailure.into(),
            DatabaseError::NoSingleKeyColumn.into(),
            DatabaseError::ConnectionExecutableFailure.into(),
            DatabaseError::TaskPreparationFailure.into(),
            DatabaseError::NextRowFailure.into(),
            DatabaseError::QueryFailure.into(),
            DatabaseError::TransactionFailure.into(),
            DatabaseError::OperationFailure.into(),
            DatabaseError::OperationCommitFailure.into(),
            DatabaseError::InvalidParameters.into(),
            DirectoryError::TaskFailed.into(),
            UploadError::TaskFailed.into(),
            TrackError::TaskFailed.into(),
            TrackError::Unreadable(std::io::ErrorKind::PermissionDenied.into()).into(),
            ScanError::GivenUp.into(),
            TranslationError::MissingText {
                key: "email.verify_email.body".to_string(),
            }
            .into(),
            TranslationError::ShippedUnreadable.into(),
        ];

        for error in cases {
            let label = error.to_string();
            let (status, body) = answer(error.into_response()).await;
            assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{label}");
            assert_eq!(body, json!({ "error": "internal_error" }), "{label}");
        }
    }

    #[test]
    fn a_429_says_when_to_try_again_in_whole_seconds_rounded_up() {
        for (retry_after, expected) in [
            (Duration::from_secs(90), "90"),
            (Duration::from_millis(1500), "2"),
            (Duration::from_millis(1), "1"),
        ] {
            let errors: [AppErrors; 3] = [
                AuthenticationError::TooManyAttempts { retry_after }.into(),
                EmailErrors::TestMailTooSoon { retry_after }.into(),
                WatchRoomError::TooManyCodes { retry_after }.into(),
            ];
            for error in errors {
                let label = error.to_string();
                let response = error.into_response();
                assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS, "{label}");
                assert_eq!(response.headers()[RETRY_AFTER], expected, "{label}");
            }
        }

        let other: AppErrors = AuthenticationError::IncorrectCredentials(None).into();
        assert!(
            !other.into_response().headers().contains_key(RETRY_AFTER),
            "only a 429 says when to retry"
        );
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

    #[tokio::test]
    async fn a_database_error_answers_in_the_same_shape_on_its_own() {
        let (status, body) = answer(DatabaseError::EntryNotFound.into_response()).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body, json!({ "error": "not_found" }));

        let (status, body) = answer(DatabaseError::QueryFailure.into_response()).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body, json!({ "error": "internal_error" }));
    }

    #[tokio::test]
    async fn the_generic_internal_answer_is_json_too() {
        let (status, body) = answer(internal_error_response()).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body, json!({ "error": "internal_error" }));
    }
}
