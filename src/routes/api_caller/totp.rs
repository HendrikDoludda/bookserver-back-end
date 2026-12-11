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
