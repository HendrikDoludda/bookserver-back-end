//! The metadata tables: `metadata_cache`, the providers' answers kept so a lookup isn't sent twice,
//! whose key is two columns (provider and request), `series_metadata_sources`, the entry each
//! series is matched to, and `metadata_provider_keys`, the sealed key of each provider that takes
//! one, keyed by its name. All are queried through these dedicated functions instead of the
//! generic `Extract` / `Update` traits.

use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension};

use crate::{
    book_models::{CachedAnswer, CachedAnswerColumns},
    metadata::{merge::MatchedBy, MetadataProvider},
};
use bookserver_core::{
    database_related_scripts::{
        db::{logged, Database},
        db_from_row::FromRow,
    },
    error_types::DatabaseError,
    models::{Comparison, QuerySeparator},
};

/// How long an answer is used: entries rarely change, and a month still lets a provider's
/// corrections through.
pub const LIFETIME_SECONDS: i64 = 30 * 24 * 60 * 60;

/// The answer `provider` gave to `request_key` within the 30 days up to `now`; `None` when it gave
/// none, only an older one, or one stamped after `now`.
pub fn fresh(
    conn: &Connection,
    provider: MetadataProvider,
    request_key: &str,
    now: i64,
) -> Result<Option<String>, DatabaseError> {
    conn.query_row(
        "SELECT provider, request_key, response, fetched_at FROM metadata_cache \
         WHERE provider = ?1 AND request_key = ?2 AND fetched_at > ?3 AND fetched_at <= ?4",
        params![provider.as_str(), request_key, now - LIFETIME_SECONDS, now],
        CachedAnswer::from_row,
    )
    .optional()
    .map(|answer| answer.map(|answer| answer.response))
    .map_err(logged(
        "reading",
        "metadata_cache",
        DatabaseError::QueryFailure,
    ))
}

/// Keeps `response` as `provider`'s answer to `request_key`, fetched at `now`, in place of any
/// earlier one.
pub fn keep(
    conn: &Connection,
    provider: MetadataProvider,
    request_key: &str,
    response: &str,
    now: i64,
) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO metadata_cache (provider, request_key, response, fetched_at) \
         VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (provider, request_key) DO UPDATE SET \
         response = excluded.response, fetched_at = excluded.fetched_at",
        params![provider.as_str(), request_key, response, now],
    )
    .map(|_| ())
    .map_err(logged(
        "inserting into",
        "metadata_cache",
        DatabaseError::InsertionFailure,
    ))
}

/// Records that the series is `provider`'s entry `external_id`, scored `score` by its users,
/// matched at `now`, in place of any match before.
pub fn set_source(
    conn: &Connection,
    series_id: i64,
    provider: MetadataProvider,
    external_id: &str,
    matched_by: MatchedBy,
    score: Option<i64>,
    now: i64,
) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO series_metadata_sources \
         (series_id, provider, external_id, matched_by, matched_at, score) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT (series_id) DO UPDATE SET provider = excluded.provider, \
         external_id = excluded.external_id, matched_by = excluded.matched_by, \
         matched_at = excluded.matched_at, score = excluded.score",
        params![
            series_id,
            provider.as_str(),
            external_id,
            matched_by.as_str(),
            now,
            score
        ],
    )
    .map(|_| ())
    .map_err(logged(
        "inserting into",
        "series_metadata_sources",
        DatabaseError::InsertionFailure,
    ))
}

/// Whether the series is matched to a provider's entry.
pub fn is_matched(conn: &Connection, series_id: i64) -> Result<bool, DatabaseError> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM series_metadata_sources WHERE series_id = ?1)",
        [series_id],
        |row| row.get(0),
    )
    .map_err(logged(
        "reading",
        "series_metadata_sources",
        DatabaseError::QueryFailure,
    ))
}

/// Whether an admin matched the series to a provider's entry.
pub fn is_matched_by_admin(conn: &Connection, series_id: i64) -> Result<bool, DatabaseError> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM series_metadata_sources \
         WHERE series_id = ?1 AND matched_by = ?2)",
        params![series_id, MatchedBy::Admin.as_str()],
        |row| row.get(0),
    )
    .map_err(logged(
        "reading",
        "series_metadata_sources",
        DatabaseError::QueryFailure,
    ))
}

/// The series of `library_id`, or of any library when `None`, that were never matched to a
/// provider's entry, by id.
pub fn unmatched_series(
    conn: &Connection,
    library_id: Option<i64>,
) -> Result<Vec<i64>, DatabaseError> {
    series_without_a_match(conn, library_id, None)
}

/// The series of `library_id`, or of any library when `None`, that no admin matched to a
/// provider's entry — matched automatically, or never — by id.
pub fn rematch_series(
    conn: &Connection,
    library_id: Option<i64>,
) -> Result<Vec<i64>, DatabaseError> {
    series_without_a_match(conn, library_id, Some(MatchedBy::Admin))
}

/// The series of `library_id`, or of any library when `None`, without a match made by
/// `matched_by` — without any match when `None` — by id.
fn series_without_a_match(
    conn: &Connection,
    library_id: Option<i64>,
    matched_by: Option<MatchedBy>,
) -> Result<Vec<i64>, DatabaseError> {
    let failed = || {
        logged(
            "reading",
            "series_metadata_sources",
            DatabaseError::QueryFailure,
        )
    };
    let mut statement = conn
        .prepare(
            "SELECT DISTINCT library_elements.series_id FROM library_elements \
             WHERE (?1 IS NULL OR library_elements.library_id = ?1) \
             AND NOT EXISTS (SELECT 1 FROM series_metadata_sources \
             WHERE series_metadata_sources.series_id = library_elements.series_id \
             AND (?2 IS NULL OR series_metadata_sources.matched_by = ?2)) \
             ORDER BY library_elements.series_id",
        )
        .map_err(failed())?;
    let rows = statement
        .query_map(
            params![library_id, matched_by.map(MatchedBy::as_str)],
            |row| row.get(0),
        )
        .map_err(failed())?;
    rows.collect::<Result<_, _>>().map_err(failed())
}

/// The series of `library_id`, or of any library when `None`, that are matched and hold a
/// numbered book still without a description or a display title — each with its match's provider
/// and entry, by id. A match under a name no provider has any more is left out.
pub fn matched_with_unfilled_volumes(
    conn: &Connection,
    library_id: Option<i64>,
) -> Result<Vec<(i64, MetadataProvider, String)>, DatabaseError> {
    let failed = || {
        logged(
            "reading",
            "series_metadata_sources",
            DatabaseError::QueryFailure,
        )
    };
    let mut statement = conn
        .prepare(
            "SELECT DISTINCT sources.series_id, sources.provider, sources.external_id \
             FROM series_metadata_sources AS sources \
             JOIN library_elements ON library_elements.series_id = sources.series_id \
             WHERE (?1 IS NULL OR library_elements.library_id = ?1) \
             AND EXISTS (SELECT 1 FROM books WHERE books.series = sources.series_id \
             AND books.volume_number IS NOT NULL \
             AND (books.description IS NULL OR trim(books.description) = '' \
             OR books.display_title IS NULL OR trim(books.display_title) = '')) \
             ORDER BY sources.series_id",
        )
        .map_err(failed())?;
    let rows = statement
        .query_map([library_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(failed())?;
    let rows: Vec<(i64, String, String)> = rows.collect::<Result<_, _>>().map_err(failed())?;
    Ok(rows
        .into_iter()
        .filter_map(|(series_id, provider, external_id)| {
            Some((
                series_id,
                MetadataProvider::from_name(&provider)?,
                external_id,
            ))
        })
        .collect())
}

/// The score of each series whose match has one, by series id.
pub fn scores(conn: &Connection) -> Result<HashMap<i64, i64>, DatabaseError> {
    let failed = || {
        logged(
            "reading",
            "series_metadata_sources",
            DatabaseError::QueryFailure,
        )
    };
    let mut statement = conn
        .prepare("SELECT series_id, score FROM series_metadata_sources WHERE score IS NOT NULL")
        .map_err(failed())?;
    let rows = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(failed())?;
    rows.collect::<Result<_, _>>().map_err(failed())
}

/// The score of each series of `library_id` whose match has one, by series id.
pub fn scores_in_library(
    conn: &Connection,
    library_id: i64,
) -> Result<HashMap<i64, i64>, DatabaseError> {
    let failed = || {
        logged(
            "reading",
            "series_metadata_sources",
            DatabaseError::QueryFailure,
        )
    };
    let mut statement = conn
        .prepare(
            "SELECT series_metadata_sources.series_id, series_metadata_sources.score \
             FROM series_metadata_sources JOIN library_elements \
             ON library_elements.series_id = series_metadata_sources.series_id \
             WHERE library_elements.library_id = ?1 AND series_metadata_sources.score IS NOT NULL",
        )
        .map_err(failed())?;
    let rows = statement
        .query_map([library_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(failed())?;
    rows.collect::<Result<_, _>>().map_err(failed())
}

/// The provider of the series' match and its score; both none without a match — the provider for
/// a name no provider has, the score for a match without one.
pub fn match_of(
    conn: &Connection,
    series_id: i64,
) -> Result<(Option<MetadataProvider>, Option<i64>), DatabaseError> {
    conn.query_row(
        "SELECT provider, score FROM series_metadata_sources WHERE series_id = ?1",
        [series_id],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<i64>>(1)?)),
    )
    .optional()
    .map(|found| match found {
        Some((provider, score)) => (MetadataProvider::from_name(&provider), score),
        None => (None, None),
    })
    .map_err(logged(
        "reading",
        "series_metadata_sources",
        DatabaseError::QueryFailure,
    ))
}

/// Deletes every answer that is no longer fresh at `now`; answers how many.
pub fn delete_expired(conn: &Connection, now: i64) -> Result<usize, DatabaseError> {
    Database::remove_entries_where_with_connection::<CachedAnswer>(
        conn,
        &[(CachedAnswerColumns::FetchedAt, Comparison::AtMost)],
        &[&(now - LIFETIME_SECONDS)],
        QuerySeparator::And,
    )
}

/// Keeps `sealed` as `provider`'s key, set at `now`, in place of any key before.
pub fn keep_key(
    conn: &Connection,
    provider: MetadataProvider,
    sealed: &str,
    now: i64,
) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO metadata_provider_keys (provider, sealed_key, set_at) VALUES (?1, ?2, ?3) \
         ON CONFLICT (provider) DO UPDATE SET \
         sealed_key = excluded.sealed_key, set_at = excluded.set_at",
        params![provider.as_str(), sealed, now],
    )
    .map(|_| ())
    .map_err(logged(
        "inserting into",
        "metadata_provider_keys",
        DatabaseError::InsertionFailure,
    ))
}

/// The key stored for `provider`, sealed; `None` when it has none.
pub fn sealed_key(
    conn: &Connection,
    provider: MetadataProvider,
) -> Result<Option<String>, DatabaseError> {
    conn.query_row(
        "SELECT sealed_key FROM metadata_provider_keys WHERE provider = ?1",
        [provider.as_str()],
        |row| row.get(0),
    )
    .optional()
    .map_err(logged(
        "reading",
        "metadata_provider_keys",
        DatabaseError::QueryFailure,
    ))
}

/// The contact an admin set in the app; `None` when there is none.
pub fn stored_contact(conn: &Connection) -> Result<Option<String>, DatabaseError> {
    conn.query_row(
        "SELECT contact FROM metadata_contact WHERE id = 1",
        [],
        |row| row.get(0),
    )
    .optional()
    .map_err(logged(
        "reading",
        "metadata_contact",
        DatabaseError::QueryFailure,
    ))
}

/// Keeps `contact` as the one the admin set in the app, at `now`, in place of any before.
pub fn keep_contact(conn: &Connection, contact: &str, now: i64) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO metadata_contact (id, contact, set_at) VALUES (1, ?1, ?2) \
         ON CONFLICT (id) DO UPDATE SET contact = excluded.contact, set_at = excluded.set_at",
        params![contact, now],
    )
    .map(|_| ())
    .map_err(logged(
        "inserting into",
        "metadata_contact",
        DatabaseError::InsertionFailure,
    ))
}

/// Forgets the contact set in the app, if there is one.
pub fn forget_contact(conn: &Connection) -> Result<(), DatabaseError> {
    conn.execute("DELETE FROM metadata_contact", [])
        .map(|_| ())
        .map_err(logged(
            "deleting from",
            "metadata_contact",
            DatabaseError::OperationFailure,
        ))
}

/// Forgets `provider`'s key, if it has one.
pub fn forget_key(conn: &Connection, provider: MetadataProvider) -> Result<(), DatabaseError> {
    conn.execute(
        "DELETE FROM metadata_provider_keys WHERE provider = ?1",
        [provider.as_str()],
    )
    .map(|_| ())
    .map_err(logged(
        "deleting from",
        "metadata_provider_keys",
        DatabaseError::OperationFailure,
    ))
}

/// Every provider that has a key; a name no provider has any more is left out.
pub fn providers_with_keys(conn: &Connection) -> Result<Vec<MetadataProvider>, DatabaseError> {
    let names = conn
        .prepare("SELECT provider FROM metadata_provider_keys")
        .and_then(|mut statement| {
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(logged(
            "reading",
            "metadata_provider_keys",
            DatabaseError::QueryFailure,
        ))?;
    Ok(names
        .iter()
        .filter_map(|name| MetadataProvider::from_name(name))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookserver_core::test_support::memory_connection;

    const NOW: i64 = 1_800_000_000;
    const ANILIST: MetadataProvider = MetadataProvider::AniList;

    fn stored(conn: &Connection) -> Vec<(String, String, String, i64)> {
        conn.prepare(
            "SELECT provider, request_key, response, fetched_at FROM metadata_cache \
             ORDER BY provider, request_key",
        )
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }

    #[test]
    fn an_answer_is_used_for_30_days_and_then_counts_as_missing() {
        let conn = memory_connection();
        keep(&conn, ANILIST, "search:berserk", "[1]", NOW).unwrap();
        let read = |now| fresh(&conn, ANILIST, "search:berserk", now).unwrap();

        assert_eq!(read(NOW).as_deref(), Some("[1]"));
        assert_eq!(read(NOW + LIFETIME_SECONDS - 1).as_deref(), Some("[1]"));
        assert_eq!(read(NOW + LIFETIME_SECONDS), None, "30 days old");
        assert_eq!(read(NOW - 1), None, "stamped after the time asked about");
    }

    #[test]
    fn a_kept_answer_replaces_the_one_before() {
        let conn = memory_connection();
        keep(&conn, ANILIST, "entry:30002", "old", NOW).unwrap();

        keep(&conn, ANILIST, "entry:30002", "new", NOW + 60).unwrap();

        assert_eq!(
            stored(&conn),
            [(
                "anilist".to_string(),
                "entry:30002".to_string(),
                "new".to_string(),
                NOW + 60
            )]
        );
    }

    #[test]
    fn each_provider_and_request_has_its_own_answer() {
        let conn = memory_connection();
        conn.execute(
            "INSERT INTO metadata_cache (provider, request_key, response, fetched_at) \
             VALUES ('mangadex', 'search:berserk', 'theirs', ?1)",
            [NOW],
        )
        .unwrap();
        keep(&conn, ANILIST, "search:berserk+", "other request", NOW).unwrap();

        assert_eq!(fresh(&conn, ANILIST, "search:berserk", NOW).unwrap(), None);
        keep(&conn, ANILIST, "search:berserk", "ours", NOW).unwrap();
        assert_eq!(
            fresh(&conn, ANILIST, "search:berserk", NOW)
                .unwrap()
                .as_deref(),
            Some("ours")
        );
        assert_eq!(stored(&conn).len(), 3, "the other provider's answer stays");
    }

    #[test]
    fn the_answers_no_longer_fresh_are_deleted_and_counted() {
        let conn = memory_connection();
        for (key, fetched_at) in [
            ("expired long ago", NOW - 2 * LIFETIME_SECONDS),
            ("expired just now", NOW - LIFETIME_SECONDS),
            ("fresh for a second", NOW - LIFETIME_SECONDS + 1),
            ("fresh", NOW),
        ] {
            keep(&conn, ANILIST, key, "[]", fetched_at).unwrap();
        }

        assert_eq!(delete_expired(&conn, NOW).unwrap(), 2);

        let left: Vec<String> = stored(&conn).into_iter().map(|row| row.1).collect();
        assert_eq!(left, ["fresh", "fresh for a second"]);
        for key in left {
            assert!(fresh(&conn, ANILIST, &key, NOW).unwrap().is_some(), "{key}");
        }
    }

    fn library(conn: &Connection) -> i64 {
        conn.execute(
            "INSERT INTO library (library_name, library_type) VALUES ('Manga', 'manga')",
            [],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn series(conn: &Connection, name: &str, libraries: &[i64]) -> i64 {
        conn.execute(
            "INSERT INTO series (name, match_key) VALUES (?1, lower(?1))",
            [name],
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

    #[test]
    fn the_series_never_matched_are_listed_once_each_by_library_or_from_every_one() {
        let conn = memory_connection();
        let manga = library(&conn);
        let favourites = library(&conn);
        let pluto = series(&conn, "Pluto", &[manga, favourites]);
        let berserk = series(&conn, "Berserk", &[manga]);
        let matched = series(&conn, "Monster", &[manga, favourites]);
        let only_favourite = series(&conn, "Akira", &[favourites]);
        series(&conn, "In no library", &[]);
        set_source(
            &conn,
            matched,
            ANILIST,
            "30001",
            MatchedBy::Admin,
            None,
            NOW,
        )
        .unwrap();

        assert_eq!(
            unmatched_series(&conn, None).unwrap(),
            [pluto, berserk, only_favourite],
            "by id, once whatever its libraries, and only from a library"
        );
        assert_eq!(
            unmatched_series(&conn, Some(manga)).unwrap(),
            [pluto, berserk]
        );
        assert_eq!(
            unmatched_series(&conn, Some(favourites)).unwrap(),
            [pluto, only_favourite]
        );
        assert_eq!(
            unmatched_series(&conn, Some(999)).unwrap(),
            Vec::<i64>::new()
        );
        assert!(is_matched(&conn, matched).unwrap());
        for series in [pluto, berserk, 999] {
            assert!(!is_matched(&conn, series).unwrap(), "{series}");
        }
    }

    #[test]
    fn a_rematch_lists_every_series_of_its_scope_but_those_an_admin_matched() {
        let conn = memory_connection();
        let manga = library(&conn);
        let favourites = library(&conn);
        let never = series(&conn, "Pluto", &[manga, favourites]);
        let automatic = series(&conn, "Berserk", &[manga]);
        let confirmed = series(&conn, "Monster", &[manga, favourites]);
        let elsewhere = series(&conn, "Akira", &[favourites]);
        series(&conn, "In no library", &[]);
        for (series, by) in [(automatic, MatchedBy::Auto), (confirmed, MatchedBy::Admin)] {
            set_source(&conn, series, ANILIST, "1", by, None, NOW).unwrap();
        }

        assert_eq!(
            rematch_series(&conn, Some(manga)).unwrap(),
            [never, automatic]
        );
        assert_eq!(
            rematch_series(&conn, None).unwrap(),
            [never, automatic, elsewhere]
        );
        assert_eq!(
            unmatched_series(&conn, Some(manga)).unwrap(),
            [never],
            "a fill still skips every match"
        );
        assert!(is_matched_by_admin(&conn, confirmed).unwrap());
        for series in [never, automatic, 999] {
            assert!(!is_matched_by_admin(&conn, series).unwrap(), "{series}");
        }
    }

    #[test]
    fn a_providers_key_is_kept_replaced_and_forgotten() {
        let conn = memory_connection();
        let keys = |conn: &Connection| -> Vec<(String, String, i64)> {
            conn.prepare(
                "SELECT provider, sealed_key, set_at FROM metadata_provider_keys ORDER BY provider",
            )
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
        };

        keep_key(&conn, MetadataProvider::Metron, "first", NOW).unwrap();
        keep_key(&conn, MetadataProvider::ComicVine, "other", NOW).unwrap();
        keep_key(&conn, MetadataProvider::Metron, "second", NOW + 1).unwrap();
        assert_eq!(
            keys(&conn),
            [
                ("comicvine".to_string(), "other".to_string(), NOW),
                ("metron".to_string(), "second".to_string(), NOW + 1),
            ]
        );
        let mut with_keys = providers_with_keys(&conn).unwrap();
        with_keys.sort_by_key(|provider| provider.as_str());
        assert_eq!(
            with_keys,
            [MetadataProvider::ComicVine, MetadataProvider::Metron]
        );

        assert_eq!(
            sealed_key(&conn, MetadataProvider::Metron)
                .unwrap()
                .as_deref(),
            Some("second")
        );

        forget_key(&conn, MetadataProvider::Metron).unwrap();
        forget_key(&conn, MetadataProvider::Metron).unwrap();
        assert_eq!(sealed_key(&conn, MetadataProvider::Metron).unwrap(), None);
        assert_eq!(
            providers_with_keys(&conn).unwrap(),
            [MetadataProvider::ComicVine]
        );
    }

    #[test]
    fn a_key_kept_under_a_name_no_provider_has_is_left_out() {
        let conn = memory_connection();
        conn.execute(
            "INSERT INTO metadata_provider_keys (provider, sealed_key, set_at) \
             VALUES ('gone', 'x', 1)",
            [],
        )
        .unwrap();

        assert!(providers_with_keys(&conn).unwrap().is_empty());
    }

    #[test]
    fn the_matched_series_with_unfilled_volumes_are_listed_whatever_their_match() {
        let conn = memory_connection();
        conn.execute_batch(
            "INSERT INTO library (id, library_name, library_type) VALUES (1, 'Comics', 'comics'), \
             (2, 'Manga', 'manga'); \
             INSERT INTO series (id, name, match_key) VALUES (1, 'Saga', 'saga'), \
             (2, 'Filled', 'filled'), (3, 'Unnumbered', 'unnumbered'), \
             (4, 'Berserk', 'berserk'), (5, 'Elsewhere', 'elsewhere'), (6, 'Unmatched', 'unmatched'), \
             (7, 'Untitled', 'untitled'); \
             INSERT INTO library_elements (library_id, series_id) VALUES (1, 1), (1, 2), (1, 3), \
             (2, 4), (2, 5), (1, 6), (1, 7); \
             INSERT INTO series_metadata_sources (series_id, provider, external_id, matched_by, matched_at) \
             VALUES (1, 'wikidata', 'Q3790673', 'admin', 0), (2, 'wikidata', 'Q2', 'auto', 0), \
             (3, 'wikidata', 'Q3', 'auto', 0), (4, 'anilist', '30002', 'auto', 0), \
             (5, 'wikidata', 'Q5', 'auto', 0), (7, 'wikidata', 'Q7', 'auto', 0);",
        )
        .unwrap();
        for (series, volume, description, display_title) in [
            (1, Some(1), Some("Described"), Some("Named")),
            (1, Some(2), None, Some("Named")),
            (2, Some(1), Some("Described"), Some("Named")),
            (3, None, None, None),
            (4, Some(1), None, None),
            (5, Some(1), Some(" "), Some("Named")),
            (6, Some(1), None, None),
            (7, Some(1), Some("Described"), None),
        ] {
            conn.execute(
                "INSERT INTO books (title, author, format, language, tags, file_path, series, \
                 volume_number, description, display_title) \
                 VALUES ('B', 'A', 'cbz', 'en', '', ?1, ?2, ?3, ?4, ?5)",
                params![
                    format!("/b/{series}-{volume:?}"),
                    series,
                    volume,
                    description,
                    display_title
                ],
            )
            .unwrap();
        }

        let all = matched_with_unfilled_volumes(&conn, None).unwrap();
        assert_eq!(
            all,
            [
                (1, MetadataProvider::Wikidata, "Q3790673".to_string()),
                (4, MetadataProvider::AniList, "30002".to_string()),
                (5, MetadataProvider::Wikidata, "Q5".to_string()),
                (7, MetadataProvider::Wikidata, "Q7".to_string()),
            ],
            "each once, a book without a description or a display title, whatever its match; \
             filled, unnumbered and unmatched series left out"
        );
        assert_eq!(
            matched_with_unfilled_volumes(&conn, Some(1)).unwrap(),
            [
                (1, MetadataProvider::Wikidata, "Q3790673".to_string()),
                (7, MetadataProvider::Wikidata, "Q7".to_string()),
            ]
        );
    }

    #[test]
    fn the_contact_set_in_the_app_is_kept_replaced_and_forgotten() {
        let conn = memory_connection();
        assert_eq!(stored_contact(&conn).unwrap(), None);

        keep_contact(&conn, "first@example.org", NOW).unwrap();
        keep_contact(&conn, "second@example.org", NOW + 1).unwrap();
        assert_eq!(
            stored_contact(&conn).unwrap().as_deref(),
            Some("second@example.org")
        );

        forget_contact(&conn).unwrap();
        forget_contact(&conn).unwrap();
        assert_eq!(stored_contact(&conn).unwrap(), None);
    }
}
