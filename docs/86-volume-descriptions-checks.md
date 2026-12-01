# Volume descriptions — checks

Stop and restart the server first — `cargo run` rebuilds it, and migration 17 runs at start. Every
command needs an admin's `session_token`: the answer of [`login`](run-deploy/local.md#commands).
Then scan every folder again — [`scan`](run-deploy/local.md#commands) — and wait until
[`scan-status`](run-deploy/local.md#commands) shows `"current":null`: the scan reads each EPUB, CBZ
and image folder still without a description once, so a large library takes a while.

`PASTE_SERIES_ID` is the `id` of a series holding an EPUB made with Calibre — it writes the book's
blurb as `dc:description` — or a CBZ tagged with ComicTagger or ComicRack, which write a `<Summary>`,
in `curl http://localhost:8080/api/v1/series -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`.

- [ ] The series' book list says which books have a description — `"has_description":true` for those, `false` for the others and for every PDF — and carries no `"description"` at all: `curl http://localhost:8080/api/v1/series/PASTE_SERIES_ID/books -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] One book with `"has_description":true` answers its description as plain text — no `<p>` or `&amp;` left — `PASTE_BOOK_ID` its `id` in the list above: `curl http://localhost:8080/api/v1/books/PASTE_BOOK_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] A second scan right after reads no file again — `scan-status`'s `last` shows them `unchanged`: [`scan`](run-deploy/local.md#commands), then [`scan-status`](run-deploy/local.md#commands)
- [ ] The app's series screens and readers still open and show their books as before

## Info in the app

Start the app (`flutter run -d macos` in the app's folder); when macOS asks for the keychain, enter
your Mac password and click Always Allow. Any user sees Info, not only an admin.

- [ ] Long-press — or right-click — a book of that series whose list said `"has_description":true`: the menu offers Info above Mark read
- [ ] Info opens a sheet from the bottom with the book's title, its volume and its description; a long one scrolls inside the sheet, and dragging the sheet down closes it
- [ ] A book without a description — a PDF, say — offers only Mark read
- [ ] Continue reading: a started book with a description offers Info there too
- [ ] Settings → Language → Deutsch: the menu reads "Info" and "Als gelesen markieren"

## Issues and volumes from online

Restart the server with your own email address as the contact, so Wikidata answers once a second:
`METADATA_CONTACT=PASTE_YOUR_EMAIL cargo run`, then [`scan`](run-deploy/local.md#commands) again.

- [ ] Comics named like `Saga #12.cbz` join one series `Saga`, each with its number as its volume — `"volume_number":12` — in its series' book list (`PASTE_SERIES_ID` that series' `id` in `curl http://localhost:8080/api/v1/series -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`): `curl http://localhost:8080/api/v1/series/PASTE_SERIES_ID/books -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] Confirming a book series through Wikidata — Harry Potter is `Q8337`, its books named with their volume number such as `Harry Potter 01.epub` — answers `204` as fast as before: `curl -X PUT http://localhost:8080/api/v1/series/PASTE_SERIES_ID/metadata_source -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"external_id":"Q8337","provider":"wikidata"}' -w '%{http_code}\n'`
- [ ] A few seconds later the server's log says `… books of series … took their volume's description from wikidata`, and the series' book list shows `"has_description":true` for them — a book that had its own description keeps it: `curl http://localhost:8080/api/v1/series/PASTE_SERIES_ID/books -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] In the app, Info on such a book shows the opening of that book's own Wikipedia article
- [ ] Add a later volume's file to that series — `Harry Potter 04.epub` — and scan: it has no description yet; "Fetch details online" on its library in the app then gives it its own article's opening, while the series itself isn't looked up again — `"series":0` in `curl http://localhost:8080/api/v1/metadata/scan/status -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'` once `current` is `null` — and its other books keep theirs

