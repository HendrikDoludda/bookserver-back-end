# Metadata enrichment

State: in progress

Fill in what filenames can't tell — descriptions, covers, tags, release years, authors — from
online databases. Each library type has one provider; a title search returns candidates, and only
an admin's confirmed candidate or a single exact match is merged into the series. The adapters are
[63](63-book-metadata.md) books, [64](64-manga-metadata.md) manga and [65](65-comic-metadata.md)
comics. A sensitive item ([10](10-sensitive-content-controls.md)) never goes online and nothing
overrides that: its metadata is entered by hand ([66](66-manual-metadata-editing.md)).

## Build
- [x] 2 h · Migration 0011: `is_sensitive` (`BOOLEAN NOT NULL DEFAULT FALSE`) on `library` and `series`, in both models' field, `Extract::COLUMNS`, `FromRow` and `Insert`; tables `series_metadata_sources` (series, provider, external id, matched by `auto` or `admin`, when) and `metadata_cache` [DB]
- [x] 1 h · A series is sensitive when its own flag or any of its libraries' flag is set — one query [DB]
- [x] 3 h · `src/metadata/`: `MetadataProvider`, one per library type through `provider_for` (Manga → AniList); `clear` is the only way to an adapter call — it refuses a sensitive series (`sensitive_item`) and picks the provider from the series' libraries (`no_metadata_provider`) [BE]
- [x] 2 h · A library's `adult_metadata` toggle (migration 0012, off by default), set through `PATCH /libraries/{id}` and sent in every library answer; a series' lookups include entries a provider marks adult when any of its libraries has it on (`ClearedSeries::includes_adult`) [DB] [BE]
- [x] 0.5 h · A series in libraries of several providers' types is looked up through the most specialised one — AniList (manga) before Open Library (books) — chosen in one function beside `provider_for` [BE]
- [ ] 1.5 h · When several entries carry the series' exact name, the bulk pass takes the one whose author is also one of its books' authors (by `match_key`, without `Unknown Author` or blanks), if exactly one is; more than one stays for the admin — after [98](98-authors-from-files.md), as books carry no author of their own before it [BE]
- [x] 1 h · HTTP client: `reqwest` with `rustls`, as [52](52-packaging-and-deployment.md) will serve TLS; one client, no redirects, timeouts, capped bodies [BE]
- [x] 2 h · Each provider's documented rate limit (not one global number); a 429's `Retry-After` is honoured; an admin's request that would wait over 10 s answers 503 `provider_rate_limited` with `Retry-After` [BE]
- [x] 3 h · Cache provider answers in `metadata_cache` for 30 days, keyed by provider, kind of lookup, whether it includes adult entries, and the normalised query or the external id; a failure isn't kept [DB] [BE]
- [x] 2 h · `GET /series/{id}/metadata/candidates?query=`, admin only: the provider's candidates for the query (default: the series' name; trimmed, 1–200 characters, else 400 `invalid_query`), each marked `exact_match` when its title or one of its other titles equals the query as `match_key` normalises both; changes no series [BE]
- [x] 3 h · Merge a candidate into a series in one transaction: description and release years on the series, author and tags on its books, and the source row. Replace mode writes every field the candidate has; fill mode only empty ones [BE]
- [x] 1 h · In fill mode `"Unknown Author"` (or a blank author) and no tags count as empty; the language is never merged [BE]
- [x] 1 h · An entry's tags are stored through one helper: joined by commas as `books.tags` holds them, each once whatever its case, a comma inside a tag turned into a space [BE]
- [x] 1 h · `PUT /series/{id}/metadata_source` `{"external_id"}`, admin only: fetches the entry itself and merges it in replace mode [BE]
- [x] 2 h · A candidate's cover is fetched over https from its provider's image host only, capped at 10 MB, checked to be a JPEG, PNG or WebP, and written to the cover folder under its hash, under a guard a scan's cover cleanup waits for until the series names it; replace mode sets the series' cover, fill mode only when the series shows none [BE]
- [x] 4 h · Bulk pass in the background, one at a time, admin only: `POST /metadata/scan` (every library) and `POST /libraries/{id}/metadata/scan` (409 for a sensitive library or one no provider covers); only series never matched; expired cache rows deleted at its start (`db_metadata::delete_expired`); a 429 is waited out and asked once more; five failed lookups in a row end it; 409 `metadata_scan_in_progress` [BE]
- [x] 1 h · The bulk pass auto-matches only a single candidate that `Candidate::is_exact_match` the series' name — its title or one of its other titles — merged from the search's answer in fill mode, never over a match an admin made meanwhile; its cover is fetched only for a series that shows none; every auto-match is logged [BE]
- [x] 1 h · `GET /metadata/scan/status`, admin only: the running pass's counts and how the last one ended [BE]
- [ ] 2 h · Provider API keys in the database, encrypted with XChaCha20-Poly1305 under a key BLAKE3-derived from the signing key in `secrets.toml` (own context string, the provider's name as associated data, as `TotpCipher` does); write-only — an admin endpoint sets or replaces a key and answers only whether one is set; a key is never logged. Built with the first adapter that needs a key ([63](63-book-metadata.md), [65](65-comic-metadata.md)) [DB] [BE]
- [x] 0.5 h · A candidate is sent with its cover address only when it lies on its provider's image host, else null — the app loads it itself [BE]
- [x] 4 h · Candidate list and confirm screen, reached from the admin's series form [FE]
- [x] 0.5 h · The candidates search and the confirm wait 35 s for the server's answer, past its worst case of 10 s for the provider's turn and 20 s for its answer; every other call keeps `ApiClient.defaultTimeout` [FE]
- [x] 1 h · "Fetch details online" on the admin's form of every saved library, starting the library's bulk pass; a SnackBar says whether it started or why not [FE]
- [x] 0.5 h · "Search adult entries" switch on the admin's library form, editing only, saved with the form [FE]
- [x] 2 h · The series screen shows, above its books and scrolling with them, the series' release years and description — cut to 4 lines until More — and its books' authors (without the server's `Unknown Author`) and tags, each once [FE]
- [ ] 1 h · Migration: a series' score from its provider, 0–100 or none [DB]
- [ ] 1 h · AniList asks for `averageScore`; `Candidate` carries it as `score` [BE]
- [ ] 1 h · The merge writes the score as it writes the release years [BE]
- [ ] 0.5 h · The library's series list sends each series' score [BE]
- [ ] 0.5 h · The series screen shows the score [FE]

## Open decisions
- [ ] Where a score lives: a column on `series`, or on the series' `series_metadata_sources` row, tied to the provider whose users gave it — blocks: the score migration
