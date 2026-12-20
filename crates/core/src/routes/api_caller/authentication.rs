use std::{sync::Arc, time::SystemTime};

use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, Response, StatusCode},
    response::IntoResponse,
    Json,
};

use crate::{
    data_models::authentication_model::{
        ConfirmPasswordResetRequest, LoginRequest, PasswordResetRequest, ResendVerificationRequest,
        UserCreationRequest, VerificationRequired, VerifyEmailRequest,
    },
    db::Database,
    error_types::{AppErrors, AuthenticationError, EmailErrors},
    routes::{
        audit::{self, LoginStep},
        email_helper::Mailer,
        login::{end_session, log_in, refresh},
        password_reset::{confirm_reset, send_reset_code},
        registration::{
            confirm_email, create_account, send_verification_code, SetupCode, SignUpOutcome,
        },
    },
};

use super::{
    extractors::{bearer_token, AuthPace, AuthRefreshSession, ClientAddress, JsonBody},
    helpers::no_store,
};

/// `POST /api/v1/auth/register`: 200 with login's answer for an account verified on the spot,
/// 202 `{"verification_required": true}` for one that waits for its emailed code.
pub async fn sign_up(
    _pace: AuthPace,
    State(db): State<Arc<Database>>,
    State(mailer): State<Mailer>,
    State(setup_code): State<SetupCode>,
    JsonBody(request): JsonBody<UserCreationRequest>,
) -> Result<Response<Body>, AppErrors> {
    let outcome = create_account(db, &mailer, setup_code, request, SystemTime::now()).await?;
    Ok(match outcome {
        SignUpOutcome::LoggedIn(response) => no_store(Json(response)),
        SignUpOutcome::VerificationRequired => (
            StatusCode::ACCEPTED,
            Json(VerificationRequired {
                verification_required: true,
            }),
        )
            .into_response(),
    })
}

/// `POST /api/v1/auth/login`
pub async fn sign_in(
    _pace: AuthPace,
    State(db): State<Arc<Database>>,
    client: ClientAddress,
    JsonBody(request): JsonBody<LoginRequest>,
) -> Result<Response<Body>, AppErrors> {
    let response = log_in(db, request, SystemTime::now())
        .await
        .inspect_err(|error| {
            if let AppErrors::Authentication(AuthenticationError::IncorrectCredentials(user_id)) =
                error
            {
                audit::login_failed(*user_id, LoginStep::Password, &client);
            }
        })?;
    Ok(no_store(Json(response)))
}

/// `POST /api/v1/auth/verify_email`: answers like login.
pub async fn verify_email(
    _pace: AuthPace,
    State(db): State<Arc<Database>>,
    JsonBody(request): JsonBody<VerifyEmailRequest>,
) -> Result<Response<Body>, AppErrors> {
    let response = confirm_email(db, request, SystemTime::now()).await?;
    Ok(no_store(Json(response)))
}

/// `POST /api/v1/auth/verify_email/resend`: answers 202 before the name is even looked up, so
/// the answer can't tell whether an unverified account exists; the code goes out in the
/// background.
pub async fn resend_verification_code(
    _pace: AuthPace,
    State(db): State<Arc<Database>>,
    State(mailer): State<Mailer>,
    JsonBody(request): JsonBody<ResendVerificationRequest>,
) -> Result<StatusCode, AppErrors> {
    if !mailer.is_enabled() {
        return Err(EmailErrors::EmailSetUpNotFound.into());
    }
    tokio::spawn(send_verification_code(
        db,
        mailer,
        request.username_or_email,
        SystemTime::now(),
    ));
    Ok(StatusCode::ACCEPTED)
}

/// `POST /api/v1/auth/logout` with either token as Bearer. No session extractor: an expired
/// token must still log out, and the answer is 204 whether or not a session was found.
pub async fn log_out(
    State(db): State<Arc<Database>>,
    client: ClientAddress,
    headers: HeaderMap,
) -> Result<StatusCode, AppErrors> {
    if let Some(user_id) = end_session(db, bearer_token(&headers).map(str::to_string)).await? {
        audit::logged_out(user_id, &client);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/auth/refresh` with the refresh token as Bearer.
pub async fn refresh_session(
    session: AuthRefreshSession,
    State(db): State<Arc<Database>>,
) -> Result<Response<Body>, AppErrors> {
    let tokens = refresh(db, session.0, SystemTime::now()).await?;
    Ok(no_store(Json(tokens)))
}

/// `POST /api/v1/auth/password_reset`: answers 202 before the address is even looked up,
/// so known and unknown addresses can't be told apart; the code goes out in the background.
pub async fn request_password_reset(
    _pace: AuthPace,
    State(db): State<Arc<Database>>,
    State(mailer): State<Mailer>,
    JsonBody(request): JsonBody<PasswordResetRequest>,
) -> Result<StatusCode, AppErrors> {
    if !mailer.is_enabled() {
        return Err(EmailErrors::EmailSetUpNotFound.into());
    }
    tokio::spawn(send_reset_code(
        db,
        mailer,
        request.email,
        SystemTime::now(),
    ));
    Ok(StatusCode::ACCEPTED)
}

/// `POST /api/v1/auth/password_reset/confirm`
pub async fn confirm_password_reset(
    _pace: AuthPace,
    State(db): State<Arc<Database>>,
    client: ClientAddress,
    JsonBody(request): JsonBody<ConfirmPasswordResetRequest>,
) -> Result<StatusCode, AppErrors> {
    let user_id = confirm_reset(db, request, SystemTime::now()).await?;
    audit::password_reset(user_id, &client);
    Ok(StatusCode::OK)
}

#[cfg(test)]
mod tests {
    use axum::{
        body::{to_bytes, Body},
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;

    use std::time::Duration;

    use axum::{http::HeaderMap, Router};

    use crate::{
        app_state::CoreState,
        database_related_scripts::db_sign_up_settings,
        routes::{
            auth::hash_secret,
            email_helper::Mailer,
            rate_limit::{AuthLimits, AUTH_PACE},
        },
        test_support::{
            add_session, authorized, call, capture_logs_of, code_in, insert_user, json, unix_now,
            TempDatabase,
        },
    };

    use crate::routes::api_routes::core_app;
    use crate::test_support::{
        core_answer, from_client, guarded, post_json, post_with_bearer, sign_up_body,
    };

    #[tokio::test]
    async fn a_reset_request_without_email_configured_answers_503() {
        let (status, body) = core_answer(post_json(
            "/api/v1/auth/password_reset",
            serde_json::json!({ "email": "alice@example.com" }),
        ))
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body, serde_json::json!({ "error": "email_not_configured" }));
    }

    #[tokio::test]
    async fn known_and_unknown_addresses_get_the_same_answer_and_only_one_mail_goes_out() {
        let temp = TempDatabase::open();
        temp.db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "alice")))
            .unwrap();
        let (mailer, sent) = Mailer::capture();
        let app = core_app(temp.core_state(mailer));

        let mut answers = Vec::new();
        for email in ["alice@example.com", "nobody@example.com"] {
            let response = app
                .clone()
                .oneshot(post_json(
                    "/api/v1/auth/password_reset",
                    serde_json::json!({ "email": email }),
                ))
                .await
                .unwrap();
            let status = response.status();
            let body = to_bytes(response.into_body(), 1024).await.unwrap();
            answers.push((status, body));
        }
        assert_eq!(answers[0].0, StatusCode::ACCEPTED);
        assert_eq!(answers[0], answers[1], "the two answers must be identical");

        // The mail goes out in a background task; give it up to two seconds.
        for _ in 0..200 {
            if !sent.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].email, "alice@example.com");
    }

    #[tokio::test]
    async fn too_many_logins_answer_429_with_retry_after() {
        let temp = TempDatabase::open();
        let app = core_app(temp.core_state(Mailer::Disabled));
        let wrong_login = || {
            post_json(
                "/api/v1/auth/login",
                serde_json::json!({
                    "username_or_email": "nobody",
                    "password": "wrong password 123",
                    "device_name": "phone",
                    "platform": "ios",
                }),
            )
        };
        for _ in 0..10 {
            let (status, _, _) = call(&app, wrong_login()).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }

        let (status, headers, body) = call(&app, wrong_login()).await;

        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "too_many_attempts" })
        );
        let seconds: u64 = headers["retry-after"].to_str().unwrap().parse().unwrap();
        assert!(
            (890..=900).contains(&seconds),
            "about the 15-minute window: {seconds}"
        );
    }

    #[tokio::test]
    async fn a_reset_with_a_bad_code_answers_400_json() {
        let (status, body) = core_answer(post_json(
            "/api/v1/auth/password_reset/confirm",
            serde_json::json!({
                "email": "nobody@example.com",
                "code": "ABCD2345",
                "new_password": "new password 456",
                "new_password_repeat": "new password 456",
            }),
        ))
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            body,
            serde_json::json!({ "error": "invalid_or_expired_code" })
        );
    }

    #[tokio::test]
    async fn logging_in_over_http_returns_tokens_that_open_guarded_routes() {
        let temp = TempDatabase::open();
        let hash = hash_secret("correct horse battery".to_string())
            .await
            .unwrap();
        temp.db
            .setup_new_transaction(move |conn| {
                conn.execute(
                    "INSERT INTO users (username, password_hash, email, email_verified) \
                     VALUES ('alice', ?1, 'alice@example.com', 1)",
                    [hash],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();
        let app = core_app(temp.core_state(Mailer::Disabled));

        let (status, headers, body) = call(
            &app,
            post_json(
                "/api/v1/auth/login",
                serde_json::json!({
                    "username_or_email": "alice",
                    "password": "correct horse battery",
                    "device_name": "phone",
                    "platform": "ios",
                }),
            ),
        )
        .await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["status"], "ok");
        assert!(body["session_expires_at"].is_i64());
        assert!(body["refresh_token"].is_string());
        assert!(body["device_id"].is_string());

        let session_token = body["session_token"].as_str().unwrap();
        let (status, _, _) = call(&app, guarded(Some(&format!("Bearer {session_token}")))).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn refresh_and_logout_over_http() {
        let temp = TempDatabase::open();
        let user = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "alice")))
            .unwrap();
        add_session(
            &temp,
            user,
            "d1",
            "session-1",
            "refresh-1",
            unix_now() + 600,
        );
        let app = core_app(temp.core_state(Mailer::Disabled));

        let (status, _, _) =
            call(&app, post_with_bearer("/api/v1/auth/refresh", "session-1")).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "a session token is not a refresh token"
        );

        let (status, headers, body) =
            call(&app, post_with_bearer("/api/v1/auth/refresh", "refresh-1")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let new_session = body["session_token"].as_str().unwrap().to_string();
        let new_refresh = body["refresh_token"].as_str().unwrap().to_string();
        assert_eq!(body["device_id"], "d1");

        let (status, _, _) = call(&app, guarded(Some(&format!("Bearer {new_session}")))).await;
        assert_eq!(status, StatusCode::OK);

        let (status, _, _) =
            call(&app, post_with_bearer("/api/v1/auth/logout", &new_refresh)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _, _) = call(&app, guarded(Some(&format!("Bearer {new_session}")))).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "logged out");

        let without_token = Request::post("/api/v1/auth/logout")
            .body(Body::empty())
            .unwrap();
        let (status, _, _) = call(&app, without_token).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }

    /// Opens sign-up to everyone, as it was before invites.
    fn open_sign_up(temp: &TempDatabase) {
        temp.db
            .setup_new_transaction(|conn| Ok(db_sign_up_settings::set_open(conn, true)?))
            .unwrap();
    }

    #[tokio::test]
    async fn a_first_sign_up_without_the_setup_code_answers_403_json() {
        let mut body = sign_up_body("alice", "alice@example.com");
        body.as_object_mut().unwrap().remove("setup_code");

        let (status, body) = core_answer(post_json("/api/v1/auth/register", body)).await;

        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body, serde_json::json!({ "error": "invalid_setup_code" }));
    }

    #[tokio::test]
    async fn signing_up_and_verifying_over_http() {
        let temp = TempDatabase::open();
        let (mailer, sent) = Mailer::capture();
        let app = core_app(temp.core_state(mailer));
        let register = |username: &str| {
            post_json(
                "/api/v1/auth/register",
                sign_up_body(username, &format!("{username}@example.com")),
            )
        };

        let (status, headers, body) = call(&app, register("alice")).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the first account is verified on the spot"
        );
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        assert_eq!(json(&body)["status"], "ok");
        let alice = json(&body)["session_token"].as_str().unwrap().to_string();

        let (status, _, body) = call(&app, register("bob")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "invite_required" })
        );
        let (_, _, invite) = call(&app, authorized("POST", "/api/v1/invites", &alice, None)).await;
        let mut invited = sign_up_body("bob", "bob@example.com");
        invited["invite_code"] = json(&invite)["code"].clone();
        let (status, _, body) = call(&app, post_json("/api/v1/auth/register", invited)).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(
            json(&body),
            serde_json::json!({ "verification_required": true })
        );
        let code = code_in(&sent.lock().unwrap()[0]);

        let (status, headers, body) = call(
            &app,
            post_json(
                "/api/v1/auth/verify_email",
                serde_json::json!({
                    "username_or_email": "bob",
                    "password": "correct horse battery",
                    "code": code,
                    "device_name": "phone",
                    "platform": "ios",
                }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        let session_token = json(&body)["session_token"].as_str().unwrap().to_string();
        let (status, _, _) = call(&app, guarded(Some(&format!("Bearer {session_token}")))).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn a_role_or_verified_flag_in_a_sign_up_body_is_ignored() {
        let temp = TempDatabase::open();
        temp.db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "alice")))
            .unwrap();
        open_sign_up(&temp);
        let (mailer, _sent) = Mailer::capture();
        let app = core_app(temp.core_state(mailer));
        let mut body = sign_up_body("bob", "bob@example.com");
        body["role"] = "admin".into();
        body["email_verified"] = true.into();

        let (status, _, _) = call(&app, post_json("/api/v1/auth/register", body)).await;

        assert_eq!(status, StatusCode::ACCEPTED);
        let stored: (String, bool) = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT role, email_verified FROM users WHERE username = 'bob'",
                        [],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .unwrap())
            })
            .unwrap();
        assert_eq!(stored, ("member".to_string(), false));
    }

    #[tokio::test]
    async fn sign_up_errors_answer_json() {
        let temp = TempDatabase::open();
        temp.db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "alice")))
            .unwrap();
        open_sign_up(&temp);
        let app = core_app(temp.core_state(Mailer::Disabled));

        let cases = [
            (
                sign_up_body("bob", "ALICE@example.com"),
                StatusCode::CONFLICT,
                "email_taken",
            ),
            (
                sign_up_body("Alice", "bob@example.com"),
                StatusCode::CONFLICT,
                "username_taken",
            ),
            (
                sign_up_body("bob", "bob@example.com\r\nDATA"),
                StatusCode::BAD_REQUEST,
                "invalid_email",
            ),
            (
                sign_up_body("bo", "bob@example.com"),
                StatusCode::BAD_REQUEST,
                "invalid_username",
            ),
        ];
        for (body, expected_status, expected_key) in cases {
            let (status, _, body) = call(&app, post_json("/api/v1/auth/register", body)).await;
            assert_eq!(status, expected_status, "{expected_key}");
            assert_eq!(json(&body), serde_json::json!({ "error": expected_key }));
        }
    }

    #[tokio::test]
    async fn a_resend_answers_the_same_for_every_name_and_mails_only_an_unverified_account() {
        let temp = TempDatabase::open();
        temp.db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "bob")))
            .unwrap();
        let (mailer, sent) = Mailer::capture();
        let app = core_app(temp.core_state(mailer));

        let mut answers = Vec::new();
        for name in ["bob", "nobody"] {
            let (status, _, body) = call(
                &app,
                post_json(
                    "/api/v1/auth/verify_email/resend",
                    serde_json::json!({ "username_or_email": name }),
                ),
            )
            .await;
            answers.push((status, body));
        }
        assert_eq!(answers[0].0, StatusCode::ACCEPTED);
        assert_eq!(answers[0], answers[1], "the two answers must be identical");

        // The mail goes out in a background task; give it up to two seconds.
        for _ in 0..200 {
            if !sent.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].email, "bob@example.com");
    }

    #[tokio::test]
    async fn a_resend_without_email_configured_answers_503() {
        let (status, body) = core_answer(post_json(
            "/api/v1/auth/verify_email/resend",
            serde_json::json!({ "username_or_email": "bob" }),
        ))
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body, serde_json::json!({ "error": "email_not_configured" }));
    }

    /// The eight auth routes the pace applies to, each with a body its handler can't read: the
    /// pace counts the request before anything else is read.
    const PACED_ROUTES: [&str; 8] = [
        "/api/v1/auth/register",
        "/api/v1/auth/verify_email",
        "/api/v1/auth/verify_email/resend",
        "/api/v1/auth/login",
        "/api/v1/auth/login/totp",
        "/api/v1/auth/login/recovery_code",
        "/api/v1/auth/password_reset",
        "/api/v1/auth/password_reset/confirm",
    ];

    fn paced_app(temp: &TempDatabase) -> Router {
        core_app(CoreState {
            auth_limits: AuthLimits::new(AUTH_PACE),
            ..temp.core_state(Mailer::Disabled)
        })
    }

    async fn from(app: &Router, uri: &str, address: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
        let request = post_with_bearer(uri, "no-such-token");
        call(app, from_client(request, address)).await
    }

    #[tokio::test]
    async fn each_auth_route_takes_ten_requests_a_minute_from_a_client() {
        let temp = TempDatabase::open();
        let app = paced_app(&temp);

        for (host, uri) in PACED_ROUTES.iter().enumerate() {
            let address = format!("203.0.113.{}:5000", host + 1);
            for _ in 0..10 {
                let (status, _, _) = from(&app, uri, &address).await;
                assert_ne!(status, StatusCode::TOO_MANY_REQUESTS, "{uri}");
            }
            let (status, headers, body) = from(&app, uri, &address).await;
            assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{uri}");
            assert_eq!(headers.get("retry-after").unwrap(), "6", "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "too_many_attempts" })
            );
        }

        let (status, _, _) = from(&app, "/api/v1/auth/login", "198.51.100.1:5000").await;
        assert_ne!(
            status,
            StatusCode::TOO_MANY_REQUESTS,
            "another client is counted apart"
        );
        for uri in ["/api/v1/auth/refresh", "/api/v1/auth/logout"] {
            for _ in 0..20 {
                let (status, _, _) = from(&app, uri, "203.0.113.1:5000").await;
                assert_ne!(status, StatusCode::TOO_MANY_REQUESTS, "{uri} isn't paced");
            }
        }
    }

    #[tokio::test]
    async fn a_client_shares_its_ten_among_the_auth_routes() {
        let temp = TempDatabase::open();
        let app = paced_app(&temp);

        for uri in PACED_ROUTES.iter().chain(&PACED_ROUTES[..2]) {
            let (status, _, _) = from(&app, uri, "[2001:db8::1]:5000").await;
            assert_ne!(status, StatusCode::TOO_MANY_REQUESTS, "{uri}");
        }
        let (status, _, _) = from(&app, "/api/v1/auth/login", "[2001:db8::2]:5000").await;
        assert_eq!(
            status,
            StatusCode::TOO_MANY_REQUESTS,
            "the 11th, from another address in the same /64"
        );
    }

    #[tokio::test]
    async fn a_paced_request_without_a_client_address_is_a_logged_server_fault() {
        let temp = TempDatabase::open();
        let app = paced_app(&temp);

        let ((status, _, body), logged) =
            capture_logs_of(call(&app, post_with_bearer("/api/v1/auth/login", "x"))).await;

        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "internal_error" })
        );
        assert!(logged.contains("no client address"), "{logged}");
    }
}
