//! The bulk pass: looks up the series of its scope and merges the one candidate whose title is the
//! series' name — exactly, else but for spaces and punctuation; of several, the one by one of its
//! books' authors. A fill looks up the series never matched and fills only what they lack; a
//! re-match looks up every series an admin didn't match, asks afresh, and replaces their details.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    future::Future,
    sync::Arc,
    time::SystemTime,
};

use rusqlite::Connection;

use super::{
    clear, clear_with_provider,
    merge::{merge, MatchedBy, MergeMode},
    metadata_jobs::{MetadataJobs, ProgressReporter},
    provider_of_library, volumes, Caller, Candidate, ClearedSeries, Kept, MetadataProvider,
    MetadataProviders, TitleMatch,
};
use crate::{
    data_models::metadata_model::{
        BulkPassMode, BulkPassOutcome, BulkPassProgress, BulkPassScope, BulkPassStatus,
    },
    database_related_scripts::db_metadata,
    db::{convert_system_time_to_unix_time, Database},
    error_types::{AppErrors, DatabaseError, MetadataError},
    models::{BookMetadata, LibraryMetadata, UNKNOWN_AUTHOR},
    routes::covers::series_cover,
    scanner::{cover_image_retriever::Covers, folder_scanner::match_key},
};

/// A provider that failed this many lookups in a row is taken to be down: the pass asks it no more
/// rather than wait out a timeout for each of its series left.
const FAILURES_IN_A_ROW: usize = 5;

/// The scope of a pass over the library `library_id`. Refused for a sensitive library, and for
/// one with no provider to look its series up through.
pub fn library_scope(conn: &Connection, library_id: i64) -> Result<BulkPassScope, AppErrors> {
    let library = Database::get_entry_with_connection::<LibraryMetadata>(conn, library_id)?;
    if library.is_sensitive {
        return Err(MetadataError::SensitiveItem.into());
    }
    if provider_of_library(library.library_type, library.metadata_provider).is_none() {
        return Err(MetadataError::NoProvider.into());
    }
    Ok(BulkPassScope::Library(library_id))
}

/// Starts a pass over `scope` in `mode` in the background through `jobs`, unless one runs, and
/// answers the status that shows it running.
pub fn start(
    jobs: &MetadataJobs,
    db: Arc<Database>,
    providers: MetadataProviders,
    covers: Covers,
    scope: BulkPassScope,
    mode: BulkPassMode,
) -> Result<BulkPassStatus, MetadataError> {
    jobs.request(scope, mode, move |reporter| {
        run(db, providers, covers, scope, mode, reporter)
    })
}

/// Whether a pass in `mode` may answer from what the providers answered within 30 days.
fn kept_answers(mode: BulkPassMode) -> Kept {
    match mode {
        BulkPassMode::FillGaps => Kept::Use,
        BulkPassMode::Rematch => Kept::Refresh,
    }
}

/// Which fields a pass in `mode` writes when it merges a match.
fn merge_mode(mode: BulkPassMode) -> MergeMode {
    match mode {
        BulkPassMode::FillGaps => MergeMode::FillGaps,
        BulkPassMode::Rematch => MergeMode::ReplaceDetails,
    }
}

/// Deletes the cached answers no longer fresh, then looks up each series in `scope` that `mode`
/// picks — never matched, or not matched by an admin — one after another at its provider's pace,
/// and reports after each. A provider that failed `FAILURES_IN_A_ROW` lookups in a row is asked no
/// more: its series left count as failed, and the others' are looked up as before. A fill then
/// describes the volumes added to series matched before it, through their match.
async fn run(
    db: Arc<Database>,
    providers: MetadataProviders,
    covers: Covers,
    scope: BulkPassScope,
    mode: BulkPassMode,
    reporter: ProgressReporter,
) -> BulkPassOutcome {
    let started = convert_system_time_to_unix_time(SystemTime::now());
    let library_id = match scope {
        BulkPassScope::All => None,
        BulkPassScope::Library(library_id) => Some(library_id),
    };
    let listed = Arc::clone(&db)
        .transact(move |conn| {
            db_metadata::delete_expired(conn, started)?;
            Ok(match mode {
                BulkPassMode::FillGaps => (
                    db_metadata::unmatched_series(conn, library_id)?,
                    // Listed now, so a series this pass matches — described with its match — isn't
                    // asked again.
                    db_metadata::matched_with_undescribed_volumes(conn, library_id)?,
                ),
                BulkPassMode::Rematch => {
                    (db_metadata::rematch_series(conn, library_id)?, Vec::new())
                }
            })
        })
        .await;
    // Logged where it became a `DatabaseError`.
    let Ok((series_ids, undescribed)) = listed else {
        return BulkPassOutcome::Failed;
    };

    let mut progress = BulkPassProgress {
        series: series_ids.len(),
        ..BulkPassProgress::default()
    };
    reporter.report(progress);
    let mut failures_in_a_row: HashMap<MetadataProvider, usize> = HashMap::new();
    let mut given_up: HashSet<MetadataProvider> = HashSet::new();
    for series_id in series_ids {
        let (outcome, provider) = look_up(
            &db,
            &providers,
            &covers,
            series_id,
            mode,
            &given_up,
            SystemTime::now(),
        )
        .await;
        match outcome {
            SeriesOutcome::Matched => progress.matched += 1,
            SeriesOutcome::Unmatched => progress.unmatched += 1,
            SeriesOutcome::Sensitive => progress.sensitive += 1,
            SeriesOutcome::NoProvider => progress.no_provider += 1,
            SeriesOutcome::KeyMissing => progress.key_missing += 1,
            SeriesOutcome::Skipped => {}
            SeriesOutcome::ProviderFailed
            | SeriesOutcome::ProviderGivenUp
            | SeriesOutcome::Failed => progress.failed += 1,
        }
        if let Some(provider) = provider {
            let failures = failures_in_a_row.entry(provider).or_default();
            match outcome {
                SeriesOutcome::Matched | SeriesOutcome::Unmatched => *failures = 0,
                SeriesOutcome::ProviderFailed => *failures += 1,
                _ => {}
            }
            if *failures == FAILURES_IN_A_ROW && given_up.insert(provider) {
                tracing::warn!(
                    "The bulk pass asks {} no more: it failed {FAILURES_IN_A_ROW} lookups in a row",
                    provider.as_str()
                );
            }
        }
        reporter.report(progress);
    }
    describe_matched(&db, &providers, undescribed, &given_up).await;
    if given_up.is_empty() {
        BulkPassOutcome::Completed
    } else {
        BulkPassOutcome::ProviderUnavailable
    }
}

/// What looking up one series came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SeriesOutcome {
    Matched,
    Unmatched,
    Sensitive,
    NoProvider,
    /// Its provider answers only with a key, and none is set.
    KeyMissing,
    /// Deleted, or matched by an admin, while it was looked up.
    Skipped,
    /// The provider failed — for a 429, a second time.
    ProviderFailed,
    /// Not asked: its provider is one the pass gave up on.
    ProviderGivenUp,
    /// Something else failed: the database, mostly.
    Failed,
}

/// Clears the series, then looks it up and merges its single best match, as `look_up_and_merge`
/// does — unless its provider is one of `given_up`. Says what that came to, and through which
/// provider once the series was cleared.
async fn look_up(
    db: &Arc<Database>,
    providers: &MetadataProviders,
    covers: &Covers,
    series_id: i64,
    mode: BulkPassMode,
    given_up: &HashSet<MetadataProvider>,
    now: SystemTime,
) -> (SeriesOutcome, Option<MetadataProvider>) {
    let series = match Arc::clone(db)
        .read(move |conn| clear(conn, series_id))
        .await
    {
        Ok(series) => series,
        Err(err) => return (outcome_of(err), None),
    };
    let provider = series.provider();
    if given_up.contains(&provider) {
        return (SeriesOutcome::ProviderGivenUp, Some(provider));
    }
    let outcome = match look_up_and_merge(db, providers, covers, series, mode, now).await {
        Ok(outcome) => outcome,
        Err(err) => outcome_of(err),
    };
    (outcome, Some(provider))
}

/// What a lookup that failed with `err` came to.
fn outcome_of(err: AppErrors) -> SeriesOutcome {
    match err {
        AppErrors::Metadata(MetadataError::SensitiveItem) => SeriesOutcome::Sensitive,
        AppErrors::Metadata(MetadataError::NoProvider) => SeriesOutcome::NoProvider,
        AppErrors::Metadata(MetadataError::ProviderKeyMissing) => SeriesOutcome::KeyMissing,
        AppErrors::Database(DatabaseError::EntryNotFound) => SeriesOutcome::Skipped,
        // A refused key fails every lookup alike, so it gives the provider up as a failure does.
        AppErrors::Metadata(
            MetadataError::RateLimited { .. }
            | MetadataError::ProviderUnavailable
            | MetadataError::ProviderKeyRefused,
        ) => SeriesOutcome::ProviderFailed,
        _ => SeriesOutcome::Failed,
    }
}

/// Asks once more when the provider answered 429: that moved its next turn to the time it named,
/// which the second ask waits for.
async fn once_more_if_limited<T, Ask>(ask: impl Fn() -> Ask) -> Result<T, AppErrors>
where
    Ask: Future<Output = Result<T, AppErrors>>,
{
    match ask().await {
        Err(AppErrors::Metadata(MetadataError::RateLimited { .. })) => ask().await,
        answered => answered,
    }
}

/// Searches the cleared series' provider for its name and, when exactly one of the [`best_matches`]
/// remains — or, of several, exactly one is by an author of one of the series' books — merges it
/// as `mode` merges, as an automatic match, which is logged; fetched whole first from a provider
/// whose search lacks fields. Its cover is fetched only for a series that shows none. With no
/// single match, the series stays as it is, a match it had included.
async fn look_up_and_merge(
    db: &Arc<Database>,
    providers: &MetadataProviders,
    covers: &Covers,
    series: ClearedSeries,
    mode: BulkPassMode,
    now: SystemTime,
) -> Result<SeriesOutcome, AppErrors> {
    let series_id = series.series_id();
    let kept = kept_answers(mode);
    let found = once_more_if_limited(|| {
        providers.search(db, &series, series.name(), Caller::BulkPass, kept, now)
    })
    .await?;
    let mut matches = best_matches(found, series.name());
    if matches.len() > 1 {
        let names = Arc::clone(db)
            .read(move |conn| written_by(conn, series_id))
            .await?;
        matches.retain(|candidate| {
            candidate
                .authors
                .iter()
                .any(|author| names.contains(&words(author)))
        });
    }
    let Ok([entry]) = <[Candidate; 1]>::try_from(matches) else {
        return Ok(SeriesOutcome::Unmatched);
    };
    let entry = if series.provider().search_is_whole() {
        entry
    } else {
        let external_id = entry.external_id;
        once_more_if_limited(|| {
            providers.fetch(db, &series, &external_id, Caller::BulkPass, kept, now)
        })
        .await?
    };

    let fetched = match &entry.cover_url {
        Some(cover_url) => {
            let shows_none = Arc::clone(db)
                .read(move |conn| Ok(series_cover(conn, series_id)?.is_none()))
                .await?;
            if shows_none {
                providers.fetch_cover(&series, cover_url).await
            } else {
                None
            }
        }
        None => None,
    };
    let naming = covers.hold_naming().await;
    let cover = match fetched {
        Some(fetched) => fetched.write(covers, &naming).await,
        None => None,
    };
    let (name, provider, external_id) = (
        series.name().to_string(),
        series.provider(),
        entry.external_id.clone(),
    );
    let cleared = series.clone();
    let asked_at = now;
    let now = convert_system_time_to_unix_time(now);
    let merged = Arc::clone(db)
        .transact(move |conn| {
            merge_unless_matched(conn, &series, &entry, cover.as_deref(), mode, now)
        })
        .await;
    // Released only after the commit: until then, a scan would take the new cover for an orphan.
    drop(naming);
    if !merged? {
        return Ok(SeriesOutcome::Skipped);
    }
    tracing::info!(
        "Series {series_id} ({name:?}) was matched automatically to {} entry {external_id}",
        provider.as_str()
    );
    // The match stands whatever becomes of its volumes, so a failure here is only logged.
    let described = volumes::describe(
        db,
        providers,
        &cleared,
        &external_id,
        Caller::BulkPass,
        asked_at,
    )
    .await;
    volumes::log_described(&cleared, described);
    Ok(SeriesOutcome::Matched)
}

/// Describes the volumes of `listed`, series matched before the pass, each through its match. A
/// provider in `given_up`, or one that fails here, is asked for no further series, which is logged.
async fn describe_matched(
    db: &Arc<Database>,
    providers: &MetadataProviders,
    listed: Vec<(i64, MetadataProvider, String)>,
    given_up: &HashSet<MetadataProvider>,
) {
    let mut failed = given_up.clone();
    for (series_id, provider, external_id) in listed {
        if failed.contains(&provider) {
            continue;
        }
        let cleared = Arc::clone(db)
            .read(move |conn| clear_with_provider(conn, series_id, Some(provider)))
            .await;
        // Sensitive since, its key gone, or none of its libraries' types has the provider any more:
        // left as it is.
        let Ok(cleared) = cleared else {
            continue;
        };
        let described = volumes::describe(
            db,
            providers,
            &cleared,
            &external_id,
            Caller::BulkPass,
            SystemTime::now(),
        )
        .await;
        let provider_failed = matches!(
            described,
            Err(AppErrors::Metadata(
                MetadataError::ProviderUnavailable
                    | MetadataError::RateLimited { .. }
                    | MetadataError::ProviderKeyRefused
            ))
        );
        volumes::log_described(&cleared, described);
        if provider_failed && failed.insert(provider) {
            tracing::warn!(
                "The bulk pass describes no more volumes through {}: it failed",
                provider.as_str()
            );
        }
    }
}

/// The candidates whose title matches `name` best: the exact matches, else the loose ones, else
/// none.
fn best_matches(found: Vec<Candidate>, name: &str) -> Vec<Candidate> {
    let graded: Vec<(TitleMatch, Candidate)> = found
        .into_iter()
        .map(|candidate| (candidate.title_match(name), candidate))
        .collect();
    let best = graded
        .iter()
        .map(|(grade, _)| *grade)
        .max()
        .unwrap_or(TitleMatch::None);
    graded
        .into_iter()
        .filter(|(grade, _)| *grade == best && best != TitleMatch::None)
        .map(|(_, candidate)| candidate)
        .collect()
}

/// The names the series' books are written by, each as the set of its words: a book's whole author
/// and each of its comma-separated parts, without `Unknown Author`.
fn written_by(conn: &Connection, series_id: i64) -> Result<Vec<BTreeSet<String>>, AppErrors> {
    let book_ids = Database::get_books_in_series_with_connection(conn, series_id)?;
    let mut names = Vec::new();
    for book in Database::get_entries_batch_with_connection::<BookMetadata>(conn, &book_ids)? {
        let author = book.data.author;
        if author == UNKNOWN_AUTHOR {
            continue;
        }
        for name in std::iter::once(author.as_str()).chain(author.split(',')) {
            let name = words(name);
            if !name.is_empty() && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    Ok(names)
}

/// A name as the set of its words — lowercased and composed as a match key, split at whatever
/// isn't a letter or a digit — so "Scott F. Fitzgerald" and "Fitzgerald, F. Scott" are one.
fn words(name: &str) -> BTreeSet<String> {
    match_key(name)
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_string)
        .collect()
}

/// Merges `entry` into the series as `mode` merges, as an automatic match, unless an admin matched
/// the series since the pass listed it — a fill also skips any other match made since. An admin's
/// confirm meanwhile wins. Answers whether it merged. Meant for one transaction.
fn merge_unless_matched(
    conn: &Connection,
    series: &ClearedSeries,
    entry: &Candidate,
    cover: Option<&str>,
    mode: BulkPassMode,
    now: i64,
) -> Result<bool, AppErrors> {
    let taken = match mode {
        BulkPassMode::FillGaps => db_metadata::is_matched(conn, series.series_id())?,
        BulkPassMode::Rematch => db_metadata::is_matched_by_admin(conn, series.series_id())?,
    };
    if taken {
        return Ok(false);
    }
    merge(
        conn,
        series,
        entry,
        cover,
        MatchedBy::Auto,
        merge_mode(mode),
        now,
    )?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    use axum::{
        http::StatusCode,
        response::{IntoResponse, Response},
    };
    use rusqlite::params;
    use serde_json::{json, Value};

    use super::*;
    use crate::{
        data_models::metadata_model::FinishedBulkPass,
        metadata::{provider_keys::ProviderKey, MetadataProvider},
        models::UNKNOWN_AUTHOR,
        test_support::{
            capture_logs_of, encoded_image, memory_connection, test_provider_keys, ProviderStub,
            TempDatabase,
        },
    };

    fn library(conn: &Connection, library_type: &str, sensitive: bool) -> i64 {
        conn.execute(
            "INSERT INTO library (library_name, library_type, is_sensitive) VALUES (?1, ?1, ?2)",
            params![library_type, sensitive],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn series(conn: &Connection, name: &str, sensitive: bool, libraries: &[i64]) -> i64 {
        conn.execute(
            "INSERT INTO series (name, match_key, is_sensitive) VALUES (?1, lower(?1), ?2)",
            params![name, sensitive],
        )
        .unwrap();
        let id = conn.last_insert_rowid();
        for library_id in libraries {
            conn.execute(
                "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                [library_id, &id],
            )
            .unwrap();
        }
        id
    }

    fn book(conn: &Connection, series: i64, author: &str, cover: Option<&str>) -> i64 {
        conn.execute(
            "INSERT INTO books (title, author, format, language, tags, file_path, series, cover_image) \
             VALUES ('Vol 1', ?1, 'cbz', 'ja', '', ?2, ?3, ?4)",
            params![author, format!("/manga/{series}/Vol 1.cbz"), series, cover],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    /// AniList's answer to a search that finds these entries, each described and dated 1989.
    fn found(entries: &[(i64, &str)], cover_url: Option<&str>) -> String {
        let media: Vec<Value> = entries
            .iter()
            .map(|(id, title)| {
                json!({
                    "id": id,
                    "title": { "romaji": title },
                    "description": format!("The story of {title}."),
                    "startDate": { "year": 1989 },
                    "coverImage": { "extraLarge": cover_url },
                })
            })
            .collect();
        json!({ "data": { "Page": { "media": media } } }).to_string()
    }

    fn searched_for(request: &Value) -> String {
        request["variables"]["search"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    /// AniList's stand-in: each search is answered from `answers` by what it searches for, and
    /// finds nothing else.
    async fn anilist(answers: Vec<(&'static str, String)>) -> ProviderStub {
        ProviderStub::replying(move |request| {
            let search = searched_for(request);
            let body = answers
                .iter()
                .find(|(query, _)| *query == search)
                .map_or_else(|| found(&[], None), |(_, body)| body.clone());
            (StatusCode::OK, body).into_response()
        })
        .await
    }

    fn providers_at(stub: &ProviderStub) -> MetadataProviders {
        MetadataProviders::at(&stub.url, Duration::from_secs(5))
    }

    /// Runs a fill over `scope` to its end, and answers how it ended.
    async fn pass(
        temp: &TempDatabase,
        providers: MetadataProviders,
        scope: BulkPassScope,
    ) -> FinishedBulkPass {
        pass_in(temp, providers, scope, BulkPassMode::FillGaps).await
    }

    /// Runs a pass over `scope` in `mode` to its end, and answers how it ended.
    async fn pass_in(
        temp: &TempDatabase,
        providers: MetadataProviders,
        scope: BulkPassScope,
        mode: BulkPassMode,
    ) -> FinishedBulkPass {
        let jobs = MetadataJobs::new();
        let covers = Covers::in_folder(temp.covers.path(), None).unwrap();
        start(&jobs, Arc::clone(&temp.db), providers, covers, scope, mode).unwrap();
        jobs.idle().await;
        jobs.status().last.unwrap()
    }

    fn searches(stub: &ProviderStub) -> Vec<String> {
        stub.requests().iter().map(searched_for).collect()
    }

    /// A series' match: provider, external id, matched by.
    type Match = (String, String, String);

    /// The series' description, start year, own cover and match.
    fn stored(
        temp: &TempDatabase,
        series: i64,
    ) -> (Option<String>, Option<i64>, Option<String>, Option<Match>) {
        temp.db
            .read_now(move |conn| {
                let (description, start, cover) = conn
                    .query_row(
                        "SELECT description, start_release_year, cover_image FROM series \
                         WHERE id = ?1",
                        [series],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .unwrap();
                let source = conn
                    .query_row(
                        "SELECT provider, external_id, matched_by FROM series_metadata_sources \
                         WHERE series_id = ?1",
                        [series],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .ok();
                Ok((description, start, cover, source))
            })
            .unwrap()
    }

    fn auto(external_id: &str) -> Option<Match> {
        Some((
            "anilist".to_string(),
            external_id.to_string(),
            "auto".to_string(),
        ))
    }

    fn counted(
        series: usize,
        matched: usize,
        unmatched: usize,
        sensitive: usize,
        no_provider: usize,
        failed: usize,
    ) -> BulkPassProgress {
        BulkPassProgress {
            series,
            matched,
            unmatched,
            sensitive,
            no_provider,
            key_missing: 0,
            failed,
        }
    }

    #[tokio::test]
    async fn only_a_single_exact_match_is_merged_and_only_into_what_the_series_lacks() {
        let temp = TempDatabase::open();
        let (berserk, monster, pluto, volume) = temp
            .db
            .setup_new_transaction(|conn| {
                let manga = library(conn, "manga", false);
                let berserk = series(conn, "Berserk", false, &[manga]);
                conn.execute(
                    "UPDATE series SET description = 'Mine' WHERE id = ?1",
                    [berserk],
                )
                .unwrap();
                let volume = book(conn, berserk, UNKNOWN_AUTHOR, None);
                let monster = series(conn, "Monster", false, &[manga]);
                let pluto = series(conn, "Pluto", false, &[manga]);
                Ok((berserk, monster, pluto, volume))
            })
            .unwrap();
        let stub = anilist(vec![
            (
                "Berserk",
                found(
                    &[(30002, "Berserk"), (36408, "Berserk: The Prototype")],
                    None,
                ),
            ),
            ("Monster", found(&[(1, "Monster"), (2, "MONSTER")], None)),
            ("Pluto", found(&[(3, "Pluto Kids")], None)),
        ])
        .await;

        let last = pass(&temp, providers_at(&stub), BulkPassScope::All).await;

        assert_eq!(last.outcome, BulkPassOutcome::Completed);
        assert_eq!(last.progress, counted(3, 1, 2, 0, 0, 0));
        assert_eq!(
            stored(&temp, berserk),
            (Some("Mine".to_string()), Some(1989), None, auto("30002")),
            "the description it had stays, the missing year is filled"
        );
        let author: String = temp
            .db
            .read_now(move |conn| {
                Ok(conn
                    .query_row("SELECT author FROM books WHERE id = ?1", [volume], |row| {
                        row.get(0)
                    })
                    .unwrap())
            })
            .unwrap();
        assert_eq!(author, UNKNOWN_AUTHOR, "the entry names no author");
        for (series, why) in [(monster, "two exact matches"), (pluto, "none")] {
            assert_eq!(stored(&temp, series), (None, None, None, None), "{why}");
        }
        assert_eq!(
            searches(&stub),
            ["Berserk", "Monster", "Pluto"],
            "one search each: the match is merged from the search's answer"
        );
    }

    fn titled(external_id: &str, title: &str) -> Candidate {
        Candidate {
            external_id: external_id.to_string(),
            title: title.to_string(),
            alternative_titles: vec![],
            start_year: None,
            end_year: None,
            description: None,
            cover_url: None,
            authors: vec![],
            tags: vec![],
            score: None,
        }
    }

    fn ids(candidates: Vec<Candidate>) -> Vec<String> {
        candidates
            .into_iter()
            .map(|candidate| candidate.external_id)
            .collect()
    }

    #[test]
    fn the_best_matches_are_the_exact_ones_else_the_loose_ones_else_none() {
        let exact_and_loose = vec![
            titled("1", "One-Punch Man"),
            titled("2", "One Punch Man"),
            titled("3", "One Punch Man 2"),
            titled("4", "ONE PUNCH MAN"),
        ];
        assert_eq!(
            ids(best_matches(exact_and_loose, "One Punch Man")),
            ["2", "4"]
        );

        let only_loose = vec![
            titled("1", "Dr. Stone"),
            titled("2", "Dr. STONE Reboot"),
            titled("3", "Dr.Stone"),
        ];
        assert_eq!(ids(best_matches(only_loose, "Dr Stone")), ["1", "3"]);

        let none = vec![titled("1", "Pluto Kids")];
        assert!(best_matches(none, "Pluto").is_empty());
        assert!(best_matches(vec![], "Pluto").is_empty());
    }

    #[tokio::test]
    async fn a_single_loose_match_is_merged_only_when_no_candidate_is_an_exact_one() {
        let temp = TempDatabase::open();
        let (kaguya, punch, stone) = temp
            .db
            .setup_new_transaction(|conn| {
                let manga = library(conn, "manga", false);
                let kaguya = series(conn, "Kaguya sama Love Is War", false, &[manga]);
                let punch = series(conn, "One Punch Man", false, &[manga]);
                let stone = series(conn, "Dr Stone", false, &[manga]);
                Ok((kaguya, punch, stone))
            })
            .unwrap();
        let stub = anilist(vec![
            (
                "Kaguya sama Love Is War",
                found(
                    &[
                        (87395, "Kaguya-sama: Love Is War"),
                        (1, "Kaguya-sama: Love Is War - Doujin"),
                    ],
                    None,
                ),
            ),
            (
                "One Punch Man",
                found(&[(74347, "One-Punch Man"), (21087, "One Punch Man")], None),
            ),
            (
                "Dr Stone",
                found(&[(98416, "Dr. Stone"), (2, "Dr.STONE")], None),
            ),
        ])
        .await;

        let last = pass(&temp, providers_at(&stub), BulkPassScope::All).await;

        assert_eq!(last.progress, counted(3, 2, 1, 0, 0, 0));
        assert_eq!(
            stored(&temp, kaguya).3,
            auto("87395"),
            "the one loose match"
        );
        assert_eq!(
            stored(&temp, punch).3,
            auto("21087"),
            "the exact title, though a loose one came first"
        );
        assert_eq!(
            stored(&temp, stone).3,
            None,
            "two loose matches and no author to tell them apart"
        );
    }

    #[tokio::test]
    async fn an_automatic_match_is_logged() {
        let temp = TempDatabase::open();
        let berserk = temp
            .db
            .setup_new_transaction(|conn| {
                let manga = library(conn, "manga", false);
                Ok(series(conn, "Berserk", false, &[manga]))
            })
            .unwrap();
        let stub = anilist(vec![("Berserk", found(&[(30002, "Berserk")], None))]).await;
        let covers = Covers::in_folder(temp.covers.path(), None).unwrap();

        let (outcome, logs) = capture_logs_of(look_up(
            &temp.db,
            &providers_at(&stub),
            &covers,
            berserk,
            BulkPassMode::FillGaps,
            &HashSet::new(),
            SystemTime::now(),
        ))
        .await;

        assert_eq!(
            outcome,
            (SeriesOutcome::Matched, Some(MetadataProvider::AniList))
        );
        assert!(
            logs.contains(&format!(
                "Series {berserk} (\"Berserk\") was matched automatically to anilist entry 30002"
            )),
            "{logs}"
        );
    }

    #[tokio::test]
    async fn a_sensitive_series_or_one_without_a_provider_is_counted_and_never_asked_and_a_matched_one_is_left_out(
    ) {
        let temp = TempDatabase::open();
        temp.db
            .setup_new_transaction(|conn| {
                let manga = library(conn, "manga", false);
                let private = library(conn, "manga", true);
                let documents = library(conn, "documents", false);
                series(conn, "Marked", true, &[manga]);
                series(conn, "In a sensitive library", false, &[manga, private]);
                series(conn, "A novel", false, &[documents]);
                let matched = series(conn, "Matched", false, &[manga]);
                db_metadata::set_source(
                    conn,
                    matched,
                    MetadataProvider::AniList,
                    "30002",
                    MatchedBy::Admin,
                    None,
                    1,
                )?;
                series(conn, "Pluto", false, &[manga]);
                Ok(())
            })
            .unwrap();
        let stub = anilist(vec![]).await;

        let last = pass(&temp, providers_at(&stub), BulkPassScope::All).await;

        assert_eq!(last.progress, counted(4, 0, 1, 2, 1, 0));
        assert_eq!(searches(&stub), ["Pluto"]);
    }

    #[tokio::test]
    async fn a_library_pass_looks_up_only_that_librarys_series() {
        let temp = TempDatabase::open();
        let (manga, berserk, other) = temp
            .db
            .setup_new_transaction(|conn| {
                let manga = library(conn, "manga", false);
                let more = library(conn, "manga", false);
                let berserk = series(conn, "Berserk", false, &[manga]);
                let other = series(conn, "Monster", false, &[more]);
                Ok((manga, berserk, other))
            })
            .unwrap();
        let stub = anilist(vec![
            ("Berserk", found(&[(30002, "Berserk")], None)),
            ("Monster", found(&[(1, "Monster")], None)),
        ])
        .await;

        let last = pass(&temp, providers_at(&stub), BulkPassScope::Library(manga)).await;

        assert_eq!(last.scope, BulkPassScope::Library(manga));
        assert_eq!(last.progress, counted(1, 1, 0, 0, 0, 0));
        assert_eq!(searches(&stub), ["Berserk"]);
        assert_eq!(stored(&temp, berserk).3, auto("30002"));
        assert_eq!(stored(&temp, other).3, None);
    }

    #[test]
    fn a_library_pass_is_refused_for_a_sensitive_library_or_one_no_provider_covers() {
        let conn = memory_connection();
        let manga = library(&conn, "manga", false);
        let private = library(&conn, "manga", true);
        let documents = library(&conn, "documents", false);

        assert_eq!(
            library_scope(&conn, manga).unwrap(),
            BulkPassScope::Library(manga)
        );
        assert!(matches!(
            library_scope(&conn, private),
            Err(AppErrors::Metadata(MetadataError::SensitiveItem))
        ));
        assert!(matches!(
            library_scope(&conn, documents),
            Err(AppErrors::Metadata(MetadataError::NoProvider))
        ));
        assert!(matches!(
            library_scope(&conn, 999),
            Err(AppErrors::Database(DatabaseError::EntryNotFound))
        ));
    }

    /// Series `S1` to `S<count>` in a manga library.
    fn numbered_series(temp: &TempDatabase, count: usize) {
        temp.db
            .setup_new_transaction(move |conn| {
                let manga = library(conn, "manga", false);
                for number in 1..=count {
                    series(conn, &format!("S{number}"), false, &[manga]);
                }
                Ok(())
            })
            .unwrap();
    }

    fn failing() -> Response {
        (StatusCode::INTERNAL_SERVER_ERROR, "down").into_response()
    }

    #[tokio::test]
    async fn a_provider_that_failed_five_lookups_in_a_row_is_asked_no_more() {
        let temp = TempDatabase::open();
        numbered_series(&temp, 7);
        let stub = ProviderStub::replying(|_| failing()).await;

        let last = pass(&temp, providers_at(&stub), BulkPassScope::All).await;

        assert_eq!(last.outcome, BulkPassOutcome::ProviderUnavailable);
        assert_eq!(
            last.progress,
            counted(7, 0, 0, 0, 0, 7),
            "the two never asked count as failed too"
        );
        assert_eq!(searches(&stub), ["S1", "S2", "S3", "S4", "S5"]);
    }

    #[tokio::test]
    async fn a_provider_given_up_on_leaves_the_others_asked_and_their_answers_leave_its_count() {
        let temp = TempDatabase::open();
        // In turns, so each AniList failure but the first follows an answer from Open Library.
        temp.db
            .setup_new_transaction(|conn| {
                let manga = library(conn, "manga", false);
                let books = library(conn, "books", false);
                for number in 1..=7 {
                    series(conn, &format!("Manga {number}"), false, &[manga]);
                    series(conn, &format!("Book {number}"), false, &[books]);
                }
                Ok(())
            })
            .unwrap();
        let stub = ProviderStub::routing(|uri| {
            if uri.starts_with("/search.json") {
                (StatusCode::OK, json!({ "docs": [] }).to_string()).into_response()
            } else {
                failing()
            }
        })
        .await;

        let last = pass(&temp, providers_at(&stub), BulkPassScope::All).await;

        assert_eq!(last.outcome, BulkPassOutcome::ProviderUnavailable);
        assert_eq!(last.progress, counted(14, 0, 7, 0, 0, 7));
        let (open_library, anilist): (Vec<_>, Vec<_>) = stub
            .seen()
            .into_iter()
            .partition(|request| request.uri.starts_with("/search.json"));
        assert_eq!(anilist.len(), 5, "asked no more after its fifth failure");
        assert_eq!(open_library.len(), 7, "asked for every books series");
    }

    #[tokio::test]
    async fn a_series_whose_provider_lacks_its_key_is_counted_apart_and_a_refused_key_gives_it_up()
    {
        let temp = TempDatabase::open();
        temp.db
            .setup_new_transaction(|conn| {
                let comics = library(conn, "comics", false);
                conn.execute(
                    "UPDATE library SET metadata_provider = 'metron' WHERE id = ?1",
                    [comics],
                )
                .unwrap();
                for number in 1..=7 {
                    series(conn, &format!("Comic {number}"), false, &[comics]);
                }
                Ok(())
            })
            .unwrap();
        let stub = ProviderStub::answering(StatusCode::UNAUTHORIZED, &[], "").await;

        let last = pass(&temp, providers_at(&stub), BulkPassScope::All).await;

        assert_eq!(last.outcome, BulkPassOutcome::Completed);
        assert_eq!(
            last.progress,
            BulkPassProgress {
                key_missing: 7,
                ..counted(7, 0, 0, 0, 0, 0)
            }
        );
        assert!(stub.seen().is_empty(), "no key, no request");

        temp.db
            .setup_new_transaction(|conn| {
                let key = ProviderKey::new("refused").unwrap();
                let sealed = test_provider_keys()
                    .seal(MetadataProvider::Metron, &key)
                    .unwrap();
                Ok(db_metadata::keep_key(
                    conn,
                    MetadataProvider::Metron,
                    &sealed,
                    1,
                )?)
            })
            .unwrap();

        let last = pass(&temp, providers_at(&stub), BulkPassScope::All).await;

        assert_eq!(last.outcome, BulkPassOutcome::ProviderUnavailable);
        assert_eq!(last.progress, counted(7, 0, 0, 0, 0, 7));
        assert_eq!(
            stub.seen().len(),
            5,
            "asked no more after its fifth refusal"
        );
    }

    #[tokio::test]
    async fn a_series_matched_through_wikidata_has_its_books_described_by_its_volumes() {
        let temp = TempDatabase::open();
        let book = temp
            .db
            .setup_new_transaction(|conn| {
                let comics = library(conn, "comics", false);
                let saga = series(conn, "Saga", false, &[comics]);
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, \
                     series, volume_number) \
                     VALUES ('Saga', 'Unknown Author', 'cbz', 'en', '', '/comics/Saga #1.cbz', ?1, 1)",
                    [saga],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let parameter = |uri: &str, name: &str| {
            reqwest::Url::parse(&format!("http://stub{uri}"))
                .unwrap()
                .query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };
        let stub = ProviderStub::routing(move |uri| {
            let answer = |body: Value| (StatusCode::OK, body.to_string()).into_response();
            if uri.starts_with("/wikipedia/") {
                let titles = parameter(uri, "titles").unwrap_or_default();
                let pages: Vec<Value> = titles
                    .split('|')
                    .map(|title| json!({ "title": title, "extract": format!("The lead of {title}.") }))
                    .collect();
                return answer(json!({ "query": { "pages": pages } }));
            }
            if parameter(uri, "generator").as_deref() == Some("search") {
                return answer(json!({ "query": { "pages": [{
                    "title": "Q3790673",
                    "index": 1,
                    "entityterms": { "label": ["Saga"] },
                }] } }));
            }
            if parameter(uri, "list").as_deref() == Some("search") {
                return answer(json!({ "query": { "search": [{ "title": "Q900001" }] } }));
            }
            match parameter(uri, "ids").as_deref() {
                Some("Q3790673") => answer(json!({ "entities": { "Q3790673": {
                    "id": "Q3790673",
                    "labels": { "en": { "value": "Saga" } },
                    "claims": { "P31": [{
                        "mainsnak": { "datavalue": { "value": { "id": "Q14406742" } } },
                        "rank": "normal",
                    }] },
                    "sitelinks": { "enwiki": { "title": "Saga (comics)" } },
                } } })),
                _ => answer(json!({ "entities": { "Q900001": {
                    "claims": { "P179": [{
                        "mainsnak": { "datavalue": { "value": { "id": "Q3790673" } } },
                        "rank": "normal",
                        "qualifiers": { "P1545": [{ "datavalue": { "value": "1" } }] },
                    }] },
                    "sitelinks": { "enwiki": { "title": "Saga, Volume One" } },
                } } })),
            }
        })
        .await;

        let last = pass(&temp, providers_at(&stub), BulkPassScope::All).await;

        assert_eq!(last.progress, counted(1, 1, 0, 0, 0, 0));
        let description: Option<String> = temp
            .db
            .read_now(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT description FROM books WHERE id = ?1",
                        [book],
                        |row| row.get(0),
                    )
                    .unwrap())
            })
            .unwrap();
        assert_eq!(
            description.as_deref(),
            Some("The lead of Saga, Volume One.")
        );
    }

    /// Two comics series matched to Wikidata before the pass, "Saga" (Q3790673) and "Paper Girls"
    /// (Q2), each with volume 1 described and volume 2 not.
    fn matched_comics(temp: &TempDatabase, matched_by: &str) -> [i64; 2] {
        let matched_by = matched_by.to_string();
        temp.db
            .setup_new_transaction(move |conn| {
                let comics = library(conn, "comics", false);
                let mut ids = [0; 2];
                for (index, (name, entry)) in [("Saga", "Q3790673"), ("Paper Girls", "Q2")]
                    .into_iter()
                    .enumerate()
                {
                    let id = series(conn, name, false, &[comics]);
                    conn.execute(
                        "INSERT INTO series_metadata_sources \
                         (series_id, provider, external_id, matched_by, matched_at) \
                         VALUES (?1, 'wikidata', ?2, ?3, 0)",
                        params![id, entry, matched_by],
                    )
                    .unwrap();
                    for (volume, description) in [(1, Some("From the file")), (2, None)] {
                        conn.execute(
                            "INSERT INTO books (title, author, format, language, tags, \
                             file_path, series, volume_number, description) \
                             VALUES (?1, 'Unknown Author', 'cbz', 'en', '', ?2, ?3, ?4, ?5)",
                            params![
                                name,
                                format!("/{name} #{volume}.cbz"),
                                id,
                                volume,
                                description
                            ],
                        )
                        .unwrap();
                    }
                    ids[index] = id;
                }
                Ok(ids)
            })
            .unwrap()
    }

    /// Volume 2's description in the series `series`.
    fn second_volume(temp: &TempDatabase, series: i64) -> Option<String> {
        temp.db
            .read_now(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT description FROM books WHERE series = ?1 AND volume_number = 2",
                        [series],
                        |row| row.get(0),
                    )
                    .unwrap())
            })
            .unwrap()
    }

    /// Wikidata's and Wikipedia's stand-in for the parts of any series: part 2 of each, its article
    /// named after the series' item.
    async fn second_parts() -> ProviderStub {
        let parameter = |uri: &str, name: &str| {
            reqwest::Url::parse(&format!("http://stub{uri}"))
                .unwrap()
                .query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };
        ProviderStub::routing(move |uri| {
            let answer = |body: Value| (StatusCode::OK, body.to_string()).into_response();
            if uri.starts_with("/wikipedia/") {
                let titles = parameter(uri, "titles").unwrap_or_default();
                let pages: Vec<Value> = titles
                    .split('|')
                    .map(|title| json!({ "title": title, "extract": format!("The lead of {title}.") }))
                    .collect();
                return answer(json!({ "query": { "pages": pages } }));
            }
            if parameter(uri, "list").as_deref() == Some("search") {
                let series = parameter(uri, "srsearch").unwrap_or_default().replace("haswbstatement:P179=", "");
                return answer(json!({ "query": { "search": [{ "title": format!("Q9{}", &series[1..]) }] } }));
            }
            let id = parameter(uri, "ids").unwrap_or_default();
            let series = format!("Q{}", &id[2..]);
            answer(json!({ "entities": { id.clone(): {
                "claims": { "P179": [{
                    "mainsnak": { "datavalue": { "value": { "id": series } } },
                    "rank": "normal",
                    "qualifiers": { "P1545": [{ "datavalue": { "value": "2" } }] },
                }] },
                "sitelinks": { "enwiki": { "title": format!("Volume 2 of {series}") } },
            } } }))
        })
        .await
    }

    #[tokio::test]
    async fn a_fill_describes_the_new_volumes_of_series_matched_before_through_their_match() {
        let temp = TempDatabase::open();
        let [saga, paper_girls] = matched_comics(&temp, "admin");
        let stub = second_parts().await;

        let last = pass(&temp, providers_at(&stub), BulkPassScope::All).await;

        assert_eq!(last.outcome, BulkPassOutcome::Completed);
        assert_eq!(
            last.progress,
            counted(0, 0, 0, 0, 0, 0),
            "nothing looked up again"
        );
        assert_eq!(
            second_volume(&temp, saga).as_deref(),
            Some("The lead of Volume 2 of Q3790673.")
        );
        assert_eq!(
            second_volume(&temp, paper_girls).as_deref(),
            Some("The lead of Volume 2 of Q2.")
        );
        assert!(
            stub.seen()
                .iter()
                .all(|request| !request.uri.contains("generator=search")),
            "no series is searched for: each goes through its match"
        );
    }

    #[tokio::test]
    async fn a_rematch_describes_only_the_series_it_looks_up() {
        let temp = TempDatabase::open();
        let [saga, _] = matched_comics(&temp, "admin");
        let stub = second_parts().await;

        pass_in(
            &temp,
            providers_at(&stub),
            BulkPassScope::All,
            BulkPassMode::Rematch,
        )
        .await;

        assert_eq!(second_volume(&temp, saga), None);
        assert!(stub.seen().is_empty());
    }

    #[tokio::test]
    async fn a_provider_failing_to_describe_volumes_is_asked_for_no_further_series() {
        let temp = TempDatabase::open();
        let [saga, paper_girls] = matched_comics(&temp, "auto");
        let stub = ProviderStub::answering(StatusCode::SERVICE_UNAVAILABLE, &[], "").await;

        let last = pass(&temp, providers_at(&stub), BulkPassScope::All).await;

        assert_eq!(last.outcome, BulkPassOutcome::Completed);
        assert_eq!(
            stub.seen().len(),
            1,
            "Paper Girls isn't asked for after Saga failed"
        );
        assert_eq!(second_volume(&temp, saga), None);
        assert_eq!(second_volume(&temp, paper_girls), None);
    }

    #[tokio::test]
    async fn a_lookup_the_provider_answers_ends_a_run_of_failures() {
        let temp = TempDatabase::open();
        numbered_series(&temp, 9);
        let stub = ProviderStub::replying(|request| match searched_for(request).as_str() {
            "S5" => (StatusCode::OK, found(&[], None)).into_response(),
            _ => failing(),
        })
        .await;

        let last = pass(&temp, providers_at(&stub), BulkPassScope::All).await;

        assert_eq!(last.outcome, BulkPassOutcome::Completed);
        assert_eq!(last.progress, counted(9, 0, 1, 0, 0, 8));
    }

    /// AniList's stand-in that answers its first `limited` requests 429 with no wait, and every
    /// one after that with Berserk.
    async fn limiting(limited: usize) -> ProviderStub {
        let answered = AtomicUsize::new(0);
        ProviderStub::replying(move |_| {
            if answered.fetch_add(1, Ordering::SeqCst) < limited {
                (StatusCode::TOO_MANY_REQUESTS, [("retry-after", "0")]).into_response()
            } else {
                (StatusCode::OK, found(&[(30002, "Berserk")], None)).into_response()
            }
        })
        .await
    }

    #[tokio::test]
    async fn a_429_is_waited_out_and_asked_once_more_and_a_second_one_is_a_failure() {
        for (limited, expected) in [
            (1, counted(1, 1, 0, 0, 0, 0)),
            (2, counted(1, 0, 0, 0, 0, 1)),
        ] {
            let temp = TempDatabase::open();
            let berserk = temp
                .db
                .setup_new_transaction(|conn| {
                    let manga = library(conn, "manga", false);
                    Ok(series(conn, "Berserk", false, &[manga]))
                })
                .unwrap();
            let stub = limiting(limited).await;

            let last = pass(&temp, providers_at(&stub), BulkPassScope::All).await;

            assert_eq!(last.outcome, BulkPassOutcome::Completed, "{limited}");
            assert_eq!(last.progress, expected, "{limited}");
            assert_eq!(stub.requests().len(), 2, "{limited}");
            let matched = stored(&temp, berserk).3;
            assert_eq!(matched.is_some(), limited == 1, "{limited}");
        }
    }

    #[test]
    fn an_admins_match_made_while_the_provider_was_asked_wins_and_a_fill_skips_any_match() {
        let conn = memory_connection();
        let manga = library(&conn, "manga", false);
        let confirmed = series(&conn, "Berserk", false, &[manga]);
        let automatic = series(&conn, "Monster", false, &[manga]);
        let open = series(&conn, "Pluto", false, &[manga]);
        let entry = Candidate {
            external_id: "30002".to_string(),
            title: "Berserk".to_string(),
            alternative_titles: vec![],
            start_year: Some(1989),
            end_year: None,
            description: Some("His name is Guts.".to_string()),
            cover_url: None,
            authors: vec![],
            tags: vec![],
            score: None,
        };
        for (series, by) in [(confirmed, MatchedBy::Admin), (automatic, MatchedBy::Auto)] {
            db_metadata::set_source(
                &conn,
                series,
                MetadataProvider::AniList,
                "36408",
                by,
                None,
                1,
            )
            .unwrap();
        }
        let match_of = |series: i64| -> (Option<String>, String) {
            conn.query_row(
                "SELECT description, external_id || ':' || matched_by FROM series \
                 JOIN series_metadata_sources ON series_id = series.id WHERE series.id = ?1",
                [series],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
        };
        let merges = |series: i64, mode: BulkPassMode| {
            let cleared = clear(&conn, series).unwrap();
            merge_unless_matched(&conn, &cleared, &entry, None, mode, 2).unwrap()
        };

        for mode in [BulkPassMode::FillGaps, BulkPassMode::Rematch] {
            assert!(!merges(confirmed, mode), "{mode:?}");
        }
        assert_eq!(match_of(confirmed), (None, "36408:admin".to_string()));

        assert!(!merges(automatic, BulkPassMode::FillGaps));
        assert_eq!(match_of(automatic), (None, "36408:auto".to_string()));
        assert!(merges(automatic, BulkPassMode::Rematch));
        assert_eq!(
            match_of(automatic),
            (
                Some("His name is Guts.".to_string()),
                "30002:auto".to_string()
            )
        );

        assert!(merges(open, BulkPassMode::FillGaps));
        assert!(db_metadata::is_matched(&conn, open).unwrap());
    }

    #[tokio::test]
    async fn a_rematch_replaces_the_details_of_every_series_an_admin_did_not_match() {
        let temp = TempDatabase::open();
        let (berserk, monster, pluto, akira) = temp
            .db
            .setup_new_transaction(|conn| {
                let manga = library(conn, "manga", false);
                let berserk = series(conn, "Berserk", false, &[manga]);
                let monster = series(conn, "Monster", false, &[manga]);
                let pluto = series(conn, "Pluto", false, &[manga]);
                let akira = series(conn, "Akira", false, &[manga]);
                for (series, description) in [
                    (berserk, "Old"),
                    (monster, "Picked by hand"),
                    (akira, "Kept"),
                ] {
                    conn.execute(
                        "UPDATE series SET description = ?1 WHERE id = ?2",
                        params![description, series],
                    )
                    .unwrap();
                }
                conn.execute(
                    "UPDATE series SET cover_image = 'chosen.png' WHERE id = ?1",
                    [berserk],
                )
                .unwrap();
                for (series, by) in [
                    (berserk, MatchedBy::Auto),
                    (monster, MatchedBy::Admin),
                    (akira, MatchedBy::Auto),
                ] {
                    db_metadata::set_source(
                        conn,
                        series,
                        MetadataProvider::AniList,
                        &format!("{series}00"),
                        by,
                        None,
                        1,
                    )?;
                }
                Ok((berserk, monster, pluto, akira))
            })
            .unwrap();
        let png = encoded_image(image::ImageFormat::Png, 2, 3);
        let images = ProviderStub::answering(StatusCode::OK, &[], &png).await;
        let cover_url = format!("{}/cover.png", images.url);
        let api = anilist(vec![
            ("Berserk", found(&[(30002, "Berserk")], Some(&cover_url))),
            ("Monster", found(&[(1, "Monster")], None)),
            ("Pluto", found(&[(30651, "Pluto")], Some(&cover_url))),
            ("Akira", found(&[(1, "Akira"), (2, "AKIRA")], None)),
        ])
        .await;
        let providers =
            MetadataProviders::at_with_covers(&api.url, &images.url, Duration::from_secs(5));

        let last = pass_in(&temp, providers, BulkPassScope::All, BulkPassMode::Rematch).await;

        assert_eq!(last.mode, BulkPassMode::Rematch);
        assert_eq!(last.progress, counted(3, 2, 1, 0, 0, 0));
        assert_eq!(
            searches(&api),
            ["Berserk", "Pluto", "Akira"],
            "never the series an admin matched"
        );
        assert_eq!(
            stored(&temp, berserk),
            (
                Some("The story of Berserk.".to_string()),
                Some(1989),
                Some("chosen.png".to_string()),
                auto("30002")
            ),
            "its details replaced, its cover kept"
        );
        assert_eq!(
            stored(&temp, monster),
            (
                Some("Picked by hand".to_string()),
                None,
                None,
                Some((
                    "anilist".to_string(),
                    format!("{monster}00"),
                    "admin".to_string()
                ))
            )
        );
        let (description, start, cover, matched) = stored(&temp, pluto);
        assert_eq!(
            (description, start, matched),
            (
                Some("The story of Pluto.".to_string()),
                Some(1989),
                auto("30651")
            )
        );
        assert_eq!(cover, Some(format!("{}.png", blake3::hash(&png).to_hex())));
        assert_eq!(
            images.requests().len(),
            1,
            "a cover only for the series that showed none"
        );
        assert_eq!(
            stored(&temp, akira),
            (
                Some("Kept".to_string()),
                None,
                None,
                auto(&format!("{akira}00"))
            ),
            "two exact matches: the match it had stays"
        );
    }

    #[tokio::test]
    async fn a_rematch_asks_the_provider_afresh_where_a_fill_answers_from_the_cache() {
        let temp = TempDatabase::open();
        temp.db
            .setup_new_transaction(|conn| {
                let manga = library(conn, "manga", false);
                series(conn, "Pluto", false, &[manga]);
                Ok(())
            })
            .unwrap();
        let stub = anilist(vec![]).await;

        for _ in 0..2 {
            pass(&temp, providers_at(&stub), BulkPassScope::All).await;
        }
        assert_eq!(
            searches(&stub),
            ["Pluto"],
            "the second fill answered from the cache"
        );

        pass_in(
            &temp,
            providers_at(&stub),
            BulkPassScope::All,
            BulkPassMode::Rematch,
        )
        .await;
        assert_eq!(searches(&stub), ["Pluto", "Pluto"]);
    }

    #[tokio::test]
    async fn the_cached_answers_no_longer_fresh_are_deleted_as_a_pass_starts() {
        let temp = TempDatabase::open();
        let now = convert_system_time_to_unix_time(SystemTime::now());
        temp.db
            .setup_new_transaction(move |conn| {
                for (key, fetched_at) in [("expired", 1), ("fresh", now)] {
                    db_metadata::keep(conn, MetadataProvider::AniList, key, "[]", fetched_at)?;
                }
                Ok(())
            })
            .unwrap();
        let stub = anilist(vec![]).await;

        let last = pass(&temp, providers_at(&stub), BulkPassScope::All).await;

        assert_eq!(last.progress, counted(0, 0, 0, 0, 0, 0));
        let keys: Vec<String> = temp
            .db
            .read_now(|conn| {
                Ok(conn
                    .prepare("SELECT request_key FROM metadata_cache")
                    .unwrap()
                    .query_map([], |row| row.get(0))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap())
            })
            .unwrap();
        assert_eq!(keys, ["fresh"]);
    }

    #[tokio::test]
    async fn a_cover_is_fetched_only_for_a_series_that_shows_none() {
        let temp = TempDatabase::open();
        let (with_volume_cover, bare) = temp
            .db
            .setup_new_transaction(|conn| {
                let manga = library(conn, "manga", false);
                let berserk = series(conn, "Berserk", false, &[manga]);
                book(conn, berserk, "Kentarou Miura", Some("volume.png"));
                let pluto = series(conn, "Pluto", false, &[manga]);
                Ok((berserk, pluto))
            })
            .unwrap();
        let png = encoded_image(image::ImageFormat::Png, 2, 3);
        let images = ProviderStub::answering(StatusCode::OK, &[], &png).await;
        let cover_url = format!("{}/cover.png", images.url);
        let api = anilist(vec![
            ("Berserk", found(&[(30002, "Berserk")], Some(&cover_url))),
            ("Pluto", found(&[(30651, "Pluto")], Some(&cover_url))),
        ])
        .await;
        let providers =
            MetadataProviders::at_with_covers(&api.url, &images.url, Duration::from_secs(5));

        let last = pass(&temp, providers, BulkPassScope::All).await;

        assert_eq!(last.progress, counted(2, 2, 0, 0, 0, 0));
        assert_eq!(images.requests().len(), 1, "only the bare series' cover");
        assert_eq!(stored(&temp, with_volume_cover).2, None);
        let own = stored(&temp, bare).2.unwrap();
        assert_eq!(
            own,
            format!("{}.png", blake3::hash(&png).to_hex()),
            "named by the hash of its bytes"
        );
        assert_eq!(std::fs::read(temp.covers.path().join(&own)).unwrap(), png);
    }

    #[tokio::test]
    async fn a_match_from_a_provider_whose_search_lacks_fields_is_fetched_whole_before_the_merge() {
        let temp = TempDatabase::open();
        let gatsby = temp
            .db
            .setup_new_transaction(|conn| {
                let books = library(conn, "books", false);
                Ok(series(conn, "The Great Gatsby", false, &[books]))
            })
            .unwrap();
        let work = json!({
            "docs": [{
                "key": "/works/OL468431W",
                "title": "The Great Gatsby",
                "author_name": ["F. Scott Fitzgerald"],
                "first_publish_year": 1925,
            }],
        })
        .to_string();
        let stub = ProviderStub::routing(move |uri| {
            let body = if uri.starts_with("/works/") {
                r#"{"description":"A novel of the Jazz Age.","subjects":["Fiction"]}"#.to_string()
            } else {
                work.clone()
            };
            (StatusCode::OK, body).into_response()
        })
        .await;

        let last = pass(&temp, providers_at(&stub), BulkPassScope::All).await;

        assert_eq!(last.progress, counted(1, 1, 0, 0, 0, 0));
        assert_eq!(
            stored(&temp, gatsby),
            (
                Some("A novel of the Jazz Age.".to_string()),
                Some(1925),
                None,
                Some((
                    "openlibrary".to_string(),
                    "OL468431W".to_string(),
                    "auto".to_string()
                ))
            ),
            "the description is on the work's page, which the search lacks"
        );
        let asked: Vec<String> = stub
            .seen()
            .into_iter()
            .map(|request| request.uri.split('?').next().unwrap().to_string())
            .collect();
        assert_eq!(
            asked,
            ["/search.json", "/search.json", "/works/OL468431W.json"]
        );
    }

    #[test]
    fn a_name_is_the_same_in_any_order_case_or_punctuation_and_another_name_is_not() {
        let fitzgerald = words("F. Scott Fitzgerald");
        for same in [
            "Scott F. Fitzgerald",
            "Fitzgerald, F. Scott",
            "  f scott FITZGERALD ",
        ] {
            assert_eq!(words(same), fitzgerald, "{same:?}");
        }
        for other in [
            "Zelda Fitzgerald",
            "Scott Fitzgerald",
            "F. Scott Fitzgerald Jr.",
        ] {
            assert_ne!(words(other), fitzgerald, "{other:?}");
        }
        assert!(words(" , . ").is_empty());
    }

    /// Open Library's stand-in answering a search with `works` — each a key, a title and its
    /// authors — a search by key with that work, and every work's page with a description.
    async fn open_library_with(
        works: &'static [(&'static str, &'static str, &'static str)],
    ) -> ProviderStub {
        let doc = |(key, title, author): &(&str, &str, &str)| json!({ "key": format!("/works/{key}"), "title": title, "author_name": [author] });
        ProviderStub::routing(move |uri| {
            let body = if uri.starts_with("/works/") {
                json!({ "description": "Found by its author." })
            } else if let Some(key) = uri
                .split("works%2F")
                .nth(1)
                .and_then(|rest| rest.split('&').next())
            {
                json!({ "docs": works.iter().filter(|work| work.0 == key).map(doc).collect::<Vec<_>>() })
            } else {
                json!({ "docs": works.iter().map(doc).collect::<Vec<_>>() })
            };
            (StatusCode::OK, body.to_string()).into_response()
        })
        .await
    }

    /// A series named `name` in a books library, holding one book by each of `authors`.
    fn books_series(
        temp: &TempDatabase,
        name: &'static str,
        authors: &'static [&'static str],
    ) -> i64 {
        temp.db
            .setup_new_transaction(move |conn| {
                let books = library(conn, "books", false);
                let series = series(conn, name, false, &[books]);
                for (volume, author) in authors.iter().enumerate() {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, series) \
                         VALUES (?1, ?2, 'epub', 'en', '', ?3, ?4)",
                        params![name, author, format!("/books/{name} v{volume}.epub"), series],
                    )
                    .unwrap();
                }
                Ok(series)
            })
            .unwrap()
    }

    const GATSBYS: &[(&str, &str, &str)] = &[
        ("OL468431W", "The Great Gatsby", "F. Scott Fitzgerald"),
        ("OL4336529W", "The Great Gatsby", "Stephen Matterson"),
        ("OL2627398W", "The great Gatsby", "Richard Daniel Lehan"),
    ];

    #[tokio::test]
    async fn of_several_exact_titles_the_one_by_an_author_of_the_series_books_is_matched() {
        let temp = TempDatabase::open();
        let gatsby = books_series(&temp, "The Great Gatsby", &["Scott F. Fitzgerald"]);
        let stub = open_library_with(GATSBYS).await;

        let last = pass(&temp, providers_at(&stub), BulkPassScope::All).await;

        assert_eq!(last.progress, counted(1, 1, 0, 0, 0, 0));
        assert_eq!(stored(&temp, gatsby).3.unwrap().1, "OL468431W");
    }

    #[tokio::test]
    async fn of_several_loose_titles_the_one_by_an_author_of_the_series_books_is_matched() {
        const BOYS_BOOKS: &[(&str, &str, &str)] = &[
            ("OL1W", "Every Boy's Book", "George Forrest"),
            ("OL2W", "Every boy's book", "Edmund Routledge"),
            ("OL3W", "Every Boy's Book of Sport", "Edmund Routledge"),
        ];
        let temp = TempDatabase::open();
        let boys = books_series(&temp, "Every Boys Book", &["Routledge, Edmund"]);
        let stub = open_library_with(BOYS_BOOKS).await;

        let last = pass(&temp, providers_at(&stub), BulkPassScope::All).await;

        assert_eq!(last.progress, counted(1, 1, 0, 0, 0, 0));
        assert_eq!(stored(&temp, boys).3.unwrap().1, "OL2W");
    }

    #[tokio::test]
    async fn a_rematch_fetches_an_open_library_match_afresh_as_well() {
        let temp = TempDatabase::open();
        let gatsby = books_series(&temp, "The Great Gatsby", &["Scott F. Fitzgerald"]);
        let stub = open_library_with(GATSBYS).await;

        for _ in 0..2 {
            pass_in(
                &temp,
                providers_at(&stub),
                BulkPassScope::All,
                BulkPassMode::Rematch,
            )
            .await;
        }

        let asked: Vec<String> = stub
            .seen()
            .into_iter()
            .map(|request| request.uri.split('?').next().unwrap().to_string())
            .collect();
        assert_eq!(
            asked,
            ["/search.json", "/search.json", "/works/OL468431W.json"].repeat(2)
        );
        assert_eq!(stored(&temp, gatsby).3.unwrap().1, "OL468431W");
    }

    #[tokio::test]
    async fn a_book_naming_several_authors_is_matched_by_any_of_them() {
        let temp = TempDatabase::open();
        let gatsby = books_series(
            &temp,
            "The Great Gatsby",
            &["Unknown Author", "Zelda Fitzgerald, Scott F. Fitzgerald"],
        );
        let stub = open_library_with(GATSBYS).await;

        pass(&temp, providers_at(&stub), BulkPassScope::All).await;

        assert_eq!(stored(&temp, gatsby).3.unwrap().1, "OL468431W");
    }

    #[tokio::test]
    async fn of_several_exact_titles_none_or_two_by_the_books_authors_leave_the_series_for_the_admin(
    ) {
        const PRIDES: &[(&str, &str, &str)] = &[
            ("OL66554W", "Pride and Prejudice", "Jane Austen"),
            ("OL15165350W", "Pride and Prejudice", "Jane Austen"),
            ("OL8786477W", "Pride and Prejudice", "Dario Marianelli"),
        ];
        let temp = TempDatabase::open();
        let pride = books_series(&temp, "Pride and Prejudice", &["Jane Austen"]);
        let gatsby = books_series(&temp, "The Great Gatsby", &["Unknown Author"]);
        let prides = open_library_with(PRIDES).await;
        let gatsbys = open_library_with(GATSBYS).await;

        let pride_pass = pass(&temp, providers_at(&prides), BulkPassScope::Library(1)).await;
        let gatsby_pass = pass(&temp, providers_at(&gatsbys), BulkPassScope::Library(2)).await;

        assert_eq!(
            pride_pass.progress,
            counted(1, 0, 1, 0, 0, 0),
            "two by Jane Austen"
        );
        assert_eq!(
            gatsby_pass.progress,
            counted(1, 0, 1, 0, 0, 0),
            "no author known"
        );
        assert_eq!(stored(&temp, pride).3, None);
        assert_eq!(stored(&temp, gatsby).3, None);
    }
}
