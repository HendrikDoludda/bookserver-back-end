use crate::database_related_scripts::db::logged;
use crate::error_types::DatabaseError;
use chrono::{DateTime, Local, NaiveDateTime};
use rusqlite::{Connection, OptionalExtension};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use unicode_normalization::UnicodeNormalization;

// A single migration: a version number, a human-readable label, the SQL
// to run, and a Rust step to run after it for a change SQLite's SQL can't
// make. Versions must be unique and applied in ascending order.
struct Migration {
    version: i64,
    name: &'static str,
    sql: &'static str,
    step: Option<Step>,
}

/// Rust a migration runs after its SQL, inside the migration's transaction.
type Step = fn(&Connection) -> Result<(), DatabaseError>;

// `include_str!` reads the file at COMPILE time and bakes its contents into
// the binary as a &'static str. That means the migrations/ folder does not
// need to ship next to the executable — the SQL travels inside it.
// The path is resolved relative to THIS source file.
const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "initial_schema",
        sql: include_str!("../../migrations/0001_initial_schema.sql"),
        step: None,
    },
    Migration {
        version: 2,
        name: "reading_modes",
        sql: include_str!("../../migrations/0002_reading_modes.sql"),
        step: None,
    },
    Migration {
        version: 3,
        name: "books_series_foreign_key",
        sql: include_str!("../../migrations/0003_books_series_foreign_key.sql"),
        step: None,
    },
    Migration {
        version: 4,
        name: "cover_file_names",
        sql: include_str!("../../migrations/0004_cover_file_names.sql"),
        step: None,
    },
    Migration {
        version: 5,
        name: "series_match_key",
        sql: include_str!("../../migrations/0005_series_match_key.sql"),
        step: None,
    },
    Migration {
        version: 6,
        name: "directories",
        sql: include_str!("../../migrations/0006_directories.sql"),
        step: None,
    },
    Migration {
        version: 7,
        name: "book fingerprints",
        sql: include_str!("../../migrations/0007_book_fingerprints.sql"),
        step: None,
    },
    Migration {
        version: 8,
        name: "series_match_key_composed",
        sql: include_str!("../../migrations/0008_series_match_key_composed.sql"),
        step: Some(compose_match_keys),
    },
    Migration {
        version: 9,
        name: "series_match_keys",
        sql: include_str!("../../migrations/0009_series_match_keys.sql"),
        step: None,
    },
    Migration {
        version: 10,
        name: "reading_progress",
        sql: include_str!("../../migrations/0010_reading_progress.sql"),
        step: None,
    },
    Migration {
        version: 11,
        name: "metadata_enrichment",
        sql: include_str!("../../migrations/0011_metadata_enrichment.sql"),
        step: None,
    },
    Migration {
        version: 12,
        name: "adult_metadata",
        sql: include_str!("../../migrations/0012_adult_metadata.sql"),
        step: None,
    },
    Migration {
        version: 13,
        name: "match_scores",
        sql: include_str!("../../migrations/0013_match_scores.sql"),
        step: None,
    },
    Migration {
        version: 14,
        name: "read_authors",
        sql: include_str!("../../migrations/0014_read_authors.sql"),
        step: None,
    },
    Migration {
        version: 15,
        name: "metadata_provider_choice",
        sql: include_str!("../../migrations/0015_metadata_provider_choice.sql"),
        step: None,
    },
    Migration {
        version: 16,
        name: "metadata_provider_keys",
        sql: include_str!("../../migrations/0016_metadata_provider_keys.sql"),
        step: None,
    },
    Migration {
        version: 17,
        name: "read_descriptions",
        sql: include_str!("../../migrations/0017_read_descriptions.sql"),
        step: None,
    },
    Migration {
        version: 18,
        name: "metadata_contact",
        sql: include_str!("../../migrations/0018_metadata_contact.sql"),
        step: None,
    },
    Migration {
        version: 19,
        name: "book_details",
        sql: include_str!("../../migrations/0019_book_details.sql"),
        step: None,
    },
    Migration {
        version: 20,
        name: "hand_edited",
        sql: include_str!("../../migrations/0020_hand_edited.sql"),
        step: None,
    },
    Migration {
        version: 21,
        name: "search_index",
        sql: include_str!("../../migrations/0021_search_index.sql"),
        step: None,
    },
    Migration {
        version: 22,
        name: "plan_to_read",
        sql: include_str!("../../migrations/0022_plan_to_read.sql"),
        step: None,
    },
    Migration {
        version: 23,
        name: "library_reading_modes",
        sql: include_str!("../../migrations/0023_library_reading_modes.sql"),
        step: None,
    },
    Migration {
        version: 24,
        name: "book_chapters",
        sql: include_str!("../../migrations/0024_book_chapters.sql"),
        step: None,
    },
    Migration {
        version: 25,
        name: "upload_staging",
        sql: include_str!("../../migrations/0025_upload_staging.sql"),
        step: None,
    },
    Migration {
        version: 26,
        name: "admin_translations",
        sql: include_str!("../../migrations/0026_admin_translations.sql"),
        step: None,
    },
    Migration {
        version: 27,
        name: "email_settings",
        sql: include_str!("../../migrations/0027_email_settings.sql"),
        step: None,
    },
    Migration {
        version: 28,
        name: "series_scores",
        sql: include_str!("../../migrations/0028_series_scores.sql"),
        step: None,
    },
    Migration {
        version: 29,
        name: "admin_account_controls",
        sql: include_str!("../../migrations/0029_admin_account_controls.sql"),
        step: None,
    },
    Migration {
        version: 30,
        name: "checkpoints",
        sql: include_str!("../../migrations/0030_checkpoints.sql"),
        step: None,
    },
    Migration {
        version: 31,
        name: "invites",
        sql: include_str!("../../migrations/0031_invites.sql"),
        step: None,
    },
    Migration {
        version: 32,
        name: "unscanned_directories",
        sql: include_str!("../../migrations/0032_unscanned_directories.sql"),
        step: None,
    },
    Migration {
        version: 33,
        name: "audiobooks",
        sql: include_str!("../../migrations/0033_audiobooks.sql"),
        step: None,
    },
];

/// Migration 8: every series' match key composed (NFC), as the scanner now builds its keys.
fn compose_match_keys(conn: &Connection) -> Result<(), DatabaseError> {
    let keys = conn
        .prepare("SELECT id, match_key FROM series ORDER BY id")
        .and_then(|mut statement| {
            statement
                .query_map([], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(logged("reading", "series", DatabaseError::QueryFailure))?;
    for (id, key) in keys {
        let composed: String = key.nfc().collect();
        if composed != key {
            conn.execute(
                "UPDATE series SET match_key = ?1 WHERE id = ?2",
                rusqlite::params![composed, id],
            )
            .map_err(logged(
                "composing the match key of",
                "series",
                DatabaseError::OperationFailure,
            ))?;
        }
    }
    Ok(())
}

/// The newest schema this server knows.
const KNOWN: i64 = MIGRATIONS[MIGRATIONS.len() - 1].version;

/// The newest migration `schema_migrations` records, or `None` for a fresh database: no such
/// table, or nothing in it.
fn latest_applied(conn: &Connection) -> Result<Option<i64>, DatabaseError> {
    let has_table = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations'",
            [],
            |_| Ok(()),
        )
        .optional()
        .map_err(logged(
            "reading",
            "sqlite_master",
            DatabaseError::QueryFailure,
        ))?
        .is_some();
    if !has_table {
        return Ok(None);
    }
    conn.query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
        row.get(0)
    })
    .map_err(logged(
        "reading",
        "schema_migrations",
        DatabaseError::QueryFailure,
    ))
}

/// Refuses a database a newer server has migrated: this one would run against tables it doesn't
/// know.
fn refuse_unknown(latest: Option<i64>) -> Result<(), DatabaseError> {
    match latest {
        Some(found) if found > KNOWN => Err(DatabaseError::SchemaTooNew {
            found,
            known: KNOWN,
        }),
        _ => Ok(()),
    }
}

/// The first migration `run` would apply to a database that already holds a schema, or `None`
/// when it is fresh or up to date. A database newer than this server is refused.
pub fn first_pending(conn: &Connection) -> Result<Option<i64>, DatabaseError> {
    let latest = latest_applied(conn)?;
    refuse_unknown(latest)?;
    if latest.is_none() {
        return Ok(None);
    }
    let applied = conn
        .prepare("SELECT version FROM schema_migrations")
        .and_then(|mut statement| {
            statement
                .query_map([], |row| row.get::<_, i64>(0))?
                .collect::<Result<HashSet<_>, _>>()
        })
        .map_err(logged(
            "reading",
            "schema_migrations",
            DatabaseError::QueryFailure,
        ))?;
    Ok(MIGRATIONS
        .iter()
        .map(|m| m.version)
        .find(|version| !applied.contains(version)))
}

/// The name of the backup taken before `first_pending` runs, at the local time `at`. No `:`:
/// Windows refuses it in a file name.
fn backup_file_name(first_pending: i64, at: NaiveDateTime) -> String {
    format!(
        "app_data-before-{first_pending:04}-{}.sqlite",
        at.format("%Y%m%d-%H%M%S")
    )
}

/// Writes a copy of the database into `folder`, made if missing, before `first_pending` runs.
/// `VACUUM INTO` and not a file copy: under WAL the last commits may still sit in the `-wal` file.
pub fn back_up(
    conn: &Connection,
    folder: &Path,
    first_pending: i64,
    now: SystemTime,
) -> Result<PathBuf, DatabaseError> {
    fs::create_dir_all(folder).map_err(|cause| {
        tracing::error!(
            "making the backup folder {} failed: {cause}",
            folder.display()
        );
        DatabaseError::BackupFailure
    })?;
    let at = DateTime::<Local>::from(now).naive_local();
    let path = folder.join(backup_file_name(first_pending, at));
    let Some(target) = path.to_str() else {
        tracing::error!("the backup path {} isn't UTF-8", path.display());
        return Err(DatabaseError::BackupFailure);
    };
    conn.execute("VACUUM INTO ?1", [target]).map_err(logged(
        "backing up",
        "the database",
        DatabaseError::BackupFailure,
    ))?;
    tracing::info!(
        "Backed up the database to {} before migration {first_pending:04}",
        path.display()
    );
    Ok(path)
}

/// Applies every migration not yet recorded in `schema_migrations`, refusing a database a newer
/// server migrated.
pub fn run(conn: &mut Connection) -> Result<(), DatabaseError> {
    apply(conn, MIGRATIONS)
}

// Apply every migration of `migrations` that has not yet been recorded in `schema_migrations`.
// Each migration runs inside its own transaction: if anything inside the SQL
// or its step fails, SQLite rolls the whole thing back so the DB never ends up
// in a half-migrated state.
fn apply(conn: &mut Connection, migrations: &[Migration]) -> Result<(), DatabaseError> {
    // 1. Bookkeeping table. Created with the same idempotent style as the
    //    real tables, so this function is safe to call on every startup.
    conn.execute(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version    INTEGER PRIMARY KEY,
            applied_at INTEGER NOT NULL
        )",
        [],
    )
    .map_err(logged(
        "creating",
        "schema_migrations",
        DatabaseError::DatabaseInitializationFailure,
    ))?;

    refuse_unknown(latest_applied(conn)?)?;

    // 2. Walk the migrations in order and apply any that are missing.
    for m in migrations {
        let already_applied = conn
            .query_row(
                "SELECT 1 FROM schema_migrations WHERE version = ?1",
                [m.version],
                |_| Ok(()),
            )
            .optional()
            .map_err(logged(
                "reading",
                "schema_migrations",
                DatabaseError::OperationFailure,
            ))?
            .is_some();

        if already_applied {
            continue;
        }

        let tx = conn.transaction().map_err(logged(
            "starting a transaction for migration",
            m.name,
            DatabaseError::TransactionFailure,
        ))?;

        tx.execute_batch(m.sql).map_err(logged(
            "applying migration",
            m.name,
            DatabaseError::DatabaseInitializationFailure,
        ))?;
        if let Some(step) = m.step {
            step(&tx)?;
        }

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        tx.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
            rusqlite::params![m.version, now],
        )
        .map_err(logged(
            "recording migration",
            m.name,
            DatabaseError::ConnectionExecutableFailure,
        ))?;

        tx.commit().map_err(logged(
            "committing migration",
            m.name,
            DatabaseError::OperationCommitFailure,
        ))?;

        tracing::info!("Applied migration {:04} {}", m.version, m.name);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database_related_scripts::db::{configure, Database};
    use crate::test_support::{
        capture_logs, insert_language, insert_texts, insert_user, memory_connection,
        migrated_connection, TempDir,
    };
    use chrono::NaiveDate;
    use rusqlite::params;

    #[test]
    fn deleting_a_user_deletes_only_their_auth_rows() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");

        for user_id in [alice, bob] {
            let unique = format!("for-{user_id}");
            conn.execute(
                "INSERT INTO email_codes (user_id, purpose, code_hash, expires_at, \
                 last_sent_at, sent_in_window, window_started_at) \
                 VALUES (?1, 'reset_password', ?2, 0, 0, 1, 0)",
                params![user_id, unique],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO sessions (user_id, device_id, device_name, platform, \
                 refresh_token_hashed, refresh_token_valid_until, session_token_hashed, \
                 session_token_valid_until, last_used_at) \
                 VALUES (?1, ?2, 'phone', 'ios', ?2, 0, ?2, 0, 0)",
                params![user_id, unique],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO recovery_codes (user_id, code_hash) VALUES (?1, ?2)",
                params![user_id, unique],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO totp (user_id, authentication_secret) VALUES (?1, 'secret')",
                params![user_id],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO login_challenges (user_id, token_hashed, expires_at, device_id, \
                 device_name, platform) VALUES (?1, ?2, 0, 'device', 'phone', 'ios')",
                params![user_id, unique],
            )
            .unwrap();
        }

        conn.execute("DELETE FROM users WHERE id = ?1", [alice])
            .unwrap();

        for table in [
            "email_codes",
            "sessions",
            "recovery_codes",
            "totp",
            "login_challenges",
        ] {
            let count = |user_id: i64| -> i64 {
                conn.query_row(
                    &format!("SELECT COUNT(*) FROM {table} WHERE user_id = ?1"),
                    [user_id],
                    |row| row.get(0),
                )
                .unwrap()
            };
            assert_eq!(
                count(alice),
                0,
                "{table} still has rows of the deleted user"
            );
            assert_eq!(count(bob), 1, "{table} lost rows of another user");
        }
    }

    #[test]
    fn deleting_a_user_deletes_only_their_settings() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        for user_id in [alice, bob] {
            conn.execute(
                "INSERT INTO user_settings (user_id, locale) VALUES (?1, 'de')",
                [user_id],
            )
            .unwrap();
        }

        conn.execute("DELETE FROM users WHERE id = ?1", [alice])
            .unwrap();

        let owners: Vec<i64> = conn
            .prepare("SELECT user_id FROM user_settings")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(owners, [bob]);
    }

    fn add_session(
        conn: &Connection,
        user_id: i64,
        device: &str,
        session: &str,
        refresh: &str,
    ) -> rusqlite::Result<usize> {
        conn.execute(
            "INSERT INTO sessions (user_id, device_id, device_name, platform, \
             refresh_token_hashed, refresh_token_valid_until, session_token_hashed, \
             session_token_valid_until, last_used_at) \
             VALUES (?1, ?2, 'phone', 'ios', ?3, 0, ?4, 0, 0)",
            params![user_id, device, refresh, session],
        )
    }

    #[test]
    fn a_user_has_at_most_one_session_per_device() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        add_session(&conn, alice, "device-1", "s1", "r1").unwrap();

        assert!(add_session(&conn, alice, "device-1", "s2", "r2").is_err());
        assert!(
            add_session(&conn, bob, "device-1", "s3", "r3").is_ok(),
            "the same device id on another account is a different session"
        );
    }

    #[test]
    fn session_and_refresh_tokens_are_unique() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        add_session(&conn, alice, "device-1", "same-session", "r1").unwrap();
        add_session(&conn, alice, "device-2", "s2", "same-refresh").unwrap();

        assert!(add_session(&conn, alice, "device-3", "same-session", "r3").is_err());
        assert!(add_session(&conn, alice, "device-4", "s4", "same-refresh").is_err());
    }

    /// Whether a column refuses NULL, read from the schema itself.
    fn refuses_null(conn: &Connection, table: &str, column: &str) -> bool {
        conn.query_row(
            "SELECT \"notnull\" FROM pragma_table_info(?1) WHERE name = ?2",
            [table, column],
            |row| row.get(0),
        )
        .unwrap_or_else(|err| panic!("{table}.{column}: {err}"))
    }

    #[test]
    fn a_book_table_column_allows_null_exactly_when_its_rust_field_is_an_option() {
        let conn = memory_connection();
        let required = [
            ("books", "title"),
            ("books", "author"),
            ("books", "format"),
            ("books", "language"),
            ("books", "tags"),
            ("books", "file_path"),
            ("books", "details_version"),
            ("books", "hand_edited"),
            ("library", "library_name"),
            ("library", "library_type"),
            ("library", "is_sensitive"),
            ("library", "adult_metadata"),
            ("series", "name"),
            ("series", "match_key"),
            ("series", "is_sensitive"),
            ("series", "hand_edited"),
            ("directories", "path"),
            ("directories", "scanned"),
            ("directories", "created_at"),
        ];
        let optional = [
            ("books", "cover_image"),
            ("books", "description"),
            ("books", "page_count"),
            ("books", "volume_number"),
            ("books", "chapter_number"),
            ("books", "page_number"),
            ("books", "file_hash"),
            ("books", "last_modified"),
            ("books", "file_size"),
            ("books", "series"),
            ("books", "reading_direction"),
            ("books", "directory_id"),
            ("books", "fingerprint"),
            ("books", "display_title"),
            ("books", "word_count"),
            ("books", "duration_ms"),
            ("books", "narrator"),
            ("library", "cover_image"),
            ("library", "description"),
            ("library", "metadata_provider"),
            ("series", "description"),
            ("series", "cover_image"),
            ("series", "start_release_year"),
            ("series", "end_release_year"),
            ("directories", "library_id"),
        ];
        for (table, column) in required {
            assert!(
                refuses_null(&conn, table, column),
                "{table}.{column} must refuse NULL"
            );
        }
        for (table, column) in optional {
            assert!(
                !refuses_null(&conn, table, column),
                "{table}.{column} must allow NULL"
            );
        }
        // A new column has to be sorted into one of the lists above.
        for table in ["books", "library", "series", "directories"] {
            let columns: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name != 'id'",
                    [table],
                    |row| row.get(0),
                )
                .unwrap();
            let listed = required
                .iter()
                .chain(&optional)
                .filter(|(listed_table, _)| *listed_table == table)
                .count();
            assert_eq!(columns, listed as i64, "every column of {table} is listed");
        }
    }

    #[test]
    fn a_database_of_the_first_schema_gets_the_later_ones_and_keeps_its_books() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        // As a server of the first schema left it.
        conn.execute_batch(MIGRATIONS[0].sql).unwrap();
        conn.execute(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, \
             applied_at INTEGER NOT NULL)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (1, 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO books (title, author, format, language, tags, file_path) \
             VALUES ('Berserk', 'Kentaro Miura', 'cbz', 'ja', '', '/books/Berserk v01.cbz')",
            [],
        )
        .unwrap();
        let versions = |conn: &Connection| -> Vec<i64> {
            conn.prepare("SELECT version FROM schema_migrations ORDER BY version")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };

        run(&mut conn).unwrap();

        let (title, direction): (String, Option<String>) = conn
            .query_row("SELECT title, reading_direction FROM books", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!(title, "Berserk");
        assert_eq!(direction, None, "a book scanned before states no direction");
        let modes: i64 = conn
            .query_row("SELECT COUNT(*) FROM reading_modes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(modes, 0);
        let every_version: Vec<i64> = MIGRATIONS.iter().map(|m| m.version).collect();
        assert_eq!(versions(&conn), every_version);

        run(&mut conn).unwrap();
        assert_eq!(
            versions(&conn),
            every_version,
            "the next start applies nothing again"
        );
    }

    #[test]
    fn a_books_reading_direction_is_rtl_ltr_or_none() {
        let conn = memory_connection();
        let insert = |direction: Option<&str>, path: &str| {
            conn.execute(
                "INSERT INTO books (title, author, format, language, tags, file_path, \
                 reading_direction) VALUES ('t', 'a', 'cbz', 'ja', '', ?1, ?2)",
                params![path, direction],
            )
        };
        assert!(insert(Some("rtl"), "/books/a.cbz").is_ok());
        assert!(insert(Some("ltr"), "/books/b.cbz").is_ok());
        assert!(insert(None, "/books/c.cbz").is_ok());
        for refused in ["continuous", "RTL", ""] {
            assert!(
                insert(Some(refused), &format!("/books/{refused}-d.cbz")).is_err(),
                "{refused:?} must be refused"
            );
        }
    }

    fn insert_series(conn: &Connection, name: &str) -> i64 {
        conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
            .unwrap();
        conn.last_insert_rowid()
    }

    fn add_reading_mode(
        conn: &Connection,
        user_id: i64,
        series_id: i64,
        mode: &str,
    ) -> rusqlite::Result<usize> {
        conn.execute(
            "INSERT INTO reading_modes (user_id, series_id, mode) VALUES (?1, ?2, ?3)",
            params![user_id, series_id, mode],
        )
    }

    #[test]
    fn a_reading_mode_is_rtl_ltr_or_continuous_and_one_per_user_and_series() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let berserk = insert_series(&conn, "berserk");

        for refused in ["sideways", "RTL", ""] {
            assert!(
                add_reading_mode(&conn, alice, berserk, refused).is_err(),
                "{refused:?} must be refused"
            );
        }
        assert!(add_reading_mode(&conn, alice, berserk, "continuous").is_ok());
        assert!(
            add_reading_mode(&conn, alice, berserk, "rtl").is_err(),
            "one mode per user and series"
        );
        assert!(
            add_reading_mode(&conn, alice, berserk + 1, "rtl").is_err(),
            "only a series that exists"
        );
    }

    #[test]
    fn deleting_a_user_or_a_series_deletes_only_their_reading_modes() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        let berserk = insert_series(&conn, "berserk");
        let monster = insert_series(&conn, "monster");
        for user_id in [alice, bob] {
            for series_id in [berserk, monster] {
                add_reading_mode(&conn, user_id, series_id, "rtl").unwrap();
            }
        }
        let left = || -> Vec<(i64, i64)> {
            conn.prepare("SELECT user_id, series_id FROM reading_modes ORDER BY user_id, series_id")
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };

        conn.execute("DELETE FROM users WHERE id = ?1", [alice])
            .unwrap();
        assert_eq!(left(), [(bob, berserk), (bob, monster)]);

        conn.execute("DELETE FROM series WHERE id = ?1", [berserk])
            .unwrap();
        assert_eq!(left(), [(bob, monster)]);
    }

    fn add_plan(conn: &Connection, user_id: i64, series_id: i64) -> rusqlite::Result<usize> {
        conn.execute(
            "INSERT INTO plan_to_read (user_id, series_id, added_at) VALUES (?1, ?2, 100)",
            params![user_id, series_id],
        )
    }

    #[test]
    fn a_plan_is_one_per_user_and_series_and_only_for_ones_that_exist() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let berserk = insert_series(&conn, "berserk");

        assert!(add_plan(&conn, alice, berserk).is_ok());
        assert!(
            add_plan(&conn, alice, berserk).is_err(),
            "one plan per user and series"
        );
        assert!(
            add_plan(&conn, alice, berserk + 1).is_err(),
            "only a series that exists"
        );
        assert!(
            add_plan(&conn, alice + 1, berserk).is_err(),
            "only a user that exists"
        );
        assert!(
            conn.execute(
                "INSERT INTO plan_to_read (user_id, series_id) VALUES (?1, ?2)",
                params![alice, insert_series(&conn, "monster")],
            )
            .is_err(),
            "a plan has a time"
        );
    }

    #[test]
    fn deleting_a_user_or_a_series_deletes_only_their_plans() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        let berserk = insert_series(&conn, "berserk");
        let monster = insert_series(&conn, "monster");
        for user_id in [alice, bob] {
            for series_id in [berserk, monster] {
                add_plan(&conn, user_id, series_id).unwrap();
            }
        }
        let left = || -> Vec<(i64, i64)> {
            conn.prepare("SELECT user_id, series_id FROM plan_to_read ORDER BY user_id, series_id")
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };

        conn.execute("DELETE FROM users WHERE id = ?1", [alice])
            .unwrap();
        assert_eq!(left(), [(bob, berserk), (bob, monster)]);

        conn.execute("DELETE FROM series WHERE id = ?1", [berserk])
            .unwrap();
        assert_eq!(left(), [(bob, monster)]);
    }

    fn add_score(
        conn: &Connection,
        user_id: i64,
        series_id: i64,
        score: i64,
    ) -> rusqlite::Result<usize> {
        conn.execute(
            "INSERT INTO series_scores (user_id, series_id, score) VALUES (?1, ?2, ?3)",
            params![user_id, series_id, score],
        )
    }

    #[test]
    fn a_score_is_one_per_user_and_series_from_1_to_10_and_only_for_ones_that_exist() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let berserk = insert_series(&conn, "berserk");
        let monster = insert_series(&conn, "monster");

        assert!(add_score(&conn, alice, berserk, 1).is_ok());
        assert!(add_score(&conn, alice, monster, 10).is_ok());
        assert!(
            add_score(&conn, alice, berserk, 5).is_err(),
            "one score per user and series"
        );
        let pluto = insert_series(&conn, "pluto");
        for outside in [0, 11, -1] {
            assert!(
                add_score(&conn, alice, pluto, outside).is_err(),
                "{outside} is outside 1 to 10"
            );
        }
        assert!(
            add_score(&conn, alice, pluto + 1, 5).is_err(),
            "only a series that exists"
        );
        assert!(
            add_score(&conn, alice + 1, pluto, 5).is_err(),
            "only a user that exists"
        );
        assert!(
            conn.execute(
                "INSERT INTO series_scores (user_id, series_id) VALUES (?1, ?2)",
                params![alice, pluto],
            )
            .is_err(),
            "a score has a value"
        );
    }

    #[test]
    fn deleting_a_user_or_a_series_deletes_only_their_scores() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        let berserk = insert_series(&conn, "berserk");
        let monster = insert_series(&conn, "monster");
        for user_id in [alice, bob] {
            for series_id in [berserk, monster] {
                add_score(&conn, user_id, series_id, 7).unwrap();
            }
        }
        let left = || -> Vec<(i64, i64)> {
            conn.prepare("SELECT user_id, series_id FROM series_scores ORDER BY user_id, series_id")
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };

        conn.execute("DELETE FROM users WHERE id = ?1", [alice])
            .unwrap();
        assert_eq!(left(), [(bob, berserk), (bob, monster)]);

        conn.execute("DELETE FROM series WHERE id = ?1", [berserk])
            .unwrap();
        assert_eq!(left(), [(bob, monster)]);
    }

    fn add_library(conn: &Connection, name: &str) -> i64 {
        conn.execute(
            "INSERT INTO library (library_name, library_type) VALUES (?1, 'manga')",
            [name],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn add_library_mode(
        conn: &Connection,
        user_id: i64,
        library_id: i64,
        mode: &str,
    ) -> rusqlite::Result<usize> {
        conn.execute(
            "INSERT INTO library_reading_modes (user_id, library_id, mode) VALUES (?1, ?2, ?3)",
            params![user_id, library_id, mode],
        )
    }

    #[test]
    fn a_library_reading_mode_is_rtl_ltr_or_continuous_and_one_per_user_and_library() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let manga = add_library(&conn, "Manga");

        for refused in ["sideways", "RTL", ""] {
            assert!(
                add_library_mode(&conn, alice, manga, refused).is_err(),
                "{refused:?} must be refused"
            );
        }
        assert!(add_library_mode(&conn, alice, manga, "rtl").is_ok());
        assert!(
            add_library_mode(&conn, alice, manga, "ltr").is_err(),
            "one mode per user and library"
        );
        assert!(
            add_library_mode(&conn, alice, manga + 1, "rtl").is_err(),
            "only a library that exists"
        );
        assert!(
            add_library_mode(&conn, alice + 1, manga, "rtl").is_err(),
            "only a user that exists"
        );
    }

    #[test]
    fn deleting_a_user_or_a_library_deletes_only_their_library_reading_modes() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        let manga = add_library(&conn, "Manga");
        let comics = add_library(&conn, "Comics");
        for user_id in [alice, bob] {
            for library_id in [manga, comics] {
                add_library_mode(&conn, user_id, library_id, "rtl").unwrap();
            }
        }
        let left = || -> Vec<(i64, i64)> {
            conn.prepare(
                "SELECT user_id, library_id FROM library_reading_modes \
                 ORDER BY user_id, library_id",
            )
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
        };

        conn.execute("DELETE FROM users WHERE id = ?1", [alice])
            .unwrap();
        assert_eq!(left(), [(bob, manga), (bob, comics)]);

        conn.execute("DELETE FROM library WHERE id = ?1", [manga])
            .unwrap();
        assert_eq!(left(), [(bob, comics)]);
    }

    fn add_book(conn: &Connection, file_path: &str) -> i64 {
        conn.execute(
            "INSERT INTO books (title, author, format, language, tags, file_path) \
             VALUES ('Scan', 'Unknown Author', 'pdf', 'Unknown', '', ?1)",
            [file_path],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn add_chapter(conn: &Connection, book_id: i64, page: i64) -> rusqlite::Result<usize> {
        conn.execute(
            "INSERT INTO book_chapters (book_id, name, page) VALUES (?1, 'Chapter', ?2)",
            params![book_id, page],
        )
    }

    #[test]
    fn a_chapter_starts_on_a_page_from_0_of_a_book_that_exists() {
        let conn = memory_connection();
        let book = add_book(&conn, "/books/scan.pdf");

        assert!(add_chapter(&conn, book, -1).is_err(), "no page before 0");
        assert!(add_chapter(&conn, book, 0).is_ok());
        assert!(
            add_chapter(&conn, book, 0).is_ok(),
            "two chapters may start on one page"
        );
        assert!(
            add_chapter(&conn, book + 1, 3).is_err(),
            "only a book that exists"
        );
    }

    fn add_checkpoint(
        conn: &Connection,
        book_id: i64,
        position: i64,
        total: Option<i64>,
        parent_id: Option<i64>,
    ) -> rusqlite::Result<i64> {
        conn.execute(
            "INSERT INTO checkpoints (book_id, position, total, name, parent_id) \
             VALUES (?1, ?2, ?3, 'Arc', ?4)",
            params![book_id, position, total, parent_id],
        )?;
        Ok(conn.last_insert_rowid())
    }

    #[test]
    fn a_checkpoint_lies_inside_a_book_that_exists_and_a_flowing_epubs_inside_its_block_count() {
        let conn = memory_connection();
        let book = add_book(&conn, "/books/scan.pdf");

        assert!(add_checkpoint(&conn, book, -1, None, None).is_err());
        assert!(add_checkpoint(&conn, book, 0, None, None).is_ok());
        assert!(add_checkpoint(&conn, book, 499, Some(500), None).is_ok());
        assert!(add_checkpoint(&conn, book, 500, Some(500), None).is_err());
        assert!(add_checkpoint(&conn, book + 1, 0, None, None).is_err());
        assert!(
            add_checkpoint(&conn, book, 0, None, Some(999)).is_err(),
            "only a parent that exists"
        );
    }

    #[test]
    fn deleting_a_book_deletes_its_checkpoints_and_turns_their_sub_arcs_elsewhere_into_arcs() {
        let conn = memory_connection();
        let first = add_book(&conn, "/books/first.pdf");
        let second = add_book(&conn, "/books/second.pdf");
        let arc = add_checkpoint(&conn, first, 3, None, None).unwrap();
        add_checkpoint(&conn, first, 5, None, Some(arc)).unwrap();
        let elsewhere = add_checkpoint(&conn, second, 1, None, Some(arc)).unwrap();

        conn.execute("DELETE FROM books WHERE id = ?1", [first])
            .unwrap();

        let left: Vec<(i64, i64, Option<i64>)> = conn
            .prepare("SELECT id, book_id, parent_id FROM checkpoints")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(left, [(elsewhere, second, None)]);
    }

    #[test]
    fn deleting_a_book_deletes_only_its_chapters() {
        let conn = memory_connection();
        let first = add_book(&conn, "/books/first.pdf");
        let second = add_book(&conn, "/books/second.pdf");
        for book_id in [first, second] {
            add_chapter(&conn, book_id, 2).unwrap();
        }
        let left = || -> Vec<i64> {
            conn.prepare("SELECT book_id FROM book_chapters ORDER BY book_id")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };

        conn.execute("DELETE FROM books WHERE id = ?1", [first])
            .unwrap();

        assert_eq!(left(), [second]);
    }

    #[test]
    fn a_new_user_is_a_member_and_only_admin_or_member_is_stored() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let role = || -> String {
            conn.query_row("SELECT role FROM users WHERE id = ?1", [alice], |row| {
                row.get(0)
            })
            .unwrap()
        };
        assert_eq!(role(), "member");

        let set = |role: &str| {
            conn.execute(
                "UPDATE users SET role = ?1 WHERE id = ?2",
                params![role, alice],
            )
        };
        assert!(set("admin").is_ok());
        assert_eq!(role(), "admin");
        for refused in ["owner", "Admin", ""] {
            assert!(set(refused).is_err(), "{refused:?} must be refused");
        }
        assert_eq!(role(), "admin", "a refused update changes nothing");
    }

    /// Tests use codes from `qaa`–`qtz`, which ISO 639-2 reserves for local use, so they never
    /// clash with a real language.
    fn add_language(
        conn: &Connection,
        code: &str,
        is_default: bool,
        enabled: bool,
    ) -> rusqlite::Result<usize> {
        conn.execute(
            "INSERT INTO locales (code, display_name, is_default, enabled, sort_order) \
             VALUES (?1, ?1, ?2, ?3, 1)",
            params![code, is_default, enabled],
        )
    }

    fn add_key(
        conn: &Connection,
        audience: &str,
        namespace: &str,
        name: &str,
    ) -> rusqlite::Result<i64> {
        conn.execute(
            "INSERT INTO translation_keys (audience, namespace, name) VALUES (?1, ?2, ?3)",
            params![audience, namespace, name],
        )?;
        Ok(conn.last_insert_rowid())
    }

    fn add_text(conn: &Connection, code: &str, key_id: i64) -> rusqlite::Result<usize> {
        conn.execute(
            "INSERT INTO translations (locale_code, key_id, value) VALUES (?1, ?2, 'text')",
            params![code, key_id],
        )
    }

    fn default_language(conn: &Connection) -> Option<String> {
        conn.query_row("SELECT code FROM locales WHERE is_default", [], |row| {
            row.get(0)
        })
        .optional()
        .unwrap()
    }

    #[test]
    fn at_most_one_language_is_the_default() {
        let conn = migrated_connection();
        add_language(&conn, "qaa", true, true).unwrap();
        add_language(&conn, "qab", false, true).unwrap();

        assert!(
            add_language(&conn, "qac", true, true).is_err(),
            "a second default is refused"
        );
        let second = conn.execute(
            "UPDATE locales SET is_default = TRUE WHERE code = 'qab'",
            [],
        );
        assert!(
            second.is_err(),
            "making a second language the default is refused"
        );
        assert_eq!(default_language(&conn).as_deref(), Some("qaa"));
    }

    #[test]
    fn the_default_moves_once_the_old_one_is_cleared() {
        let conn = migrated_connection();
        add_language(&conn, "qaa", true, true).unwrap();
        add_language(&conn, "qab", false, true).unwrap();

        conn.execute(
            "UPDATE locales SET is_default = FALSE WHERE code = 'qaa'",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE locales SET is_default = TRUE WHERE code = 'qab'",
            [],
        )
        .unwrap();

        assert_eq!(default_language(&conn).as_deref(), Some("qab"));
    }

    #[test]
    fn the_default_language_is_enabled() {
        let conn = migrated_connection();
        assert!(
            add_language(&conn, "qaa", true, false).is_err(),
            "a disabled default is refused"
        );

        add_language(&conn, "qaa", true, true).unwrap();
        let disabled = conn.execute("UPDATE locales SET enabled = FALSE WHERE code = 'qaa'", []);
        assert!(disabled.is_err(), "disabling the default is refused");
    }

    #[test]
    fn a_key_is_frontend_or_backend_and_its_name_is_unique_in_its_namespace() {
        let conn = migrated_connection();
        assert!(add_key(&conn, "admin", "test", "title").is_err());

        add_key(&conn, "frontend", "test", "title").unwrap();
        assert!(add_key(&conn, "frontend", "test", "title").is_err());
        assert!(
            add_key(&conn, "backend", "test", "title").is_err(),
            "the other side doesn't make it another key"
        );
        assert!(
            add_key(&conn, "frontend", "other", "title").is_ok(),
            "the same name in another namespace is another key"
        );
    }

    #[test]
    fn a_text_belongs_to_an_existing_language_and_key_and_exists_once() {
        let conn = migrated_connection();
        add_language(&conn, "qaa", false, true).unwrap();
        let key = add_key(&conn, "frontend", "test", "title").unwrap();

        assert!(add_text(&conn, "qzz", key).is_err(), "an unknown language");
        assert!(add_text(&conn, "qaa", key + 1).is_err(), "an unknown key");
        add_text(&conn, "qaa", key).unwrap();
        assert!(
            add_text(&conn, "qaa", key).is_err(),
            "one text per language and key"
        );
    }

    #[test]
    fn deleting_a_key_or_a_language_deletes_only_its_texts() {
        let conn = migrated_connection();
        let languages = ["qaa", "qab"];
        for code in languages {
            add_language(&conn, code, false, true).unwrap();
        }
        let title = add_key(&conn, "frontend", "test", "title").unwrap();
        let body = add_key(&conn, "frontend", "test", "body").unwrap();
        for code in languages {
            for key in [title, body] {
                add_text(&conn, code, key).unwrap();
            }
        }

        conn.execute("DELETE FROM translation_keys WHERE id = ?1", [title])
            .unwrap();
        conn.execute("DELETE FROM locales WHERE code = 'qab'", [])
            .unwrap();

        let left: Vec<(String, i64)> = conn
            .prepare("SELECT locale_code, key_id FROM translations")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(left, [("qaa".to_string(), body)]);
    }

    #[test]
    fn a_setting_names_an_existing_language_and_loses_it_with_the_language() {
        let conn = migrated_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        add_language(&conn, "qaa", false, true).unwrap();
        add_language(&conn, "qab", false, true).unwrap();
        let set = |user_id: i64, code: &str| {
            conn.execute(
                "INSERT INTO user_settings (user_id, locale) VALUES (?1, ?2)",
                params![user_id, code],
            )
        };

        assert!(set(alice, "qzz").is_err(), "a language that doesn't exist");
        set(alice, "qaa").unwrap();
        set(bob, "qab").unwrap();

        conn.execute("DELETE FROM locales WHERE code = 'qaa'", [])
            .unwrap();

        let settings: Vec<(i64, Option<String>)> = conn
            .prepare("SELECT user_id, locale FROM user_settings ORDER BY user_id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            settings,
            [(alice, None), (bob, Some("qab".to_string()))],
            "alice keeps her row, now on the default; bob keeps his language"
        );
    }

    #[test]
    fn running_the_migrations_again_changes_nothing() {
        let mut conn = memory_connection();
        run(&mut conn).unwrap();

        let applied: i64 = conn
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(applied, MIGRATIONS.len() as i64);
    }

    /// A book with every column filled, as a scan of a CBZ with a ComicInfo.xml stores one.
    fn insert_full_book(
        conn: &Connection,
        file_path: &str,
        series: Option<i64>,
    ) -> rusqlite::Result<i64> {
        conn.execute(
            "INSERT INTO books (title, author, format, language, cover_image, description, tags, \
             file_path, page_count, volume_number, chapter_number, page_number, file_hash, \
             last_modified, file_size, series, reading_direction) \
             VALUES ('Berserk', 'Kentaro Miura', 'cbz', 'ja', 'abc.jpg', 'Dark fantasy', \
             'manga,dark', ?1, 224, 1, 3, NULL, 'abc', 1700000000, 52428800, ?2, 'rtl')",
            params![file_path, series],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Every row of `books` in id order, each column as stored.
    fn book_rows(conn: &Connection) -> Vec<Vec<rusqlite::types::Value>> {
        let mut stmt = conn.prepare("SELECT * FROM books ORDER BY id").unwrap();
        let columns = stmt.column_count();
        stmt.query_map([], |row| (0..columns).map(|i| row.get(i)).collect())
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn a_database_of_the_second_schema_keeps_every_book_and_id_as_series_becomes_a_foreign_key() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        // As a server of the second schema left it.
        conn.execute_batch(MIGRATIONS[0].sql).unwrap();
        conn.execute_batch(MIGRATIONS[1].sql).unwrap();
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, \
             applied_at INTEGER NOT NULL); \
             INSERT INTO schema_migrations (version, applied_at) VALUES (1, 0), (2, 0);",
        )
        .unwrap();
        let berserk = insert_series(&conn, "berserk");
        insert_full_book(&conn, "/books/Berserk v01.cbz", Some(berserk)).unwrap();
        // Without a declared key, nothing stopped a book from naming a series that doesn't exist.
        let dangling =
            insert_full_book(&conn, "/books/Berserk v02.cbz", Some(berserk + 41)).unwrap();
        insert_full_book(&conn, "/books/Loose.cbz", None).unwrap();
        let top = insert_full_book(&conn, "/books/Berserk v03.cbz", Some(berserk)).unwrap();
        conn.execute("DELETE FROM books WHERE id = ?1", [top])
            .unwrap();
        let before = book_rows(&conn);

        run(&mut conn).unwrap();

        let series_column = conn
            .prepare("SELECT * FROM books")
            .unwrap()
            .column_index("series")
            .unwrap();
        let dangling_row = before
            .iter()
            .position(|row| row[0] == rusqlite::types::Value::Integer(dangling))
            .unwrap();
        let mut expected = before;
        expected[dangling_row][series_column] = rusqlite::types::Value::Null;
        // Later migrations append columns; the ones this schema had come first.
        let columns = expected[0].len();
        let kept: Vec<_> = book_rows(&conn)
            .into_iter()
            .map(|row| row[..columns].to_vec())
            .collect();
        assert_eq!(kept, expected, "every book, id and column kept");

        let next = insert_full_book(&conn, "/books/Berserk v04.cbz", Some(berserk)).unwrap();
        assert_eq!(next, top + 1, "the deleted top id is not handed out again");

        assert!(
            insert_full_book(&conn, "/books/Ghost.cbz", Some(berserk + 41)).is_err(),
            "a book names an existing series or none"
        );
        assert!(
            insert_full_book(&conn, "/books/Berserk v01.cbz", Some(berserk)).is_err(),
            "file paths stay unique"
        );
        let unknown_direction = conn.execute(
            "INSERT INTO books (title, author, format, language, tags, file_path, \
             reading_direction) VALUES ('t', 'a', 'cbz', 'ja', '', '/books/up.cbz', 'up')",
            [],
        );
        assert!(unknown_direction.is_err(), "the direction's CHECK stays");

        let index: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' \
                 AND tbl_name = 'books' AND name = 'books_by_series'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(index, 1);
        let mut check = conn.prepare("PRAGMA foreign_key_check").unwrap();
        assert!(check.query([]).unwrap().next().unwrap().is_none());
        let foreign_keys: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .unwrap();
        assert_eq!(foreign_keys, 1, "the migration leaves foreign keys on");
    }

    #[test]
    fn a_database_of_the_third_schema_keeps_cover_file_names_and_loses_the_shared_broken_one() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        // As a server of the third schema left it.
        for migration in &MIGRATIONS[..3] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, \
             applied_at INTEGER NOT NULL); \
             INSERT INTO schema_migrations (version, applied_at) VALUES (1, 0), (2, 0), (3, 0);",
        )
        .unwrap();
        let book = |path: &str, cover: Option<&str>| {
            conn.execute(
                "INSERT INTO books (title, author, format, language, tags, file_path, \
                 cover_image) VALUES ('t', 'a', 'cbz', 'ja', '', ?1, ?2)",
                params![path, cover],
            )
            .unwrap();
        };
        book("/books/a.cbz", Some("./cover_images/abc.jpg"));
        book("/books/b.cbz", Some("./cover_images.jpg"));
        book("/books/c.cbz", Some("./cover_images.png"));
        book("/books/d.cbz", None);
        book("/books/e.cbz", Some("def.png"));
        conn.execute(
            "INSERT INTO series (name, cover_image) VALUES ('s', './cover_images/s.webp')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO library (library_name, library_type, cover_image) \
             VALUES ('l', 'books', './cover_images/l.gif')",
            [],
        )
        .unwrap();

        run(&mut conn).unwrap();

        let covers = |sql: &str| -> Vec<Option<String>> {
            conn.prepare(sql)
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        assert_eq!(
            covers("SELECT cover_image FROM books ORDER BY file_path"),
            [
                Some("abc.jpg".to_string()),
                None,
                None,
                None,
                Some("def.png".to_string())
            ]
        );
        assert_eq!(
            covers("SELECT cover_image FROM series"),
            [Some("s.webp".to_string())]
        );
        assert_eq!(
            covers("SELECT cover_image FROM library"),
            [Some("l.gif".to_string())]
        );
    }

    #[test]
    fn a_database_of_the_fourth_schema_gets_match_keys_and_its_scanned_series_their_capitals_back()
    {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        // As a server of the fourth schema left it.
        for migration in &MIGRATIONS[..4] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, \
             applied_at INTEGER NOT NULL); \
             INSERT INTO schema_migrations (version, applied_at) \
             VALUES (1, 0), (2, 0), (3, 0), (4, 0);",
        )
        .unwrap();
        let book = |title: &str, series: i64| {
            conn.execute(
                "INSERT INTO books (title, author, format, language, tags, file_path, series) \
                 VALUES (?1, 'a', 'cbz', 'ja', '', ?2, ?3)",
                params![title, format!("/books/{title} {series}.cbz"), series],
            )
            .unwrap();
        };
        // As the scanner named them: its first book's title, lowercased in Rust.
        let berserk = insert_series(&conn, "berserk");
        book("Berserk", berserk);
        book("BERSERK", berserk);
        let cafe = insert_series(&conn, "café");
        book("Café", cafe);
        let anger = insert_series(&conn, "ärger");
        book("Ärger", anger);
        // As an admin renamed one through the API, and one without books.
        let pluto = insert_series(&conn, "Pluto");
        book("Pluto", pluto);
        insert_series(&conn, "empty");

        run(&mut conn).unwrap();

        let rows: Vec<(String, String)> = conn
            .prepare("SELECT name, match_key FROM series ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let expected = [
            // The first book's capitals.
            ("Berserk", "berserk"),
            // lower() folds the C; the é was lowercase already.
            ("Café", "café"),
            // lower() can't fold Ä, so no title lowers to the name, which stays.
            ("ärger", "ärger"),
            // An admin's capitals stay, and the key is lowercase.
            ("Pluto", "pluto"),
            ("empty", "empty"),
        ]
        .map(|(name, key)| (name.to_string(), key.to_string()));
        assert_eq!(rows, expected);

        let index: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' \
                 AND tbl_name = 'series' AND name = 'series_by_match_key'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(index, 1);
    }

    #[test]
    fn only_a_series_without_books_can_be_deleted_and_its_reading_modes_go_with_it() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let berserk = insert_series(&conn, "berserk");
        let monster = insert_series(&conn, "monster");
        insert_full_book(&conn, "/books/Berserk v01.cbz", Some(berserk)).unwrap();
        for series_id in [berserk, monster] {
            add_reading_mode(&conn, alice, series_id, "rtl").unwrap();
        }

        let refused = conn.execute("DELETE FROM series WHERE id = ?1", [berserk]);
        assert!(refused.is_err(), "a series with books stays");
        conn.execute("DELETE FROM series WHERE id = ?1", [monster])
            .unwrap();

        let left: Vec<i64> = conn
            .prepare("SELECT series_id FROM reading_modes")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(left, [berserk]);
    }

    #[test]
    fn a_database_of_the_fifth_schema_keeps_every_book_outside_any_directory() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        // As a server of the fifth schema left it.
        for migration in &MIGRATIONS[..5] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, \
             applied_at INTEGER NOT NULL); \
             INSERT INTO schema_migrations (version, applied_at) \
             VALUES (1, 0), (2, 0), (3, 0), (4, 0), (5, 0);",
        )
        .unwrap();
        let berserk = insert_series(&conn, "berserk");
        insert_full_book(&conn, "/books/Berserk v01.cbz", Some(berserk)).unwrap();
        insert_full_book(&conn, "../Downloads/Loose.cbz", None).unwrap();
        let before = book_rows(&conn);

        run(&mut conn).unwrap();

        let after = book_rows(&conn);
        assert_eq!(after.len(), before.len());
        for (old, new) in before.iter().zip(&after) {
            assert_eq!(new[..old.len()], old[..], "every column kept");
            // Later migrations append columns of their own after it.
            assert_eq!(
                new[old.len()],
                rusqlite::types::Value::Null,
                "and in no directory"
            );
        }
        let index: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' \
                 AND tbl_name = 'books' AND name = 'books_by_directory'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(index, 1);
        let mut check = conn.prepare("PRAGMA foreign_key_check").unwrap();
        assert!(check.query([]).unwrap().next().unwrap().is_none());
    }

    fn insert_directory(
        conn: &Connection,
        path: &str,
        library_id: Option<i64>,
    ) -> rusqlite::Result<i64> {
        conn.execute(
            "INSERT INTO directories (path, library_id) VALUES (?1, ?2)",
            params![path, library_id],
        )?;
        Ok(conn.last_insert_rowid())
    }

    #[test]
    fn a_database_of_the_sixth_schema_keeps_its_books_with_no_fingerprint_yet() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        // As a server of the sixth schema left it.
        for migration in &MIGRATIONS[..6] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, \
             applied_at INTEGER NOT NULL); \
             INSERT INTO schema_migrations (version, applied_at) \
             VALUES (1, 0), (2, 0), (3, 0), (4, 0), (5, 0), (6, 0);",
        )
        .unwrap();
        let berserk = insert_series(&conn, "berserk");
        insert_full_book(&conn, "/books/Berserk v01.cbz", Some(berserk)).unwrap();
        let before = book_rows(&conn);

        run(&mut conn).unwrap();

        let after = book_rows(&conn);
        assert_eq!(after.len(), 1);
        assert_eq!(
            after[0][..before[0].len()],
            before[0][..],
            "every column kept"
        );
        assert_eq!(
            after[0][before[0].len()],
            rusqlite::types::Value::Null,
            "no fingerprint until its file is read again"
        );
        let index: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' \
                 AND tbl_name = 'books' AND name = 'books_by_hash'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(index, 1);
    }

    /// A database as a server of the seventh schema left it.
    fn seventh_schema() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        for migration in &MIGRATIONS[..7] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, \
             applied_at INTEGER NOT NULL); \
             INSERT INTO schema_migrations (version, applied_at) \
             VALUES (1, 0), (2, 0), (3, 0), (4, 0), (5, 0), (6, 0), (7, 0);",
        )
        .unwrap();
        conn
    }

    fn series_names_and_keys(conn: &Connection) -> Vec<(String, String)> {
        conn.prepare("SELECT name, match_key FROM series ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn applied(conn: &Connection, version: i64) -> bool {
        conn.query_row(
            "SELECT COUNT(*) FROM schema_migrations WHERE version = ?1",
            [version],
            |row| row.get::<_, i64>(0),
        )
        .unwrap()
            == 1
    }

    #[test]
    fn a_database_of_the_seventh_schema_gets_its_match_keys_composed() {
        let mut conn = seventh_schema();
        let series = |name: &str, key: &str| {
            conn.execute(
                "INSERT INTO series (name, match_key) VALUES (?1, ?2)",
                params![name, key],
            )
            .unwrap();
        };
        // "Ä" as "A" and a combining diaeresis, as older macOS disks store it; then as one character.
        series("A\u{308}rger", "a\u{308}rger");
        series("\u{c4}rger", "\u{e4}rger");
        series("Berserk", "berserk");

        run(&mut conn).unwrap();

        let expected = [
            ("A\u{308}rger", "\u{e4}rger"),
            ("\u{c4}rger", "\u{e4}rger"),
            ("Berserk", "berserk"),
        ]
        .map(|(name, key)| (name.to_string(), key.to_string()));
        assert_eq!(
            series_names_and_keys(&conn),
            expected,
            "only the keys composed, the names as they were"
        );
        assert!(applied(&conn, 8));
    }

    #[test]
    fn a_migration_whose_step_fails_is_undone_whole_and_not_recorded() {
        let mut conn = seventh_schema();
        conn.execute_batch(
            "INSERT INTO series (name, match_key) VALUES \
             ('A\u{308}rger', 'a\u{308}rger'), ('O\u{308}l', 'o\u{308}l'); \
             CREATE TRIGGER refuse_the_second BEFORE UPDATE ON series WHEN NEW.id = 2 \
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();

        assert!(run(&mut conn).is_err());

        let expected = [("A\u{308}rger", "a\u{308}rger"), ("O\u{308}l", "o\u{308}l")]
            .map(|(name, key)| (name.to_string(), key.to_string()));
        assert_eq!(
            series_names_and_keys(&conn),
            expected,
            "the first key, composed before the second failed, is back as it was"
        );
        assert!(!applied(&conn, 8));
    }

    #[test]
    fn a_directory_is_added_once_and_names_an_existing_library_or_none() {
        let conn = memory_connection();
        insert_directory(&conn, "/books", None).unwrap();

        assert!(
            insert_directory(&conn, "/books", None).is_err(),
            "one row per path"
        );
        assert!(
            insert_directory(&conn, "/comics", Some(999)).is_err(),
            "only a library that exists"
        );
        let created_at: i64 = conn
            .query_row(
                "SELECT created_at FROM directories WHERE path = '/books'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(created_at > 1_700_000_000, "stamped when it was added");
    }

    #[test]
    fn removing_a_directory_removes_its_books_and_deleting_its_library_only_unlinks_it() {
        let conn = memory_connection();
        conn.execute(
            "INSERT INTO library (library_name, library_type) VALUES ('Manga', 'comics')",
            [],
        )
        .unwrap();
        let library = conn.last_insert_rowid();
        let manga = insert_directory(&conn, "/manga", Some(library)).unwrap();
        let comics = insert_directory(&conn, "/comics", None).unwrap();
        let place = |path: &str, directory: i64| {
            let book = insert_full_book(&conn, path, None).unwrap();
            conn.execute(
                "UPDATE books SET directory_id = ?1 WHERE id = ?2",
                [directory, book],
            )
            .unwrap();
        };
        place("/manga/Berserk v01.cbz", manga);
        place("/manga/Berserk v02.cbz", manga);
        place("/comics/Saga v01.cbz", comics);
        insert_full_book(&conn, "/old/Loose.cbz", None).unwrap();
        assert!(
            conn.execute(
                "UPDATE books SET directory_id = 999 WHERE directory_id IS NULL",
                []
            )
            .is_err(),
            "a book names an existing directory or none"
        );

        conn.execute("DELETE FROM library WHERE id = ?1", [library])
            .unwrap();
        let libraries: Vec<Option<i64>> = conn
            .prepare("SELECT library_id FROM directories ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(libraries, [None, None], "both directories stay");

        conn.execute("DELETE FROM directories WHERE id = ?1", [manga])
            .unwrap();
        let left: Vec<String> = conn
            .prepare("SELECT file_path FROM books ORDER BY file_path")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(left, ["/comics/Saga v01.cbz", "/old/Loose.cbz"]);
    }

    #[test]
    fn a_series_holds_an_extra_key_once_and_its_keys_go_with_it() {
        let conn = memory_connection();
        let berserk = insert_series(&conn, "berserk");
        let monster = insert_series(&conn, "monster");
        let add_key = |series_id: i64, key: &str| {
            conn.execute(
                "INSERT INTO series_match_keys (series_id, match_key) VALUES (?1, ?2)",
                params![series_id, key],
            )
        };

        add_key(berserk, "berserk deluxe").unwrap();
        // Two series may hold one key: each is found by it only in its own directory.
        add_key(monster, "berserk deluxe").unwrap();
        assert!(
            add_key(berserk, "berserk deluxe").is_err(),
            "one row per series and key"
        );
        assert!(
            add_key(monster + 1, "monster").is_err(),
            "only a series that exists"
        );

        conn.execute("DELETE FROM series WHERE id = ?1", [berserk])
            .unwrap();
        let left: Vec<(i64, String)> = conn
            .prepare("SELECT series_id, match_key FROM series_match_keys ORDER BY series_id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(left, [(monster, "berserk deluxe".to_string())]);
    }

    #[test]
    fn a_reading_progress_row_holds_a_whole_place_and_goes_with_its_user_or_book() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        let berserk = insert_series(&conn, "berserk");
        let first = insert_full_book(&conn, "/books/Berserk v01.cbz", Some(berserk)).unwrap();
        let second = insert_full_book(&conn, "/books/Berserk v02.cbz", Some(berserk)).unwrap();
        let add = |user_id: i64,
                   book_id: i64,
                   position: Option<i64>,
                   total: Option<i64>,
                   finished: i64| {
            conn.execute(
                "INSERT INTO reading_progress (user_id, book_id, position, total, finished) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![user_id, book_id, position, total, finished],
            )
        };

        for (position, total, finished, why) in [
            (Some(3), None, 0, "a position needs its total"),
            (None, Some(10), 0, "a total needs its position"),
            (Some(10), Some(10), 0, "the position lies before the total"),
            (Some(-1), Some(10), 0, "the position counts from 0"),
            (Some(3), Some(10), 2, "finished is 0 or 1"),
        ] {
            assert!(
                add(alice, first, position, total, finished).is_err(),
                "{why}"
            );
        }
        add(alice, first, Some(3), Some(10), 0).unwrap();
        add(alice, second, None, None, 1).unwrap();
        add(bob, first, Some(0), Some(1), 1).unwrap();
        assert!(
            add(alice, first, Some(4), Some(10), 0).is_err(),
            "one row per user and book"
        );
        assert!(
            add(alice, second + 1, None, None, 1).is_err(),
            "only a book that exists"
        );

        conn.execute("DELETE FROM users WHERE id = ?1", [bob])
            .unwrap();
        conn.execute("DELETE FROM books WHERE id = ?1", [second])
            .unwrap();
        let left: Vec<(i64, i64)> = conn
            .prepare("SELECT user_id, book_id FROM reading_progress ORDER BY user_id, book_id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(left, [(alice, first)]);
    }

    #[test]
    fn a_database_of_the_tenth_schema_keeps_its_libraries_and_series_none_of_them_sensitive() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        // As a server of the tenth schema left it.
        for migration in &MIGRATIONS[..10] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, \
             applied_at INTEGER NOT NULL); \
             INSERT INTO schema_migrations (version, applied_at) \
             VALUES (1, 0), (2, 0), (3, 0), (4, 0), (5, 0), (6, 0), (7, 0), (8, 0), (9, 0), \
             (10, 0); \
             INSERT INTO library (library_name, library_type) VALUES ('Manga', 'comics');",
        )
        .unwrap();
        let berserk = insert_series(&conn, "berserk");

        run(&mut conn).unwrap();

        assert!(applied(&conn, 11));
        let flags: (String, i64, String, i64) = conn
            .query_row(
                "SELECT library_name, library.is_sensitive, name, series.is_sensitive \
                 FROM library, series WHERE series.id = ?1",
                [berserk],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(flags, ("Manga".to_string(), 0, "berserk".to_string(), 0));
    }

    #[test]
    fn a_sensitive_flag_is_0_or_1() {
        let conn = memory_connection();
        let flag = |table: &str, value: i64| {
            let sql = match table {
                "library" => {
                    "INSERT INTO library (library_name, library_type, is_sensitive) \
                     VALUES ('Manga', 'comics', ?1)"
                }
                _ => "INSERT INTO series (name, match_key, is_sensitive) VALUES ('a', 'a', ?1)",
            };
            conn.execute(sql, [value])
        };

        for table in ["library", "series"] {
            flag(table, 0).unwrap();
            flag(table, 1).unwrap();
            assert!(flag(table, 2).is_err(), "{table} takes no 2");
        }
    }

    #[test]
    fn a_database_of_the_eleventh_schema_keeps_its_libraries_none_of_them_searching_adult_entries()
    {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        // As a server of the eleventh schema left it.
        for migration in &MIGRATIONS[..11] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, \
             applied_at INTEGER NOT NULL); \
             INSERT INTO schema_migrations (version, applied_at) \
             VALUES (1, 0), (2, 0), (3, 0), (4, 0), (5, 0), (6, 0), (7, 0), (8, 0), (9, 0), \
             (10, 0), (11, 0); \
             INSERT INTO library (library_name, library_type, is_sensitive) \
             VALUES ('Manga', 'manga', 1);",
        )
        .unwrap();

        run(&mut conn).unwrap();

        assert!(applied(&conn, 12));
        let library: (String, String, i64, i64) = conn
            .query_row(
                "SELECT library_name, library_type, is_sensitive, adult_metadata FROM library",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(library, ("Manga".to_string(), "manga".to_string(), 1, 0));
    }

    #[test]
    fn a_database_of_the_fourteenth_schema_keeps_its_libraries_each_with_its_types_default() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        // As a server of the fourteenth schema left it.
        for migration in &MIGRATIONS[..14] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, \
             applied_at INTEGER NOT NULL); \
             INSERT INTO schema_migrations (version, applied_at) \
             VALUES (1, 0), (2, 0), (3, 0), (4, 0), (5, 0), (6, 0), (7, 0), (8, 0), (9, 0), \
             (10, 0), (11, 0), (12, 0), (13, 0), (14, 0); \
             INSERT INTO library (library_name, library_type, adult_metadata) \
             VALUES ('Manga', 'manga', 1);",
        )
        .unwrap();

        run(&mut conn).unwrap();

        assert!(applied(&conn, 15));
        let library: (String, String, i64, Option<String>) = conn
            .query_row(
                "SELECT library_name, library_type, adult_metadata, metadata_provider FROM library",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            library,
            ("Manga".to_string(), "manga".to_string(), 1, None),
            "kept, with no provider chosen"
        );
    }

    #[test]
    fn a_database_of_the_twelfth_schema_keeps_its_matches_none_of_them_with_a_score() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        // As a server of the twelfth schema left it.
        for migration in &MIGRATIONS[..12] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, \
             applied_at INTEGER NOT NULL); \
             INSERT INTO schema_migrations (version, applied_at) \
             VALUES (1, 0), (2, 0), (3, 0), (4, 0), (5, 0), (6, 0), (7, 0), (8, 0), (9, 0), \
             (10, 0), (11, 0), (12, 0); \
             INSERT INTO series (name, match_key) VALUES ('Vinland Saga', 'vinland saga'); \
             INSERT INTO series_metadata_sources \
             (series_id, provider, external_id, matched_by, matched_at) \
             VALUES (1, 'anilist', '30642', 'admin', 1800000000);",
        )
        .unwrap();

        run(&mut conn).unwrap();

        assert!(applied(&conn, 13));
        let source: (String, Option<i64>) = conn
            .query_row(
                "SELECT external_id, score FROM series_metadata_sources",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(source, ("30642".to_string(), None));
    }

    #[test]
    fn the_books_still_without_an_author_whose_file_can_name_one_are_read_again_once() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        // As a server of the thirteenth schema left it.
        for migration in &MIGRATIONS[..13] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, \
             applied_at INTEGER NOT NULL); \
             INSERT INTO schema_migrations (version, applied_at) \
             VALUES (1, 0), (2, 0), (3, 0), (4, 0), (5, 0), (6, 0), (7, 0), (8, 0), (9, 0), \
             (10, 0), (11, 0), (12, 0), (13, 0);",
        )
        .unwrap();
        for (title, author, format) in [
            ("unknown epub", "Unknown Author", "epub"),
            ("unknown cbz", "Unknown Author", "cbz"),
            ("unknown folder", "Unknown Author", "image_comic"),
            ("unknown pdf", "Unknown Author", "pdf"),
            ("named epub", "Sylvia Plath", "epub"),
            ("merged cbz", "Kentarou Miura", "cbz"),
        ] {
            // Described, so migration 17, which runs too, leaves their fingerprints alone.
            conn.execute(
                "INSERT INTO books (title, author, format, language, tags, file_path, \
                 description, fingerprint) \
                 VALUES (?1, ?2, ?3, 'en', '', ?1, 'Described', 'size and time')",
                [title, author, format],
            )
            .unwrap();
        }

        run(&mut conn).unwrap();

        assert!(applied(&conn, 14));
        let fingerprints: Vec<(String, Option<String>)> = conn
            .prepare("SELECT title, fingerprint FROM books ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let kept = Some("size and time".to_string());
        assert_eq!(
            fingerprints,
            [
                ("unknown epub".to_string(), None),
                ("unknown cbz".to_string(), None),
                ("unknown folder".to_string(), None),
                ("unknown pdf".to_string(), kept.clone()),
                ("named epub".to_string(), kept.clone()),
                ("merged cbz".to_string(), kept),
            ]
        );
    }

    #[test]
    fn a_match_s_score_is_0_to_100_or_none() {
        let conn = memory_connection();
        let series = insert_series(&conn, "vinland saga");
        let score = |value: Option<i64>| {
            conn.execute(
                "INSERT OR REPLACE INTO series_metadata_sources \
                 (series_id, provider, external_id, matched_by, matched_at, score) \
                 VALUES (?1, 'anilist', '30642', 'admin', 1, ?2)",
                rusqlite::params![series, value],
            )
        };

        for accepted in [None, Some(0), Some(87), Some(100)] {
            score(accepted).unwrap();
        }
        for refused in [Some(-1), Some(101)] {
            assert!(score(refused).is_err(), "{refused:?}");
        }
    }

    #[test]
    fn a_library_searches_adult_entries_or_not_and_nothing_else() {
        let conn = memory_connection();
        let library = |value: i64| {
            conn.execute(
                "INSERT INTO library (library_name, library_type, adult_metadata) \
                 VALUES ('Manga', 'manga', ?1)",
                [value],
            )
        };

        library(0).unwrap();
        library(1).unwrap();
        assert!(library(2).is_err(), "takes no 2");
    }

    #[test]
    fn a_series_has_one_metadata_source_matched_automatically_or_by_an_admin_and_loses_it_with_the_series(
    ) {
        let conn = memory_connection();
        let berserk = insert_series(&conn, "berserk");
        let monster = insert_series(&conn, "monster");
        let add = |series_id: i64, matched_by: &str| {
            conn.execute(
                "INSERT INTO series_metadata_sources \
                 (series_id, provider, external_id, matched_by, matched_at) \
                 VALUES (?1, 'anilist', '30002', ?2, 0)",
                params![series_id, matched_by],
            )
        };

        assert!(
            add(berserk, "robot").is_err(),
            "matched auto or by an admin"
        );
        add(berserk, "auto").unwrap();
        add(monster, "admin").unwrap();
        assert!(add(berserk, "admin").is_err(), "one source per series");
        assert!(
            add(monster + 1, "admin").is_err(),
            "only a series that exists"
        );

        conn.execute("DELETE FROM series WHERE id = ?1", [berserk])
            .unwrap();
        let left: Vec<i64> = conn
            .prepare("SELECT series_id FROM series_metadata_sources")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(left, [monster]);
    }

    #[test]
    fn a_provider_keeps_one_answer_per_request() {
        let conn = memory_connection();
        let cache = |provider: &str, key: &str| {
            conn.execute(
                "INSERT INTO metadata_cache (provider, request_key, response, fetched_at) \
                 VALUES (?1, ?2, '[]', 0)",
                [provider, key],
            )
        };

        cache("anilist", "search:berserk").unwrap();
        cache("anilist", "media:30002").unwrap();
        cache("mangadex", "search:berserk").unwrap();
        assert!(cache("anilist", "search:berserk").is_err());
    }

    #[test]
    fn the_books_still_without_a_description_whose_file_can_state_one_are_read_again_once() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        // As a server of the sixteenth schema left it.
        for migration in &MIGRATIONS[..16] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, \
             applied_at INTEGER NOT NULL);",
        )
        .unwrap();
        for version in 1..=16 {
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
                [version],
            )
            .unwrap();
        }
        for (title, description, format) in [
            ("silent epub", None, "epub"),
            ("silent cbz", None, "cbz"),
            ("silent folder", None, "image_comic"),
            ("silent pdf", None, "pdf"),
            ("described epub", Some("Spice."), "epub"),
            ("described cbz", Some("From a provider"), "cbz"),
        ] {
            conn.execute(
                "INSERT INTO books (title, author, format, language, tags, file_path, \
                 description, fingerprint) \
                 VALUES (?1, 'Someone', ?2, 'en', '', ?1, ?3, 'size and time')",
                params![title, format, description],
            )
            .unwrap();
        }

        run(&mut conn).unwrap();

        assert!(applied(&conn, 17));
        let fingerprints: Vec<(String, Option<String>)> = conn
            .prepare("SELECT title, fingerprint FROM books ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let kept = Some("size and time".to_string());
        assert_eq!(
            fingerprints,
            [
                ("silent epub".to_string(), None),
                ("silent cbz".to_string(), None),
                ("silent folder".to_string(), None),
                ("silent pdf".to_string(), kept.clone()),
                ("described epub".to_string(), kept.clone()),
                ("described cbz".to_string(), kept),
            ]
        );
    }

    /// The ids of the rows of `table`, a full-text index, that match `expression`, best first.
    fn matching(conn: &Connection, table: &str, expression: &str) -> Vec<i64> {
        conn.prepare(&format!(
            "SELECT rowid FROM {table} WHERE {table} MATCH ?1 ORDER BY rank"
        ))
        .unwrap()
        .query_map([expression], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }

    #[test]
    fn a_database_of_the_twentieth_schema_gets_a_search_index_of_its_books_and_series() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        // As a server of the twentieth schema left it.
        for migration in &MIGRATIONS[..20] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, \
             applied_at INTEGER NOT NULL);",
        )
        .unwrap();
        for version in 1..=20 {
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
                [version],
            )
            .unwrap();
        }
        let berserk = insert_series(&conn, "berserk");
        let book = insert_full_book(&conn, "/books/Berserk v01.cbz", Some(berserk)).unwrap();
        conn.execute(
            "INSERT INTO books (title, author, format, language, tags, file_path) \
             VALUES ('Untitled', 'Unknown Author', 'pdf', 'en', '', '/books/Untitled.pdf')",
            [],
        )
        .unwrap();
        let before = book_rows(&conn);
        let found = |conn: &Connection, expression: &str| matching(conn, "books_fts", expression);

        run(&mut conn).unwrap();

        assert!(applied(&conn, 21));
        // Later migrations append columns; the ones this schema had come first.
        let kept: Vec<_> = book_rows(&conn)
            .into_iter()
            .map(|row| row[..before[0].len()].to_vec())
            .collect();
        assert_eq!(kept, before, "no book changed");
        assert_eq!(found(&conn, "\"berserk\" \"miura\" \"dark\" \"3\""), [book]);
        assert!(found(&conn, "\"unknown\"").is_empty());
        assert_eq!(matching(&conn, "series_fts", "\"berserk\""), [berserk]);
        let added = insert_full_book(&conn, "/books/Berserk v02.cbz", Some(berserk)).unwrap();
        assert_eq!(
            found(&conn, "\"berserk\"").len(),
            2,
            "its triggers index book {added} too"
        );
    }

    #[test]
    fn a_database_of_the_nineteenth_schema_keeps_its_books_and_series_nothing_set_by_hand() {
        use rusqlite::types::Value;
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        // As a server of the nineteenth schema left it.
        for migration in &MIGRATIONS[..19] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, \
             applied_at INTEGER NOT NULL);",
        )
        .unwrap();
        for version in 1..=19 {
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
                [version],
            )
            .unwrap();
        }
        let berserk = insert_series(&conn, "berserk");
        insert_full_book(&conn, "/books/Berserk v01.cbz", Some(berserk)).unwrap();
        let before = book_rows(&conn);
        let series_columns = |conn: &Connection| -> Vec<String> {
            conn.prepare("SELECT name FROM pragma_table_info('series')")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let series_before = series_columns(&conn).len();

        run(&mut conn).unwrap();

        assert!(applied(&conn, 20));
        let after = book_rows(&conn);
        assert_eq!(
            after[0][..before[0].len()],
            before[0][..],
            "every column kept"
        );
        // Later migrations append columns of their own after it.
        assert_eq!(after[0][before[0].len()], Value::Text(String::new()));
        assert_eq!(series_columns(&conn).len(), series_before + 1);
        let marks: String = conn
            .query_row("SELECT hand_edited FROM series", [], |row| row.get(0))
            .unwrap();
        assert_eq!(marks, "", "nothing set by hand yet");
    }

    #[test]
    fn a_database_of_the_eighteenth_schema_keeps_its_books_their_details_still_to_read() {
        use rusqlite::types::Value;
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        // As a server of the eighteenth schema left it.
        for migration in &MIGRATIONS[..18] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, \
             applied_at INTEGER NOT NULL);",
        )
        .unwrap();
        for version in 1..=18 {
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
                [version],
            )
            .unwrap();
        }
        let berserk = insert_series(&conn, "berserk");
        for path in ["/books/Berserk v01.cbz", "/books/Berserk v02.cbz"] {
            insert_full_book(&conn, path, Some(berserk)).unwrap();
        }
        let before = book_rows(&conn);

        run(&mut conn).unwrap();

        assert!(applied(&conn, 19));
        let after = book_rows(&conn);
        assert_eq!(after.len(), before.len());
        for (before, after) in before.iter().zip(&after) {
            assert_eq!(after[..before.len()], before[..], "every column kept");
            assert_eq!(
                after[before.len()..before.len() + 3],
                [Value::Null, Value::Null, Value::Integer(0)],
                "no display title or word count yet, and details still to read"
            );
        }
    }

    #[test]
    fn the_server_keeps_one_metadata_contact() {
        let conn = memory_connection();
        let contact = |id: i64, contact: Option<&str>| {
            conn.execute(
                "INSERT INTO metadata_contact (id, contact, set_at) VALUES (?1, ?2, 0)",
                params![id, contact],
            )
        };

        contact(1, Some("admin@example.org")).unwrap();
        assert!(contact(1, Some("other@example.org")).is_err(), "one row");
        assert!(contact(2, Some("other@example.org")).is_err(), "only row 1");
        conn.execute("DELETE FROM metadata_contact", []).unwrap();
        assert!(contact(1, None).is_err());
    }

    #[test]
    fn the_server_keeps_one_row_of_mail_settings_with_a_whole_login_and_none_unencrypted() {
        let conn = memory_connection();
        let settings = |id: i64, port: i64, tls: &str, login: (Option<&str>, Option<&str>)| {
            conn.execute(
                "INSERT INTO email_settings (id, host, port, tls, username, sealed_password, \
                 from_address, from_name, set_at) \
                 VALUES (?1, 'smtp.example.org', ?2, ?3, ?4, ?5, 'books@example.org', 'Books', 0)",
                params![id, port, tls, login.0, login.1],
            )
        };
        let login = (Some("books@example.org"), Some("c2VhbGVk"));

        for (port, tls, login) in [
            (587, "starttls", login),
            (465, "implicit", login),
            (1025, "none", (None, None)),
            (1, "starttls", (None, None)),
            (65535, "starttls", login),
        ] {
            assert!(settings(1, port, tls, login).is_ok(), "{port} {tls}");
            conn.execute("DELETE FROM email_settings", []).unwrap();
        }
        for (port, tls, login, why) in [
            (0, "starttls", login, "port 0"),
            (65536, "starttls", login, "a port over 65535"),
            (587, "ssl", login, "an unknown TLS mode"),
            (
                587,
                "starttls",
                (Some("books"), None),
                "a login without a password",
            ),
            (
                587,
                "starttls",
                (None, Some("c2VhbGVk")),
                "a password without a login",
            ),
            (1025, "none", login, "a login without encryption"),
        ] {
            assert!(settings(1, port, tls, login).is_err(), "{why}");
        }
        settings(1, 587, "starttls", login).unwrap();
        assert!(settings(1, 587, "starttls", login).is_err(), "one row");
        conn.execute("DELETE FROM email_settings", []).unwrap();
        assert!(settings(2, 587, "starttls", login).is_err(), "only row 1");
    }

    #[test]
    fn a_provider_keeps_one_sealed_key_set_at_a_time() {
        let conn = memory_connection();
        let key = |provider: Option<&str>, sealed: Option<&str>, set_at: Option<i64>| {
            conn.execute(
                "INSERT INTO metadata_provider_keys (provider, sealed_key, set_at) \
                 VALUES (?1, ?2, ?3)",
                params![provider, sealed, set_at],
            )
        };

        key(Some("metron"), Some("c2VhbGVk"), Some(1)).unwrap();
        key(Some("comicvine"), Some("c2VhbGVk"), Some(1)).unwrap();
        assert!(
            key(Some("metron"), Some("b3RoZXI="), Some(2)).is_err(),
            "one each"
        );
        assert!(key(None, Some("c2VhbGVk"), Some(1)).is_err());
        assert!(key(Some("anilist"), None, Some(1)).is_err());
        assert!(key(Some("anilist"), Some("c2VhbGVk"), None).is_err());
    }

    #[test]
    fn a_database_of_the_twenty_fifth_schema_keeps_every_text_none_of_them_by_an_admin() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        // As a server of the twenty-fifth schema left it.
        for migration in &MIGRATIONS[..25] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, \
             applied_at INTEGER NOT NULL);",
        )
        .unwrap();
        for version in 1..=25 {
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
                [version],
            )
            .unwrap();
        }
        insert_language(&conn, "en", 1);
        insert_language(&conn, "qaa", 2);
        insert_texts(
            &conn,
            "frontend",
            "test",
            "title",
            &[("en", "Title"), ("qaa", "Titel")],
        );
        insert_texts(&conn, "backend", "mail", "subject", &[("en", "Code")]);
        let texts = |conn: &Connection| -> Vec<(String, String)> {
            conn.prepare("SELECT locale_code, value FROM translations ORDER BY locale_code, value")
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let before = texts(&conn);

        run(&mut conn).unwrap();

        assert!(applied(&conn, 26));
        assert_eq!(texts(&conn), before);
        let by_admin: Vec<bool> = conn
            .prepare("SELECT by_admin FROM translations")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(by_admin, [false, false, false], "no text is an admin's yet");
    }

    #[test]
    fn a_database_of_the_twenty_eighth_schema_keeps_its_users_enabled_and_its_codes_mailed() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        // As a server of the twenty-eighth schema left it.
        for migration in &MIGRATIONS[..28] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, \
             applied_at INTEGER NOT NULL);",
        )
        .unwrap();
        for version in 1..=28 {
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
                [version],
            )
            .unwrap();
        }
        let alice = insert_user(&conn, "alice");
        conn.execute(
            "INSERT INTO email_codes (user_id, purpose, code_hash, expires_at, last_sent_at, \
             sent_in_window, window_started_at) VALUES (?1, 'reset_password', 'h', 0, 0, 1, 0)",
            [alice],
        )
        .unwrap();

        run(&mut conn).unwrap();

        assert!(applied(&conn, 29));
        let disabled_at: Option<i64> = conn
            .query_row(
                "SELECT disabled_at FROM users WHERE id = ?1",
                [alice],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(disabled_at, None, "every account still works");
        let mailed: bool = conn
            .query_row(
                "SELECT mailed FROM email_codes WHERE user_id = ?1",
                [alice],
                |row| row.get(0),
            )
            .unwrap();
        assert!(mailed, "every code before this one went out by mail");
    }

    #[test]
    fn a_code_is_mailed_or_not_and_nothing_else() {
        let conn = migrated_connection();
        let alice = insert_user(&conn, "alice");
        let code = |purpose: &str, mailed: i64| {
            conn.execute(
                "INSERT INTO email_codes (user_id, purpose, code_hash, expires_at, last_sent_at, \
                 sent_in_window, window_started_at, mailed) VALUES (?1, ?2, 'h', 0, 0, 1, 0, ?3)",
                params![alice, purpose, mailed],
            )
        };

        assert!(code("reset_password", 0).is_ok());
        assert!(code("verify_email", 1).is_ok());
        assert!(code("change_email_x", 2).is_err());
    }

    #[test]
    fn a_text_is_by_an_admin_or_not_and_nothing_else() {
        let conn = migrated_connection();
        insert_language(&conn, "qaa", 1);
        insert_texts(&conn, "frontend", "test", "title", &[]);
        let text = |code: &str, by_admin: i64| {
            conn.execute(
                "INSERT INTO translations (locale_code, key_id, value, by_admin) \
                 SELECT ?1, id, 'Text', ?2 FROM translation_keys",
                params![code, by_admin],
            )
        };

        text("qaa", 1).unwrap();
        conn.execute("DELETE FROM translations", []).unwrap();
        text("qaa", 0).unwrap();
        conn.execute("DELETE FROM translations", []).unwrap();
        assert!(text("qaa", 2).is_err());
    }

    /// A database file at `path` as an older server left it: migrated through the first `count`
    /// migrations, with one account in it.
    fn database_through(path: &Path, count: usize) {
        let mut conn = Connection::open(path).unwrap();
        configure(&conn).unwrap();
        apply(&mut conn, &MIGRATIONS[..count]).unwrap();
        insert_user(&conn, "alice");
    }

    /// A data folder that exists, and where its database goes.
    fn data_folder() -> (TempDir, PathBuf) {
        let folder = TempDir::new();
        fs::create_dir_all(folder.path()).unwrap();
        let path = folder.path().join("app_data.sqlite");
        (folder, path)
    }

    fn latest_in(path: &Path) -> Option<i64> {
        latest_applied(&Connection::open(path).unwrap()).unwrap()
    }

    fn backups_in(folder: &Path) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(folder) else {
            return Vec::new();
        };
        let mut found: Vec<PathBuf> = entries.map(|entry| entry.unwrap().path()).collect();
        found.sort();
        found
    }

    #[test]
    fn a_database_an_older_server_left_is_backed_up_before_it_migrates() {
        let (folder, path) = data_folder();
        database_through(&path, MIGRATIONS.len() - 1);
        let older = MIGRATIONS[MIGRATIONS.len() - 2].version;

        let logs = capture_logs(|| drop(Database::open(&path).unwrap()));

        let backups = backups_in(&folder.path().join("backups"));
        assert_eq!(backups.len(), 1, "{backups:?}");
        let name = backups[0].file_name().unwrap().to_str().unwrap();
        let prefix = format!("app_data-before-{KNOWN:04}-");
        let stamp = name
            .strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix(".sqlite"))
            .unwrap_or_else(|| panic!("{name}"));
        assert!(
            NaiveDateTime::parse_from_str(stamp, "%Y%m%d-%H%M%S").is_ok(),
            "{stamp}"
        );
        assert_eq!(latest_in(&backups[0]), Some(older));
        let users: i64 = Connection::open(&backups[0])
            .unwrap()
            .query_row("SELECT COUNT(*) FROM users", [], |row| row.get(0))
            .unwrap();
        assert_eq!(users, 1);
        assert_eq!(latest_in(&path), Some(KNOWN));
        assert!(
            logs.contains(&format!("before migration {KNOWN:04}")),
            "{logs}"
        );
    }

    #[test]
    fn a_fresh_or_up_to_date_database_takes_no_backup() {
        let (folder, path) = data_folder();

        drop(Database::open(&path).unwrap());
        drop(Database::open(&path).unwrap());

        assert!(!folder.path().join("backups").exists());
        assert_eq!(latest_in(&path), Some(KNOWN));
    }

    #[test]
    fn a_database_a_newer_server_migrated_is_refused_before_any_backup() {
        let (folder, path) = data_folder();
        database_through(&path, MIGRATIONS.len() - 1);
        Connection::open(&path)
            .unwrap()
            .execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
                [KNOWN + 1],
            )
            .unwrap();

        let opened = Database::open(&path);

        assert!(
            matches!(
                opened,
                Err(DatabaseError::SchemaTooNew { found, known })
                    if found == KNOWN + 1 && known == KNOWN
            ),
            "the newer schema was opened"
        );
        assert!(!folder.path().join("backups").exists());
        let recorded: i64 = Connection::open(&path)
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM schema_migrations WHERE version = ?1",
                [KNOWN],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(recorded, 0, "the missing migration ran anyway");
    }

    #[test]
    fn run_refuses_a_schema_newer_than_the_server_too() {
        let mut conn = memory_connection();
        conn.execute(
            "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
            [KNOWN + 1],
        )
        .unwrap();

        assert!(matches!(
            run(&mut conn),
            Err(DatabaseError::SchemaTooNew { .. })
        ));
    }

    #[test]
    fn a_failed_backup_stops_the_start_before_anything_migrates() {
        let (folder, path) = data_folder();
        database_through(&path, MIGRATIONS.len() - 1);
        fs::write(
            folder.path().join("backups"),
            "a file where the folder goes",
        )
        .unwrap();

        let opened = Database::open(&path);

        assert!(matches!(opened, Err(DatabaseError::BackupFailure)));
        assert_eq!(
            latest_in(&path),
            Some(MIGRATIONS[MIGRATIONS.len() - 2].version)
        );
    }

    #[test]
    fn the_first_pending_migration_is_the_first_one_not_recorded() {
        let conn = memory_connection();
        assert_eq!(first_pending(&conn).unwrap(), None);

        conn.execute(
            "DELETE FROM schema_migrations WHERE version IN (20, 24)",
            [],
        )
        .unwrap();
        assert_eq!(first_pending(&conn).unwrap(), Some(20));

        let fresh = Connection::open_in_memory().unwrap();
        assert_eq!(first_pending(&fresh).unwrap(), None);
    }

    #[test]
    fn a_backup_is_named_by_the_migration_it_precedes_and_its_time_without_colons() {
        let at = NaiveDate::from_ymd_opt(2026, 12, 9)
            .unwrap()
            .and_hms_opt(14, 30, 5)
            .unwrap();

        assert_eq!(
            backup_file_name(28, at),
            "app_data-before-0028-20261209-143005.sqlite"
        );
    }

    #[test]
    fn a_database_of_the_thirty_first_schema_keeps_scanning_its_directories() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        // As a server of the thirty-first schema left it.
        for migration in &MIGRATIONS[..31] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, \
             applied_at INTEGER NOT NULL);",
        )
        .unwrap();
        for version in 1..=31 {
            conn.execute(
                "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, 0)",
                [version],
            )
            .unwrap();
        }
        conn.execute("INSERT INTO directories (path) VALUES ('/books')", [])
            .unwrap();

        run(&mut conn).unwrap();

        assert!(applied(&conn, 32));
        let scanned: bool = conn
            .query_row(
                "SELECT scanned FROM directories WHERE path = '/books'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(scanned, "every folder added before was scanned");
    }

    #[test]
    fn a_directory_is_scanned_or_not_and_nothing_else() {
        let conn = migrated_connection();
        let add = |path: &str, scanned: i64| {
            conn.execute(
                "INSERT INTO directories (path, scanned) VALUES (?1, ?2)",
                params![path, scanned],
            )
        };

        assert!(add("/books", 1).is_ok());
        assert!(add("/movies", 0).is_ok());
        assert!(add("/other", 2).is_err());
    }

    #[test]
    fn a_book_of_the_thirty_second_schema_has_no_length_or_narrator() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        apply(&mut conn, &MIGRATIONS[..32]).unwrap();
        conn.execute(
            "INSERT INTO books (title, author, format, language, tags, file_path) \
             VALUES ('Dune', 'Frank Herbert', 'epub', 'en', '', '/books/Dune.epub')",
            [],
        )
        .unwrap();

        run(&mut conn).unwrap();

        assert!(applied(&conn, 33));
        let (duration_ms, narrator): (Option<i64>, Option<String>) = conn
            .query_row(
                "SELECT duration_ms, narrator FROM books WHERE title = 'Dune'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(duration_ms, None);
        assert_eq!(narrator, None);
    }

    #[test]
    fn a_book_lasts_no_less_than_nothing() {
        let conn = migrated_connection();
        let add = |path: &str, duration_ms: i64| {
            conn.execute(
                "INSERT INTO books (title, author, format, language, tags, file_path, duration_ms) \
                 VALUES ('Dune', 'Frank Herbert', 'audio', 'en', '', ?1, ?2)",
                params![path, duration_ms],
            )
        };

        assert!(add("/books/Dune.m4b", 0).is_ok());
        assert!(add("/books/Dune 2.m4b", 41_400_123).is_ok());
        assert!(add("/books/Dune 3.m4b", -1).is_err());
    }
}
