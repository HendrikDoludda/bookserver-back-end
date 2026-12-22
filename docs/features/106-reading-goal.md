# Reading goal

State: blocked

**Blocked:** counts [105](105-reading-statistics.md)'s finished books and reading time, whose
history comes first.

A user sets standing goals — one per day, week, month and year, each in books or in time spent
reading and with audiobooks, never music — and the Statistics screen shows how far the current day, week, month and year are.

## Build
- [ ] 0.5 h · Migration: `reading_goals` — `user_id` (foreign key to `users`, `ON DELETE CASCADE`), `period` (`day`, `week`, `month` or `year`), `kind` (`books` or `time`), `target` (books, or minutes), keyed by user and period [DB]
- [ ] 2.5 h · `GET /api/v1/account/goals?utc_offset=` — each of the calling user's goals and how far its current period is: books finished, or minutes read and listened to audiobooks, counted as [105](105-reading-statistics.md) counts them; weeks start on Monday — and `PUT` / `DELETE /account/goals/{period}`; a books target from 1 to 9999, a time target from 1 minute to the period's length, a month as 31 days and a year as 366 [BE]
- [ ] 3 h · Goals on the Statistics screen: set, change or remove the goal of each period — books, or hours and minutes — and a bar for each: done out of the target in today, this week, this month and this year [FE]
- [ ] 0.5 h · Texts for the goals, English and German [BE]
- [ ] 0.5 h · Check by hand: a daily time goal and a monthly books goal set at once; reading moves the daily bar, a finished book the monthly one; the next day the daily bar starts at zero, the monthly one keeps its count; a goal removed
