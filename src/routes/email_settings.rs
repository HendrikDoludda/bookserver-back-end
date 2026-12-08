//! The mail settings in effect: the ones an admin set in the app, else the start-up `SMTP_*`
//! settings. They can change while the server runs, so each request takes the mailer in effect as
//! it comes in.

use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

use serde::Serialize;

use crate::{
    database_related_scripts::db_email_settings::StoredEmailSettings, error_types::EmailErrors,
    models::EmailConfig, routes::email_helper::Mailer, sealed::Sealer,
};

// Changing the string makes the stored password unreadable.
const PASSWORD_CONTEXT: &str = "bookserver_backend 2026-12-08 SMTP password at rest";

/// Authenticated along with the password, so a sealed value copied in from elsewhere doesn't open.
const PASSWORD_ASSOCIATED: &str = "email_settings:1";

/// Where the mail settings in effect come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MailSource {
    /// Set by an admin in the app.
    App,
    /// The start-up `SMTP_*` settings.
    Server,
}

/// The app's settings as the server holds them.
#[derive(Clone)]
enum InApp {
    None,
    Set(Arc<EmailConfig>),
    /// Kept, but their password doesn't open.
    Unreadable,
}

/// The start-up mailer and the app's settings. Clones share the app's, so settings an admin sets
/// reach every request at once. No `Debug`: the app's settings carry the SMTP password.
#[derive(Clone)]
pub struct MailSettings {
    at_start: Mailer,
    in_app: Arc<RwLock<InApp>>,
    sealer: Sealer,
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
}
