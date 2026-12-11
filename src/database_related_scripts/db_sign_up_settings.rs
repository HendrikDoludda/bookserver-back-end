//! The `sign_up_settings` table: its one row says whether anyone may sign up once the first
//! account exists, or only someone with an invite.

use rusqlite::{Connection, OptionalExtension};

use crate::{database_related_scripts::db::logged, error_types::DatabaseError};

/// Whether anyone may sign up; closed while the row is missing.
pub fn is_open(conn: &Connection) -> Result<bool, DatabaseError> {
    let open: Option<bool> = conn
        .query_row(
            "SELECT open FROM sign_up_settings WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(logged(
            "reading",
            "sign_up_settings",
            DatabaseError::QueryFailure,
        ))?;
    Ok(open.unwrap_or(false))
}

pub fn set_open(conn: &Connection, open: bool) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO sign_up_settings (id, open) VALUES (1, ?1) \
         ON CONFLICT (id) DO UPDATE SET open = excluded.open",
        [open],
    )
    .map_err(logged(
        "updating",
        "sign_up_settings",
        DatabaseError::UpdatingFailure,
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::memory_connection;

    #[test]
    fn sign_up_starts_closed_and_a_missing_row_counts_as_closed() {
        let conn = memory_connection();
        assert!(!is_open(&conn).unwrap());
        set_open(&conn, true).unwrap();
        assert!(is_open(&conn).unwrap());

        conn.execute("DELETE FROM sign_up_settings", []).unwrap();
        assert!(!is_open(&conn).unwrap());
        set_open(&conn, true).unwrap();
        assert!(is_open(&conn).unwrap(), "setting it makes the row again");
    }
}
