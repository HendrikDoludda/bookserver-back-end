//! The admin's user management.

use std::{sync::Arc, time::SystemTime};

use axum::{
    body::Body,
    extract::State,
    http::{Response, StatusCode},
    Json,
};

use crate::{
    data_models::users_model::{UserChanges, UserSummary},
    db::Database,
    error_types::AppErrors,
    models::WithId,
    routes::{
        account_management::{send_change_notice, ChangeNotice},
        audit,
        email_helper::Mailer,
        user_management::{
            all_users, change_user, delete_user, hand_out_reset_code, remove_two_factor,
            set_disabled,
        },
    },
};

use super::{
    extractors::{AdminSession, ClientAddress, JsonBody, PathParams},
    helpers::no_store,
};

/// `GET /api/v1/users`
pub async fn list_users(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<WithId<UserSummary>>>, AppErrors> {
    Ok(Json(all_users(db).await?))
}

/// `PATCH /api/v1/users/{id}` with `{"role"?, "email_verified"?}`: answers the changed user.
pub async fn update_user(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(user_id): PathParams<i64>,
    JsonBody(changes): JsonBody<UserChanges>,
) -> Result<Json<WithId<UserSummary>>, AppErrors> {
    Ok(Json(change_user(db, user_id, changes).await?))
}

/// `PUT /api/v1/users/{id}/disabled`: the account is disabled and signed out everywhere; answers
/// it.
pub async fn disable_user(
    AdminSession(admin): AdminSession,
    State(db): State<Arc<Database>>,
    client: ClientAddress,
    PathParams(user_id): PathParams<i64>,
) -> Result<Json<WithId<UserSummary>>, AppErrors> {
    let user = set_disabled(db, admin.user_id, user_id, true, SystemTime::now()).await?;
    audit::account_disabled(admin.user_id, user_id, &client);
    Ok(Json(user))
}

/// `DELETE /api/v1/users/{id}/disabled`: the account works again; answers it.
pub async fn enable_user(
    AdminSession(admin): AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(user_id): PathParams<i64>,
) -> Result<Json<WithId<UserSummary>>, AppErrors> {
    Ok(Json(
        set_disabled(db, admin.user_id, user_id, false, SystemTime::now()).await?,
    ))
}

/// `DELETE /api/v1/users/{id}`: the account is gone, with everything that hangs on it.
pub async fn remove_user(
    AdminSession(admin): AdminSession,
    State(db): State<Arc<Database>>,
    client: ClientAddress,
    PathParams(user_id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    delete_user(db, admin.user_id, user_id).await?;
    audit::account_deleted(admin.user_id, user_id, &client);
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/users/{id}/password_reset_code`: a reset code for the admin to hand over, and
/// when it stops working.
pub async fn create_reset_code(
    AdminSession(admin): AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(user_id): PathParams<i64>,
) -> Result<Response<Body>, AppErrors> {
    let code = hand_out_reset_code(db, admin.user_id, user_id, SystemTime::now()).await?;
    Ok(no_store(Json(code)))
}

/// `DELETE /api/v1/users/{id}/two_factor`: two-factor authentication is off; answers the account.
/// When it was on, a notice goes to the account's address in the background.
pub async fn turn_off_two_factor(
    AdminSession(admin): AdminSession,
    State(db): State<Arc<Database>>,
    State(mailer): State<Mailer>,
    client: ClientAddress,
    PathParams(user_id): PathParams<i64>,
) -> Result<Json<WithId<UserSummary>>, AppErrors> {
    let (user, was_on) = remove_two_factor(Arc::clone(&db), admin.user_id, user_id).await?;
    audit::two_factor_removed(admin.user_id, user_id, was_on, &client);
    if was_on {
        tokio::spawn(send_change_notice(
            db,
            mailer,
            user_id,
            ChangeNotice::TwoFactorRemoved,
        ));
    }
    Ok(Json(user))
}
