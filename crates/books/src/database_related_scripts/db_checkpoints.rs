//! The `checkpoints` table's reads and writes that span books, which the generic traits, reading
//! one table by its own columns, can't make.

use rusqlite::{params, Connection};

use crate::data_models::book_models::Checkpoint;
use bookserver_core::{
    data_models::models::WithId,
    database_related_scripts::{db::logged, db_from_row::FromRow},
    error_types::DatabaseError,
};

/// The checkpoints in the books of the series `series_id`, in no particular order.
pub fn of_series(
    conn: &Connection,
    series_id: i64,
) -> Result<Vec<WithId<Checkpoint>>, DatabaseError> {
    let mut statement = conn
        .prepare(
            "SELECT checkpoints.* FROM checkpoints \
             JOIN books ON books.id = checkpoints.book_id WHERE books.series = ?1",
        )
        .map_err(logged(
            "reading",
            "checkpoints",
            DatabaseError::TaskPreparationFailure,
        ))?;
    let rows = statement
        .query_map([series_id], |row| {
            Ok(WithId {
                id: row.get("id")?,
                data: Checkpoint::from_row(row)?,
            })
        })
        .map_err(logged(
            "reading",
            "checkpoints",
            DatabaseError::QueryFailure,
        ))?;
    rows.collect::<Result<_, _>>().map_err(logged(
        "reading",
        "checkpoints",
        DatabaseError::OperationFailure,
    ))
}

/// Cuts every link between the checkpoints of the book `book_id` and those of other books, as the
/// book leaves its series: a sub-arc on either side whose arc lies on the other becomes an arc.
pub fn cut_links_of(conn: &Connection, book_id: i64) -> Result<usize, DatabaseError> {
    conn.execute(
        "UPDATE checkpoints SET parent_id = NULL WHERE \
             (book_id = ?1 AND parent_id IN (SELECT id FROM checkpoints WHERE book_id != ?1)) \
             OR (book_id != ?1 AND parent_id IN (SELECT id FROM checkpoints WHERE book_id = ?1))",
        params![book_id],
    )
    .map_err(logged(
        "updating",
        "checkpoints",
        DatabaseError::QueryFailure,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookserver_core::test_support::memory_connection;

    fn add_book(conn: &Connection, file_path: &str, series: Option<i64>) -> i64 {
        conn.execute(
            "INSERT INTO books (title, author, format, language, tags, file_path, series) \
             VALUES ('Scan', 'Unknown Author', 'pdf', 'Unknown', '', ?1, ?2)",
            params![file_path, series],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn add_series(conn: &Connection, name: &str) -> i64 {
        conn.execute(
            "INSERT INTO series (name, match_key) VALUES (?1, ?1)",
            [name],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn add_checkpoint(conn: &Connection, book_id: i64, parent_id: Option<i64>) -> i64 {
        conn.execute(
            "INSERT INTO checkpoints (book_id, position, name, parent_id) VALUES (?1, 0, 'Arc', ?2)",
            params![book_id, parent_id],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn parents(conn: &Connection) -> Vec<(i64, Option<i64>)> {
        conn.prepare("SELECT id, parent_id FROM checkpoints ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn a_series_checkpoints_are_those_in_its_books_only() {
        let conn = memory_connection();
        let berserk = add_series(&conn, "Berserk");
        let pluto = add_series(&conn, "Pluto");
        let first = add_book(&conn, "/books/b1.pdf", Some(berserk));
        let second = add_book(&conn, "/books/b2.pdf", Some(berserk));
        let other = add_book(&conn, "/books/p1.pdf", Some(pluto));
        let arc = add_checkpoint(&conn, first, None);
        let sub_arc = add_checkpoint(&conn, second, Some(arc));
        add_checkpoint(&conn, other, None);

        let mut found = of_series(&conn, berserk).unwrap();
        found.sort_by_key(|checkpoint| checkpoint.id);

        assert_eq!(
            found
                .iter()
                .map(|checkpoint| (
                    checkpoint.id,
                    checkpoint.data.book_id,
                    checkpoint.data.parent_id
                ))
                .collect::<Vec<_>>(),
            [(arc, first, None), (sub_arc, second, Some(arc))]
        );
        assert!(of_series(&conn, berserk + 99).unwrap().is_empty());
    }

    #[test]
    fn a_book_leaving_its_series_cuts_only_the_links_that_cross_to_other_books() {
        let conn = memory_connection();
        let moving = add_book(&conn, "/books/moving.pdf", None);
        let staying = add_book(&conn, "/books/staying.pdf", None);
        let arc_moving = add_checkpoint(&conn, moving, None);
        let sub_moving_same = add_checkpoint(&conn, moving, Some(arc_moving));
        let sub_staying_of_moving = add_checkpoint(&conn, staying, Some(arc_moving));
        let arc_staying = add_checkpoint(&conn, staying, None);
        let sub_moving_of_staying = add_checkpoint(&conn, moving, Some(arc_staying));
        let sub_staying_same = add_checkpoint(&conn, staying, Some(arc_staying));

        assert_eq!(cut_links_of(&conn, moving).unwrap(), 2);

        assert_eq!(
            parents(&conn),
            [
                (arc_moving, None),
                (sub_moving_same, Some(arc_moving)),
                (sub_staying_of_moving, None),
                (arc_staying, None),
                (sub_moving_of_staying, None),
                (sub_staying_same, Some(arc_staying)),
            ]
        );
    }
}
