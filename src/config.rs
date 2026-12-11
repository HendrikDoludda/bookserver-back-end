use std::{
    env, fs,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
};

use chrono::prelude::*;
use serde::{Deserialize, Serialize};

use crate::error_types::ApplicationSetUpErrors;
use crate::models::{EmailConfig, SmtpTls};
use crate::routes::auth::check_email;
use base64::{engine::general_purpose::STANDARD, Engine};
use directories::ProjectDirs;
use rand::rngs::SysRng;
use rand::TryRng;

/// Server secrets persisted in `secrets.toml` in the data folder.
#[derive(Serialize, Deserialize)]
pub struct Secrets {
    token_signing_key: String,
    previous_token_signing_key: Option<String>,
    previous_token_signing_key_expiration_date: Option<DateTime<Utc>>,
}

impl Secrets {
    /// The signing key as bytes; anything but 32 base64-encoded bytes is refused.
    pub fn signing_key(&self) -> Result<[u8; 32], ApplicationSetUpErrors> {
        STANDARD
            .decode(&self.token_signing_key)
            .ok()
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
            .ok_or(ApplicationSetUpErrors::InvalidSigningKey)
    }
}

/// The app's identifier, which names the default data folder.
// Changing it moves that folder: an existing install would start empty, with a new signing key
// that can't read its stored TOTP secrets.
fn project_dirs() -> Option<ProjectDirs> {
    ProjectDirs::from("com", "hendrikdoludda", "bookserver")
}

/// The folder everything the server writes lies in — the database, the covers and
/// `secrets.toml`: `DATA_DIR`, else the OS's local data folder for the app. It is made if
/// missing, and answered as an absolute path.
pub fn data_folder() -> Result<PathBuf, ApplicationSetUpErrors> {
    data_folder_from(
        |name| env::var(name).ok(),
        || project_dirs().map(|dirs| dirs.data_local_dir().to_path_buf()),
    )
}

/// Reads through `lookup` for the same reason `email_config_from` does: tests pass their own,
/// and their own default folder.
fn data_folder_from(
    lookup: impl Fn(&'static str) -> Option<String>,
    default: impl FnOnce() -> Option<PathBuf>,
) -> Result<PathBuf, ApplicationSetUpErrors> {
    let (folder, failure) = match lookup("DATA_DIR").filter(|value| !value.trim().is_empty()) {
        Some(value) => (
            PathBuf::from(value),
            ApplicationSetUpErrors::InvalidSetting("DATA_DIR"),
        ),
        None => (
            default().ok_or(ApplicationSetUpErrors::NoDataFolder)?,
            ApplicationSetUpErrors::DirectoryCreationFailure,
        ),
    };
    fs::create_dir_all(&folder).map_err(|_| failure)?;
    // Not `canonicalize`: on Windows it answers `\\?\C:\…` paths, and the folders inside are
    // canonicalised where they are compared (`Database::open`, `Covers::in_folder`).
    std::path::absolute(&folder).map_err(|_| ApplicationSetUpErrors::DirectoryCreationFailure)
}

/// Loads `secrets.toml` from `folder`, generating it with a fresh 256-bit key on first run.
/// The file is written to a temp path and then renamed, so a crash mid-write can't leave a
/// half-written secrets file behind.
pub fn load_or_create_secrets(folder: &Path) -> Result<Arc<Secrets>, ApplicationSetUpErrors> {
    fs::create_dir_all(folder).map_err(|_| ApplicationSetUpErrors::DirectoryCreationFailure)?;

    let secrets_path = folder.join("secrets.toml");
    let secrets_tmp_path = folder.join("secrets.toml.tmp");

    if !secrets_path.exists() {
        let contents = create_new_set_up_secrets()?;
        let contents_string = toml::to_string_pretty(&contents)
            .map_err(|_| ApplicationSetUpErrors::SecretConversionFailure)?;
        write_owner_only(&secrets_tmp_path, &contents_string)?;
        fs::rename(&secrets_tmp_path, &secrets_path)
            .map_err(|_| ApplicationSetUpErrors::RenamingFileFailure)?;
    }
    restrict_to_owner(&secrets_path)?;
    let read_content = fs::read_to_string(&secrets_path)
        .map_err(|_| ApplicationSetUpErrors::DocumentReadingFailure)?;
    let secret: Secrets = toml::from_str(&read_content)
        .map_err(|_| ApplicationSetUpErrors::SecretDeserializingError)?;
    Ok(Arc::new(secret))
}

/// Writes a new file that only its owner can read from the moment it exists — a `chmod` after
/// writing would leave it readable in between.
#[cfg(unix)]
fn write_owner_only(path: &Path, contents: &str) -> Result<(), ApplicationSetUpErrors> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};

    // A temp file left by a crash would make `create_new` fail at every start.
    let _ = fs::remove_file(path);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|_| ApplicationSetUpErrors::DocumentWritingFailure)?;
    file.write_all(contents.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|_| ApplicationSetUpErrors::DocumentWritingFailure)
}

// On Windows the default data folder lies in the user's own profile, which other users can't read.
#[cfg(not(unix))]
fn write_owner_only(path: &Path, contents: &str) -> Result<(), ApplicationSetUpErrors> {
    fs::write(path, contents).map_err(|_| ApplicationSetUpErrors::DocumentWritingFailure)
}

/// Narrows a `secrets.toml` that other users can read, such as one written before files were
/// created owner-only.
#[cfg(unix)]
fn restrict_to_owner(path: &Path) -> Result<(), ApplicationSetUpErrors> {
    use std::os::unix::fs::PermissionsExt;

    let mode = fs::metadata(path)
        .map_err(|_| ApplicationSetUpErrors::DocumentReadingFailure)?
        .permissions()
        .mode();
    if mode & 0o077 != 0 {
        tracing::warn!("secrets.toml was readable by other users; restricting it to its owner");
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|_| ApplicationSetUpErrors::SecretsPermissionFailure)?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn restrict_to_owner(_path: &Path) -> Result<(), ApplicationSetUpErrors> {
    Ok(())
}

fn create_new_set_up_secrets() -> Result<Secrets, ApplicationSetUpErrors> {
    let mut key_bytes = [0u8; 32];
    SysRng
        .try_fill_bytes(&mut key_bytes)
        .map_err(|_| ApplicationSetUpErrors::SysRngFailure)?;
    let signing_key = STANDARD.encode(key_bytes);
    let secret = Secrets {
        token_signing_key: signing_key,
        previous_token_signing_key: None,
        previous_token_signing_key_expiration_date: None,
    };
    Ok(secret)
}

/// Where the server listens: `BIND_ADDRESS` (default `127.0.0.1`, this computer only) and `PORT`
/// (default 8080). A value that isn't an IP address or a port is an error naming its setting.
pub fn get_listen_address() -> Result<SocketAddr, ApplicationSetUpErrors> {
    listen_address_from(|name| env::var(name).ok())
}

/// Reads through `lookup` for the same reason `email_config_from` does: tests pass their own.
fn listen_address_from(
    lookup: impl Fn(&'static str) -> Option<String>,
) -> Result<SocketAddr, ApplicationSetUpErrors> {
    let setting = |name: &'static str| lookup(name).filter(|value| !value.trim().is_empty());

    let address = match setting("BIND_ADDRESS") {
        // The server speaks plain HTTP: other devices reach it through `tailscale serve`, which
        // forwards to this address, so by default nothing on the network gets a plain connection.
        None => IpAddr::V4(Ipv4Addr::LOCALHOST),
        Some(value) => value
            .parse()
            .map_err(|_| ApplicationSetUpErrors::InvalidSetting("BIND_ADDRESS"))?,
    };
    let port = match setting("PORT") {
        None => 8080,
        // Port 0 asks the system for any free port, which no client could know.
        Some(value) => value
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0)
            .ok_or(ApplicationSetUpErrors::InvalidSetting("PORT"))?,
    };
    Ok(SocketAddr::new(address, port))
}

/// The certificate the server answers HTTPS with, and its private key, as PEM files.
#[derive(Debug, Clone, PartialEq)]
pub struct TlsFiles {
    pub certificate: PathBuf,
    pub key: PathBuf,
}

/// `TLS_CERT_FILE` and `TLS_KEY_FILE`. `Ok(None)` when neither is set, so the server speaks plain
/// HTTP; only one of them set is an error. Whether the files hold a usable certificate is checked
/// when they are loaded (`Certificate::load`).
pub fn get_tls_files() -> Result<Option<TlsFiles>, ApplicationSetUpErrors> {
    tls_files_from(|name| env::var(name).ok())
}

/// Reads through `lookup` for the same reason `email_config_from` does: tests pass their own.
fn tls_files_from(
    lookup: impl Fn(&'static str) -> Option<String>,
) -> Result<Option<TlsFiles>, ApplicationSetUpErrors> {
    let setting = |name: &'static str| {
        lookup(name)
            .filter(|value| !value.trim().is_empty())
            .map(PathBuf::from)
    };
    match (setting("TLS_CERT_FILE"), setting("TLS_KEY_FILE")) {
        (Some(certificate), Some(key)) => Ok(Some(TlsFiles { certificate, key })),
        (None, None) => Ok(None),
        _ => Err(ApplicationSetUpErrors::IncompleteTlsSettings),
    }
}

/// Reads the `SMTP_*` settings. `Ok(None)` means email is off because `SMTP_HOST` isn't
/// set; a half-filled configuration is an error, so a typo can't silently switch email off.
pub fn get_email_config() -> Result<Option<EmailConfig>, ApplicationSetUpErrors> {
    email_config_from(|name| env::var(name).ok())
}

/// The lookup is a parameter so tests can pass their own settings: changing the process
/// environment would leak between tests, which run on parallel threads.
fn email_config_from(
    lookup: impl Fn(&'static str) -> Option<String>,
) -> Result<Option<EmailConfig>, ApplicationSetUpErrors> {
    let setting = |name: &'static str| lookup(name).filter(|value| !value.trim().is_empty());
    let required =
        |name: &'static str| setting(name).ok_or(ApplicationSetUpErrors::MissingSetting(name));

    let Some(host) = setting("SMTP_HOST") else {
        return Ok(None);
    };
    let port = required("SMTP_PORT")?
        .parse()
        .map_err(|_| ApplicationSetUpErrors::InvalidSetting("SMTP_PORT"))?;
    let tls = match setting("SMTP_TLS") {
        None => SmtpTls::StartTls,
        Some(name) => {
            SmtpTls::from_name(&name).ok_or(ApplicationSetUpErrors::InvalidSetting("SMTP_TLS"))?
        }
    };
    let credentials = match (setting("SMTP_USERNAME"), setting("SMTP_PASSWORD")) {
        (Some(username), Some(password)) => Some((username, password)),
        (None, None) => None,
        _ => return Err(ApplicationSetUpErrors::IncompleteSmtpLogin),
    };
    if tls == SmtpTls::Off && credentials.is_some() {
        return Err(ApplicationSetUpErrors::PlaintextSmtpLogin);
    }
    let from = required("SMTP_FROM")?;
    // mail-send writes the address unescaped into `MAIL FROM:<…>`, as it does a recipient's.
    check_email(&from).map_err(|_| ApplicationSetUpErrors::InvalidSetting("SMTP_FROM"))?;

    Ok(Some(EmailConfig {
        host,
        port,
        tls,
        credentials,
        from,
        from_name: required("SMTP_FROM_NAME")?,
    }))
}

/// Far longer than an email address or a phone number gets; the value travels in a header.
const MAX_CONTACT_CHARS: usize = 200;

/// The settings a contact is read from, the first one set first: `OPENLIBRARY_CONTACT` came before
/// a second provider asked for one, and still works where it was set.
const CONTACT_SETTINGS: [&str; 2] = ["METADATA_CONTACT", "OPENLIBRARY_CONTACT"];

/// `METADATA_CONTACT`, else `OPENLIBRARY_CONTACT`: the email address, phone number or web address
/// the requests of the providers that ask for one name in their User-Agent; `None` when both are
/// unset or blank. Over 200 characters, or a character outside printable ASCII, is an error naming
/// the setting it was read from.
pub fn get_metadata_contact() -> Result<Option<String>, ApplicationSetUpErrors> {
    metadata_contact_from(|name| env::var(name).ok())
}

/// Reads through `lookup` for the same reason `email_config_from` does: tests pass their own.
fn metadata_contact_from(
    lookup: impl Fn(&'static str) -> Option<String>,
) -> Result<Option<String>, ApplicationSetUpErrors> {
    let set = |name| {
        lookup(name)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    let Some((name, contact)) = CONTACT_SETTINGS
        .into_iter()
        .find_map(|name| Some((name, set(name)?)))
    else {
        return Ok(None);
    };
    if name == CONTACT_SETTINGS[0] && set(CONTACT_SETTINGS[1]).is_some() {
        tracing::warn!("OPENLIBRARY_CONTACT is left unread: METADATA_CONTACT is set");
    }
    checked_contact(&contact)
        .map(Some)
        .ok_or(ApplicationSetUpErrors::InvalidSetting(name))
}

/// `given`, trimmed, when it can be a contact in a User-Agent: 1 to `MAX_CONTACT_CHARS` printable
/// ASCII characters; `None` when it can't.
pub fn checked_contact(given: &str) -> Option<String> {
    let contact = given.trim();
    // A line break, or any other control character, would end the header and start another.
    let printable = contact
        .chars()
        .all(|character| (' '..='~').contains(&character));
    (printable && (1..=MAX_CONTACT_CHARS).contains(&contact.chars().count()))
        .then(|| contact.to_string())
}

/// The folders a file shipped beside the server is looked for in, in order: the one the binary
/// lies in, then the working directory.
pub fn shipped_folders() -> Vec<PathBuf> {
    shipped_folders_of(
        env::current_exe().ok().as_deref(),
        env::current_dir().ok().as_deref(),
    )
}

/// Each folder once, so a binary started in its own folder is looked beside only once.
fn shipped_folders_of(exe: Option<&Path>, working: Option<&Path>) -> Vec<PathBuf> {
    let mut folders = Vec::new();
    for folder in [exe.and_then(Path::parent), working].into_iter().flatten() {
        if !folders.iter().any(|known: &PathBuf| known == folder) {
            folders.push(folder.to_path_buf());
        }
    }
    folders
}

/// The folder the admin web page is served from: `ADMIN_WEB_DIR`, else the first `admin` folder
/// in `shipped_folders` that holds an `index.html`; `None` when there is none. A setting that
/// names anything but a folder holding an `index.html` is an error.
pub fn admin_page_folder() -> Result<Option<PathBuf>, ApplicationSetUpErrors> {
    admin_page_folder_from(|name| env::var(name).ok(), &shipped_folders())
}

/// Reads through `lookup` for the same reason `email_config_from` does: tests pass their own.
fn admin_page_folder_from(
    lookup: impl Fn(&'static str) -> Option<String>,
    shipped: &[PathBuf],
) -> Result<Option<PathBuf>, ApplicationSetUpErrors> {
    let holds_page = |folder: &Path| folder.join("index.html").is_file();
    let Some(value) = lookup("ADMIN_WEB_DIR").filter(|value| !value.trim().is_empty()) else {
        return Ok(shipped
            .iter()
            .map(|folder| folder.join("admin"))
            .find(|folder| holds_page(folder)));
    };
    let folder = PathBuf::from(value);
    if !holds_page(&folder) {
        return Err(ApplicationSetUpErrors::InvalidSetting("ADMIN_WEB_DIR"));
    }
    std::path::absolute(&folder)
        .map(Some)
        .map_err(|_| ApplicationSetUpErrors::InvalidSetting("ADMIN_WEB_DIR"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::collections::HashMap;

    fn parse(
        settings: &[(&'static str, &str)],
    ) -> Result<Option<EmailConfig>, ApplicationSetUpErrors> {
        let settings: HashMap<&str, String> = settings
            .iter()
            .map(|(name, value)| (*name, value.to_string()))
            .collect();
        email_config_from(|name| settings.get(name).cloned())
    }

    const MAILPIT: [(&str, &str); 5] = [
        ("SMTP_HOST", "localhost"),
        ("SMTP_PORT", "1025"),
        ("SMTP_TLS", "none"),
        ("SMTP_FROM", "server@example.com"),
        ("SMTP_FROM_NAME", "Book Server"),
    ];

    fn with(extra: &[(&'static str, &'static str)]) -> Vec<(&'static str, &'static str)> {
        let mut settings: Vec<_> = MAILPIT
            .iter()
            .filter(|(name, _)| !extra.iter().any(|(other, _)| other == name))
            .copied()
            .collect();
        settings.extend_from_slice(extra);
        settings
    }

    fn without(name: &str) -> Vec<(&'static str, &'static str)> {
        MAILPIT
            .iter()
            .filter(|(n, _)| *n != name)
            .copied()
            .collect()
    }

    #[test]
    fn no_smtp_host_means_email_is_off() {
        assert!(parse(&[]).unwrap().is_none());
        assert!(parse(&[("SMTP_HOST", "  ")]).unwrap().is_none());
    }

    #[test]
    fn a_mailpit_setup_needs_no_login() {
        let config = parse(&MAILPIT).unwrap().expect("email is on");
        assert_eq!(config.host, "localhost");
        assert_eq!(config.port, 1025);
        assert_eq!(config.tls, SmtpTls::Off);
        assert!(config.credentials.is_none());
        assert_eq!(config.from, "server@example.com");
        assert_eq!(config.from_name, "Book Server");
    }

    #[test]
    fn each_tls_mode_is_understood_and_starttls_is_the_default() {
        let login = [("SMTP_USERNAME", "user"), ("SMTP_PASSWORD", "secret")];
        for (value, expected) in [
            ("starttls", SmtpTls::StartTls),
            ("implicit", SmtpTls::Implicit),
        ] {
            let mut settings = with(&[("SMTP_TLS", value)]);
            settings.extend_from_slice(&login);
            let config = parse(&settings).unwrap().unwrap();
            assert_eq!(config.tls, expected, "{value}");
            assert_eq!(
                config.credentials,
                Some(("user".to_string(), "secret".to_string()))
            );
        }

        let config = parse(&without("SMTP_TLS")).unwrap().unwrap();
        assert_eq!(config.tls, SmtpTls::StartTls);
    }

    #[test]
    fn an_unknown_tls_mode_is_refused() {
        let result = parse(&with(&[("SMTP_TLS", "ssl")]));
        assert!(matches!(
            result,
            Err(ApplicationSetUpErrors::InvalidSetting("SMTP_TLS"))
        ));
    }

    #[test]
    fn the_sender_is_an_address_as_every_stored_one_is() {
        for from in [
            "server",
            "server @example.com",
            "<server@example.com>",
            "a@b@c",
        ] {
            let result = parse(&with(&[("SMTP_FROM", from)]));
            assert!(
                matches!(
                    result,
                    Err(ApplicationSetUpErrors::InvalidSetting("SMTP_FROM"))
                ),
                "{from:?}"
            );
        }
        let local = parse(&with(&[("SMTP_FROM", "server@localhost")]));
        assert_eq!(local.unwrap().unwrap().from, "server@localhost");
    }

    #[test]
    fn a_password_is_never_sent_unencrypted() {
        let result = parse(&with(&[
            ("SMTP_USERNAME", "user"),
            ("SMTP_PASSWORD", "secret"),
        ]));
        assert!(matches!(
            result,
            Err(ApplicationSetUpErrors::PlaintextSmtpLogin)
        ));
    }

    #[test]
    fn half_a_login_is_refused() {
        let result = parse(&with(&[
            ("SMTP_TLS", "starttls"),
            ("SMTP_USERNAME", "user"),
        ]));
        assert!(matches!(
            result,
            Err(ApplicationSetUpErrors::IncompleteSmtpLogin)
        ));
    }

    #[test]
    fn a_missing_or_broken_setting_is_named() {
        for name in ["SMTP_PORT", "SMTP_FROM", "SMTP_FROM_NAME"] {
            let result = parse(&without(name));
            assert!(
                matches!(result, Err(ApplicationSetUpErrors::MissingSetting(missing)) if missing == name),
                "{name}"
            );
        }

        let result = parse(&with(&[("SMTP_PORT", "smtp")]));
        assert!(matches!(
            result,
            Err(ApplicationSetUpErrors::InvalidSetting("SMTP_PORT"))
        ));
    }

    fn listen(settings: &[(&'static str, &str)]) -> Result<SocketAddr, ApplicationSetUpErrors> {
        let settings: HashMap<&str, String> = settings
            .iter()
            .map(|(name, value)| (*name, value.to_string()))
            .collect();
        listen_address_from(|name| settings.get(name).cloned())
    }

    #[test]
    fn without_settings_the_server_listens_on_this_computer_only_at_8080() {
        for settings in [vec![], vec![("BIND_ADDRESS", " "), ("PORT", "")]] {
            assert_eq!(listen(&settings).unwrap().to_string(), "127.0.0.1:8080");
        }
    }

    #[test]
    fn an_ipv4_or_ipv6_address_and_a_port_are_listened_on() {
        for (address, expected) in [
            ("127.0.0.1", "127.0.0.1:8443"),
            ("0.0.0.0", "0.0.0.0:8443"),
            ("100.101.102.103", "100.101.102.103:8443"),
            ("::1", "[::1]:8443"),
            ("::", "[::]:8443"),
        ] {
            let listened = listen(&[("BIND_ADDRESS", address), ("PORT", "8443")]).unwrap();
            assert_eq!(listened.to_string(), expected, "{address}");
        }
    }

    #[test]
    fn an_address_that_is_not_a_bare_ip_is_refused_by_name() {
        for address in [
            "localhost",
            "0.0.0.0:8080",
            "256.1.1.1",
            "192.168.1.0/24",
            "[::1]",
        ] {
            assert!(
                matches!(
                    listen(&[("BIND_ADDRESS", address)]),
                    Err(ApplicationSetUpErrors::InvalidSetting("BIND_ADDRESS"))
                ),
                "{address}"
            );
        }
    }

    #[test]
    fn a_port_outside_1_to_65535_is_refused_by_name() {
        for port in ["0", "65536", "-1", "http"] {
            assert!(
                matches!(
                    listen(&[("PORT", port)]),
                    Err(ApplicationSetUpErrors::InvalidSetting("PORT"))
                ),
                "{port}"
            );
        }
    }

    fn tls(settings: &[(&'static str, &str)]) -> Result<Option<TlsFiles>, ApplicationSetUpErrors> {
        let settings: HashMap<&str, String> = settings
            .iter()
            .map(|(name, value)| (*name, value.to_string()))
            .collect();
        tls_files_from(|name| settings.get(name).cloned())
    }

    #[test]
    fn without_certificate_settings_the_server_speaks_plain_http() {
        for settings in [vec![], vec![("TLS_CERT_FILE", " "), ("TLS_KEY_FILE", "")]] {
            assert_eq!(tls(&settings).unwrap(), None);
        }
    }

    #[test]
    fn both_certificate_settings_name_its_files() {
        let files = tls(&[
            ("TLS_CERT_FILE", "/etc/bookserver/fullchain.pem"),
            ("TLS_KEY_FILE", "/etc/bookserver/privkey.pem"),
        ])
        .unwrap();
        assert_eq!(
            files,
            Some(TlsFiles {
                certificate: PathBuf::from("/etc/bookserver/fullchain.pem"),
                key: PathBuf::from("/etc/bookserver/privkey.pem"),
            })
        );
    }

    #[test]
    fn one_certificate_setting_without_the_other_is_refused() {
        for settings in [
            vec![("TLS_CERT_FILE", "cert.pem")],
            vec![("TLS_KEY_FILE", "key.pem")],
            vec![("TLS_CERT_FILE", "cert.pem"), ("TLS_KEY_FILE", "  ")],
        ] {
            assert!(
                matches!(
                    tls(&settings),
                    Err(ApplicationSetUpErrors::IncompleteTlsSettings)
                ),
                "{settings:?}"
            );
        }
    }

    fn data(
        settings: &[(&'static str, &str)],
        default: Option<PathBuf>,
    ) -> Result<PathBuf, ApplicationSetUpErrors> {
        let settings: HashMap<&str, String> = settings
            .iter()
            .map(|(name, value)| (*name, value.to_string()))
            .collect();
        data_folder_from(|name| settings.get(name).cloned(), || default)
    }

    #[test]
    fn data_dir_names_the_data_folder_and_it_is_made() {
        let dir = TempDir::new();
        let wanted = dir.path().join("nested").join("data");
        let default = dir.path().join("default");

        let folder = data(
            &[("DATA_DIR", wanted.to_str().unwrap())],
            Some(default.clone()),
        )
        .unwrap();

        assert_eq!(folder, wanted);
        assert!(folder.is_dir());
        assert!(!default.exists(), "the default folder is left alone");
    }

    #[test]
    fn without_data_dir_the_default_folder_is_made_and_used() {
        for settings in [vec![], vec![("DATA_DIR", "  ")]] {
            let dir = TempDir::new();
            let default = dir.path().join("default");

            let folder = data(&settings, Some(default.clone())).unwrap();

            assert_eq!(folder, default);
            assert!(folder.is_dir());
        }
    }

    #[test]
    fn a_data_dir_that_is_a_file_is_refused_by_name() {
        let dir = TempDir::new();
        let file = dir.write("not-a-folder", b"");

        let result = data(&[("DATA_DIR", file.to_str().unwrap())], None);

        assert!(matches!(
            result,
            Err(ApplicationSetUpErrors::InvalidSetting("DATA_DIR"))
        ));
    }

    #[test]
    fn without_data_dir_or_a_default_folder_the_start_stops() {
        assert!(matches!(
            data(&[], None),
            Err(ApplicationSetUpErrors::NoDataFolder)
        ));
    }

    #[test]
    fn the_default_data_folder_is_named_after_the_permanent_identifier() {
        let folder = project_dirs()
            .expect("a home folder")
            .data_local_dir()
            .to_path_buf();
        let expected = if cfg!(target_os = "macos") {
            Path::new("Library/Application Support/com.hendrikdoludda.bookserver")
        } else if cfg!(windows) {
            Path::new(r"hendrikdoludda\bookserver\data")
        } else {
            Path::new("bookserver")
        };
        assert!(folder.ends_with(expected), "{folder:?}");
    }

    fn signing_key_in(dir: &TempDir) -> [u8; 32] {
        load_or_create_secrets(dir.path())
            .unwrap()
            .signing_key()
            .unwrap()
    }

    #[test]
    fn the_first_start_creates_a_key_and_later_starts_read_the_same_one() {
        let dir = TempDir::new();
        let first = signing_key_in(&dir);
        assert_eq!(signing_key_in(&dir), first);
        assert_ne!(first, [0; 32]);
    }

    #[test]
    fn the_signing_key_must_be_32_base64_encoded_bytes() {
        let secrets = |key: String| Secrets {
            token_signing_key: key,
            previous_token_signing_key: None,
            previous_token_signing_key_expiration_date: None,
        };
        assert_eq!(
            secrets(STANDARD.encode([5; 32])).signing_key().unwrap(),
            [5; 32]
        );
        for bad in [
            STANDARD.encode([5; 31]),
            STANDARD.encode([5; 33]),
            "not base64!".to_string(),
        ] {
            assert!(
                matches!(
                    secrets(bad.clone()).signing_key(),
                    Err(ApplicationSetUpErrors::InvalidSigningKey)
                ),
                "{bad:?}"
            );
        }
    }

    #[cfg(unix)]
    fn mode_of(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[cfg(unix)]
    #[test]
    fn a_new_secrets_file_is_readable_only_by_its_owner() {
        let dir = TempDir::new();
        load_or_create_secrets(dir.path()).unwrap();
        assert_eq!(mode_of(&dir.path().join("secrets.toml")), 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn an_older_readable_secrets_file_is_narrowed_and_keeps_its_key() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new();
        let key = signing_key_in(&dir);
        let path = dir.path().join("secrets.toml");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();

        assert_eq!(signing_key_in(&dir), key);
        assert_eq!(mode_of(&path), 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn a_temp_file_left_by_a_crash_does_not_block_the_first_start() {
        let dir = TempDir::new();
        dir.write("secrets.toml.tmp", b"half-written");

        signing_key_in(&dir);

        assert_eq!(mode_of(&dir.path().join("secrets.toml")), 0o600);
        assert!(!dir.path().join("secrets.toml.tmp").exists());
    }

    /// The contact read from `OPENLIBRARY_CONTACT` set to `value`, `METADATA_CONTACT` unset.
    fn contact(value: Option<&str>) -> Result<Option<String>, ApplicationSetUpErrors> {
        contacts(None, value)
    }

    fn contacts(
        metadata: Option<&str>,
        openlibrary: Option<&str>,
    ) -> Result<Option<String>, ApplicationSetUpErrors> {
        let (metadata, openlibrary) = (
            metadata.map(str::to_string),
            openlibrary.map(str::to_string),
        );
        metadata_contact_from(move |name| match name {
            "METADATA_CONTACT" => metadata.clone(),
            "OPENLIBRARY_CONTACT" => openlibrary.clone(),
            other => panic!("{other} is no contact setting"),
        })
    }

    #[test]
    fn the_metadata_contact_comes_first_and_the_open_library_one_when_it_is_unset_or_blank() {
        assert_eq!(
            contacts(Some(" https://example.org/admin "), None)
                .unwrap()
                .as_deref(),
            Some("https://example.org/admin")
        );
        for metadata in [None, Some(""), Some("  ")] {
            assert_eq!(
                contacts(metadata, Some("admin@example.org"))
                    .unwrap()
                    .as_deref(),
                Some("admin@example.org"),
                "{metadata:?}"
            );
        }
        assert_eq!(contacts(Some(" "), Some("\t")).unwrap(), None);
    }

    #[test]
    fn with_both_set_the_open_library_contact_is_left_unread_and_that_is_logged() {
        let mut contact = None;
        let logs = crate::test_support::capture_logs(|| {
            contact = Some(contacts(
                Some("new@example.org"),
                Some("old\nbroken@example.org"),
            ));
        });

        assert_eq!(
            contact.unwrap().unwrap().as_deref(),
            Some("new@example.org")
        );
        assert!(
            logs.contains("OPENLIBRARY_CONTACT is left unread: METADATA_CONTACT is set"),
            "{logs}"
        );
    }

    #[test]
    fn a_metadata_contact_that_could_break_its_header_is_refused_by_its_own_name() {
        assert!(matches!(
            contacts(
                Some("admin@example.org\r\nX-Injected: yes"),
                Some("ok@example.org")
            ),
            Err(ApplicationSetUpErrors::InvalidSetting("METADATA_CONTACT"))
        ));
    }

    #[test]
    fn an_open_library_contact_is_taken_trimmed_and_none_when_unset_or_blank() {
        assert_eq!(contact(None).unwrap(), None);
        assert_eq!(contact(Some("  \t")).unwrap(), None);
        assert_eq!(
            contact(Some("  admin@example.org ")).unwrap().as_deref(),
            Some("admin@example.org")
        );
        assert_eq!(
            contact(Some("+49 170 1234567")).unwrap().as_deref(),
            Some("+49 170 1234567")
        );
        let longest = "a".repeat(MAX_CONTACT_CHARS);
        assert_eq!(contact(Some(&longest)).unwrap(), Some(longest));
    }

    #[test]
    fn an_open_library_contact_that_could_break_its_header_or_is_too_long_is_refused_by_name() {
        for refused in [
            "admin@example.org\r\nX-Injected: yes".to_string(),
            "admin\n@example.org".to_string(),
            "tab\there".to_string(),
            "jürgen@example.org".to_string(),
            "a".repeat(MAX_CONTACT_CHARS + 1),
        ] {
            assert!(
                matches!(
                    contact(Some(&refused)),
                    Err(ApplicationSetUpErrors::InvalidSetting(
                        "OPENLIBRARY_CONTACT"
                    ))
                ),
                "{refused:?}"
            );
        }
    }

    #[test]
    fn shipped_files_are_looked_for_beside_the_binary_first_then_in_the_working_directory() {
        let folders = shipped_folders_of(
            Some(Path::new("/opt/bookserver/bookserver_backend")),
            Some(Path::new("/home/me")),
        );
        assert_eq!(
            folders,
            [PathBuf::from("/opt/bookserver"), PathBuf::from("/home/me")]
        );
    }

    #[test]
    fn a_binary_started_in_its_own_folder_looks_there_once() {
        let folders = shipped_folders_of(
            Some(Path::new("/opt/bookserver/bookserver_backend")),
            Some(Path::new("/opt/bookserver")),
        );
        assert_eq!(folders, [PathBuf::from("/opt/bookserver")]);
    }

    #[test]
    fn an_unknown_binary_or_working_directory_is_left_out() {
        let working = Path::new("/home/me");
        let binary = Path::new("/opt/bookserver/bookserver_backend");
        assert_eq!(
            shipped_folders_of(None, Some(working)),
            [working.to_path_buf()]
        );
        assert_eq!(
            shipped_folders_of(Some(binary), None),
            [PathBuf::from("/opt/bookserver")]
        );
        assert!(shipped_folders_of(None, None).is_empty());
    }

    fn admin_page(
        settings: &[(&'static str, &str)],
        shipped: &[PathBuf],
    ) -> Result<Option<PathBuf>, ApplicationSetUpErrors> {
        let settings: HashMap<&str, String> = settings
            .iter()
            .map(|(name, value)| (*name, value.to_string()))
            .collect();
        admin_page_folder_from(|name| settings.get(name).cloned(), shipped)
    }

    /// A folder at `path` holding an `index.html`, as a built page does.
    fn page_at(path: &Path) -> PathBuf {
        fs::create_dir_all(path).unwrap();
        fs::write(path.join("index.html"), "<!DOCTYPE html>").unwrap();
        path.to_path_buf()
    }

    #[test]
    fn admin_web_dir_names_the_page_folder_and_the_shipped_ones_are_not_looked_at() {
        let dir = TempDir::new();
        let page = page_at(&dir.path().join("web"));
        let beside = dir.path().join("bin");
        page_at(&beside.join("admin"));

        let folder = admin_page(&[("ADMIN_WEB_DIR", page.to_str().unwrap())], &[beside]).unwrap();

        assert_eq!(folder, Some(page));
    }

    #[test]
    fn an_admin_web_dir_without_a_page_stops_the_start() {
        let dir = TempDir::new();
        let empty = dir.path().join("empty");
        fs::create_dir_all(&empty).unwrap();
        let file = dir.path().join("index.html");
        fs::write(&file, "<!DOCTYPE html>").unwrap();
        let index_is_a_folder = dir.path().join("odd");
        fs::create_dir_all(index_is_a_folder.join("index.html")).unwrap();
        let beside = dir.path().join("bin");
        page_at(&beside.join("admin"));

        for value in [dir.path().join("missing"), empty, file, index_is_a_folder] {
            let result = admin_page(
                &[("ADMIN_WEB_DIR", value.to_str().unwrap())],
                std::slice::from_ref(&beside),
            );
            assert!(
                matches!(
                    result,
                    Err(ApplicationSetUpErrors::InvalidSetting("ADMIN_WEB_DIR"))
                ),
                "{}",
                value.display()
            );
        }
    }

    #[test]
    fn without_admin_web_dir_the_admin_folder_beside_the_binary_wins_over_the_working_directorys() {
        for settings in [vec![], vec![("ADMIN_WEB_DIR", "  ")]] {
            let dir = TempDir::new();
            let beside = dir.path().join("bin");
            let working = dir.path().join("work");
            page_at(&working.join("admin"));
            let shipped = [beside.clone(), working.clone()];

            assert_eq!(
                admin_page(&settings, &shipped).unwrap(),
                Some(working.join("admin"))
            );

            page_at(&beside.join("admin"));
            assert_eq!(
                admin_page(&settings, &shipped).unwrap(),
                Some(beside.join("admin"))
            );
        }
    }

    #[test]
    fn an_admin_folder_without_an_index_is_passed_over() {
        let dir = TempDir::new();
        let beside = dir.path().join("bin");
        fs::create_dir_all(beside.join("admin")).unwrap();
        let working = dir.path().join("work");
        page_at(&working.join("admin"));

        assert_eq!(
            admin_page(&[], &[beside, working.clone()]).unwrap(),
            Some(working.join("admin"))
        );
    }

    #[test]
    fn without_a_page_anywhere_none_is_served() {
        let dir = TempDir::new();
        let beside = dir.path().join("bin");
        fs::create_dir_all(&beside).unwrap();

        assert_eq!(
            admin_page(&[], &[beside, dir.path().join("work")]).unwrap(),
            None
        );
        assert_eq!(admin_page(&[], &[]).unwrap(), None);
    }
}
