# Book metadata

State: in progress

Book libraries get their metadata from Open Library or Wikidata, through the
[metadata enrichment](09-metadata-enrichment.md) flow; Wikidata serves comic and manga libraries
too.

## Build
- [x] 1 h · `OPENLIBRARY_CONTACT`: a contact for Open Library's User-Agent — absent or blank means none; over 200 characters or outside printable ASCII stops the server at start [BE]
- [x] 1 h · Every request to a provider carries `User-Agent: bookserver/<version>`; Open Library's adds `(<contact>)` when one is set, and no other provider's does; `Endpoint::get_json` asks a provider with GET, every value a query parameter [BE]
- [x] 3 h · Open Library adapter for `MetadataProvider`, for books libraries: a title search through `search.json`; an entry by its work id (`OL<digits>W`, else `invalid_external_id` before any request) from a search by key and `/works/{id}.json`; tags are up to 10 subjects without a comma or brackets; one request a second, three a second with the contact [BE]
- [x] 0.5 h · Open Library's Markdown descriptions as plain text: cut at the first `---` rule, a link as its text, `\` escapes dropped [BE]
- [x] 0.5 h · No fetched covers from Open Library — they redirect to archive.org, and the server follows no redirect — while its candidates carry their `covers.openlibrary.org` address for the app [BE]
- [x] 1 h · The bulk pass fetches a single match's entry before merging it when its provider's search lacks the description (Open Library's does) [BE]
- [x] 1 h · `METADATA_CONTACT`, read before `OPENLIBRARY_CONTACT` — then left unread, which is logged — and checked the same way, an error naming the setting it came from; Open Library's requests carry it, and their faster pace follows it [BE]
- [x] 5.5 h · Wikidata adapter for `MetadataProvider`, for books, comics and manga libraries: one search (`generator=search` with `entityterms`) for the query's words — lowercase, no punctuation — among items of the type's classes (P31 — books: literary work, written work, novel, book, children's book and light novel series; comics: comic book series, limited series, graphic novel, comic strip series, webcomic; manga: manga, manhwa, manhua and light novel series, webtoon), hentai (P136) left out unless the lookup includes adult entries, each hit with its label, English aliases and Wikidata's line about it; an entry by its id (`Q<digits>`) from `wbgetentities`, checked against the same classes: its titles (P1476), start (P580, else the first P577) and end (P582), its authors (books P50; comics and manga also P58, P110, P170) and genres (P136) by name, and the lead of its English Wikipedia article as its description, none without one; no covers, no score; Wikidata and Wikipedia share one pace: once a second with `METADATA_CONTACT`, else every 7 s [BE]
- [x] 0.5 h · A Wikipedia lead without the brackets its plain text leaves where it drops a pronunciation — holding only spaces, commas or semicolons, "( )", "(; )" — nor the space beside each [BE]
- [x] 3.5 h · The contact stored and changeable while the server runs: migration 0018 `metadata_contact` (one row); a `Contact` the endpoints share — the app's, else the start-up setting's — read for each request's User-Agent and pace; `GET/PUT/DELETE /api/v1/metadata/contact`, admin only (`{"contact", "from"}`: `app`, `server` or `null`; 400 `invalid_metadata_contact` with its texts, the start-up setting's checks); its value never logged [DB] [BE]
- [ ] 2 h · "Your contact" first in the app's Online sources: the one in effect and where it comes from, set, replaced or removed — the app's own only; texts in English and German [FE]
- [ ] 1 h · Providers' answers arrive compressed: reqwest's `gzip` feature on, as Wikimedia's API etiquette asks; the 2 MB cap still counts the unpacked answer, tested with a gzip answer from `ProviderStub` [BE]
