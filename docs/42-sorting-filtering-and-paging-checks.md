# Checks for 42

## Step 7a — a series' own answer

- [ ] Stop the server and start it again with `cargo run`, so it runs this step's code.
- [ ] Log in, and keep the answer's `session_token` — not the `refresh_token` — as `PASTE_SESSION_TOKEN` below; it lasts 15 minutes, then log in again: `curl -X POST http://localhost:8080/api/v1/auth/login -H 'Content-Type: application/json' -d '{"username_or_email":"PASTE_USERNAME","password":"PASTE_PASSWORD","device_name":"terminal","platform":"macos"}' -w '\n'`
- [ ] The libraries, one per line as id and name; the id of one whose series have details from online is `PASTE_LIBRARY_ID` below: `curl -s http://localhost:8080/api/v1/libraries -H 'Authorization: Bearer PASTE_SESSION_TOKEN' | jq -c '.[] | [.id, .name]'`
- [ ] No series in its list carries a description any more — this prints `false`: `curl -s http://localhost:8080/api/v1/libraries/PASTE_LIBRARY_ID/series -H 'Authorization: Bearer PASTE_SESSION_TOKEN' | jq 'map(has("description")) | any'`
- [ ] Its series, one per line as id and name; the id of one that has a description from online is `PASTE_SERIES_ID` below: `curl -s http://localhost:8080/api/v1/libraries/PASTE_LIBRARY_ID/series -H 'Authorization: Bearer PASTE_SESSION_TOKEN' | jq -c '.[] | [.id, .name]'`
- [ ] That series' own answer: its description, years and score, its number of books and how many you finished, its authors one name each and its tags, each once: `curl -s http://localhost:8080/api/v1/series/PASTE_SERIES_ID -H 'Authorization: Bearer PASTE_SESSION_TOKEN' | jq`
- [ ] A series that doesn't exist answers `{"error":"not_found"} 404`: `curl -s http://localhost:8080/api/v1/series/999999 -H 'Authorization: Bearer PASTE_SESSION_TOKEN' -w ' %{http_code}\n'`
