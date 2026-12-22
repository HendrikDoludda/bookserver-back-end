//! What the reading history's routes read and answer.

use serde::{Deserialize, Serialize};

use bookserver_core::time_spent::SentSession;

/// `POST /api/v1/reading_sessions`.
#[derive(Debug, Deserialize)]
pub struct ReadingSessions {
    pub sessions: Vec<ReadingSession>,
}

/// Time spent with the book `book_id`, as the app measured it.
#[derive(Debug, Deserialize)]
pub struct ReadingSession {
    pub book_id: i64,
    #[serde(flatten)]
    pub session: SentSession,
}

/// `GET /api/v1/account/statistics`' query string: `utc_offset`, in minutes, says what day it is
/// where the user is; every session and finish counts on the day of its own.
#[derive(Debug, Deserialize)]
pub struct StatisticsQuery {
    pub year: i32,
    pub utc_offset: i64,
}

/// A user's year in books. The lists hold one number per month, January first.
#[derive(Debug, PartialEq, Serialize)]
pub struct Statistics {
    pub year: i32,
    /// The first year anything is kept of; `None` while nothing is.
    pub first_year: Option<i32>,
    /// Books read or listened to the end; one read twice counts twice.
    pub books_finished: [i64; 12],
    pub series_completed: i64,
    pub reading_seconds: [i64; 12],
    pub listening_seconds: [i64; 12],
    /// Days in a row with a book, up to today — or yesterday, while today has none yet.
    pub current_streak: i64,
    /// The most days in a row ever, whatever the year.
    pub longest_streak: i64,
}
