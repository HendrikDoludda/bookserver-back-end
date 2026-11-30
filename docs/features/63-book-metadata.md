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
- [ ] 5.5 h · Wikidata adapter for `MetadataProvider`, for books, comics and manga libraries: `wbsearchentities`, its hits kept when an instance-of (P31) is one of the type's classes; an id is `Q<digits>`; label, aliases, years, authors and genres (P136) by their labels; the search's description is Wikidata's own line, the entry's the English Wikipedia summary, none without an article; no covers, no score; every request names `METADATA_CONTACT`; one request a second on each of `www.wikidata.org` and `en.wikipedia.org` [BE]

## Missing information
- [ ] Wikidata's classes for each library type, and how many series they miss — answered by: live searches at the Wikidata task
