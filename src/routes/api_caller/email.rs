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
