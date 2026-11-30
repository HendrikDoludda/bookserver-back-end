# Checks for 42

## Step 2 — filters

- [ ] Stop the server and start it again with `cargo run`, so it runs this step's code.
- [ ] Log in, and keep the answer's `session_token` — not the `refresh_token` — as `PASTE_SESSION_TOKEN` below; it lasts 15 minutes, then log in again: `curl -X POST http://localhost:8080/api/v1/auth/login -H 'Content-Type: application/json' -d '{"username_or_email":"PASTE_USERNAME","password":"PASTE_PASSWORD","device_name":"terminal","platform":"macos"}' -w '\n'`
- [ ] The libraries, one per line as id and name; the id of one whose series have details from online is `PASTE_LIBRARY_ID` below: `curl -s http://localhost:8080/api/v1/libraries -H 'Authorization: Bearer PASTE_SESSION_TOKEN' | jq -c '.[] | [.id, .name]'`
- [ ] Its tags, one per line, each once — never `Action` and `action` both; one without an apostrophe is `PASTE_TAG` below: `curl -s http://localhost:8080/api/v1/libraries/PASTE_LIBRARY_ID/tags -H 'Authorization: Bearer PASTE_SESSION_TOKEN' | jq -r '.[]'`
- [ ] The series with that tag, one per line as id and name: in the app, each of them shows the tag above its books, and no other series of the library does: `curl -s -G http://localhost:8080/api/v1/libraries/PASTE_LIBRARY_ID/series --data-urlencode 'tag=PASTE_TAG' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' | jq -c '.[] | [.id, .name]'`
- [ ] Its authors, one name per line, each once and never `Unknown Author` — a book by two writers gives two lines; one without an apostrophe is `PASTE_AUTHOR` below: `curl -s http://localhost:8080/api/v1/libraries/PASTE_LIBRARY_ID/authors -H 'Authorization: Bearer PASTE_SESSION_TOKEN' | jq -r '.[]'`
- [ ] The series with a book by that author: `curl -s -G http://localhost:8080/api/v1/libraries/PASTE_LIBRARY_ID/series --data-urlencode 'author=PASTE_AUTHOR' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' | jq -c '.[] | [.id, .name]'`
- [ ] The series you finished — exactly those whose card shows the check in the app: `curl -s 'http://localhost:8080/api/v1/libraries/PASTE_LIBRARY_ID/series?finished=true' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' | jq -c '.[] | [.id, .name]'`
- [ ] The others; the id of one you have read part of is `PASTE_SERIES_ID` below: `curl -s 'http://localhost:8080/api/v1/libraries/PASTE_LIBRARY_ID/series?finished=false' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' | jq -c '.[] | [.id, .name]'`
- [ ] Its books you haven't finished, one per line as id and volume — exactly those without a check in the app: `curl -s 'http://localhost:8080/api/v1/series/PASTE_SERIES_ID/books?finished=false' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' | jq -c '.[] | [.id, .volume_number]'`
- [ ] Filters combine — the tag's series from above, without the ones you finished: `curl -s -G http://localhost:8080/api/v1/libraries/PASTE_LIBRARY_ID/series --data-urlencode 'tag=PASTE_TAG' --data-urlencode 'finished=false' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' | jq -c '.[] | [.id, .name]'`
- [ ] A filter value the server can't read answers `{"error":"invalid_request"} 400`: `curl -s 'http://localhost:8080/api/v1/libraries/PASTE_LIBRARY_ID/series?finished=maybe' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w ' %{http_code}\n'`

## Step 3 — texts

- [ ] Stop the server and start it again with `cargo run`, so it hands out this step's texts.
- [ ] No German text the app gets says "Reihe" any more — this counts them, and prints `0`: `curl -s http://localhost:8080/api/v1/locales/de/translations | grep -o Reihe | wc -l`
- [ ] The German browse texts, one per line: "Serie" and "Serien" where "Reihe" stood, and the new ones from `author` to `tag` — the sort and filter sheet's and the A–Z bar's: `curl -s http://localhost:8080/api/v1/locales/de/translations | jq '.browse'`
- [ ] With the app's language set to German in Settings, close the app and open it again: a library's card says "… Serien" under its name.
