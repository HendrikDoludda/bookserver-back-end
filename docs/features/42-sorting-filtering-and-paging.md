# Sorting, filtering, paging & A–Z bar

State: in progress

The list endpoints return everything, in one fixed order: libraries by id, a library's series by
name, a series' books in reading order. This adds sorting by choice (title, recently added, volume
number), filters (finished or not, tag, author) and paging on the server, the controls for them in
the app, and the A–Z bar that jumps through the series list. An admin's long press on a card leads
to its Manage form.

## Build
- [x] 3 h · Paging on `GET /libraries/{id}/series` and `GET /series/{id}/books`: `limit` (1–500) and `offset` read through `QueryParams` and cut in Rust after sorting and filtering; without `limit` the whole list; a `limit` of 0 or over 500 answers 400 `invalid_request` [BE]
- [x] 2 h · Orders from `sort`, parsed into an enum, never spliced into SQL: a library's series by `name` or `added`, a series' books by `reading_order`, `title` or `added`; any other value answers 400 `invalid_request` [BE]
- [x] 1 h · Names and titles sort folded — Unicode-decomposed, accents dropped, lowercased — with `#` (digits, signs, other scripts) before A–Z; each series of a library's list carries its `initial`, `A`–`Z` or `#` [BE]
- [x] 1 h · Recently added: books by newest id first; a series by its newest book's id, series without books last [BE]
- [x] 2 h · `finished=true|false` on both lists, for the calling user: a series is finished once it has books and the user finished all of them [BE]
- [x] 2 h · `tag=` on a library's series: series with a book that has that whole tag, case-insensitive, split from the stored text by the rule `FromRow` reads it with [BE]
- [x] 1 h · `author=` on a library's series: series with a book by that author — several names in one field split at commas, `Unknown Author` never matching [BE]
- [x] 1 h · `GET /libraries/{id}/tags` and `GET /libraries/{id}/authors`: its books' tags and authors, each once regardless of case, in folded order [BE]
- [x] 0.5 h · Texts for the sort and filter controls and the A–Z bar, in English and German; the German browse texts say "Serie", as Manage's and the errors' do [BE]
- [x] 1.5 h · `GET /series/{id}` answers one series — name, description, years, book count, the caller's finished count, score, and its books' authors and tags, each once in the order they first appear — and `GET /libraries/{id}/series` leaves descriptions out [BE]
- [x] 2 h · Sorting controls on the series and books screens; the chosen order kept on the device, one for series lists and one for book lists [FE]
- [x] 2 h · Filter controls: finished or not on both screens, tag and author on the series screen, offered from the library's tags and authors; they last while the screen is open [FE]
- [x] 3 h · A–Z bar on the series list while it is sorted by name: `#` and A–Z on the hand's side on phones and tablets, on the right on desktops; tapping or dragging to a letter jumps to its first series — its index found once per load, turned into a scroll position from the grid's columns and row height at the tap — and letters without series are greyed out [FE]
- [x] 2 h · An admin's long press or right click on a library's or a series' card offers Edit, which opens its Manage form; the list reloads in place once the form saved [FE]
- [ ] 1.5 h · The books screen shows its series' details from `GET /series/{id}`, loaded with its books, no longer from the series list [FE]
