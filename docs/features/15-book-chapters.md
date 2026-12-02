# Book chapters

State: not started

Every book's contents list can be filled in by hand: a chapter's name and the page it starts on,
stored on the server for everyone who reads the book. A scan without contents of its own gets its
printed contents page typed in once, or its chapters marked on a first read for the next one.

## Build
- [ ] 1 h · Migration: a `book_chapters` table — `id`, `book_id` (foreign key to `books`, `ON DELETE CASCADE`), `name` and `page` (counted from 0, as read state counts a place) [DB]
- [ ] 3 h · `GET /api/v1/books/{id}/chapters` for every user, in page order; adding, renaming and removing per the editing decision — a name of 1 to 200 characters, a page from 0, and below the book's `page_count` once [18](18-book-file-info.md) fills it [BE]
- [ ] 2 h · The contents button on every book, also one whose file has no contents of its own — the reader of CBZ and image folders has none yet, and the PDF and EPUB readers show it only when the file has contents [FE]
- [ ] 2 h · The contents list shows the added chapters together with the file's own contents — a PDF's outline, a fixed-layout EPUB's — in page order; a tap goes to the chapter's page [FE]
- [ ] 3 h · "Add chapter" in the contents list: a name and a page, the page field starting at the page on screen; rename and remove from the list [FE]
- [ ] 0.5 h · Texts for the button, the dialog and its errors, English and German [BE]
- [ ] 0.5 h · Check by hand: chapters typed in from a scanned PDF's printed contents page land on the right pages, show for another user, and are gone once their book leaves the catalog

## Open decisions
- [ ] Who adds, renames and removes chapters? — blocks: the endpoints and the dialog. Suggested: admins; everyone sees them — a chapter describes the book, as its title does.
- [ ] A printed contents page counts from the book's own page 1, which is often the reader's page 10 or later — type the reader's page numbers, or set an offset once per book and type the printed ones? — blocks: the dialog. Suggested: the reader's page numbers; an offset only if typing them turns out tedious.
- [ ] A flowing EPUB has no page numbers — chapters added there too, or only its own contents? — blocks: the contents button and the dialog for flowing EPUBs. Suggested: only its own contents.
