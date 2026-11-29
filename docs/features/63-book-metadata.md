# Book metadata

State: in progress

Book libraries get their metadata from Open Library, and later perhaps from Google Books, through
the [metadata enrichment](09-metadata-enrichment.md) flow.

## Build
- [x] 1 h · `OPENLIBRARY_CONTACT`: a contact for Open Library's User-Agent — absent or blank means none; over 200 characters or outside printable ASCII stops the server at start [BE]
- [x] 1 h · Every request to a provider carries `User-Agent: bookserver/<version>`; Open Library's adds `(<contact>)` when one is set, and no other provider's does; `Endpoint::get_json` asks a provider with GET, every value a query parameter [BE]
- [x] 3 h · Open Library adapter for `MetadataProvider`, for books libraries: a title search through `search.json`; an entry by its work id (`OL<digits>W`, else `invalid_external_id` before any request) from a search by key and `/works/{id}.json`; tags are up to 10 subjects without a comma or brackets; one request a second, three a second with the contact [BE]
- [x] 0.5 h · Open Library's Markdown descriptions as plain text: cut at the first `---` rule, a link as its text, `\` escapes dropped [BE]
- [x] 0.5 h · No fetched covers from Open Library — they redirect to archive.org, and the server follows no redirect — while its candidates carry their `covers.openlibrary.org` address for the app [BE]
- [x] 1 h · The bulk pass fetches a single match's entry before merging it when its provider's search lacks the description (Open Library's does) [BE]
- [ ] 4 h · Google Books adapter for `MetadataProvider` [BE]
- [ ] 2 h · Provider API keys in the database, encrypted with XChaCha20-Poly1305 under a key BLAKE3-derived from the signing key in `secrets.toml` (own context string, the provider's name as associated data, as `TotpCipher` does); write-only — an admin endpoint sets or replaces a key and answers only whether one is set; a key is never logged. Built with the first adapter that needs a key — this feature's Google Books or [65](65-comic-metadata.md)'s Comic Vine [DB] [BE]

## Open decisions
- [ ] Which of Google Books and Open Library a books library asks: one after the other, or a setting per library — blocks: the Google Books adapter
