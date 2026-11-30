# Comic metadata — checks

Stop and restart the server first — `cargo run` rebuilds it, and migration 16 runs at start. Every
command needs an admin's `session_token`: the answer of [`login`](run-deploy/local.md#commands).

## Provider keys

- [ ] The providers list says which take a key — `metron` and `comicvine` with `"needs_key":true,"key_set":false` and `"library_types":[]`, every other one `"needs_key":false`: `curl http://localhost:8080/api/v1/metadata/providers -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] Setting a key answers `204` and nothing more: `curl -X PUT http://localhost:8080/api/v1/metadata/providers/metron/key -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"key":"  test-key-123  "}' -w '%{http_code}\n'`
- [ ] The list now says `"key_set":true` for `metron`, and `test-key-123` appears nowhere in it: `curl http://localhost:8080/api/v1/metadata/providers -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '\n'`
- [ ] The server's log says `metron has a new key`, and `test-key-123` appears nowhere in it
- [ ] The database holds the key sealed — a row for `metron` whose `sealed_key` is base64, not `test-key-123` — with `PASTE_DATA_FOLDER` the data folder the start log names: `sqlite3 "PASTE_DATA_FOLDER/app_data.sqlite" "SELECT provider, sealed_key FROM metadata_provider_keys"`
- [ ] A provider that takes no key answers `404` `{"error":"not_found"}`: `curl -X PUT http://localhost:8080/api/v1/metadata/providers/anilist/key -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"key":"x"}' -w ' %{http_code}\n'`
- [ ] A key with a letter outside plain ASCII answers `400` `{"error":"invalid_provider_key"}`: `curl -X PUT http://localhost:8080/api/v1/metadata/providers/metron/key -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -H 'Content-Type: application/json' -d '{"key":"schlüssel"}' -w ' %{http_code}\n'`
- [ ] Removing it answers `204`, and the list says `"key_set":false` again: `curl -X DELETE http://localhost:8080/api/v1/metadata/providers/metron/key -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w '%{http_code}\n'`
- [ ] Two-factor login still works for an account that had it on before this change — the TOTP code from the authenticator app is accepted
