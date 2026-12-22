//! The `plan_to_read` table: the series each user means to read next. Its key is two columns (user
//! and series), so it gets these dedicated functions instead of the generic `Extract` / `Update`
//! traits.

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension};

use bookserver_core::{database_related_scripts::db::logged, error_types::DatabaseError};

/// Puts the series on the user's plan, added at `now`; one already on it keeps its first time.
pub fn add(conn: &Connection, user_id: i64, series_id: i64, now: i64) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO plan_to_read (user_id, series_id, added_at) VALUES (?1, ?2, ?3) \
         ON CONFLICT (user_id, series_id) DO NOTHING",
        params![user_id, series_id, now],
    )
    .map_err(logged(
        "inserting into",
        "plan_to_read",
        DatabaseError::InsertionFailure,
    ))?;
    Ok(())
}

/// Takes the series off the user's plan; one not on it stays off.
pub fn remove(conn: &Connection, user_id: i64, series_id: i64) -> Result<(), DatabaseError> {
    conn.execute(
        "DELETE FROM plan_to_read WHERE user_id = ?1 AND series_id = ?2",
        params![user_id, series_id],
    )
    .map_err(logged(
        "deleting from",
        "plan_to_read",
        DatabaseError::QueryFailure,
    ))?;
    Ok(())
}

/// The ids of the series on the user's plan that are in a library they see, the last added first.
pub fn planned_in_libraries(conn: &Connection, user_id: i64) -> Result<Vec<i64>, DatabaseError> {
    conn.prepare_cached(
        "SELECT series_id FROM plan_to_read \
         WHERE user_id = ?1 AND series_id IN (SELECT series_id FROM library_elements \
         WHERE library_id IN (SELECT library_id FROM visible_libraries WHERE user_id = ?1)) \
         ORDER BY added_at DESC, series_id DESC",
    )
    .and_then(|mut statement| statement.query_map([user_id], |row| row.get(0))?.collect())
    .map_err(logged(
        "reading",
        "plan_to_read",
        DatabaseError::QueryFailure,
    ))
}

/// The ids of every series on the user's plan, in a library or not.
pub fn planned(conn: &Connection, user_id: i64) -> Result<HashSet<i64>, DatabaseError> {
    conn.prepare_cached("SELECT series_id FROM plan_to_read WHERE user_id = ?1")
        .and_then(|mut statement| statement.query_map([user_id], |row| row.get(0))?.collect())
        .map_err(logged(
            "reading",
            "plan_to_read",
            DatabaseError::QueryFailure,
        ))
}

/// Whether the series is on the user's plan.
pub fn is_planned(conn: &Connection, user_id: i64, series_id: i64) -> Result<bool, DatabaseError> {
    conn.query_row(
        "SELECT 1 FROM plan_to_read WHERE user_id = ?1 AND series_id = ?2",
        params![user_id, series_id],
        |_| Ok(()),
    )
    .optional()
    .map(|found| found.is_some())
    .map_err(logged(
        "reading",
        "plan_to_read",
        DatabaseError::QueryFailure,
    ))
}

/// Puts series `into` on the plan of each user who has series `from` on theirs, at the time they
/// added `from`; a user who has both keeps `into`'s time.
pub fn carry_over(conn: &Connection, from: i64, into: i64) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO plan_to_read (user_id, series_id, added_at) \
         SELECT user_id, ?2, added_at FROM plan_to_read WHERE series_id = ?1 \
         ON CONFLICT (user_id, series_id) DO NOTHING",
        params![from, into],
    )
    .map_err(logged(
        "inserting into",
        "plan_to_read",
        DatabaseError::InsertionFailure,
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookserver_core::test_support::{insert_user, memory_connection};

    /// A series named `name`, in `library` when there is one.
    fn insert_series(conn: &Connection, name: &str, library: Option<i64>) -> i64 {
        conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
            .unwrap();
        let id = conn.last_insert_rowid();
        if let Some(library) = library {
            conn.execute(
                "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                [library, id],
            )
            .unwrap();
        }
        id
    }

    fn insert_library(conn: &Connection, name: &str) -> i64 {
        conn.execute(
            "INSERT INTO library (library_name, library_type) VALUES (?1, 'manga')",
            [name],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    /// Every row as (user, series, added_at), in that order.
    fn rows(conn: &Connection) -> Vec<(i64, i64, i64)> {
        conn.prepare(
            "SELECT user_id, series_id, added_at FROM plan_to_read \
             ORDER BY user_id, series_id",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }

    #[test]
    fn a_series_added_twice_is_planned_once_at_its_first_time() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let manga = insert_library(&conn, "Manga");
        let berserk = insert_series(&conn, "Berserk", Some(manga));

        add(&conn, alice, berserk, 100).unwrap();
        add(&conn, alice, berserk, 200).unwrap();

        assert_eq!(rows(&conn), [(alice, berserk, 100)]);
        assert!(is_planned(&conn, alice, berserk).unwrap());
    }

    #[test]
    fn a_series_removed_twice_or_never_added_is_simply_not_planned() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let manga = insert_library(&conn, "Manga");
        let berserk = insert_series(&conn, "Berserk", Some(manga));
        let monster = insert_series(&conn, "Monster", Some(manga));
        add(&conn, alice, berserk, 100).unwrap();

        remove(&conn, alice, berserk).unwrap();
        remove(&conn, alice, berserk).unwrap();
        remove(&conn, alice, monster).unwrap();

        assert_eq!(rows(&conn), []);
        assert!(!is_planned(&conn, alice, berserk).unwrap());
        assert!(!is_planned(&conn, alice, monster).unwrap());
    }

    #[test]
    fn the_plan_lists_the_last_added_first_and_only_series_in_a_library() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let manga = insert_library(&conn, "Manga");
        let favourites = insert_library(&conn, "Favourites");
        let berserk = insert_series(&conn, "Berserk", Some(manga));
        let monster = insert_series(&conn, "Monster", Some(manga));
        let pluto = insert_series(&conn, "Pluto", Some(favourites));
        let loose = insert_series(&conn, "Loose", None);
        // In two libraries: listed once.
        conn.execute(
            "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
            [favourites, berserk],
        )
        .unwrap();
        add(&conn, alice, monster, 100).unwrap();
        add(&conn, alice, berserk, 300).unwrap();
        add(&conn, alice, loose, 400).unwrap();
        add(&conn, alice, pluto, 200).unwrap();

        assert_eq!(
            planned_in_libraries(&conn, alice).unwrap(),
            [berserk, pluto, monster]
        );
        assert_eq!(
            planned(&conn, alice).unwrap(),
            HashSet::from([berserk, monster, pluto, loose]),
            "a series in no library still counts as planned"
        );
    }

    #[test]
    fn series_added_in_the_same_second_list_the_higher_id_first() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let manga = insert_library(&conn, "Manga");
        let berserk = insert_series(&conn, "Berserk", Some(manga));
        let monster = insert_series(&conn, "Monster", Some(manga));
        add(&conn, alice, monster, 100).unwrap();
        add(&conn, alice, berserk, 100).unwrap();

        assert_eq!(
            planned_in_libraries(&conn, alice).unwrap(),
            [monster, berserk]
        );
    }

    #[test]
    fn a_plan_belongs_to_one_user() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        let manga = insert_library(&conn, "Manga");
        let berserk = insert_series(&conn, "Berserk", Some(manga));
        let monster = insert_series(&conn, "Monster", Some(manga));
        add(&conn, alice, berserk, 100).unwrap();
        add(&conn, bob, monster, 100).unwrap();

        assert_eq!(planned_in_libraries(&conn, alice).unwrap(), [berserk]);
        assert_eq!(planned(&conn, bob).unwrap(), HashSet::from([monster]));
        assert!(!is_planned(&conn, bob, berserk).unwrap());

        remove(&conn, bob, berserk).unwrap();
        assert!(
            is_planned(&conn, alice, berserk).unwrap(),
            "bob's removal leaves alice's plan"
        );
    }

    #[test]
    fn a_plan_for_a_series_that_does_not_exist_is_refused() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");

        assert!(matches!(
            add(&conn, alice, 999, 100),
            Err(DatabaseError::InsertionFailure)
        ));
        assert_eq!(rows(&conn), []);
    }

    #[test]
    fn a_plan_carries_over_at_its_time_unless_the_user_planned_the_other_series_too() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        let carol = insert_user(&conn, "carol");
        let from = insert_series(&conn, "hellboybprd", None);
        let into = insert_series(&conn, "Hellboy BPRD", None);
        add(&conn, alice, from, 100).unwrap();
        add(&conn, bob, from, 200).unwrap();
        add(&conn, bob, into, 300).unwrap();

        carry_over(&conn, from, into).unwrap();

        assert_eq!(
            rows(&conn),
            [
                (alice, from, 100),
                (alice, into, 100),
                (bob, from, 200),
                (bob, into, 300),
            ],
            "a copy at the first time; `from` keeps its plans until it is deleted"
        );
        assert!(!is_planned(&conn, carol, into).unwrap());
    }
}
