//! The security events written to the log, so a failed login, an ended session or an admin's
//! change to an account can be found later: which account, which admin and which client address,
//! as `event = "…"` fields. Nothing anyone typed is passed in, so none of it can be logged.

use tracing::{info, warn};

use crate::routes::api_caller::extractors::ClientAddress;

/// What a failed login got wrong.
#[derive(Clone, Copy)]
pub enum LoginStep {
    Password,
    /// The authenticator or recovery code after the password.
    Code,
}

/// A wrong password, for the account the name belongs to if there is one, or a wrong code.
pub fn login_failed(user_id: Option<i64>, step: LoginStep, client: &ClientAddress) {
    let step = match step {
        LoginStep::Password => "password",
        LoginStep::Code => "code",
    };
    warn!(event = "login_failed", user_id, step, %client, "A login failed");
}

pub fn logged_out(user_id: i64, client: &ClientAddress) {
    info!(
        event = "sessions_ended",
        reason = "logout",
        user_id,
        %client,
        "A user logged out"
    );
}

/// The user `user_id` signed their session `session_id`, on another device, out.
pub fn device_signed_out(user_id: i64, session_id: i64, client: &ClientAddress) {
    info!(
        event = "sessions_ended",
        reason = "signed_out_device",
        user_id,
        session_id,
        %client,
        "A user signed one of their devices out"
    );
}

pub fn password_changed(user_id: i64, client: &ClientAddress) {
    info!(
        event = "password_changed",
        user_id,
        sessions_ended = "others",
        %client,
        "A user changed their password; their other sessions ended"
    );
}

pub fn password_reset(user_id: i64, client: &ClientAddress) {
    info!(
        event = "password_reset",
        user_id,
        sessions_ended = "all",
        %client,
        "A password was reset with a code; every session of the account ended"
    );
}

pub fn account_disabled(admin_id: i64, user_id: i64, client: &ClientAddress) {
    info!(
        event = "account_disabled",
        admin_id,
        user_id,
        sessions_ended = "all",
        %client,
        "An admin disabled an account; its sessions ended"
    );
}

pub fn account_deleted(admin_id: i64, user_id: i64, client: &ClientAddress) {
    info!(
        event = "account_deleted",
        admin_id,
        user_id,
        sessions_ended = "all",
        %client,
        "An admin deleted an account"
    );
}

/// `was_on`: whether the account had two-factor on; its sessions end either way.
pub fn two_factor_removed(admin_id: i64, user_id: i64, was_on: bool, client: &ClientAddress) {
    info!(
        event = "two_factor_removed",
        admin_id,
        user_id,
        was_on,
        sessions_ended = "all",
        %client,
        "An admin turned an account's two-factor authentication off; its sessions ended"
    );
}

/// `libraries`: how many the account sees while it doesn't see `all`.
pub fn library_access_changed(
    admin_id: i64,
    user_id: i64,
    all: bool,
    libraries: usize,
    client: &ClientAddress,
) {
    info!(
        event = "library_access_changed",
        admin_id,
        user_id,
        all,
        libraries,
        %client,
        "An admin changed which libraries an account sees"
    );
}

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };

    use axum::Router;

    use crate::{
        routes::{auth::hash_token, email_helper::Mailer},
        test_support::{
            add_session, authorized, call, capture_logs_of, json, unix_now, TempDatabase,
        },
    };

    use crate::routes::api_routes::core_app;
    use crate::test_support::{
        add_alice_with_password, challenge_token, enroll_over_http, from_client, id_of,
        log_in_as_alice, logged_in, post_json, post_with_bearer,
    };

    /// Sends `request` from 203.0.113.7; answers its status, its body and everything it logged.
    async fn audited(app: &Router, request: Request<Body>) -> (StatusCode, Vec<u8>, String) {
        let ((status, _, body), logged) =
            capture_logs_of(call(app, from_client(request, "203.0.113.7:50000"))).await;
        (status, body, logged)
    }

    /// The one audit line in `logged`, which must hold exactly one.
    fn audit_line(logged: &str) -> &str {
        let lines: Vec<&str> = logged
            .lines()
            .filter(|line| line.contains("event="))
            .collect();
        assert_eq!(lines.len(), 1, "{logged}");
        lines[0]
    }

    fn assert_holds(line: &str, parts: &[&str]) {
        for part in parts {
            assert!(line.contains(part), "{part:?} missing from {line}");
        }
    }

    #[tokio::test]
    async fn a_failed_login_logs_the_account_and_the_client_but_nothing_typed() {
        let temp = TempDatabase::open();
        add_alice_with_password(&temp).await;
        let alice = id_of(&temp, "alice");
        let app = core_app(temp.core_state(Mailer::Disabled));
        let login = |name: &str, password: &str| {
            post_json(
                "/api/v1/auth/login",
                serde_json::json!({
                    "username_or_email": name,
                    "password": password,
                    "device_name": "phone",
                    "platform": "ios",
                }),
            )
        };

        let (status, _, logged) = audited(&app, login("alice", "Tr0ub4dor wrong guess")).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let line = audit_line(&logged);
        assert_holds(
            line,
            &[
                "WARN",
                r#"event="login_failed""#,
                &format!("user_id={alice}"),
                r#"step="password""#,
                "client=203.0.113.7",
            ],
        );
        assert!(!logged.contains("Tr0ub4dor"), "{logged}");
        assert!(!logged.contains("alice"), "the typed name: {logged}");

        let (status, _, logged) =
            audited(&app, login("mallory@example.com", "another guess")).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let line = audit_line(&logged);
        assert_holds(line, &[r#"event="login_failed""#, "client=203.0.113.7"]);
        assert!(
            !line.contains("user_id"),
            "no account has that name: {line}"
        );
        assert!(!logged.contains("mallory"), "{logged}");

        let (status, body, logged) = audited(&app, log_in_as_alice()).await;
        assert_eq!(status, StatusCode::OK);
        assert!(!logged.contains("event="), "a login that worked: {logged}");
        let session = json(&body)["session_token"].as_str().unwrap().to_string();

        enroll_over_http(&app, &session).await;
        let challenge = challenge_token(&app).await;
        let wrong_code = authorized(
            "POST",
            "/api/v1/auth/login/totp",
            &challenge,
            Some(serde_json::json!({ "code": "975318" })),
        );
        let (status, _, logged) = audited(&app, wrong_code).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let line = audit_line(&logged);
        assert_holds(
            line,
            &[
                "WARN",
                r#"event="login_failed""#,
                &format!("user_id={alice}"),
                r#"step="code""#,
                "client=203.0.113.7",
            ],
        );
        assert!(!logged.contains("975318"), "{logged}");
        assert!(!logged.contains(&challenge), "{logged}");
    }

    #[tokio::test]
    async fn ending_sessions_a_new_password_and_an_admins_changes_each_log_one_line() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "carol", "admin");
        let carol = id_of(&temp, "carol");
        add_alice_with_password(&temp).await;
        let alice = id_of(&temp, "alice");
        add_session(
            &temp,
            alice,
            "d1",
            "alice-1",
            "alice-refresh-1",
            unix_now() + 600,
        );
        add_session(
            &temp,
            alice,
            "d2",
            "alice-2",
            "alice-refresh-2",
            unix_now() + 600,
        );
        add_session(
            &temp,
            alice,
            "d3",
            "alice-3",
            "alice-refresh-3",
            unix_now() + 600,
        );
        let second: i64 = temp
            .db
            .read_now(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT session_id FROM sessions WHERE device_id = 'd2'",
                        [],
                        |row| row.get(0),
                    )
                    .unwrap())
            })
            .unwrap();
        let app = core_app(temp.core_state(Mailer::Disabled));
        let mut logs = String::new();

        let end = authorized(
            "DELETE",
            &format!("/api/v1/account/sessions/{second}"),
            "alice-1",
            None,
        );
        let (status, _, logged) = audited(&app, end).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_holds(
            audit_line(&logged),
            &[
                "INFO",
                r#"event="sessions_ended""#,
                r#"reason="signed_out_device""#,
                &format!("user_id={alice}"),
                &format!("session_id={second}"),
                "client=203.0.113.7",
            ],
        );
        logs += &logged;

        // An IPv4 client reaching a server that listens on `::` arrives IPv4-mapped.
        let logout = from_client(
            post_with_bearer("/api/v1/auth/logout", "alice-refresh-3"),
            "[::ffff:198.51.100.4]:50000",
        );
        let ((status, _, _), logged) = capture_logs_of(call(&app, logout)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let line = audit_line(&logged);
        assert_holds(
            line,
            &[
                r#"event="sessions_ended""#,
                r#"reason="logout""#,
                &format!("user_id={alice}"),
                "client=198.51.100.4",
            ],
        );
        assert!(!line.contains("ffff"), "{line}");
        logs += &logged;
        let (status, _, logged) = audited(
            &app,
            post_with_bearer("/api/v1/auth/logout", "no-such-token"),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(!logged.contains("event="), "no session ended: {logged}");

        let change = serde_json::json!({
            "current_password": "correct horse battery",
            "new_password": "Second Secret Password",
            "new_password_repeat": "Second Secret Password",
        });
        let request = authorized("PUT", "/api/v1/account/password", "alice-1", Some(change));
        let (status, _, logged) = audited(&app, request).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_holds(
            audit_line(&logged),
            &[
                r#"event="password_changed""#,
                &format!("user_id={alice}"),
                r#"sessions_ended="others""#,
                "client=203.0.113.7",
            ],
        );
        logs += &logged;

        let request = authorized(
            "POST",
            &format!("/api/v1/users/{alice}/password_reset_code"),
            &admin,
            None,
        );
        let (status, body, logged) = audited(&app, request).await;
        assert_eq!(status, StatusCode::OK);
        assert!(!logged.contains("event="), "a code handed out: {logged}");
        logs += &logged;
        let code = json(&body)["code"].as_str().unwrap().to_string();
        let reset = post_json(
            "/api/v1/auth/password_reset/confirm",
            serde_json::json!({
                "email": "alice@example.com",
                "code": code,
                "new_password": "Third Secret Password",
                "new_password_repeat": "Third Secret Password",
            }),
        );
        let (status, _, logged) = audited(&app, reset).await;
        assert_eq!(status, StatusCode::OK);
        assert_holds(
            audit_line(&logged),
            &[
                r#"event="password_reset""#,
                &format!("user_id={alice}"),
                r#"sessions_ended="all""#,
                "client=203.0.113.7",
            ],
        );
        logs += &logged;

        for (method, uri, event, extra) in [
            (
                "PUT",
                format!("/api/v1/users/{alice}/disabled"),
                "account_disabled",
                "",
            ),
            (
                "DELETE",
                format!("/api/v1/users/{alice}/two_factor"),
                "two_factor_removed",
                "was_on=false",
            ),
            (
                "DELETE",
                format!("/api/v1/users/{alice}"),
                "account_deleted",
                "",
            ),
        ] {
            let (status, _, logged) = audited(&app, authorized(method, &uri, &admin, None)).await;
            assert!(status.is_success(), "{uri}: {status}");
            assert_holds(
                audit_line(&logged),
                &[
                    "INFO",
                    &format!(r#"event="{event}""#),
                    &format!("admin_id={carol}"),
                    &format!("user_id={alice}"),
                    r#"sessions_ended="all""#,
                    extra,
                    "client=203.0.113.7",
                ],
            );
            logs += &logged;
        }

        for secret in [
            "correct horse battery",
            "Second Secret Password",
            "Third Secret Password",
            code.as_str(),
            "alice-refresh-3",
            "alice-1",
            &hash_token("alice-refresh-3"),
            &hash_token("alice-1"),
            "carol-session",
            &hash_token("carol-session"),
        ] {
            assert!(!logs.contains(secret), "{secret} logged: {logs}");
        }
    }
}
