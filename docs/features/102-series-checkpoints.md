# Series checkpoints

State: not started

Admins mark the place in a volume where an arc or a sub-arc of the series starts: a checkpoint
with a name and a short description. A Checkpoints tab beside the series' volumes lists them in
story order, sub-arcs beneath their arc, so a series' arcs read as a timeline.

## Build
- [ ] 1 h · Migration: a `checkpoints` table — `id`, `book_id` (foreign key to `books`, `ON DELETE CASCADE`), `position` (from 0, as read state counts a place: a page, or a flowing EPUB's block), `total` (a flowing EPUB's block count when it was set, as read state keeps one; NULL for a book with pages, whose count is known), `name`, `description` (NULL when none), `parent_id` (the arc a sub-arc belongs to: another checkpoint, or NULL; `ON DELETE SET NULL`, so a volume leaving the catalog turns the sub-arcs of its arcs in other volumes into arcs) — with an index per lookup [DB]
- [ ] 1 h · Model and `FromRow` / `Insert` / `Search` / `Update` impls for the table [BE]
- [ ] 2 h · `GET /api/v1/series/{id}/checkpoints` for every signed-in user, as `GET /series/{id}/books` is: the series' checkpoints in the order that route lists the books, then by position, each with its parent — every checkpoint, also in volumes the user hasn't read [BE]
- [ ] 4 h · `POST /books/{id}/checkpoints`, `PATCH /checkpoints/{id}` and `DELETE /checkpoints/{id}` for admins — a name of 1 to 200 characters (`checked_name`); a description of up to 300, or none; a position the book has (chapters' `checked_page`), or in a flowing EPUB any from 0 below the `total` it comes with; a parent from the same series that has no parent itself, and none for a checkpoint that has sub-arcs — a sub-arc may start before its arc; deleting an arc deletes its sub-arcs with it, in the same transaction [BE]
- [ ] 1.5 h · A scan that moves a book to another series keeps its checkpoints and cuts their links to the old series: its sub-arcs whose arc stayed behind become arcs, and so do the sub-arcs left behind whose arc moved. A merge ([97](97-merge-series.md)) moves every volume and keeps every link [BE]
- [ ] 2 h · Two tabs below the series screen's header — the volume grid, under the "Volumes" / "Issues" heading [44](44-series-page-layout.md) shows today, and "Checkpoints" — for a user when the series has a checkpoint, for an admin always; without them the screen stays as it is [FE]
- [ ] 3 h · The Checkpoints tab: one list in story order, each arc with its sub-arcs indented beneath it in place order, also one that starts before its arc — volume, page (a flowing EPUB's volume alone), name, description. Checkpoints show nowhere else, not in the reader's contents list [FE]
- [ ] 1.5 h · A tap on a checkpoint opens its volume at its place — a flowing EPUB's scaled to the book's block count today, as read state's place is (`openAt`); the reader saves progress from there as any reading does [FE]
- [ ] 2.5 h · "Add checkpoint" in the Checkpoints tab for admins: a volume and a page — a page-based volume only — name, description and the arc it falls under, or none [FE]
- [ ] 2.5 h · "Add checkpoint" in the reader's controls for admins, not in the contents list: name, description and arc, at the page — or a flowing EPUB's block, with its block count — on screen, as "Add chapter" starts at it ([15](15-book-chapters.md)); the only way to add one to a flowing EPUB [FE]
- [ ] 2 h · Edit and remove a checkpoint in the Checkpoints tab for admins: name, description, arc, and a page-based volume's page; removing an arc asks first and names the sub-arcs that go with it [FE]
- [ ] 0.5 h · Texts for the tabs, the dialogs and their errors, English and German [BE]
- [ ] 0.5 h · Check by hand: arcs and sub-arcs added in the tab and in the reader, a flowing EPUB's among them, show in story order for another user; a tap opens the right place; removing an arc takes its sub-arcs after the warning; merging the series keeps them; they are gone once their volume leaves the catalog, and its arcs' sub-arcs in other volumes stay as arcs
