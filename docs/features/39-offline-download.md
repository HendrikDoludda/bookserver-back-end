# Offline download

State: not started

The app keeps a whole copy of a book to read offline — a different job from streaming, even
though it serves the same bytes. Downloads open without a connection, from their own entry beside
the libraries. [Download permissions](24-download-permissions.md) will later decide per user who
may do this.

## Build
- [ ] 1 h · Download endpoint per the download-route decision: `ServeFile` plus a `Content-Disposition: attachment; filename="…"` header [BE]
- [ ] 3 h · Download from a book's card menu, with its progress shown; the file kept in the app's own storage under the server's origin and the book's id, so the downloads of [several servers](46-several-servers.md) never mix [FE]
- [ ] 3 h · Keep each download's details on the device — title, series, numbers, format, cover and progress — so it lists and opens without the server [FE]
- [ ] 2 h · The EPUB and PDF readers open a downloaded book from its file instead of the server [FE]
- [ ] 3 h · The page reader shows a downloaded CBZ's pages from its file [FE]
- [ ] ? h · Image-folder books download and open per the image-folder decision [FE]
- [ ] 2 h · Progress made offline is kept on the device and sent once the server answers again, per the progress decision [FE]
- [ ] 2 h · `PATCH /books/{id}/progress` takes when the place was reached and keeps the newer of that and the stored `last_read_at`, per the progress decision [BE]
- [ ] 2 h · A start without a connection opens Downloads instead of a library list that failed to load [FE]
- [ ] 1 h · Downloads as an entry in the [shortcuts](19-sidebar-and-home-shortcuts.md) of the sidebar and the home grid, listing every download [FE]
- [ ] 1 h · Delete a download from its card menu [FE]
- [ ] 0.5 h · Texts for downloading, Downloads and a start without a connection, English and German [BE]
- [ ] 0.5 h · Check by hand: a downloaded book opens in the reader with the network off, and progress read offline shows on another device once back online

## Open decisions
- [ ] A route of its own (`GET /books/{id}/download`), or a flag on `GET /books/{id}/file`? — blocks: the download endpoint. Suggested: a route of its own — easier to gate per user later and to tell apart from reading in the logs.
- [ ] An image-folder book is a folder, which no file route sends whole — how does it download? — blocks: the image-folder task. Suggested: the app fetches its pages one by one through `GET /books/{id}/pages/{n}` — no new server code.
- [ ] Progress read offline meets progress another device saved meanwhile — which wins? — blocks: the two progress tasks. Suggested: the place reached last — the device sends when it reached it, and the server keeps the newer.
