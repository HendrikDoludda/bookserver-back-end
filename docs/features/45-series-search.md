# Series search in the library form

State: not started

A search field narrows the library form's list of every series to the names that contain what is
typed, so a library's series are found without scrolling.

## Build
- [ ] 1 h · `GET /api/v1/series` sends each series' folded name — the one `browse.rs` sorts by — if the accents decision leaves accents out of the search [BE]
- [ ] 1.5 h · A search field above the library form's series checklist: typing narrows it to the names that contain the text, ignoring case and, per the accents decision, accents; a series ticked while the list is narrowed keeps its tick [FE]
- [ ] 0.25 h · Texts for the field, English and German [BE]
- [ ] 0.25 h · Check by hand: a part of a name finds its series, accents per the accents decision, and a series ticked while the list was narrowed stays ticked once the field is cleared

## Open decisions
- [ ] Should "pokemon" find "Pokémon"? Dart has no built-in way to drop accents — blocks: the server task and the field. Suggested: yes, through the folded name the server already makes for sorting, so the app and the server fold names alike.
