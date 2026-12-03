# Series search in the library form

State: in progress

A search field narrows the library form's list of every series to the names that contain what is
typed, so a library's series are found without scrolling.

## Build
- [x] 1 h · `GET /api/v1/series` sends each series' `folded_name` — lowercased, accents dropped — as `browse.rs` folds names for sorting [BE]
- [x] 0.5 h · `GET /api/v1/series` lists the series in browse's order — the names under `#` first, then by folded name — instead of SQLite's `NOCASE`, which puts "Über" after "Zelda" [BE]
- [ ] 1.5 h · A search field above the library form's series checklist: typing narrows it to the series whose folded or lowercased name contains the typed text, trimmed and lowercased — "pokemon" and "poké" both find "Pokémon"; a series ticked while the list is narrowed keeps its tick [FE]
- [x] 0.25 h · Texts for the field and for no match, English and German [BE]
- [ ] 0.25 h · Check by hand: a part of a name finds its series, "pokemon" finds "Pokémon", a series ticked while the list was narrowed stays ticked once the field is cleared, and "Über" sorts among the U's
