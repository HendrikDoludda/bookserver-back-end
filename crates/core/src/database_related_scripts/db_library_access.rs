//! Which libraries each user sees: `users.all_libraries` and the `library_access` table, whose key
//! is two columns (user and library), and the views `unrestricted_users` and `visible_libraries`,
//! which hold the rule for every query, [`directories_seen_by`] for one over directories.

use std::collections::{BTreeSet, HashSet};

use rusqlite::{params, Connection};

use crate::{
    data_models::users_model::LibraryAccess, database_related_scripts::db::logged,
    error_types::DatabaseError,
};

/// The user's access as an admin set it; an admin's own is stored but has no effect.
pub fn find(conn: &Connection, user_id: i64) -> Result<LibraryAccess, DatabaseError> {
    let all = conn
        .query_row(
            "SELECT all_libraries FROM users WHERE id = ?1",
            [user_id],
            |row| row.get(0),
        )
        .map_err(|error| match error {
            rusqlite::Error::QueryReturnedNoRows => DatabaseError::EntryNotFound,
            error => logged("reading", "users", DatabaseError::QueryFailure)(error),
        })?;
    let library_ids = conn
        .prepare("SELECT library_id FROM library_access WHERE user_id = ?1 ORDER BY library_id")
        .and_then(|mut statement| statement.query_map([user_id], |row| row.get(0))?.collect())
        .map_err(logged(
            "reading",
            "library_access",
            DatabaseError::QueryFailure,
        ))?;
    Ok(LibraryAccess { all, library_ids })
}

/// Replaces the user's access; each library has to exist.
pub fn replace(
    conn: &Connection,
    user_id: i64,
    all: bool,
    library_ids: &BTreeSet<i64>,
) -> Result<(), DatabaseError> {
    conn.execute(
        "UPDATE users SET all_libraries = ?2 WHERE id = ?1",
        params![user_id, all],
    )
    .map_err(logged("updating", "users", DatabaseError::UpdatingFailure))?;
    conn.execute("DELETE FROM library_access WHERE user_id = ?1", [user_id])
        .map_err(logged(
            "deleting from",
            "library_access",
            DatabaseError::QueryFailure,
        ))?;
    for library_id in library_ids {
        conn.execute(
            "INSERT INTO library_access (user_id, library_id) VALUES (?1, ?2)",
            [user_id, *library_id],
        )
        .map_err(logged(
            "inserting into",
            "library_access",
            DatabaseError::InsertionFailure,
        ))?;
    }
    Ok(())
}

/// Whether the user sees every library, and what is in none.
pub fn sees_everything(conn: &Connection, user_id: i64) -> Result<bool, DatabaseError> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM unrestricted_users WHERE user_id = ?1)",
        [user_id],
        |row| row.get(0),
    )
    .map_err(logged("reading", "users", DatabaseError::QueryFailure))
}

/// The libraries the user sees.
pub fn visible_libraries(conn: &Connection, user_id: i64) -> Result<HashSet<i64>, DatabaseError> {
    conn.prepare_cached("SELECT library_id FROM visible_libraries WHERE user_id = ?1")
        .and_then(|mut statement| statement.query_map([user_id], |row| row.get(0))?.collect())
        .map_err(logged(
            "reading",
            "library_access",
            DatabaseError::QueryFailure,
        ))
}

/// Whether the user may see the library `library_id`. An id no library has passes for a user who
/// sees everything, for each route to answer as it does.
pub fn sees_library(
    conn: &Connection,
    user_id: i64,
    library_id: i64,
) -> Result<bool, DatabaseError> {
    Ok(sees_everything(conn, user_id)? || visible_libraries(conn, user_id)?.contains(&library_id))
}

/// The directories the user whose id is the statement's parameter `user` sees, as a subquery.
pub fn directories_seen_by(user: &str) -> String {
    format!(
        "(SELECT id FROM directories \
         WHERE EXISTS (SELECT 1 FROM unrestricted_users WHERE user_id = {user}) \
         OR library_id IN (SELECT library_id FROM visible_libraries WHERE user_id = {user}))"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{insert_user, memory_connection};

    fn insert_library(conn: &Connection, name: &str) -> i64 {
        conn.execute(
            "INSERT INTO library (library_name, library_type) VALUES (?1, 'books')",
            [name],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn restrict(conn: &Connection, user_id: i64, libraries: &[i64]) {
        replace(conn, user_id, false, &libraries.iter().copied().collect()).unwrap();
    }

    #[test]
    fn an_account_starts_with_every_library_also_ones_added_later() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        assert!(sees_everything(&conn, alice).unwrap());
        assert!(visible_libraries(&conn, alice).unwrap().is_empty());

        let books = insert_library(&conn, "Books");

        assert_eq!(
            visible_libraries(&conn, alice).unwrap(),
            HashSet::from([books])
        );
        let access = find(&conn, alice).unwrap();
        assert!(access.all && access.library_ids.is_empty());
    }

    #[test]
    fn a_restricted_member_sees_the_libraries_ticked_and_none_added_later() {
        let conn = memory_connection();
        let (alice, bob) = (insert_user(&conn, "alice"), insert_user(&conn, "bob"));
        let (kids, adults) = (
            insert_library(&conn, "Kids"),
            insert_library(&conn, "Adults"),
        );
        restrict(&conn, alice, &[kids]);
        let later = insert_library(&conn, "Later");

        assert!(!sees_everything(&conn, alice).unwrap());
        assert_eq!(
            visible_libraries(&conn, alice).unwrap(),
            HashSet::from([kids])
        );
        assert!(sees_library(&conn, alice, kids).unwrap());
        for hidden in [adults, later, later + 1] {
            assert!(!sees_library(&conn, alice, hidden).unwrap());
        }
        assert_eq!(
            visible_libraries(&conn, bob).unwrap(),
            HashSet::from([kids, adults, later]),
            "another account keeps its own"
        );
    }

    #[test]
    fn an_admin_sees_everything_whatever_is_stored_for_them() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let books = insert_library(&conn, "Books");
        restrict(&conn, alice, &[]);
        assert!(visible_libraries(&conn, alice).unwrap().is_empty());

        conn.execute("UPDATE users SET role = 'admin'", []).unwrap();

        assert!(sees_everything(&conn, alice).unwrap());
        assert!(sees_library(&conn, alice, books).unwrap());
    }

    #[test]
    fn a_deleted_library_and_a_deleted_account_take_their_rows_along() {
        let conn = memory_connection();
        let (alice, bob) = (insert_user(&conn, "alice"), insert_user(&conn, "bob"));
        let (one, two) = (insert_library(&conn, "One"), insert_library(&conn, "Two"));
        restrict(&conn, alice, &[one, two]);
        restrict(&conn, bob, &[two]);

        conn.execute("DELETE FROM library WHERE id = ?1", [one])
            .unwrap();
        assert_eq!(find(&conn, alice).unwrap().library_ids, [two]);

        conn.execute("DELETE FROM users WHERE id = ?1", [alice])
            .unwrap();
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM library_access", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 1);
        assert!(matches!(
            find(&conn, alice),
            Err(DatabaseError::EntryNotFound)
        ));
        assert!(
            !sees_everything(&conn, alice).unwrap(),
            "nobody sees nothing"
        );
    }
}
