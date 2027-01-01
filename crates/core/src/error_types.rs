use std::{error::Error, fmt::Display, time::Duration};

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

pub const INTERNAL: (StatusCode, &str) = (StatusCode::INTERNAL_SERVER_ERROR, "internal_error");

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

/// A module's own error enum: it reaches the handler inside [`AppErrors::Module`], and answers as
/// its own `status_and_key` match says.
pub trait ModuleError: Error + Send + Sync + 'static {
    fn status_and_key(&self) -> (StatusCode, &'static str);

    /// How long the client should wait before it tries again, sent as `Retry-After`.
    fn retry_after(&self) -> Option<Duration> {
        None
    }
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
        "The database's {module} schema is version {found}, newer than this server's {known}: \
         start the newer server again, or restore a backup from the data folder's backups folder"
    )]
    SchemaTooNew {
        module: &'static str,
        found: i64,
        known: i64,
    },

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

/// Changes an admin makes to libraries and series.
#[derive(Error, Debug)]
pub enum LibraryError {
    #[error("The name is empty or longer than 200 characters")]
    InvalidName,
    #[error("A library's or a series' description is longer than 10 000 characters")]
    InvalidDescription,
    #[error("No module of this server reads libraries of this type")]
    ModuleOff,
    #[error("A directory names the library, and its folders would go to another module")]
    HasDirectories,
}

impl LibraryError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            LibraryError::InvalidName => (StatusCode::BAD_REQUEST, "invalid_name"),
            LibraryError::InvalidDescription => (StatusCode::BAD_REQUEST, "invalid_description"),
            LibraryError::ModuleOff => (StatusCode::CONFLICT, "module_off"),
            LibraryError::HasDirectories => (StatusCode::CONFLICT, "library_has_directories"),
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

/// What an admin uploads into an added directory, and where it goes; a module adds its own rules
/// in an error of its own.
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
    #[error("The directory's library is of a type whose module takes no uploads")]
    NotSupported,
}

impl ModuleError for UploadError {
    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            UploadError::InvalidFolderName => (StatusCode::BAD_REQUEST, "invalid_folder_name"),
            UploadError::InvalidFileName => (StatusCode::BAD_REQUEST, "invalid_file_name"),
            UploadError::UnsupportedFileType => (StatusCode::BAD_REQUEST, "unsupported_file_type"),
            UploadError::NotAMediaFile => (StatusCode::BAD_REQUEST, "not_a_media_file"),
            UploadError::PathTooLong => (StatusCode::BAD_REQUEST, "path_too_long"),
            UploadError::EmptyFile => (StatusCode::BAD_REQUEST, "empty_file"),
            UploadError::Incomplete => (StatusCode::BAD_REQUEST, "upload_incomplete"),
            UploadError::FolderNotFound => (StatusCode::NOT_FOUND, "not_found"),
            UploadError::NotAFolder => (StatusCode::CONFLICT, "not_a_folder"),
            UploadError::FolderAmbiguous => (StatusCode::CONFLICT, "folder_ambiguous"),
            UploadError::FileTaken => (StatusCode::CONFLICT, "file_taken"),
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
            UploadError::NotSupported => (StatusCode::CONFLICT, "uploads_not_supported"),
        }
    }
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
    Library(#[from] LibraryError),
    #[error(transparent)]
    Directory(#[from] DirectoryError),
    #[error(transparent)]
    Scan(#[from] ScanError),
    /// Boxed behind a trait because a module depends on the core, so the core can't name its type.
    #[error("{0}")]
    Module(Box<dyn ModuleError>),
    #[error("The request's body, path or query could not be read")]
    InvalidRequest,
}

impl<E: ModuleError> From<E> for AppErrors {
    fn from(err: E) -> Self {
        AppErrors::Module(Box::new(err))
    }
}

impl AppErrors {
    /// The module's error this is, if it is one of type `E`.
    pub fn module<E: ModuleError>(&self) -> Option<&E> {
        match self {
            AppErrors::Module(err) => {
                let err: &(dyn Error + 'static) = &**err;
                err.downcast_ref()
            }
            _ => None,
        }
    }

    /// The key the API answers this with: what an upload's preview names as a file's problem.
    pub fn key(&self) -> &'static str {
        self.status_and_key().1
    }

    fn status_and_key(&self) -> (StatusCode, &'static str) {
        match self {
            AppErrors::Database(err) => err.status_and_key(),
            AppErrors::Authentication(err) => err.status_and_key(),
            AppErrors::Email(err) => err.status_and_key(),
            AppErrors::Settings(err) => err.status_and_key(),
            AppErrors::Translation(err) => err.status_and_key(),
            AppErrors::Library(err) => err.status_and_key(),
            AppErrors::Directory(err) => err.status_and_key(),
            AppErrors::Scan(err) => err.status_and_key(),
            AppErrors::Module(err) => err.status_and_key(),
            AppErrors::InvalidRequest => (StatusCode::BAD_REQUEST, "invalid_request"),
        }
    }

    /// How long the client should wait before it tries again, sent as `Retry-After`.
    fn retry_after(&self) -> Option<Duration> {
        match self {
            AppErrors::Authentication(AuthenticationError::TooManyAttempts { retry_after })
            | AppErrors::Email(EmailErrors::TestMailTooSoon { retry_after }) => Some(*retry_after),
            AppErrors::Module(err) => err.retry_after(),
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

/// Every error a client can get besides a 500, with its status and key.
#[cfg(any(test, feature = "test-support"))]
pub fn client_error_cases() -> Vec<(AppErrors, StatusCode, &'static str)> {
    use crate::providers::{contact::ContactError, keys::KeyError, ProviderError};
    use AuthenticationError as Auth;
    vec![
        (
            ProviderError::RateLimited {
                retry_after: Duration::from_secs(30),
            }
            .into(),
            StatusCode::SERVICE_UNAVAILABLE,
            "provider_rate_limited",
        ),
        (
            ProviderError::Unavailable.into(),
            StatusCode::BAD_GATEWAY,
            "provider_unavailable",
        ),
        (
            ProviderError::KeyRefused.into(),
            StatusCode::BAD_GATEWAY,
            "provider_key_refused",
        ),
        (
            ContactError::Invalid.into(),
            StatusCode::BAD_REQUEST,
            "invalid_metadata_contact",
        ),
        (
            KeyError::NoKeyedProvider.into(),
            StatusCode::NOT_FOUND,
            "not_found",
        ),
        (
            KeyError::Invalid.into(),
            StatusCode::BAD_REQUEST,
            "invalid_provider_key",
        ),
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
            LibraryError::InvalidName.into(),
            StatusCode::BAD_REQUEST,
            "invalid_name",
        ),
        (
            LibraryError::InvalidDescription.into(),
            StatusCode::BAD_REQUEST,
            "invalid_description",
        ),
        (
            LibraryError::ModuleOff.into(),
            StatusCode::CONFLICT,
            "module_off",
        ),
        (
            LibraryError::HasDirectories.into(),
            StatusCode::CONFLICT,
            "library_has_directories",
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
            UploadError::NotSupported.into(),
            StatusCode::CONFLICT,
            "uploads_not_supported",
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
            AppErrors::InvalidRequest,
            StatusCode::BAD_REQUEST,
            "invalid_request",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{assert_error_answers, assert_internal_answers, json_answer};
    use serde_json::json;

    #[tokio::test]
    async fn client_errors_answer_with_their_own_status_and_key() {
        assert_error_answers(client_error_cases()).await;
    }

    #[tokio::test]
    async fn internal_failures_answer_500_without_their_detail() {
        use AuthenticationError as Auth;
        assert_internal_answers(vec![
            Auth::DatabaseSearchFailure.into(),
            Auth::FailedDataStoring.into(),
            Auth::RngCreatorFailed.into(),
            Auth::ErrorHashingData.into(),
            Auth::TokenLifetimeCalculationFailed.into(),
            Auth::StringToPasswordHashConversionFailed.into(),
            Auth::TotpFailure.into(),
            Auth::NoClientAddress.into(),
            crate::providers::keys::KeyError::NotSealed.into(),
            EmailErrors::SMTPConnectionFailed.into(),
            EmailErrors::ClientBuilderFailed.into(),
            EmailErrors::SendingFailure.into(),
            DatabaseError::DatabaseInitializationFailure.into(),
            DatabaseError::FailedToConnectToDatabase.into(),
            DatabaseError::ConnectionPoolFailure.into(),
            DatabaseError::PoolConnectionRetrievalFailure.into(),
            DatabaseError::InsertionFailure.into(),
            DatabaseError::UpdatingFailure.into(),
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
            ScanError::GivenUp.into(),
            TranslationError::MissingText {
                key: "email.verify_email.body".to_string(),
            }
            .into(),
            TranslationError::ShippedUnreadable.into(),
        ])
        .await;
    }

    #[test]
    fn a_429_says_when_to_try_again_in_whole_seconds_rounded_up() {
        for (retry_after, expected) in [
            (Duration::from_secs(90), "90"),
            (Duration::from_millis(1500), "2"),
            (Duration::from_millis(1), "1"),
        ] {
            let errors: [AppErrors; 2] = [
                AuthenticationError::TooManyAttempts { retry_after }.into(),
                EmailErrors::TestMailTooSoon { retry_after }.into(),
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

    /// A module's errors as the core meets them: through `ModuleError` alone.
    #[derive(Debug, Error)]
    enum StubError {
        #[error("the stub refused")]
        Refused,
        #[error("the stub's disk failed")]
        Broken,
        #[error("the stub is busy")]
        Busy { retry_after: Duration },
    }

    impl ModuleError for StubError {
        fn status_and_key(&self) -> (StatusCode, &'static str) {
            match self {
                StubError::Refused => (StatusCode::CONFLICT, "stub_refused"),
                StubError::Broken => INTERNAL,
                StubError::Busy { .. } => (StatusCode::TOO_MANY_REQUESTS, "stub_busy"),
            }
        }

        fn retry_after(&self) -> Option<Duration> {
            match self {
                StubError::Busy { retry_after } => Some(*retry_after),
                _ => None,
            }
        }
    }

    #[derive(Debug, Error)]
    #[error("another module's error")]
    struct OtherStubError;

    impl ModuleError for OtherStubError {
        fn status_and_key(&self) -> (StatusCode, &'static str) {
            (StatusCode::CONFLICT, "other_stub")
        }
    }

    #[tokio::test]
    async fn a_modules_error_answers_as_its_own_match_says() {
        assert_error_answers(vec![
            (
                StubError::Refused.into(),
                StatusCode::CONFLICT,
                "stub_refused",
            ),
            (OtherStubError.into(), StatusCode::CONFLICT, "other_stub"),
        ])
        .await;
        assert_internal_answers(vec![StubError::Broken.into()]).await;

        let busy: AppErrors = StubError::Busy {
            retry_after: Duration::from_millis(1500),
        }
        .into();
        let response = busy.into_response();
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(response.headers()[RETRY_AFTER], "2");
        let refused: AppErrors = StubError::Refused.into();
        assert!(
            !refused.into_response().headers().contains_key(RETRY_AFTER),
            "a module's error names no wait unless it says one"
        );
    }

    #[test]
    fn a_modules_error_is_found_by_its_own_type_alone() {
        let refused: AppErrors = StubError::Refused.into();
        assert!(matches!(
            refused.module::<StubError>(),
            Some(StubError::Refused)
        ));
        assert!(refused.module::<OtherStubError>().is_none());
        assert_eq!(
            refused.to_string(),
            "the stub refused",
            "logs show its own text"
        );

        let core: AppErrors = DatabaseError::EntryNotFound.into();
        assert!(core.module::<StubError>().is_none());
    }

    #[tokio::test]
    async fn a_database_error_answers_in_the_same_shape_on_its_own() {
        let (status, body) = json_answer(DatabaseError::EntryNotFound.into_response()).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body, json!({ "error": "not_found" }));

        let (status, body) = json_answer(DatabaseError::QueryFailure.into_response()).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body, json!({ "error": "internal_error" }));
    }

    #[tokio::test]
    async fn the_generic_internal_answer_is_json_too() {
        let (status, body) = json_answer(internal_error_response()).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(body, json!({ "error": "internal_error" }));
    }
}
