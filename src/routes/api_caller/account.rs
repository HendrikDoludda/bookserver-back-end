//! The account handlers: a user's own account, and the changes they make to it.

use std::{sync::Arc, time::SystemTime};

use axum::{extract::State, http::StatusCode, Json};

use crate::{
    data_models::{
        authentication_model::{
            ChangeEmailRequest, ChangePasswordRequest, ChangeUserNameRequest,
            ConfirmEmailChangeRequest, DeviceSession,
        },
        users_model::UserSummary,
    },
    db::Database,
    error_types::AppErrors,
    models::WithId,
    routes::{
        account_management::{self, ChangeNotice, EmailChangeRequested},
        account_sessions, audit,
        email_helper::Mailer,
    },
};

use super::extractors::{AuthSession, ClientAddress, JsonBody, PathParams};

/// `GET /api/v1/account`: the signed-in user's own account, with their role.
pub async fn get_account(
    AuthSession(session): AuthSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<WithId<UserSummary>>, AppErrors> {
    Ok(Json(
        account_management::own_account(db, session.user_id).await?,
    ))
}

/// `GET /api/v1/account/sessions`: the devices the user is signed in on, this one marked.
pub async fn list_sessions(
    AuthSession(session): AuthSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<WithId<DeviceSession>>>, AppErrors> {
    Ok(Json(
        account_sessions::own_sessions(db, session.user_id, session.session_id, SystemTime::now())
            .await?,
    ))
}

/// `DELETE /api/v1/account/sessions/{id}`: signs one of the user's devices out.
pub async fn end_device_session(
    AuthSession(session): AuthSession,
    State(db): State<Arc<Database>>,
    client: ClientAddress,
    PathParams(session_id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    account_sessions::end_own_session(db, session.user_id, session_id).await?;
    audit::device_signed_out(session.user_id, session_id, &client);
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/v1/account/password`: ends the user's other sessions; this one stays. A notice goes
/// to the account's address in the background.
pub async fn change_password(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    State(mailer): State<Mailer>,
    client: ClientAddress,
    JsonBody(request): JsonBody<ChangePasswordRequest>,
) -> Result<StatusCode, AppErrors> {
    let AuthSession(session) = session;
    account_management::change_password(
        Arc::clone(&db),
        session.user_id,
        session.session_id,
        request,
        SystemTime::now(),
    )
    .await?;
    audit::password_changed(session.user_id, &client);
    tokio::spawn(account_management::send_change_notice(
        db,
        mailer,
        session.user_id,
        ChangeNotice::PasswordChanged,
    ));
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/v1/account/username`
pub async fn change_username(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    JsonBody(request): JsonBody<ChangeUserNameRequest>,
) -> Result<StatusCode, AppErrors> {
    account_management::change_username(db, session.0.user_id, request).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/v1/account/email`: 202 while a code goes to the new address in the background, or
/// 204 when email is off and the address changed at once.
pub async fn change_email(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    State(mailer): State<Mailer>,
    JsonBody(request): JsonBody<ChangeEmailRequest>,
) -> Result<StatusCode, AppErrors> {
    let user_id = session.0.user_id;
    let now = SystemTime::now();
    let requested =
        account_management::request_email_change(Arc::clone(&db), &mailer, user_id, request, now)
            .await?;
    match requested {
        EmailChangeRequested::Applied => Ok(StatusCode::NO_CONTENT),
        EmailChangeRequested::AwaitsCode { new_email } => {
            tokio::spawn(account_management::send_email_change_code(
                db, mailer, user_id, new_email, now,
            ));
            Ok(StatusCode::ACCEPTED)
        }
    }
}

/// `POST /api/v1/account/email/confirm`: a notice goes to the old address in the background.
pub async fn confirm_email_change(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    State(mailer): State<Mailer>,
    JsonBody(request): JsonBody<ConfirmEmailChangeRequest>,
) -> Result<StatusCode, AppErrors> {
    let user_id = session.0.user_id;
    let change = account_management::confirm_email_change(
        Arc::clone(&db),
        user_id,
        request,
        SystemTime::now(),
    )
    .await?;
    tokio::spawn(account_management::send_change_notice(
        db,
        mailer,
        user_id,
        ChangeNotice::EmailChanged(change),
    ));
    Ok(StatusCode::NO_CONTENT)
}
