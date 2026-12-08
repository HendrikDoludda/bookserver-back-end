# Offline download

State: in progress

The app keeps a whole copy of a book to read without a connection — downloaded through the same
routes reading uses, a PDF or an EPUB whole and a CBZ or an image folder page by page. Downloads
is a shortcut beside the libraries; when the libraries don't load, the home grid shows it alone.
Signing out deletes the account's downloads; [download permissions](24-download-permissions.md)
will later decide per user who may keep them.

## Build
- [x] 0.5 h · Texts for downloading, Downloads, the offline home grid and the questions before downloading a series, deleting, signing out and changing the server with downloads, English and German [BE]
- [x] 2 h · `PATCH /books/{id}/progress` takes `read_at`, when the place was reached: only with a place, later than now counting as now, applied only while no later place is stored, and answered with the progress as stored either way [BE]
- [x] 1.5 h · `BrowseApi`: a listed book's file size; the parsers public, so a stored answer reads as the server's; `saveProgress` sends `read_at` and answers the progress as stored [FE]
- [x] 1.5 h · `ApiClient.download` can be stopped, as an upload can: no file left, and a stop never reads as a lost connection [FE]
- [x] 2 h · `ProgressSaver` hands each place, as reached and when, to the hook of a stored copy; a save the connection or the session lost waits there, any other refusal drops it [FE]
- [x] 4 h · The downloads on the device: one folder per server and account in the app's support folder — on Windows the local AppData — and one per book with its own `book.json`; `account.json` naming whose downloads an offline start shows; deleting, and sweeping what a stop left [FE]
- [x] 4 h · The download queue: one book at a time, never one twice — a PDF or an EPUB through `GET /books/{id}/file`, a CBZ or an image folder page by page with its page list — with its cover, its series and the series' cover; nothing left of one that fails or is cancelled [FE]
- [x] 2.5 h · A stored copy's place on the device: its details from the server once what waits is sent, else the stored ones with the device's place; every waiting place sent with `read_at` [FE]
- [x] 2 h · The downloads reach the browse screens, the menus and the readers through their constructors [FE]
- [x] 0.5 h · A cover card's badge, top left [FE]
- [x] 1.5 h · The download badge: downloaded, waiting, running with its progress, failed [FE]
- [x] 2 h · A book card's menu: Download, Cancel download, Delete download; the badge in a series' books, Continue reading and search [FE]
- [x] 2.5 h · A series card's menu: Download every book not yet downloaded and Delete download, each after a question with the count — and the size, when every book's is known; the badge in a library's series and Plan to read [FE]
- [x] 4 h · Downloads, a third shortcut: the series with a downloaded book, then books in no series, and a series' downloaded books in reading order, sorted on the device and with their stored covers; Delete in their menus; the sidebar only while the libraries are known [FE]
- [x] 1.5 h · Signing out from the user menu with downloads asks with their count, sends the waiting places, then deletes them [FE]
- [x] 1 h · Change server with downloads from that server asks the same, then deletes them [FE]
- [x] 2.5 h · The page reader shows a stored copy's pages from its files [FE]
- [x] 1.5 h · The PDF reader opens a stored copy from its file [FE]
- [x] 1.5 h · The EPUB reader opens a stored copy in place and never deletes it [FE]
- [x] 2 h · A home grid whose libraries don't load says why, with Reload and the Downloads card; a load that works sends the waiting places [FE]
- [ ] 1 h · `GET /series/{id}` sends the series' `initial`, as the series lists do, so a series downloaded from then on keeps the server's letter and Downloads sorts it there — an accented first letter under its letter, not `#` [BE]
- [x] 1 h · Check by hand: every format downloaded, then read with the server stopped and on the phone in airplane mode; a place read offline reaching another device, older and newer; a series' question, Cancel and Delete; signing out and Change server asking
- [ ] 0.25 h · Check by hand on Windows: a PDF deleted from Downloads right after its reader closes leaves Downloads at once, and its folder under the local AppData goes then or at the next start

## Open decisions
- [ ] Should `GET /series/{id}` also send the folded name the server sorts by, so inside a letter an accented name sorts in Downloads as in a library (`Élan` before `Elf`, not after `Ezra`)? — blocks: the `initial` task
