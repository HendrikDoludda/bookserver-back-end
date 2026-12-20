//! The state every handler can reach. A handler asks for just the part it needs —
//! `State<Arc<Database>>`, `State<Mailer>`, `State<MailSettings>`, `State<SetupCode>`,
//! `State<TotpCipher>`, `State<ProviderKeyCipher>`, `State<Covers>`, `State<ScanJobs>`,
//! `State<FolderWatch>`, `State<MetadataProviders>`, `State<MetadataJobs>` or the `AuthLimits`
//! `AuthPace` counts against — and the `FromRef` impls hand it over. `CoreState` holds the core's
//! parts, which every module's state builds on.

use std::sync::Arc;

use axum::extract::FromRef;

use crate::{
    db::Database,
    metadata::{metadata_jobs::MetadataJobs, provider_keys::ProviderKeyCipher, MetadataProviders},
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

/// The state of the core's and books' routes, which share one table until books has its own.
#[derive(Clone)]
pub struct AppState {
    pub core: CoreState,
    pub provider_keys: ProviderKeyCipher,
    pub metadata: MetadataProviders,
    pub metadata_jobs: MetadataJobs,
}

impl FromRef<AppState> for AuthLimits {
    fn from_ref(state: &AppState) -> Self {
        state.core.auth_limits.clone()
    }
}

impl FromRef<AppState> for Arc<Database> {
    fn from_ref(state: &AppState) -> Self {
        Arc::clone(&state.core.db)
    }
}

/// The mailer in effect as the request comes in: mail a request sends later goes out through it,
/// whatever an admin sets meanwhile.
impl FromRef<AppState> for Mailer {
    fn from_ref(state: &AppState) -> Self {
        state.core.mail.current()
    }
}

impl FromRef<AppState> for MailSettings {
    fn from_ref(state: &AppState) -> Self {
        state.core.mail.clone()
    }
}

impl FromRef<AppState> for SetupCode {
    fn from_ref(state: &AppState) -> Self {
        state.core.setup_code
    }
}

impl FromRef<AppState> for TotpCipher {
    fn from_ref(state: &AppState) -> Self {
        state.core.totp_cipher.clone()
    }
}

impl FromRef<AppState> for ProviderKeyCipher {
    fn from_ref(state: &AppState) -> Self {
        state.provider_keys.clone()
    }
}

impl FromRef<AppState> for Covers {
    fn from_ref(state: &AppState) -> Self {
        state.core.covers.clone()
    }
}

impl FromRef<AppState> for ScanJobs {
    fn from_ref(state: &AppState) -> Self {
        state.core.scans.clone()
    }
}

impl FromRef<AppState> for FolderWatch {
    fn from_ref(state: &AppState) -> Self {
        state.core.watch.clone()
    }
}

impl FromRef<AppState> for MetadataProviders {
    fn from_ref(state: &AppState) -> Self {
        state.metadata.clone()
    }
}

impl FromRef<AppState> for MetadataJobs {
    fn from_ref(state: &AppState) -> Self {
        state.metadata_jobs.clone()
    }
}
