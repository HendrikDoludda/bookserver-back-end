use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use r2d2::{ManageConnection, Pool};
use r2d2_sqlite::SqliteConnectionManager;
use rusqlite::{Connection, Result, ToSql, TransactionBehavior};
use serde::Serialize;

use crate::data_models::models::{Comparison, QuerySeparator, WithId};
use crate::database_related_scripts::{
    db_delete::Delete, db_search::Search, db_update::Update, extract::Extract, insert::Insert,
    migrations, table::Keyed, translation_seed,
};
use crate::error_types::{AppErrors, DatabaseError};
use crate::modules::Modules;

/// Handle to the SQLite database: an r2d2 connection pool plus every query the
/// app runs. Most operations come in two flavours: a plain method that takes a
/// connection from the pool, and a `*_with_connection` variant that runs on a
/// caller-supplied connection so several operations can share one transaction
/// (see [`Database::setup_new_transaction`]).
pub struct Database {
    pool: r2d2::Pool<SqliteConnectionManager>,
    folder: PathBuf,
}

/// Settings every connection needs. SQLite applies them per connection, not per file,
/// so a connection that skips this runs without foreign keys.
pub fn configure(conn: &Connection) -> Result<()> {
    // `recursive_triggers`: a REPLACE fires the delete triggers of the row it replaces only while
    // it is on; off, the search index would keep the words of a book or series that is gone.
    conn.execute_batch(
        "
        PRAGMA foreign_keys = ON;
        PRAGMA recursive_triggers = ON;
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA busy_timeout = 5000;
        ",
    )
}

/// For `map_err` on a rusqlite call: logs the cause with what was being done, and answers
/// `error` in its place — the variant alone can't say why a query failed.
pub fn logged(
    action: &'static str,
    what: &'static str,
    error: DatabaseError,
) -> impl FnOnce(rusqlite::Error) -> DatabaseError {
    move |cause| {
        tracing::error!("{action} {what} failed: {cause}");
        error
    }
}

/// The conditions after `WHERE` for the generic `Search` and `Delete`: one `column <op> ?` per
/// condition, joined by `separator`. An empty list is refused rather than matching every row.
pub(crate) fn where_conditions<C: AsRef<str>>(
    conditions: &[(C, Comparison)],
    values: &[&dyn ToSql],
    separator: QuerySeparator,
) -> Result<String, DatabaseError> {
    if conditions.is_empty() || conditions.len() != values.len() {
        return Err(DatabaseError::InvalidParameters);
    }
    Ok(conditions
        .iter()
        .map(|(column, comparison)| format!("{} {} ?", column.as_ref(), comparison.as_str()))
        .collect::<Vec<String>>()
        .join(separator.as_str()))
}

/// Each column compared with `=`.
pub(crate) fn each_equal<C>(columns: &[C]) -> Vec<(&C, Comparison)> {
    columns
        .iter()
        .map(|column| (column, Comparison::Equal))
        .collect()
}

impl Database {
    /// Opens (or creates) `app_data.sqlite` in `folder`, which must exist.
    pub fn in_folder(folder: &Path, modules: &Modules) -> Result<Self, DatabaseError> {
        Self::open(&folder.join("app_data.sqlite"), modules)
    }

    /// Opens (or creates) the database at `path`, applies any pending migrations of the core and
    /// of `modules` — after backing the database up into `backups/` beside it, unless it is
    /// fresh — and syncs the shipped translations.
    pub fn open(path: &Path, modules: &Modules) -> Result<Self, DatabaseError> {
        let manager = SqliteConnectionManager::file(path).with_init(|conn| configure(conn));

        {
            let mut conn = manager.connect().map_err(logged(
                "opening",
                "the database",
                DatabaseError::FailedToConnectToDatabase,
            ))?;

            if let Some(first) = migrations::first_pending(&conn, modules)? {
                migrations::back_up(
                    &conn,
                    &path.with_file_name("backups"),
                    first,
                    SystemTime::now(),
                )?;
            }
            migrations::run(&mut conn, modules)?;
            translation_seed::run(&mut conn)?;
        }

        let pool = Pool::builder()
            .max_size(4)
            .build(manager)
            .map_err(|_| DatabaseError::ConnectionPoolFailure)?;

        let _conn = pool
            .get()
            .map_err(|_| DatabaseError::PoolConnectionRetrievalFailure)?;

        // A directory being added is compared with this folder by real location, so its symlinks
        // are resolved here, once the file exists.
        let mut folder = std::fs::canonicalize(path).map_err(|cause| {
            tracing::error!("locating the database's folder failed: {cause}");
            DatabaseError::DatabaseInitializationFailure
        })?;
        folder.pop();

        Ok(Self { pool, folder })
    }

    /// The folder the database's file lies in, with every symlink resolved.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn insert(&self, data: &impl Insert) -> Result<i64, DatabaseError> {
        let conn = self
            .pool
            .get()
            .map_err(|_| DatabaseError::PoolConnectionRetrievalFailure)?;
        Self::insert_with_connection(&conn, data)
    }

    pub fn insert_with_connection(
        conn: &Connection,
        data: &impl Insert,
    ) -> Result<i64, DatabaseError> {
        let id: i64 = data.insert(conn)?;
        Ok(id)
    }

    /// Returns the number of rows changed: 0 when no row has that key.
    pub fn update_value<U>(
        &self,
        column: U::Column,
        new_value: &dyn ToSql,
        id: i64,
    ) -> Result<usize, DatabaseError>
    where
        U: Update,
    {
        let conn = self
            .pool
            .get()
            .map_err(|_| DatabaseError::PoolConnectionRetrievalFailure)?;
        Self::update_value_with_connection::<U>(&conn, column, new_value, id)
    }

    pub fn update_value_with_connection<U>(
        conn: &Connection,
        column: U::Column,
        new_value: &dyn ToSql,
        id: i64,
    ) -> Result<usize, DatabaseError>
    where
        U: Update,
    {
        U::update(conn, column, new_value, id)
    }

    pub fn update_multiple_values<U>(
        &self,
        columns: &[U::Column],
        new_values: &[&dyn ToSql],
        id: i64,
    ) -> Result<usize, DatabaseError>
    where
        U: Update,
    {
        let conn = self
            .pool
            .get()
            .map_err(|_| DatabaseError::PoolConnectionRetrievalFailure)?;
        Self::update_multiple_values_with_connection::<U>(&conn, columns, new_values, id)
    }

    pub fn update_multiple_values_with_connection<U>(
        conn: &Connection,
        columns: &[U::Column],
        new_values: &[&dyn ToSql],
        id: i64,
    ) -> Result<usize, DatabaseError>
    where
        U: Update,
    {
        U::update_multiple(conn, columns, new_values, id)
    }

    /// Deletes the row of `T`'s table whose key column equals `id`; returns the number of rows
    /// deleted.
    pub fn remove_entry<T: Delete + Keyed>(&self, id: i64) -> Result<usize, DatabaseError> {
        let conn = self
            .pool
            .get()
            .map_err(|_| DatabaseError::PoolConnectionRetrievalFailure)?;
        Self::remove_entry_with_connection::<T>(&conn, id)
    }

    pub fn remove_entry_with_connection<T: Delete + Keyed>(
        conn: &Connection,
        id: i64,
    ) -> Result<usize, DatabaseError> {
        let query = format!("DELETE FROM {} WHERE {} = ?1", T::TABLE, T::KEY);
        conn.execute(&query, rusqlite::params![id]).map_err(logged(
            "deleting from",
            T::TABLE,
            DatabaseError::ConnectionExecutableFailure,
        ))
    }

    pub fn remove_entry_with_connection_based_on_columns<T>(
        conn: &Connection,
        columns: &[T::Column],
        values: &[&dyn ToSql],
        query_separator: QuerySeparator,
    ) -> Result<usize, DatabaseError>
    where
        T: Delete,
    {
        T::delete(conn, columns, values, query_separator)
    }

    /// Deletes the rows matching `conditions`, each column compared with its value by its
    /// `Comparison`; returns the number of rows deleted.
    pub fn remove_entries_where_with_connection<T>(
        conn: &Connection,
        conditions: &[(T::Column, Comparison)],
        values: &[&dyn ToSql],
        query_separator: QuerySeparator,
    ) -> Result<usize, DatabaseError>
    where
        T: Delete,
    {
        T::delete_where(conn, conditions, values, query_separator)
    }

    pub fn get_entry<T>(&self, id: i64) -> Result<T, DatabaseError>
    where
        T: Extract,
    {
        let conn = self
            .pool
            .get()
            .map_err(|_| DatabaseError::PoolConnectionRetrievalFailure)?;
        Self::get_entry_with_connection::<T>(&conn, id)
    }

    pub fn get_entry_with_connection<T>(conn: &Connection, id: i64) -> Result<T, DatabaseError>
    where
        T: Extract,
    {
        T::extract(conn, id)?.ok_or(DatabaseError::EntryNotFound)
    }

    /// Fetch many rows by id in a single query, each paired with its id.
    /// Returns an empty Vec for an empty id list (no query is run).
    pub fn get_entries_batch<T>(&self, ids: &[i64]) -> Result<Vec<WithId<T>>, DatabaseError>
    where
        T: Extract + Serialize,
    {
        let conn = self
            .pool
            .get()
            .map_err(|_| DatabaseError::PoolConnectionRetrievalFailure)?;
        Self::get_entries_batch_with_connection::<T>(&conn, ids)
    }

    pub fn get_entries_batch_with_connection<T>(
        conn: &Connection,
        ids: &[i64],
    ) -> Result<Vec<WithId<T>>, DatabaseError>
    where
        T: Extract + Serialize,
    {
        T::extract_batch(conn, ids)
    }

    /// Every row of the table in key order, each paired with its key.
    pub fn get_all_entries<T>(&self) -> Result<Vec<WithId<T>>, DatabaseError>
    where
        T: Extract + Serialize,
    {
        let conn = self
            .pool
            .get()
            .map_err(|_| DatabaseError::PoolConnectionRetrievalFailure)?;
        Self::get_all_entries_with_connection::<T>(&conn)
    }

    pub fn get_all_entries_with_connection<T>(
        conn: &Connection,
    ) -> Result<Vec<WithId<T>>, DatabaseError>
    where
        T: Extract + Serialize,
    {
        T::extract_all(conn)
    }

    pub fn search_for_single_row<T>(
        &self,
        columns: &[T::Column],
        values: &[&dyn ToSql],
        query_separator: QuerySeparator,
    ) -> Result<Option<T>, DatabaseError>
    where
        T: Search,
    {
        let conn = self
            .pool
            .get()
            .map_err(|_| DatabaseError::PoolConnectionRetrievalFailure)?;
        Self::search_for_single_row_with_connection::<T>(&conn, columns, values, query_separator)
    }

    pub fn search_for_single_row_with_connection<T>(
        conn: &Connection,
        columns: &[T::Column],
        values: &[&dyn ToSql],
        query_separator: QuerySeparator,
    ) -> Result<Option<T>, DatabaseError>
    where
        T: Search,
    {
        T::search_for_row(conn, columns, values, query_separator)
    }

    pub fn search_for_single_row_with_id<T>(
        &self,
        columns: &[T::Column],
        values: &[&dyn ToSql],
        query_separator: QuerySeparator,
    ) -> Result<Option<WithId<T>>, DatabaseError>
    where
        T: Search + Extract + Serialize,
    {
        let conn = self
            .pool
            .get()
            .map_err(|_| DatabaseError::PoolConnectionRetrievalFailure)?;
        Self::search_for_single_row_with_id_with_connection(&conn, columns, values, query_separator)
    }

    pub fn search_for_single_row_with_id_with_connection<T>(
        conn: &Connection,
        columns: &[T::Column],
        values: &[&dyn ToSql],
        query_separator: QuerySeparator,
    ) -> Result<Option<WithId<T>>, DatabaseError>
    where
        T: Search + Extract + Serialize,
    {
        T::search_for_row_with_id(conn, columns, values, query_separator)
    }

    pub fn search_for_multiple_rows<T>(
        &self,
        columns: &[T::Column],
        values: &[&dyn ToSql],
        query_separator: QuerySeparator,
    ) -> Result<Vec<T>, DatabaseError>
    where
        T: Search,
    {
        let conn = self
            .pool
            .get()
            .map_err(|_| DatabaseError::PoolConnectionRetrievalFailure)?;
        Self::search_for_multiple_rows_with_connection::<T>(&conn, columns, values, query_separator)
    }

    pub fn search_for_multiple_rows_with_connection<T>(
        conn: &Connection,
        columns: &[T::Column],
        values: &[&dyn ToSql],
        query_separator: QuerySeparator,
    ) -> Result<Vec<T>, DatabaseError>
    where
        T: Search,
    {
        T::search_for_multiple_rows(conn, columns, values, query_separator)
    }

    pub fn search_for_multiple_rows_with_id<T>(
        &self,
        columns: &[T::Column],
        values: &[&dyn ToSql],
        query_separator: QuerySeparator,
    ) -> Result<Vec<WithId<T>>, DatabaseError>
    where
        T: Search + Extract + Serialize,
    {
        let conn = self
            .pool
            .get()
            .map_err(|_| DatabaseError::PoolConnectionRetrievalFailure)?;
        Self::search_for_multiple_rows_with_id_with_connection(
            &conn,
            columns,
            values,
            query_separator,
        )
    }

    pub fn search_for_multiple_rows_with_id_with_connection<T>(
        conn: &Connection,
        columns: &[T::Column],
        values: &[&dyn ToSql],
        query_separator: QuerySeparator,
    ) -> Result<Vec<WithId<T>>, DatabaseError>
    where
        T: Search + Extract + Serialize,
    {
        T::search_for_multiple_rows_with_id(conn, columns, values, query_separator)
    }

    /// Runs `operation` inside a single SQLite transaction. It commits if the closure
    /// returns `Ok`; on `Err` the transaction is dropped, which rolls it back, and the
    /// closure's own error is returned unchanged.
    pub fn setup_new_transaction<F, T>(&self, operation: F) -> Result<T, AppErrors>
    where
        F: FnOnce(&Connection) -> Result<T, AppErrors>,
    {
        let mut conn = self.pool.get().map_err(|err| {
            tracing::error!("Got an error when trying to set up a new connection: {err}");
            DatabaseError::PoolConnectionRetrievalFailure
        })?;
        // IMMEDIATE takes the write lock up front. A deferred transaction that reads and
        // then writes fails at once with SQLITE_BUSY_SNAPSHOT if another connection wrote
        // in between, and the busy timeout can't help it.
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| {
                tracing::error!("Failed to set up a transaction: {err}");
                DatabaseError::TransactionFailure
            })?;
        let result = operation(&tx)?;
        tx.commit().map_err(|err| {
            tracing::error!("Failure while commiting the transaction: {err}");
            DatabaseError::OperationCommitFailure
        })?;
        Ok(result)
    }

    /// [`Database::setup_new_transaction`] for async handlers. SQLite calls block the
    /// thread, so they run on Tokio's blocking pool instead of an async worker thread.
    pub async fn transact<F, T>(self: Arc<Self>, operation: F) -> Result<T, AppErrors>
    where
        F: FnOnce(&Connection) -> Result<T, AppErrors> + Send + 'static,
        T: Send + 'static,
    {
        tokio::task::spawn_blocking(move || self.setup_new_transaction(operation))
            .await
            .map_err(|err| {
                tracing::error!("The transaction task did not finish: {err}");
                DatabaseError::TransactionFailure
            })?
    }

    /// Runs read-only work on a pooled connection on Tokio's blocking pool. No transaction:
    /// an `IMMEDIATE` one takes the write lock, and every request's session lookup would
    /// queue behind every write.
    pub async fn read<F, T>(self: Arc<Self>, operation: F) -> Result<T, AppErrors>
    where
        F: FnOnce(&Connection) -> Result<T, AppErrors> + Send + 'static,
        T: Send + 'static,
    {
        tokio::task::spawn_blocking(move || self.read_now(operation))
            .await
            .map_err(|err| {
                tracing::error!("The read task did not finish: {err}");
                DatabaseError::TransactionFailure
            })?
    }

    /// [`Database::read`] for code already on a blocking thread, such as a scan.
    pub fn read_now<F, T>(&self, operation: F) -> Result<T, AppErrors>
    where
        F: FnOnce(&Connection) -> Result<T, AppErrors>,
    {
        let conn = self.pool.get().map_err(|err| {
            tracing::error!("Got an error when trying to set up a new connection: {err}");
            DatabaseError::PoolConnectionRetrievalFailure
        })?;
        operation(&conn)
    }
}

/// Converts a `SystemTime` to whole seconds since the Unix epoch, the format every
/// timestamp column uses. Panics for times before 1970.
pub fn convert_system_time_to_unix_time(time: SystemTime) -> i64 {
    checked_unix_time(time).expect("the server's own times lie after 1970")
}

/// Reads the `(id, count)` rows of a `GROUP BY` query into a map from id to count.
pub fn counts_by_id(
    conn: &Connection,
    query: &str,
    params: impl rusqlite::Params,
    table: &'static str,
) -> Result<HashMap<i64, i64>, DatabaseError> {
    let mut stmt = conn.prepare(query).map_err(logged(
        "counting",
        table,
        DatabaseError::TaskPreparationFailure,
    ))?;
    let rows = stmt
        .query_map(params, |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })
        .map_err(logged("counting", table, DatabaseError::QueryFailure))?;
    rows.collect::<Result<HashMap<i64, i64>, _>>()
        .map_err(logged("counting", table, DatabaseError::NextRowFailure))
}

/// Whole seconds since the Unix epoch, or `None` for a time before it — for times the
/// server doesn't make itself, such as a file's modification time.
pub fn checked_unix_time(time: SystemTime) -> Option<i64> {
    time.duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|age| age.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error_types::AuthenticationError;
    use crate::models::TOTP;
    use crate::test_support::{
        capture_logs, insert_user, memory_connection, TempDatabase, TempDir,
    };

    #[test]
    fn logged_logs_what_failed_with_its_cause_and_answers_the_given_error() {
        let mut answer = None;
        let logs = capture_logs(|| {
            answer = Some(logged("reading", "books", DatabaseError::QueryFailure)(
                rusqlite::Error::QueryReturnedNoRows,
            ));
        });

        assert!(matches!(answer, Some(DatabaseError::QueryFailure)));
        assert!(
            logs.contains("reading books failed: Query returned no rows"),
            "{logs}"
        );
    }

    fn count_users(db: &Database) -> i64 {
        let conn = db.pool.get().unwrap();
        conn.query_row("SELECT COUNT(*) FROM users", [], |row| row.get(0))
            .unwrap()
    }

    fn foreign_keys_setting(conn: &Connection) -> i64 {
        conn.query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn test_connections_enforce_foreign_keys() {
        let conn = memory_connection();
        assert_eq!(foreign_keys_setting(&conn), 1);
        let orphan = conn.execute(
            "INSERT INTO totp (user_id, authentication_secret) VALUES (999, 'secret')",
            [],
        );
        assert!(orphan.is_err(), "a row for a missing user must be refused");
    }

    #[test]
    fn pooled_connections_enforce_foreign_keys() {
        let temp = TempDatabase::open();
        let conn = temp.db.pool.get().unwrap();
        assert_eq!(foreign_keys_setting(&conn), 1);
    }

    #[test]
    fn every_connection_fires_the_triggers_of_a_rows_replace() {
        let recursive = |conn: &Connection| -> i64 {
            conn.query_row("PRAGMA recursive_triggers", [], |row| row.get(0))
                .unwrap()
        };
        let temp = TempDatabase::open();

        assert_eq!(recursive(&memory_connection()), 1);
        assert_eq!(recursive(&temp.db.pool.get().unwrap()), 1);
    }

    #[test]
    fn failed_transaction_rolls_back_and_returns_its_own_error() {
        let temp = TempDatabase::open();
        let result: Result<(), AppErrors> = temp.db.setup_new_transaction(|conn| {
            insert_user(conn, "alice");
            Err(AuthenticationError::IncorrectCredentials(None).into())
        });

        assert!(matches!(
            result,
            Err(AppErrors::Authentication(
                AuthenticationError::IncorrectCredentials(None)
            ))
        ));
        assert_eq!(count_users(&temp.db), 0);
    }

    #[test]
    fn transactions_take_the_write_lock_before_their_first_statement() {
        let temp = TempDatabase::open();
        temp.db
            .setup_new_transaction(|_conn| {
                let other = Connection::open(temp.path()).unwrap();
                other.busy_timeout(std::time::Duration::ZERO).unwrap();

                let blocked = other.execute_batch("BEGIN IMMEDIATE; COMMIT;");
                assert!(
                    matches!(
                        blocked,
                        Err(rusqlite::Error::SqliteFailure(ref e, _))
                            if e.code == rusqlite::ErrorCode::DatabaseBusy
                    ),
                    "another writer must already be locked out, got {blocked:?}"
                );
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn successful_transaction_commits() {
        let temp = TempDatabase::open();
        let id = temp
            .db
            .setup_new_transaction(|conn| Ok(insert_user(conn, "alice")))
            .unwrap();

        assert!(id > 0);
        assert_eq!(count_users(&temp.db), 1);
    }

    #[tokio::test]
    async fn transact_commits_on_ok_and_returns_errors_unchanged() {
        let temp = TempDatabase::open();

        let id = temp
            .db
            .clone()
            .transact(|conn| Ok(insert_user(conn, "alice")))
            .await
            .unwrap();
        assert!(id > 0);

        let failed: Result<(), AppErrors> = temp
            .db
            .clone()
            .transact(|conn| {
                insert_user(conn, "bob");
                Err(AuthenticationError::IncorrectCredentials(None).into())
            })
            .await;
        assert!(matches!(
            failed,
            Err(AppErrors::Authentication(
                AuthenticationError::IncorrectCredentials(None)
            ))
        ));

        assert_eq!(count_users(&temp.db), 1);
    }

    #[test]
    fn remove_entry_deletes_by_the_tables_key_column() {
        let conn = memory_connection();
        let user_id = insert_user(&conn, "alice");
        let other = insert_user(&conn, "bob");
        for owner in [user_id, other] {
            conn.execute(
                "INSERT INTO totp (user_id, authentication_secret) VALUES (?1, 'secret')",
                [owner],
            )
            .unwrap();
        }

        let removed = Database::remove_entry_with_connection::<TOTP>(&conn, user_id).unwrap();
        assert_eq!(removed, 1);
        assert!(matches!(
            Database::get_entry_with_connection::<TOTP>(&conn, user_id),
            Err(DatabaseError::EntryNotFound)
        ));
        assert!(
            Database::get_entry_with_connection::<TOTP>(&conn, other).is_ok(),
            "the other user's row stays"
        );

        let removed_again = Database::remove_entry_with_connection::<TOTP>(&conn, user_id).unwrap();
        assert_eq!(removed_again, 0);
    }

    #[test]
    fn a_time_before_1970_has_no_unix_time() {
        let epoch = std::time::UNIX_EPOCH;
        assert_eq!(checked_unix_time(epoch), Some(0));
        assert_eq!(
            checked_unix_time(epoch + std::time::Duration::from_secs(5)),
            Some(5)
        );
        assert_eq!(
            checked_unix_time(epoch - std::time::Duration::from_secs(1)),
            None
        );
    }

    #[test]
    fn the_sqlite_that_runs_is_the_one_compiled_into_the_binary() {
        assert_eq!(
            rusqlite::version_number(),
            rusqlite::ffi::SQLITE_VERSION_NUMBER,
            "running SQLite {}, compiled against {}",
            rusqlite::version(),
            rusqlite::ffi::SQLITE_VERSION_NUMBER
        );
    }

    #[test]
    fn a_database_in_a_folder_is_the_app_data_sqlite_in_it() {
        let folder = TempDir::new();
        std::fs::create_dir_all(folder.path()).unwrap();

        let db = Database::in_folder(folder.path(), &Modules::default()).unwrap();

        assert!(folder.path().join("app_data.sqlite").is_file());
        assert_eq!(db.folder(), std::fs::canonicalize(folder.path()).unwrap());
    }

    #[test]
    fn a_database_knows_its_folder_with_every_symlink_resolved() {
        let temp = TempDatabase::open();

        let folder = temp.db.folder();

        assert!(folder.is_absolute());
        assert_eq!(
            folder,
            std::fs::canonicalize(temp.path().parent().unwrap()).unwrap()
        );
    }
}
