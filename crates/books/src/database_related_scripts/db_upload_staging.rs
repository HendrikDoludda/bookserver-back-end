//! The `upload_staging` table: the staging file of each upload under way, so one a crash leaves is
//! deleted at the next start. Its key is a path, not an id, so it gets these dedicated functions
//! instead of the generic `Extract` / `Delete` traits.

use rusqlite::{params, Connection};

use bookserver_core::{database_related_scripts::db::logged, error_types::DatabaseError};

/// Notes the staging file at `path`, made at `now`.
pub fn add(conn: &Connection, path: &str, now: i64) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO upload_staging (path, started_at) VALUES (?1, ?2)",
        params![path, now],
    )
    .map_err(logged(
        "inserting into",
        "upload_staging",
        DatabaseError::InsertionFailure,
    ))?;
    Ok(())
}

/// Forgets the staging file at `path`; one not noted stays forgotten.
pub fn remove(conn: &Connection, path: &str) -> Result<(), DatabaseError> {
    conn.execute("DELETE FROM upload_staging WHERE path = ?1", params![path])
        .map_err(logged(
            "deleting from",
            "upload_staging",
            DatabaseError::QueryFailure,
        ))?;
    Ok(())
}

/// The staging files noted before `time`: those of uploads a stop or a crash cut off, while ones
/// noted since belong to uploads running now.
pub fn noted_before(conn: &Connection, time: i64) -> Result<Vec<String>, DatabaseError> {
    conn.prepare("SELECT path FROM upload_staging WHERE started_at < ?1 ORDER BY path")
        .and_then(|mut statement| statement.query_map([time], |row| row.get(0))?.collect())
        .map_err(logged(
            "reading",
            "upload_staging",
            DatabaseError::QueryFailure,
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookserver_core::test_support::migrated_connection;

    #[test]
    fn a_staging_file_is_noted_once_until_forgotten_and_listed_by_when() {
        let conn = migrated_connection();
        add(&conn, "/books/Berserk/.bookserver-upload-1", 100).unwrap();
        add(&conn, "/books/Berserk/.bookserver-upload-2", 200).unwrap();

        assert!(
            add(&conn, "/books/Berserk/.bookserver-upload-1", 300).is_err(),
            "a path is noted once"
        );
        assert_eq!(
            noted_before(&conn, 200).unwrap(),
            ["/books/Berserk/.bookserver-upload-1"]
        );
        assert_eq!(noted_before(&conn, 201).unwrap().len(), 2);

        remove(&conn, "/books/Berserk/.bookserver-upload-1").unwrap();
        remove(&conn, "/books/Berserk/.bookserver-upload-9").unwrap();
        assert_eq!(
            noted_before(&conn, 1000).unwrap(),
            ["/books/Berserk/.bookserver-upload-2"]
        );
    }
}
