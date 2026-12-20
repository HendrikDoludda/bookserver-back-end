//! What an admin looks up online about a series: the candidates its provider finds, and the one
//! they confirm.

use std::{sync::Arc, time::SystemTime};

use tokio::task::JoinHandle;

use crate::{
    book_errors::MetadataError,
    book_models::{BookSeriesMetadata, HandField},
    data_models::metadata_model::{CandidateMatch, MetadataCandidates},
    metadata::{
        clear_with_provider,
        merge::{merge, MatchedBy, MergeMode},
        volumes, Caller, Kept, MetadataProvider, MetadataProviders, TitleMatch,
    },
};
use bookserver_core::{
    db::{convert_system_time_to_unix_time, Database},
    error_types::AppErrors,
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
/// confirms a candidate: every field the entry has replaces the series' and its books' but one set
/// by hand, and its cover, fetched into `covers`, the series' own — none is fetched for a series
/// whose cover is set by hand. A cover that can't be fetched is logged and left out.
pub async fn confirm(
    db: Arc<Database>,
    providers: &MetadataProviders,
    covers: &Covers,
    series_id: i64,
    external_id: String,
    provider: Option<MetadataProvider>,
    now: SystemTime,
) -> Result<JoinHandle<()>, AppErrors> {
    let series = Arc::clone(&db)
        .read(move |conn| clear_with_provider(conn, series_id, provider))
        .await?;
    let entry = providers
        .fetch(&db, &series, &external_id, Caller::Admin, Kept::Use, now)
        .await?;
    let cleared = series.clone();
    let fetched = match &entry.cover_url {
        Some(cover_url) => {
            let chosen = Arc::clone(&db)
                .read(move |conn| {
                    let stored =
                        Database::get_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
                    Ok(stored.hand_edited.contains(HandField::Cover))
                })
                .await?;
            if chosen {
                None
            } else {
                providers.fetch_cover(&series, cover_url).await
            }
        }
        None => None,
    };
    let naming = covers.hold_naming().await;
    let cover = match fetched {
        Some(fetched) => fetched.write(covers, &naming).await,
        None => None,
    };
    let now = convert_system_time_to_unix_time(now);
    let merged = Arc::clone(&db)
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
    merged?;
    Ok(volumes::describe_in_background(
        db,
        providers.clone(),
        cleared,
        external_id,
    ))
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
    use crate::test_support::ProviderStub;
    use axum::{
        http::StatusCode,
        response::{IntoResponse, Response},
    };
    use bookserver_core::test_support::TempDatabase;
    use reqwest::Url;
    use serde_json::{json, Value};
    use std::time::Duration;

    fn parameter(uri: &str, name: &str) -> Option<String> {
        Url::parse(&format!("http://stub{uri}"))
            .unwrap()
            .query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    }

    fn json_answer(body: Value) -> Response {
        (StatusCode::OK, body.to_string()).into_response()
    }

    #[tokio::test]
    async fn a_confirm_through_wikidata_describes_the_books_volumes_in_the_background() {
        let temp = TempDatabase::open();
        let series_id = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Books', 'books')",
                    [],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO series (name, match_key) VALUES ('Harry Potter', 'harry potter')",
                    [],
                )
                .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (1, ?1)",
                    [series],
                )
                .unwrap();
                for (volume, description) in [(1, None), (2, Some("From the file"))] {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         series, volume_number, description) \
                         VALUES ('Harry Potter', 'Unknown Author', 'epub', 'en', '', ?1, ?2, ?3, ?4)",
                        rusqlite::params![
                            format!("/books/hp{volume}.epub"),
                            series,
                            volume,
                            description
                        ],
                    )
                    .unwrap();
                }
                Ok(series)
            })
            .unwrap();
        let part = |number: &str, article: &str| {
            json!({
                "id": "Q0",
                "claims": { "P179": [{
                    "mainsnak": { "datavalue": { "value": { "id": "Q8337" } } },
                    "rank": "normal",
                    "qualifiers": { "P1545": [{ "datavalue": { "value": number } }] },
                }] },
                "sitelinks": { "enwiki": { "title": article } },
            })
        };
        let parts = json!({ "entities": {
            "Q43361": part("1", "Philosopher's Stone"),
            "Q47209": part("2", "Chamber of Secrets"),
        } });
        let stub = ProviderStub::routing(move |uri| {
            if uri.starts_with("/wikipedia/") {
                let titles = parameter(uri, "titles").unwrap_or_default();
                let pages: Vec<Value> = titles
                    .split('|')
                    .map(|title| json!({ "title": title, "extract": format!("The lead of {title}.") }))
                    .collect();
                return json_answer(json!({ "query": { "pages": pages } }));
            }
            if parameter(uri, "list").as_deref() == Some("search") {
                return json_answer(json!({ "query": { "search": [
                    { "title": "Q43361" }, { "title": "Q47209" },
                ] } }));
            }
            match parameter(uri, "ids").as_deref() {
                Some("Q8337") => json_answer(json!({ "entities": { "Q8337": {
                    "id": "Q8337",
                    "labels": { "en": { "value": "Harry Potter" } },
                    "claims": { "P31": [{
                        "mainsnak": { "datavalue": { "value": { "id": "Q1667921" } } },
                        "rank": "normal",
                    }] },
                    "sitelinks": { "enwiki": { "title": "Harry Potter" } },
                } } })),
                _ => json_answer(parts.clone()),
            }
        })
        .await;
        let providers = MetadataProviders::at(&stub.url, Duration::from_secs(5));
        let covers = Covers::in_folder(temp.covers.path()).unwrap();

        let volumes = confirm(
            Arc::clone(&temp.db),
            &providers,
            &covers,
            series_id,
            "Q8337".to_string(),
            Some(MetadataProvider::Wikidata),
            SystemTime::now(),
        )
        .await
        .unwrap();
        volumes.await.unwrap();

        let (series_description, books): (Option<String>, Vec<Option<String>>) = temp
            .db
            .read_now(move |conn| {
                let series_description = conn
                    .query_row(
                        "SELECT description FROM series WHERE id = ?1",
                        [series_id],
                        |row| row.get(0),
                    )
                    .unwrap();
                let books = conn
                    .prepare("SELECT description FROM books ORDER BY volume_number")
                    .unwrap()
                    .query_map([], |row| row.get(0))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap();
                Ok((series_description, books))
            })
            .unwrap();
        assert_eq!(
            series_description.as_deref(),
            Some("The lead of Harry Potter.")
        );
        assert_eq!(
            books,
            [
                Some("The lead of Philosopher's Stone.".to_string()),
                Some("From the file".to_string()),
            ]
        );
    }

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
