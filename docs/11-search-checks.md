# Search — checks

Back up the database first — the `VACUUM INTO` line in [commands.md](commands.md), with `NAME`
`before-21` — then stop and restart the server: `cargo run` rebuilds it, and migration 21 runs at
start.

- [ ] The start log says `Applied migration 0021 search_index`
- [ ] The index holds the books stored before it: "harry potter" finds the 8 Harry Potter books of `~/Documents/BookserverTest` — `sqlite3 "$HOME/Library/Application Support/com.hendrikdoludda.bookserver/app_data.sqlite" "SELECT count(*) FROM books_fts WHERE books_fts MATCH 'harry potter'"` answers `8`
- [ ] The repair line in [commands.md](commands.md) — "Rebuild the search index" — prints nothing, and the "harry potter" count above still answers `8`

## The search

Stop and restart the server first if it still runs an older build — `cargo run` rebuilds it. Every
command needs an admin's or a member's `session_token`: the answer of
[`login`](run-deploy/local.md#commands).

- [ ] An author finds their series once, and none of its books on their own — `"name":"goodforyou"` in `"series"`, with its `"library_ids"`, and `"books":[]`: `curl 'http://localhost:8080/api/v1/search?query=dana%20jacobi' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] A series' name finds it — `"name":"The Lantern Keepers"` with `"book_count":4`, and `"books":[]` — and so do its words typed in part: `curl 'http://localhost:8080/api/v1/search?query=lantern%20keepers' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`, then `curl 'http://localhost:8080/api/v1/search?query=lant%20keep' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] A book's own title finds that book alone, with its series' name — `"series":[]` and one book with `"display_title":"Wing Check"` and `"series_name":"Moth Patrol"`: `curl 'http://localhost:8080/api/v1/search?query=wing%20check' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] A series' name with a number finds that volume alone — `"series":[]` and one book, `"display_title":"The Lantern Keepers, Volume 3: The Glass Street"`: `curl 'http://localhost:8080/api/v1/search?query=lantern%20keepers%203' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] A blank search answers `{"error":"invalid_request"}`: `curl 'http://localhost:8080/api/v1/search?query=%20' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
