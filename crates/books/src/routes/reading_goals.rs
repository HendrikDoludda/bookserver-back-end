//! Each user's reading goals: setting and removing one, and how far its current day, week, month
//! or year is, counted from the same history as their statistics.

use std::sync::Arc;

use crate::{
    data_models::goal_model::{Goal, GoalKind, GoalPeriod, GoalTarget, GoalsQuery},
    database_related_scripts::{
        db_reading_goals,
        db_reading_history::{self, SessionKind},
    },
};
use bookserver_core::{
    db::Database,
    error_types::AppErrors,
    time_spent::{checked_utc_offset, LocalDay},
};

const MOST_BOOKS: i64 = 9_999;
const MINUTES_PER_DAY: i64 = 24 * 60;

/// The user's goals, the shortest period first; 400 `invalid_request` for an impossible offset.
pub async fn goals(
    db: Arc<Database>,
    user_id: i64,
    query: GoalsQuery,
    now: i64,
) -> Result<Vec<Goal>, AppErrors> {
    let today = LocalDay::at(now, checked_utc_offset(query.utc_offset)?);
    db.read(move |conn| {
        let goals = db_reading_goals::all(conn, user_id)?;
        let finishes = db_reading_history::finishes(conn, user_id)?;
        let mut sessions = db_reading_history::sessions(conn, user_id, SessionKind::Reading)?;
        sessions.extend(db_reading_history::sessions(
            conn,
            user_id,
            SessionKind::Listening,
        )?);

        Ok(goals
            .into_iter()
            .map(|(period, GoalTarget { kind, target })| {
                let current = period.first_day(today);
                let counts = |day: LocalDay| period.first_day(day) == current;
                let done = match kind {
                    GoalKind::Books => finishes
                        .iter()
                        .filter(|&&(moment, offset)| counts(LocalDay::at(moment, offset)))
                        .count() as i64,
                    GoalKind::Time => {
                        let seconds: i64 = sessions
                            .iter()
                            .flat_map(|session| session.per_day())
                            .filter(|&(day, _)| counts(day))
                            .map(|(_, seconds)| seconds)
                            .sum();
                        seconds / 60
                    }
                };
                Goal {
                    period,
                    kind,
                    target,
                    done,
                }
            })
            .collect())
    })
    .await
}

/// Sets the user's goal for the period, replacing the one it had: 400 `invalid_request` for a
/// target outside 1 to 9999 books, or 1 minute to the longest such period's length.
pub async fn set_goal(
    db: Arc<Database>,
    user_id: i64,
    period: GoalPeriod,
    goal: GoalTarget,
) -> Result<(), AppErrors> {
    let most = match goal.kind {
        GoalKind::Books => MOST_BOOKS,
        GoalKind::Time => period.most_days() * MINUTES_PER_DAY,
    };
    if !(1..=most).contains(&goal.target) {
        return Err(AppErrors::InvalidRequest);
    }
    db.transact(move |conn| Ok(db_reading_goals::set(conn, user_id, period, goal)?))
        .await
}

/// Removes the user's goal for the period; one without a goal stays so.
pub async fn remove_goal(
    db: Arc<Database>,
    user_id: i64,
    period: GoalPeriod,
) -> Result<(), AppErrors> {
    db.transact(move |conn| Ok(db_reading_goals::remove(conn, user_id, period)?))
        .await
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{json, Value};

    use super::*;
    use crate::{
        book_models::BookFormat,
        test_support::{books_app, BooksDatabase},
    };
    use bookserver_core::{
        routes::email_helper::Mailer,
        test_support::{authorized, call, id_of, logged_in, TempDatabase},
        time_spent::TimeSpent,
    };

    // 2026-03-01 00:00 UTC, a Sunday.
    const MARCH: i64 = 1_772_323_200;
    const DAY: i64 = 86_400;

    /// A database with alice and bob signed in, and a comic and an audio book.
    fn shelf() -> (TempDatabase, [i64; 2], [i64; 2]) {
        let temp = TempDatabase::open();
        let users = ["alice", "bob"].map(|name| {
            logged_in(&temp, name, "member");
            id_of(&temp, name)
        });
        let books = temp
            .db
            .setup_new_transaction(|conn| {
                Ok([BookFormat::Cbz, BookFormat::Audio].map(|format| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path) \
                         VALUES ('Dune', 'Frank Herbert', ?1, 'en', '', '/' || ?1)",
                        [format.as_str()],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                }))
            })
            .unwrap();
        (temp, users, books)
    }

    fn read(temp: &TempDatabase, user: i64, book: i64, started_at: i64, seconds: i64) {
        let time = TimeSpent {
            started_at,
            seconds,
            utc_offset: 0,
        };
        temp.db
            .setup_new_transaction(|conn| {
                let id = format!("{book}-{started_at}");
                Ok(db_reading_history::add_session(
                    conn, user, book, &id, time,
                )?)
            })
            .unwrap();
    }

    fn finish(temp: &TempDatabase, user: i64, book: i64, moment: i64) {
        temp.db
            .setup_new_transaction(|conn| {
                Ok(db_reading_history::add_finish(
                    conn,
                    user,
                    book,
                    (moment, 0),
                )?)
            })
            .unwrap();
    }

    async fn set(temp: &TempDatabase, user: i64, period: GoalPeriod, kind: GoalKind, target: i64) {
        let goal = GoalTarget { kind, target };
        set_goal(temp.db.clone(), user, period, goal).await.unwrap();
    }

    /// What is done of each of the user's goals, the shortest period first.
    async fn done(temp: &TempDatabase, user: i64, now: i64) -> Vec<i64> {
        let query = GoalsQuery { utc_offset: 0 };
        let goals = goals(temp.db.clone(), user, query, now).await.unwrap();
        goals.iter().map(|goal| goal.done).collect()
    }

    #[tokio::test]
    async fn time_counts_reading_and_audiobooks_in_the_day_week_month_and_year_it_fell_in() {
        let (temp, [alice, bob], [comic, audio]) = shelf();
        for period in GoalPeriod::ALL {
            set(&temp, alice, period, GoalKind::Time, 60).await;
        }
        // Ten minutes on each side of Sunday's midnight, which starts March too.
        read(&temp, alice, comic, MARCH - 600, 1_200);
        read(&temp, alice, audio, MARCH + 3_600, 300);
        read(&temp, bob, comic, MARCH, 6_000);

        let hour = 3_600;
        assert_eq!(done(&temp, alice, MARCH - hour).await, [10, 25, 10, 25]);
        assert_eq!(done(&temp, alice, MARCH + hour).await, [15, 25, 15, 25]);
        // Monday, 2 March.
        assert_eq!(done(&temp, alice, MARCH + DAY).await, [0, 0, 15, 25]);
        // 31 March, then 1 April.
        assert_eq!(done(&temp, alice, MARCH + 30 * DAY).await, [0, 0, 15, 25]);
        assert_eq!(done(&temp, alice, MARCH + 31 * DAY).await, [0, 0, 0, 25]);
    }

    #[tokio::test]
    async fn new_year_starts_the_year_and_the_month_over_but_not_the_week() {
        let (temp, [alice, _], [comic, audio]) = shelf();
        for period in GoalPeriod::ALL {
            set(&temp, alice, period, GoalKind::Books, 5).await;
        }
        // 2027-01-01, a Friday.
        let new_year = MARCH + 306 * DAY;
        finish(&temp, alice, comic, new_year - 1);
        assert_eq!(done(&temp, alice, new_year - 1).await, [1, 1, 1, 1]);
        assert_eq!(done(&temp, alice, new_year).await, [0, 1, 0, 0]);

        finish(&temp, alice, audio, new_year);
        assert_eq!(done(&temp, alice, new_year).await, [1, 2, 1, 1]);
    }

    #[tokio::test]
    async fn minutes_are_whole_and_today_is_where_the_user_is() {
        let (temp, [alice, _], [comic, _]) = shelf();
        set(&temp, alice, GoalPeriod::Day, GoalKind::Time, 1).await;
        read(&temp, alice, comic, MARCH, 59);
        assert_eq!(done(&temp, alice, MARCH).await, [0]);
        read(&temp, alice, comic, MARCH + 60, 1);
        assert_eq!(done(&temp, alice, MARCH + 60).await, [1]);

        // In New York it is still February.
        let query = GoalsQuery { utc_offset: -300 };
        let there = goals(temp.db.clone(), alice, query, MARCH + 60).await;
        assert_eq!(there.unwrap()[0].done, 0);
    }

    #[tokio::test]
    async fn a_goal_keeps_to_its_limits() {
        let (temp, [alice, _], _) = shelf();
        for (period, kind, most) in [
            (GoalPeriod::Day, GoalKind::Books, 9_999),
            (GoalPeriod::Day, GoalKind::Time, 1_440),
            (GoalPeriod::Week, GoalKind::Time, 10_080),
            (GoalPeriod::Month, GoalKind::Time, 44_640),
            (GoalPeriod::Year, GoalKind::Time, 527_040),
        ] {
            for (target, fits) in [(0, false), (1, true), (most, true), (most + 1, false)] {
                let goal = GoalTarget { kind, target };
                let answer = set_goal(temp.db.clone(), alice, period, goal).await;
                assert_eq!(answer.is_ok(), fits, "{period:?} {kind:?} {target}");
            }
        }
    }

    #[tokio::test]
    async fn the_routes_set_replace_and_remove_only_the_callers_goals() {
        let (temp, [_, bob], _) = shelf();
        set(&temp, bob, GoalPeriod::Month, GoalKind::Books, 3).await;
        let app = books_app(temp.state(Mailer::Disabled));
        let send = async |method: &str, path: &str, body: Option<Value>| {
            let uri = format!("/api/v1/account/goals{path}");
            let request = authorized(method, &uri, "alice-session", body);
            let (status, _, body) = call(&app, request).await;
            let answer: Value = serde_json::from_slice(&body).unwrap_or_default();
            (status, answer)
        };
        let books = json!({ "kind": "books", "target": 2 });
        let time = json!({ "kind": "time", "target": 30 });
        for (path, body) in [("/month", &books), ("/day", &books), ("/day", &time)] {
            let (status, _) = send("PUT", path, Some(body.clone())).await;
            assert_eq!(status, StatusCode::NO_CONTENT);
        }
        let month = json!({ "period": "month", "kind": "books", "target": 2, "done": 0 });
        let day = json!({ "period": "day", "kind": "time", "target": 30, "done": 0 });
        let (status, answer) = send("GET", "?utc_offset=60", None).await;
        assert_eq!((status, answer), (StatusCode::OK, json!([day, month])));

        for (method, path, body) in [
            ("PUT", "/decade", Some(books.clone())),
            ("DELETE", "/decade", None),
            ("PUT", "/day", Some(json!({ "kind": "pages", "target": 2 }))),
            (
                "PUT",
                "/day",
                Some(json!({ "kind": "books", "target": 1.5 })),
            ),
            (
                "PUT",
                "/day",
                Some(json!({ "kind": "time", "target": 1_441 })),
            ),
            ("GET", "?utc_offset=9000", None),
            ("GET", "", None),
        ] {
            let (status, answer) = send(method, path, body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {path}");
            assert_eq!(answer["error"], "invalid_request");
        }

        for _ in 0..2 {
            let (status, _) = send("DELETE", "/month", None).await;
            assert_eq!(status, StatusCode::NO_CONTENT);
        }
        assert_eq!(send("GET", "?utc_offset=0", None).await.1, json!([day]));
        assert_eq!(done(&temp, bob, MARCH).await, [0], "bob keeps his goal");
    }
}
