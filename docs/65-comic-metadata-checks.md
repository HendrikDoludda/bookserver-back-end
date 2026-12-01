# Comic metadata — checks

Stop and restart the server first — `cargo run` rebuilds it, and migration 16 runs at start. Every
command needs an admin's `session_token`: the answer of [`login`](run-deploy/local.md#commands).

## Provider keys

- [ ] The providers list says which take a key — `metron` and `comicvine` with `["comics"]`, both `"needs_key":true,"key_set":false`, every other one `"needs_key":false`: `curl http://localhost:8080/api/v1/metadata/providers -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] Setting a key answers `204` and nothing more: `curl -X PUT http://localhost:8080/api/v1/metadata/providers/metron/key -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"key":"  test-key-123  "}' -w '%{http_code}\n'`
- [ ] The list now says `"key_set":true` for `metron`, and `test-key-123` appears nowhere in it: `curl http://localhost:8080/api/v1/metadata/providers -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] The server's log says `metron has a new key`, and `test-key-123` appears nowhere in it
- [ ] The database holds the key sealed — a row for `metron` whose `sealed_key` is base64, not `test-key-123` — with `PASTE_DATA_FOLDER` the data folder the start log names: `sqlite3 "PASTE_DATA_FOLDER/app_data.sqlite" "SELECT provider, sealed_key FROM metadata_provider_keys"`
- [ ] A provider that takes no key answers `404` `{"error":"not_found"}`: `curl -X PUT http://localhost:8080/api/v1/metadata/providers/anilist/key -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"key":"x"}' -w ' %{http_code}\n'`
- [ ] A key with a letter outside plain ASCII answers `400` `{"error":"invalid_provider_key"}`: `curl -X PUT http://localhost:8080/api/v1/metadata/providers/metron/key -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"key":"schlüssel"}' -w ' %{http_code}\n'`
- [ ] Removing it answers `204`, and the list says `"key_set":false` again: `curl -X DELETE http://localhost:8080/api/v1/metadata/providers/metron/key -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '%{http_code}\n'`
- [ ] Two-factor login still works for an account that had it on before this change — the TOTP code from the authenticator app is accepted

## Metron

Make an account at metron.cloud and copy the API token from your account page.
`PASTE_COMICS_SERIES_ID` is the `id` of a series in a library whose `library_type` is `"comics"`,
from `curl http://localhost:8080/api/v1/libraries/PASTE_COMICS_LIBRARY_ID/series -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`,
with `PASTE_COMICS_LIBRARY_ID` from `curl http://localhost:8080/api/v1/libraries -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`.

- [ ] Without a key, a lookup through Metron answers `409` `{"error":"provider_key_missing"}`: `curl 'http://localhost:8080/api/v1/series/PASTE_COMICS_SERIES_ID/metadata/candidates?provider=metron' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w ' %{http_code}\n'`
- [ ] A wrong key answers `502` `{"error":"provider_key_refused"}` — set it, then ask again with the curl above: `curl -X PUT http://localhost:8080/api/v1/metadata/providers/metron/key -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"key":"not-a-real-token"}' -w '%{http_code}\n'`
- [ ] With your token set — `PASTE_METRON_TOKEN` the token from your account page — the curl above answers `"provider":"metron"`, `"providers":["wikidata","metron","comicvine"]`, the series named like yours first, each with its publisher and type as its description: `curl -X PUT http://localhost:8080/api/v1/metadata/providers/metron/key -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"key":"PASTE_METRON_TOKEN"}' -w '%{http_code}\n'`
- [ ] Confirming one gives the series Metron's description — plain text, no markup — its years and its genres as tags, and names Metron — `PASTE_EXTERNAL_ID` an `external_id` from that answer: `curl -X PUT http://localhost:8080/api/v1/series/PASTE_COMICS_SERIES_ID/metadata_source -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"external_id":"PASTE_EXTERNAL_ID","provider":"metron"}' -w '%{http_code}\n'`, then `curl http://localhost:8080/api/v1/series/PASTE_COMICS_SERIES_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`

## Comic Vine

Make an account at comicvine.gamespot.com and copy your API key from its API page.
`PASTE_COMICS_SERIES_ID` is the comics series from the Metron section.

- [ ] Without a key, a lookup through Comic Vine answers `409` `{"error":"provider_key_missing"}`: `curl 'http://localhost:8080/api/v1/series/PASTE_COMICS_SERIES_ID/metadata/candidates?provider=comicvine' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w ' %{http_code}\n'`
- [ ] A wrong key answers `502` `{"error":"provider_key_refused"}` — set it, then ask again with the curl above: `curl -X PUT http://localhost:8080/api/v1/metadata/providers/comicvine/key -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"key":"not-a-real-key"}' -w '%{http_code}\n'`
- [ ] With your key set — `PASTE_COMICVINE_KEY` the key from your API page — the curl above answers `"provider":"comicvine"`, the volume named like your series first, every `cover_url` `null`: `curl -X PUT http://localhost:8080/api/v1/metadata/providers/comicvine/key -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"key":"PASTE_COMICVINE_KEY"}' -w '%{http_code}\n'`
- [ ] Confirming one gives the series Comic Vine's description — plain text, ending before any "Collected Editions" list — its first year and its cover, and names Comic Vine — `PASTE_EXTERNAL_ID` an `external_id` from that answer: `curl -X PUT http://localhost:8080/api/v1/series/PASTE_COMICS_SERIES_ID/metadata_source -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"external_id":"PASTE_EXTERNAL_ID","provider":"comicvine"}' -w '%{http_code}\n'`, then `curl http://localhost:8080/api/v1/series/PASTE_COMICS_SERIES_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] Another search right after one — a query not asked before, as a kept answer asks nothing — answers `503` `{"error":"provider_rate_limited"}` with a `Retry-After`, while a confirm right after a search does not wait: `curl -i 'http://localhost:8080/api/v1/series/PASTE_COMICS_SERIES_ID/metadata/candidates?provider=comicvine&query=Saga%20Deluxe' -H 'Authorization: Bearer PASTE_SESSION_TOKEN'`

## Online sources in the app

Start the app (`flutter run -d macos` in the app's folder), signed in as an admin; when macOS asks
for the keychain, enter your Mac password and click Always Allow.

- [ ] Manage → Online sources lists each source with its library types — "For Manga", "For Books, Comics, Manga" — and Metron and Comic Vine with "No key yet" or "Key set"
- [ ] Tapping AniList opens nothing; tapping Metron opens its key screen, Save stays greyed out until something is typed, and what you type shows as dots
- [ ] "Get a key at Metron" opens metron.cloud's token page in your browser; Comic Vine's opens comicvine.gamespot.com/api and its screen says the API is for non-commercial use only
- [ ] A key with "ü" in it is refused with "This doesn't look like a key…", and the screen stays
- [ ] Saving a key closes the screen and the list says "Key set"; opening it again offers "Remove key", which asks first and then shows "No key yet"
- [ ] Settings → Language → Deutsch: Manage → "Online-Quellen", "Noch kein Schlüssel"
