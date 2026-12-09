# Reading statistics

State: not started

Each user's own statistics: books finished per month and year, series completed, reading streaks
and time spent reading. Read state keeps only each book's latest place, so the server keeps a
history beside it, empty at first and filled by reading from the version that ships it.

## Build
- [ ] 1.5 h · Migration: `finished_books` — `user_id` (foreign key to `users`, `ON DELETE CASCADE`), `book_id` (foreign key to `books`, `ON DELETE SET NULL`, so a volume leaving the catalog keeps what was read), `finished_at` — and `reading_sessions` — `user_id` and `book_id` the same way, `started_at`, `seconds` — with an index per lookup; nothing filled in from read state [DB]
- [ ] 2 h · Saving progress ([02](02-read-state.md)) adds a `finished_books` row when it marks finished, with a place, a book that wasn't — reading to the end, a re-read again each time; a mark by hand, `finished` without a place, adds none. At its `read_at` when it sends one (offline reading, [39](39-offline-download.md)), else now [BE]
- [ ] 2.5 h · `POST /api/v1/reading_sessions` for the calling user: a list of sessions — book, start and seconds; refused: a start in the future, a session running past now, more than 24 hours, an unknown book [BE]
- [ ] 3 h · `GET /api/v1/account/statistics?year=&utc_offset=` — the calling user's own, days and months by the app's UTC offset in minutes: books finished per month and in total; series completed — every book finished in read state, counted in the year of its last finish by reading; current and longest streak — days in a row with a session; reading time per month [BE]
- [ ] 4 h · The readers measure active reading time — from a page on screen, paused while the app is in the background or after 5 minutes without a move, the idle minutes not counted — and send it as sessions when the reader closes [FE]
- [ ] 2 h · Sessions read offline wait on the device and go out with the next connection, as offline progress does ([39](39-offline-download.md)) [FE]
- [ ] 4 h · A Statistics screen: a year picker, books finished per month as bars, the year's totals, series completed, streaks and reading time [FE]
- [ ] 0.5 h · "Statistics" in the user menu, beside Settings (`user_menu.dart`) [FE]
- [ ] 0.5 h · Texts for the screen and the menu entry, English and German [BE]
- [ ] 1 h · Check by hand: a book read to its end counts in this month, one marked read by hand doesn't, a re-read counts again; reading time grows while reading, not while the app is in the background or left 5 minutes untouched; a session read offline arrives after reconnecting; a streak counts consecutive days; a volume removed from the catalog still counts
