//! Every provider's answers, kept 30 days in `metadata_cache` under the provider's name and what
//! was asked, so the same lookup isn't sent twice.

use std::{future::Future, sync::Arc, time::SystemTime};

use serde::{de::DeserializeOwned, Serialize};

use crate::{
    database_related_scripts::db_providers,
    db::{convert_system_time_to_unix_time, Database},
    error_types::AppErrors,
};

/// Whether a lookup may be answered from what its provider answered within the last 30 days.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// A kept answer is used; the provider is asked only when there is none.
    Use,
    /// The provider is asked, and its answer replaces the kept one.
    Refresh,
}

/// The answer `provider` gave to `key` within 30 days before `now`, when `kept` allows; else
/// `ask`'s, which is kept. A failure isn't kept, so the next lookup asks again.
pub async fn cached<T, E>(
    db: &Arc<Database>,
    provider: &'static str,
    key: String,
    now: SystemTime,
    kept: Kept,
    ask: impl Future<Output = Result<T, E>>,
) -> Result<T, AppErrors>
where
    T: Serialize + DeserializeOwned,
    E: Into<AppErrors>,
{
    Ok(kept_or_asked(db, provider, key, now, kept, ask).await?.0)
}

/// As [`cached`], with whether the provider was asked: `false` for a kept answer.
pub async fn kept_or_asked<T, E>(
    db: &Arc<Database>,
    provider: &'static str,
    key: String,
    now: SystemTime,
    kept: Kept,
    ask: impl Future<Output = Result<T, E>>,
) -> Result<(T, bool), AppErrors>
where
    T: Serialize + DeserializeOwned,
    E: Into<AppErrors>,
{
    let now = convert_system_time_to_unix_time(now);
    let read_key = key.clone();
    let kept = match kept {
        Kept::Use => {
            Arc::clone(db)
                .read(move |conn| Ok(db_providers::fresh(conn, provider, &read_key, now)?))
                .await?
        }
        Kept::Refresh => None,
    };
    if let Some(json) = kept {
        match serde_json::from_str(&json) {
            Ok(answer) => return Ok((answer, false)),
            // Kept by an older version, whose answers had another shape.
            Err(err) => tracing::warn!(
                "The kept answer to {key} can't be read, so it is asked again: {err}"
            ),
        }
    }

    let answer = ask.await.map_err(Into::into)?;
    match serde_json::to_string(&answer) {
        Ok(json) => {
            Arc::clone(db)
                .transact(move |conn| Ok(db_providers::keep(conn, provider, &key, &json, now)?))
                .await?
        }
        Err(err) => tracing::error!("The answer to {key} can't be kept: {err}"),
    }
    Ok((answer, true))
}

/// Deletes every answer no provider's lookup may use any more at `now`; answers how many.
pub async fn delete_expired(db: &Arc<Database>, now: SystemTime) -> Result<usize, AppErrors> {
    let now = convert_system_time_to_unix_time(now);
    Arc::clone(db)
        .transact(move |conn| Ok(db_providers::delete_expired(conn, now)?))
        .await
}
