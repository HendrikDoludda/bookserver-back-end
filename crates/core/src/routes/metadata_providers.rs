//! The providers as an admin manages them, whichever module asks them: the list, with whether each
//! takes a key and has one, and setting or removing a provider's key. The contact they name is set
//! in `api_caller::metadata_contact`.

use std::{sync::Arc, time::SystemTime};

use crate::{
    data_models::provider_model::ProviderSummary,
    database_related_scripts::db_providers,
    db::{convert_system_time_to_unix_time, Database},
    error_types::AppErrors,
    modules::{ModuleSwitches, Modules},
    providers::{
        keys::{KeyError, ProviderKey, ProviderKeyCipher},
        OfferedProvider,
    },
};

/// The providers of every module that is on, in the registry's order, each module's most
/// specialised first.
fn offered<'a>(
    modules: &'a Modules,
    switches: &'a ModuleSwitches,
) -> impl Iterator<Item = OfferedProvider> + 'a {
    modules
        .iter()
        .filter(|module| switches.is_on(module.id()))
        .flat_map(|module| module.metadata_providers())
}

/// Every provider of the modules that are on, with the library types it may describe, whether it
/// takes a key and whether one is set.
pub async fn summaries(
    db: Arc<Database>,
    modules: &Modules,
    switches: &ModuleSwitches,
) -> Result<Vec<ProviderSummary>, AppErrors> {
    let with_keys = db
        .read(|conn| Ok(db_providers::providers_with_keys(conn)?))
        .await?;
    Ok(offered(modules, switches)
        .map(|provider| ProviderSummary {
            key_set: with_keys.contains(provider.name),
            name: provider.name,
            library_types: provider.library_types,
            needs_key: provider.needs_key,
        })
        .collect())
}

/// `given` — once it can be a key — as the key of `provider`, in place of any key before, set at
/// `now`. Refused with `Invalid` for a key that can't be one.
pub async fn set_key(
    db: Arc<Database>,
    cipher: &ProviderKeyCipher,
    provider: &'static str,
    given: &str,
    now: SystemTime,
) -> Result<(), AppErrors> {
    let sealed = cipher.seal(provider, &ProviderKey::new(given)?)?;
    let now = convert_system_time_to_unix_time(now);
    db.transact(move |conn| Ok(db_providers::keep_key(conn, provider, &sealed, now)?))
        .await?;
    tracing::info!("{provider} has a new key");
    Ok(())
}

/// `provider`'s key removed, if it has one.
pub async fn remove_key(db: Arc<Database>, provider: &'static str) -> Result<(), AppErrors> {
    db.transact(move |conn| Ok(db_providers::forget_key(conn, provider)?))
        .await?;
    tracing::info!("{provider} has no key any more");
    Ok(())
}

/// The name of the provider called `name` of a module that is on, when it takes a key; else
/// `NoKeyedProvider`.
pub fn keyed_provider(
    modules: &Modules,
    switches: &ModuleSwitches,
    name: &str,
) -> Result<&'static str, KeyError> {
    offered(modules, switches)
        .find(|provider| provider.needs_key && provider.name == name)
        .map(|provider| provider.name)
        .ok_or(KeyError::NoKeyedProvider)
}
