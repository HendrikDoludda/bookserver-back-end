# Comic metadata

State: in progress

Comic libraries get their metadata from Wikidata ([63](63-book-metadata.md)), Metron or Comic
Vine, through the [metadata enrichment](09-metadata-enrichment.md) flow. Metron and Comic Vine
answer only with the admin's own key.

## Build
- [x] 2 h · Provider keys in the database, encrypted with XChaCha20-Poly1305 under a key BLAKE3-derived from the signing key in `secrets.toml` (own context string, the provider's name as associated data), sealed by one helper that `TotpCipher` shares; the providers `metron` and `comicvine` take a key, and are offered to no library type until their adapters are built; write-only — `PUT /metadata/providers/{name}/key` sets or replaces a key (trimmed, 1–200 printable ASCII, else 400 `invalid_provider_key`; 404 for a provider that takes none), `DELETE` removes it, and `GET /metadata/providers` adds whether a provider needs a key and whether one is set — never the key; a key is never logged; the error's texts in English and German [DB] [BE]
- [x] 1 h · `Endpoint` sends a provider's key as `Authorization: Bearer` (Metron) or as the query parameter `api_key` (Comic Vine); a provider answering 401 or 403 to it → 502 `provider_key_refused`, with its texts; a failure's log never shows the key [BE]
- [ ] 1 h · A lookup through a keyed provider reads its key and decrypts it for the request; without one, or with one that no longer decrypts, `clear` refuses with 409 `provider_key_missing`, with its texts, and the bulk pass counts such series apart [BE]
- [ ] 4 h · Metron adapter for `MetadataProvider`: the admin's token as Bearer; a search through `/series/?name=`, an entry from `/series/{id}/`; description, years, genres and other names; no score, no authors; one request every 3 s [BE]
- [ ] 5 h · Comic Vine adapter for `MetadataProvider`, with the admin's own key (its API is non-commercial only): a search with `resources=volume`, an entry from `/volume/4050-{id}/` (digits only); aliases split at newlines; the description as plain text, else the deck; a pace per resource — search, volume, issues — each one request every 18 s (200 an hour) [BE]
- [ ] 0.5 h · Texts for the online sources screen, English and German [BE]
- [ ] 2 h · "Online sources" in the admin's Manage screen: each provider with its library types; a keyed one shows whether a key is set, sets, replaces or removes it, and links to where one is made [FE]

## Missing information
- [ ] Metron's cover host, and whether a series has a cover of its own — answered by: a live call at the Metron task
- [ ] Whether Comic Vine's search answers carry the description, and the roles in a volume's credits — answered by: a live call at the Comic Vine task
