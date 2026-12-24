//! Time users spent reading or listening, as their apps measured it: checking a session an app
//! sends, and which local days, months and years its seconds fall on. Books and music share it.

use jiff::{civil::Date, tz::TimeZone, Timestamp};
use serde::Deserialize;

use crate::error_types::AppErrors;

/// The most sessions one request brings.
pub const MOST_SESSIONS: usize = 500;

const DAY: i64 = 24 * 60 * 60;
const LONGEST_APP_ID: usize = 64;

/// A day where the user was, as the number of days since 1970-01-01.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalDay(pub i64);

impl LocalDay {
    /// The day it is at `moment`, in Unix seconds, `utc_offset` minutes east of UTC.
    pub fn at(moment: i64, utc_offset: i64) -> Self {
        LocalDay((moment + utc_offset * 60).div_euclid(DAY))
    }

    /// Its year, and its month counted from 0.
    pub fn year_and_month(self) -> (i32, usize) {
        let date = self.date();
        (i32::from(date.year()), date.month() as usize - 1)
    }

    /// The Monday of its week.
    pub fn first_of_week(self) -> Self {
        // Day 0, 1970-01-01, was a Thursday.
        LocalDay(self.0 - (self.0 + 3).rem_euclid(7))
    }

    pub fn first_of_month(self) -> Self {
        LocalDay(self.0 - i64::from(self.date().day() - 1))
    }

    pub fn first_of_year(self) -> Self {
        LocalDay(self.0 - i64::from(self.date().day_of_year() - 1))
    }

    fn date(self) -> Date {
        Timestamp::from_second(self.0.saturating_mul(DAY))
            .unwrap_or_default()
            .to_zoned(TimeZone::UTC)
            .date()
    }
}

/// `utc_offset` as an app sends it, in minutes: 400 `invalid_request` for one no place on Earth has.
pub fn checked_utc_offset(utc_offset: i64) -> Result<i64, AppErrors> {
    if (-12 * 60..=14 * 60).contains(&utc_offset) {
        Ok(utc_offset)
    } else {
        Err(AppErrors::InvalidRequest)
    }
}

/// A stretch of time without a pause: `seconds` from `started_at`, in Unix seconds, on a device
/// `utc_offset` minutes east of UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeSpent {
    pub started_at: i64,
    pub seconds: i64,
    pub utc_offset: i64,
}

impl TimeSpent {
    /// Its seconds on each local day it touches.
    pub fn per_day(self) -> impl Iterator<Item = (LocalDay, i64)> {
        let start = self.started_at + self.utc_offset * 60;
        let end = start + self.seconds;
        (start.div_euclid(DAY)..=(end - 1).div_euclid(DAY)).map(move |day| {
            let seconds = end.min((day + 1) * DAY) - start.max(day * DAY);
            (LocalDay(day), seconds)
        })
    }
}

/// The seconds of `sessions` that fall in each month of `year`.
pub fn seconds_per_month(sessions: impl IntoIterator<Item = TimeSpent>, year: i32) -> [i64; 12] {
    let mut months = [0; 12];
    for (day, seconds) in sessions.into_iter().flat_map(TimeSpent::per_day) {
        let (of, month) = day.year_and_month();
        if of == year {
            months[month] += seconds;
        }
    }
    months
}

/// A session as an app sends it, `id` its own name for it.
#[derive(Debug, Clone, Deserialize)]
pub struct SentSession {
    pub id: String,
    pub started_at: i64,
    pub seconds: i64,
    pub utc_offset: i64,
}

impl SentSession {
    /// The time it counts, one that would end after `now` moved back to end then: 400
    /// `invalid_request` for less than a second or more than a day, a start at or before 1970, an
    /// id that is empty or too long, or an impossible offset.
    pub fn checked(&self, now: i64) -> Result<TimeSpent, AppErrors> {
        if !(1..=DAY).contains(&self.seconds)
            || self.started_at <= 0
            || !(1..=LONGEST_APP_ID).contains(&self.id.len())
        {
            return Err(AppErrors::InvalidRequest);
        }
        Ok(TimeSpent {
            // A device's clock a little ahead mustn't lose the session.
            started_at: self.started_at.min(now - self.seconds),
            seconds: self.seconds,
            utc_offset: checked_utc_offset(self.utc_offset)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-03-01 00:00 UTC.
    const MARCH: i64 = 1_772_323_200;

    fn spent(started_at: i64, seconds: i64, utc_offset: i64) -> TimeSpent {
        TimeSpent {
            started_at,
            seconds,
            utc_offset,
        }
    }

    #[test]
    fn a_session_is_split_at_local_midnight_and_every_second_is_kept() {
        let days: Vec<_> = spent(MARCH - 600, 1_500, 0).per_day().collect();
        let march = LocalDay::at(MARCH, 0);
        assert_eq!(days, [(LocalDay(march.0 - 1), 600), (march, 900)]);

        // In Berlin the same moment is an hour past midnight.
        let berlin: Vec<_> = spent(MARCH - 600, 1_500, 60).per_day().collect();
        assert_eq!(berlin, [(march, 1_500)]);

        let up_to_midnight: Vec<_> = spent(MARCH - 600, 600, 0).per_day().collect();
        assert_eq!(up_to_midnight, [(LocalDay(march.0 - 1), 600)]);

        let whole_day: Vec<_> = spent(MARCH - 1, DAY, 0).per_day().collect();
        assert_eq!(whole_day, [(LocalDay(march.0 - 1), 1), (march, DAY - 1)]);
    }

    #[test]
    fn months_follow_each_sessions_own_offset_across_a_clock_change() {
        // Berlin's clocks went from +60 to +120 on 2026-03-29.
        let april = MARCH + 31 * DAY;
        let sessions = [
            spent(MARCH - 3_600, 1_800, 60),
            spent(april - 7_200, 1_800, 120),
            spent(april - 7_200, 1_800, 60),
        ];
        let months = seconds_per_month(sessions, 2026);
        assert_eq!(months[1], 0);
        assert_eq!(months[2], 3_600);
        assert_eq!(months[3], 1_800);
        assert_eq!(seconds_per_month(sessions, 2025), [0; 12]);
    }

    #[test]
    fn a_year_ends_with_its_local_new_years_eve() {
        // 2026-01-01 00:00 UTC, in New York still 19:00 the evening before.
        let new_year = MARCH - 59 * DAY;
        assert_eq!(LocalDay::at(new_year, 0).year_and_month(), (2026, 0));
        assert_eq!(LocalDay::at(new_year, -300).year_and_month(), (2025, 11));
    }

    #[test]
    fn weeks_start_on_monday_months_and_years_on_their_first() {
        let sunday = LocalDay::at(MARCH, 0);
        let monday = LocalDay(sunday.0 + 1);
        assert_eq!(sunday.first_of_week(), LocalDay(sunday.0 - 6));
        assert_eq!(monday.first_of_week(), monday);
        assert_eq!(LocalDay(sunday.0 + 7).first_of_week(), monday);
        // 1969-12-29, the Monday before day 0.
        assert_eq!(LocalDay(-1).first_of_week(), LocalDay(-3));

        assert_eq!(sunday.first_of_month(), sunday);
        assert_eq!(LocalDay(sunday.0 + 30).first_of_month(), sunday);
        assert_eq!(
            LocalDay(sunday.0 - 1).first_of_month(),
            LocalDay(sunday.0 - 28)
        );

        let new_year = LocalDay(sunday.0 - 59);
        assert_eq!(sunday.first_of_year(), new_year);
        assert_eq!(new_year.first_of_year(), new_year);
        assert_eq!(
            LocalDay(new_year.0 - 1).first_of_year(),
            LocalDay(new_year.0 - 365)
        );
    }

    #[test]
    fn a_sent_session_is_checked_and_one_past_now_ends_now() {
        let sent = SentSession {
            id: "a".to_string(),
            started_at: MARCH,
            seconds: 60,
            utc_offset: 60,
        };
        let now = MARCH + 30;
        assert_eq!(sent.checked(now).unwrap(), spent(MARCH - 30, 60, 60));
        assert_eq!(sent.checked(MARCH + 60).unwrap(), spent(MARCH, 60, 60));

        for refused in [
            SentSession {
                seconds: 0,
                ..sent.clone()
            },
            SentSession {
                seconds: DAY + 1,
                ..sent.clone()
            },
            SentSession {
                started_at: 0,
                ..sent.clone()
            },
            SentSession {
                id: String::new(),
                ..sent.clone()
            },
            SentSession {
                id: "a".repeat(65),
                ..sent.clone()
            },
            SentSession {
                utc_offset: 14 * 60 + 1,
                ..sent.clone()
            },
            SentSession {
                utc_offset: i64::MIN,
                ..sent.clone()
            },
        ] {
            assert!(
                matches!(refused.checked(now), Err(AppErrors::InvalidRequest)),
                "{refused:?}"
            );
        }
    }
}
