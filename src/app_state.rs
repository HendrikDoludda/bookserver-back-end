//! The state every handler can reach. A handler asks for just the part it needs —
//! `State<Arc<Database>>`, `State<Mailer>`, `State<MailSettings>`, `State<SetupCode>`,
//! `State<TotpCipher>`, `State<ProviderKeyCipher>`, `State<Covers>`, `State<ScanJobs>`,
//! `State<FolderWatch>`, `State<MetadataProviders>`, `State<MetadataJobs>`, `State<WatchRooms>` or
//! the `AuthLimits` `AuthPace` counts against — and the `FromRef` impls hand it over.

use std::sync::Arc;

use axum::extract::FromRef;

use crate::{
    db::Database,
    metadata::{metadata_jobs::MetadataJobs, provider_keys::ProviderKeyCipher, MetadataProviders},
    routes::{
        email_helper::Mailer, email_settings::MailSettings, rate_limit::AuthLimits,
        registration::SetupCode, totp_cipher::TotpCipher, watch_rooms::WatchRooms,
    },
    scanner::{cover_image_retriever::Covers, folder_watch::FolderWatch, scan_jobs::ScanJobs},
};

#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Database>,
    pub mail: MailSettings,
    pub setup_code: SetupCode,
    pub totp_cipher: TotpCipher,
    pub provider_keys: ProviderKeyCipher,
    pub covers: Covers,
    pub scans: ScanJobs,
    pub watch: FolderWatch,
    pub metadata: MetadataProviders,
    pub metadata_jobs: MetadataJobs,
    pub auth_limits: AuthLimits,
    pub watch_rooms: WatchRooms,
}

impl FromRef<AppState> for WatchRooms {
    fn from_ref(state: &AppState) -> Self {
        state.watch_rooms.clone()
    }
}

impl FromRef<AppState> for AuthLimits {
    fn from_ref(state: &AppState) -> Self {
        state.auth_limits.clone()
    }
}

impl FromRef<AppState> for Arc<Database> {
    fn from_ref(state: &AppState) -> Self {
        Arc::clone(&state.db)
    }
}

/// The mailer in effect as the request comes in: mail a request sends later goes out through it,
/// whatever an admin sets meanwhile.
impl FromRef<AppState> for Mailer {
    fn from_ref(state: &AppState) -> Self {
        state.mail.current()
    }
}

impl FromRef<AppState> for MailSettings {
    fn from_ref(state: &AppState) -> Self {
        state.mail.clone()
    }
}

impl FromRef<AppState> for SetupCode {
    fn from_ref(state: &AppState) -> Self {
        state.setup_code
    }
}

impl FromRef<AppState> for TotpCipher {
    fn from_ref(state: &AppState) -> Self {
        state.totp_cipher.clone()
    }
}

impl FromRef<AppState> for ProviderKeyCipher {
    fn from_ref(state: &AppState) -> Self {
        state.provider_keys.clone()
    }
}

impl FromRef<AppState> for Covers {
    fn from_ref(state: &AppState) -> Self {
        state.covers.clone()
    }
}

impl FromRef<AppState> for ScanJobs {
    fn from_ref(state: &AppState) -> Self {
        state.scans.clone()
    }
}

impl FromRef<AppState> for FolderWatch {
    fn from_ref(state: &AppState) -> Self {
        state.watch.clone()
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
