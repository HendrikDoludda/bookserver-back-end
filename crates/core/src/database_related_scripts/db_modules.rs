//! The `modules` table: whether an admin switched each module off.

use std::collections::HashSet;

use rusqlite::Connection;

use crate::{database_related_scripts::db::logged, error_types::DatabaseError};

/// The names of the modules switched off, also of one not compiled into this server.
pub fn switched_off(conn: &Connection) -> Result<HashSet<String>, DatabaseError> {
    conn.prepare("SELECT name FROM modules WHERE enabled = 0")
        .and_then(|mut statement| {
            statement
                .query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()
        })
        .map_err(logged("reading", "modules", DatabaseError::QueryFailure))
}

pub fn set_enabled(conn: &Connection, name: &str, enabled: bool) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO modules (name, enabled) VALUES (?1, ?2) \
         ON CONFLICT (name) DO UPDATE SET enabled = excluded.enabled",
        rusqlite::params![name, enabled],
    )
    .map_err(logged(
        "updating",
        "modules",
        DatabaseError::UpdatingFailure,
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::memory_connection;

    #[test]
    fn a_module_is_switched_off_and_on_and_one_without_a_row_is_on() {
        let conn = memory_connection();
        assert!(switched_off(&conn).unwrap().is_empty());

        set_enabled(&conn, "video", false).unwrap();
        set_enabled(&conn, "photos", false).unwrap();
        set_enabled(&conn, "books", true).unwrap();
        assert_eq!(
            switched_off(&conn).unwrap(),
            HashSet::from(["video".to_string(), "photos".to_string()])
        );

        set_enabled(&conn, "video", true).unwrap();
        assert_eq!(
            switched_off(&conn).unwrap(),
            HashSet::from(["photos".to_string()])
        );
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM modules", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 3, "one row a module");
    }

    #[test]
    fn a_switch_is_on_or_off_and_nothing_else() {
        let conn = memory_connection();
        let refused = conn.execute(
            "INSERT INTO modules (name, enabled) VALUES ('video', 2)",
            [],
        );
        assert!(refused.is_err());
    }
}
