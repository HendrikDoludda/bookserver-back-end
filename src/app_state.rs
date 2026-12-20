//! The core's state, which every module's state builds on. A core handler asks for just the part
//! it needs — `State<Arc<Database>>`, `State<Mailer>`, `State<MailSettings>`, `State<SetupCode>`,
//! `State<TotpCipher>`, `State<Covers>`, `State<ScanJobs>`, `State<FolderWatch>` or the
//! `AuthLimits` `AuthPace` counts against — and the `FromRef` impls hand it over.

use std::sync::Arc;

use axum::extract::FromRef;

use crate::{
    db::Database,
    routes::{
        email_helper::Mailer, email_settings::MailSettings, rate_limit::AuthLimits,
        registration::SetupCode, totp_cipher::TotpCipher,
    },
    scanner::{cover_image_retriever::Covers, folder_watch::FolderWatch, scan_jobs::ScanJobs},
};

/// The core's parts of the state, the same for every module.
#[derive(Clone)]
pub struct CoreState {
    pub db: Arc<Database>,
    pub mail: MailSettings,
    pub setup_code: SetupCode,
    pub totp_cipher: TotpCipher,
    pub covers: Covers,
    pub scans: ScanJobs,
    pub watch: FolderWatch,
    pub auth_limits: AuthLimits,
}

impl FromRef<CoreState> for AuthLimits {
    fn from_ref(state: &CoreState) -> Self {
        state.auth_limits.clone()
    }
}

impl FromRef<CoreState> for Arc<Database> {
    fn from_ref(state: &CoreState) -> Self {
        Arc::clone(&state.db)
    }
}

/// The mailer in effect as the request comes in: mail a request sends later goes out through it,
/// whatever an admin sets meanwhile.
impl FromRef<CoreState> for Mailer {
    fn from_ref(state: &CoreState) -> Self {
        state.mail.current()
    }
}

impl FromRef<CoreState> for MailSettings {
    fn from_ref(state: &CoreState) -> Self {
        state.mail.clone()
    }
}

impl FromRef<CoreState> for SetupCode {
    fn from_ref(state: &CoreState) -> Self {
        state.setup_code
    }
}

impl FromRef<CoreState> for TotpCipher {
    fn from_ref(state: &CoreState) -> Self {
        state.totp_cipher.clone()
    }
}

impl FromRef<CoreState> for Covers {
    fn from_ref(state: &CoreState) -> Self {
        state.covers.clone()
    }
}

impl FromRef<CoreState> for ScanJobs {
    fn from_ref(state: &CoreState) -> Self {
        state.scans.clone()
    }
}

impl FromRef<CoreState> for FolderWatch {
    fn from_ref(state: &CoreState) -> Self {
        state.watch.clone()
    }
}
