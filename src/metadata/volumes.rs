//! A matched series' books described one by one: the volumes its provider knows by number, and
//! the name and description each gives a book of that number that has none — never over one it
//! has, from its file, by hand or before.

use std::{sync::Arc, time::SystemTime};

use rusqlite::{params, Connection};
use tokio::task::JoinHandle;

use super::{Caller, ClearedSeries, MetadataProviders};
use crate::{db::Database, error_types::AppErrors, error_types::DatabaseError};

/// What a series' volumes are asked for, by number, each once, smallest first: the volumes of its
/// books still without a display title, and of those still without a description.
#[derive(Debug, Default, PartialEq)]
pub struct VolumesWanted {
    pub names: Vec<i64>,
    pub descriptions: Vec<i64>,
}

/// What a provider gives one of a series' volumes: its name and its description, each where it
/// was asked for and the provider knows it.
#[derive(Debug, Clone, PartialEq)]
pub struct VolumeDetails {
    pub number: i64,
    pub name: Option<String>,
    pub description: Option<String>,
}

/// How many books took their volume's name, and how many its description.
#[derive(Debug, Default, PartialEq)]
pub struct Filled {
    pub named: usize,
    pub described: usize,
}

/// Describes the series' books from the volumes of its provider's entry `external_id`: each book
/// still without a display title takes its volume number's name, and each still without a
/// description its description. Asks the provider nothing when every numbered book has both.
pub async fn describe(
    db: &Arc<Database>,
    providers: &MetadataProviders,
    series: &ClearedSeries,
    external_id: &str,
    caller: Caller,
    now: SystemTime,
) -> Result<Filled, AppErrors> {
    let series_id = series.series_id();
    let wanted = Arc::clone(db)
        .read(move |conn| Ok(unfilled_volumes(conn, series_id)?))
        .await?;
    if wanted == VolumesWanted::default() {
        return Ok(Filled::default());
    }
    let details = providers
        .volume_details(db, series, external_id, &wanted, caller, now)
        .await?;
    if details.is_empty() {
        return Ok(Filled::default());
    }
    Arc::clone(db)
        .transact(move |conn| Ok(fill(conn, series_id, &details)?))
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
pub fn log_described(series: &ClearedSeries, filled: Result<Filled, AppErrors>) {
    let (id, provider) = (series.series_id(), series.provider().as_str());
    match filled {
        Ok(Filled {
            named: 0,
            described: 0,
        }) => {}
        Ok(Filled { named, described }) => tracing::info!(
            "Books of series {id} took their volume's details from {provider}: \
             {named} a name, {described} a description"
        ),
        Err(err) => {
            tracing::warn!("The volumes of series {id} couldn't be described by {provider}: {err}")
        }
    }
}

/// The volumes of the series' books still without a display title, and of those still without a
/// description.
fn unfilled_volumes(conn: &Connection, series_id: i64) -> Result<VolumesWanted, DatabaseError> {
    let volumes: Vec<(i64, bool, bool)> = conn
        .prepare(
            "SELECT volume_number, \
             MAX(display_title IS NULL OR trim(display_title) = ''), \
             MAX(description IS NULL OR trim(description) = '') \
             FROM books WHERE series = ?1 AND volume_number IS NOT NULL \
             GROUP BY volume_number ORDER BY volume_number",
        )
        .and_then(|mut statement| {
            statement
                .query_map([series_id], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?
                .collect()
        })
        .map_err(crate::database_related_scripts::db::logged(
            "reading",
            "books",
            DatabaseError::QueryFailure,
        ))?;
    let numbers = |wants: fn(&(i64, bool, bool)) -> bool| {
        volumes
            .iter()
            .filter(|volume| wants(volume))
            .map(|(number, _, _)| *number)
            .collect()
    };
    Ok(VolumesWanted {
        names: numbers(|(_, untitled, _)| *untitled),
        descriptions: numbers(|(_, _, undescribed)| *undescribed),
    })
}

/// Gives each book of the series still without a display title the name of `details` its volume
/// number has, and each still without a description the description — checked as they are
/// written, so a book that took either meanwhile keeps it.
fn fill(
    conn: &Connection,
    series_id: i64,
    details: &[VolumeDetails],
) -> Result<Filled, DatabaseError> {
    let failed = || {
        crate::database_related_scripts::db::logged(
            "updating",
            "books",
            DatabaseError::UpdatingFailure,
        )
    };
    let mut filled = Filled::default();
    for volume in details {
        if let Some(name) = &volume.name {
            filled.named += conn
                .execute(
                    "UPDATE books SET display_title = ?1 \
                     WHERE series = ?2 AND volume_number = ?3 \
                     AND (display_title IS NULL OR trim(display_title) = '')",
                    params![name, series_id, volume.number],
                )
                .map_err(failed())?;
        }
        if let Some(description) = &volume.description {
            filled.described += conn
                .execute(
                    "UPDATE books SET description = ?1 \
                     WHERE series = ?2 AND volume_number = ?3 \
                     AND (description IS NULL OR trim(description) = '')",
                    params![description, series_id, volume.number],
                )
                .map_err(failed())?;
        }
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
        database_related_scripts::db_metadata,
        db::convert_system_time_to_unix_time,
        metadata::{clear_with_provider, request_key, MetadataProvider},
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

    /// Wikidata's and Wikipedia's stand-in for Harry Potter (Q8337): its parts 1 to 3, each with
    /// its English name and article, and each article's lead.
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
                    "labels": { "en": { "language": "en", "value": format!("Harry Potter and the {article}") } },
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

    /// A book of a series: its volume number, its description and its display title.
    type Book<'a> = (Option<i64>, Option<&'a str>, Option<&'a str>);

    /// A series of `temp` in a books library, holding `books`, cleared for Wikidata.
    fn series_with(temp: &TempDatabase, books: &[Book]) -> ClearedSeries {
        let books: Vec<(Option<i64>, Option<String>, Option<String>)> = books
            .iter()
            .map(|(volume, description, title)| {
                (
                    *volume,
                    description.map(str::to_string),
                    title.map(str::to_string),
                )
            })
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
                for (index, (volume, description, title)) in books.iter().enumerate() {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         series, volume_number, description, display_title) \
                         VALUES ('Harry Potter', 'J. K. Rowling', 'epub', 'en', '', ?1, ?2, ?3, \
                         ?4, ?5)",
                        params![
                            format!("/books/hp{index}.epub"),
                            series,
                            volume,
                            description,
                            title
                        ],
                    )
                    .unwrap();
                }
                clear_with_provider(conn, series, Some(MetadataProvider::Wikidata))
            })
            .unwrap()
    }

    /// Each book's volume number, description and display title, in the order they were stored.
    fn books(temp: &TempDatabase) -> Vec<(Option<i64>, Option<String>, Option<String>)> {
        temp.db
            .read_now(|conn| {
                Ok(conn
                    .prepare(
                        "SELECT volume_number, description, display_title FROM books ORDER BY id",
                    )
                    .unwrap()
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap())
            })
            .unwrap()
    }

    fn providers_at(stub: &ProviderStub) -> MetadataProviders {
        MetadataProviders::at(&stub.url, Duration::from_secs(5))
    }

    async fn describe_through(
        temp: &TempDatabase,
        stub: &ProviderStub,
        series: &ClearedSeries,
    ) -> Filled {
        describe(
            &temp.db,
            &providers_at(stub),
            series,
            "Q8337",
            Caller::BulkPass,
            SystemTime::now(),
        )
        .await
        .unwrap()
    }

    /// The titles of the Wikipedia articles each lead request asked for.
    fn leads_asked(stub: &ProviderStub) -> Vec<String> {
        stub.seen()
            .into_iter()
            .filter(|request| request.uri.starts_with("/wikipedia/"))
            .map(|request| parameter(&request.uri, "titles").unwrap())
            .collect()
    }

    fn some(text: &str) -> Option<String> {
        Some(text.to_string())
    }

    #[tokio::test]
    async fn a_book_without_a_description_takes_its_volumes_and_one_with_its_own_keeps_it() {
        let temp = TempDatabase::open();
        let stub = harry_potter().await;
        let titled = Some("Its own title");
        let series = series_with(
            &temp,
            &[
                (Some(1), None, titled),
                (Some(2), Some("From the file"), titled),
                (Some(3), Some("  "), titled),
                (Some(9), None, titled),
                (None, None, titled),
            ],
        );

        let filled = describe_through(&temp, &stub, &series).await;

        assert_eq!(
            filled,
            Filled {
                named: 0,
                described: 2
            }
        );
        let own = some("Its own title");
        assert_eq!(
            books(&temp),
            [
                (
                    Some(1),
                    some("The lead of Philosopher's Stone."),
                    own.clone()
                ),
                (Some(2), some("From the file"), own.clone()),
                (
                    Some(3),
                    some("The lead of Prisoner of Azkaban."),
                    own.clone()
                ),
                (Some(9), None, own.clone()),
                (None, None, own),
            ],
            "a blank one counts as none; a number no part has, and a book without one, stay"
        );
        assert_eq!(
            leads_asked(&stub),
            ["Philosopher's Stone|Prisoner of Azkaban"],
            "only the leads a book takes, in one request"
        );

        let asked = stub.seen().len();
        let again = describe_through(&temp, &stub, &series).await;
        assert_eq!(again, Filled::default());
        assert_eq!(
            stub.seen().len(),
            asked,
            "volume 9 is looked for in the parts kept, and no part has it"
        );
    }

    #[tokio::test]
    async fn a_book_without_a_display_title_takes_its_volumes_name_and_one_with_its_own_keeps_it() {
        let temp = TempDatabase::open();
        let stub = harry_potter().await;
        let series = series_with(
            &temp,
            &[
                (Some(1), None, None),
                (Some(2), None, Some("Harry Potter 02 (test file)")),
                (Some(3), None, Some(" ")),
            ],
        );

        let filled = describe_through(&temp, &stub, &series).await;

        assert_eq!(
            filled,
            Filled {
                named: 2,
                described: 3
            }
        );
        let titles: Vec<Option<String>> = books(&temp)
            .into_iter()
            .map(|(_, _, title)| title)
            .collect();
        assert_eq!(
            titles,
            [
                some("Harry Potter and the Philosopher's Stone"),
                some("Harry Potter 02 (test file)"),
                some("Harry Potter and the Prisoner of Azkaban"),
            ],
            "its file's title stays; a blank one counts as none"
        );
    }

    #[tokio::test]
    async fn fields_set_by_hand_stay_and_a_volume_set_by_hand_takes_that_volumes_details() {
        let temp = TempDatabase::open();
        let stub = harry_potter().await;
        let series = series_with(
            &temp,
            &[
                (Some(1), Some("Typed by hand"), Some("Typed by hand")),
                (None, None, None),
            ],
        );
        // As `PATCH /books/{id}` sets them: the first book's name and description, the second's
        // volume.
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "UPDATE books SET hand_edited = 'display_title,description' \
                     WHERE volume_number = 1",
                    [],
                )
                .unwrap();
                conn.execute(
                    "UPDATE books SET volume_number = 3, hand_edited = 'volume_number' \
                     WHERE volume_number IS NULL",
                    [],
                )
                .unwrap();
                Ok(())
            })
            .unwrap();

        describe_through(&temp, &stub, &series).await;

        assert_eq!(
            books(&temp),
            [
                (Some(1), some("Typed by hand"), some("Typed by hand")),
                (
                    Some(3),
                    some("The lead of Prisoner of Azkaban."),
                    some("Harry Potter and the Prisoner of Azkaban")
                ),
            ]
        );
    }

    #[tokio::test]
    async fn a_series_whose_books_are_all_described_asks_for_parts_to_name_them_but_no_leads() {
        let temp = TempDatabase::open();
        let stub = harry_potter().await;
        let series = series_with(
            &temp,
            &[
                (Some(1), Some("From the file"), None),
                (Some(2), Some("From the file"), None),
            ],
        );

        let filled = describe_through(&temp, &stub, &series).await;

        assert_eq!(
            filled,
            Filled {
                named: 2,
                described: 0
            }
        );
        assert!(leads_asked(&stub).is_empty(), "{:?}", stub.seen());
        assert!(!stub.seen().is_empty(), "the parts were asked for");
    }

    #[tokio::test]
    async fn a_series_whose_numbered_books_all_have_a_name_and_a_description_asks_nothing() {
        let temp = TempDatabase::open();
        let stub = harry_potter().await;
        let series = series_with(
            &temp,
            &[
                (Some(1), Some("From the file"), Some("From the file")),
                (None, None, None),
            ],
        );

        let filled = describe_through(&temp, &stub, &series).await;

        assert_eq!(filled, Filled::default());
        assert!(stub.seen().is_empty());
    }

    #[tokio::test]
    async fn parts_kept_before_they_had_names_are_asked_again() {
        let temp = TempDatabase::open();
        let stub = harry_potter().await;
        let series = series_with(&temp, &[(Some(1), Some("From the file"), None)]);
        // As step 86 kept Harry Potter's parts: an article each, under the key parts had then.
        let old_key = request_key(&series, "parts", "Q8337");
        let now = convert_system_time_to_unix_time(SystemTime::now());
        temp.db
            .setup_new_transaction(|conn| {
                db_metadata::keep(
                    conn,
                    MetadataProvider::Wikidata,
                    &old_key,
                    r#"[{"number":1,"article":"Philosopher's Stone"}]"#,
                    now,
                )?;
                Ok(())
            })
            .unwrap();

        let filled = describe_through(&temp, &stub, &series).await;

        assert_eq!(filled.named, 1);
        assert!(
            stub.seen()
                .iter()
                .any(|request| parameter(&request.uri, "list").as_deref() == Some("search")),
            "the parts were asked for again"
        );
    }

    #[tokio::test]
    async fn a_name_or_a_description_written_meanwhile_is_kept() {
        let temp = TempDatabase::open();
        let series = series_with(&temp, &[(Some(1), None, None)]);

        let filled = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "UPDATE books SET description = 'By hand', display_title = 'By hand'",
                    [],
                )
                .unwrap();
                Ok(fill(
                    conn,
                    series.series_id(),
                    &[VolumeDetails {
                        number: 1,
                        name: some("Online"),
                        description: some("Online"),
                    }],
                )?)
            })
            .unwrap();

        assert_eq!(filled, Filled::default());
        assert_eq!(books(&temp), [(Some(1), some("By hand"), some("By hand"))]);
    }
}
