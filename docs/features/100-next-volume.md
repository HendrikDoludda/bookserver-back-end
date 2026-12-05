# Next volume button

State: in progress

At the end of a book — its last page, or the bottom in continuous scroll — the reader offers the
next book of its series in reading order ("Next: Volume 5"), so a series reads on without going
back to its page.

## Build
- [x] 0.5 h · `reader.next_book` — "Next: {name}" / "Weiter: {name}" — English and German [BE]
- [x] 1.5 h · `GET /books/{id}/next`: the entry `GET /series/{id}/books` lists after the book, through the same function, with the caller's progress; `null` for a series' last book and a book in no series, 404 for an unknown book [BE]
- [x] 1 h · Each reader — pages, PDF, EPUB — reports whether its end is on screen: true at the end, false once it moves away [FE]
- [x] 2 h · The button in `ReaderFrame`, at the bottom on the hand's side, while the end is on screen, naming the next book as its card names it; none for the last book or one in no series [FE]
- [x] 1 h · The button asks `GET /books/{id}/next` once the book has opened, in place of the series' list loaded at the end; a failed ask asks again when the end shows [FE]
- [x] 1 h · Opening it swaps the reader inside the one reading screen `openBook` pushes, so Back leads to where the first book was opened, and that screen reloads once, after the last book [FE]
- [x] 0.25 h · A PDF reader that closes once another has opened — a Next from PDF to PDF — leaves pdfrx's block cache to that one [FE]
- [ ] 0.5 h · Check by hand: in a series of three volumes, volume 1's last page shows "Next: Volume 2", which opens it, and Back leads to the series; volume 3 shows none; the same at the bottom in continuous scroll, in a PDF and in a flowing EPUB; volume 1 shows as finished
