# Search — checks

Back up the database first — the `VACUUM INTO` line in [commands.md](commands.md), with `NAME`
`before-21` — then stop and restart the server: `cargo run` rebuilds it, and migration 21 runs at
start.

- [ ] The start log says `Applied migration 0021 search_index`
- [ ] The index holds the books stored before it: "harry potter" finds the 8 Harry Potter books of `~/Documents/BookserverTest` — `sqlite3 "$HOME/Library/Application Support/com.hendrikdoludda.bookserver/app_data.sqlite" "SELECT count(*) FROM books_fts WHERE books_fts MATCH 'harry potter'"` answers `8`
- [ ] The repair line in [commands.md](commands.md) — "Rebuild the search index" — prints nothing, and the "harry potter" count above still answers `8`
