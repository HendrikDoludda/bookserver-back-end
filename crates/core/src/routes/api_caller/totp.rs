//! The TOTP handlers: the 2FA settings, and the code step at login.

use std::{sync::Arc, time::SystemTime};

use axum::{
    body::Body,
    extract::State,
    http::{Response, StatusCode},
    Json,
};

use crate::{
    data_models::{
        authentication_model::LoginResponse,
        totp_model::{
            ConfirmTOTPRequest, DisableTOTPRequest, RecoveryCodeSignInRequest,
            RenewRecoveryCodesRequest, TOTPSignInRequest, TOTPStatus,
        },
    },
    db::Database,
    error_types::{AppErrors, AuthenticationError},
    models::LoginChallenge,
    routes::{
        audit::{self, LoginStep},
        totp_cipher::TotpCipher,
        totp_management::{
            begin_setup, confirm_setup, disable, finish_login, renew_recovery_codes, status,
            TypedCode,
        },
    },
};

use super::{
    extractors::{AuthPace, AuthSession, AuthTOTPLoginSession, ClientAddress, JsonBody},
    helpers::no_store,
};

/// `GET /api/v1/account/totp`
pub async fn totp_status(
    session: AuthSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<TOTPStatus>, AppErrors> {
    Ok(Json(status(db, session.0.user_id).await?))
}

/// `POST /api/v1/account/totp`: the answer carries the new secret.
pub async fn totp_start_set_up(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    State(cipher): State<TotpCipher>,
) -> Result<Response<Body>, AppErrors> {
    let setup = begin_setup(db, &cipher, session.0.user_id, SystemTime::now()).await?;
    Ok(no_store(Json(setup)))
}

/// `POST /api/v1/account/totp/confirm`: answers the recovery codes, shown only this once.
pub async fn finalize_totp_set_up(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    State(cipher): State<TotpCipher>,
    JsonBody(request): JsonBody<ConfirmTOTPRequest>,
) -> Result<Response<Body>, AppErrors> {
    let AuthSession(session) = session;
    let codes = confirm_setup(
        db,
        &cipher,
        session.user_id,
        session.session_id,
        request,
        SystemTime::now(),
    )
    .await?;
    Ok(no_store(Json(codes)))
}

/// `POST /api/v1/account/totp/disable`: ends every session of the user, this one too.
pub async fn disable_totp(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    State(cipher): State<TotpCipher>,
    JsonBody(request): JsonBody<DisableTOTPRequest>,
) -> Result<StatusCode, AppErrors> {
    disable(db, &cipher, session.0.user_id, request, SystemTime::now()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/account/totp/recovery_codes`: answers new recovery codes, shown only this once.
pub async fn renew_totp_recovery_codes(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    State(cipher): State<TotpCipher>,
    JsonBody(request): JsonBody<RenewRecoveryCodesRequest>,
) -> Result<Response<Body>, AppErrors> {
    let codes =
        renew_recovery_codes(db, &cipher, session.0.user_id, request, SystemTime::now()).await?;
    Ok(no_store(Json(codes)))
}

/// `POST /api/v1/auth/login/recovery_code` with the challenge token as Bearer: answers like
/// login.
pub async fn sign_in_totp_with_recovery_code(
    _pace: AuthPace,
    challenge: AuthTOTPLoginSession,
    State(db): State<Arc<Database>>,
    State(cipher): State<TotpCipher>,
    client: ClientAddress,
    JsonBody(request): JsonBody<RecoveryCodeSignInRequest>,
) -> Result<Response<Body>, AppErrors> {
    let code = TypedCode::Recovery(request.code);
    code_step(db, &cipher, challenge.0, code, &client).await
}

/// `POST /api/v1/auth/login/totp` with the challenge token as Bearer: answers like login.
pub async fn sign_in_totp(
    _pace: AuthPace,
    challenge: AuthTOTPLoginSession,
    State(db): State<Arc<Database>>,
    State(cipher): State<TotpCipher>,
    client: ClientAddress,
    JsonBody(request): JsonBody<TOTPSignInRequest>,
) -> Result<Response<Body>, AppErrors> {
    let code = TypedCode::Authenticator(request.code);
    code_step(db, &cipher, challenge.0, code, &client).await
}

/// The login's code step; a wrong code goes into the audit log.
async fn code_step(
    db: Arc<Database>,
    cipher: &TotpCipher,
    challenge: LoginChallenge,
    code: TypedCode,
    client: &ClientAddress,
) -> Result<Response<Body>, AppErrors> {
    let user_id = challenge.user_id;
    let tokens = finish_login(db, cipher, challenge, code, SystemTime::now())
        .await
        .inspect_err(|error| {
            if let AppErrors::Authentication(AuthenticationError::InvalidValidationCode) = error {
                audit::login_failed(Some(user_id), LoginStep::Code, client);
            }
        })?;
    Ok(no_store(Json(LoginResponse::Ok(tokens))))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use crate::{
        routes::email_helper::Mailer,
        test_support::{add_session, authorized, call, insert_user, json, unix_now, TempDatabase},
    };

    use crate::routes::api_routes::core_app;
    use crate::test_support::{
        add_alice_with_password, challenge_token, enroll_over_http, guarded, log_in_as_alice,
        post_json,
    };

    #[tokio::test]
    async fn the_code_steps_need_a_live_challenge() {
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
        let body = serde_json::json!({ "code": "123456" });

        for uri in [
            "/api/v1/auth/login/totp",
            "/api/v1/auth/login/recovery_code",
        ] {
            for token in [None, Some("unknown"), Some("session-1")] {
                let request = match token {
                    Some(token) => authorized("POST", uri, token, Some(body.clone())),
                    None => post_json(uri, body.clone()),
                };
                let (status, _, answer) = call(&app, request).await;
                assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri} {token:?}");
                assert_eq!(
                    json(&answer),
                    serde_json::json!({ "error": "unauthorized" })
                );
            }
        }
    }

    #[tokio::test]
    async fn logging_in_with_2fa_and_turning_it_off_over_http() {
        let temp = TempDatabase::open();
        add_alice_with_password(&temp).await;
        let app = core_app(temp.core_state(Mailer::Disabled));
        let (_, _, body) = call(&app, log_in_as_alice()).await;
        let setup_session = json(&body)["session_token"].as_str().unwrap().to_string();
        let (authenticator, recovery_codes) = enroll_over_http(&app, &setup_session).await;

        let challenge = challenge_token(&app).await;
        let (status, _, _) = call(&app, guarded(Some(&format!("Bearer {challenge}")))).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "a challenge token is no session"
        );
        // The confirm above used the current time step, so this sends the next one; the check
        // accepts one step of clock drift.
        let next_step = authenticator.generate(unix_now() as u64 + 30).to_string();
        let (status, headers, body) = call(
            &app,
            authorized(
                "POST",
                "/api/v1/auth/login/totp",
                &challenge,
                Some(serde_json::json!({ "code": next_step })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        assert_eq!(json(&body)["status"], "ok");
        let session = json(&body)["session_token"].as_str().unwrap().to_string();
        let (status, _, _) = call(&app, guarded(Some(&format!("Bearer {session}")))).await;
        assert_eq!(status, StatusCode::OK);

        let challenge = challenge_token(&app).await;
        let (status, headers, body) = call(
            &app,
            authorized(
                "POST",
                "/api/v1/auth/login/recovery_code",
                &challenge,
                Some(serde_json::json!({ "code": recovery_codes[0] })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        assert_eq!(json(&body)["status"], "ok");

        let turn_off = serde_json::json!({
            "password": "correct horse battery",
            "code": recovery_codes[1],
        });
        let (status, _, _) = call(
            &app,
            authorized(
                "POST",
                "/api/v1/account/totp/disable",
                &session,
                Some(turn_off),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _, _) = call(&app, guarded(Some(&format!("Bearer {session}")))).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "every session ended");
        let (_, _, body) = call(&app, log_in_as_alice()).await;
        assert_eq!(json(&body)["status"], "ok", "no code step any more");
    }

    #[tokio::test]
    async fn renewing_the_recovery_codes_over_http() {
        let temp = TempDatabase::open();
        add_alice_with_password(&temp).await;
        let app = core_app(temp.core_state(Mailer::Disabled));
        let (_, _, body) = call(&app, log_in_as_alice()).await;
        let session = json(&body)["session_token"].as_str().unwrap().to_string();
        let (authenticator, old_codes) = enroll_over_http(&app, &session).await;

        // The confirm used the current time step, so this sends the next one.
        let renewal = serde_json::json!({
            "password": "correct horse battery",
            "code": authenticator.generate(unix_now() as u64 + 30).to_string(),
        });
        let (status, headers, body) = call(
            &app,
            authorized(
                "POST",
                "/api/v1/account/totp/recovery_codes",
                &session,
                Some(renewal),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        let new_codes: Vec<String> =
            serde_json::from_value(json(&body)["recovery_codes"].clone()).unwrap();
        assert_eq!(new_codes.len(), 10);

        let challenge = challenge_token(&app).await;
        let with_code = |code: &str| {
            authorized(
                "POST",
                "/api/v1/auth/login/recovery_code",
                &challenge,
                Some(serde_json::json!({ "code": code })),
            )
        };
        let (status, _, body) = call(&app, with_code(&old_codes[0])).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "an old code");
        assert_eq!(
            json(&body),
            serde_json::json!({ "error": "invalid_or_expired_code" })
        );
        let (status, _, body) = call(&app, with_code(&new_codes[0])).await;
        assert_eq!(status, StatusCode::OK, "a new code");
        assert_eq!(json(&body)["status"], "ok");
    }

    #[tokio::test]
    async fn setting_up_2fa_over_http() {
        let temp = TempDatabase::open();
        add_alice_with_password(&temp).await;
        let app = core_app(temp.core_state(Mailer::Disabled));
        let log_in = log_in_as_alice;
        let (_, _, body) = call(&app, log_in()).await;
        let session = json(&body)["session_token"].as_str().unwrap().to_string();
        let (_, _, body) = call(&app, log_in()).await;
        let other_device = json(&body)["session_token"].as_str().unwrap().to_string();
        let status_of_2fa = || authorized("GET", "/api/v1/account/totp", &session, None);

        let (status, _, body) = call(&app, status_of_2fa()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!({ "enabled": false, "recovery_codes_left": 0 })
        );

        let (status, headers, body) = call(
            &app,
            authorized("POST", "/api/v1/account/totp", &session, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        let setup = json(&body);
        assert!(setup["otpauth_url"]
            .as_str()
            .unwrap()
            .starts_with("otpauth://totp/Bookserver:alice?secret="));
        let authenticator = totp_rs::Builder::new()
            .with_secret(
                totp_rs::Secret::try_from_base32(setup["secret_base32"].as_str().unwrap()).unwrap(),
            )
            .build()
            .unwrap();

        let confirmation = serde_json::json!({
            "code": authenticator.generate_current().to_string(),
            "password": "correct horse battery",
        });
        let (status, headers, body) = call(
            &app,
            authorized(
                "POST",
                "/api/v1/account/totp/confirm",
                &session,
                Some(confirmation),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get("cache-control").unwrap(), "no-store");
        assert_eq!(json(&body)["recovery_codes"].as_array().unwrap().len(), 10);

        let (status, _, _) = call(&app, guarded(Some(&format!("Bearer {other_device}")))).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "the other device's session ended"
        );
        let (_, _, body) = call(&app, status_of_2fa()).await;
        assert_eq!(
            json(&body),
            serde_json::json!({ "enabled": true, "recovery_codes_left": 10 })
        );
        let (status, _, body) = call(&app, log_in()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body)["status"], "totp_required");
    }
}
