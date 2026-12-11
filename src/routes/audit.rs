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
