# Version check

State: in progress

The server says which API versions it serves, so an app that is too new or too old for it says
"Update the server" or "Update the app" instead of failing with odd errors.

## Build
- [x] 1.5 h · `GET /api/v1/server`, also before sign-in: `name` ("bookserver") and the API versions served — the current one and the oldest, whole numbers starting at 1, counted apart from the release versions — and, for a signed-in caller, the server's release version (Cargo.toml's) [BE]
- [x] 1 h · The app's address check reads that answer instead of `/health`'s "pong"; `/health` stays as it is. A server that answers 404 there but "pong" on `/health` is a bookserver from before the check: "Update the server" [FE]
- [x] 2 h · At start and when a server is added, the app compares the API version it was built for with the server's: newer than the server serves → "Update the server", older → "Update the app", and it doesn't sign in; a server out of reach is offline, as before; not on the web page, which the server serves itself. At start a mismatch shows its own screen — the message and Try again — in place of the login or the signed-in app, keeping the session and the downloads [FE]
- [x] 0.25 h · Text for that screen's Try again, English and German [BE]
- [x] 0.25 h · ARCHITECTURE.md: the current API version rises with every change an app relies on — a new route, field or parameter — and the app's version with it; the oldest rises only when the server stops serving an older shape
- [x] 0.5 h · Texts for both messages, English and German [BE]
- [ ] 0.5 h · Check by hand: a debug build that claims a newer API version shows "Update the server", one that claims an older version than the oldest shows "Update the app"
