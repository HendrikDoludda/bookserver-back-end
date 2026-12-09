# More sort orders

State: not started

A library's series sort by release year, number of books and score too, besides name and recently
added, and every order runs either way. Extends [42](42-sorting-filtering-and-paging.md)'s
sorting.

## Build
- [ ] 2 h · `SeriesOrder` gains `year` (`start_release_year`), `books` (`book_count`, the books on this server) and `score` (the provider's, 0 to 100) — fields a library's series list already carries; a series without a year or a score last in either direction, ties by name [BE]
- [ ] 1.5 h · `direction=asc|desc` on `GET /libraries/{id}/series`, parsed into an enum as `sort` is; left out, each order runs as its starting direction [BE]
- [ ] 2 h · The sort control offers year, number of books — "Volumes" or "Issues" by library type, as [44](44-series-page-layout.md)'s heading — and score, and a direction toggle; picking an order starts it in its starting direction; order and direction kept on the device, as today [FE]
- [ ] 0.5 h · Texts for the new orders and the toggle, English and German [BE]
- [ ] 0.5 h · Check by hand: each order both ways on a library with series missing a year and a score; the choice survives a restart

## Open decisions
- [ ] Which direction does each order start in? — blocks: the direction task. Suggested: name A–Z, recently added and year newest first, number of books most first, score highest first.
- [ ] Do a series' books get the direction toggle too, for reading order, title and recently added? — blocks: the direction task. Suggested: yes, the same toggle.
- [ ] The A–Z bar while names run Z–A? — blocks: the sort control. Suggested: shown, its letters in the list's order.
