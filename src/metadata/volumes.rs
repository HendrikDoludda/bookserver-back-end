//! A matched series' books described one by one: the volumes its provider knows by number, and
//! the description each gives a book of that number that has none — never over one it has, from
//! its file, by hand or before.

use std::{sync::Arc, time::SystemTime};

use rusqlite::{params, Connection};
use tokio::task::JoinHandle;

use super::{Caller, ClearedSeries, MetadataProviders};
use crate::{db::Database, error_types::AppErrors, error_types::DatabaseError};

/// Describes the series' books from the volumes of its provider's entry `external_id`: each book
/// still without a description takes the one its volume number's has. Asks the provider nothing
/// when every numbered book has one. Answers how many books took one.
pub async fn describe(
    db: &Arc<Database>,
    providers: &MetadataProviders,
    series: &ClearedSeries,
    external_id: &str,
    caller: Caller,
    now: SystemTime,
) -> Result<usize, AppErrors> {
    let series_id = series.series_id();
    let wanted = Arc::clone(db)
        .read(move |conn| Ok(undescribed_volumes(conn, series_id)?))
        .await?;
    if wanted.is_empty() {
        return Ok(0);
    }
    let described = providers
        .volume_descriptions(db, series, external_id, &wanted, caller, now)
        .await?;
    if described.is_empty() {
        return Ok(0);
    }
    Arc::clone(db)
        .transact(move |conn| Ok(fill(conn, series_id, &described)?))
        .await
}

/// [`describe`] in the background, at the provider's pace however long that takes; how it went is
/// logged. The handle lets a caller wait for it.
pub fn describe_in_background(
    db: Arc<Database>,
    providers: MetadataProviders,
    series: ClearedSeries,
    external_id: String,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let described = describe(
            &db,
            &providers,
            &series,
            &external_id,
            Caller::BulkPass,
            SystemTime::now(),
        )
        .await;
        log_described(&series, described);
    })
}

/// Logs how describing the series' volumes went.
pub fn log_described(series: &ClearedSeries, described: Result<usize, AppErrors>) {
    let (id, provider) = (series.series_id(), series.provider().as_str());
    match described {
        Ok(0) => {}
        Ok(count) => tracing::info!(
            "{count} books of series {id} took their volume's description from {provider}"
        ),
        Err(err) => {
            tracing::warn!("The volumes of series {id} couldn't be described by {provider}: {err}")
        }
    }
}

/// The volume numbers of the series' books without a description, each once, smallest first.
fn undescribed_volumes(conn: &Connection, series_id: i64) -> Result<Vec<i64>, DatabaseError> {
    conn.prepare(
        "SELECT DISTINCT volume_number FROM books \
         WHERE series = ?1 AND volume_number IS NOT NULL \
         AND (description IS NULL OR trim(description) = '') \
         ORDER BY volume_number",
    )
    .and_then(|mut statement| {
        statement
            .query_map([series_id], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<i64>>>()
    })
    .map_err(crate::database_related_scripts::db::logged(
        "reading",
        "books",
        DatabaseError::QueryFailure,
    ))
}

/// Gives each book of the series still without a description the one of `described` its volume
/// number has — checked as it is written, so one that took a description meanwhile keeps it.
/// Answers how many took one.
fn fill(
    conn: &Connection,
    series_id: i64,
    described: &[(i64, String)],
) -> Result<usize, DatabaseError> {
    let mut filled = 0;
    for (number, description) in described {
        filled += conn
            .execute(
                "UPDATE books SET description = ?1 \
                 WHERE series = ?2 AND volume_number = ?3 \
                 AND (description IS NULL OR trim(description) = '')",
                params![description, series_id, number],
            )
            .map_err(crate::database_related_scripts::db::logged(
                "updating",
                "books",
                DatabaseError::UpdatingFailure,
            ))?;
    }
    Ok(filled)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use axum::{
        http::StatusCode,
        response::{IntoResponse, Response},
    };
    use reqwest::Url;
    use serde_json::{json, Value};

    use super::*;
    use crate::{
        metadata::{clear_with_provider, MetadataProvider},
        test_support::{ProviderStub, TempDatabase},
    };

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

    /// Wikidata's and Wikipedia's stand-in for Harry Potter (Q8337): its parts 1 to 3, and each
    /// article's lead.
    async fn harry_potter() -> ProviderStub {
        ProviderStub::routing(|uri| {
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
                    { "title": "Q43361" }, { "title": "Q47209" }, { "title": "Q47598" },
                ] } }));
            }
            let part = |number: &str, article: &str| {
                json!({
                    "claims": { "P179": [{
                        "mainsnak": { "datavalue": { "value": { "id": "Q8337" } } },
                        "rank": "normal",
                        "qualifiers": { "P1545": [{ "datavalue": { "value": number } }] },
                    }] },
                    "sitelinks": { "enwiki": { "title": article } },
                })
            };
            json_answer(json!({ "entities": {
                "Q43361": part("1", "Philosopher's Stone"),
                "Q47209": part("2", "Chamber of Secrets"),
                "Q47598": part("3", "Prisoner of Azkaban"),
            } }))
        })
        .await
    }

    /// A series of `temp` in a books library, its books — by volume number and description —
    /// `books`, cleared for Wikidata.
    fn series_with(temp: &TempDatabase, books: &[(Option<i64>, Option<&str>)]) -> ClearedSeries {
        let books: Vec<(Option<i64>, Option<String>)> = books
            .iter()
            .map(|(volume, description)| (*volume, description.map(str::to_string)))
            .collect();
        temp.db
            .setup_new_transaction(move |conn| {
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
                for (index, (volume, description)) in books.iter().enumerate() {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         series, volume_number, description) \
                         VALUES ('Harry Potter', 'J. K. Rowling', 'epub', 'en', '', ?1, ?2, ?3, ?4)",
                        params![format!("/books/hp{index}.epub"), series, volume, description],
                    )
                    .unwrap();
                }
                clear_with_provider(conn, series, Some(MetadataProvider::Wikidata))
            })
            .unwrap()
    }

    /// Each book's volume number and description, in the order they were stored.
    fn described(temp: &TempDatabase) -> Vec<(Option<i64>, Option<String>)> {
        temp.db
            .read_now(|conn| {
                Ok(conn
                    .prepare("SELECT volume_number, description FROM books ORDER BY id")
                    .unwrap()
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap())
            })
            .unwrap()
    }

    fn providers_at(stub: &ProviderStub) -> MetadataProviders {
        MetadataProviders::at(&stub.url, Duration::from_secs(5))
    }

    #[tokio::test]
    async fn a_book_without_a_description_takes_its_volumes_and_one_with_its_own_keeps_it() {
        let temp = TempDatabase::open();
        let stub = harry_potter().await;
        let series = series_with(
            &temp,
            &[
                (Some(1), None),
                (Some(2), Some("From the file")),
                (Some(3), Some("  ")),
                (Some(9), None),
                (None, None),
            ],
        );

        let count = describe(
            &temp.db,
            &providers_at(&stub),
            &series,
            "Q8337",
            Caller::BulkPass,
            SystemTime::now(),
        )
        .await
        .unwrap();

        assert_eq!(count, 2);
        assert_eq!(
            described(&temp),
            [
                (
                    Some(1),
                    Some("The lead of Philosopher's Stone.".to_string())
                ),
                (Some(2), Some("From the file".to_string())),
                (
                    Some(3),
                    Some("The lead of Prisoner of Azkaban.".to_string())
                ),
                (Some(9), None),
                (None, None),
            ],
            "a blank one counts as none; a number no part has, and a book without one, stay"
        );
        let leads: Vec<String> = stub
            .seen()
            .into_iter()
            .filter(|request| request.uri.starts_with("/wikipedia/"))
            .map(|request| parameter(&request.uri, "titles").unwrap())
            .collect();
        assert_eq!(
            leads,
            ["Philosopher's Stone|Prisoner of Azkaban"],
            "only the leads a book takes, in one request"
        );

        let asked = stub.seen().len();
        let again = describe(
            &temp.db,
            &providers_at(&stub),
            &series,
            "Q8337",
            Caller::BulkPass,
            SystemTime::now(),
        )
        .await
        .unwrap();
        assert_eq!(again, 0);
        assert_eq!(
            stub.seen().len(),
            asked,
            "volume 9 is looked for in the parts kept, and no part has it"
        );
    }

    #[tokio::test]
    async fn a_series_whose_numbered_books_all_have_a_description_asks_nothing() {
        let temp = TempDatabase::open();
        let stub = harry_potter().await;
        let series = series_with(&temp, &[(Some(1), Some("From the file")), (None, None)]);

        let count = describe(
            &temp.db,
            &providers_at(&stub),
            &series,
            "Q8337",
            Caller::BulkPass,
            SystemTime::now(),
        )
        .await
        .unwrap();

        assert_eq!(count, 0);
        assert!(stub.seen().is_empty());
    }

    #[tokio::test]
    async fn a_description_written_meanwhile_is_kept() {
        let temp = TempDatabase::open();
        let series = series_with(&temp, &[(Some(1), None)]);

        let filled = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("UPDATE books SET description = 'By hand'", [])
                    .unwrap();
                Ok(fill(
                    conn,
                    series.series_id(),
                    &[(1, "Online".to_string())],
                )?)
            })
            .unwrap();

        assert_eq!(filled, 0);
        assert_eq!(described(&temp), [(Some(1), Some("By hand".to_string()))]);
    }
}
