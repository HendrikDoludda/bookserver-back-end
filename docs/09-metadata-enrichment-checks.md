# Metadata enrichment — checks

Stop and restart the server first — `cargo run` rebuilds it, and migration 15 runs at start. Every
command needs an admin's `session_token`: the answer of [`login`](run-deploy/local.md#commands).

## Provider per library

- [ ] The providers list names each provider with its types — `[{"name":"anilist","library_types":["manga"]},{"name":"openlibrary","library_types":["books"]}]`: `curl http://localhost:8080/api/v1/metadata/providers -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] Every library in the list carries `metadata_provider` — `"anilist"` for a manga library, `"openlibrary"` for a books one, `null` for any other type: `curl http://localhost:8080/api/v1/libraries -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] A manga library refuses Open Library — 400 `{"error":"invalid_metadata_provider"}`, with `PASTE_MANGA_LIBRARY_ID` the `id` of a library whose `library_type` is `"manga"` in the list above: `curl -X PATCH http://localhost:8080/api/v1/libraries/PASTE_MANGA_LIBRARY_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"metadata_provider":"openlibrary"}' -w '\n'`
- [ ] It takes AniList, its own, and answers the library with `"metadata_provider":"anilist"`: `curl -X PATCH http://localhost:8080/api/v1/libraries/PASTE_MANGA_LIBRARY_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"metadata_provider":"anilist"}' -w '\n'`
- [ ] `null` goes back to the default, still `"anilist"`: `curl -X PATCH http://localhost:8080/api/v1/libraries/PASTE_MANGA_LIBRARY_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"metadata_provider":null}' -w '\n'`
- [ ] "Fetch details online" on that library in the app still starts and ends as before

## Provider per lookup

`PASTE_SERIES_ID` is the `id` of a series in this list of every series: `curl http://localhost:8080/api/v1/series -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`

- [ ] A series names where its details came from — `"metadata_provider":"anilist"` for a matched manga series, `null` for one never matched: `curl http://localhost:8080/api/v1/series/PASTE_SERIES_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] The candidates answer lists the providers the series may use, its own first — `"providers":["anilist"]` for a series only in manga libraries: `curl 'http://localhost:8080/api/v1/series/PASTE_SERIES_ID/metadata/candidates' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] A provider none of its libraries' types has is refused — 400 `{"error":"invalid_metadata_provider"}` for a manga-only series: `curl 'http://localhost:8080/api/v1/series/PASTE_SERIES_ID/metadata/candidates?provider=openlibrary' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`

## MangaDex

- [ ] The providers list now has `{"name":"mangadex","library_types":["manga"]}` between AniList and Open Library: `curl http://localhost:8080/api/v1/metadata/providers -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] A manga library takes MangaDex — the answer says `"metadata_provider":"mangadex"`: `curl -X PATCH http://localhost:8080/api/v1/libraries/PASTE_MANGA_LIBRARY_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"metadata_provider":"mangadex"}' -w '\n'`
- [ ] A series of that library is looked up on MangaDex — `"provider":"mangadex"`, `"providers":["mangadex","anilist"]`, English titles and descriptions, every `cover_url` `null` — with `PASTE_SERIES_ID` the `id` of a series in that library: `curl 'http://localhost:8080/api/v1/series/PASTE_SERIES_ID/metadata/candidates' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] Confirming one in the app ("Find details online" in the series' form) gives the series MangaDex's description, authors, tags, score and cover
- [ ] The series now names MangaDex — `"metadata_provider":"mangadex"`: `curl http://localhost:8080/api/v1/series/PASTE_SERIES_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] "Re-match details online" on the library, and the series it matched automatically, through AniList before, now name MangaDex
- [ ] Put the library back on AniList afterwards: `curl -X PATCH http://localhost:8080/api/v1/libraries/PASTE_MANGA_LIBRARY_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"metadata_provider":null}' -w '\n'`
