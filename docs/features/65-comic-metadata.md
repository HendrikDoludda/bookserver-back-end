# Comic metadata

State: blocked

**Blocked:** its missing information needs live calls with a Metron token and a Comic Vine key,
at the testing session.

Comic libraries get their metadata from Wikidata ([63](63-book-metadata.md)), Metron or Comic
Vine, through the [metadata enrichment](09-metadata-enrichment.md) flow. Metron and Comic Vine
answer only with the admin's own key.

## Build
- [x] 2 h · Provider keys in the database, encrypted with XChaCha20-Poly1305 under a key BLAKE3-derived from the signing key in `secrets.toml` (own context string, the provider's name as associated data), sealed by one helper that `TotpCipher` shares; the providers `metron` and `comicvine` take a key, and are offered to no library type until their adapters are built; write-only — `PUT /metadata/providers/{name}/key` sets or replaces a key (trimmed, 1–200 printable ASCII, else 400 `invalid_provider_key`; 404 for a provider that takes none), `DELETE` removes it, and `GET /metadata/providers` adds whether a provider needs a key and whether one is set — never the key; a key is never logged; the error's texts in English and German [DB] [BE]
- [x] 1 h · `Endpoint` sends a provider's key as `Authorization: Bearer` (Metron) or as the query parameter `api_key` (Comic Vine); a provider answering 401 or 403 to it → 502 `provider_key_refused`, with its texts; a failure's log never shows the key [BE]
- [x] 1 h · A lookup through a keyed provider reads its key and opens it just before the request; without one `clear` refuses with 409 `provider_key_missing`, with its texts — and so does the lookup with one that no longer opens; the bulk pass counts such series as `key_missing`, and a refused key as a failure, so five in a row give the provider up [BE]
- [x] 4 h · Metron adapter for `MetadataProvider`, for comics libraries after Wikidata: the admin's token as Bearer; a search through `/series/?name=`, the series called the query first of the page's hits, then Metron's order, ten kept, each its display name without the year it began and its publisher and type as its description; an entry from `/series/{id}/` (digits only): description as plain text, years, genres and other names; no score, no authors, no cover — a series has none of its own; one request every 3.5 s [BE]
- [x] 5 h · Comic Vine adapter for `MetadataProvider`, for comics libraries after Metron, with the admin's own key as `api_key` (its API is non-commercial only): a search with `resources=volume` and a `field_list`, the volumes called the query first, each with its short summary — else its publisher — as its description; an entry from `/volume/4050-{id}/` (digits only); aliases split at newlines; the description as plain text up to its first heading, else the short summary; its envelope's `status_code` read too (100 a refused key, 101 not found); its covers fetched by the server only; no authors, no score; a pace per resource — search and volume — each one request every 20 s (200 an hour) [BE]
- [x] 0.5 h · Texts for the online sources screen, English and German [BE]
- [x] 2 h · "Online sources" in the admin's Manage screen: each provider with its library types; a keyed one shows whether a key is set, sets, replaces or removes it, and links to where one is made [FE]

## Missing information
- [ ] Metron's live answers — the order and page size of `/series/?name=`, a hit's display name, and whether `desc` holds markup; the adapter follows Mokkari's schemas until then — answered by: a live call with the admin's token at the testing session
- [ ] Comic Vine's live answers — whether a volume's credits name roles (then they give its authors), whether its covers may reach the app, and how it answers past its hourly limit; the adapter follows its documentation until then — answered by: a live call with the admin's key at the testing session
