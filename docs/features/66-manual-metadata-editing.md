# Manual metadata editing

State: in progress

An admin can edit a book's or a series' metadata by hand — to fix a wrong automatic match, or to
describe a sensitive item that must never be looked up online. A field typed by hand is never
overwritten by a scan or an online match; emptying it hands it back to them.

## Build
- [x] 1 h · Migration: `books.hand_edited` and `series.hand_edited` — the names of the fields set by hand, joined by "," as tags are [DB]
- [x] 3 h · `PATCH /books/{id}`, admin only (`book_management.rs`): `display_title` (1–500 characters), `authors` (a list, each name tidied as the scan tidies one, a comma in it a space, at most 10 names of 200 characters), `description` (at most 10 000 characters), `tags` (stored as a merge stores them), `volume_number` (whole, from 0) and `chapter_number` (from 0). A field left out stays; a value sets it and marks it hand-set; `null` — or a blank text, no authors, `Unknown Author`, no tags — clears it and its mark, the authors back to `Unknown Author`, and for an EPUB's, CBZ's or image folder's display title, authors or description sets the book's `details_version` to 0; 400 `invalid_book_details` with its texts, English and German, 404 for an unknown book [BE]
- [x] 1 h · The series' PATCH marks a description or year it sets and clears the mark with the field, a blank description clearing it; choosing a series' cover marks the cover, resetting it clears the mark [BE]
- [x] 0.5 h · `hand_edited` in `GET /books/{id}` and `GET /series/{id}` [BE]
- [x] 1 h · A library's and a series' description hold at most 10 000 characters, as a book's does — `POST /libraries`, `PATCH /libraries/{id}` and `PATCH /series/{id}`: 400 `invalid_description` with its texts, English and German [BE]
- [x] 2 h · No merge replaces a hand-set field, in any mode: a series' description, years and cover, a book's authors and tags; a hand-set year is left out before the years' order is checked, and a confirm fetches no cover for a series whose cover is hand-set [BE]
- [x] 1 h · The scan's re-parse of a file name, in `refresh` and `take_over`, keeps a hand-set volume and chapter number and compares only the numbers not set by hand; a field marked while the scan read the file keeps its value [BE]
- [x] 0.5 h · A series merge gives the kept series the marks of the fields the merged one fills in it, the years as a pair [BE]
- [x] 0.5 h · Texts for the book form and its note, and the confirm's and the re-match's explanations naming what set by hand stays, English and German [BE]
- [x] 4 h · Book form, opened from Edit in a book card's menu, for admins: display title, authors separated by commas, description, tags, volume and chapter; only changed fields sent, an emptied one as `null`; under a hand-set field, here and in the series form, a note that emptying it lets the file or the online source fill it [FE]
- [ ] 0.5 h · Check by hand: a book's authors and a series' description set by hand survive a scan and a re-match, and once emptied the next scan or match fills them again
