# Book file info — checks

Stop and restart the server first — `cargo run` rebuilds it. The start log says whether PDFium was
loaded (`PDFium loaded from …`); without it a PDF has no page count yet, and its check waits until
PDFium is there. Every command needs an admin's `session_token`: the answer of
[`login`](run-deploy/local.md#commands). Each `PASTE_SERIES_ID` is the `id` of the series a check
names in
`curl http://localhost:8080/api/v1/libraries/PASTE_LIBRARY_ID/series -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`,
with `PASTE_LIBRARY_ID` the `id` of the library `~/Documents/BookserverTest` fills, from
`curl http://localhost:8080/api/v1/libraries -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`;
`PASTE_BOOK_ID` is a book's `id` in that series' books.

- [ ] The first scan reads each book's details once more, its length with them. Start it — `curl -X POST http://localhost:8080/api/v1/scan -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'` — and once [`scan-status`](run-deploy/local.md#commands) shows `"current":null`, its `last` counts the books that gained a length as `updated`
- [ ] "plath bell jar", a flowing EPUB, answers its words and no pages — `"page_count":null,"word_count":69859`: `curl http://localhost:8080/api/v1/series/PASTE_SERIES_ID/books -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] "dessertoftheday", a fixed-layout EPUB, answers its pages — `"page_count":306,"word_count":null` — with the books command above
- [ ] "Hellboy BPRD", CBZs, answers `"page_count":4` for each volume — with the books command above
- [ ] "Picture Book", an image folder, answers `"page_count":19` — with the books command above
- [ ] "A throne stolen", PDFs, answers `"page_count":227` for each volume, once PDFium is loaded — with the books command above
- [ ] A book's own answer names its file and no folder above it — Hellboy BPRD's volume 1 `"file_name":"Hellboy BPRD Vol. 1 Seed of Darkness.cbz"`, Picture Book `"file_name":"Picture Book C1"`: `curl http://localhost:8080/api/v1/books/PASTE_BOOK_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] A second scan reads nothing again: its `last` shows `"updated":0` — the scan command above, then [`scan-status`](run-deploy/local.md#commands)
