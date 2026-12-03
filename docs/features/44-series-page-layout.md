# Series page layout

State: in progress

A series' page opens with its cover beside its name and details, then a heading and a divider
above the grid of its books.

## Build
- [x] 0.25 h · The app's libraries know their type — `library_type`, which `GET /api/v1/libraries` already sends [FE]
- [x] 3 h · The series' cover beside its name and details — years, score, authors, description, tags, source — at the top of the series screen, also when it has no details; in a window narrower than 600 the cover above them [FE]
- [x] 0.5 h · The header also shows above the notice when a filter leaves no books, or the series has none [FE]
- [x] 0.5 h · A heading and a divider between the details and the grid, by the type of the library the series was opened from: "Issues" for comics and magazines, "Volumes" for books, manga, documents and others [FE]
- [x] 0.5 h · Texts for the headings, English and German [BE]
- [ ] 0.5 h · Check by hand on a phone and on the desktop: a series with every detail, one with none, one with a long description, "Issues" in a comics library, and a filter that leaves no books
