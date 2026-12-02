# Display titles

State: not started

A book shows the title its file or its online match gives it, `display_title`, while `title`,
parsed from the file name, keeps deciding its series and numbers. Series need no such field: the
scanner finds one by its `match_key`, so its name is already free to change.

## Build
- [ ] 1 h · Migration: `books.display_title`, and the fingerprints of EPUB, CBZ and image books cleared so the next scan reads each once — one re-read with [18](18-book-file-info.md)'s if both are built together [DB]
- [ ] 3 h · The scan reads a book's title as its file states it — an EPUB's `dc:title`, a CBZ's or image folder's ComicInfo `<Title>`, never a PDF's — as plain text, cut to 500 characters; for a new book, and for a changed one only while it has none [BE]
- [ ] 2 h · A matched series' volumes and issues — those [86](86-volume-descriptions.md) fetches — give their name to the book of that number while it has no display title; in every mode never over one it has [BE]
- [ ] 1 h · `display_title` in the book answers — the lists, the started books and `GET /books/{id}` — beside `title`, which stays for older app versions [BE]
- [ ] 3 h · The app shows a book's display title on its card, per the card decision, in the reader's top bar and on its Info sheet; a book without one shows as today [FE]
- [ ] 0.5 h · Check by hand: an EPUB with a `dc:title` shows it, a renamed file stays in its series, and a matched volume takes its name

## Open decisions
- [ ] What does the card of a book with a display title show: the title, the volume, or both? — blocks: the app task. Suggested: the volume as today, the title on a second line under it.
