use std::{sync::Arc, time::Duration};

#[cfg(test)]
use std::sync::Mutex;

use mail_send::{mail_builder::MessageBuilder, SmtpClientBuilder};

use crate::error_types::EmailErrors;
use crate::models::{EmailConfig, SmtpTls};

// An unresponsive SMTP host would otherwise hold the request for `SmtpClientBuilder`'s
// default timeout of an hour.
const SEND_TIMEOUT: Duration = Duration::from_secs(30);

// mail-send's timeout holds for each step on its own, so connecting and then sending could take
// twice as long; the admin waits for the test mail's answer.
const TEST_MAIL_LIMIT: Duration = SEND_TIMEOUT;

/// One plain-text email. No `Debug`: bodies carry codes.
pub struct EmailInformation {
    pub username: String,
    pub email: String,
    pub body: String,
    pub subject: String,
}

/// Where outgoing mail goes. An enum rather than a trait object, because an `async fn`
/// in a trait can't be called through `dyn`.
#[derive(Clone)]
pub enum Mailer {
    Smtp(Arc<EmailConfig>),
    Disabled,
    /// Records the mail instead of sending it, so tests can read the codes it carries.
    #[cfg(test)]
    Capture(Arc<Mutex<Vec<EmailInformation>>>),
}

impl Mailer {
    pub fn from_config(config: Option<EmailConfig>) -> Self {
        config.map_or(Mailer::Disabled, |config| Mailer::Smtp(Arc::new(config)))
    }

    pub fn is_enabled(&self) -> bool {
        !matches!(self, Mailer::Disabled)
    }

    /// Returns `EmailErrors::EmailSetUpNotFound` when email is off.
    pub async fn send(&self, mail: EmailInformation) -> Result<(), EmailErrors> {
        match self {
            Mailer::Smtp(config) => deliver(config, mail).await.map_err(EmailErrors::from),
            Mailer::Disabled => Err(EmailErrors::EmailSetUpNotFound),
            #[cfg(test)]
            Mailer::Capture(sent) => {
                sent.lock().unwrap().push(mail);
                Ok(())
            }
        }
    }

    /// Sends the admin's test mail, given `TEST_MAIL_LIMIT` in all. Refused with the step that
    /// failed — reaching the server, TLS, the login, or the server taking the mail — so the admin
    /// knows which setting to check.
    pub async fn send_test(&self, mail: EmailInformation) -> Result<(), EmailErrors> {
        match self {
            Mailer::Smtp(config) => send_test_within(config, mail, TEST_MAIL_LIMIT).await,
            other => other.send(mail).await,
        }
    }

    /// A capturing mailer and a handle to read what it recorded.
    #[cfg(test)]
    pub fn capture() -> (Self, Arc<Mutex<Vec<EmailInformation>>>) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        (Mailer::Capture(Arc::clone(&sent)), sent)
    }
}

fn build_message(config: &EmailConfig, mail: EmailInformation) -> MessageBuilder<'static> {
    MessageBuilder::new()
        .from((config.from_name.clone(), config.from.clone()))
        .to((mail.username, mail.email))
        .subject(mail.subject)
        .text_body(mail.body)
}

/// Where an SMTP conversation broke off; each is logged where it happens.
enum SmtpFailure {
    /// The client couldn't be made, before any connection.
    Client,
    /// Reaching the server, TLS or the login failed, as mail-send's error says.
    Connect(mail_send::Error),
    /// The server refused the mail, or the connection broke while it was given.
    Send,
}

/// What the mail sent in the background reports: only the step.
impl From<SmtpFailure> for EmailErrors {
    fn from(failure: SmtpFailure) -> Self {
        match failure {
            SmtpFailure::Client => EmailErrors::ClientBuilderFailed,
            SmtpFailure::Connect(_) => EmailErrors::SMTPConnectionFailed,
            SmtpFailure::Send => EmailErrors::SendingFailure,
        }
    }
}

impl SmtpFailure {
    /// What the test mail answers: which setting the admin should check.
    fn for_admin(self) -> EmailErrors {
        use mail_send::Error;
        match self {
            SmtpFailure::Client => EmailErrors::ClientBuilderFailed,
            SmtpFailure::Connect(Error::Io(_) | Error::Timeout) => EmailErrors::SmtpUnreachable,
            SmtpFailure::Connect(
                Error::Tls(_) | Error::InvalidTLSName | Error::MissingStartTls,
            ) => EmailErrors::SmtpTlsFailed,
            SmtpFailure::Connect(
                Error::AuthenticationFailed(_)
                | Error::Auth(_)
                | Error::UnsupportedAuthMechanism
                | Error::MissingCredentials,
            ) => EmailErrors::SmtpLoginRefused,
            SmtpFailure::Connect(_) | SmtpFailure::Send => EmailErrors::SmtpMailRefused,
        }
    }
}

async fn send_test_within(
    config: &EmailConfig,
    mail: EmailInformation,
    limit: Duration,
) -> Result<(), EmailErrors> {
    match tokio::time::timeout(limit, deliver(config, mail)).await {
        Ok(sent) => sent.map_err(SmtpFailure::for_admin),
        Err(_) => {
            tracing::error!("The test mail was given up after {limit:?}");
            Err(EmailErrors::SmtpUnreachable)
        }
    }
}

async fn deliver(config: &EmailConfig, mail: EmailInformation) -> Result<(), SmtpFailure> {
    let mut builder = SmtpClientBuilder::new(config.host.clone(), config.port)
        .map_err(|e| {
            tracing::error!("Failed to create the smtp client: {e}");
            SmtpFailure::Client
        })?
        .implicit_tls(config.tls == SmtpTls::Implicit)
        .timeout(SEND_TIMEOUT);
    if let Some((username, password)) = &config.credentials {
        builder = builder.credentials((username.clone(), password.clone()));
    }
    let message = build_message(config, mail);

    // The plain and the TLS connection are different types, so each arm sends on its own.
    let sent = match config.tls {
        SmtpTls::Off => {
            builder
                .connect_plain()
                .await
                .map_err(connection_failed)?
                .send(message)
                .await
        }
        SmtpTls::StartTls | SmtpTls::Implicit => {
            builder
                .connect()
                .await
                .map_err(connection_failed)?
                .send(message)
                .await
        }
    };
    sent.map_err(|e| {
        tracing::error!("Failed to send the email: {e}");
        SmtpFailure::Send
    })
}

fn connection_failed(e: mail_send::Error) -> SmtpFailure {
    tracing::error!("Failed to connect the smtp server: {e}");
    SmtpFailure::Connect(e)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{capture_logs_of, unused_port, SmtpStub, SmtpStubAnswer};

    fn config(port: u16) -> EmailConfig {
        EmailConfig {
            host: "127.0.0.1".to_string(),
            port,
            tls: SmtpTls::Off,
            credentials: None,
            from: "server@example.com".to_string(),
            from_name: "Book Server".to_string(),
        }
    }

    fn mail() -> EmailInformation {
        EmailInformation {
            username: "Alice".to_string(),
            email: "alice@example.com".to_string(),
            body: "Code: ABCD2345".to_string(),
            subject: "Password Reset".to_string(),
        }
    }

    #[test]
    fn a_message_goes_to_exactly_one_named_recipient() {
        let rendered = build_message(&config(25), mail())
            .write_to_string()
            .unwrap();

        let to: Vec<&str> = rendered
            .lines()
            .filter(|line| line.starts_with("To:"))
            .collect();
        assert_eq!(to, vec!["To: \"Alice\" <alice@example.com>"], "{rendered}");
        assert!(
            rendered.contains("From: \"Book Server\" <server@example.com>"),
            "{rendered}"
        );
    }

    #[tokio::test]
    async fn a_disabled_mailer_reports_email_as_off() {
        let result = Mailer::Disabled.send(mail()).await;
        assert!(matches!(result, Err(EmailErrors::EmailSetUpNotFound)));
        assert!(!Mailer::Disabled.is_enabled());
    }

    #[tokio::test]
    async fn a_capturing_mailer_records_what_it_was_given() {
        let (mailer, sent) = Mailer::capture();
        mailer.send(mail()).await.unwrap();

        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].email, "alice@example.com");
        assert_eq!(sent[0].body, "Code: ABCD2345");
    }

    #[tokio::test]
    async fn an_unreachable_smtp_server_is_a_connection_failure() {
        // Bind and release a port, so nothing is listening on it.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mailer = Mailer::from_config(Some(config(port)));
        assert!(mailer.is_enabled());

        let result = mailer.send(mail()).await;
        assert!(matches!(result, Err(EmailErrors::SMTPConnectionFailed)));
    }

    /// The name of the refusal `result` holds; `sent` for none.
    fn outcome(result: Result<(), EmailErrors>) -> String {
        match result {
            Ok(()) => "sent".to_string(),
            Err(refusal) => format!("{refusal:?}"),
        }
    }

    #[tokio::test]
    async fn a_test_mail_goes_out_to_its_one_recipient_through_a_server_that_takes_it() {
        let stub = SmtpStub::start(SmtpStubAnswer::Takes).await;
        let mailer = Mailer::from_config(Some(stub.config()));

        assert_eq!(outcome(mailer.send_test(mail()).await), "sent");

        let mails = stub.mails();
        assert_eq!(mails.len(), 1);
        assert_eq!(mails[0].from, "server@example.com");
        assert_eq!(mails[0].to, ["alice@example.com"]);
        assert!(
            mails[0].data.contains("Subject: Password Reset"),
            "{}",
            mails[0].data
        );
        assert!(!mails[0].logged_in);
    }

    #[tokio::test]
    async fn a_login_is_sent_before_the_mail() {
        let stub = SmtpStub::start(SmtpStubAnswer::Takes).await;
        let mut config = stub.config();
        // Only the stub takes a login unencrypted; settings an admin sets refuse one.
        config.credentials = Some(("books".to_string(), "secret".to_string()));

        assert_eq!(
            outcome(Mailer::from_config(Some(config)).send_test(mail()).await),
            "sent"
        );
        assert!(stub.mails()[0].logged_in);
    }

    #[tokio::test]
    async fn a_test_mail_that_fails_says_at_which_step() {
        let takes = SmtpStub::start(SmtpStubAnswer::Takes).await;
        let refuses_login = SmtpStub::start(SmtpStubAnswer::RefusesLogin).await;
        let refuses_recipient = SmtpStub::start(SmtpStubAnswer::RefusesRecipient).await;
        let with = |stub: &SmtpStub, tls: SmtpTls, login: bool| EmailConfig {
            tls,
            credentials: login.then(|| ("books".to_string(), "wrong".to_string())),
            ..stub.config()
        };

        for (config, expected) in [
            (config(unused_port()), "SmtpUnreachable"),
            (with(&takes, SmtpTls::StartTls, false), "SmtpTlsFailed"),
            (with(&takes, SmtpTls::Implicit, false), "SmtpTlsFailed"),
            (with(&refuses_login, SmtpTls::Off, true), "SmtpLoginRefused"),
            (
                with(&refuses_recipient, SmtpTls::Off, false),
                "SmtpMailRefused",
            ),
        ] {
            let label = format!("{:?} on {}", config.tls, config.port);
            let result = Mailer::from_config(Some(config)).send_test(mail()).await;
            assert_eq!(outcome(result), expected, "{label}");
        }
        assert!(takes.mails().is_empty());
    }

    #[tokio::test]
    async fn mail_sent_in_the_background_still_reports_only_the_step() {
        let refuses_login = SmtpStub::start(SmtpStubAnswer::RefusesLogin).await;
        let refuses_recipient = SmtpStub::start(SmtpStubAnswer::RefusesRecipient).await;
        let mut login = refuses_login.config();
        login.credentials = Some(("books".to_string(), "wrong".to_string()));

        let result = Mailer::from_config(Some(login)).send(mail()).await;
        assert_eq!(outcome(result), "SMTPConnectionFailed");
        let result = Mailer::from_config(Some(refuses_recipient.config()))
            .send(mail())
            .await;
        assert_eq!(outcome(result), "SendingFailure");
    }

    #[tokio::test]
    async fn a_server_that_never_answers_is_given_up_once_the_whole_limit_is_spent() {
        let silent = SmtpStub::start(SmtpStubAnswer::Silent).await;
        let started = std::time::Instant::now();

        let (result, logs) = capture_logs_of(send_test_within(
            &silent.config(),
            mail(),
            Duration::from_millis(200),
        ))
        .await;

        assert_eq!(outcome(result), "SmtpUnreachable");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "not mail-send's own {SEND_TIMEOUT:?}"
        );
        assert!(logs.contains("The test mail was given up after"), "{logs}");
    }

    #[test]
    fn each_kind_of_failure_names_the_setting_to_check() {
        use mail_send::Error;
        let refused = std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
        for (failure, expected) in [
            (SmtpFailure::Client, "ClientBuilderFailed"),
            (SmtpFailure::Connect(Error::Io(refused)), "SmtpUnreachable"),
            (SmtpFailure::Connect(Error::Timeout), "SmtpUnreachable"),
            (SmtpFailure::Connect(Error::InvalidTLSName), "SmtpTlsFailed"),
            (
                SmtpFailure::Connect(Error::MissingStartTls),
                "SmtpTlsFailed",
            ),
            (
                SmtpFailure::Connect(Error::UnsupportedAuthMechanism),
                "SmtpLoginRefused",
            ),
            (
                SmtpFailure::Connect(Error::MissingCredentials),
                "SmtpLoginRefused",
            ),
            (
                SmtpFailure::Connect(Error::UnparseableReply),
                "SmtpMailRefused",
            ),
            (SmtpFailure::Send, "SmtpMailRefused"),
        ] {
            assert_eq!(format!("{:?}", failure.for_admin()), expected);
        }
    }
}
