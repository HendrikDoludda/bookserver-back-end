# Manga metadata — checks

Stop and restart the server first — `cargo run` rebuilds it. Every command needs an admin's
`session_token`: the answer of [`login`](run-deploy/local.md#commands). `PASTE_MANGA_LIBRARY_ID` is
the `id` of a library whose `library_type` is `"manga"` in `curl http://localhost:8080/api/v1/libraries -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`,
and `PASTE_SERIES_ID` the `id` of one of its series in `curl http://localhost:8080/api/v1/libraries/PASTE_MANGA_LIBRARY_ID/series -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`.

## MangaDex

- [ ] The providers list has `mangadex` and `mangaupdates`, each with `["manga"]`, after AniList: `curl http://localhost:8080/api/v1/metadata/providers -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] A manga library takes MangaDex — the answer says `"metadata_provider":"mangadex"`: `curl -X PATCH http://localhost:8080/api/v1/libraries/PASTE_MANGA_LIBRARY_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"metadata_provider":"mangadex"}' -w '\n'`
- [ ] A series of that library is looked up on MangaDex — `"provider":"mangadex"`, `"providers":["mangadex","anilist","mangaupdates","wikidata"]`, English titles and descriptions, every `cover_url` `null`: `curl 'http://localhost:8080/api/v1/series/PASTE_SERIES_ID/metadata/candidates' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] Confirming one in the app ("Find details online" in the series' form) gives the series MangaDex's description, authors, tags, score and cover
- [ ] The series now names MangaDex — `"metadata_provider":"mangadex"`: `curl http://localhost:8080/api/v1/series/PASTE_SERIES_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] "Re-match details online" on the library, and the series it matched automatically, through AniList before, now name MangaDex
- [ ] Put the library back on AniList afterwards: `curl -X PATCH http://localhost:8080/api/v1/libraries/PASTE_MANGA_LIBRARY_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"metadata_provider":null}' -w '\n'`

## MangaUpdates

- [ ] A series is looked up on MangaUpdates when asked for — `"provider":"mangaupdates"`, `"providers":["anilist","mangadex","mangaupdates","wikidata"]`, descriptions without `**` or link markup, cover addresses on `cdn.mangaupdates.com`: `curl 'http://localhost:8080/api/v1/series/PASTE_SERIES_ID/metadata/candidates?provider=mangaupdates' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] The candidates screen in the app shows MangaUpdates' covers for that answer — once the provider picker is built (09); until then the curl above is the check
- [ ] Confirming one gives the series its description, genres as tags, score and cover, and its books authors written "Miura Kentaro", not "MIURA Kentaro" — `PASTE_EXTERNAL_ID` an `external_id` from the answer above: `curl -X PUT http://localhost:8080/api/v1/series/PASTE_SERIES_ID/metadata_source -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"external_id":"PASTE_EXTERNAL_ID","provider":"mangaupdates"}' -w '\n'`
- [ ] The series then names MangaUpdates — `"metadata_provider":"mangaupdates"`: `curl http://localhost:8080/api/v1/series/PASTE_SERIES_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
