//! The email handlers: the mail settings an admin sets in the app, and the test mail.

use std::{
    sync::Arc,
    time::{Instant, SystemTime},
};

use axum::{extract::State, http::StatusCode, Json};

use crate::{
    db::Database,
    error_types::AppErrors,
    models::{EmailSettingsChange, EmailSettingsView},
    routes::email_settings::{self, MailSettings},
};

use super::extractors::{AdminSession, JsonBody};

/// `GET /api/v1/email/settings`: the mail settings in effect and where they come from — `app`,
/// `server` for the start-up `SMTP_*` settings, `null` while mail is off — with whether a password
/// is set, never the password, and whether settings set in the app no longer open.
pub async fn get_email_settings(
    _admin: AdminSession,
    State(mail): State<MailSettings>,
) -> Json<EmailSettingsView> {
    Json(mail.view())
}

/// `PUT /api/v1/email/settings` with `{"host", "port", "tls", "username", "password",
/// "from_address", "from_name"}`: the settings the admin sets in the app, in place of any before
/// and over the start-up ones; the next request mails through them. A `password` left out keeps
/// the one set in the app before. 204; 400 with the key of the first field that doesn't pass its
/// check: `invalid_smtp_host`, `invalid_smtp_port`, `invalid_sender_address`,
/// `invalid_sender_name`, `invalid_smtp_login`, `invalid_smtp_password`, `smtp_password_missing`
/// or `plaintext_smtp_login`.
pub async fn set_email_settings(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(mail): State<MailSettings>,
    JsonBody(change): JsonBody<EmailSettingsChange>,
) -> Result<StatusCode, AppErrors> {
    email_settings::set_settings(db, &mail, change, SystemTime::now()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/v1/email/settings`: the settings set in the app are removed, and the start-up ones
/// — if there are any — count again. 204, also when none were set.
pub async fn remove_email_settings(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(mail): State<MailSettings>,
) -> Result<StatusCode, AppErrors> {
    email_settings::remove_settings(db, &mail).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/email/test_mails`: a test mail to the calling admin's own address, in their
/// language, through the settings in effect. It goes out before the answer, which says whether it
/// did: 204; 503 `email_not_configured` while mail is off; 429 `test_mail_too_soon`, with
/// `Retry-After`, within a minute of the last; 502 `smtp_connect_failed`, `smtp_tls_failed`,
/// `smtp_login_failed` or `smtp_send_failed` for the step that failed, within 30 seconds.
pub async fn send_test_mail(
    admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(mail): State<MailSettings>,
) -> Result<StatusCode, AppErrors> {
    email_settings::send_test(db, &mail, admin.0.user_id, Instant::now()).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use axum::{extract::FromRef, Router};

    use crate::{
        app_state::CoreState,
        database_related_scripts::db_email_settings,
        models::{EmailConfig, SmtpTls},
        routes::{email_helper::Mailer, email_settings::MailSettings},
        test_support::{
            authorized, call, capture_logs_of, json, unreachable_mailer, SmtpStub, SmtpStubAnswer,
            TempDatabase,
        },
    };

    use crate::routes::api_routes::core_app;
    use crate::test_support::logged_in;

    const EMAIL_SETTINGS: &str = "/api/v1/email/settings";
    const APP_PASSWORD: &str = "app-secret-1234";

    /// What `GET /api/v1/email/settings` answers.
    async fn email_settings_shown(app: &Router, admin: &str) -> serde_json::Value {
        let (status, _, body) = call(app, authorized("GET", EMAIL_SETTINGS, admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        json(&body)
    }

    /// The host and the login of the mailer a request takes from the core's state; `None` for one
    /// that doesn't send over SMTP.
    fn mailing_through(core: &CoreState) -> Option<(String, Option<(String, String)>)> {
        match Mailer::from_ref(core) {
            Mailer::Smtp(config) => Some((config.host.clone(), config.credentials.clone())),
            _ => None,
        }
    }

    /// Settings an admin sets in the app, with `changes` over a full set with a login.
    fn email_change(changes: serde_json::Value) -> Option<serde_json::Value> {
        let mut body = serde_json::json!({
            "host": "smtp.app.example",
            "port": 465,
            "tls": "implicit",
            "username": "books@example.org",
            "password": APP_PASSWORD,
            "from_address": "books@example.org",
            "from_name": "Bücher",
        });
        for (field, value) in changes.as_object().unwrap() {
            body[field] = value.clone();
        }
        Some(body)
    }

    fn app_login() -> Option<(String, String)> {
        Some(("books@example.org".to_string(), APP_PASSWORD.to_string()))
    }

    #[tokio::test]
    async fn an_admin_sets_and_removes_the_email_settings_which_mail_from_the_next_request_on_and_never_show_the_password(
    ) {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let state = temp.core_state(Mailer::from_config(Some(EmailConfig {
            host: "smtp.server.example".to_string(),
            port: 25,
            tls: SmtpTls::StartTls,
            credentials: Some(("server-user".to_string(), "server-secret".to_string())),
            from: "server@example.org".to_string(),
            from_name: "Server".to_string(),
        })));
        let app = core_app(state.clone());
        let server = serde_json::json!({
            "source": "server",
            "host": "smtp.server.example",
            "port": 25,
            "tls": "starttls",
            "username": "server-user",
            "password_set": true,
            "from_address": "server@example.org",
            "from_name": "Server",
            "app_unreadable": false,
        });

        for (method, sent) in [
            ("GET", None),
            ("PUT", email_change(serde_json::json!({}))),
            ("DELETE", None),
        ] {
            let (status, _, _) =
                call(&app, authorized(method, EMAIL_SETTINGS, &member, sent)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method}");
        }
        assert_eq!(email_settings_shown(&app, &admin).await, server);
        let server_login = Some(("server-user".to_string(), "server-secret".to_string()));
        assert_eq!(
            mailing_through(&state),
            Some(("smtp.server.example".to_string(), server_login.clone()))
        );

        let ((status, _, answer), logs) = capture_logs_of(call(
            &app,
            authorized(
                "PUT",
                EMAIL_SETTINGS,
                &admin,
                email_change(serde_json::json!({ "host": "  smtp.app.example  " })),
            ),
        ))
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(answer.is_empty());
        assert!(
            logs.contains("The email settings were set in the app"),
            "{logs}"
        );
        assert!(!logs.contains(APP_PASSWORD), "{logs}");
        assert_eq!(
            mailing_through(&state),
            Some(("smtp.app.example".to_string(), app_login())),
            "the next request mails through them"
        );
        let stored = temp
            .db
            .read_now(|conn| Ok(db_email_settings::stored(conn)?))
            .unwrap()
            .unwrap();
        assert_eq!(stored.host, "smtp.app.example");
        let (username, sealed) = stored.login.unwrap();
        assert_eq!(username, "books@example.org");
        assert!(!sealed.contains(APP_PASSWORD));
        let shown = email_settings_shown(&app, &admin).await;
        assert_eq!(
            shown,
            serde_json::json!({
                "source": "app",
                "host": "smtp.app.example",
                "port": 465,
                "tls": "implicit",
                "username": "books@example.org",
                "password_set": true,
                "from_address": "books@example.org",
                "from_name": "Bücher",
                "app_unreadable": false,
            })
        );

        let without_password = email_change(serde_json::json!({ "port": 587, "tls": "starttls" }))
            .map(|mut body| {
                body.as_object_mut().unwrap().remove("password");
                body
            });
        let (status, _, _) = call(
            &app,
            authorized("PUT", EMAIL_SETTINGS, &admin, without_password),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            mailing_through(&state),
            Some(("smtp.app.example".to_string(), app_login())),
            "a password left out keeps the one set before"
        );
        assert_eq!(email_settings_shown(&app, &admin).await["port"], 587);

        for _ in 0..2 {
            let (status, _, _) =
                call(&app, authorized("DELETE", EMAIL_SETTINGS, &admin, None)).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "also with none left");
        }
        assert!(temp
            .db
            .read_now(|conn| Ok(db_email_settings::stored(conn)?))
            .unwrap()
            .is_none());
        assert_eq!(email_settings_shown(&app, &admin).await, server);
        assert_eq!(
            mailing_through(&state),
            Some(("smtp.server.example".to_string(), server_login))
        );
    }

    #[tokio::test]
    async fn without_settings_mail_is_off_and_settings_that_cannot_be_are_refused_with_their_key() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let state = temp.core_state(Mailer::Disabled);
        let app = core_app(state.clone());
        let off = serde_json::json!({
            "source": null,
            "host": null,
            "port": null,
            "tls": null,
            "username": null,
            "password_set": false,
            "from_address": null,
            "from_name": null,
            "app_unreadable": false,
        });
        assert_eq!(email_settings_shown(&app, &admin).await, off);

        for (changes, key) in [
            (
                serde_json::json!({ "host": "smtp app.example" }),
                "invalid_smtp_host",
            ),
            (serde_json::json!({ "port": 70000 }), "invalid_smtp_port"),
            (serde_json::json!({ "port": 0 }), "invalid_smtp_port"),
            (serde_json::json!({ "tls": "ssl" }), "invalid_request"),
            (
                serde_json::json!({ "from_address": "books at example.org" }),
                "invalid_sender_address",
            ),
            (
                serde_json::json!({ "from_name": "Books\r\nBcc: everyone@example.org" }),
                "invalid_sender_name",
            ),
            (
                serde_json::json!({ "username": null }),
                "invalid_smtp_login",
            ),
            (
                serde_json::json!({ "password": "" }),
                "invalid_smtp_password",
            ),
            (
                serde_json::json!({ "password": null }),
                "smtp_password_missing",
            ),
            (
                serde_json::json!({ "tls": "none", "port": 1025 }),
                "plaintext_smtp_login",
            ),
        ] {
            let (status, _, body) = call(
                &app,
                authorized("PUT", EMAIL_SETTINGS, &admin, email_change(changes.clone())),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{changes}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": key }),
                "{changes}"
            );
        }
        assert!(temp
            .db
            .read_now(|conn| Ok(db_email_settings::stored(conn)?))
            .unwrap()
            .is_none());
        assert_eq!(email_settings_shown(&app, &admin).await, off);
        assert_eq!(mailing_through(&state), None);

        let mailpit = email_change(serde_json::json!({
            "host": "localhost",
            "port": 1025,
            "tls": "none",
            "username": null,
            "password": null,
        }));
        let (status, _, _) = call(&app, authorized("PUT", EMAIL_SETTINGS, &admin, mailpit)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            mailing_through(&state),
            Some(("localhost".to_string(), None))
        );
        let shown = email_settings_shown(&app, &admin).await;
        assert_eq!(
            (
                &shown["source"],
                &shown["tls"],
                &shown["username"],
                &shown["password_set"]
            ),
            (
                &serde_json::json!("app"),
                &serde_json::json!("none"),
                &serde_json::Value::Null,
                &serde_json::json!(false)
            )
        );
    }

    #[tokio::test]
    async fn settings_whose_password_no_longer_opens_show_as_unreadable_until_set_again() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let sealed_elsewhere = MailSettings::new(Mailer::Disabled, &[8; 32], None)
            .sealed(&EmailConfig {
                host: "smtp.app.example".to_string(),
                port: 587,
                tls: SmtpTls::StartTls,
                credentials: app_login(),
                from: "books@example.org".to_string(),
                from_name: "Books".to_string(),
            })
            .unwrap();
        let state = CoreState {
            mail: MailSettings::new(Mailer::Disabled, &[7; 32], Some(sealed_elsewhere)),
            ..temp.core_state(Mailer::Disabled)
        };
        let app = core_app(state.clone());

        let shown = email_settings_shown(&app, &admin).await;
        assert_eq!(
            (&shown["source"], &shown["app_unreadable"]),
            (&serde_json::Value::Null, &serde_json::json!(true))
        );
        assert_eq!(mailing_through(&state), None);

        let without_password = email_change(serde_json::json!({ "password": null }));
        let (status, _, body) = call(
            &app,
            authorized("PUT", EMAIL_SETTINGS, &admin, without_password),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "smtp_password_missing" }),
            "a password that doesn't open isn't kept"
        );

        let (status, _, _) = call(
            &app,
            authorized(
                "PUT",
                EMAIL_SETTINGS,
                &admin,
                email_change(serde_json::json!({})),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let shown = email_settings_shown(&app, &admin).await;
        assert_eq!(
            (&shown["source"], &shown["app_unreadable"]),
            (&serde_json::json!("app"), &serde_json::json!(false))
        );
        assert_eq!(
            mailing_through(&state),
            Some(("smtp.app.example".to_string(), app_login()))
        );
    }

    const TEST_MAILS: &str = "/api/v1/email/test_mails";

    #[tokio::test]
    async fn an_admin_sends_test_mails_to_their_own_address_in_their_language_three_at_once() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO user_settings (user_id, locale) \
                     SELECT id, 'de' FROM users WHERE username = 'alice'",
                    [],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let (mailer, sent) = Mailer::capture();
        let app = core_app(temp.core_state(mailer));

        let (status, _, _) = call(&app, authorized("POST", TEST_MAILS, &member, None)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(sent.lock().unwrap().is_empty());

        let ((status, _, answer), logs) =
            capture_logs_of(call(&app, authorized("POST", TEST_MAILS, &admin, None))).await;
        assert_eq!(
            status,
            StatusCode::NO_CONTENT,
            "a member's try isn't counted"
        );
        assert!(answer.is_empty());
        assert!(logs.contains("A test mail went out"), "{logs}");
        {
            let sent = sent.lock().unwrap();
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0].email, "alice@example.com");
            assert_eq!(sent[0].username, "alice");
            assert_eq!(sent[0].subject, "Test-E-Mail von deinem Buchserver");
            assert!(sent[0].body.starts_with("Hallo alice,"), "{}", sent[0].body);
        }
        for _ in 0..2 {
            let (status, _, _) = call(&app, authorized("POST", TEST_MAILS, &admin, None)).await;
            assert_eq!(status, StatusCode::NO_CONTENT);
        }
        assert_eq!(sent.lock().unwrap().len(), 3);

        let (status, headers, answer) =
            call(&app, authorized("POST", TEST_MAILS, &admin, None)).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "error": "test_mail_too_soon" })
        );
        let wait: u64 = headers["retry-after"].to_str().unwrap().parse().unwrap();
        assert!((1..=60).contains(&wait), "{wait}");
        assert_eq!(sent.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn without_mail_a_test_mail_is_refused_uncounted_and_then_goes_through_the_settings_set_in_the_app(
    ) {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = core_app(temp.core_state(Mailer::Disabled));

        for _ in 0..3 {
            let (status, _, answer) =
                call(&app, authorized("POST", TEST_MAILS, &admin, None)).await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "email_not_configured" })
            );
        }

        let stub = SmtpStub::start(SmtpStubAnswer::Takes).await;
        let through_stub = email_change(serde_json::json!({
            "host": "127.0.0.1",
            "port": stub.port,
            "tls": "none",
            "username": null,
            "password": null,
        }));
        let (status, _, _) = call(
            &app,
            authorized("PUT", EMAIL_SETTINGS, &admin, through_stub),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        let (status, _, _) = call(&app, authorized("POST", TEST_MAILS, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let mails = stub.mails();
        assert_eq!(mails.len(), 1);
        assert_eq!(mails[0].from, "books@example.org");
        assert_eq!(mails[0].to, ["alice@example.com"]);
        assert!(
            mails[0]
                .data
                .contains("Subject: Test mail from your book server"),
            "{}",
            mails[0].data
        );
    }

    #[tokio::test]
    async fn a_test_mail_that_fails_answers_502_with_the_step_and_counts_all_the_same() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = core_app(temp.core_state(unreachable_mailer()));

        for _ in 0..3 {
            let (status, _, answer) =
                call(&app, authorized("POST", TEST_MAILS, &admin, None)).await;
            assert_eq!(status, StatusCode::BAD_GATEWAY);
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "smtp_connect_failed" })
            );
        }
        let (status, _, _) = call(&app, authorized("POST", TEST_MAILS, &admin, None)).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);

        let stub = SmtpStub::start(SmtpStubAnswer::Takes).await;
        let app = core_app(temp.core_state(Mailer::Disabled));
        let without_starttls = email_change(serde_json::json!({
            "host": "127.0.0.1",
            "port": stub.port,
            "tls": "starttls",
            "username": null,
            "password": null,
        }));
        let (status, _, _) = call(
            &app,
            authorized("PUT", EMAIL_SETTINGS, &admin, without_starttls),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _, answer) = call(&app, authorized("POST", TEST_MAILS, &admin, None)).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "error": "smtp_tls_failed" })
        );
        assert!(stub.mails().is_empty());
    }
}
