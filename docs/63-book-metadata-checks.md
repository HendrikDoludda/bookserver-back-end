# Book metadata — checks

## `METADATA_CONTACT`

- [ ] With both set, the server starts and its log says `OPENLIBRARY_CONTACT is left unread: METADATA_CONTACT is set`: `METADATA_CONTACT=you@example.org OPENLIBRARY_CONTACT=old@example.org cargo run`
- [ ] A contact with a character outside plain ASCII stops the server at start, naming `METADATA_CONTACT`: `METADATA_CONTACT='jürgen@example.org' cargo run`
- [ ] The older name alone still works — the server starts without the warning: `OPENLIBRARY_CONTACT=you@example.org cargo run`

## Wikidata

Restart the server with your own email address as the contact — Wikimedia reads it, and without one
Wikidata answers one request every 7 s: `METADATA_CONTACT=PASTE_YOUR_EMAIL cargo run`. Every
command needs an admin's `session_token`: the answer of [`login`](run-deploy/local.md#commands).
`PASTE_BOOKS_LIBRARY_ID`, `PASTE_COMICS_LIBRARY_ID` and `PASTE_MANGA_LIBRARY_ID` are the `id`s of
libraries whose `library_type` is `"books"`, `"comics"` and `"manga"` in `curl http://localhost:8080/api/v1/libraries -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`;
each `PASTE_…_SERIES_ID` the `id` of one of that library's series in `curl http://localhost:8080/api/v1/libraries/PASTE_BOOKS_LIBRARY_ID/series -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
(the library's own id in place of `PASTE_BOOKS_LIBRARY_ID`).

- [ ] A books series is looked up on Wikidata when asked for — `"provider":"wikidata"`, `"providers":["openlibrary","wikidata"]`, each `external_id` a `Q` and digits, each description Wikidata's one line ("1925 novel by F. Scott Fitzgerald"), every `cover_url` `null`: `curl 'http://localhost:8080/api/v1/series/PASTE_BOOKS_SERIES_ID/metadata/candidates?provider=wikidata' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] Confirming one gives the series the opening paragraphs of its English Wikipedia article as its description, its authors, and its genres as tags starting with a capital — `PASTE_EXTERNAL_ID` an `external_id` from the answer above: `curl -X PUT http://localhost:8080/api/v1/series/PASTE_BOOKS_SERIES_ID/metadata_source -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"external_id":"PASTE_EXTERNAL_ID","provider":"wikidata"}' -w '\n'`
- [ ] The series then names Wikidata — `"metadata_provider":"wikidata"`: `curl http://localhost:8080/api/v1/series/PASTE_BOOKS_SERIES_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] A manga series finds manga — no anime, films or video games among the candidates: `curl 'http://localhost:8080/api/v1/series/PASTE_MANGA_SERIES_ID/metadata/candidates?provider=wikidata' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] A comics series is looked up on Wikidata without asking — `"provider":"wikidata"`, `"providers":["wikidata","metron","comicvine"]`: `curl 'http://localhost:8080/api/v1/series/PASTE_COMICS_SERIES_ID/metadata/candidates' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] "Fetch details online" on the comics library in the app starts and ends, and a series it matched names Wikidata: `curl http://localhost:8080/api/v1/series/PASTE_COMICS_SERIES_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
