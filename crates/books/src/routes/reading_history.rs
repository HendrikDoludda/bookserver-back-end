//! What a user read when: keeping the sessions their apps measured, and the statistics counted
//! from them and from the books they finished.

use std::{collections::BTreeSet, sync::Arc};

use crate::{
    data_models::statistics_model::{ReadingSession, Statistics, StatisticsQuery},
    database_related_scripts::db_reading_history::{self, Moment, SessionKind},
};
use bookserver_core::{
    db::Database,
    error_types::AppErrors,
    time_spent::{checked_utc_offset, seconds_per_month, LocalDay, MOST_SESSIONS},
};

/// Keeps the user's sessions, all of them or none: 400 `invalid_request` for more than
/// [`MOST_SESSIONS`], or one [`SentSession::checked`] refuses.
///
/// [`SentSession::checked`]: bookserver_core::time_spent::SentSession::checked
pub async fn keep_sessions(
    db: Arc<Database>,
    user_id: i64,
    sessions: Vec<ReadingSession>,
    now: i64,
) -> Result<(), AppErrors> {
    if sessions.len() > MOST_SESSIONS {
        return Err(AppErrors::InvalidRequest);
    }
    let checked = sessions
        .into_iter()
        .map(|one| Ok((one.session.checked(now)?, one)))
        .collect::<Result<Vec<_>, AppErrors>>()?;
    db.transact(move |conn| {
        for (time, one) in checked {
            db_reading_history::add_session(conn, user_id, one.book_id, &one.session.id, time)?;
        }
        Ok(())
    })
    .await
}

/// The user's statistics of the year asked for; 400 `invalid_request` for an impossible offset.
pub async fn statistics(
    db: Arc<Database>,
    user_id: i64,
    query: StatisticsQuery,
    now: i64,
) -> Result<Statistics, AppErrors> {
    let today = LocalDay::at(now, checked_utc_offset(query.utc_offset)?);
    let year = query.year;
    db.read(move |conn| {
        let reading = db_reading_history::sessions(conn, user_id, SessionKind::Reading)?;
        let listening = db_reading_history::sessions(conn, user_id, SessionKind::Listening)?;
        let finishes = db_reading_history::finishes(conn, user_id)?;
        let completions = db_reading_history::series_completions(conn, user_id)?;

        let days: BTreeSet<LocalDay> = reading
            .iter()
            .chain(&listening)
            .flat_map(|session| session.per_day())
            .map(|(day, _)| day)
            .collect();
        let first_day = finishes
            .iter()
            .copied()
            .map(day_of)
            .chain(days.first().copied())
            .min();
        let (current_streak, longest_streak) = streaks(&days, today);
        Ok(Statistics {
            year,
            first_year: first_day.map(|day| day.year_and_month().0),
            books_finished: per_month(&finishes, year),
            series_completed: per_month(&completions, year).iter().sum(),
            reading_seconds: seconds_per_month(reading, year),
            listening_seconds: seconds_per_month(listening, year),
            current_streak,
            longest_streak,
        })
    })
    .await
}

fn day_of((moment, utc_offset): Moment) -> LocalDay {
    LocalDay::at(moment, utc_offset)
}

/// How many of `moments` fall in each month of `year`.
fn per_month(moments: &[Moment], year: i32) -> [i64; 12] {
    let mut months = [0; 12];
    for moment in moments {
        let (of, month) = day_of(*moment).year_and_month();
        if of == year {
            months[month] += 1;
        }
    }
    months
}

/// The run of `days` that reaches today or yesterday, 0 without one, and the longest run.
fn streaks(days: &BTreeSet<LocalDay>, today: LocalDay) -> (i64, i64) {
    let (mut run, mut longest) = (0, 0);
    let mut last: Option<LocalDay> = None;
    for &day in days {
        run = match last {
            Some(before) if before.0 + 1 == day.0 => run + 1,
            _ => 1,
        };
        longest = longest.max(run);
        last = Some(day);
    }
    // The last day may lie after today for a user who has since flown west.
    let current = match last {
        Some(day) if day.0 + 1 >= today.0 => run,
        _ => 0,
    };
    (current, longest)
}

#[cfg(test)]
mod tests {
    use axum::{http::StatusCode, Router};
    use serde_json::{json, Value};

    use super::*;
    use crate::{
        data_models::books_model::ProgressChange,
        routes::reading_progress::save_progress,
        test_support::{books_app, BooksDatabase},
    };
    use bookserver_core::{
        routes::email_helper::Mailer,
        test_support::{authorized, call, id_of, logged_in, TempDatabase},
    };

    // 2026-03-01 00:00 UTC, a Sunday.
    const MARCH: i64 = 1_772_323_200;
    const DAY: i64 = 86_400;

    /// A database with alice signed in, and in one series a comic and an audio book.
    fn shelf() -> (TempDatabase, i64, [i64; 2]) {
        let temp = TempDatabase::open();
        logged_in(&temp, "alice", "member");
        let alice = id_of(&temp, "alice");
        let books = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('Dune')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                Ok(["cbz", "audio"].map(|format| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         series) VALUES ('Dune', 'Frank Herbert', ?1, 'en', '', '/' || ?1, ?2)",
                        rusqlite::params![format, series],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                }))
            })
            .unwrap();
        (temp, alice, books)
    }

    fn app(temp: &TempDatabase) -> Router {
        books_app(temp.state(Mailer::Disabled))
    }

    async fn send(
        app: &Router,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let request = authorized(method, uri, "alice-session", body);
        let (status, _, body) = call(app, request).await;
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    fn session(id: &str, book_id: i64, started_at: i64, seconds: i64) -> ReadingSession {
        serde_json::from_value(json!({
            "id": id, "book_id": book_id, "started_at": started_at, "seconds": seconds,
            "utc_offset": 60
        }))
        .unwrap()
    }

    async fn year(temp: &TempDatabase, user: i64, year: i32, now: i64) -> Statistics {
        let query = StatisticsQuery {
            year,
            utc_offset: 60,
        };
        statistics(temp.db.clone(), user, query, now).await.unwrap()
    }

    fn months(filled: &[(usize, i64)]) -> [i64; 12] {
        let mut months = [0; 12];
        for &(month, value) in filled {
            months[month] = value;
        }
        months
    }

    fn finish(read_at: Option<i64>) -> ProgressChange {
        ProgressChange {
            position: Some(Some(9)),
            total: Some(Some(10)),
            finished: Some(true),
            read_at,
            utc_offset: 60,
            restarted: false,
        }
    }

    fn mark(finished: bool) -> ProgressChange {
        ProgressChange {
            position: None,
            total: None,
            finished: Some(finished),
            read_at: None,
            utc_offset: 0,
            restarted: false,
        }
    }

    async fn save(temp: &TempDatabase, user: i64, book: i64, change: ProgressChange, now: i64) {
        save_progress(temp.db.clone(), user, book, change, now)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn sessions_count_once_by_the_books_format_and_outlive_the_book() {
        let (temp, alice, [comic, audio]) = shelf();
        let sent = || {
            vec![
                // From 23:50 to 00:10 in Berlin.
                session("a", comic, MARCH - 4_200, 1_200),
                session("b", audio, MARCH, 300),
                session("c", audio + 1, MARCH + 600, 60),
            ]
        };
        let now = MARCH + DAY;
        keep_sessions(temp.db.clone(), alice, sent(), now)
            .await
            .unwrap();
        keep_sessions(temp.db.clone(), alice, sent(), now)
            .await
            .unwrap();
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("DELETE FROM books", []).unwrap();
                Ok(())
            })
            .unwrap();

        let found = year(&temp, alice, 2026, now).await;
        assert_eq!(found.reading_seconds, months(&[(1, 600), (2, 660)]));
        assert_eq!(found.listening_seconds, months(&[(2, 300)]));
        assert_eq!(found.first_year, Some(2026));
        assert_eq!(year(&temp, alice, 2025, now).await.reading_seconds, [0; 12]);
        assert_eq!(year(&temp, alice + 1, 2026, now).await.first_year, None);
    }

    #[tokio::test]
    async fn a_streak_is_days_in_a_row_up_to_today_or_yesterday() {
        let (temp, alice, [comic, audio]) = shelf();
        let noon = |day: i64| MARCH + day * DAY + 12 * 3_600;
        // Five days, a gap, then two days: the second with an audio book alone.
        let days = [
            (0, comic),
            (1, comic),
            (2, comic),
            (3, comic),
            (4, comic),
            (6, comic),
        ];
        let mut sent: Vec<_> = days
            .iter()
            .map(|&(day, book)| session(&day.to_string(), book, noon(day), 60))
            .collect();
        sent.push(session("7", audio, noon(7), 60));
        keep_sessions(temp.db.clone(), alice, sent, noon(20))
            .await
            .unwrap();

        for (today, current) in [(6, 2), (7, 2), (8, 2), (9, 0)] {
            let found = year(&temp, alice, 2026, noon(today)).await;
            assert_eq!(
                (found.current_streak, found.longest_streak),
                (current, 5),
                "on day {today}"
            );
        }
        let none = year(&temp, alice + 1, 2026, noon(7)).await;
        assert_eq!((none.current_streak, none.longest_streak), (0, 0));
    }

    #[tokio::test]
    async fn a_finish_counts_when_read_to_the_end_and_again_when_read_again() {
        let (temp, alice, [comic, _]) = shelf();
        let finished = |of: Statistics| of.books_finished;

        save(&temp, alice, comic, mark(true), MARCH).await;
        assert_eq!(finished(year(&temp, alice, 2026, MARCH).await), [0; 12]);

        save(&temp, alice, comic, mark(false), MARCH).await;
        // In Berlin it is March already.
        save(&temp, alice, comic, finish(None), MARCH - 60).await;
        save(&temp, alice, comic, finish(None), MARCH).await;
        assert_eq!(
            finished(year(&temp, alice, 2026, MARCH).await),
            months(&[(2, 1)]),
            "the end shown again is no second reading"
        );

        save(&temp, alice, comic, mark(false), MARCH).await;
        save(&temp, alice, comic, finish(None), MARCH + 40 * DAY).await;
        assert_eq!(
            finished(year(&temp, alice, 2026, MARCH).await),
            months(&[(2, 1), (3, 1)])
        );
    }

    #[tokio::test]
    async fn a_re_read_made_offline_counts_once_however_often_it_is_sent() {
        let (temp, alice, [comic, _]) = shelf();
        save(&temp, alice, comic, finish(None), MARCH).await;
        let again = || ProgressChange {
            restarted: true,
            ..finish(Some(MARCH + DAY))
        };

        // It arrived the moment it was read, the answer was lost, and it is sent from the device.
        let live = ProgressChange {
            read_at: None,
            ..again()
        };
        save(&temp, alice, comic, live, MARCH + DAY + 2).await;
        save(&temp, alice, comic, again(), MARCH + 3 * DAY).await;
        save(&temp, alice, comic, again(), MARCH + 3 * DAY).await;

        let found = year(&temp, alice, 2026, MARCH + 3 * DAY).await;
        assert_eq!(found.books_finished, months(&[(2, 2)]));
    }

    #[tokio::test]
    async fn a_series_is_completed_in_the_year_its_last_book_was_read() {
        let (temp, alice, [comic, audio]) = shelf();
        save(&temp, alice, comic, finish(Some(MARCH - 100 * DAY)), MARCH).await;
        assert_eq!(year(&temp, alice, 2025, MARCH).await.series_completed, 0);

        save(&temp, alice, audio, finish(None), MARCH).await;
        assert_eq!(year(&temp, alice, 2026, MARCH).await.series_completed, 1);
        assert_eq!(year(&temp, alice, 2025, MARCH).await.series_completed, 0);

        save(&temp, alice, audio, mark(false), MARCH).await;
        assert_eq!(year(&temp, alice, 2026, MARCH).await.series_completed, 0);

        // The rest marked by hand completes it when the last one was read.
        save(&temp, alice, audio, mark(true), MARCH).await;
        assert_eq!(year(&temp, alice, 2026, MARCH).await.series_completed, 1);
    }

    #[tokio::test]
    async fn the_routes_keep_sessions_and_refuse_impossible_ones_whole() {
        let (temp, _, [comic, _]) = shelf();
        let app = app(&temp);
        let one = |id: &str, seconds: i64| {
            json!({ "id": id, "book_id": comic, "started_at": MARCH, "seconds": seconds,
                    "utc_offset": 0 })
        };
        let many: Vec<_> = (0..501).map(|n| one(&n.to_string(), 1)).collect();
        for refused in [json!([one("a", 60), one("b", 0)]), json!(many)] {
            let body = Some(json!({ "sessions": refused }));
            let (status, answer) = send(&app, "POST", "/api/v1/reading_sessions", body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(answer["error"], "invalid_request");
        }
        let uri = "/api/v1/account/statistics?year=2026&utc_offset=0";
        assert_eq!(
            send(&app, "GET", uri, None).await.1["first_year"],
            Value::Null
        );

        let body = Some(json!({ "sessions": [one("a", 60)] }));
        let (status, _) = send(&app, "POST", "/api/v1/reading_sessions", body).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, answer) = send(&app, "GET", uri, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(answer["reading_seconds"][2], 60);
        assert_eq!(answer["longest_streak"], 1);

        let uri = "/api/v1/account/statistics?year=2026&utc_offset=9000";
        assert_eq!(
            send(&app, "GET", uri, None).await.0,
            StatusCode::BAD_REQUEST
        );
        let uri = format!("/api/v1/books/{comic}/progress");
        let change = json!({ "position": 1, "total": 2, "utc_offset": 9000 });
        let (status, _) = send(&app, "PATCH", &uri, Some(change)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}
