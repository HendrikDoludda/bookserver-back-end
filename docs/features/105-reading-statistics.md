# Reading and listening statistics

State: in progress

Each user's own statistics: books finished per month and year, series completed, reading streaks,
and time spent reading, with audiobooks and with music. Read state keeps only each book's latest
place, so the server keeps a history beside it, empty at first and filled from the version that
ships it.

## Build
- [x] 1.5 h · Migration: `finished_books` — `user_id` (foreign key to `users`, `ON DELETE CASCADE`), `book_id` (foreign key to `books`, `ON DELETE SET NULL`, so a volume leaving the catalog keeps what was read), `finished_at`, `utc_offset`, unique per user, book and time — and `reading_sessions` — `user_id` and `book_id` the same way, the app's own id for it, unique per user, `kind` (`reading` or `listening`), `started_at`, `seconds`, `utc_offset` — with an index per lookup; nothing filled in from read state [DB]
- [x] ? h · Music's migration: `music_listening_sessions`, as `reading_sessions` with a track [DB]
- [x] 2 h · Saving progress (read state) adds a `finished_books` row when it marks finished, with a place, a book that wasn't — or one the app says was `restarted`, as a re-read made offline arrives in one message; a mark by hand, `finished` without a place, adds none. At its `read_at` when it sends one, else now; with the app's `utc_offset`, UTC without one [BE]
- [x] ? h · A session split at local midnight into seconds per day, in the core for both modules [BE]
- [x] 2.5 h · `POST /api/v1/reading_sessions` for the calling user: at most 500 sessions — id, book, start, seconds and UTC offset —, `kind` taken from the book's format; one sent twice counts once, one running past now is moved back to end now, an unknown book leaves its time without a book; refused: less than 1 second or more than 24 hours [BE]
- [x] ? h · `POST /api/v1/music/listening_sessions`, the same with tracks, and `GET /api/v1/music/statistics?year=`: music time per month [BE]
- [x] 3 h · `GET /api/v1/account/statistics?year=&utc_offset=` — the calling user's own, days and months by the offset stored with each row, the query's saying what today is: books finished per month and in total, audiobooks among them; series completed — every book finished in read state, counted in the year of its last finish by reading; current and longest streak — days in a row with a session of a book; reading and audiobook time per month [BE]
- [x] 4 h · The readers measure active reading time — from a page on screen, paused while the app is in the background or after 5 minutes without a move, the idle minutes not counted [FE]
- [x] ? h · The player measures listening while it plays, in the background too, in real time at any speed: a book's as audiobook time, a queue's as music [FE]
- [x] 2 h · Sessions end at every pause and after 10 minutes at the latest, wait on the device, and go out at once or with the next connection [FE]
- [x] ? h · A place sent carries the device's UTC offset, and `restarted` for a re-read made offline [FE]
- [x] 4 h · A Statistics screen: a year picker, books finished per month as bars, the year's totals, series completed, streaks, and time reading, with audiobooks and with music — music's left out while its module is off [FE]
- [x] 0.5 h · "Statistics" in the user menu, beside Settings (`user_menu.dart`) [FE]
- [x] 0.5 h · Texts for the screen and the menu entry, English and German [BE]
- [ ] 1 h · [Checks by hand](../105-reading-statistics-checks.md)
