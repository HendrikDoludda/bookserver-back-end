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
