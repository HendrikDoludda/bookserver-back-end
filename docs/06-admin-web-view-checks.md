# Admin web view — checks

Build the page in the app's folder — [`build-web`](../../bookserver-front-end/docs/run-deploy/web.md#commands),
then [`mirror-fonts`](../../bookserver-front-end/docs/run-deploy/web.md#commands). Stop the
running server, then start it with the page in this folder —
[`serve-page`](../../bookserver-front-end/docs/run-deploy/web.md#commands): its start log says
"The admin page at /admin is served from …/build/web".

In Chrome, open the developer tools (⌥⌘I) on the Console and Network tabs before loading the page.

## The page in Chrome

- [ ] http://localhost:8080/admin/ shows "Sign in" with `localhost:8080` under it and "Forgot your password?", without "Create an account" or "Change server"; the tab says "Book Server · Manage"
- [ ] The Console shows no red "Content Security Policy" error, from the first load through signing in and opening a few Manage screens
- [ ] The Network tab, after a reload with it open, lists only `localhost:8080` in its Domain column (right-click the column headers to show it)
- [ ] Sign in as an admin: Manage opens with Folders, Libraries, Series, Online sources and Languages, and no Upload; the person icon at the top right offers Settings and Sign out, and no Manage
- [ ] Settings shows the language and two-factor, and no hand; choosing Deutsch turns the page German, and the tab says "Book Server · Verwalten"
- [ ] Manage → Series → a series → Find details online: each found entry shows the grey placeholder, never a cover, and the Network tab still lists only `localhost:8080`
- [ ] A reload (⌘R) keeps you signed in, on Manage's first screen; a new tab at the same address asks you to sign in
- [ ] Manage → Libraries → a library: rename it to `進撃の巨人 😀` and save; the list shows the Japanese and the emoji, not boxes. Rename it back
- [ ] Sign out, then sign in as a member: "This page is for admins", "You're signed in as …", and Sign out, which leads back to Sign in

## The app

- [ ] On this Mac, an admin's menu still offers Manage, and Manage still has Upload

## Users and Scans

In the app on this Mac, signed in as an admin, with a second account that is a member.

- [ ] Manage → Users lists every account: yours as "<name> (you)", each email with a mark whose tooltip says "Email verified" or "Email not verified", the role, "Joined …", and "Last signed in …" or "Never signed in"; with Settings → Deutsch the dates read like "6. Dez. 2026"
- [ ] The member's menu → Make admin: the row says Admin at once
- [ ] Your own menu → Make member asks "Make yourself a member?"; Cancel changes nothing; Make me a member closes Manage, and your menu offers no Manage any more
- [ ] Sign out and in as the other account: make yours an admin again, then that account itself a member. Sign in as yours again, now the only admin: Make member on yourself → "The last admin can't become a member.", and you stay Admin
- [ ] Sign up a new account and stop at the code; as the admin, its menu → Mark email as verified: the mark turns verified, the entry leaves its menu, and the new account signs in without the code
- [ ] Manage → Scans → Scan all folders: the button turns off, "Running" shows "Looking for books…", then "Reading the books: X of Y" with the counts going up; once done, "Last scan" says Completed with "Finished …" and its counts, "No scan is running or waiting." shows, and the button is on again
- [ ] Manage → Folders → Scan now on one folder: "Scanning in the background."; Scans shows that folder's path under the scan
- [ ] Rename an added folder in Finder, then Scan now on it: Scans' last scan says Problems 1 and, under that folder's path, "The folder is gone, as on a drive that isn't connected."; its books are still in its library. Rename it back and Scan now: no problems
- [ ] The page in Chrome, built again as at the top: Manage has Scans and Users, showing what the app's show

## Safari, Firefox and more

The page as at the top. Safari shows its developer tools (⌥⌘I) once Settings → Advanced → "Show features for web developers" is on.

- [ ] In Safari and in Firefox, http://localhost:8080/admin/ signs in; the console shows no "Content Security Policy" error, and the network list holds only `localhost:8080`
- [ ] In Safari and in Firefox, a library renamed to `進撃の巨人 😀` shows the Japanese and the emoji, not boxes. Rename it back
- [ ] An account with two-factor on signs in on the page with its code
- [ ] Manage → Libraries → a library, then the browser's Back: the library closes, and the list of libraries shows
- [ ] Signed in on the page as an admin, make that account a member from the app (signed in there as another admin): the next Manage screen you open on the page says "This page is for admins". Make it an admin again

## The download

Commit and push both repositories first: the run builds what GitHub has, the page from the app's `main`. Then, on GitHub, the server's repository → Actions → Release → Run workflow, branch `master`. A run by hand only tests and packages: a release is made from a version tag alone. At the bottom of the run's page, Artifacts → `package-macos-universal` downloads a zip holding the download's zip: unzip both.

- [ ] `page` passes, then `package (macos-universal)`, `package (windows-x64)` and `package (linux-x64)`
- [ ] The download's folder holds `admin/` beside `bookserver`, with `admin/assets/fonts/noto/OFL.txt`, and without `admin/canvaskit/skwasm.wasm` or `admin/assets/packages/pdfrx`
- [ ] Your own server stopped, the download's server started as its `README.txt` says, with `DATA_DIR=` and your own server's data folder (its start log names it) in front: its log says "The admin page at /admin is served from …/admin", and http://localhost:8080/admin/ signs you in
- [ ] After `mv admin admin-away` in that folder, it starts with "No admin page found, so nothing is served at /admin …", and http://localhost:8080/admin/ shows `{"error":"not_found"}`. `mv admin-away admin` puts it back
- [ ] Started with `ADMIN_WEB_DIR=/nowhere` in front, it stops at once with "The ADMIN_WEB_DIR setting names no admin page"
- [ ] On your other Mac, the same download with `tailscale serve` ([tailscale.md](run-deploy/tailscale.md)): `https://<machine>.<tailnet>.ts.net/admin/` signs in, in Chrome, Safari and Firefox, and their network lists hold only that address
- [ ] At the next version tag ([release.md](run-deploy/release.md)): the draft's notes start with "The admin page in each download was built from HendrikDoludda/bookserver-front-end@…", linking the app's commit

## While developing

- [ ] With the server running (`cargo run`, no page needed), [`run-web`](../../bookserver-front-end/docs/run-deploy/web.md#commands) in the app's folder opens the page in a Chrome of its own, at an address like `localhost:5xxxx`, and you can sign in there
