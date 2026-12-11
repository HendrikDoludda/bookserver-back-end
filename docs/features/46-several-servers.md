# Several servers

State: not started

The app connects to its main server, as today, and to more servers added from its screens, each
with a sign-in of its own.

## Build
- [ ] 3 h · One secure-storage record per server — its origin, its [local address](103-local-and-remote-addresses.md), device id and session tokens — with the main one marked; the one record kept today becomes the main server's on the first start after the update [FE]
- [ ] 4 h · One session per server, each with an API client of its own, so one server's tokens never reach another; every screen takes the session of the server it shows [FE]
- [ ] 3 h · Add a server: its address, checked as the main server's is, then its sign-in [FE]
- [ ] 3 h · Switch servers, from where the server-list decision puts them; each opens its own library grid [FE]
- [ ] 1 h · Remove an additional server: the app signs out there and deletes its record and its [downloads](39-offline-download.md) [FE]
- [ ] 2 h · The app's texts and language come from one server's catalog, per the catalog decision [FE]
- [ ] 0.5 h · Texts for adding, switching and removing servers, English and German [BE]
- [ ] 1 h · Check by hand: two servers signed in and switched between, both still signed in after a restart; removing one leaves the other signed in

## Open decisions
- [ ] The app's texts and language come from a server's catalog — whose? — blocks: the texts task. Suggested: the main server's; the others' catalogs aren't loaded.
- [ ] Where are the servers listed? — blocks: switching servers. Suggested: a section in the library sidebar, and a server menu in Home's top bar, which has no sidebar.
- [ ] What happens when the main server is removed? — blocks: removing a server. Suggested: the oldest remaining server becomes the main one; with none left, the app asks for a server, as on a first start.
