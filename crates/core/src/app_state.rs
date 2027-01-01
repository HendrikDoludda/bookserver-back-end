//! The core's state, which every module's state builds on. A core handler asks for just the part
//! it needs — `State<Arc<Database>>`, `State<Mailer>`, `State<MailSettings>`, `State<SetupCode>`,
//! `State<TotpCipher>`, `State<Covers>`, `State<ScanJobs>`, `State<FolderWatch>`, `State<Modules>`,
//! `State<ModuleSwitches>`, `State<Contact>`, `State<ProviderKeyCipher>` or the `AuthLimits` `AuthPace` counts against — and
//! the `FromRef` impls hand it over.

use std::sync::Arc;

use axum::extract::FromRef;

use crate::{
    db::Database,
    modules::{ModuleSwitches, Modules},
    providers::{contact::Contact, keys::ProviderKeyCipher},
    routes::{
        email_helper::Mailer, email_settings::MailSettings, rate_limit::AuthLimits,
        registration::SetupCode, totp_cipher::TotpCipher, uploads::Readers,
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
    /// The modules the server was built with.
    pub modules: Modules,
    pub switches: ModuleSwitches,
    /// The contact the providers that ask for one are told, shared with every module's.
    pub contact: Contact,
    /// Seals the keys an admin gives the providers that answer only with one.
    pub provider_keys: ProviderKeyCipher,
}

impl FromRef<CoreState> for ProviderKeyCipher {
    fn from_ref(state: &CoreState) -> Self {
        state.provider_keys.clone()
    }
}

impl FromRef<CoreState> for Contact {
    fn from_ref(state: &CoreState) -> Self {
        state.contact.clone()
    }
}

impl FromRef<CoreState> for ModuleSwitches {
    fn from_ref(state: &CoreState) -> Self {
        state.switches.clone()
    }
}

impl FromRef<CoreState> for Readers {
    fn from_ref(state: &CoreState) -> Self {
        Readers {
            modules: state.modules.clone(),
            switches: state.switches.clone(),
        }
    }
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

impl FromRef<CoreState> for Modules {
    fn from_ref(state: &CoreState) -> Self {
        state.modules.clone()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::{extract::State, http::StatusCode, routing::get, Router};

    use super::*;
    use crate::{
        models::LibraryType,
        modules::{Module, ModuleId},
        test_support::{bare, call, TempDatabase},
    };

    struct Named(ModuleId);

    impl Module for Named {
        fn id(&self) -> ModuleId {
            self.0
        }

        fn library_types(&self) -> &'static [LibraryType] {
            &[]
        }
    }

    #[tokio::test]
    async fn a_core_handler_is_handed_the_modules_of_the_core_state() {
        let temp = TempDatabase::open();
        let core = CoreState {
            modules: Modules::new(vec![
                Arc::new(Named(ModuleId::Music)),
                Arc::new(Named(ModuleId::Video)),
            ])
            .unwrap(),
            ..temp.core_state(Mailer::Disabled)
        };
        let ids = |State(modules): State<Modules>| async move {
            let ids: Vec<&str> = modules.iter().map(|module| module.id().as_str()).collect();
            ids.join(",")
        };
        let app = Router::new().route("/modules", get(ids)).with_state(core);

        let (status, _, body) = call(&app, bare("GET", "/modules")).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, b"music,video");
    }
}
