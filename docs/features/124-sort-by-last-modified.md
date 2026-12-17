# Sort by last modified

State: in progress

Every book sort sheet offers "Last modified": a series' books by their file's modification date on
disk, a library's series by their most recently modified book. A show library offers "Latest
episode" in its place, by its newest episode; no media server sorts by a file's date.

## Build
- [x] 2 h · `sort=modified` on `GET /libraries/{id}/series`: `SeriesOrder::Modified`, descending at the start, by the newest `last_modified` of a series' books; a series without one last either way, equal ones by name [BE]
- [x] 1 h · `sort=modified` on `GET /series/{id}/books`: `BookOrder::Modified`, descending at the start, by `last_modified`; a book without one last either way, equal ones in reading order [BE]
- [x] 0.25 h · API version 12 [BE]
- [x] 0.5 h · Texts for "Last modified" in the sort sheets, English and German [BE]
- [x] 2 h · The series' and books' sort sheets offer Last modified, sent as `modified`; the app built for API version 12 [FE]
- [x] 0.25 h · Texts for "Latest episode", English and German [BE]
- [x] 2.5 h · A show library's sort sheet offers Latest episode, descending at the start — Jellyfin's and Emby's `DateLastContentAdded`, Plex's `episode.addedAt`; a movie library neither offers it nor sorts by it, listing by Recently added while it is the device's choice, which stays for show libraries [FE]
