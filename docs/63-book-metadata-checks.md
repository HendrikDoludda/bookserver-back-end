# Book metadata — checks

Stop and restart the server first — `cargo run` rebuilds it. Every command needs an admin's
`session_token`: the answer of [`login`](run-deploy/local.md#commands).
`PASTE_BOOKS_SERIES_ID` is the `id` of a series in a library whose `library_type` is `"books"`, and
`PASTE_MANGA_SERIES_ID` one whose `library_type` is `"manga"`, from
`curl http://localhost:8080/api/v1/libraries/PASTE_LIBRARY_ID/series -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`,
with `PASTE_LIBRARY_ID` an `id` from `curl http://localhost:8080/api/v1/libraries -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`.

Each source now sends its answer compressed. Each lookup below uses a query not asked before, since
a kept answer asks nothing. It answers `200` with candidates, the title asked for first, not `502`
`{"error":"provider_unavailable"}`:

- [ ] Wikidata: `curl 'http://localhost:8080/api/v1/series/PASTE_BOOKS_SERIES_ID/metadata/candidates?provider=wikidata&query=Mrs%20Dalloway' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w ' %{http_code}\n'`
- [ ] Open Library: `curl 'http://localhost:8080/api/v1/series/PASTE_BOOKS_SERIES_ID/metadata/candidates?provider=openlibrary&query=Mrs%20Dalloway' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w ' %{http_code}\n'`
- [ ] AniList: `curl 'http://localhost:8080/api/v1/series/PASTE_MANGA_SERIES_ID/metadata/candidates?provider=anilist&query=Planetes' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w ' %{http_code}\n'`
- [ ] MangaDex: `curl 'http://localhost:8080/api/v1/series/PASTE_MANGA_SERIES_ID/metadata/candidates?provider=mangadex&query=Planetes' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w ' %{http_code}\n'`
- [ ] MangaUpdates: `curl 'http://localhost:8080/api/v1/series/PASTE_MANGA_SERIES_ID/metadata/candidates?provider=mangaupdates&query=Planetes' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w ' %{http_code}\n'`
