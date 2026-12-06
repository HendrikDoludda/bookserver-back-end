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

## While developing

- [ ] With the server running (`cargo run`, no page needed), [`run-web`](../../bookserver-front-end/docs/run-deploy/web.md#commands) in the app's folder opens the page in a Chrome of its own, at an address like `localhost:5xxxx`, and you can sign in there
