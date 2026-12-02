# Display titles

State: in progress

A book shows the title its file or its online match gives it, `display_title`, while `title`,
parsed from the file name, keeps deciding its series and numbers. Series need no such field: the
scanner finds one by its `match_key`, so its name is already free to change.

## Build
- [x] 1.5 h · Migration: `books.display_title`, `books.word_count` ([18](18-book-file-info.md)) and `books.details_version` (0); the scan reads a stored book's details — title, authors, description, and 18's counts once built — once more, without hashing the file, while its `details_version` is below the scanner's `DETAILS_VERSION`, then stamps it; a file that couldn't be opened stays unstamped [DB] [BE]
- [x] 1 h · The scan's write of a stored book reads its row again inside its transaction and drops a change whose condition no longer holds — a field filled meanwhile, a fingerprint or version changed [BE]
- [x] 2.5 h · The scan reads a book's title as its file states it — an EPUB's `dc:title`, a CBZ's or image folder's ComicInfo `<Title>`, never a PDF's — as plain text, cut to 500 characters; for a new book, and for a stored one whose fingerprint changed or whose details are stale, only while it has none [BE]
- [x] 2 h · A series matched through Wikidata names its books: the English label of each part [86](86-volume-descriptions.md) fetches, asked in the same request — a part with a label but no English Wikipedia article now counts too, and of two with one number the one with an article — gives the book of its number its display title while it has none, in every mode; the parts' kept answers are asked again [BE]
- [x] 0.5 h · `display_title` in the book answers — the lists, the started books and `GET /books/{id}` — beside `title`, which stays for older app versions [BE]
- [ ] 3 h · The app shows a book's display title on the line under its card's volume in a series' books — a book without a number shows it as its card's name, and Continue reading keeps the series name under the card —, in the reader's top bar and on its Info sheet; a book without one shows as today [FE]
- [ ] 0.5 h · Check by hand: an EPUB with a `dc:title` and a CBZ with a ComicInfo `<Title>` show it, a renamed file stays in its series, and a volume matched through Wikidata takes its name
