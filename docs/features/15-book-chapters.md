# Book chapters

State: in progress

Every book's contents list can be filled in by hand: a chapter's name and the page it starts on,
stored on the server for everyone who reads the book. A scan without contents of its own gets its
printed contents page typed in once, or its chapters marked on a first read for the next one.

## Build
- [x] 1 h · Migration: a `book_chapters` table — `id`, `book_id` (foreign key to `books`, `ON DELETE CASCADE`), `name` and `page` (counted from 0, as read state counts a place) [DB]
- [x] 3 h · `GET /api/v1/books/{id}/chapters` for every user, in page order; `POST /books/{id}/chapters`, `PATCH /chapters/{id}` (name, page or both) and `DELETE /chapters/{id}` for admins — a name of 1 to 200 characters, a page from 0 and below the book's `page_count` when it has one; a flowing EPUB takes none [BE]
- [x] 1 h · A fixed-layout EPUB's `page_count`, and a flowing EPUB's word count, leave out its spine's `linear="no"` items, as the app does, and stored books are counted again [BE]
- [x] 2 h · The contents button on every book whose file has contents or that has added chapters, CBZ and image folders included, and for an admin on every book with pages; a flowing EPUB keeps only its own contents [FE]
- [x] 2 h · The contents list shows the added chapters together with the file's own contents — a PDF's outline, a fixed-layout EPUB's — in page order, between the file's top-level entries; a tap goes to the chapter's page, also in continuous scroll [FE]
- [ ] 3 h · "Add chapter" in the contents list for admins: a name and a page — the reader's page number, as "Page X of Y" shows it, starting at the page on screen; rename and remove from the list [FE]
- [x] 0.5 h · Texts for the button, the dialog and its errors, English and German [BE]
- [ ] 0.5 h · Check by hand: chapters typed in from a scanned PDF's printed contents page land on the right pages, show for another user, and are gone once their book leaves the catalog
