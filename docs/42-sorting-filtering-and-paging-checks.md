# Checks for 42

## Step 1 — orders and paging

- [ ] Stop the server and start it again with `cargo run`, so it runs this step's code.
- [ ] Log in, and keep the answer's `session_token` — not the `refresh_token` — as `PASTE_SESSION_TOKEN` below; it lasts 15 minutes, then log in again: `curl -X POST http://localhost:8080/api/v1/auth/login -H 'Content-Type: application/json' -d '{"username_or_email":"PASTE_USERNAME","password":"PASTE_PASSWORD","device_name":"terminal","platform":"macos"}' -w '\n'`
- [ ] The libraries, one per line as id, name, number of series; the id of one with many series is `PASTE_LIBRARY_ID` below: `curl -s http://localhost:8080/api/v1/libraries -H 'Authorization: Bearer PASTE_SESSION_TOKEN' | jq -c '.[] | [.id, .name, .series_count]'`
- [ ] Its series by name, one per line as id, letter, name: names starting with a digit, a sign or another script come first under `#`, then `A` to `Z`, and a name starting with Ä, Ö, Ü or an accented letter sits among its plain letter: `curl -s http://localhost:8080/api/v1/libraries/PASTE_LIBRARY_ID/series -H 'Authorization: Bearer PASTE_SESSION_TOKEN' | jq -c '.[] | [.id, .initial, .name]'`
- [ ] Copy one more volume of a series of that library into its folder; about 10 seconds later the folder watcher has scanned it, and that series comes first here: `curl -s 'http://localhost:8080/api/v1/libraries/PASTE_LIBRARY_ID/series?sort=added' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' | jq -c '.[] | [.id, .name]'`
- [ ] A page: exactly the 2nd and 3rd lines of the answer before: `curl -s 'http://localhost:8080/api/v1/libraries/PASTE_LIBRARY_ID/series?sort=added&limit=2&offset=1' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' | jq -c '.[] | [.id, .name]'`
- [ ] An order the server doesn't know answers `{"error":"invalid_request"} 400`: `curl -s 'http://localhost:8080/api/v1/libraries/PASTE_LIBRARY_ID/series?sort=volume' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w ' %{http_code}\n'`
- [ ] The books of the series you copied a volume into — `PASTE_SERIES_ID` is its id, the first number of the `sort=added` answer's first line — newest first, one per line as id, title, volume: the copied volume leads: `curl -s 'http://localhost:8080/api/v1/series/PASTE_SERIES_ID/books?sort=added' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' | jq -c '.[] | [.id, .title, .volume_number]'`
- [ ] The same books by title: alphabetical by title, books with the same title in volume order: `curl -s 'http://localhost:8080/api/v1/series/PASTE_SERIES_ID/books?sort=title' -H 'Authorization: Bearer PASTE_SESSION_TOKEN' | jq -c '.[] | [.id, .title, .volume_number]'`
- [ ] In the app, a library's series and a series' books show as before: the app sends no order yet.
