use serde::{Deserialize, Serialize};

use crate::models::Role;

/// One account as an admin sees it — never the password hash. Times are unix seconds.
#[derive(Debug, Serialize)]
pub struct UserSummary {
    pub username: String,
    pub email: String,
    pub email_verified: bool,
    pub role: Role,
    pub created_at: i64,
    pub last_login: Option<i64>,
    /// Whether an admin disabled the account.
    pub disabled: bool,
    /// Whether two-factor authentication is on.
    pub two_factor: bool,
}

/// `POST /api/v1/users/{id}/password_reset_code`'s answer: a reset code to hand over, shown this
/// once, and when it stops working, in unix seconds.
#[derive(Debug, Serialize)]
pub struct HandedResetCode {
    pub code: String,
    pub expires_at: i64,
}

/// `POST /api/v1/invites`' answer: the invite's code, shown this once, and when it stops working,
/// in unix seconds. No `Debug`: it carries the code.
#[derive(Serialize)]
pub struct NewInvite {
    pub id: i64,
    pub code: String,
    pub expires_at: i64,
}

/// An invite nobody signed up with yet, as `GET /api/v1/invites` lists it — never its code.
/// `created_by` is the username of the admin who made it; times are unix seconds.
#[derive(Debug, Serialize)]
pub struct OpenInvite {
    pub id: i64,
    pub created_by: String,
    pub created_at: i64,
    pub expires_at: i64,
}

/// `GET` and `PUT /api/v1/settings/sign_up`: whether anyone may sign up, or only someone with an
/// invite.
#[derive(Debug, Serialize, Deserialize)]
pub struct SignUpSettings {
    pub open: bool,
}

/// `GET` and `PUT /api/v1/users/{id}/library_access`: whether the account sees every library, and
/// the ones it sees while it doesn't.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct LibraryAccess {
    pub all: bool,
    pub library_ids: Vec<i64>,
}

/// `PATCH /api/v1/users/{id}`: a field that is left out stays as it is.
#[derive(Debug, Deserialize)]
pub struct UserChanges {
    pub role: Option<Role>,
    pub email_verified: Option<bool>,
}
