# Volume descriptions from more sources

State: not started

Online volume descriptions come only from Wikidata, and only for a series matched through it
([86](86-volume-descriptions.md)). These sources describe the volumes of series matched elsewhere,
and volumes Wikidata has nothing for — always only filling a book without a description.

## Build
- [ ] 3 h · Wikidata for every series: a series matched through another provider finds its Wikidata item by a statement holding its match's id; that item's parts describe its books as 86's Wikidata task does [BE]
- [ ] 1 h · Manga libraries may use Comic Vine: `providers_for(Manga)` lists it after Wikidata; its volumes' descriptions come with 86's Comic Vine task [BE]
- [ ] 4 h · Open Library per volume: a book still without a description searches Open Library for its series' name; a work counts only when its title is that name with the book's volume number — `B.P.R.D. Volume 1`, `Vinland Saga, Vol. 4`, a subtitle after `:` allowed — in English, by one of the series' authors; its description fills the book's [BE]
- [ ] ? h · Hardcover adapter: a series' volumes from its `book_series` by `position`, each book's `description` filling the one with that volume number [BE]
- [ ] ? h · Hardcover's sign-in in the app's Online sources, as the open decision settles it [FE]

## Open decisions
- [ ] Which source goes first when several could describe a volume — blocks: every build task
- [ ] Whether a series whose match's id is on no Wikidata item looks its item up by name instead — blocks: Wikidata for every series
- [ ] Hardcover's sign-in: an OAuth app registered for this project (device grant, its public client id in the code), or a personal token the admin pastes, which Hardcover's docs advise against — blocks: both Hardcover tasks

## Missing information
- [ ] The Wikidata property holding each provider's id — Open Library's works are P648; AniList's, MangaDex's, MangaUpdates', Metron's and Comic Vine's unchecked — answered by: a live Wikidata query
- [ ] Whether Comic Vine lists English manga volumes as issues with descriptions — answered by: a live call with the admin's Comic Vine key, at 65's checks
- [ ] How well Hardcover covers manga and comics volumes, and the query that finds a series by name — answered by: a live call with a Hardcover token
