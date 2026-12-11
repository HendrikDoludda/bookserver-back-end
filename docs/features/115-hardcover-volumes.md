# Volume descriptions from Hardcover

State: not started

Hardcover describes books one by one and orders them in series, so it can describe the volumes
of a series that Wikidata and Open Library ([87](87-more-volume-sources.md)) have nothing for.

## Build
- [ ] ? h · Hardcover adapter: a series' volumes from its `book_series` by `position`, each book's `description` filling the one with that volume number [BE]
- [ ] ? h · Hardcover's sign-in in the app's Online sources, as the open decision settles it [FE]

## Open decisions
- [ ] Hardcover's sign-in: an OAuth app registered for this project, if Hardcover offers one, or a token the admin pastes, kept sealed like Comic Vine's key — blocks: both tasks

## Missing information
- [ ] Hardcover's API terms, and whether it offers OAuth apps — answered by: you, reading docs.hardcover.app, which refuses automated reads
- [ ] How well Hardcover covers manga and comics volumes, and the query that finds a series by name — answered by: a live call with a Hardcover token
