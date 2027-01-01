//! The tables the providers' shared parts keep: `metadata_cache`, every provider's answers kept so
//! a lookup isn't sent twice, whose key is two columns (provider and request), `metadata_contact`,
//! the one contact an admin set in the app, and `metadata_provider_keys`, the sealed key of each
//! provider that takes one, keyed by its name. All are queried through these dedicated functions
//! instead of the generic `Extract` / `Update` traits.

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension};

use super::{
    db::{logged, Database},
    db_from_row::FromRow,
};
use crate::{
    data_models::provider_model::{CachedAnswer, CachedAnswerColumns},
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
    provider: &str,
    request_key: &str,
    now: i64,
) -> Result<Option<String>, DatabaseError> {
    conn.query_row(
        "SELECT provider, request_key, response, fetched_at FROM metadata_cache \
         WHERE provider = ?1 AND request_key = ?2 AND fetched_at > ?3 AND fetched_at <= ?4",
        params![provider, request_key, now - LIFETIME_SECONDS, now],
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
    provider: &str,
    request_key: &str,
    response: &str,
    now: i64,
) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO metadata_cache (provider, request_key, response, fetched_at) \
         VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (provider, request_key) DO UPDATE SET \
         response = excluded.response, fetched_at = excluded.fetched_at",
        params![provider, request_key, response, now],
    )
    .map(|_| ())
    .map_err(logged(
        "inserting into",
        "metadata_cache",
        DatabaseError::InsertionFailure,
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

/// Keeps `sealed` as `provider`'s key, set at `now`, in place of any key before.
pub fn keep_key(
    conn: &Connection,
    provider: &str,
    sealed: &str,
    now: i64,
) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO metadata_provider_keys (provider, sealed_key, set_at) VALUES (?1, ?2, ?3) \
         ON CONFLICT (provider) DO UPDATE SET \
         sealed_key = excluded.sealed_key, set_at = excluded.set_at",
        params![provider, sealed, now],
    )
    .map(|_| ())
    .map_err(logged(
        "inserting into",
        "metadata_provider_keys",
        DatabaseError::InsertionFailure,
    ))
}

/// The key stored for `provider`, sealed; `None` when it has none.
pub fn sealed_key(conn: &Connection, provider: &str) -> Result<Option<String>, DatabaseError> {
    conn.query_row(
        "SELECT sealed_key FROM metadata_provider_keys WHERE provider = ?1",
        [provider],
        |row| row.get(0),
    )
    .optional()
    .map_err(logged(
        "reading",
        "metadata_provider_keys",
        DatabaseError::QueryFailure,
    ))
}

/// Forgets `provider`'s key, if it has one.
pub fn forget_key(conn: &Connection, provider: &str) -> Result<(), DatabaseError> {
    conn.execute(
        "DELETE FROM metadata_provider_keys WHERE provider = ?1",
        [provider],
    )
    .map(|_| ())
    .map_err(logged(
        "deleting from",
        "metadata_provider_keys",
        DatabaseError::OperationFailure,
    ))
}

/// The name of every provider that has a key.
pub fn providers_with_keys(conn: &Connection) -> Result<HashSet<String>, DatabaseError> {
    conn.prepare("SELECT provider FROM metadata_provider_keys")
        .and_then(|mut statement| {
            statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<HashSet<_>>>()
        })
        .map_err(logged(
            "reading",
            "metadata_provider_keys",
            DatabaseError::QueryFailure,
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::memory_connection;

    const NOW: i64 = 1_800_000_000;
    const ANILIST: &str = "anilist";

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

        keep_key(&conn, "metron", "first", NOW).unwrap();
        keep_key(&conn, "comicvine", "other", NOW).unwrap();
        keep_key(&conn, "metron", "second", NOW + 1).unwrap();
        assert_eq!(
            keys(&conn),
            [
                ("comicvine".to_string(), "other".to_string(), NOW),
                ("metron".to_string(), "second".to_string(), NOW + 1),
            ]
        );
        assert_eq!(
            providers_with_keys(&conn).unwrap(),
            HashSet::from(["comicvine".to_string(), "metron".to_string()])
        );

        assert_eq!(
            sealed_key(&conn, "metron").unwrap().as_deref(),
            Some("second")
        );

        forget_key(&conn, "metron").unwrap();
        forget_key(&conn, "metron").unwrap();
        assert_eq!(sealed_key(&conn, "metron").unwrap(), None);
        assert_eq!(
            providers_with_keys(&conn).unwrap(),
            HashSet::from(["comicvine".to_string()])
        );
    }
}
