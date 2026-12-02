# Comic metadata — checks

Stop and restart the server first — `cargo run` rebuilds it, and migration 16 runs at start.

Run the app on this Mac — [`run-macos`](../../bookserver-front-end/docs/run-deploy/local.md#commands)
in the app's folder — signed in to this server as an admin; a new build asks for the keychain:
enter your Mac password and click Always Allow.

## Provider keys

- [ ] Manage → Online sources lists each source with its library types — "For Manga", "For Books, Comics, Manga" — and Metron and Comic Vine with "No key yet"
- [ ] Tapping AniList opens nothing; tapping Metron opens its key screen, Save stays greyed out until something is typed, and what you type shows as dots
- [ ] "Get a key at Metron" opens metron.cloud's token page in your browser; Comic Vine's opens comicvine.gamespot.com/api and its screen says the API is for non-commercial use only
- [ ] A key with "ü" in it is refused with "This doesn't look like a key…", and the screen stays
- [ ] Saving the key `test-key-123` for Metron closes the screen and the list says "Key set"; the server's log says `metron has a new key`, and `test-key-123` appears nowhere in it
- [ ] The database holds the key sealed — a row for `metron` whose `sealed_key` is base64, not `test-key-123`: `sqlite3 "$HOME/Library/Application Support/com.hendrikdoludda.bookserver/app_data.sqlite" "SELECT provider, sealed_key FROM metadata_provider_keys"`
- [ ] Opening Metron again offers "Remove key", which asks first and then shows "No key yet"
- [ ] Settings → Language → Deutsch: Manage → "Online-Quellen", "Noch kein Schlüssel"
- [ ] Two-factor login still works for an account that had it on before this change — the TOTP code from the authenticator app is accepted

## Metron

Make an account at metron.cloud and copy the API token from your account page. The lookups need a
series in a Comics library: Manage → Libraries → New library, of the type Comics, and tick
"Hellboy BPRD" under "Series in this library" before saving it. Find details online is in its form: Edit in its
card's menu.

- [ ] Without a key, Find details online through Metron says "This online source answers only with a key, and none is set. An admin sets it under Online sources."
- [ ] With a wrong key set under Online sources, the same search says "The online source refused its key. Check the key in your account there, then enter it again."
- [ ] With your token set, the search lists Metron's series, the one named like yours first, each with its publisher and type
- [ ] Using one gives the series Metron's description — plain text, no markup — its years and its genres as tags, and its screen credits Metron under its details

## Comic Vine

Make an account at comicvine.gamespot.com and copy your API key from its API page. The series is
"Hellboy BPRD" from the Metron section.

- [ ] Without a key, Find details online through Comic Vine says "This online source answers only with a key, and none is set. An admin sets it under Online sources."
- [ ] With a wrong key, it says "The online source refused its key. Check the key in your account there, then enter it again."
- [ ] With your key set, the search lists Comic Vine's volumes, the one named like your series first, none with a cover picture
- [ ] Using one gives the series Comic Vine's description — plain text, ending before any "Collected Editions" list — its first year and its cover, and its screen credits Comic Vine
- [ ] A second search right after one — words not searched before — says "The online source is busy. Wait a moment, then try again.", while Using an entry right after a search doesn't wait
