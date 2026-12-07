# Theming & branding — checks

Run the app on this Mac — [`run-macos`](../../bookserver-front-end/docs/run-deploy/local.md#commands)
in the app's folder — signed in to this server; a new build asks for the keychain: enter your Mac
password and click Always Allow. System Settings → Appearance switches the Mac between Light and
Dark, and the app follows at once.

## Light — orange

- [ ] Home: each card — the libraries and both shortcuts — is a gray card with rounded corners and a thin orange line round its cover and name; a shortcut's icon is orange on white
- [ ] A series with a book you've started and one you've finished: the started cover has an orange bar on a white track along its bottom, the finished one a black check on an orange circle at its top right
- [ ] Manage → Libraries → a library: "Search adult entries" switched on is orange with a black knob, a ticked folder an orange box with a black tick; Save and Cancel are a darker orange
- [ ] Moth Patrol, Volume 1, on its last page: "Next: Volume 2" is an orange button with black text
- [ ] The Lantern Keepers, or any flowing EPUB with a link in its text, such as its own contents: the links are the darker orange
- [ ] Nothing in the app is tinted: pages, bars, menus and dialogs are plain grays, and errors still red

## Dark — cyan

- [ ] The same five places in Dark: cards, shortcut icons, bars, checks, the switch, the tick, Next and text buttons in cyan, black on the cyan ones, on plain dark grays
- [ ] The EPUB in Dark: the book's own text colours and backgrounds give way to light text on the dark page, and the links are cyan

## The web page

- [ ] Build and serve the page as [06's checks](06-admin-web-view-checks.md) say, then http://localhost:8080/admin/ in Chrome: signed in, Manage → Libraries → a library shows the orange in Light and the cyan in Dark, as the app does

## One place

- [ ] In the app's `lib/ui/theme.dart`, change `_darkHighlight` to `Color(0xFFA3E635)`, a lime, and press `R` in the terminal running the app: in Dark every border, bar, check, switch, tick, shortcut icon and Next turns lime. Change it back and press `R` again
