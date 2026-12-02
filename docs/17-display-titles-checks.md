# Display titles — checks

Back up the database first — the `VACUUM INTO` line in [commands.md](commands.md), with `NAME`
`before-19` — then stop and restart the server: `cargo run` rebuilds it, and migration 19 runs at
start. Every command needs an admin's `session_token`: the answer of
[`login`](run-deploy/local.md#commands). The folder `~/Documents/BookserverTest/Volume descriptions`
must lie in an added directory — [`directories`](run-deploy/local.md#commands) lists them.

`PASTE_LANTERN_SERIES_ID` and `PASTE_MOTH_SERIES_ID` are the `id`s of "The Lantern Keepers" and
"Moth Patrol" in
`curl http://localhost:8080/api/v1/libraries/PASTE_LIBRARY_ID/series -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`,
with `PASTE_LIBRARY_ID` the `id` of the library that folder fills, from
`curl http://localhost:8080/api/v1/libraries -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`.

- [ ] The first scan reads each stored book's details once more. Start it — `curl -X POST http://localhost:8080/api/v1/scan -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'` — and once [`scan-status`](run-deploy/local.md#commands) shows `"current":null`, its `last` counts the books that gained a title as `updated`
- [ ] The Lantern Keepers' volumes answer the titles their files state — `"display_title":"The Lantern Keepers, Volume 1: The First Wick"`, `"The Lantern Keepers, Volume 2: Oil and Ash"` and so on — while each `"title"` stays `"The Lantern Keepers"`: `curl http://localhost:8080/api/v1/series/PASTE_LANTERN_SERIES_ID/books -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] Moth Patrol's issues answer `"Lights Out"`, `"Wing Check"` and `"The Big Lamp"`: `curl http://localhost:8080/api/v1/series/PASTE_MOTH_SERIES_ID/books -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] A second scan reads nothing again: its `last` shows `"updated":0` — the scan command above, then [`scan-status`](run-deploy/local.md#commands)
- [ ] A renamed file keeps its series, its `id` and its display title. Rename it — `mv "$HOME/Documents/BookserverTest/Volume descriptions/The Lantern Keepers Vol. 2.epub" "$HOME/Documents/BookserverTest/Volume descriptions/The Lantern Keepers v02.epub"` — and wait for the watcher's scan, some 10 s; the Lantern Keepers' list above still holds volume 2 under the same `id`, with `"display_title":"The Lantern Keepers, Volume 2: Oil and Ash"`. Then rename it back: `mv "$HOME/Documents/BookserverTest/Volume descriptions/The Lantern Keepers v02.epub" "$HOME/Documents/BookserverTest/Volume descriptions/The Lantern Keepers Vol. 2.epub"`

## Volumes' names

`Volume descriptions/Untitled copies` holds copies of the four Harry Potter test books without a
`dc:title`; they join the series "Harry Potter" as its volumes 1 to 4. `PASTE_HP_SERIES_ID` is
that series' `id`, from the series list above. Restart the server first, as above.

- [ ] Once the watcher scanned the new folder — or after the scan command above — Harry Potter holds eight books: the four copies answer `"display_title":null`, the four originals `"Harry Potter 01 (test file)"` and so on: `curl http://localhost:8080/api/v1/series/PASTE_HP_SERIES_ID/books -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] Confirming the series' Wikidata match again names the copies by their volumes, and leaves the originals their own titles. Confirm it — `curl -X PUT http://localhost:8080/api/v1/series/PASTE_HP_SERIES_ID/metadata_source -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"external_id":"Q8337","provider":"wikidata"}' -w ' %{http_code}\n'` — and some 30 s later, as the server asks Wikidata at its pace, the books command above shows the copies with `"display_title":"Harry Potter and the Philosopher's Stone"`, `"Harry Potter and the Chamber of Secrets"`, `"Harry Potter and the Prisoner of Azkaban"` and `"Harry Potter and the Goblet of Fire"`

## In the app

Run the app on this Mac — [`run-macos`](../../bookserver-front-end/docs/run-deploy/local.md#commands)
in the app's folder — signed in to this server; a new build asks for the keychain: enter your Mac
password and click Always Allow.

- [ ] Harry Potter's cards show each copy as "Volume 1" to "Volume 4" with its volume's name on the line under it — "Harry Potter and the Philosopher's Stone" and so on — and each original with its own "Harry Potter 01 (test file)"; The Lantern Keepers' cards their titles under their volume
- [ ] A book without a number is named by its display title: the series "plath bell jar" shows its one book as "The Bell Jar"
- [ ] A book opened shows its display title in the reader's top bar: The Lantern Keepers' volume 1 "The Lantern Keepers, Volume 1: The First Wick"
- [ ] Continue reading — the button in the libraries' top bar — still shows each started book's series under its name
