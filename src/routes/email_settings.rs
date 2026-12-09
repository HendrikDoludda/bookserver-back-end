//! The mail settings in effect: the ones an admin set in the app, else the start-up `SMTP_*`
//! settings. They can change while the server runs, so each request takes the mailer in effect as
//! it comes in.

use std::{
    sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard},
    time::{Duration, Instant, SystemTime},
};

use crate::{
    database_related_scripts::{
        db_email_settings::{self, StoredEmailSettings},
        db_translations,
    },
    db::{convert_system_time_to_unix_time, Database},
    error_types::{AppErrors, EmailErrors},
    models::{
        EmailConfig, EmailSettingsChange, EmailSettingsView, MailSource, SmtpTls, UserMetadata,
    },
    routes::{
        auth::check_email,
        email_codes::mail_text,
        email_helper::{EmailInformation, Mailer},
    },
    sealed::Sealer,
};

// Changing the string makes the stored password unreadable.
const PASSWORD_CONTEXT: &str = "bookserver_backend 2026-12-08 SMTP password at rest";

/// Authenticated along with the password, so a sealed value copied in from elsewhere doesn't open.
const PASSWORD_ASSOCIATED: &str = "email_settings:1";

// The settings can name any host and port, so a test mail is a connection to anywhere; one a
// minute keeps it from scanning ports. The burst lets a typo be fixed and retried at once.
const TEST_MAIL_EVERY: Duration = Duration::from_secs(60);
const TEST_MAIL_BURST: u32 = 3;

/// The app's settings as the server holds them.
#[derive(Clone)]
enum InApp {
    None,
    Set(Arc<EmailConfig>),
    /// Kept, but their password doesn't open.
    Unreadable,
}

/// The start-up mailer and the app's settings. Clones share the app's, so settings an admin sets
/// reach every request at once, and the test mail's limit. No `Debug`: the app's settings carry the
/// SMTP password.
#[derive(Clone)]
pub struct MailSettings {
    at_start: Mailer,
    in_app: Arc<RwLock<InApp>>,
    sealer: Sealer,
    /// When every test mail of the burst is free again; `None` before the first.
    tests_back_at: Arc<Mutex<Option<Instant>>>,
}

impl MailSettings {
    /// `at_start` from the `SMTP_*` settings, and the app's as the database kept them, their
    /// password sealed under a key derived from `signing_key`. A password that doesn't open is
    /// logged and leaves the start-up settings in effect.
    pub fn new(
        at_start: Mailer,
        signing_key: &[u8; 32],
        stored: Option<StoredEmailSettings>,
    ) -> Self {
        let sealer = Sealer::new(signing_key, PASSWORD_CONTEXT);
        let in_app = match stored.map(|stored| opened(&sealer, stored)) {
            None => InApp::None,
            Some(Some(config)) => InApp::Set(Arc::new(config)),
            Some(None) => {
                tracing::error!(
                    "the SMTP password set in the app does not decrypt; was secrets.toml replaced? \
                     Mail goes out as without the app's settings until an admin sets them again"
                );
                InApp::Unreadable
            }
        };
        MailSettings {
            at_start,
            in_app: Arc::new(RwLock::new(in_app)),
            sealer,
            tests_back_at: Arc::new(Mutex::new(None)),
        }
    }

    /// The mailer in effect: the app's, else the start-up one.
    pub fn current(&self) -> Mailer {
        match &*self.read() {
            InApp::Set(config) => Mailer::Smtp(Arc::clone(config)),
            InApp::None | InApp::Unreadable => self.at_start.clone(),
        }
    }

    /// Where the mailer in effect comes from; `None` while mail is off.
    pub fn source(&self) -> Option<MailSource> {
        match &*self.read() {
            InApp::Set(_) => Some(MailSource::App),
            InApp::None | InApp::Unreadable => {
                self.at_start.is_enabled().then_some(MailSource::Server)
            }
        }
    }

    /// Whether the app's settings are kept but their password doesn't open.
    pub fn app_unreadable(&self) -> bool {
        matches!(&*self.read(), InApp::Unreadable)
    }

    /// The settings in effect as `GET /email/settings` shows them: never the password, only
    /// whether one is set.
    pub fn view(&self) -> EmailSettingsView {
        let in_app = self.read().clone();
        let (source, config) = match &in_app {
            InApp::Set(config) => (Some(MailSource::App), Some(Arc::clone(config))),
            InApp::None | InApp::Unreadable => match &self.at_start {
                Mailer::Smtp(config) => (Some(MailSource::Server), Some(Arc::clone(config))),
                other => (other.is_enabled().then_some(MailSource::Server), None),
            },
        };
        let config = config.as_deref();
        let login = config.and_then(|config| config.credentials.as_ref());
        EmailSettingsView {
            source,
            host: config.map(|config| config.host.clone()),
            port: config.map(|config| config.port),
            tls: config.map(|config| config.tls),
            username: login.map(|(username, _)| username.clone()),
            password_set: login.is_some(),
            from_address: config.map(|config| config.from.clone()),
            from_name: config.map(|config| config.from_name.clone()),
            app_unreadable: matches!(in_app, InApp::Unreadable),
        }
    }

    /// The password of the settings set in the app; `None` without one.
    fn app_password(&self) -> Option<String> {
        match &*self.read() {
            InApp::Set(config) => config
                .credentials
                .as_ref()
                .map(|(_, password)| password.clone()),
            InApp::None | InApp::Unreadable => None,
        }
    }

    /// Makes `config` the app's, in place of any before; `None` leaves the start-up settings.
    pub fn set_in_app(&self, config: Option<EmailConfig>) {
        *self.write() = config.map_or(InApp::None, |config| InApp::Set(Arc::new(config)));
    }

    /// `config` as the database keeps it, its password sealed.
    pub fn sealed(&self, config: &EmailConfig) -> Result<StoredEmailSettings, EmailErrors> {
        let login = match &config.credentials {
            None => None,
            Some((username, password)) => {
                let sealed = self
                    .sealer
                    .seal(PASSWORD_ASSOCIATED, password.as_bytes())
                    .map_err(|failure| {
                        tracing::error!("the SMTP password can't be sealed: {failure:?}");
                        EmailErrors::PasswordNotSealed
                    })?;
                Some((username.clone(), sealed))
            }
        };
        Ok(StoredEmailSettings {
            host: config.host.clone(),
            port: config.port,
            tls: config.tls,
            login,
            from_address: config.from.clone(),
            from_name: config.from_name.clone(),
        })
    }

    /// Counts a test mail at `now`: `TEST_MAIL_BURST` at once, then one every `TEST_MAIL_EVERY`;
    /// refused with how long is left until the next.
    fn start_test(&self, now: Instant) -> Result<(), EmailErrors> {
        let mut back_at = self
            .tests_back_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let busy_until = back_at.map_or(now, |at| at.max(now));
        let allowed_until = now + TEST_MAIL_EVERY * (TEST_MAIL_BURST - 1);
        if busy_until > allowed_until {
            return Err(EmailErrors::TestMailTooSoon {
                retry_after: busy_until.saturating_duration_since(allowed_until),
            });
        }
        *back_at = Some(busy_until + TEST_MAIL_EVERY);
        Ok(())
    }

    // A panic while the lock was held can't leave the settings half-written: every write
    // replaces them whole.
    fn read(&self) -> RwLockReadGuard<'_, InApp> {
        self.in_app
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn write(&self) -> RwLockWriteGuard<'_, InApp> {
        self.in_app
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// `change`, once each field passes its check, as the settings set in the app at `now`, in place
/// of any before: kept first, then in effect for the next request. A password `change` leaves out
/// is the one the app's settings had.
pub async fn set_settings(
    db: Arc<Database>,
    mail: &MailSettings,
    change: EmailSettingsChange,
    now: SystemTime,
) -> Result<(), AppErrors> {
    let config = checked(change, mail.app_password())?;
    let stored = mail.sealed(&config)?;
    let now = convert_system_time_to_unix_time(now);
    db.transact(move |conn| Ok(db_email_settings::keep(conn, &stored, now)?))
        .await?;
    mail.set_in_app(Some(config));
    tracing::info!("The email settings were set in the app");
    Ok(())
}

/// The settings set in the app removed, if there are any: the start-up ones count again.
pub async fn remove_settings(db: Arc<Database>, mail: &MailSettings) -> Result<(), AppErrors> {
    db.transact(|conn| Ok(db_email_settings::forget(conn)?))
        .await?;
    mail.set_in_app(None);
    tracing::info!("The email settings set in the app were removed");
    Ok(())
}

/// The test mail, sent through the mailer in effect to `user_id`'s own address in their language,
/// at `now`; the answer says whether it went out. While mail is off it is refused uncounted, and
/// past the limit `start_test` keeps it is refused too.
pub async fn send_test(
    db: Arc<Database>,
    mail: &MailSettings,
    user_id: i64,
    now: Instant,
) -> Result<(), AppErrors> {
    let mailer = mail.current();
    if !mailer.is_enabled() {
        return Err(EmailErrors::EmailSetUpNotFound.into());
    }
    mail.start_test(now)?;
    let test_mail = db
        .read(move |conn| {
            let user = Database::get_entry_with_connection::<UserMetadata>(conn, user_id)?;
            let locale = db_translations::recipient_locale(conn, user_id)?;
            let values = [("username", user.username.as_str())];
            let subject = mail_text(conn, &locale, "test_mail.subject", &values)?;
            let body = mail_text(conn, &locale, "test_mail.body", &values)?;
            Ok(EmailInformation {
                username: user.username,
                email: user.email,
                subject,
                body,
            })
        })
        .await?;
    mailer.send_test(test_mail).await?;
    tracing::info!("A test mail went out");
    Ok(())
}

/// The longest host name DNS allows.
const MOST_HOST_CHARS: usize = 253;

/// Far above any provider's login or password, and low enough that a pasted page isn't taken for
/// one.
const MOST_LOGIN_CHARS: usize = 200;

/// Room for any name a mail shows as its sender.
const MOST_NAME_CHARS: usize = 100;

/// `change` as mail settings, every field but the password trimmed; a login without a password
/// takes `kept`. Refused with the first field that doesn't pass its check.
fn checked(change: EmailSettingsChange, kept: Option<String>) -> Result<EmailConfig, EmailErrors> {
    let host = change.host.trim();
    if !(1..=MOST_HOST_CHARS).contains(&host.len()) || !host.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(EmailErrors::InvalidSmtpHost);
    }
    let port = u16::try_from(change.port)
        .ok()
        .filter(|port| *port != 0)
        .ok_or(EmailErrors::InvalidSmtpPort)?;
    let from = change.from_address.trim();
    // mail-send writes the address unescaped into `MAIL FROM:<…>`, as it does a recipient's.
    check_email(from).map_err(|_| EmailErrors::InvalidSenderAddress)?;
    let from_name = change.from_name.trim();
    if !fits(from_name, MOST_NAME_CHARS) {
        return Err(EmailErrors::InvalidSenderName);
    }
    let username = change
        .username
        .as_deref()
        .map(str::trim)
        .filter(|username| !username.is_empty());
    if username.is_some_and(|username| !fits(username, MOST_LOGIN_CHARS)) {
        return Err(EmailErrors::InvalidSmtpLogin);
    }
    let credentials = match (username, change.password) {
        (None, None) => None,
        (None, Some(_)) => return Err(EmailErrors::InvalidSmtpLogin),
        (Some(_), _) if change.tls == SmtpTls::Off => return Err(EmailErrors::PlaintextSmtpLogin),
        (Some(_), Some(password)) if !fits(&password, MOST_LOGIN_CHARS) => {
            return Err(EmailErrors::InvalidSmtpPassword)
        }
        (Some(username), Some(password)) => Some((username.to_string(), password)),
        (Some(username), None) => Some((
            username.to_string(),
            kept.ok_or(EmailErrors::SmtpPasswordMissing)?,
        )),
    };
    Ok(EmailConfig {
        host: host.to_string(),
        port,
        tls: change.tls,
        credentials,
        from: from.to_string(),
        from_name: from_name.to_string(),
    })
}

/// Whether `text` is 1 to `most` characters, none of them a control character such as a line
/// break.
fn fits(text: &str, most: usize) -> bool {
    (1..=most).contains(&text.chars().count()) && !text.chars().any(char::is_control)
}

/// `stored` with its password opened; `None` when it doesn't open.
fn opened(sealer: &Sealer, stored: StoredEmailSettings) -> Option<EmailConfig> {
    let credentials = match stored.login {
        None => None,
        Some((username, sealed)) => {
            let password = sealer
                .open(PASSWORD_ASSOCIATED, &sealed)
                .and_then(|bytes| String::from_utf8(bytes).ok())?;
            Some((username, password))
        }
    };
    Some(EmailConfig {
        host: stored.host,
        port: stored.port,
        tls: stored.tls,
        credentials,
        from: stored.from_address,
        from_name: stored.from_name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        database_related_scripts::db_email_settings,
        models::SmtpTls,
        test_support::{capture_logs, memory_connection},
    };

    const SIGNING_KEY: [u8; 32] = [7; 32];
    const PASSWORD: &str = "app-password-1234";

    fn config(host: &str, login: bool) -> EmailConfig {
        EmailConfig {
            host: host.to_string(),
            port: 587,
            tls: SmtpTls::StartTls,
            credentials: login.then(|| ("books@example.org".to_string(), PASSWORD.to_string())),
            from: "books@example.org".to_string(),
            from_name: "Books".to_string(),
        }
    }

    /// The host and the login of the mailer in effect; `None` for one that doesn't send over SMTP.
    fn in_effect(mail: &MailSettings) -> Option<(String, Option<(String, String)>)> {
        match mail.current() {
            Mailer::Smtp(config) => Some((config.host.clone(), config.credentials.clone())),
            _ => None,
        }
    }

    fn login() -> Option<(String, String)> {
        Some(("books@example.org".to_string(), PASSWORD.to_string()))
    }

    #[test]
    fn the_apps_settings_win_reach_every_clone_and_without_them_the_start_up_ones_count() {
        let at_start = Mailer::from_config(Some(config("smtp.server.example", false)));
        let mail = MailSettings::new(at_start, &SIGNING_KEY, None);
        let shared = mail.clone();
        assert_eq!(
            in_effect(&mail),
            Some(("smtp.server.example".to_string(), None))
        );
        assert_eq!(mail.source(), Some(MailSource::Server));

        shared.set_in_app(Some(config("smtp.app.example", true)));
        assert_eq!(
            in_effect(&mail),
            Some(("smtp.app.example".to_string(), login())),
            "a clone sets them for every one"
        );
        assert_eq!(mail.source(), Some(MailSource::App));

        mail.set_in_app(None);
        assert_eq!(
            in_effect(&shared),
            Some(("smtp.server.example".to_string(), None))
        );
        assert_eq!(shared.source(), Some(MailSource::Server));
    }

    #[test]
    fn without_either_mail_is_off_until_the_app_sets_some() {
        let mail = MailSettings::new(Mailer::Disabled, &SIGNING_KEY, None);
        assert!(!mail.current().is_enabled());
        assert_eq!(mail.source(), None);

        mail.set_in_app(Some(config("smtp.app.example", false)));
        assert!(mail.current().is_enabled());
        assert_eq!(mail.source(), Some(MailSource::App));
    }

    #[test]
    fn the_password_is_kept_sealed_and_opens_again_at_the_next_start() {
        let conn = memory_connection();
        let before = MailSettings::new(Mailer::Disabled, &SIGNING_KEY, None);

        let sealed = before.sealed(&config("smtp.app.example", true)).unwrap();
        let (username, stored_password) = sealed.login.clone().unwrap();
        assert_eq!(username, "books@example.org");
        assert!(!stored_password.contains(PASSWORD));
        db_email_settings::keep(&conn, &sealed, 100).unwrap();

        let after = MailSettings::new(
            Mailer::Disabled,
            &SIGNING_KEY,
            db_email_settings::stored(&conn).unwrap(),
        );
        assert_eq!(
            in_effect(&after),
            Some(("smtp.app.example".to_string(), login()))
        );
        assert_eq!(after.source(), Some(MailSource::App));
        assert!(!after.app_unreadable());
    }

    #[test]
    fn settings_without_a_login_need_nothing_opened() {
        let mail = MailSettings::new(Mailer::Disabled, &SIGNING_KEY, None);
        let sealed = mail.sealed(&config("localhost", false)).unwrap();
        assert_eq!(sealed.login, None);

        let reopened = MailSettings::new(Mailer::Disabled, &[8; 32], Some(sealed));
        assert_eq!(in_effect(&reopened), Some(("localhost".to_string(), None)));
    }

    #[test]
    fn a_password_sealed_under_another_key_leaves_the_start_up_settings_in_effect() {
        let sealed = MailSettings::new(Mailer::Disabled, &SIGNING_KEY, None)
            .sealed(&config("smtp.app.example", true))
            .unwrap();
        let at_start = Mailer::from_config(Some(config("smtp.server.example", false)));

        let logs = capture_logs(|| {
            let mail = MailSettings::new(at_start, &[8; 32], Some(sealed));
            assert_eq!(
                in_effect(&mail),
                Some(("smtp.server.example".to_string(), None))
            );
            assert_eq!(mail.source(), Some(MailSource::Server));
            assert!(mail.app_unreadable());

            mail.set_in_app(Some(config("smtp.app.example", true)));
            assert!(!mail.app_unreadable(), "setting them again replaces them");
        });
        assert!(
            logs.contains("the SMTP password set in the app does not decrypt"),
            "{logs}"
        );
        assert!(!logs.contains(PASSWORD), "{logs}");
    }

    #[test]
    fn the_totp_or_provider_key_contexts_cannot_open_the_password() {
        let sealed = MailSettings::new(Mailer::Disabled, &SIGNING_KEY, None)
            .sealed(&config("smtp.app.example", true))
            .unwrap();
        let (_, stored) = sealed.login.unwrap();

        for other in [
            "bookserver_backend 2026-11-09 TOTP secrets at rest",
            "bookserver_backend 2026-11-30 metadata provider keys at rest",
        ] {
            assert_eq!(
                Sealer::new(&SIGNING_KEY, other).open(PASSWORD_ASSOCIATED, &stored),
                None,
                "{other}"
            );
        }
        assert_eq!(
            Sealer::new(&SIGNING_KEY, PASSWORD_CONTEXT).open("email_settings:2", &stored),
            None,
            "only its own row's associated data opens it"
        );
    }

    fn change() -> EmailSettingsChange {
        EmailSettingsChange {
            host: "  smtp.example.org ".to_string(),
            port: 587,
            tls: SmtpTls::StartTls,
            username: Some(" books@example.org ".to_string()),
            password: Some(" pass word ".to_string()),
            from_address: " books@example.org ".to_string(),
            from_name: " Bücher ".to_string(),
        }
    }

    /// What `checked` makes of `change` with `edit` applied: `accepted`, or the name of the
    /// refusal.
    fn outcome(edit: impl FnOnce(&mut EmailSettingsChange), kept: Option<&str>) -> String {
        let mut change = change();
        edit(&mut change);
        match checked(change, kept.map(String::from)) {
            Ok(_) => "accepted".to_string(),
            Err(refusal) => format!("{refusal:?}"),
        }
    }

    #[test]
    fn every_field_but_the_password_is_trimmed() {
        let config = checked(change(), None).unwrap();

        assert_eq!(config.host, "smtp.example.org");
        assert_eq!(config.port, 587);
        assert_eq!(config.tls, SmtpTls::StartTls);
        assert_eq!(
            config.credentials,
            Some(("books@example.org".to_string(), " pass word ".to_string()))
        );
        assert_eq!(config.from, "books@example.org");
        assert_eq!(config.from_name, "Bücher");
    }

    #[test]
    fn the_host_is_1_to_253_printable_ascii_characters_without_spaces() {
        assert_eq!(outcome(|c| c.host = "h".repeat(253), None), "accepted");
        assert_eq!(outcome(|c| c.host = "127.0.0.1".into(), None), "accepted");
        for host in [
            "",
            "   ",
            "smtp example.org",
            "smtp.exämple.org",
            "smtp\t.example",
        ] {
            assert_eq!(
                outcome(|c| c.host = host.into(), None),
                "InvalidSmtpHost",
                "{host:?}"
            );
        }
        assert_eq!(
            outcome(|c| c.host = "h".repeat(254), None),
            "InvalidSmtpHost"
        );
    }

    #[test]
    fn the_port_is_1_to_65535() {
        for port in [1, 25, 65535] {
            assert_eq!(outcome(|c| c.port = port, None), "accepted", "{port}");
        }
        for port in [0, -1, 65536, i64::MAX] {
            assert_eq!(
                outcome(|c| c.port = port, None),
                "InvalidSmtpPort",
                "{port}"
            );
        }
    }

    #[test]
    fn the_sender_is_an_address_as_every_stored_one_is_and_a_name_on_one_line() {
        for address in [
            "books",
            "two words@example.org",
            "<books@example.org>",
            "a@b@c",
        ] {
            assert_eq!(
                outcome(|c| c.from_address = address.into(), None),
                "InvalidSenderAddress",
                "{address:?}"
            );
        }
        assert_eq!(outcome(|c| c.from_name = "ü".repeat(100), None), "accepted");
        for name in ["", "  ", "Books\r\nBcc: everyone@example.org"] {
            assert_eq!(
                outcome(|c| c.from_name = name.into(), None),
                "InvalidSenderName",
                "{name:?}"
            );
        }
        assert_eq!(
            outcome(|c| c.from_name = "ü".repeat(101), None),
            "InvalidSenderName"
        );
    }

    #[test]
    fn a_login_is_a_username_and_a_password_of_up_to_200_characters_on_one_line() {
        assert_eq!(
            outcome(|c| c.username = Some("u".repeat(200)), None),
            "accepted"
        );
        assert_eq!(
            outcome(|c| c.password = Some("p".repeat(200)), None),
            "accepted"
        );
        assert_eq!(
            outcome(|c| c.username = Some("u".repeat(201)), None),
            "InvalidSmtpLogin"
        );
        assert_eq!(
            outcome(|c| c.username = Some("tab\there".into()), None),
            "InvalidSmtpLogin"
        );
        for password in [String::new(), "p".repeat(201), "line\nbreak".to_string()] {
            assert_eq!(
                outcome(|c| c.password = Some(password.clone()), None),
                "InvalidSmtpPassword",
                "{password:?}"
            );
        }
    }

    #[test]
    fn without_a_username_there_is_no_login_and_a_password_alone_is_refused() {
        for username in [None, Some(String::new()), Some("   ".to_string())] {
            let mut without = change();
            without.username = username.clone();
            without.password = None;
            let config = checked(without, Some("kept".to_string())).unwrap();
            assert_eq!(config.credentials, None, "{username:?}");
        }
        assert_eq!(outcome(|c| c.username = None, None), "InvalidSmtpLogin");
    }

    #[test]
    fn a_login_needs_encryption() {
        assert_eq!(outcome(|c| c.tls = SmtpTls::Implicit, None), "accepted");
        assert_eq!(
            outcome(|c| c.tls = SmtpTls::Off, None),
            "PlaintextSmtpLogin"
        );
        assert_eq!(
            outcome(
                |c| {
                    c.tls = SmtpTls::Off;
                    c.password = None;
                },
                Some("kept")
            ),
            "PlaintextSmtpLogin"
        );
        assert_eq!(
            outcome(
                |c| {
                    c.tls = SmtpTls::Off;
                    c.username = None;
                    c.password = None;
                },
                None
            ),
            "accepted"
        );
    }

    #[test]
    fn a_login_without_a_password_takes_the_kept_one_or_is_refused_without() {
        let mut without = change();
        without.password = None;
        let config = checked(without, Some("kept password".to_string())).unwrap();
        assert_eq!(
            config.credentials,
            Some(("books@example.org".to_string(), "kept password".to_string()))
        );

        assert_eq!(outcome(|c| c.password = None, None), "SmtpPasswordMissing");
        assert_eq!(
            outcome(|_| {}, Some("kept password")),
            "accepted",
            "a password given replaces the kept one"
        );
    }

    #[test]
    fn three_test_mails_go_out_at_once_then_one_a_minute_for_every_admin() {
        let mail = MailSettings::new(Mailer::Disabled, &SIGNING_KEY, None);
        let shared = mail.clone();
        let first = Instant::now();
        let at = |secs: u64| first + Duration::from_secs(secs);
        let wait = |mail: &MailSettings, now: Instant| match mail.start_test(now) {
            Err(EmailErrors::TestMailTooSoon { retry_after }) => retry_after,
            other => panic!("refused expected: {other:?}"),
        };

        mail.start_test(first).unwrap();
        shared.start_test(first).unwrap();
        mail.start_test(first).unwrap();
        assert_eq!(
            wait(&shared, first),
            Duration::from_secs(60),
            "a clone counts the same three"
        );

        mail.start_test(at(60)).unwrap();
        assert_eq!(
            wait(&mail, at(60)),
            Duration::from_secs(60),
            "after the burst, one a minute"
        );
        assert_eq!(wait(&mail, at(119)), Duration::from_secs(1));
        assert_eq!(
            wait(&mail, first),
            Duration::from_secs(120),
            "a time before the last counts as none passed"
        );
        mail.start_test(at(120)).unwrap();

        let quiet = at(120 + 3 * 60);
        for _ in 0..3 {
            mail.start_test(quiet).unwrap();
        }
        assert_eq!(
            wait(&mail, quiet),
            Duration::from_secs(60),
            "three minutes of quiet bring back three"
        );
    }

    #[test]
    fn the_settings_in_effect_show_where_they_come_from_and_never_the_password() {
        let at_start = Mailer::from_config(Some(config("smtp.server.example", true)));
        let mail = MailSettings::new(at_start, &SIGNING_KEY, None);
        let view = mail.view();
        assert_eq!(view.source, Some(MailSource::Server));
        assert_eq!(view.host.as_deref(), Some("smtp.server.example"));
        assert_eq!(view.username.as_deref(), Some("books@example.org"));
        assert!(view.password_set);
        let shown = serde_json::to_string(&view).unwrap();
        assert!(!shown.contains(PASSWORD), "{shown}");

        mail.set_in_app(Some(config("localhost", false)));
        let view = mail.view();
        assert_eq!(view.source, Some(MailSource::App));
        assert_eq!(view.host.as_deref(), Some("localhost"));
        assert_eq!(view.username, None);
        assert!(!view.password_set);

        let off = MailSettings::new(Mailer::Disabled, &SIGNING_KEY, None).view();
        assert_eq!(off.source, None);
        assert_eq!(off.host, None);
        assert!(!off.password_set && !off.app_unreadable);
    }
}
