# More sort orders

State: in progress

A library's series sort by release year, number of books and score too, besides name and recently
added, and every order — a series' books' too — runs either way. Extends
[42](42-sorting-filtering-and-paging.md)'s sorting.

## Build
- [x] 2 h · `SeriesOrder` gains `year` (`start_release_year`), `books` (`book_count`, the books on this server) and `score` (the provider's, 0 to 100) — fields a library's series list already carries; a series without a year or a score last in either direction, ties by name [BE]
- [x] 1.5 h · `direction=asc|desc` on `GET /libraries/{id}/series`, parsed into an enum as `sort` is; left out, each order runs as it starts: name A–Z, recently added and year newest first, number of books most first, score highest first [BE]
- [x] 1 h · The same `direction` on `GET /series/{id}/books`: reading order and title start from the front, recently added newest first; a book's next ([100](100-next-volume.md)) still follows reading order [BE]
- [x] 2 h · The sort control offers year, number of books — "Volumes" or "Issues" by library type, as [44](44-series-page-layout.md)'s heading — and score, and a direction toggle; picking an order starts it in its starting direction; order and direction kept on the device, as today [FE]
- [x] 0.5 h · The direction toggle in a series' books' sort control, kept on the device too [FE]
- [x] 0.5 h · The A–Z bar shows while names run Z–A too, its letters in the list's order [FE]
- [x] 0.5 h · Texts for the new orders and the toggle, English and German [BE]
- [ ] 0.5 h · Check by hand: each order both ways on a library with series missing a year and a score, and a series' books both ways; the choice survives a restart
