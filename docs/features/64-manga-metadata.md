# Manga metadata

State: in progress

Manga libraries get their metadata from AniList, MangaDex, MangaUpdates or Wikidata
([63](63-book-metadata.md)), through the [metadata enrichment](09-metadata-enrichment.md) flow.

## Build
- [x] 1 h · `LibraryType::Manga`, sent and stored as `"manga"` — unknown strings still map to `Others`, so no migration is needed [BE]
- [x] 1 h · Manga in the app's library type list [FE]
- [x] 5 h · AniList adapter for `MetadataProvider`: GraphQL with constant query text and the search in `variables`; candidates for a title and one entry by id; descriptions as plain text, without spoilers; tags are the genres and the 10 best non-spoiler tags ranked 60 or more; authors are the staff in a Story or Art role; adult entries and adult tags only when the series' lookup includes them (`isAdult: false` otherwise); one request every 2 s, AniList's documented limit while degraded (30 a minute) [BE]
- [ ] 4.5 h · MangaDex adapter for `MetadataProvider`: `/manga` by title in relevance order, with authors, artists and cover; content ratings safe and suggestive, erotica and pornographic too only when the lookup includes adult entries; an id is a UUID; English title and description, else the first; genre and theme tags; the score, `/statistics/manga/{id}`'s Bayesian × 10, with the entry; covers fetched by the server only, never sent to the app; five requests a second [BE]
- [ ] 4.5 h · MangaUpdates adapter for `MetadataProvider`: `POST /series/search` (`Endpoint::post_json` gains a path), an entry from `GET /series/{id}` (digits only); its Markdown description as plain text; genres as tags, `Adult`, `Hentai` and `Smut` marking an adult entry; the score its Bayesian × 10; one request a second [BE]

## Missing information
- [ ] MangaDex's description markup: Markdown or BBCode — answered by: a live call at the MangaDex task
