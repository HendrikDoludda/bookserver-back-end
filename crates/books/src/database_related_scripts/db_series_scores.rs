//! The `series_scores` table: each user's own score for a series, 1 to 10. Its key is two columns
//! (user and series), so it gets these dedicated functions instead of the generic `Extract` /
//! `Update` traits.

use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension};

use bookserver_core::{database_related_scripts::db::logged, error_types::DatabaseError};

/// Gives the series the user's score, replacing the one they gave it before.
pub fn set(
    conn: &Connection,
    user_id: i64,
    series_id: i64,
    score: i64,
) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO series_scores (user_id, series_id, score) VALUES (?1, ?2, ?3) \
         ON CONFLICT (user_id, series_id) DO UPDATE SET score = excluded.score",
        params![user_id, series_id, score],
    )
    .map_err(logged(
        "inserting into",
        "series_scores",
        DatabaseError::InsertionFailure,
    ))?;
    Ok(())
}

/// Takes the user's score off the series; one they never scored stays unscored.
pub fn remove(conn: &Connection, user_id: i64, series_id: i64) -> Result<(), DatabaseError> {
    conn.execute(
        "DELETE FROM series_scores WHERE user_id = ?1 AND series_id = ?2",
        params![user_id, series_id],
    )
    .map_err(logged(
        "deleting from",
        "series_scores",
        DatabaseError::QueryFailure,
    ))?;
    Ok(())
}

/// The user's score for the series, if they gave it one.
pub fn own(conn: &Connection, user_id: i64, series_id: i64) -> Result<Option<i64>, DatabaseError> {
    conn.query_row(
        "SELECT score FROM series_scores WHERE user_id = ?1 AND series_id = ?2",
        params![user_id, series_id],
        |row| row.get(0),
    )
    .optional()
    .map_err(logged(
        "reading",
        "series_scores",
        DatabaseError::QueryFailure,
    ))
}

/// The average of every user's score for the series, rounded to one decimal, and how many scored
/// it; no average while nobody has.
pub fn average(conn: &Connection, series_id: i64) -> Result<(Option<f64>, i64), DatabaseError> {
    conn.query_row(
        "SELECT ROUND(AVG(score), 1), COUNT(*) FROM series_scores WHERE series_id = ?1",
        [series_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .map_err(logged(
        "reading",
        "series_scores",
        DatabaseError::QueryFailure,
    ))
}

/// The user's score for each series they scored, by series id.
pub fn of_user(conn: &Connection, user_id: i64) -> Result<HashMap<i64, i64>, DatabaseError> {
    conn.prepare_cached("SELECT series_id, score FROM series_scores WHERE user_id = ?1")
        .and_then(|mut statement| {
            statement
                .query_map([user_id], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect()
        })
        .map_err(logged(
            "reading",
            "series_scores",
            DatabaseError::QueryFailure,
        ))
}

/// Gives series `into` the score each user gave series `from`; a user who scored both keeps
/// `into`'s score.
pub fn carry_over(conn: &Connection, from: i64, into: i64) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO series_scores (user_id, series_id, score) \
         SELECT user_id, ?2, score FROM series_scores WHERE series_id = ?1 \
         ON CONFLICT (user_id, series_id) DO NOTHING",
        params![from, into],
    )
    .map_err(logged(
        "inserting into",
        "series_scores",
        DatabaseError::InsertionFailure,
    ))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookserver_core::test_support::{insert_user, memory_connection};

    fn insert_series(conn: &Connection, name: &str) -> i64 {
        conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
            .unwrap();
        conn.last_insert_rowid()
    }

    /// Every row as (user, series, score), in that order.
    fn rows(conn: &Connection) -> Vec<(i64, i64, i64)> {
        conn.prepare(
            "SELECT user_id, series_id, score FROM series_scores ORDER BY user_id, series_id",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }

    #[test]
    fn a_score_set_again_replaces_the_first() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let berserk = insert_series(&conn, "Berserk");

        set(&conn, alice, berserk, 6).unwrap();
        set(&conn, alice, berserk, 9).unwrap();

        assert_eq!(rows(&conn), [(alice, berserk, 9)]);
        assert_eq!(own(&conn, alice, berserk).unwrap(), Some(9));
    }

    #[test]
    fn a_score_removed_twice_or_never_set_is_simply_none() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let berserk = insert_series(&conn, "Berserk");
        let monster = insert_series(&conn, "Monster");
        set(&conn, alice, berserk, 8).unwrap();

        remove(&conn, alice, berserk).unwrap();
        remove(&conn, alice, berserk).unwrap();
        remove(&conn, alice, monster).unwrap();

        assert_eq!(rows(&conn), []);
        assert_eq!(own(&conn, alice, berserk).unwrap(), None);
        assert_eq!(own(&conn, alice, monster).unwrap(), None);
    }

    #[test]
    fn a_score_belongs_to_one_user() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        let berserk = insert_series(&conn, "Berserk");
        let monster = insert_series(&conn, "Monster");
        set(&conn, alice, berserk, 8).unwrap();
        set(&conn, alice, monster, 3).unwrap();
        set(&conn, bob, monster, 10).unwrap();

        assert_eq!(
            of_user(&conn, alice).unwrap(),
            HashMap::from([(berserk, 8), (monster, 3)])
        );
        assert_eq!(of_user(&conn, bob).unwrap(), HashMap::from([(monster, 10)]));
        assert_eq!(own(&conn, bob, berserk).unwrap(), None);

        remove(&conn, bob, berserk).unwrap();
        assert_eq!(
            own(&conn, alice, berserk).unwrap(),
            Some(8),
            "bob's removal leaves alice's score"
        );
    }

    #[test]
    fn the_average_counts_every_user_and_rounds_to_one_decimal() {
        let conn = memory_connection();
        let users: Vec<i64> = ["a", "b", "c", "d"]
            .into_iter()
            .map(|name| insert_user(&conn, name))
            .collect();
        let series = insert_series(&conn, "Berserk");
        let other = insert_series(&conn, "Monster");
        set(&conn, users[0], other, 1).unwrap();

        assert_eq!(
            average(&conn, series).unwrap(),
            (None, 0),
            "nobody scored it yet"
        );
        let cases: [(&[i64], f64); 4] = [
            (&[7], 7.0),
            (&[7, 8], 7.5),
            (&[7, 7, 8], 7.3),
            (&[7, 7, 7, 8], 7.3),
        ];
        for (scores, expected) in cases {
            for (user, score) in users.iter().zip(scores) {
                set(&conn, *user, series, *score).unwrap();
            }
            assert_eq!(
                average(&conn, series).unwrap(),
                (Some(expected), scores.len() as i64),
                "{scores:?}"
            );
        }
        set(&conn, users[3], series, 10).unwrap();
        assert_eq!(
            average(&conn, series).unwrap(),
            (Some(7.8), 4),
            "7.75 rounds up as 7.25 did"
        );
    }

    #[test]
    fn a_score_for_a_series_that_does_not_exist_is_refused() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");

        assert!(matches!(
            set(&conn, alice, 999, 5),
            Err(DatabaseError::InsertionFailure)
        ));
        assert_eq!(rows(&conn), []);
    }

    #[test]
    fn a_score_carries_over_unless_the_user_scored_the_other_series_too() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        let carol = insert_user(&conn, "carol");
        let from = insert_series(&conn, "hellboybprd");
        let into = insert_series(&conn, "Hellboy BPRD");
        set(&conn, alice, from, 6).unwrap();
        set(&conn, bob, from, 2).unwrap();
        set(&conn, bob, into, 9).unwrap();

        carry_over(&conn, from, into).unwrap();

        assert_eq!(
            rows(&conn),
            [
                (alice, from, 6),
                (alice, into, 6),
                (bob, from, 2),
                (bob, into, 9)
            ],
            "a copy; `from` keeps its scores until it is deleted"
        );
        assert_eq!(own(&conn, carol, into).unwrap(), None);
    }
}
