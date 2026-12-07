# Bugfixes

State: not started

Bugs that belong to no feature. They get fixed whenever it fits — this list never holds up a
tier.

## Build
- [ ] ? h · Wire up or delete `config::get_api_key`, per the API-key decision — it reads `API_KEY`, but nothing calls it, so the env var does nothing [BE]
- [ ] ? h · A comma inside one author's name — an EPUB's `dc:creator` "Miura, Kentaro" — no longer makes two authors, "Miura" and "Kentaro", in the author filter and a series' authors, per the author-comma decision (`authors.rs`, `browse.rs`) [BE]
- [ ] 1.5 h · Without the system's CA certificates — a bare container — the server still starts: it logs that online lookups are off, and a lookup answers 502 `provider_unavailable` (`MetadataProviders::new`, `src/main.rs`) [BE]
- [ ] 0.25 h · A text for a PDF page whose size is still loading, English and German [BE]
- [ ] 0.25 h · A PDF page not yet measured shows that text in place of the English "Retrieving page info..." written in `pdf_reader.dart` [FE]

## Open decisions
- [ ] What is `API_KEY` for? — blocks: wiring up or deleting `get_api_key`. Suggested: delete it — authentication runs on sessions (`AuthSession`).
- [ ] How does a comma inside one author's name survive: authors stored with another separator, or the comma in a name read from a file becoming a space? — blocks: the author-comma task. Suggested: the comma becomes a space as a file's names are read, as `PATCH /books/{id}` does ([66](66-manual-metadata-editing.md)) — no stored name changes format.
