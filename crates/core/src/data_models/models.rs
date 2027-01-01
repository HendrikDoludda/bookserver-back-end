use serde::{Deserialize, Serialize};
use std::time::SystemTime;

// === Row id + metadata wrapper ===============================================
// Metadata structs don't store their own row id, but list endpoints need it so
// the client can drill down (e.g. fetch a library's series). This pairs the id
// with the metadata and flattens both into a single JSON object.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WithId<T: Serialize> {
    pub id: i64,
    #[serde(flatten)]
    pub data: T,
}

// === Library type ============================================================
/// What a library holds; stored as text in `library.library_type`, and sent as `"books"`,
/// `"audiobooks"`, `"comics"`, `"manga"`, `"magazines"`, `"documents"`, `"others"`, `"music"`,
/// `"photos"`, `"reports"`, `"movies"` or `"shows"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LibraryType {
    Books,
    Audiobooks,
    Comics,
    Manga,
    Magazines,
    Documents,
    Others,
    Music,
    Photos,
    Reports,
    Movies,
    Shows,
}

impl LibraryType {
    pub const ALL: [LibraryType; 12] = [
        LibraryType::Books,
        LibraryType::Audiobooks,
        LibraryType::Comics,
        LibraryType::Manga,
        LibraryType::Magazines,
        LibraryType::Documents,
        LibraryType::Others,
        LibraryType::Music,
        LibraryType::Photos,
        LibraryType::Reports,
        LibraryType::Movies,
        LibraryType::Shows,
    ];

    /// Whether a library of this type has one folder, given as it is made: a report made in the app
    /// is a file, and lies in that one.
    pub fn has_one_folder(&self) -> bool {
        matches!(self, LibraryType::Reports)
    }

    #[allow(
        clippy::should_implement_trait,
        reason = "infallible: unknown values map to `Others`, so `FromStr` doesn't fit"
    )]
    pub fn from_str(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            "books" => LibraryType::Books,
            "audiobooks" => LibraryType::Audiobooks,
            "comics" => LibraryType::Comics,
            "manga" => LibraryType::Manga,
            "magazines" => LibraryType::Magazines,
            "documents" => LibraryType::Documents,
            "music" => LibraryType::Music,
            "photos" => LibraryType::Photos,
            "reports" => LibraryType::Reports,
            "movies" => LibraryType::Movies,
            "shows" => LibraryType::Shows,
            _ => LibraryType::Others,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            LibraryType::Books => "books",
            LibraryType::Audiobooks => "audiobooks",
            LibraryType::Comics => "comics",
            LibraryType::Manga => "manga",
            LibraryType::Magazines => "magazines",
            LibraryType::Documents => "documents",
            LibraryType::Others => "others",
            LibraryType::Music => "music",
            LibraryType::Photos => "photos",
            LibraryType::Reports => "reports",
            LibraryType::Movies => "movies",
            LibraryType::Shows => "shows",
        }
    }
}

// === Library model ===========================================================
/// The core's fields of a library; a module keeps its own on the same row (books':
/// `BookLibraryMetadata`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryMetadata {
    pub name: String,
    pub library_type: LibraryType,
    pub description: Option<String>,
    /// Nothing of it is looked up online.
    pub is_sensitive: bool,
}

pub enum LibraryDatabaseColumns {
    Name,
    LibraryType,
    Description,
    IsSensitive,
}

impl AsRef<str> for LibraryDatabaseColumns {
    fn as_ref(&self) -> &str {
        match self {
            LibraryDatabaseColumns::Name => "library_name",
            LibraryDatabaseColumns::LibraryType => "library_type",
            LibraryDatabaseColumns::Description => "description",
            LibraryDatabaseColumns::IsSensitive => "is_sensitive",
        }
    }
}

// === User metadata model =====================================================
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserMetadata {
    pub user_id: i64,
    pub username: String,
    pub password_hash: String,
    pub email: String,
    pub email_verified: bool,
    pub role: Role,
    pub created_at: SystemTime,
    pub last_login: Option<SystemTime>,
    /// When an admin disabled the account; `None` while it works.
    pub disabled_at: Option<SystemTime>,
}

/// What a user may do; stored as text in `users.role`, and sent as `"admin"` / `"member"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Admin,
    Member,
}

impl Role {
    pub fn as_str(&self) -> &'static str {
        match self {
            Role::Admin => "admin",
            Role::Member => "member",
        }
    }
}

pub enum UserDatabaseColumns {
    UserId,
    Username,
    PasswordHash,
    Email,
    EmailVerified,
    Role,
    CreatedAt,
    LastLogin,
    DisabledAt,
}
impl AsRef<str> for UserDatabaseColumns {
    fn as_ref(&self) -> &str {
        match self {
            UserDatabaseColumns::UserId => "id",
            UserDatabaseColumns::Username => "username",
            UserDatabaseColumns::PasswordHash => "password_hash",
            UserDatabaseColumns::Email => "email",
            UserDatabaseColumns::EmailVerified => "email_verified",
            UserDatabaseColumns::Role => "role",
            UserDatabaseColumns::CreatedAt => "created_at",
            UserDatabaseColumns::LastLogin => "last_login",
            UserDatabaseColumns::DisabledAt => "disabled_at",
        }
    }
}

// === Scanned directory model =================================================
/// A folder the scanner reads.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Directory {
    /// Canonical: absolute, with every symlink resolved.
    pub path: String,
    /// The library its series join; `None` when it was added without one, or that library was
    /// deleted.
    pub library_id: Option<i64>,
    /// Whether the scans read it and its changes are watched. One that isn't holds media files for
    /// another server, which uploads put there; fixed when it is added.
    pub scanned: bool,
    pub created_at: SystemTime,
}

pub enum DirectoryDatabaseColumns {
    Path,
    LibraryId,
    Scanned,
    CreatedAt,
}

impl AsRef<str> for DirectoryDatabaseColumns {
    fn as_ref(&self) -> &str {
        match self {
            DirectoryDatabaseColumns::Path => "path",
            DirectoryDatabaseColumns::LibraryId => "library_id",
            DirectoryDatabaseColumns::Scanned => "scanned",
            DirectoryDatabaseColumns::CreatedAt => "created_at",
        }
    }
}

// === Invite model ============================================================
/// An admin's invite: one sign-up within its seven days. Only the code's hash is kept, so the
/// answer that shows the code is the only place it ever appears.
#[derive(Debug, Clone, PartialEq)]
pub struct Invite {
    pub code_hash: String,
    pub created_by: i64,
    pub created_at: SystemTime,
    pub expires_at: SystemTime,
    /// The account that signed up with it.
    pub used_by: Option<i64>,
}

// === Sessions ================================================================
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Sessions {
    pub session_id: i64,
    pub user_id: i64,
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
    pub refresh_token: String, // hashed; TODO: rename to `refresh_token_hashed`
    pub session_token: String, // hashed; TODO: rename to `session_token_hashed`
    pub refresh_token_expiration_date: SystemTime,
    pub session_token_expiration_date: SystemTime,
    pub created_at: SystemTime,
    pub last_used_at: SystemTime,
}

/// A login whose password was right but whose TOTP code is still pending. No `Debug`:
/// it carries a token hash.
#[derive(Clone)]
pub struct LoginChallenge {
    pub challenge_id: i64,
    pub user_id: i64,
    pub token_hashed: String,
    pub expires_at: SystemTime,
    pub device_id: String,
    pub device_name: String,
    pub platform: String,
}

pub enum SessionsDatabaseColumns {
    SessionId,
    UserId,
    DeviceId,
    DeviceName,
    Platform,
    RefreshToken,
    SessionToken,
    RefreshTokenExpirationDate,
    SessionTokenExpirationDate,
    CreatedAt,
    LastUsedAt,
}

impl AsRef<str> for SessionsDatabaseColumns {
    fn as_ref(&self) -> &str {
        match self {
            SessionsDatabaseColumns::SessionId => "session_id",
            SessionsDatabaseColumns::UserId => "user_id",
            SessionsDatabaseColumns::DeviceId => "device_id",
            SessionsDatabaseColumns::DeviceName => "device_name",
            SessionsDatabaseColumns::Platform => "platform",
            SessionsDatabaseColumns::RefreshToken => "refresh_token_hashed",
            SessionsDatabaseColumns::SessionToken => "session_token_hashed",
            SessionsDatabaseColumns::RefreshTokenExpirationDate => "refresh_token_valid_until",
            SessionsDatabaseColumns::SessionTokenExpirationDate => "session_token_valid_until",
            SessionsDatabaseColumns::CreatedAt => "created_at",
            SessionsDatabaseColumns::LastUsedAt => "last_used_at",
        }
    }
}

// === Recovery codes ==========================================================
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecoveryCodes {
    pub recovery_id: i64,
    pub user_id: i64,
    pub code_hashed: String,
    pub used: bool,
}

pub enum RecoveryCodesColumns {
    RecoveryId,
    UserId,
    CodeHashed,
    Used,
}

impl AsRef<str> for RecoveryCodesColumns {
    fn as_ref(&self) -> &str {
        match self {
            RecoveryCodesColumns::RecoveryId => "recovery_id",
            RecoveryCodesColumns::UserId => "user_id",
            RecoveryCodesColumns::CodeHashed => "code_hash",
            RecoveryCodesColumns::Used => "used",
        }
    }
}

// === TOTP ====================================================================
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct TOTP {
    pub user_id: i64,
    /// Encrypted by `TotpCipher`: base64 of nonce, ciphertext and tag.
    pub authentication_secret: String,
    /// `false` while the setup waits for its first code.
    pub confirmed: bool,
    /// The time step of the last accepted code; only a newer step is accepted.
    pub last_used_step: Option<i64>,
    /// Wrong-code lock: tries in the current round, counted before each check.
    pub failed_attempts: i64,
    /// Wrong-code lock: locks since the last correct code.
    pub lockouts: i64,
    pub last_failed_at: Option<SystemTime>,
    pub created_at: SystemTime,
}

pub enum TOTPDatabaseColumns {
    UserId,
    AuthenticationSecret,
    Confirmed,
    LastUsedStep,
    FailedAttempts,
    Lockouts,
    LastFailedAt,
    CreatedAt,
}

impl AsRef<str> for TOTPDatabaseColumns {
    fn as_ref(&self) -> &str {
        match self {
            TOTPDatabaseColumns::UserId => "user_id",
            TOTPDatabaseColumns::AuthenticationSecret => "authentication_secret",
            TOTPDatabaseColumns::Confirmed => "confirmed",
            TOTPDatabaseColumns::LastUsedStep => "last_used_step",
            TOTPDatabaseColumns::FailedAttempts => "failed_attempts",
            TOTPDatabaseColumns::Lockouts => "lockouts",
            TOTPDatabaseColumns::LastFailedAt => "last_failed_at",
            TOTPDatabaseColumns::CreatedAt => "created_at",
        }
    }
}

// === User settings ===========================================================
/// One row of `user_settings`. `None` is a setting the user hasn't chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserSettings {
    pub user_id: i64,
    /// The code of one of the languages in `locales`, such as `de`.
    pub locale: Option<String>,
}

pub enum UserSettingsDatabaseColumns {
    UserId,
    Locale,
}

impl AsRef<str> for UserSettingsDatabaseColumns {
    fn as_ref(&self) -> &str {
        match self {
            UserSettingsDatabaseColumns::UserId => "user_id",
            UserSettingsDatabaseColumns::Locale => "locale",
        }
    }
}

// === Translations ============================================================
/// Who renders a translation: the apps (`frontend/` files) or the server itself (`backend/`
/// files, such as the mail texts); stored as text in `translation_keys.audience`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    Frontend,
    Backend,
}

impl Audience {
    pub fn as_str(&self) -> &'static str {
        match self {
            Audience::Frontend => "frontend",
            Audience::Backend => "backend",
        }
    }
}

// === Email configuration =====================================================
/// How the SMTP connection is encrypted (`SMTP_TLS`); in JSON by its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "&'static str")]
pub enum SmtpTls {
    StartTls,
    Implicit,
    Off,
}

impl SmtpTls {
    /// Its name in `SMTP_TLS` and in the `email_settings` table.
    pub fn as_str(self) -> &'static str {
        match self {
            SmtpTls::StartTls => "starttls",
            SmtpTls::Implicit => "implicit",
            SmtpTls::Off => "none",
        }
    }

    /// The mode `name` names; `None` for any other.
    pub fn from_name(name: &str) -> Option<Self> {
        [SmtpTls::StartTls, SmtpTls::Implicit, SmtpTls::Off]
            .into_iter()
            .find(|tls| tls.as_str() == name)
    }
}

impl TryFrom<String> for SmtpTls {
    type Error = String;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        SmtpTls::from_name(&name).ok_or_else(|| format!("no TLS mode is called {name:?}"))
    }
}

impl From<SmtpTls> for &'static str {
    fn from(tls: SmtpTls) -> Self {
        tls.as_str()
    }
}

/// Where the mail settings in effect come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MailSource {
    /// Set by an admin in the app.
    App,
    /// The start-up `SMTP_*` settings.
    Server,
}

/// `GET /api/v1/email/settings`: the mail settings in effect and where they come from, every
/// field `null` while mail is off; never the password, only whether one is set.
#[derive(Debug, Serialize)]
pub struct EmailSettingsView {
    pub source: Option<MailSource>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub tls: Option<SmtpTls>,
    pub username: Option<String>,
    pub password_set: bool,
    pub from_address: Option<String>,
    pub from_name: Option<String>,
    /// Whether settings set in the app are kept but their password doesn't open, so the start-up
    /// ones are in effect until an admin sets them again.
    pub app_unreadable: bool,
}

/// `PUT /api/v1/email/settings`: the mail settings an admin sets in the app. A `username` left out
/// or blank means no login; a `password` left out keeps the one set in the app before. No `Debug`:
/// it carries the SMTP password.
#[derive(Deserialize)]
pub struct EmailSettingsChange {
    pub host: String,
    /// Wider than a port, so 0 or 70000 is refused as a port rather than as an unreadable body.
    pub port: i64,
    pub tls: SmtpTls,
    pub username: Option<String>,
    pub password: Option<String>,
    pub from_address: String,
    pub from_name: String,
}

/// No `Debug`: it carries the SMTP password.
#[derive(Clone)]
pub struct EmailConfig {
    pub host: String,
    pub port: u16,
    pub tls: SmtpTls,
    /// Username and password; `None` for a server that takes mail without a login.
    pub credentials: Option<(String, String)>,
    pub from: String,
    pub from_name: String,
}

// === Query building ==========================================================

/// How multiple column conditions are joined in a `WHERE` clause.
pub enum QuerySeparator {
    And,
    Or,
}

impl QuerySeparator {
    pub fn as_str(&self) -> &'static str {
        match self {
            QuerySeparator::And => " AND ",
            QuerySeparator::Or => " OR ",
        }
    }
}

/// How a column is compared with its bound value in a `WHERE` condition.
pub enum Comparison {
    Equal,
    AtMost,
}

impl Comparison {
    pub fn as_str(&self) -> &'static str {
        match self {
            Comparison::Equal => "=",
            Comparison::AtMost => "<=",
        }
    }
}

// === Emailed codes ===========================================================
/// What an emailed code is for; stored as text in `email_codes.purpose`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodePurpose {
    ResetPassword,
    VerifyEmail,
    ChangeEmail,
}

impl CodePurpose {
    pub fn as_str(&self) -> &'static str {
        match self {
            CodePurpose::ResetPassword => "reset_password",
            CodePurpose::VerifyEmail => "verify_email",
            CodePurpose::ChangeEmail => "change_email",
        }
    }
}

/// One row of `email_codes`. No `Debug`: it carries a code hash.
#[derive(Clone)]
pub struct EmailCode {
    pub user_id: i64,
    pub purpose: CodePurpose,
    /// Argon2 hash of the code; the code itself only ever exists in the email.
    pub code_hash: String,
    /// The address an email change waits to confirm; `None` for the other purposes.
    pub new_email: Option<String>,
    pub expires_at: SystemTime,
    /// Tries on the current code, counted before each check.
    pub attempts: i64,
    pub last_sent_at: SystemTime,
    /// Mails sent since `window_started_at`, for the daily cap.
    pub sent_in_window: i64,
    pub window_started_at: SystemTime,
    /// Whether the code went out by mail, which proves the address it went to; an admin's reset
    /// code is handed over instead.
    pub mailed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_type_travels_in_json_under_the_name_the_database_stores() {
        for library_type in LibraryType::ALL {
            let sent = serde_json::to_value(library_type).unwrap();
            assert_eq!(sent, serde_json::json!(library_type.as_str()));
            let read: LibraryType = serde_json::from_value(sent).unwrap();
            assert_eq!(read, library_type);
            assert_eq!(LibraryType::from_str(library_type.as_str()), library_type);
        }
    }

    #[test]
    fn a_stored_library_type_is_read_whatever_its_case_and_an_unknown_one_as_others() {
        for library_type in LibraryType::ALL {
            let shouted = library_type.as_str().to_uppercase();
            assert_eq!(LibraryType::from_str(&shouted), library_type);
        }
        assert_eq!(LibraryType::from_str("novels"), LibraryType::Others);
    }

    #[test]
    fn a_library_type_by_its_rust_name_or_an_unknown_one_is_refused_in_json() {
        for name in ["Books", "novels", ""] {
            assert!(
                serde_json::from_value::<LibraryType>(serde_json::json!(name)).is_err(),
                "{name:?}"
            );
        }
    }
}
