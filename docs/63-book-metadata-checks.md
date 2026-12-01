# Book metadata — checks

Stop the server and start it again with plain [`run`](run-deploy/local.md#commands) — no
`METADATA_CONTACT` or `OPENLIBRARY_CONTACT` in front of it; migration 18 runs at start. Every
command needs an admin's `session_token`: the answer of [`login`](run-deploy/local.md#commands).
`PASTE_CONTACT` is the email address or website Open Library and Wikimedia may reach you at — it
goes out with every request to them. `PASTE_SERIES_ID` is the `id` of a series in a books, comics
or manga library, from `curl http://localhost:8080/api/v1/libraries/PASTE_LIBRARY_ID/series -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`,
with `PASTE_LIBRARY_ID` from `curl http://localhost:8080/api/v1/libraries -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`.

## Contact set while the server runs

- [ ] Without one, the contact answers `{"contact":null,"from":null}`: `curl http://localhost:8080/api/v1/metadata/contact -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] Without one, a Wikidata search right after another waits about 7 s — run the first, then the second at once; the second's time is about 7: `curl -s -o /dev/null -w '%{http_code} %{time_total}\n' 'http://localhost:8080/api/v1/series/PASTE_SERIES_ID/metadata/candidates?provider=wikidata&query=Persuasion' -H 'Authorization: Bearer PASTE_SESSION_TOKEN'`, then `curl -s -o /dev/null -w '%{http_code} %{time_total}\n' 'http://localhost:8080/api/v1/series/PASTE_SERIES_ID/metadata/candidates?provider=wikidata&query=Middlemarch' -H 'Authorization: Bearer PASTE_SESSION_TOKEN'`
- [ ] Setting it answers `204`: `curl -X PUT http://localhost:8080/api/v1/metadata/contact -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"contact":"  PASTE_CONTACT  "}' -w '%{http_code}\n'`
- [ ] The contact now answers `{"contact":"PASTE_CONTACT","from":"app"}`, without the spaces: `curl http://localhost:8080/api/v1/metadata/contact -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] The server's log says `The metadata contact was set in the app`, and your contact appears nowhere in it
- [ ] With it — no restart — the same pair of searches with two new titles takes about 1 s for the second: `curl -s -o /dev/null -w '%{http_code} %{time_total}\n' 'http://localhost:8080/api/v1/series/PASTE_SERIES_ID/metadata/candidates?provider=wikidata&query=Emma' -H 'Authorization: Bearer PASTE_SESSION_TOKEN'`, then `curl -s -o /dev/null -w '%{http_code} %{time_total}\n' 'http://localhost:8080/api/v1/series/PASTE_SERIES_ID/metadata/candidates?provider=wikidata&query=Ivanhoe' -H 'Authorization: Bearer PASTE_SESSION_TOKEN'`
- [ ] A contact with an "ö" answers `400` `{"error":"invalid_metadata_contact"}`, and the contact stays yours: `curl -X PUT http://localhost:8080/api/v1/metadata/contact -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"contact":"jörg@example.org"}' -w ' %{http_code}\n'`
- [ ] Stop the server and start it again with [`run`](run-deploy/local.md#commands): the contact still answers `"from":"app"` — log in again for a new token: `curl http://localhost:8080/api/v1/metadata/contact -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] Removing it answers `204`, and the contact answers `{"contact":null,"from":null}` again: `curl -X DELETE http://localhost:8080/api/v1/metadata/contact -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '%{http_code}\n'`

## The start-up setting as fallback

Stop the server and start it with `METADATA_CONTACT=PASTE_CONTACT cargo run`, then log in again.

- [ ] The contact answers `{"contact":"PASTE_CONTACT","from":"server"}`: `curl http://localhost:8080/api/v1/metadata/contact -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] One set in the app wins — the curl above then answers `{"contact":"app@example.org","from":"app"}`: `curl -X PUT http://localhost:8080/api/v1/metadata/contact -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"contact":"app@example.org"}' -w '%{http_code}\n'`
- [ ] Removing it brings the start-up one back — the curl above answers `"from":"server"` again: `curl -X DELETE http://localhost:8080/api/v1/metadata/contact -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '%{http_code}\n'`

## Your contact in the app

Start the server with plain [`run`](run-deploy/local.md#commands) again, and the app
(`flutter run -d macos` in the app's folder), signed in as an admin; when macOS asks for the
keychain, enter your Mac password and click Always Allow.

- [ ] Manage → Online sources shows "Your contact" first, above the sources, with "None yet: lookups at Open Library and Wikimedia go slower"
- [ ] Tapping it opens its screen: Save stays greyed out until something is typed, what you type stays readable, and there is no "Remove contact"
- [ ] A contact with an "ö" is refused with "This doesn't look like an email address or website…", and the screen stays
- [ ] Saving your contact closes the screen, and the row shows it with "Set in the app"; opening it again shows it in the field, with "Remove contact"
- [ ] "Remove contact" asks first; Remove brings back "None yet…"
- [ ] Started with `METADATA_CONTACT=PASTE_CONTACT cargo run`, the row shows that contact with "Set when the server was started"; its screen shows it above an empty field, says one saved here takes its place, and offers no "Remove contact"
- [ ] Settings → Language → Deutsch: Online-Quellen → "Dein Kontakt", "Beim Start des Servers eingetragen"
