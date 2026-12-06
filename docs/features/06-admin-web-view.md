# Backend admin web view

State: in progress

The app's sign-in and Manage screens, built for the web and served by the server under `/admin`,
run the server from a browser without the app: folders, libraries, series, users, scans and
languages. It is just another client of the same HTTP API: no endpoint or code path exists that
only it can use.

## Build
- [x] 2 h · Texts for the web page, Users and Scans, English and German [BE]
- [x] 1.5 h · `ADMIN_WEB_DIR`: set, a folder holding `index.html`, else the start stops; unset, `admin/` beside the binary, then in the working folder — PDFium's lookup, shared; none found → a warning, and nothing is served under `/admin` [BE]
- [x] 3 h · `routes/admin_web.rs`: the page's folder nested under `/admin` with a fallback of its own — GET and HEAD only (else the JSON 405), an extension-less path → `index.html`, anything else → the JSON 404, no trailing-slash redirect; `start_server` takes the folder, `set_up_routes` stays [BE]
- [x] 1.5 h · The page's headers, on `/admin` only: a CSP allowing only its own address (plus WebAssembly and the engine's inline styles) and no framing, `nosniff`, `no-referrer`, `no-cache` [BE]
- [x] 1.5 h · `main.rs` passes the folder on, with one `info!`; `ARCHITECTURE.md`'s `/api/v1/` and row-id rules name the page as their exception, and Hosting its addresses; `run-deploy/local.md` and `tailscale.md` the page's address [BE]
- [x] 1 h · The web platform: `web/` with its `<base href>`, a bootstrap without the service worker and with the fonts at `assets/fonts/noto/`, `web_dev_config.yaml` sending `/api/` and `/health` to the local server [FE]
- [x] 3 h · `tool/mirror_noto_fonts.dart`: the Noto fonts the engine's fallback list names, fetched into the build's `assets/fonts/noto/` [FE]
- [x] 1 h · `bookName` and `releaseYears` out of `books_screen.dart`, and a test keeping the readers, pdfrx, archive, fwfh, `dart:isolate` and `dart:ffi` out of the page's imports [FE]
- [x] 0.5 h · The web without `Platform`: the platform `web` ("Web" as device name), the session in the tab's sessionStorage, a catalog and preferences that keep nothing [FE]
- [x] 2.5 h · A 403 `forbidden` from any call makes `authorized` ask again whether the user is an admin; `AccountController` asking, admin, member and failed, with `reload()`; the account's `id` read [FE]
- [x] 3.5 h · `lib/admin_main.dart` and its app: the page's own address as the server, or its problem with Retry; sign-in without Change server or Sign up; Manage as the root, with Settings (the language) and Sign out; a member sees a refused state; candidate covers and Upload left out on the web [FE]
- [x] 1 h · The web build in `ci.yml`, checking CanvasKit and Roboto are bundled; the app's `ARCHITECTURE.md`, its `CLAUDE.md`'s platform list, and `run-deploy/web.md` [FE]
- [x] 1 h · Dates in the locale's short form, through `MaterialLocalizations` [FE]
- [x] 5.5 h · Manage → Users: each user's name, email with its verified mark, role, created and last sign-in; Make admin or member and Mark email as verified, one field per `PATCH`; `last_admin` shown; demoting yourself confirmed, then Manage closed [FE]
- [x] 6.5 h · Manage → Scans: the running, waiting and last scan with its problems by folder, polled every 2 s while one runs or waits; Scan all, off meanwhile; Scan now per folder in Folders [FE]
- [x] 1 h · The font mirror also writes the fonts' licences: the OFL text beside the Noto fonts (`assets/fonts/noto/OFL.txt`), and the SDK's own licence files beside Roboto and Material Icons [FE]
- [x] 2 h · `package.sh` copies a given page into the download's `admin/`, without what the page never loads — pdfrx's web files, the other renderers' files (`canvaskit/skwasm*`, `canvaskit/wimp*`, `canvaskit/webparagraph/`), the `*.symbols` files and `flutter_service_worker.js` — and refuses a page without its `index.html` or its fonts' licence; `packaging/README.txt` [BE]
- [ ] 1.25 h · `release.yml`: a job builds the page once from the app repository's default branch — its own Flutter setup action, the font mirror — for every package job, and the draft release names the app commit it was built from; `run-deploy/release.md` [BE]
- [ ] 1.5 h · Check by hand in Chrome, Safari and Firefox, at `localhost` and the ts.net address: only the server's own address in the network tab and no CSP error; signing in with 2FA; a reload keeps the session, a new tab signs in again; Back closes the top screen; Japanese and emoji show; a member and a demoted admin see the refused state; Users and Scans in the desktop app too; a packaged server finds `admin/`, starts without it, and refuses a wrong `ADMIN_WEB_DIR`
