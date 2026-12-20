//! A user's plan to read: the series on it, and putting one on or taking one off.

use std::sync::Arc;

use crate::{
    book_models::BookSeriesMetadata, data_models::books_model::FoundSeries,
    database_related_scripts::db_plan_to_read, routes::browse,
};
use bookserver_core::{db::Database, error_types::AppErrors, models::WithId};

/// The series on `user_id`'s plan that are in a library, the last added first, each as a search
/// finds it.
pub async fn planned_series(
    db: Arc<Database>,
    user_id: i64,
) -> Result<Vec<WithId<FoundSeries>>, AppErrors> {
    db.read(move |conn| {
        let ids = db_plan_to_read::planned_in_libraries(conn, user_id)?;
        let series = Database::get_entries_batch_with_connection::<BookSeriesMetadata>(conn, &ids)?;
        Ok(browse::found_series(conn, user_id, series)?)
    })
    .await
}

/// Puts the series on `user_id`'s plan, added at `now` unless it is on it already; 404
/// `not_found` for a series that doesn't exist.
pub async fn plan(
    db: Arc<Database>,
    user_id: i64,
    series_id: i64,
    now: i64,
) -> Result<(), AppErrors> {
    db.transact(move |conn| {
        // The foreign key would refuse the row as well, but as a 500.
        Database::get_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
        db_plan_to_read::add(conn, user_id, series_id, now)?;
        Ok(())
    })
    .await
}

/// Takes the series off `user_id`'s plan, if it is on it; 404 `not_found` for a series that
/// doesn't exist.
pub async fn unplan(db: Arc<Database>, user_id: i64, series_id: i64) -> Result<(), AppErrors> {
    db.transact(move |conn| {
        Database::get_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
        db_plan_to_read::remove(conn, user_id, series_id)?;
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;
    use bookserver_core::{
        error_types::DatabaseError,
        test_support::{insert_user, TempDatabase},
    };

    struct Shelf {
        alice: i64,
        bob: i64,
        berserk: i64,
        monster: i64,
        loose: i64,
    }

    /// Alice and Bob, Berserk and Monster in the library Manga — Berserk with two books, one of
    /// which Alice finished, and a score of 90 — and Loose in no library.
    fn shelf(temp: &TempDatabase) -> Shelf {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Manga', 'manga')",
                    [],
                )
                .unwrap();
                let manga = conn.last_insert_rowid();
                let series = |name: &str, library: Option<i64>| {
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
                };
                let berserk = series("Berserk", Some(manga));
                let monster = series("Monster", Some(manga));
                let loose = series("Loose", None);
                let alice = insert_user(conn, "alice");
                let bob = insert_user(conn, "bob");
                let book = |path: &str| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         series) VALUES ('Berserk', 'Kentaro Miura', 'cbz', 'ja', '', ?1, ?2)",
                        rusqlite::params![path, berserk],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                let finished = book("/books/Berserk v01.cbz");
                book("/books/Berserk v02.cbz");
                conn.execute(
                    "INSERT INTO reading_progress (user_id, book_id, finished) VALUES (?1, ?2, 1)",
                    [alice, finished],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO series_metadata_sources \
                     (series_id, provider, external_id, matched_at, matched_by, score) \
                     VALUES (?1, 'anilist', '1', 0, 'auto', 90)",
                    [berserk],
                )
                .unwrap();
                Ok(Shelf {
                    alice,
                    bob,
                    berserk,
                    monster,
                    loose,
                })
            })
            .unwrap()
    }

    fn listed(answer: &[WithId<FoundSeries>]) -> Vec<i64> {
        answer.iter().map(|one| one.id).collect()
    }

    fn count(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM plan_to_read", [], |row| row.get(0))
            .unwrap()
    }

    #[tokio::test]
    async fn planned_series_are_listed_last_added_first_as_a_search_finds_them() {
        let temp = TempDatabase::open();
        let shelf = shelf(&temp);
        plan(temp.db.clone(), shelf.alice, shelf.berserk, 100)
            .await
            .unwrap();
        plan(temp.db.clone(), shelf.alice, shelf.monster, 200)
            .await
            .unwrap();
        plan(temp.db.clone(), shelf.alice, shelf.loose, 300)
            .await
            .unwrap();

        let answer = planned_series(temp.db.clone(), shelf.alice).await.unwrap();

        assert_eq!(
            listed(&answer),
            [shelf.monster, shelf.berserk],
            "a series in no library isn't listed"
        );
        let berserk = &answer[1].data;
        assert_eq!(berserk.series.name, "Berserk");
        assert_eq!(berserk.series.book_count, 2);
        assert_eq!(berserk.series.finished_count, 1);
        assert_eq!(berserk.series.score, Some(90));
        assert_eq!(berserk.series.initial, 'B');
        assert!(berserk.series.planned);
        assert_eq!(berserk.library_ids, [1]);
    }

    #[tokio::test]
    async fn a_plan_is_the_users_own() {
        let temp = TempDatabase::open();
        let shelf = shelf(&temp);
        plan(temp.db.clone(), shelf.alice, shelf.berserk, 100)
            .await
            .unwrap();

        assert_eq!(
            listed(&planned_series(temp.db.clone(), shelf.bob).await.unwrap()),
            Vec::<i64>::new()
        );
        unplan(temp.db.clone(), shelf.bob, shelf.berserk)
            .await
            .unwrap();
        assert_eq!(
            listed(&planned_series(temp.db.clone(), shelf.alice).await.unwrap()),
            [shelf.berserk],
            "bob's removal leaves alice's plan"
        );
    }

    #[tokio::test]
    async fn planning_twice_keeps_one_entry_and_removing_twice_is_fine() {
        let temp = TempDatabase::open();
        let shelf = shelf(&temp);

        for now in [100, 200] {
            plan(temp.db.clone(), shelf.alice, shelf.berserk, now)
                .await
                .unwrap();
        }
        assert_eq!(temp.db.read_now(|conn| Ok(count(conn))).unwrap(), 1);

        for _ in 0..2 {
            unplan(temp.db.clone(), shelf.alice, shelf.berserk)
                .await
                .unwrap();
        }
        assert_eq!(temp.db.read_now(|conn| Ok(count(conn))).unwrap(), 0);
    }

    #[tokio::test]
    async fn a_series_that_does_not_exist_is_not_found_either_way() {
        let temp = TempDatabase::open();
        let shelf = shelf(&temp);
        let unknown = shelf.loose + 100;

        let planned = plan(temp.db.clone(), shelf.alice, unknown, 100).await;
        let unplanned = unplan(temp.db.clone(), shelf.alice, unknown).await;

        for answer in [planned, unplanned] {
            assert!(
                matches!(
                    answer,
                    Err(AppErrors::Database(DatabaseError::EntryNotFound))
                ),
                "{answer:?}"
            );
        }
        assert_eq!(temp.db.read_now(|conn| Ok(count(conn))).unwrap(), 0);
    }
}
