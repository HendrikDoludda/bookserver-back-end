//! The admin's invites, and the switch that opens sign-up to everyone.

use std::{sync::Arc, time::SystemTime};

use axum::{
    body::Body,
    extract::State,
    http::{Response, StatusCode},
    Json,
};

use crate::{
    data_models::users_model::{OpenInvite, SignUpSettings},
    db::Database,
    error_types::AppErrors,
    routes::invites::{
        create_invite, open_invites, set_sign_up_settings, sign_up_settings, withdraw_invite,
    },
};

use super::{
    extractors::{AdminSession, JsonBody, PathParams},
    helpers::no_store,
};

/// `POST /api/v1/invites`: 201 with a new invite; its code is in this answer only.
pub async fn add_invite(
    AdminSession(admin): AdminSession,
    State(db): State<Arc<Database>>,
) -> Result<Response<Body>, AppErrors> {
    let invite = create_invite(db, admin.user_id, SystemTime::now()).await?;
    Ok(no_store((StatusCode::CREATED, Json(invite))))
}

/// `GET /api/v1/invites`: the invites nobody signed up with yet and still within their time,
/// newest first, without their codes.
pub async fn list_invites(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<OpenInvite>>, AppErrors> {
    Ok(Json(open_invites(db, SystemTime::now()).await?))
}

/// `DELETE /api/v1/invites/{id}`: 204; 404 `invite_not_found` once it was used or is gone.
pub async fn remove_invite(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(invite_id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    withdraw_invite(db, invite_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/settings/sign_up`: `{"open"}`, whether anyone may sign up.
pub async fn get_sign_up_settings(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<SignUpSettings>, AppErrors> {
    Ok(Json(sign_up_settings(db).await?))
}

/// `PUT /api/v1/settings/sign_up` with `{"open"}`: answers the settings now.
pub async fn replace_sign_up_settings(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    JsonBody(settings): JsonBody<SignUpSettings>,
) -> Result<Json<SignUpSettings>, AppErrors> {
    Ok(Json(set_sign_up_settings(db, settings).await?))
}
