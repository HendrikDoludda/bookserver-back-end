//! Each user's own score for a series: setting it, taking it off, and the scores a series shows.

use std::{ops::RangeInclusive, sync::Arc};

use rusqlite::Connection;

use crate::{
    book_errors::ScoreError, book_models::BookSeriesMetadata,
    data_models::books_model::SeriesScores, database_related_scripts::db_series_scores,
};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError},
};

const SCORES: RangeInclusive<i64> = 1..=10;

/// The series' scores as `user_id` sees them: their own, and every user's averaged with how many
/// scored it.
pub(crate) fn scores_of(
    conn: &Connection,
    user_id: i64,
    series_id: i64,
) -> Result<SeriesScores, DatabaseError> {
    let (average_score, score_count) = db_series_scores::average(conn, series_id)?;
    Ok(SeriesScores {
        my_score: db_series_scores::own(conn, user_id, series_id)?,
        average_score,
        score_count,
    })
}

/// Gives the series `user_id`'s `score`, replacing any they gave before, and answers its scores:
/// 400 `invalid_score` for one outside 1 to 10, 404 `not_found` for a series that doesn't exist.
pub async fn set_score(
    db: Arc<Database>,
    user_id: i64,
    series_id: i64,
    score: i64,
) -> Result<SeriesScores, AppErrors> {
    if !SCORES.contains(&score) {
        return Err(ScoreError::InvalidScore.into());
    }
    db.transact(move |conn| {
        // The foreign key would refuse the row as well, but as a 500.
        Database::get_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
        db_series_scores::set(conn, user_id, series_id, score)?;
        Ok(scores_of(conn, user_id, series_id)?)
    })
    .await
}

/// Takes `user_id`'s score off the series, if they gave it one, and answers its scores; 404
/// `not_found` for a series that doesn't exist.
pub async fn remove_score(
    db: Arc<Database>,
    user_id: i64,
    series_id: i64,
) -> Result<SeriesScores, AppErrors> {
    db.transact(move |conn| {
        Database::get_entry_with_connection::<BookSeriesMetadata>(conn, series_id)?;
        db_series_scores::remove(conn, user_id, series_id)?;
        Ok(scores_of(conn, user_id, series_id)?)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookserver_core::test_support::{insert_user, module_error, TempDatabase};

    struct Shelf {
        alice: i64,
        bob: i64,
        berserk: i64,
        monster: i64,
    }

    /// Alice and Bob, and the series Berserk and Monster, in no library.
    fn shelf(temp: &TempDatabase) -> Shelf {
        temp.db
            .setup_new_transaction(|conn| {
                let series = |name: &str| {
                    conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                        .unwrap();
                    conn.last_insert_rowid()
                };
                Ok(Shelf {
                    berserk: series("Berserk"),
                    monster: series("Monster"),
                    alice: insert_user(conn, "alice"),
                    bob: insert_user(conn, "bob"),
                })
            })
            .unwrap()
    }

    fn scores(my_score: Option<i64>, average_score: Option<f64>, score_count: i64) -> SeriesScores {
        SeriesScores {
            my_score,
            average_score,
            score_count,
        }
    }

    fn stored(temp: &TempDatabase) -> i64 {
        temp.db
            .read_now(|conn| {
                Ok(conn
                    .query_row("SELECT COUNT(*) FROM series_scores", [], |row| row.get(0))
                    .unwrap())
            })
            .unwrap()
    }

    #[tokio::test]
    async fn each_user_sees_their_own_score_and_the_average_of_everyones() {
        let temp = TempDatabase::open();
        let shelf = shelf(&temp);

        assert_eq!(
            set_score(temp.db.clone(), shelf.alice, shelf.berserk, 8)
                .await
                .unwrap(),
            scores(Some(8), Some(8.0), 1)
        );
        assert_eq!(
            set_score(temp.db.clone(), shelf.bob, shelf.berserk, 7)
                .await
                .unwrap(),
            scores(Some(7), Some(7.5), 2)
        );
        assert_eq!(
            temp.db
                .read_now(|conn| Ok(scores_of(conn, shelf.alice, shelf.berserk)?))
                .unwrap(),
            scores(Some(8), Some(7.5), 2)
        );
        assert_eq!(
            temp.db
                .read_now(|conn| Ok(scores_of(conn, shelf.alice, shelf.monster)?))
                .unwrap(),
            scores(None, None, 0),
            "another series' scores don't count"
        );
    }

    #[tokio::test]
    async fn a_score_set_again_replaces_the_first_and_removing_it_twice_is_fine() {
        let temp = TempDatabase::open();
        let shelf = shelf(&temp);
        set_score(temp.db.clone(), shelf.bob, shelf.berserk, 4)
            .await
            .unwrap();
        set_score(temp.db.clone(), shelf.alice, shelf.berserk, 2)
            .await
            .unwrap();

        assert_eq!(
            set_score(temp.db.clone(), shelf.alice, shelf.berserk, 10)
                .await
                .unwrap(),
            scores(Some(10), Some(7.0), 2)
        );
        for _ in 0..2 {
            assert_eq!(
                remove_score(temp.db.clone(), shelf.alice, shelf.berserk)
                    .await
                    .unwrap(),
                scores(None, Some(4.0), 1),
                "bob's score stays"
            );
        }
        assert_eq!(stored(&temp), 1);
    }

    #[tokio::test]
    async fn a_score_outside_1_to_10_is_refused_and_nothing_changes() {
        let temp = TempDatabase::open();
        let shelf = shelf(&temp);
        set_score(temp.db.clone(), shelf.alice, shelf.berserk, 6)
            .await
            .unwrap();

        for score in [0, 11, -1, i64::MAX] {
            let answer = set_score(temp.db.clone(), shelf.alice, shelf.berserk, score).await;
            assert!(
                matches!(
                    module_error::<ScoreError>(&answer),
                    Some(ScoreError::InvalidScore)
                ),
                "{score}: {answer:?}"
            );
        }
        assert_eq!(
            temp.db
                .read_now(|conn| Ok(scores_of(conn, shelf.alice, shelf.berserk)?))
                .unwrap(),
            scores(Some(6), Some(6.0), 1)
        );
    }

    #[tokio::test]
    async fn a_series_that_does_not_exist_is_not_found_either_way() {
        let temp = TempDatabase::open();
        let shelf = shelf(&temp);
        let unknown = shelf.monster + 100;

        let set = set_score(temp.db.clone(), shelf.alice, unknown, 5).await;
        let removed = remove_score(temp.db.clone(), shelf.alice, unknown).await;

        for answer in [set, removed] {
            assert!(
                matches!(
                    answer,
                    Err(AppErrors::Database(DatabaseError::EntryNotFound))
                ),
                "{answer:?}"
            );
        }
        assert_eq!(stored(&temp), 0);
    }
}
