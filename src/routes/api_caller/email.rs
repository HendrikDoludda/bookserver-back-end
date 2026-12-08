//! The email handlers: the mail settings an admin sets in the app.

use std::{sync::Arc, time::SystemTime};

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
