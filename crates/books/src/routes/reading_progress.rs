//! A user's progress in a book: reading it, and storing a change to it.

use std::sync::Arc;

use crate::{
    book_models::{BookMetadata, Place, ReadingProgress},
    data_models::books_model::ProgressChange,
    database_related_scripts::{db_reading_history, db_reading_progress},
};
use bookserver_core::{db::Database, error_types::AppErrors, time_spent::checked_utc_offset};

/// The user's progress in the book — no place and unfinished while they have none; 404
/// `not_found` for a book that doesn't exist.
pub async fn progress_of(
    db: Arc<Database>,
    user_id: i64,
    book_id: i64,
) -> Result<ReadingProgress, AppErrors> {
    db.read(move |conn| {
        Database::get_entry_with_connection::<BookMetadata>(conn, book_id)?;
        Ok(db_reading_progress::find(conn, user_id, book_id)?.unwrap_or_default())
    })
    .await
}

/// Stores the change to the user's progress in the book, a place stamped with `now` — or with its
/// `read_at`, when it sends one, then only while no place reached later is stored — and answers
/// the progress as stored either way: 400 `invalid_request` for a change that changes nothing, a
/// place that isn't whole and inside its total, a `read_at` without a place or not after 1970, or
/// an impossible `utc_offset`; 404 `not_found` for a book that doesn't exist. A place that
/// finishes a book that wasn't, or was `restarted`, is kept in the reading history too.
pub async fn save_progress(
    db: Arc<Database>,
    user_id: i64,
    book_id: i64,
    change: ProgressChange,
    now: i64,
) -> Result<ReadingProgress, AppErrors> {
    let place = checked_place(change.position, change.total)?;
    let finished = change.finished;
    if place.is_none() && finished.is_none() {
        return Err(AppErrors::InvalidRequest);
    }
    let reached = checked_read_at(change.read_at, place, now)?;
    let utc_offset = checked_utc_offset(change.utc_offset)?;
    db.transact(move |conn| {
        // The foreign key would refuse the row as well, but as a 500.
        Database::get_entry_with_connection::<BookMetadata>(conn, book_id)?;
        if place.is_some() && finished == Some(true) {
            let moment = reached.map_or(now, |(_, read_at)| read_at);
            let was_finished = db_reading_progress::find(conn, user_id, book_id)?
                .is_some_and(|progress| progress.finished);
            // The same finish comes again when its first answer was lost, kept as of its arrival:
            // no earlier than the moment the app now sends.
            let counts = !was_finished
                || (change.restarted
                    && !db_reading_history::finished_since(conn, user_id, book_id, moment)?);
            if counts {
                db_reading_history::add_finish(conn, user_id, book_id, (moment, utc_offset))?;
            }
        }
        match reached {
            Some((place, read_at)) => db_reading_progress::save_reached_at(
                conn, user_id, book_id, place, finished, read_at,
            )?,
            None => db_reading_progress::save(conn, user_id, book_id, place, finished, now)?,
        }
        Ok(db_reading_progress::find(conn, user_id, book_id)?.unwrap_or_default())
    })
    .await
}

/// The place a change sends with its `read_at`, that moment no later than `now`: none for a change
/// without one; a `read_at` without a place, or at or before 1970, is refused.
fn checked_read_at(
    read_at: Option<i64>,
    place: Option<Place>,
    now: i64,
) -> Result<Option<(Place, i64)>, AppErrors> {
    match (read_at, place) {
        (None, _) => Ok(None),
        // A device's clock running ahead mustn't keep its place above the ones read after it.
        (Some(read_at), Some(place)) if read_at > 0 => Ok(Some((place, read_at.min(now)))),
        (Some(_), _) => Err(AppErrors::InvalidRequest),
    }
}

/// The place a change sends: none when it leaves both fields out, one when it sends both with the
/// position inside `0..total`; anything else is refused.
fn checked_place(
    position: Option<Option<i64>>,
    total: Option<Option<i64>>,
) -> Result<Option<Place>, AppErrors> {
    match (position, total) {
        (None, None) => Ok(None),
        (Some(Some(position)), Some(Some(total))) if (0..total).contains(&position) => {
            Ok(Some(Place { position, total }))
        }
        _ => Err(AppErrors::InvalidRequest),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookserver_core::{error_types::DatabaseError, test_support::TempDatabase};

    fn change(position: Option<Option<i64>>, total: Option<Option<i64>>) -> ProgressChange {
        ProgressChange {
            position,
            total,
            finished: None,
            read_at: None,
            utc_offset: 0,
            restarted: false,
        }
    }

    fn place(position: i64, total: i64) -> Place {
        Place { position, total }
    }

    #[test]
    fn a_moment_needs_a_place_and_a_time_after_1970_and_is_never_later_than_now() {
        let now = 1_700_000_000;
        assert_eq!(checked_read_at(None, None, now).unwrap(), None);
        assert_eq!(checked_read_at(None, Some(place(1, 2)), now).unwrap(), None);
        assert_eq!(
            checked_read_at(Some(1_600_000_000), Some(place(1, 2)), now).unwrap(),
            Some((place(1, 2), 1_600_000_000))
        );
        assert_eq!(
            checked_read_at(Some(now + 3600), Some(place(1, 2)), now).unwrap(),
            Some((place(1, 2), now)),
            "a moment ahead of the server's clock counts as now"
        );
        for (read_at, place) in [
            (Some(1_600_000_000), None),
            (Some(0), Some(place(1, 2))),
            (Some(-5), Some(place(1, 2))),
        ] {
            assert!(
                matches!(
                    checked_read_at(read_at, place, now),
                    Err(AppErrors::InvalidRequest)
                ),
                "{read_at:?} with {place:?}"
            );
        }
    }

    #[test]
    fn a_place_is_both_fields_with_the_position_inside_the_total() {
        assert_eq!(checked_place(None, None).unwrap(), None);
        assert_eq!(
            checked_place(Some(Some(0)), Some(Some(1))).unwrap(),
            Some(Place {
                position: 0,
                total: 1
            })
        );
        assert_eq!(
            checked_place(Some(Some(199)), Some(Some(200))).unwrap(),
            Some(Place {
                position: 199,
                total: 200
            })
        );
        for (position, total) in [
            (Some(Some(3)), None),
            (None, Some(Some(10))),
            (Some(None), Some(None)),
            (Some(None), Some(Some(10))),
            (Some(Some(10)), Some(Some(10))),
            (Some(Some(-1)), Some(Some(10))),
            (Some(Some(0)), Some(Some(0))),
        ] {
            assert!(
                matches!(
                    checked_place(position, total),
                    Err(AppErrors::InvalidRequest)
                ),
                "{position:?} of {total:?}"
            );
        }
    }

    /// A book of its own series, as the scanner stores one; answers its id.
    fn add_book(temp: &TempDatabase) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('Berserk')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, series) \
                     VALUES ('Berserk', 'Kentaro Miura', 'cbz', 'ja', '', '/b/v01.cbz', ?1)",
                    [series],
                )
                .unwrap();
                let book = conn.last_insert_rowid();
                bookserver_core::test_support::insert_user(conn, "alice");
                Ok(book)
            })
            .unwrap()
    }

    #[tokio::test]
    async fn a_saved_change_is_answered_and_read_back() {
        let temp = TempDatabase::open();
        let book = add_book(&temp);
        let alice = 1;

        let unread = progress_of(temp.db.clone(), alice, book).await.unwrap();
        assert_eq!(unread, ReadingProgress::default());

        let saved = save_progress(
            temp.db.clone(),
            alice,
            book,
            change(Some(Some(4)), Some(Some(200))),
            1_700_000_000,
        )
        .await
        .unwrap();
        let expected = ReadingProgress {
            position: Some(4),
            total: Some(200),
            finished: false,
        };
        assert_eq!(saved, expected);
        assert_eq!(
            progress_of(temp.db.clone(), alice, book).await.unwrap(),
            expected
        );

        let marked = save_progress(
            temp.db.clone(),
            alice,
            book,
            ProgressChange {
                finished: Some(true),
                ..change(None, None)
            },
            1_700_000_100,
        )
        .await
        .unwrap();
        assert_eq!(
            marked,
            ReadingProgress {
                finished: true,
                ..expected
            }
        );
    }

    #[tokio::test]
    async fn a_change_of_nothing_a_broken_place_or_an_unknown_book_is_refused() {
        let temp = TempDatabase::open();
        let book = add_book(&temp);
        let alice = 1;
        let save = |book_id, change| save_progress(temp.db.clone(), alice, book_id, change, 1);

        for refused in [
            change(None, None),
            change(Some(Some(3)), None),
            change(Some(Some(10)), Some(Some(10))),
            change(Some(None), Some(None)),
        ] {
            let result = save(book, refused).await;
            assert!(matches!(result, Err(AppErrors::InvalidRequest)));
        }
        let unknown = save(book + 1, change(Some(Some(0)), Some(Some(1)))).await;
        assert!(matches!(
            unknown,
            Err(AppErrors::Database(DatabaseError::EntryNotFound))
        ));
        assert!(matches!(
            progress_of(temp.db.clone(), alice, book + 1).await,
            Err(AppErrors::Database(DatabaseError::EntryNotFound))
        ));

        assert_eq!(
            progress_of(temp.db.clone(), alice, book).await.unwrap(),
            ReadingProgress::default(),
            "a refused change stores nothing"
        );
    }

    /// When the stored place was reached, as `last_read_at` holds it.
    fn stamp(temp: &TempDatabase, user_id: i64, book_id: i64) -> Option<i64> {
        temp.db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT last_read_at FROM reading_progress \
                         WHERE user_id = ?1 AND book_id = ?2",
                        [user_id, book_id],
                        |row| row.get(0),
                    )
                    .unwrap())
            })
            .unwrap()
    }

    fn reached(position: i64, finished: Option<bool>, read_at: i64) -> ProgressChange {
        ProgressChange {
            finished,
            read_at: Some(read_at),
            ..change(Some(Some(position)), Some(Some(200)))
        }
    }

    #[tokio::test]
    async fn a_place_with_its_moment_replaces_only_one_reached_before_it_and_the_answer_is_what_is_stored(
    ) {
        let temp = TempDatabase::open();
        let book = add_book(&temp);
        let alice = 1;
        let save = |change, now| save_progress(temp.db.clone(), alice, book, change, now);
        let read = |position, finished| ReadingProgress {
            position: Some(position),
            total: Some(200),
            finished,
        };
        save(change(Some(Some(4)), Some(Some(200))), 1_000)
            .await
            .unwrap();

        let older = save(reached(10, Some(true), 900), 2_000).await.unwrap();
        assert_eq!(
            older,
            read(4, false),
            "the place and the mark read later stay"
        );
        assert_eq!(stamp(&temp, alice, book), Some(1_000));

        let same = save(reached(8, None, 1_000), 2_000).await.unwrap();
        assert_eq!(
            same,
            read(8, false),
            "a moment equal to the stored one applies"
        );

        let newer = save(reached(12, Some(true), 1_500), 2_000).await.unwrap();
        assert_eq!(newer, read(12, true));
        assert_eq!(stamp(&temp, alice, book), Some(1_500));

        let ahead = save(reached(13, None, 9_000), 2_000).await.unwrap();
        assert_eq!(ahead, read(13, true));
        assert_eq!(
            stamp(&temp, alice, book),
            Some(2_000),
            "a moment ahead of the server's clock is stored as now"
        );
        let between = save(reached(14, None, 1_999), 3_000).await.unwrap();
        assert_eq!(
            between,
            read(13, true),
            "so it never outranks a place read after it"
        );

        let live = save(change(Some(Some(15)), Some(Some(200))), 2_500)
            .await
            .unwrap();
        assert_eq!(
            live,
            read(15, true),
            "a place reached just now always applies"
        );
        assert_eq!(stamp(&temp, alice, book), Some(2_500));
    }

    #[tokio::test]
    async fn a_moment_without_a_place_or_not_after_1970_is_refused_and_stores_nothing() {
        let temp = TempDatabase::open();
        let book = add_book(&temp);
        let alice = 1;

        for refused in [
            ProgressChange {
                finished: Some(true),
                read_at: Some(1_000),
                ..change(None, None)
            },
            reached(4, None, 0),
            reached(4, None, -1),
        ] {
            let result = save_progress(temp.db.clone(), alice, book, refused, 2_000).await;
            assert!(matches!(result, Err(AppErrors::InvalidRequest)));
        }
        assert_eq!(
            progress_of(temp.db.clone(), alice, book).await.unwrap(),
            ReadingProgress::default()
        );
    }
}
