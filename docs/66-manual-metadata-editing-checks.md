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
