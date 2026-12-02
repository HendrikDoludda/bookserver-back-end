# Search

State: in progress

One search box across series and books — their names, titles, authors, tags and numbers — backed
by SQLite's built-in full-text index (FTS5), no extra service. `GET /search` already exists as a
placeholder.

## Build
- [x] 2 h · Migration: two contentless FTS5 tables (`content=''`, `contentless_delete=1`, tokenizer `unicode61 remove_diacritics 2`, `prefix='2 3'`) — `books_fts` over a book's `title`, `display_title`, `author` (`Unknown Author` indexed as none), `tags`, and its volume and chapter number as text; `series_fts` over a series' `name` — filled once from the stored rows [DB]
- [x] 1.5 h · Triggers keep both tables in step — after an insert, an update of an indexed column, and a delete, a cascaded one included; `PRAGMA recursive_triggers = ON` in `configure`, so a `REPLACE` fires them too; a command in `commands.md` repairs the index (`'delete-all'`, then the fill) [DB]
- [ ] 4 h · `GET /search?query=` for every user (answers 501 until then): the query trimmed, 1–200 characters, else 400 `invalid_request`; at most 10 words, those without a letter or digit dropped — none left answers empty lists —, each in double quotes with `"` doubled and `*` after it unless it is one character or digits only — `10` finds volume 10, not 100 —, the whole expression one bound parameter. It answers `{"series", "books"}`, at most 50 of each: a series is a hit when its name matches — first, by rank — or a book of it on its title, author or tags — then, by its best book's rank, at most 1000 books considered —, sent as a library's series list sends it, with its `library_ids`; a book is a hit when it matches on any column and its series is no hit, sent as the started books are; only series in a library, and their books [BE]
- [ ] 0.5 h · Texts for the search field, its two headings and no results, English and German [BE]
- [ ] 4 h · A Search button in the top bar of the home screen and of a library's series screen opens a search screen: a field that searches after a short pause in typing, an older answer dropped; Series and Books sections of cards; a series opens in the first of its libraries the app knows, a book in its reader [FE]
- [ ] 0.5 h · Check by hand: an author finds their series once, a book's own title finds that book, a series name and a volume number find that volume, a name typed without its accent finds it, and the app opens each
