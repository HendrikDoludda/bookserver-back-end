# Manga metadata

State: in progress

Manga libraries get their metadata from AniList, MangaDex, MangaUpdates or Wikidata
([63](63-book-metadata.md)), through the [metadata enrichment](09-metadata-enrichment.md) flow.

## Build
- [x] 1 h · `LibraryType::Manga`, sent and stored as `"manga"` — unknown strings still map to `Others`, so no migration is needed [BE]
- [x] 1 h · Manga in the app's library type list [FE]
- [x] 5 h · AniList adapter for `MetadataProvider`: GraphQL with constant query text and the search in `variables`; candidates for a title and one entry by id; descriptions as plain text, without spoilers; tags are the genres and the 10 best non-spoiler tags ranked 60 or more; authors are the staff in a Story or Art role; adult entries and adult tags only when the series' lookup includes them (`isAdult: false` otherwise); one request every 2 s, AniList's documented limit while degraded (30 a minute) [BE]
- [x] 4.5 h · MangaDex adapter for `MetadataProvider`: `/manga` by title in relevance order, with authors, artists and cover; content ratings safe, suggestive and erotica, pornographic too only when the lookup includes adult entries; an id is a UUID; the English title, else an English other title, else the romanised one; the English description only, as Markdown; genre and theme tags; the score, `/statistics/manga/{id}`'s Bayesian × 10 from 10 ratings on, with the entry; its 512-pixel cover fetched by the server only, never sent to the app; five requests a second [BE]
- [x] 1 h · Markdown as plain text keeps a `<name>` that names no HTML element (`<Twilight>`), ends at a `___` or `***` rule right under text, and drops the `*` marking emphasis [BE]
- [x] 4.5 h · MangaUpdates adapter for `MetadataProvider`: `POST /series/search` (`Endpoint::post_json` gains a path), the adult genres left out by the search itself unless the lookup includes them; an entry from `GET /series/{id}` (digits only) with its other titles and its authors and artists, a family name in capitals written as other sources write it (`MIURA Kentaro` → `Miura Kentaro`); the title a search found it by among its other titles; its Markdown description as plain text; genres as tags, `Adult`, `Hentai` and `Smut` marking an adult entry; the score its Bayesian × 10 from 10 votes on; one request a second [BE]
