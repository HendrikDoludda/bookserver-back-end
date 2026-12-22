//! The providers as an admin manages them: the list, with whether each takes a key and has one,
//! and setting or removing a provider's key. The contact they name is the core's
//! (`bookserver_core::routes::api_caller::metadata_contact`).

use std::{sync::Arc, time::SystemTime};

use crate::{
    book_errors::MetadataError,
    data_models::metadata_model::ProviderSummary,
    database_related_scripts::db_metadata,
    metadata::{
        provider_keys::{ProviderKey, ProviderKeyCipher},
        provider_list, MetadataProvider,
    },
};
use bookserver_core::{
    db::{convert_system_time_to_unix_time, Database},
    error_types::AppErrors,
};

/// Every provider, the most specialised first, with the library types it may describe, whether it
/// takes a key and whether one is set.
pub async fn summaries(db: Arc<Database>) -> Result<Vec<ProviderSummary>, AppErrors> {
    let with_keys = db
        .read(|conn| Ok(db_metadata::providers_with_keys(conn)?))
        .await?;
    Ok(provider_list()
        .into_iter()
        .map(|(name, library_types)| ProviderSummary {
            name,
            library_types,
            needs_key: name.needs_key(),
            key_set: with_keys.contains(&name),
        })
        .collect())
}

/// `given` — once it can be a key — as the key of the provider `name`, in place of any key before,
/// set at `now`. Refused with `NoKeyedProvider` for a name no provider that takes a key has, and
/// `InvalidProviderKey` for a key that can't be one.
pub async fn set_key(
    db: Arc<Database>,
    cipher: &ProviderKeyCipher,
    name: &str,
    given: &str,
    now: SystemTime,
) -> Result<(), AppErrors> {
    let provider = keyed_provider(name)?;
    let sealed = cipher.seal(provider, &ProviderKey::new(given)?)?;
    let now = convert_system_time_to_unix_time(now);
    db.transact(move |conn| Ok(db_metadata::keep_key(conn, provider, &sealed, now)?))
        .await?;
    tracing::info!("{} has a new key", provider.as_str());
    Ok(())
}

/// The provider `name`'s key removed, if it has one; refused with `NoKeyedProvider` for a name no
/// provider that takes a key has.
pub async fn remove_key(db: Arc<Database>, name: &str) -> Result<(), AppErrors> {
    let provider = keyed_provider(name)?;
    db.transact(move |conn| Ok(db_metadata::forget_key(conn, provider)?))
        .await?;
    tracing::info!("{} has no key any more", provider.as_str());
    Ok(())
}

fn keyed_provider(name: &str) -> Result<MetadataProvider, MetadataError> {
    MetadataProvider::from_name(name)
        .filter(|provider| provider.needs_key())
        .ok_or(MetadataError::NoKeyedProvider)
}
