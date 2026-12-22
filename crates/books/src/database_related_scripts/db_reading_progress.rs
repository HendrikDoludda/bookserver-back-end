//! The `reading_progress` table: each user's place in each book. Its key is two columns (user and
//! book), so it gets these dedicated functions instead of the generic `Extract` / `Update` traits.

use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::book_models::{Place, ReadingProgress};
use bookserver_core::{
    database_related_scripts::db::{counts_by_id, logged},
    error_types::DatabaseError,
};

/// The user's progress in the book; `None` while they have none.
pub fn find(
    conn: &Connection,
    user_id: i64,
    book_id: i64,
) -> Result<Option<ReadingProgress>, DatabaseError> {
    conn.query_row(
        "SELECT position, total, finished FROM reading_progress \
         WHERE user_id = ?1 AND book_id = ?2",
        params![user_id, book_id],
        progress_of_row,
    )
    .optional()
    .map_err(logged(
        "reading",
        "reading_progress",
        DatabaseError::QueryFailure,
    ))
}

/// Stores a change to the user's progress in the book: their `place`, and whether they
/// `finished` it. What is `None` stays as stored — on a new row: no place, unfinished. A place
/// also stamps `last_read_at` with `now`.
pub fn save(
    conn: &Connection,
    user_id: i64,
    book_id: i64,
    place: Option<Place>,
    finished: Option<bool>,
    now: i64,
) -> Result<(), DatabaseError> {
    upsert(conn, user_id, book_id, place, finished, now, false)
}

/// Stores the `place` the user reached at `read_at`, and whether they `finished` the book, as
/// [`save`] does — unless a place they reached later is stored, which then stays as it is, its
/// mark included. Equal moments count as later for this one.
pub fn save_reached_at(
    conn: &Connection,
    user_id: i64,
    book_id: i64,
    place: Place,
    finished: Option<bool>,
    read_at: i64,
) -> Result<(), DatabaseError> {
    upsert(conn, user_id, book_id, Some(place), finished, read_at, true)
}

fn upsert(
    conn: &Connection,
    user_id: i64,
    book_id: i64,
    place: Option<Place>,
    finished: Option<bool>,
    stamp: i64,
    unless_later: bool,
) -> Result<(), DatabaseError> {
    let position = place.map(|place| place.position);
    let total = place.map(|place| place.total);
    let last_read_at = place.map(|_| stamp);
    // One statement, so a place saved from another device between a read and a write can't be
    // overwritten by an older one.
    conn.execute(
        "INSERT INTO reading_progress (user_id, book_id, position, total, finished, last_read_at) \
         VALUES (?1, ?2, ?3, ?4, COALESCE(?5, 0), ?6) \
         ON CONFLICT (user_id, book_id) DO UPDATE SET \
         position = COALESCE(excluded.position, position), \
         total = COALESCE(excluded.total, total), \
         finished = COALESCE(?5, finished), \
         last_read_at = COALESCE(excluded.last_read_at, last_read_at) \
         WHERE NOT ?7 OR reading_progress.last_read_at IS NULL \
         OR reading_progress.last_read_at <= excluded.last_read_at",
        params![
            user_id,
            book_id,
            position,
            total,
            finished,
            last_read_at,
            unless_later
        ],
    )
    .map_err(logged(
        "inserting into",
        "reading_progress",
        DatabaseError::InsertionFailure,
    ))?;
    Ok(())
}

/// The user's progress in each book of the series that they have any in, by book id.
pub fn of_series(
    conn: &Connection,
    user_id: i64,
    series_id: i64,
) -> Result<HashMap<i64, ReadingProgress>, DatabaseError> {
    let mut stmt = conn
        .prepare(
            "SELECT reading_progress.book_id, reading_progress.position, reading_progress.total, \
             reading_progress.finished FROM reading_progress \
             JOIN books ON books.id = reading_progress.book_id \
             WHERE reading_progress.user_id = ?1 AND books.series = ?2",
        )
        .map_err(logged(
            "reading",
            "reading_progress",
            DatabaseError::TaskPreparationFailure,
        ))?;
    let rows = stmt
        .query_map(params![user_id, series_id], |row| {
            Ok((row.get::<_, i64>("book_id")?, progress_of_row(row)?))
        })
        .map_err(logged(
            "reading",
            "reading_progress",
            DatabaseError::QueryFailure,
        ))?;
    rows.collect::<Result<HashMap<_, _>, _>>().map_err(logged(
        "reading",
        "reading_progress",
        DatabaseError::NextRowFailure,
    ))
}

/// The books the user started and hasn't finished — with a place, unfinished — of those they may
/// see ([`super::db_visibility`]), each with their progress in it, the most recently read first.
pub fn started(
    conn: &Connection,
    user_id: i64,
) -> Result<Vec<(i64, ReadingProgress)>, DatabaseError> {
    let mut stmt = conn
        .prepare(
            "SELECT book_id, position, total, finished FROM reading_progress \
             WHERE user_id = ?1 AND finished = 0 AND position IS NOT NULL \
             AND (EXISTS (SELECT 1 FROM unrestricted_users WHERE user_id = ?1) \
             OR EXISTS (SELECT 1 FROM books \
             JOIN library_elements ON library_elements.series_id = books.series \
             JOIN visible_libraries \
             ON visible_libraries.library_id = library_elements.library_id \
             WHERE books.id = reading_progress.book_id AND visible_libraries.user_id = ?1)) \
             ORDER BY last_read_at DESC, book_id",
        )
        .map_err(logged(
            "reading",
            "reading_progress",
            DatabaseError::TaskPreparationFailure,
        ))?;
    let rows = stmt
        .query_map([user_id], |row| {
            Ok((row.get::<_, i64>("book_id")?, progress_of_row(row)?))
        })
        .map_err(logged(
            "reading",
            "reading_progress",
            DatabaseError::QueryFailure,
        ))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(logged(
        "reading",
        "reading_progress",
        DatabaseError::NextRowFailure,
    ))
}

/// The book of the series in which the user reached a place last; none while they reached none
/// there. A book marked by hand alone counts as unread here.
pub fn last_read_in_series(
    conn: &Connection,
    user_id: i64,
    series_id: i64,
) -> Result<Option<i64>, DatabaseError> {
    conn.query_row(
        "SELECT reading_progress.book_id FROM reading_progress \
         JOIN books ON books.id = reading_progress.book_id \
         WHERE reading_progress.user_id = ?1 AND books.series = ?2 \
         AND reading_progress.last_read_at IS NOT NULL \
         ORDER BY reading_progress.last_read_at DESC, reading_progress.book_id LIMIT 1",
        params![user_id, series_id],
        |row| row.get(0),
    )
    .optional()
    .map_err(logged(
        "reading",
        "reading_progress",
        DatabaseError::QueryFailure,
    ))
}

/// How many books of each series in the library the user finished, by series id; a series they
/// finished none of is absent.
pub fn finished_per_series_in_library(
    conn: &Connection,
    user_id: i64,
    library_id: i64,
) -> Result<HashMap<i64, i64>, DatabaseError> {
    counts_by_id(
        conn,
        "SELECT books.series, COUNT(*) FROM reading_progress \
         JOIN books ON books.id = reading_progress.book_id \
         JOIN library_elements ON library_elements.series_id = books.series \
         WHERE reading_progress.user_id = ?1 AND reading_progress.finished = 1 \
         AND library_elements.library_id = ?2 \
         GROUP BY books.series",
        params![user_id, library_id],
        "reading_progress",
    )
}

/// How many books of each series the user finished, by series id; a series they finished none of
/// is absent.
pub fn finished_per_series(
    conn: &Connection,
    user_id: i64,
) -> Result<HashMap<i64, i64>, DatabaseError> {
    counts_by_id(
        conn,
        "SELECT books.series, COUNT(*) FROM reading_progress \
         JOIN books ON books.id = reading_progress.book_id \
         WHERE reading_progress.user_id = ?1 AND reading_progress.finished = 1 \
         AND books.series IS NOT NULL \
         GROUP BY books.series",
        params![user_id],
        "reading_progress",
    )
}

/// The user's progress in each of `book_ids` that they have any in, by book id.
pub fn of_books(
    conn: &Connection,
    user_id: i64,
    book_ids: &[i64],
) -> Result<HashMap<i64, ReadingProgress>, DatabaseError> {
    if book_ids.is_empty() {
        return Ok(HashMap::new());
    }
    // One placeholder per id after the user's: "?2, ?3, ?4".
    let placeholders = (2..=book_ids.len() + 1)
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut stmt = conn
        .prepare(&format!(
            "SELECT book_id, position, total, finished FROM reading_progress \
             WHERE user_id = ?1 AND book_id IN ({placeholders})"
        ))
        .map_err(logged(
            "reading",
            "reading_progress",
            DatabaseError::TaskPreparationFailure,
        ))?;
    let values: Vec<i64> = std::iter::once(user_id)
        .chain(book_ids.iter().copied())
        .collect();
    let rows = stmt
        .query_map(rusqlite::params_from_iter(values), |row| {
            Ok((row.get::<_, i64>("book_id")?, progress_of_row(row)?))
        })
        .map_err(logged(
            "reading",
            "reading_progress",
            DatabaseError::QueryFailure,
        ))?;
    rows.collect::<Result<HashMap<_, _>, _>>().map_err(logged(
        "reading",
        "reading_progress",
        DatabaseError::NextRowFailure,
    ))
}

/// How many books of each library the user finished, by library id — a book whose series is in
/// two libraries counts in both; a library they finished none of is absent.
pub fn finished_per_library(
    conn: &Connection,
    user_id: i64,
) -> Result<HashMap<i64, i64>, DatabaseError> {
    counts_by_id(
        conn,
        "SELECT library_elements.library_id, COUNT(*) FROM reading_progress \
         JOIN books ON books.id = reading_progress.book_id \
         JOIN library_elements ON library_elements.series_id = books.series \
         WHERE reading_progress.user_id = ?1 AND reading_progress.finished = 1 \
         GROUP BY library_elements.library_id",
        params![user_id],
        "reading_progress",
    )
}

fn progress_of_row(row: &Row) -> rusqlite::Result<ReadingProgress> {
    Ok(ReadingProgress {
        position: row.get("position")?,
        total: row.get("total")?,
        finished: row.get("finished")?,
    })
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

    fn insert_book(conn: &Connection, series_id: i64, file_path: &str) -> i64 {
        conn.execute(
            "INSERT INTO books (title, author, format, language, tags, file_path, series) \
             VALUES ('Berserk', 'Kentaro Miura', 'cbz', 'ja', '', ?1, ?2)",
            params![file_path, series_id],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn place(position: i64, total: i64) -> Option<Place> {
        Some(Place { position, total })
    }

    fn last_read_at(conn: &Connection, user_id: i64, book_id: i64) -> Option<i64> {
        conn.query_row(
            "SELECT last_read_at FROM reading_progress WHERE user_id = ?1 AND book_id = ?2",
            [user_id, book_id],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn a_first_place_starts_unfinished_and_stamps_when_it_was_read() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let berserk = insert_series(&conn, "Berserk");
        let book = insert_book(&conn, berserk, "/books/Berserk v01.cbz");
        assert_eq!(find(&conn, alice, book).unwrap(), None);

        save(&conn, alice, book, place(4, 200), None, 1_700_000_000).unwrap();

        assert_eq!(
            find(&conn, alice, book).unwrap(),
            Some(ReadingProgress {
                position: Some(4),
                total: Some(200),
                finished: false,
            })
        );
        assert_eq!(last_read_at(&conn, alice, book), Some(1_700_000_000));
    }

    #[test]
    fn a_change_keeps_what_it_leaves_out() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let berserk = insert_series(&conn, "Berserk");
        let book = insert_book(&conn, berserk, "/books/Berserk v01.cbz");
        save(&conn, alice, book, place(4, 200), None, 1_700_000_000).unwrap();

        save(&conn, alice, book, None, Some(true), 1_700_000_100).unwrap();
        assert_eq!(
            find(&conn, alice, book).unwrap(),
            Some(ReadingProgress {
                position: Some(4),
                total: Some(200),
                finished: true,
            }),
            "marking it keeps the place"
        );
        assert_eq!(
            last_read_at(&conn, alice, book),
            Some(1_700_000_000),
            "marking by hand is no reading"
        );

        save(&conn, alice, book, place(5, 200), None, 1_700_000_200).unwrap();
        assert_eq!(
            find(&conn, alice, book).unwrap(),
            Some(ReadingProgress {
                position: Some(5),
                total: Some(200),
                finished: true,
            }),
            "a place keeps the mark"
        );
        assert_eq!(last_read_at(&conn, alice, book), Some(1_700_000_200));

        save(
            &conn,
            alice,
            book,
            place(0, 200),
            Some(false),
            1_700_000_300,
        )
        .unwrap();
        assert_eq!(
            find(&conn, alice, book).unwrap(),
            Some(ReadingProgress {
                position: Some(0),
                total: Some(200),
                finished: false,
            }),
            "both at once"
        );
    }

    #[test]
    fn a_book_marked_read_before_it_was_opened_has_no_place() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let berserk = insert_series(&conn, "Berserk");
        let book = insert_book(&conn, berserk, "/books/Berserk v01.cbz");

        save(&conn, alice, book, None, Some(true), 1_700_000_000).unwrap();

        assert_eq!(
            find(&conn, alice, book).unwrap(),
            Some(ReadingProgress {
                position: None,
                total: None,
                finished: true,
            })
        );
        assert_eq!(last_read_at(&conn, alice, book), None);
    }

    #[test]
    fn a_series_progress_holds_only_this_users_books_of_that_series() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        let berserk = insert_series(&conn, "Berserk");
        let monster = insert_series(&conn, "Monster");
        let first = insert_book(&conn, berserk, "/books/Berserk v01.cbz");
        let second = insert_book(&conn, berserk, "/books/Berserk v02.cbz");
        let elsewhere = insert_book(&conn, monster, "/books/Monster v01.cbz");
        save(&conn, alice, first, place(9, 10), Some(true), 1).unwrap();
        save(&conn, alice, elsewhere, place(3, 10), None, 1).unwrap();
        save(&conn, bob, second, place(2, 10), None, 1).unwrap();

        let progress = of_series(&conn, alice, berserk).unwrap();

        assert_eq!(
            progress,
            HashMap::from([(
                first,
                ReadingProgress {
                    position: Some(9),
                    total: Some(10),
                    finished: true,
                }
            )])
        );
    }

    #[test]
    fn started_books_have_a_place_and_no_finish_and_the_latest_comes_first() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        let berserk = insert_series(&conn, "Berserk");
        let [earlier, later, finished, marked, bobs] = [1, 2, 3, 4, 5]
            .map(|volume| insert_book(&conn, berserk, &format!("/books/Berserk v{volume}.cbz")));
        save(&conn, alice, earlier, place(1, 10), None, 100).unwrap();
        save(&conn, alice, later, place(2, 10), None, 300).unwrap();
        save(&conn, alice, finished, place(9, 10), Some(true), 200).unwrap();
        // Marked read by hand and then unread: never opened.
        save(&conn, alice, marked, None, Some(true), 250).unwrap();
        save(&conn, alice, marked, None, Some(false), 260).unwrap();
        save(&conn, bob, bobs, place(4, 10), None, 400).unwrap();

        let started_books: Vec<i64> = started(&conn, alice)
            .unwrap()
            .into_iter()
            .map(|(book, _)| book)
            .collect();

        assert_eq!(started_books, [later, earlier]);
        assert_eq!(
            started(&conn, alice).unwrap()[0].1,
            ReadingProgress {
                position: Some(2),
                total: Some(10),
                finished: false,
            }
        );
    }

    #[test]
    fn finished_books_are_counted_per_library_for_this_user_only() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        conn.execute(
            "INSERT INTO library (library_name, library_type) VALUES ('Manga', 'comics'), \
             ('Other', 'comics'), ('Empty', 'comics')",
            [],
        )
        .unwrap();
        let (manga, other, empty) = (1, 2, 3);
        let berserk = insert_series(&conn, "Berserk");
        let monster = insert_series(&conn, "Monster");
        for (library, series) in [(manga, berserk), (other, berserk), (other, monster)] {
            conn.execute(
                "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                [library, series],
            )
            .unwrap();
        }
        let first = insert_book(&conn, berserk, "/books/Berserk v01.cbz");
        let second = insert_book(&conn, berserk, "/books/Berserk v02.cbz");
        let monster_book = insert_book(&conn, monster, "/books/Monster v01.cbz");
        save(&conn, alice, first, None, Some(true), 1).unwrap();
        save(&conn, alice, second, place(1, 10), None, 1).unwrap();
        save(&conn, alice, monster_book, None, Some(true), 1).unwrap();
        save(&conn, bob, second, None, Some(true), 1).unwrap();

        let alices = finished_per_library(&conn, alice).unwrap();

        assert_eq!(
            alices,
            HashMap::from([(manga, 1), (other, 2)]),
            "Berserk's finished book counts in both of its libraries; the unfinished one in none"
        );
        assert_eq!(alices.get(&empty), None);
        assert_eq!(
            finished_per_library(&conn, bob).unwrap(),
            HashMap::from([(manga, 1), (other, 1)])
        );
    }

    #[test]
    fn finished_books_are_counted_per_series_for_this_user_and_library_only() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        conn.execute(
            "INSERT INTO library (library_name, library_type) VALUES ('Manga', 'comics'), \
             ('Other', 'comics')",
            [],
        )
        .unwrap();
        let (manga, other) = (1, 2);
        let berserk = insert_series(&conn, "Berserk");
        let monster = insert_series(&conn, "Monster");
        for (library, series) in [(manga, berserk), (other, monster)] {
            conn.execute(
                "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                [library, series],
            )
            .unwrap();
        }
        let books: Vec<i64> = (1..=3)
            .map(|volume| insert_book(&conn, berserk, &format!("/books/Berserk v{volume}.cbz")))
            .collect();
        let elsewhere = insert_book(&conn, monster, "/books/Monster v01.cbz");
        save(&conn, alice, books[0], None, Some(true), 1).unwrap();
        save(&conn, alice, books[1], None, Some(true), 1).unwrap();
        save(&conn, alice, books[2], place(1, 10), None, 1).unwrap();
        save(&conn, alice, elsewhere, None, Some(true), 1).unwrap();
        save(&conn, bob, books[2], None, Some(true), 1).unwrap();

        assert_eq!(
            finished_per_series_in_library(&conn, alice, manga).unwrap(),
            HashMap::from([(berserk, 2)]),
            "neither the unfinished book, Monster in the other library, nor bob's"
        );
        assert_eq!(
            finished_per_series_in_library(&conn, bob, manga).unwrap(),
            HashMap::from([(berserk, 1)])
        );
    }

    #[test]
    fn a_place_reached_offline_is_stored_with_its_moment_on_a_new_row_and_on_one_only_marked() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let berserk = insert_series(&conn, "Berserk");
        let first = insert_book(&conn, berserk, "/books/Berserk v01.cbz");
        let second = insert_book(&conn, berserk, "/books/Berserk v02.cbz");

        save_reached_at(
            &conn,
            alice,
            first,
            Place {
                position: 7,
                total: 9,
            },
            None,
            500,
        )
        .unwrap();
        assert_eq!(
            find(&conn, alice, first).unwrap(),
            Some(ReadingProgress {
                position: Some(7),
                total: Some(9),
                finished: false,
            })
        );
        assert_eq!(last_read_at(&conn, alice, first), Some(500));

        save(&conn, alice, second, None, Some(true), 1_000).unwrap();
        save_reached_at(
            &conn,
            alice,
            second,
            Place {
                position: 2,
                total: 9,
            },
            None,
            400,
        )
        .unwrap();
        assert_eq!(
            find(&conn, alice, second).unwrap(),
            Some(ReadingProgress {
                position: Some(2),
                total: Some(9),
                finished: true,
            }),
            "a mark set by hand is no place read later"
        );
        assert_eq!(last_read_at(&conn, alice, second), Some(400));
    }

    #[test]
    fn the_started_books_go_by_when_their_place_was_reached_not_when_it_arrived() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let berserk = insert_series(&conn, "Berserk");
        let read_online = insert_book(&conn, berserk, "/books/Berserk v01.cbz");
        let read_offline = insert_book(&conn, berserk, "/books/Berserk v02.cbz");
        let order = |conn: &Connection| -> Vec<i64> {
            started(conn, alice)
                .unwrap()
                .into_iter()
                .map(|(book, _)| book)
                .collect()
        };

        save(&conn, alice, read_online, place(3, 9), None, 1_000).unwrap();
        save_reached_at(
            &conn,
            alice,
            read_offline,
            Place {
                position: 3,
                total: 9,
            },
            None,
            900,
        )
        .unwrap();
        assert_eq!(order(&conn), [read_online, read_offline]);

        save_reached_at(
            &conn,
            alice,
            read_offline,
            Place {
                position: 4,
                total: 9,
            },
            None,
            1_100,
        )
        .unwrap();
        assert_eq!(order(&conn), [read_offline, read_online]);
    }

    #[test]
    fn a_series_last_read_book_is_the_user_s_latest_place_there_never_a_mark_alone() {
        let conn = memory_connection();
        let alice = insert_user(&conn, "alice");
        let bob = insert_user(&conn, "bob");
        let berserk = insert_series(&conn, "Berserk");
        let monster = insert_series(&conn, "Monster");
        let first = insert_book(&conn, berserk, "/books/Berserk v01.cbz");
        let second = insert_book(&conn, berserk, "/books/Berserk v02.cbz");
        let elsewhere = insert_book(&conn, monster, "/books/Monster v01.cbz");
        let last = |conn: &Connection| last_read_in_series(conn, alice, berserk).unwrap();
        assert_eq!(last(&conn), None);

        save(&conn, alice, first, None, Some(true), 1_000).unwrap();
        assert_eq!(last(&conn), None, "a mark set by hand is no place");

        save(&conn, alice, second, place(3, 9), None, 1_000).unwrap();
        save(&conn, alice, first, place(8, 9), Some(true), 900).unwrap();
        assert_eq!(last(&conn), Some(second));

        save(&conn, alice, first, place(8, 9), None, 1_100).unwrap();
        save(&conn, bob, second, place(5, 9), None, 1_200).unwrap();
        save(&conn, alice, elsewhere, place(1, 9), None, 1_300).unwrap();
        assert_eq!(
            last(&conn),
            Some(first),
            "neither another user's place nor another series' counts"
        );
        assert_eq!(
            last_read_in_series(&conn, bob, berserk).unwrap(),
            Some(second)
        );
    }
}
