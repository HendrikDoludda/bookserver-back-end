# Manual metadata editing — checks

Back up the database first — the `VACUUM INTO` line in [commands.md](commands.md), with `NAME`
`before-20` — then stop and restart the server: `cargo run` rebuilds it, and migration 20 runs at
start. Every command needs an admin's `session_token`: the answer of
[`login`](run-deploy/local.md#commands).

`PASTE_SERIES_ID` is the `id` of "plath bell jar" in
`curl http://localhost:8080/api/v1/libraries/PASTE_LIBRARY_ID/series -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`,
with `PASTE_LIBRARY_ID` the `id` of the library `~/Documents/BookserverTest` fills, from
`curl http://localhost:8080/api/v1/libraries -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`;
`PASTE_BOOK_ID` is The Bell Jar's `id` in
`curl http://localhost:8080/api/v1/series/PASTE_SERIES_ID/books -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`.

- [ ] Authors set by hand answer as stored, a comma in a name a space, and marked — `"author":"Sylvia Plath, Lucas Victoria"` and `"hand_edited":["authors"]`: `curl -X PATCH http://localhost:8080/api/v1/books/PASTE_BOOK_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"authors":["Sylvia Plath","Lucas, Victoria"]}' -w '\n'`
- [ ] The book's own answer shows the same `author` and `hand_edited`: `curl http://localhost:8080/api/v1/books/PASTE_BOOK_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] A number below 0 answers `{"error":"invalid_book_details"}` and changes nothing — the book's answer above is unchanged: `curl -X PATCH http://localhost:8080/api/v1/books/PASTE_BOOK_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"volume_number":-1}' -w '\n'`
- [ ] Emptied, the authors go back to `"author":"Unknown Author"` with `"hand_edited":[]`: `curl -X PATCH http://localhost:8080/api/v1/books/PASTE_BOOK_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"authors":null}' -w '\n'`
- [ ] The next scan reads them from the file again. Start it — [`scan`](run-deploy/local.md#commands) — and once [`scan-status`](run-deploy/local.md#commands) shows `"current":null`, its `last` shows `"updated":1`, and the book's answer above shows `"author":"Sylvia Plath"`
- [ ] A series' description set by hand is marked — `"hand_edited":["description"]` in the series' answer: `curl -X PATCH http://localhost:8080/api/v1/series/PASTE_SERIES_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"description":"One summer in New York."}' -w '\n'`, then `curl http://localhost:8080/api/v1/series/PASTE_SERIES_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] A blank description clears it and its mark — `"description":null`, and `"hand_edited":[]` in the series' answer above: `curl -X PATCH http://localhost:8080/api/v1/series/PASTE_SERIES_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"description":"  "}' -w '\n'`
- [ ] A chosen cover is marked — `"hand_edited":["cover"]` in the series' answer above: `curl -X PUT http://localhost:8080/api/v1/series/PASTE_SERIES_ID/cover -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"book_id":PASTE_BOOK_ID}' -w '\n'`; deleting the choice clears it — `"hand_edited":[]`: `curl -X DELETE http://localhost:8080/api/v1/series/PASTE_SERIES_ID/cover -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`

## Kept through a scan and a match

Stop and restart the server first if it still runs an older build — `cargo run` rebuilds it.
`PASTE_HP_SERIES_ID` is the `id` of "Harry Potter" in the library's series list above;
`PASTE_HP_BOOK_ID` is the `id` of the book whose `"display_title"` is `"Harry Potter 01 (test file)"` in
`curl http://localhost:8080/api/v1/series/PASTE_HP_SERIES_ID/books -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`.

- [ ] Set by hand, the book's authors answer `"author":"Robert Galbraith"` and `"hand_edited":["authors"]`: `curl -X PATCH http://localhost:8080/api/v1/books/PASTE_HP_BOOK_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"authors":["Robert Galbraith"]}' -w '\n'`; then the series' description: `curl -X PATCH http://localhost:8080/api/v1/series/PASTE_HP_SERIES_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"description":"Seven years at Hogwarts."}' -w '\n'`
- [ ] A scan that reads the file again keeps the authors. Empty the display title, which has the next scan read the file — `curl -X PATCH http://localhost:8080/api/v1/books/PASTE_HP_BOOK_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"display_title":null}' -w '\n'` — then [`scan`](run-deploy/local.md#commands); once [`scan-status`](run-deploy/local.md#commands) shows `"current":null`, the book's answer shows `"display_title":"Harry Potter 01 (test file)"` back from the file, still with `"author":"Robert Galbraith"` and `"hand_edited":["authors"]`: `curl http://localhost:8080/api/v1/books/PASTE_HP_BOOK_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] Confirming Wikidata's entry — the match that replaces the most — keeps both. It answers `204`: `curl -X PUT http://localhost:8080/api/v1/series/PASTE_HP_SERIES_ID/metadata_source -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"external_id":"Q8337","provider":"wikidata"}' -w ' %{http_code}\n'`; the book's answer above still shows `"author":"Robert Galbraith"`, the other volumes in the books list above show `"author":"J. K. Rowling"`, and the series' answer shows `"description":"Seven years at Hogwarts."` with `"metadata_provider":"wikidata"`: `curl http://localhost:8080/api/v1/series/PASTE_HP_SERIES_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] Emptied, the next match fills them. Empty both — `curl -X PATCH http://localhost:8080/api/v1/books/PASTE_HP_BOOK_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"authors":null}' -w '\n'` and `curl -X PATCH http://localhost:8080/api/v1/series/PASTE_HP_SERIES_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"description":null}' -w '\n'` — then confirm again with the command above: the book's answer shows `"author":"J. K. Rowling"`, the series' a description from Wikipedia ("Harry Potter is a series of seven children's fantasy novels…"), both with `"hand_edited":[]`
- [ ] A description past 10 000 characters answers `{"error":"invalid_description"}`: `curl -X PATCH http://localhost:8080/api/v1/series/PASTE_HP_SERIES_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d "{\"description\":\"$(printf 'x%.0s' $(seq 10001))\"}" -w '\n'`

## In the app

Run the app on this Mac — [`run-macos`](../../bookserver-front-end/docs/run-deploy/local.md#commands)
in the app's folder — signed in to this server as an admin; a new build asks for the keychain:
enter your Mac password and click Always Allow. Edit is in a book card's long-press or right-click
menu, inside a series and in Continue reading.

- [ ] In Harry Potter, Edit on volume 1 — the card with "Harry Potter 01 (test file)" under it — opens its form with that title, its authors separated by commas, its tags and volume 1, as the server holds them
- [ ] A title typed there — `The Boy Who Lived` — and saved shows under that card's volume once the form closes; Edit again shows "Set by hand: scans and online sources leave it as it is. Empty it to let them fill it." (German: "Von Hand gesetzt: …") under Title, and under no other field
- [ ] Emptying the title and saving, then a [`scan`](run-deploy/local.md#commands), gives the card "Harry Potter 01 (test file)" back from the file, and Edit shows no note under Title any more
- [ ] A chapter typed as `12,5` and saved names the card's chapter 12.5 (12,5 in German); emptying the chapter and saving takes it off again
- [ ] The Harry Potter series' form — Edit in its card's menu — shows the note under a description typed and saved there, and once a book's cover is chosen there and saved, "Chosen by hand: online sources leave it as it is. Choose Automatic to let them change it." (German: "Von Hand gewählt: …") under Cover
- [ ] A member's long press on a book offers Info and the read mark, but no Edit — sign in as a member to check
