//! A matched series' books described one by one: the volumes its provider knows by number, and
//! the name and description each gives a book of that number that has none — never over one it
//! has, from its file, by hand or before.

use std::{collections::HashSet, sync::Arc, time::SystemTime};

use rusqlite::{params, Connection};
use tokio::task::JoinHandle;

use super::{
    authors::written_by, clear_for_volumes, Caller, ClearedSeries, MetadataProvider,
    MetadataProviders,
};
use crate::book_errors::MetadataError;
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError},
};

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

/// How describing a series' volumes went: what its books took, and the providers that failed as
/// every lookup through them would.
#[derive(Debug, Default, PartialEq)]
pub struct Described {
    pub filled: Filled,
    pub failed: Vec<MetadataProvider>,
}

/// Describes the series' books from three sources in turn: the volumes of its provider's entry
/// `external_id`, those of the Wikidata item holding that entry's id, and the English works Open
/// Library titles as its volumes. Each book still without a display title takes its volume
/// number's name, and each still without a description its description, from the first source
/// that has it. A source is asked only while a numbered book lacks what it gives, and never when
/// it is in `given_up`. What each source gave, or how it failed, is logged as it answers; only the
/// database's failure fails the whole.
pub async fn describe(
    db: &Arc<Database>,
    providers: &MetadataProviders,
    series: &ClearedSeries,
    external_id: &str,
    given_up: &HashSet<MetadataProvider>,
    caller: Caller,
    now: SystemTime,
) -> Result<Described, AppErrors> {
    let series_id = series.series_id();
    let matched = series.provider();
    let mut described = Described::default();

    let wanted = still_wanted(db, series_id).await?;
    if wanted == VolumesWanted::default() {
        return Ok(described);
    }
    if !given_up.contains(&matched) {
        let asked = providers
            .volume_details(db, series, external_id, &wanted, caller, now)
            .await;
        described.take(db, series_id, matched, asked).await?;
    }

    let wikidata = MetadataProvider::Wikidata;
    if matched != wikidata && !given_up.contains(&wikidata) {
        let wanted = still_wanted(db, series_id).await?;
        if wanted != VolumesWanted::default() {
            if let Some(cleared) = cleared_for_volumes(db, series_id, wikidata).await? {
                let asked = providers
                    .wikidata_volume_details(
                        db,
                        &cleared,
                        matched,
                        external_id,
                        &wanted,
                        caller,
                        now,
                    )
                    .await;
                described.take(db, series_id, wikidata, asked).await?;
            }
        }
    }

    let open_library = MetadataProvider::OpenLibrary;
    if !given_up.contains(&open_library) {
        let wanted = still_wanted(db, series_id).await?;
        if !wanted.descriptions.is_empty() {
            let names = Arc::clone(db)
                .read(move |conn| written_by(conn, series_id))
                .await?;
            if !names.is_empty() {
                if let Some(cleared) = cleared_for_volumes(db, series_id, open_library).await? {
                    let asked = providers
                        .openlibrary_volume_details(db, &cleared, &names, &wanted, caller, now)
                        .await;
                    described.take(db, series_id, open_library, asked).await?;
                }
            }
        }
    }
    Ok(described)
}

/// The volumes the series' books still want details for.
async fn still_wanted(db: &Arc<Database>, series_id: i64) -> Result<VolumesWanted, AppErrors> {
    Arc::clone(db)
        .read(move |conn| Ok(unfilled_volumes(conn, series_id)?))
        .await
}

/// The series cleared for describing its volumes through `provider`; `None` when that is refused,
/// so the source is skipped.
async fn cleared_for_volumes(
    db: &Arc<Database>,
    series_id: i64,
    provider: MetadataProvider,
) -> Result<Option<ClearedSeries>, AppErrors> {
    let cleared = Arc::clone(db)
        .read(move |conn| Ok(clear_for_volumes(conn, series_id, provider)))
        .await?;
    match cleared {
        Ok(cleared) => Ok(Some(cleared)),
        Err(err) if err.module::<MetadataError>().is_some() => Ok(None),
        Err(err) => Err(err),
    }
}

impl Described {
    /// Fills the series' books from what `provider` answered. Its failure is logged, and noted
    /// when it would fail every lookup alike; the database's fails the whole.
    async fn take(
        &mut self,
        db: &Arc<Database>,
        series_id: i64,
        provider: MetadataProvider,
        asked: Result<Vec<VolumeDetails>, AppErrors>,
    ) -> Result<(), AppErrors> {
        let name = provider.as_str();
        let details = match asked {
            Ok(details) => details,
            Err(err) => match err.module::<MetadataError>() {
                Some(refusal) => {
                    tracing::warn!(
                        "The volumes of series {series_id} couldn't be described by {name}: \
                         {refusal}"
                    );
                    if fails_every_lookup(refusal) {
                        self.failed.push(provider);
                    }
                    return Ok(());
                }
                None => return Err(err),
            },
        };
        if details.is_empty() {
            return Ok(());
        }
        let filled = Arc::clone(db)
            .transact(move |conn| Ok(fill(conn, series_id, &details)?))
            .await?;
        if filled != Filled::default() {
            tracing::info!(
                "Books of series {series_id} took their volume's details from {name}: \
                 {} a name, {} a description",
                filled.named,
                filled.described
            );
        }
        self.filled.named += filled.named;
        self.filled.described += filled.described;
        Ok(())
    }
}

/// Whether a provider failing with `err` would fail every lookup alike, so a bulk pass asks it no
/// more.
fn fails_every_lookup(err: &MetadataError) -> bool {
    matches!(
        err,
        MetadataError::ProviderUnavailable
            | MetadataError::RateLimited { .. }
            | MetadataError::ProviderKeyRefused
    )
}

/// [`describe`] in the background, at the providers' pace however long that takes; how it went is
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
            &HashSet::new(),
            Caller::BulkPass,
            SystemTime::now(),
        )
        .await;
        log_described(&series, described);
    })
}

/// Logs that describing the series' volumes failed, if it did; what each provider gave, or how it
/// failed, was logged as it answered.
pub fn log_described(series: &ClearedSeries, described: Result<Described, AppErrors>) {
    if let Err(err) = described {
        tracing::warn!(
            "The volumes of series {} couldn't be described: {err}",
            series.series_id()
        );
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
        .map_err(bookserver_core::database_related_scripts::db::logged(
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
        bookserver_core::database_related_scripts::db::logged(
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
        book_models::UNKNOWN_AUTHOR,
        metadata::{clear_with_provider, request_key, MetadataProvider},
        test_support::ProviderStub,
    };
    use bookserver_core::scanner::scan::match_key;
    use bookserver_core::{
        database_related_scripts::db_providers,
        db::convert_system_time_to_unix_time,
        test_support::{capture_logs_of, TempDatabase},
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
    /// its English name and article, and each article's lead. The series' item holds AniList's id
    /// 33807 and MangaUpdates' 51239621230, its first book's item Open Library's work OL82563W,
    /// and two items hold AniList's 2.
    async fn harry_potter() -> ProviderStub {
        ProviderStub::routing(harry_potter_answer).await
    }

    /// [`harry_potter`]'s answer to the request `uri`.
    fn harry_potter_answer(uri: &str) -> Response {
        if uri.starts_with("/wikipedia/") {
            let titles = parameter(uri, "titles").unwrap_or_default();
            let pages: Vec<Value> = titles
                .split('|')
                .map(|title| json!({ "title": title, "extract": format!("The lead of {title}.") }))
                .collect();
            return json_answer(json!({ "query": { "pages": pages } }));
        }
        if parameter(uri, "list").as_deref() == Some("search") {
            let hits: &[&str] = match parameter(uri, "srsearch").as_deref() {
                Some("haswbstatement:P179=Q8337") => &["Q43361", "Q47209", "Q47598"],
                Some("haswbstatement:P8731=33807" | "haswbstatement:P11149=njeqwry") => &["Q8337"],
                Some("haswbstatement:P648=OL82563W") => &["Q43361"],
                Some("haswbstatement:P8731=2") => &["Q1", "Q2"],
                _ => &[],
            };
            let hits: Vec<Value> = hits.iter().map(|id| json!({ "title": id })).collect();
            return json_answer(json!({ "query": { "search": hits } }));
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
    }

    /// A book of a series: its volume number, its description and its display title.
    type Book<'a> = (Option<i64>, Option<&'a str>, Option<&'a str>);

    /// A series of `temp` in a books library, holding `books`, cleared for Wikidata.
    fn series_with(temp: &TempDatabase, books: &[Book]) -> ClearedSeries {
        series_in(temp, "books", MetadataProvider::Wikidata, books)
    }

    /// A series of `temp` in a library of `library_type`, holding `books`, cleared for `provider`.
    fn series_in(
        temp: &TempDatabase,
        library_type: &'static str,
        provider: MetadataProvider,
        books: &[Book],
    ) -> ClearedSeries {
        named_series_in(
            temp,
            library_type,
            provider,
            ("Harry Potter", "J. K. Rowling"),
            books,
        )
    }

    /// As [`series_in`], the series named and its books written as `(name, author)` says.
    fn named_series_in(
        temp: &TempDatabase,
        library_type: &'static str,
        provider: MetadataProvider,
        (name, author): (&'static str, &'static str),
        books: &[Book],
    ) -> ClearedSeries {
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
                    "INSERT INTO library (library_name, library_type) VALUES ('Shelf', ?1)",
                    [library_type],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO series (name, match_key) VALUES (?1, ?2)",
                    [name, &match_key(name)],
                )
                .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, series],
                )
                .unwrap();
                for (index, (volume, description, title)) in books.iter().enumerate() {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         series, volume_number, description, display_title) \
                         VALUES (?6, ?7, 'epub', 'en', '', ?1, ?2, ?3, ?4, ?5)",
                        params![
                            format!("/books/{series}/{index}.epub"),
                            series,
                            volume,
                            description,
                            title,
                            name,
                            author
                        ],
                    )
                    .unwrap();
                }
                clear_with_provider(conn, series, Some(provider))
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
        described(temp, stub, series, "Q8337", &HashSet::new())
            .await
            .unwrap()
            .filled
    }

    /// How describing the series through its entry `external_id` went, no provider in `given_up`
    /// asked.
    async fn described(
        temp: &TempDatabase,
        stub: &ProviderStub,
        series: &ClearedSeries,
        external_id: &str,
        given_up: &HashSet<MetadataProvider>,
    ) -> Result<Described, AppErrors> {
        describe(
            &temp.db,
            &providers_at(stub),
            series,
            external_id,
            given_up,
            Caller::BulkPass,
            SystemTime::now(),
        )
        .await
    }

    /// The requests Wikidata and Wikipedia got, of all the stub got.
    fn wikimedia_seen(stub: &ProviderStub) -> Vec<String> {
        stub.seen()
            .into_iter()
            .map(|request| request.uri)
            .filter(|uri| uri.starts_with("/w/api.php") || uri.starts_with("/wikipedia/"))
            .collect()
    }

    /// What each search Wikidata got looked for.
    fn searches(stub: &ProviderStub) -> Vec<String> {
        stub.seen()
            .into_iter()
            .filter_map(|request| parameter(&request.uri, "srsearch"))
            .collect()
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
                bookserver_core::database_related_scripts::db_providers::keep(
                    conn,
                    MetadataProvider::Wikidata.as_str(),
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

    #[tokio::test]
    async fn a_provider_that_fails_as_every_lookup_would_is_noted_and_the_books_stay_as_they_are() {
        let temp = TempDatabase::open();
        let stub = ProviderStub::answering(StatusCode::SERVICE_UNAVAILABLE, &[], "").await;
        let series = series_with(&temp, &[(Some(1), None, None)]);

        let (described, logs) =
            capture_logs_of(described(&temp, &stub, &series, "Q8337", &HashSet::new())).await;

        assert_eq!(
            described.unwrap(),
            Described {
                filled: Filled::default(),
                failed: vec![MetadataProvider::Wikidata, MetadataProvider::OpenLibrary],
            },
            "a source that fails leaves the next to run"
        );
        assert!(logs.contains("couldn't be described by wikidata"), "{logs}");
        assert!(
            logs.contains("couldn't be described by openlibrary"),
            "{logs}"
        );
        assert_eq!(books(&temp), [(Some(1), None, None)]);
    }

    #[tokio::test]
    async fn a_failure_of_this_series_alone_is_logged_but_not_noted() {
        let temp = TempDatabase::open();
        let stub = harry_potter().await;
        let series = series_with(&temp, &[(Some(1), None, None)]);

        let (described, logs) = capture_logs_of(described(
            &temp,
            &stub,
            &series,
            "not an item",
            &HashSet::new(),
        ))
        .await;

        assert_eq!(described.unwrap(), Described::default());
        assert!(logs.contains("couldn't be described by wikidata"), "{logs}");
        assert!(
            wikimedia_seen(&stub).is_empty(),
            "an id that isn't an item is never sent"
        );
    }

    #[tokio::test]
    async fn a_series_matched_elsewhere_is_described_through_the_wikidata_item_holding_its_id() {
        use MetadataProvider::{AniList, MangaUpdates};
        for (provider, external_id, searched) in [
            (AniList, "33807", "haswbstatement:P8731=33807"),
            (MangaUpdates, "51239621230", "haswbstatement:P11149=njeqwry"),
        ] {
            let temp = TempDatabase::open();
            let stub = harry_potter().await;
            let series = series_in(
                &temp,
                "manga",
                provider,
                &[
                    (Some(1), None, None),
                    (Some(2), Some("From the file"), Some("From the file")),
                ],
            );

            let described = described(&temp, &stub, &series, external_id, &HashSet::new()).await;

            assert_eq!(
                described.unwrap(),
                Described {
                    filled: Filled {
                        named: 1,
                        described: 1
                    },
                    failed: Vec::new(),
                },
                "{provider:?}"
            );
            assert_eq!(
                books(&temp),
                [
                    (
                        Some(1),
                        some("The lead of Philosopher's Stone."),
                        some("Harry Potter and the Philosopher's Stone")
                    ),
                    (Some(2), some("From the file"), some("From the file")),
                ]
            );
            assert_eq!(
                searches(&stub),
                [searched, "haswbstatement:P179=Q8337"],
                "{provider:?}"
            );
            assert_eq!(
                stub.seen().len(),
                4,
                "the item, its parts, the parts' items and one lead; {provider:?} itself was \
                 asked nothing, as it describes no volumes"
            );
        }
    }

    #[tokio::test]
    async fn an_open_library_work_leads_through_its_item_to_the_series_it_is_part_of() {
        let temp = TempDatabase::open();
        let stub = harry_potter().await;
        let series = series_in(
            &temp,
            "books",
            MetadataProvider::OpenLibrary,
            &[(Some(3), None, None)],
        );

        let described = described(&temp, &stub, &series, "OL82563W", &HashSet::new()).await;

        assert_eq!(described.unwrap().filled.described, 1);
        assert_eq!(
            books(&temp),
            [(
                Some(3),
                some("The lead of Prisoner of Azkaban."),
                some("Harry Potter and the Prisoner of Azkaban")
            )]
        );
        assert_eq!(
            searches(&stub),
            ["haswbstatement:P648=OL82563W", "haswbstatement:P179=Q8337"]
        );
        let hop = &stub.seen()[1].uri;
        assert_eq!(parameter(hop, "ids").as_deref(), Some("Q43361"));
        assert_eq!(parameter(hop, "props").as_deref(), Some("claims"));
    }

    #[tokio::test]
    async fn an_id_no_item_holds_or_two_items_hold_asks_wikidata_nothing_more() {
        for external_id in ["1", "2"] {
            let temp = TempDatabase::open();
            let stub = harry_potter().await;
            let series = series_in(
                &temp,
                "manga",
                MetadataProvider::AniList,
                &[(Some(1), None, None)],
            );

            let described = described(&temp, &stub, &series, external_id, &HashSet::new()).await;

            assert_eq!(described.unwrap(), Described::default());
            assert_eq!(
                searches(&stub),
                [format!("haswbstatement:P8731={external_id}")]
            );
            assert_eq!(wikimedia_seen(&stub).len(), 1);
            assert_eq!(books(&temp), [(Some(1), None, None)]);
        }
    }

    #[tokio::test]
    async fn a_match_wikidata_has_no_property_for_asks_wikidata_nothing() {
        let temp = TempDatabase::open();
        let stub = harry_potter().await;
        let series = series_in(
            &temp,
            "manga",
            MetadataProvider::MangaDex,
            &[(Some(1), None, None)],
        );

        let described = described(
            &temp,
            &stub,
            &series,
            "a1c7c817-4e59-43b7-9365-09675a149a6f",
            &HashSet::new(),
        )
        .await;

        assert_eq!(described.unwrap(), Described::default());
        assert!(wikimedia_seen(&stub).is_empty(), "{:?}", stub.seen());
    }

    #[tokio::test]
    async fn which_item_holds_an_id_is_kept_with_its_parts() {
        let temp = TempDatabase::open();
        let stub = harry_potter().await;
        let series = series_in(
            &temp,
            "manga",
            MetadataProvider::AniList,
            &[(Some(9), None, None)],
        );
        let none_held = series_in(
            &temp,
            "manga",
            MetadataProvider::AniList,
            &[(Some(1), None, None)],
        );

        described(&temp, &stub, &series, "33807", &HashSet::new())
            .await
            .unwrap();
        described(&temp, &stub, &none_held, "1", &HashSet::new())
            .await
            .unwrap();
        let asked = stub.seen().len();
        described(&temp, &stub, &series, "33807", &HashSet::new())
            .await
            .unwrap();
        described(&temp, &stub, &none_held, "1", &HashSet::new())
            .await
            .unwrap();

        assert_eq!(
            asked,
            5,
            "the item, its parts and their items, one Open Library search for both series' name, \
             and the search for 1: {:?}",
            stub.seen()
        );
        assert_eq!(
            stub.seen().len(),
            asked,
            "volume 9 is looked for in the parts kept, and that no item holds 1 is kept too"
        );
    }

    #[tokio::test]
    async fn wikidata_failing_as_every_lookup_would_is_noted_and_given_up_on_is_not_asked() {
        let temp = TempDatabase::open();
        let down = ProviderStub::answering(StatusCode::SERVICE_UNAVAILABLE, &[], "").await;
        let series = series_in(
            &temp,
            "manga",
            MetadataProvider::AniList,
            &[(Some(1), None, None)],
        );

        let failed = described(&temp, &down, &series, "33807", &HashSet::new()).await;

        assert_eq!(
            failed.unwrap(),
            Described {
                filled: Filled::default(),
                failed: vec![MetadataProvider::Wikidata, MetadataProvider::OpenLibrary],
            }
        );

        let stub = harry_potter().await;
        let given_up = HashSet::from([MetadataProvider::Wikidata]);
        let skipped = described(&temp, &stub, &series, "33807", &given_up).await;
        assert_eq!(skipped.unwrap(), Described::default());
        assert!(wikimedia_seen(&stub).is_empty(), "{:?}", stub.seen());

        let only_its_match = HashSet::from([MetadataProvider::AniList]);
        let asked = described(&temp, &stub, &series, "33807", &only_its_match).await;
        assert_eq!(
            asked.unwrap().filled.described,
            1,
            "Wikidata is still asked"
        );
    }

    #[tokio::test]
    async fn a_series_made_sensitive_after_it_was_cleared_asks_wikidata_nothing() {
        let temp = TempDatabase::open();
        let stub = harry_potter().await;
        let series = series_in(
            &temp,
            "manga",
            MetadataProvider::AniList,
            &[(Some(1), None, None)],
        );
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("UPDATE series SET is_sensitive = 1", [])
                    .unwrap();
                Ok(())
            })
            .unwrap();

        let described = described(&temp, &stub, &series, "33807", &HashSet::new()).await;

        assert_eq!(described.unwrap(), Described::default());
        assert!(
            stub.seen().is_empty(),
            "nor Open Library: {:?}",
            stub.seen()
        );
    }

    #[tokio::test]
    async fn a_provider_given_up_on_is_not_asked() {
        let temp = TempDatabase::open();
        let stub = harry_potter().await;
        let series = series_with(&temp, &[(Some(1), None, None)]);

        let described = described(
            &temp,
            &stub,
            &series,
            "Q8337",
            &HashSet::from([MetadataProvider::Wikidata]),
        )
        .await;

        assert_eq!(described.unwrap(), Described::default());
        assert!(wikimedia_seen(&stub).is_empty(), "{:?}", stub.seen());
        assert_eq!(books(&temp), [(Some(1), None, None)]);
    }

    /// Open Library's stand-in for the English works titled like Vinland Saga and B.P.R.D., with
    /// the traps an English search for Vinland Saga showed on 2026-12-11; each work's page
    /// describes it, but OL18W's. Wikidata holds none of their series' ids.
    async fn open_library() -> ProviderStub {
        ProviderStub::routing(|uri| {
            if let Some(page) = uri.strip_prefix("/works/") {
                let id = page.trim_end_matches(".json");
                if id == "OL18W" {
                    return json_answer(json!({ "key": format!("/works/{id}") }));
                }
                return json_answer(json!({ "description": format!("The description of {id}.") }));
            }
            if uri.starts_with("/search.json") {
                let yukimura = "幸村誠 (Makoto Yukimura)";
                let work = |id: &str, title: &str, author: &str, language: &str| {
                    json!({
                        "key": format!("/works/{id}"),
                        "title": title,
                        "author_name": [author],
                        "language": [language],
                    })
                };
                let docs = match parameter(uri, "title").as_deref() {
                    Some("Vinland Saga") => vec![
                        work("OL11W", "Vinland Saga Vol. 4", yukimura, "spa"),
                        work("OL12W", "Vinland Saga Tome 8", yukimura, "eng"),
                        work("OL13W", "The Vinland Sagas", "Keneva Kunz", "eng"),
                        work("OL14W", "Vinland Saga Vol. 11", "Notebook Press", "eng"),
                        work("OL15W", "Vinland Saga Deluxe, Book 7", yukimura, "eng"),
                        work("OL16W", "Vinland Saga, Vol. 4: Thorfinn", yukimura, "eng"),
                        work("OL17W", "Vinland Saga, Vol. 1", yukimura, "eng"),
                        work("OL18W", "Vinland Saga 2", yukimura, "eng"),
                        work("OL19W", "Vinland Saga, Vol. 4", yukimura, "eng"),
                    ],
                    Some("B.P.R.D.") => {
                        vec![work("OL21W", "B.P.R.D. Volume 1", "Mike Mignola", "eng")]
                    }
                    _ => Vec::new(),
                };
                return json_answer(json!({ "docs": docs }));
            }
            json_answer(json!({ "query": { "search": [] } }))
        })
        .await
    }

    /// The paths of the work pages Open Library was asked for.
    fn pages_asked(stub: &ProviderStub) -> Vec<String> {
        stub.seen()
            .into_iter()
            .map(|request| request.uri)
            .filter(|uri| uri.starts_with("/works/"))
            .collect()
    }

    /// The series' books' searches Open Library got.
    fn open_library_searches(stub: &ProviderStub) -> usize {
        stub.seen()
            .iter()
            .filter(|request| request.uri.starts_with("/search.json"))
            .count()
    }

    #[tokio::test]
    async fn a_volume_takes_the_description_of_the_first_english_work_titled_as_it_by_its_author() {
        let temp = TempDatabase::open();
        let stub = open_library().await;
        let series = named_series_in(
            &temp,
            "manga",
            MetadataProvider::AniList,
            ("Vinland Saga", "Makoto Yukimura"),
            &[
                (Some(1), Some("From the file"), None),
                (Some(2), None, None),
                (Some(4), None, None),
                (Some(7), None, None),
                (Some(8), None, None),
                (Some(11), None, None),
            ],
        );

        let first = described(&temp, &stub, &series, "1", &HashSet::new()).await;

        assert_eq!(
            first.unwrap(),
            Described {
                filled: Filled {
                    named: 0,
                    described: 1
                },
                failed: Vec::new(),
            }
        );
        assert_eq!(
            books(&temp),
            [
                (Some(1), some("From the file"), None),
                (Some(2), None, None),
                (Some(4), some("The description of OL16W."), None),
                (Some(7), None, None),
                (Some(8), None, None),
                (Some(11), None, None),
            ],
            "not the Spanish 4, the French tome 8, the Norse sagas, someone else's 11 nor the \
             omnibus's book 7; 2's work describes nothing, and Open Library names no volume"
        );
        assert_eq!(
            pages_asked(&stub),
            ["/works/OL18W.json", "/works/OL16W.json"],
            "smallest volume first, only those without a description, each its number's first work"
        );
        assert_eq!(
            open_library_searches(&stub),
            1,
            "one search for the whole series"
        );

        let asked = stub.seen().len();
        described(&temp, &stub, &series, "1", &HashSet::new())
            .await
            .unwrap();
        assert_eq!(
            stub.seen().len(),
            asked,
            "the search and the pages are kept"
        );
    }

    #[tokio::test]
    async fn a_comics_volume_takes_its_description_from_a_work_by_one_of_its_writers() {
        let temp = TempDatabase::open();
        let stub = open_library().await;
        let series = named_series_in(
            &temp,
            "comics",
            MetadataProvider::Wikidata,
            ("B.P.R.D.", "Mike Mignola, John Arcudi"),
            &[(Some(1), None, None)],
        );

        let described = described(&temp, &stub, &series, "Q1", &HashSet::new()).await;

        assert_eq!(described.unwrap().filled.described, 1);
        assert_eq!(
            books(&temp),
            [(Some(1), some("The description of OL21W."), None)]
        );
    }

    #[tokio::test]
    async fn open_library_is_asked_nothing_without_an_author_or_once_given_up_on() {
        for (author, given_up) in [
            (UNKNOWN_AUTHOR, HashSet::new()),
            (
                "Makoto Yukimura",
                HashSet::from([MetadataProvider::OpenLibrary]),
            ),
        ] {
            let temp = TempDatabase::open();
            let stub = open_library().await;
            let series = named_series_in(
                &temp,
                "manga",
                MetadataProvider::AniList,
                ("Vinland Saga", author),
                &[(Some(4), None, None)],
            );

            let described = described(&temp, &stub, &series, "1", &given_up).await;

            assert_eq!(described.unwrap(), Described::default());
            assert_eq!(open_library_searches(&stub), 0, "{author} {given_up:?}");
            assert!(pages_asked(&stub).is_empty());
        }
    }

    #[tokio::test]
    async fn a_volume_wikidata_described_is_not_asked_of_open_library() {
        let temp = TempDatabase::open();
        let stub = ProviderStub::routing(|uri| {
            if uri.starts_with("/search.json") {
                let work = |id: &str, title: &str| {
                    json!({
                        "key": format!("/works/{id}"),
                        "title": title,
                        "author_name": ["J. K. Rowling"],
                        "language": ["eng"],
                    })
                };
                return json_answer(json!({ "docs": [
                    work("OL1W", "Harry Potter 1"),
                    work("OL9W", "Harry Potter 9"),
                ] }));
            }
            if let Some(page) = uri.strip_prefix("/works/") {
                let id = page.trim_end_matches(".json");
                return json_answer(json!({ "description": format!("Open Library's {id}.") }));
            }
            harry_potter_answer(uri)
        })
        .await;
        let series = series_in(
            &temp,
            "manga",
            MetadataProvider::AniList,
            &[(Some(1), None, None), (Some(9), None, None)],
        );

        described(&temp, &stub, &series, "33807", &HashSet::new())
            .await
            .unwrap();

        let descriptions: Vec<Option<String>> = books(&temp)
            .into_iter()
            .map(|(_, description, _)| description)
            .collect();
        assert_eq!(
            descriptions,
            [
                some("The lead of Philosopher's Stone."),
                some("Open Library's OL9W.")
            ]
        );
        assert_eq!(pages_asked(&stub), ["/works/OL9W.json"]);
    }

    /// As [`named_series_in`], for a provider that answers only with a key, which is stored first.
    /// Its books' author is unknown, so Open Library is asked nothing.
    fn keyed_series_in(
        temp: &TempDatabase,
        library_type: &'static str,
        provider: MetadataProvider,
        books: &[Book],
    ) -> ClearedSeries {
        temp.db
            .setup_new_transaction(move |conn| {
                let key = bookserver_core::providers::keys::ProviderKey::new("key").unwrap();
                let sealed = crate::test_support::test_provider_keys()
                    .seal(provider.as_str(), &key)
                    .unwrap();
                Ok(db_providers::keep_key(conn, provider.as_str(), &sealed, 1)?)
            })
            .unwrap();
        named_series_in(
            temp,
            library_type,
            provider,
            ("Saga", UNKNOWN_AUTHOR),
            books,
        )
    }

    /// Metron's stand-in for Saga (2020): issues 1 to 4 on one list page; issue 3 gone since, and
    /// issue 4 without a description.
    async fn metron_saga() -> ProviderStub {
        ProviderStub::routing(|uri| {
            let issue = |name: &str, desc: &str| {
                json_answer(json!({ "title": "", "name": [name], "desc": desc }))
            };
            match uri {
                "/series/2020/issue_list/?page=1" => json_answer(json!({
                    "next": null,
                    "results": [
                        { "id": 101, "number": "1" },
                        { "id": 102, "number": "2" },
                        { "id": 103, "number": "3" },
                        { "id": 104, "number": "4" },
                    ],
                })),
                "/issue/101/" => issue("Chapter One", "Marko and Alana meet."),
                "/issue/102/" => issue("Chapter Two", "Prince Robot hunts."),
                "/issue/104/" => issue("Chapter Four", ""),
                _ => (StatusCode::NOT_FOUND, "").into_response(),
            }
        })
        .await
    }

    /// The requests Metron's issue list and issue pages got, of all the stub got.
    fn metron_seen(stub: &ProviderStub) -> Vec<String> {
        stub.seen()
            .into_iter()
            .map(|request| request.uri)
            .filter(|uri| uri.starts_with("/series/") || uri.starts_with("/issue/"))
            .collect()
    }

    #[tokio::test]
    async fn a_series_matched_through_metron_takes_its_issues_names_and_descriptions() {
        let temp = TempDatabase::open();
        let stub = metron_saga().await;
        let series = keyed_series_in(
            &temp,
            "comics",
            MetadataProvider::Metron,
            &[
                (Some(1), None, None),
                (Some(2), Some("Its own."), None),
                (Some(3), None, None),
                (Some(4), None, Some("Set by hand")),
                (Some(5), None, None),
                (None, None, None),
            ],
        );

        let described = described(&temp, &stub, &series, "2020", &HashSet::new())
            .await
            .unwrap();

        assert_eq!(
            described,
            Described {
                filled: Filled {
                    named: 2,
                    described: 1
                },
                failed: vec![],
            }
        );
        assert_eq!(
            books(&temp),
            [
                (Some(1), some("Marko and Alana meet."), some("Chapter One")),
                (Some(2), some("Its own."), some("Chapter Two")),
                (Some(3), None, None),
                (Some(4), None, some("Set by hand")),
                (Some(5), None, None),
                (None, None, None),
            ],
            "an issue gone since is passed over, and an empty description gives nothing"
        );
        assert_eq!(
            metron_seen(&stub),
            [
                "/series/2020/issue_list/?page=1",
                "/issue/101/",
                "/issue/102/",
                "/issue/103/",
                "/issue/104/",
            ],
            "only the issues a book wants, and none the list lacks"
        );
        assert!(stub
            .seen()
            .iter()
            .all(|request| request.authorization.as_deref() == Some("Bearer key")));
    }

    #[tokio::test]
    async fn metrons_list_and_issues_are_kept_so_a_second_run_asks_only_what_failed() {
        let temp = TempDatabase::open();
        let stub = metron_saga().await;
        let series = keyed_series_in(
            &temp,
            "comics",
            MetadataProvider::Metron,
            &[(Some(3), None, None), (Some(4), None, None)],
        );
        described(&temp, &stub, &series, "2020", &HashSet::new())
            .await
            .unwrap();
        let first = metron_seen(&stub).len();

        described(&temp, &stub, &series, "2020", &HashSet::new())
            .await
            .unwrap();

        assert_eq!(
            metron_seen(&stub)[first..],
            ["/issue/103/"],
            "a failure isn't kept; issue 4's answer without a description is"
        );
    }

    #[tokio::test]
    async fn a_run_asks_metron_for_fifty_issues_at_most_and_the_next_for_the_rest() {
        let temp = TempDatabase::open();
        let stub = ProviderStub::routing(|uri| {
            if uri == "/series/2020/issue_list/?page=1" {
                let issues: Vec<Value> = (1..=60)
                    .map(|number| json!({ "id": 1000 + number, "number": number.to_string() }))
                    .collect();
                return json_answer(json!({ "next": null, "results": issues }));
            }
            let id = uri.trim_start_matches("/issue/").trim_end_matches('/');
            json_answer(json!({ "name": [], "desc": format!("Issue {id}.") }))
        })
        .await;
        let sixty: Vec<Book> = (1..=60).map(|number| (Some(number), None, None)).collect();
        let series = keyed_series_in(&temp, "comics", MetadataProvider::Metron, &sixty);
        let pages = |stub: &ProviderStub| {
            metron_seen(stub)
                .iter()
                .filter(|uri| uri.starts_with("/issue/"))
                .count()
        };

        let first = described(&temp, &stub, &series, "2020", &HashSet::new())
            .await
            .unwrap();
        assert_eq!(first.filled.described, 50);
        assert_eq!(pages(&stub), 50);

        let second = described(&temp, &stub, &series, "2020", &HashSet::new())
            .await
            .unwrap();
        assert_eq!(
            second.filled.described, 10,
            "the names Metron never gives don't hold the rest back: kept pages cost no request"
        );
        assert_eq!(pages(&stub), 60);
        assert_eq!(
            books(&temp)[59],
            (Some(60), some("Issue 1060."), None),
            "the smallest numbers first"
        );
    }

    #[tokio::test]
    async fn metron_refusing_its_key_is_noted_and_the_books_stay_as_they_are() {
        let temp = TempDatabase::open();
        let stub = ProviderStub::answering(StatusCode::UNAUTHORIZED, &[], "").await;
        let series = keyed_series_in(
            &temp,
            "comics",
            MetadataProvider::Metron,
            &[(Some(1), None, None)],
        );

        let described = described(&temp, &stub, &series, "2020", &HashSet::new())
            .await
            .unwrap();

        assert_eq!(described.failed, [MetadataProvider::Metron]);
        assert_eq!(books(&temp), [(Some(1), None, None)]);
    }

    /// Comic Vine's stand-in for Saga (49901): issues 1 to 3 on one page; Wikidata, which it asks
    /// after, knows no item holding the volume's id.
    async fn comicvine_saga() -> ProviderStub {
        ProviderStub::routing(|uri| {
            if uri.starts_with("/issues/") {
                return json_answer(json!({
                    "status_code": 1,
                    "number_of_total_results": 3,
                    "results": [
                        { "issue_number": "1", "name": "Chapter One",
                          "description": "<p>Marko and Alana meet.</p><h4>Collected in</h4>" },
                        { "issue_number": "2", "name": "Chapter Two", "description": null },
                        { "issue_number": "3", "name": "Chapter Three",
                          "description": null, "deck": "Prince Robot hunts." },
                    ],
                }));
            }
            json_answer(json!({}))
        })
        .await
    }

    fn issue_lists_seen(stub: &ProviderStub) -> usize {
        stub.seen()
            .iter()
            .filter(|request| request.uri.starts_with("/issues/"))
            .count()
    }

    #[tokio::test]
    async fn a_series_matched_through_comic_vine_takes_its_issues_from_one_list_kept_for_the_next_run(
    ) {
        let temp = TempDatabase::open();
        let stub = comicvine_saga().await;
        let series = keyed_series_in(
            &temp,
            "comics",
            MetadataProvider::ComicVine,
            &[
                (Some(1), None, None),
                (Some(2), Some("Its own."), None),
                (Some(3), None, Some("Set by hand")),
                (Some(4), None, None),
            ],
        );

        let first = described(&temp, &stub, &series, "49901", &HashSet::new())
            .await
            .unwrap();

        assert_eq!(
            first.filled,
            Filled {
                named: 2,
                described: 2
            }
        );
        assert_eq!(
            books(&temp),
            [
                (Some(1), some("Marko and Alana meet."), some("Chapter One")),
                (Some(2), some("Its own."), some("Chapter Two")),
                (Some(3), some("Prince Robot hunts."), some("Set by hand")),
                (Some(4), None, None),
            ]
        );
        assert_eq!(issue_lists_seen(&stub), 1);

        described(&temp, &stub, &series, "49901", &HashSet::new())
            .await
            .unwrap();
        assert_eq!(
            issue_lists_seen(&stub),
            1,
            "the kept list answers the next run"
        );
    }

    #[tokio::test]
    async fn a_manga_series_matched_through_comic_vine_takes_its_volumes_issues() {
        let temp = TempDatabase::open();
        let stub = comicvine_saga().await;
        let series = keyed_series_in(
            &temp,
            "manga",
            MetadataProvider::ComicVine,
            &[(Some(1), None, None)],
        );

        let described = described(&temp, &stub, &series, "49901", &HashSet::new())
            .await
            .unwrap();

        assert_eq!(described.filled.described, 1);
        assert_eq!(
            books(&temp),
            [(Some(1), some("Marko and Alana meet."), some("Chapter One"))]
        );
    }
}
