# Own series scores

State: not started

Each user scores a series from 1 to 10; the series screen shows that score and the average of
every user's, with how many scored, apart from the one its metadata provider's users give.

## Build
- [ ] 0.5 h · Migration: `series_scores` — `user_id` (foreign key to `users`, `ON DELETE CASCADE`), `series_id` (foreign key to `series`, `ON DELETE CASCADE`), `score` (a whole number from 1 to 10), keyed by user and series [DB]
- [ ] 1.5 h · `PUT /api/v1/series/{id}/my_score` and `DELETE` for the calling user; `GET /series/{id}` answers the caller's score, and the average of every user's score with how many scored — none while nobody has [BE]
- [ ] 0.5 h · Merging a series ([97](97-merge-series.md)) carries its scores over, as it does plans; where a user scored both, the kept series' score stays [BE]
- [ ] 2 h · The series screen's header: "Your score" — set, change, remove — and the users' average with how many scored, both labelled apart from the provider's score [FE]
- [ ] 1.5 h · A library's series sort by your own score too — one more order in [104](104-more-sort-orders.md)'s `SeriesOrder`, unscored series last in either direction; built once 104 is [BE]
- [ ] 0.5 h · "Your score" in the sort control [FE]
- [ ] 0.5 h · Texts for the scores and the sort order, English and German [BE]
- [ ] 1 h · Check by hand: two users score a series, each sees their own score and the average of both with "2 scores"; sorting by your score puts unscored series last both ways; merging keeps the scores
