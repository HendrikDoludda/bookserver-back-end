# 124 · Sort by last modified — checks

With the server and the app from this change, on a book library you know.

- [ ] Sort and filter offers Last modified in a library's series and in a series' books; picked, it starts Descending
- [ ] `touch` one book's file and rescan: its series comes first in the library under Last modified, and the book first in its series
- [ ] `touch -t 196501010000` one book's file and rescan: in its series it comes last under Last modified, Ascending and Descending alike
- [ ] Ascending turns both lists; the choice is still there after closing and reopening the app
- [ ] The label reads "Last modified" in English and "Zuletzt geändert" in German
- [ ] The new app against a server from before this change says the server is too old

On your Plex, Jellyfin and Emby, with the app from this change.

- [ ] A show library's Sort and filter offers Latest episode; picked, the show whose newest episode was added last comes first, and Ascending turns it
- [ ] Note any server whose show library fails to load or ignores the order under Latest episode
- [ ] A movie library offers no Latest episode while it is chosen, lists by Recently added with that chip chosen, and a show library opened afterwards is still by Latest episode
