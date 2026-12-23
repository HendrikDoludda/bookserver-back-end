//! A user's reading goals, as they are stored, asked for and answered.

use serde::{Deserialize, Serialize};

use bookserver_core::time_spent::LocalDay;

/// What a goal starts over with; a week starts on Monday.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalPeriod {
    Day,
    Week,
    Month,
    Year,
}

impl GoalPeriod {
    pub const ALL: [Self; 4] = [Self::Day, Self::Week, Self::Month, Self::Year];

    pub fn as_str(self) -> &'static str {
        match self {
            GoalPeriod::Day => "day",
            GoalPeriod::Week => "week",
            GoalPeriod::Month => "month",
            GoalPeriod::Year => "year",
        }
    }

    /// The period `name` names, as [`as_str`](Self::as_str) writes it.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|one| one.as_str() == name)
    }

    /// The first day of the period `day` is in: two days share it exactly when they share the
    /// period.
    pub fn first_day(self, day: LocalDay) -> LocalDay {
        match self {
            GoalPeriod::Day => day,
            GoalPeriod::Week => day.first_of_week(),
            GoalPeriod::Month => day.first_of_month(),
            GoalPeriod::Year => day.first_of_year(),
        }
    }

    /// The most days one has.
    pub fn most_days(self) -> i64 {
        match self {
            GoalPeriod::Day => 1,
            GoalPeriod::Week => 7,
            GoalPeriod::Month => 31,
            GoalPeriod::Year => 366,
        }
    }
}

/// What a goal counts: books finished, or minutes spent reading and with audio books.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalKind {
    Books,
    Time,
}

impl GoalKind {
    pub fn as_str(self) -> &'static str {
        match self {
            GoalKind::Books => "books",
            GoalKind::Time => "time",
        }
    }

    /// The kind `name` names, as [`as_str`](Self::as_str) writes it.
    pub fn from_name(name: &str) -> Option<Self> {
        [Self::Books, Self::Time]
            .into_iter()
            .find(|one| one.as_str() == name)
    }
}

/// `PUT /api/v1/account/goals/{period}`'s body: `target` books, or minutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct GoalTarget {
    pub kind: GoalKind,
    pub target: i64,
}

/// `GET /api/v1/account/goals`' query string: `utc_offset`, in minutes, says what day it is where
/// the user is.
#[derive(Debug, Deserialize)]
pub struct GoalsQuery {
    pub utc_offset: i64,
}

/// A goal and how much of it the current day, week, month or year has: `target` and `done` are
/// both books, or both whole minutes.
#[derive(Debug, PartialEq, Serialize)]
pub struct Goal {
    pub period: GoalPeriod,
    pub kind: GoalKind,
    pub target: i64,
    pub done: i64,
}
