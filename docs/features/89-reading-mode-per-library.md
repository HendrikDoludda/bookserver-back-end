# Reading mode per library

State: in progress

Each user can give a whole library a reading mode, instead of choosing it series by series, and a
manga library reads right to left from the start.

## Build
- [x] 2 h · A series in a manga library reads right to left until its user chooses a mode — after the direction its file's `ComicInfo.xml` states, before the defaults of continuous for a PDF and left to right for the rest [BE]
- [x] 3 h · Each user's mode per library: migration with a `library_reading_modes` table — user, library and mode, foreign keys to `users(id)` and `library(id)`, both `ON DELETE CASCADE` — and `PUT` / `DELETE /api/v1/libraries/{id}/reading_mode`, `user_id` from the session. It applies after the user's mode for the series and before the file's direction; of the series' libraries the user gave a mode, the first by type — manga, comics, magazines, books, documents, others — then the oldest, so a book opens the same way from Continue reading [DB] [BE]
- [x] 0.5 h · `GET /api/v1/libraries` sends each library's `reading_mode` for the calling user, null when none [BE]
- [x] 2 h · "Reading mode" in a library card's menu — long press or right click — for every user: the three modes and Default, which clears it, the library's choice ticked; an admin's menu keeps Edit [FE]
- [x] 0.5 h · Texts for the menu's Default, English and German [BE]
- [ ] 0.5 h · Check by hand: a manga CBZ without `ComicInfo.xml` opens right to left; a library set to continuous opens its series that way, and a series' own mode still wins
