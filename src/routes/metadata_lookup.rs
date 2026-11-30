//! What an admin looks up online about a series: the candidates its provider finds, and the one
//! they confirm.

use std::{sync::Arc, time::SystemTime};

use crate::{
    data_models::metadata_model::{CandidateMatch, MetadataCandidates},
    db::{convert_system_time_to_unix_time, Database},
    error_types::{AppErrors, MetadataError},
    metadata::{
        clear_with_provider,
        merge::{merge, MatchedBy, MergeMode},
        Caller, Kept, MetadataProvider, MetadataProviders, TitleMatch,
    },
    scanner::cover_image_retriever::Covers,
};

/// As long as a series' name may be (`checked_name`), so a name is always a search.
const MAX_QUERY_CHARS: usize = 200;

/// What `provider` — by default the series' own — finds for `query` — by default the series'
/// name — each candidate marked when one of its titles is the query, exactly or but for spaces and
/// punctuation, and with its cover address only when that lies on the provider's image host and
/// its provider lets the app load it.
/// Changes no series; the answer is kept for the next lookup.
pub async fn candidates(
    db: Arc<Database>,
    providers: &MetadataProviders,
    series_id: i64,
    query: Option<String>,
    provider: Option<MetadataProvider>,
    now: SystemTime,
) -> Result<MetadataCandidates, AppErrors> {
    let series = Arc::clone(&db)
        .read(move |conn| clear_with_provider(conn, series_id, provider))
        .await?;
    let query = checked_query(query.as_deref().unwrap_or(series.name()))?;
    let found = providers
        .search(&db, &series, &query, Caller::Admin, Kept::Use, now)
        .await?;
    Ok(MetadataCandidates {
        provider: series.provider(),
        providers: series.providers().to_vec(),
        candidates: found
            .into_iter()
            .map(|mut candidate| {
                // The app loads a candidate's cover itself: an address elsewhere could lead it to
                // any host, one on its own network included.
                candidate.cover_url = candidate.cover_url.filter(|url| {
                    series.provider().covers_reach_the_app()
                        && providers.is_on_image_host(&series, url)
                });
                CandidateMatch {
                    exact_match: candidate.title_match(&query) != TitleMatch::None,
                    candidate,
                }
            })
            .collect(),
        query,
    })
}

/// Matches the series to the entry `external_id` of `provider` — by default its own — as an admin
/// confirms a candidate: every field the entry has replaces the series' and its books', and its
/// cover, fetched into `covers`, the series' own. A cover that can't be fetched is logged and left
/// out.
pub async fn confirm(
    db: Arc<Database>,
    providers: &MetadataProviders,
    covers: &Covers,
    series_id: i64,
    external_id: String,
    provider: Option<MetadataProvider>,
    now: SystemTime,
) -> Result<(), AppErrors> {
    let series = Arc::clone(&db)
        .read(move |conn| clear_with_provider(conn, series_id, provider))
        .await?;
    let entry = providers
        .fetch(&db, &series, &external_id, Caller::Admin, Kept::Use, now)
        .await?;
    let fetched = match &entry.cover_url {
        Some(cover_url) => providers.fetch_cover(&series, cover_url).await,
        None => None,
    };
    let naming = covers.hold_naming().await;
    let cover = match fetched {
        Some(fetched) => fetched.write(covers, &naming).await,
        None => None,
    };
    let now = convert_system_time_to_unix_time(now);
    let merged = db
        .transact(move |conn| {
            merge(
                conn,
                &series,
                &entry,
                cover.as_deref(),
                MatchedBy::Admin,
                MergeMode::ReplaceAll,
                now,
            )
        })
        .await;
    // Released only after the commit: until then, a scan would take the new cover for an orphan.
    drop(naming);
    merged
}

/// A search as it is sent: trimmed, and 1 to 200 characters long.
fn checked_query(query: &str) -> Result<String, MetadataError> {
    let query = query.trim();
    if (1..=MAX_QUERY_CHARS).contains(&query.chars().count()) {
        Ok(query.to_string())
    } else {
        Err(MetadataError::InvalidQuery)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_is_trimmed_and_has_1_to_200_characters() {
        assert_eq!(checked_query("  Berserk \n").unwrap(), "Berserk");
        for refused in [String::new(), "  \t".to_string(), "x".repeat(201)] {
            assert!(
                matches!(checked_query(&refused), Err(MetadataError::InvalidQuery)),
                "{refused:?}"
            );
        }
        // Characters, not bytes: 200 kana are 600 bytes.
        for accepted in ["x".repeat(200), "ベ".repeat(200)] {
            assert_eq!(checked_query(&accepted).unwrap(), accepted);
        }
    }
}
