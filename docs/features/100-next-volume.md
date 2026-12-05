# Next volume button

State: not started

At the end of a book — its last page, or the bottom in continuous scroll — the reader offers the
next book of its series in reading order ("Next: Volume 5"), so a series reads on without going
back to its page.

## Build
- [ ] 0.5 h · `reader.next_book` — "Next: {name}" / "Weiter: {name}" — English and German [BE]
- [ ] 1 h · Each reader — pages, PDF, EPUB — reports whether its end is on screen: true at the end, false once it moves away [FE]
- [ ] 2 h · The button in `ReaderFrame`, at the bottom on the hand's side, while the end is on screen: the next book from `GET /series/{id}/books` in its reading order, loaded once the end is first reached, named as its card names it; none for the last book or one in no series [FE]
- [ ] 0.5 h · Opening it replaces the reader (`openBook(replace:)`), so Back leads to where the first book was opened [FE]
- [ ] 0.5 h · Check by hand: in a series of three volumes, volume 1's last page shows "Next: Volume 2", which opens it, and Back leads to the series; volume 3 shows none; the same at the bottom in continuous scroll, in a PDF and in a flowing EPUB; volume 1 shows as finished
