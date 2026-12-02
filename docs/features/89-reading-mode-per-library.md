# Reading mode per library

State: not started

Each user can give a whole library a reading mode, instead of choosing it series by series, and a
manga library reads right to left from the start.

## Build
- [ ] 2 h · A series in a manga library reads right to left until its user chooses a mode — after the direction its file's `ComicInfo.xml` states, before the defaults of continuous for a PDF and left to right for the rest [BE]
- [ ] 3 h · Each user's mode per library: migration with a `library_reading_modes` table — user, library and mode, both foreign keys `ON DELETE CASCADE` — and `PUT` / `DELETE /api/v1/libraries/{id}/reading_mode`, `user_id` from the session; it applies after the user's mode for the series and before the file's direction, through the library the library decision picks [DB] [BE]
- [ ] 2 h · "Reading mode" in a library card's menu — long press or right click — for every user, the library's mode ticked; an admin's menu keeps Edit [FE]
- [ ] 0.5 h · Texts for the menu entry and its choices, English and German [BE]
- [ ] 0.5 h · Check by hand: a manga CBZ without `ComicInfo.xml` opens right to left; a library set to continuous opens its series that way, and a series' own mode still wins

## Open decisions
- [ ] A series in several libraries with different modes, or a book opened from Continue reading, which comes from no library — whose mode applies? — blocks: the per-library mode. Suggested: by library type — manga, comics, magazines, books, documents, others — then the oldest library.
