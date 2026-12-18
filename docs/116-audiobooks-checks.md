# 116 · Audiobooks — checks

With the server from this change and the app as it is now.

- [ ] Start the server on your own database: it writes a backup into the data folder's `backups/` and starts, migrated to version 33
- [ ] Copy one of your FLAC audiobook folders, with its cover image, into a scanned folder that also holds an EPUB or CBZ of the same title, and scan: the audiobook is one book named after its folder, in a series of its own beside the other one's
- [ ] Replace one of that audiobook's tracks with another file under the same name and scan again: the scan report counts the book as updated
- [ ] In the app, the audiobook's card shows as an unsupported format, and its library and series still open
- [ ] Scan your audiobook folders and note the scan report's bytes hashed and its slowest books
- [ ] Scan the Kizumonogatari folder again (the first scan after this change reads every book's details once more): in the database its row has the display title "KIZUMONOGATARI - Audiobook", the author "NISIOISIN, VOFAN", no narrator and a `duration_ms` of its tracks' lengths added up — the four in Downloads alone make 1 440 806 (24:01) — and it keeps the fallback cover
- [ ] Put a `cover.jpg` into that folder and scan: the book shows it as its cover
- [ ] Put an audiobook into a scanned folder as `Book/CD1/…` and `Book/CD2/…` and scan: it is one book named after `Book`, its length both discs' together; add a track to `CD2` and let the watcher scan it: still one book, now longer, and no book named after `CD2`
- [ ] In the app, merge the audiobook's series into the series of an ebook of the same title: the app shows "Audiobooks and other books can't share a series…" and both series stay as they were
- [ ] Make a library of the type Audiobooks (the app shows it as Others until its own update), put the audiobook's series into it, and look its series up online: Open Library and Wikidata are offered, Open Library first
- [ ] In the app's upload screen, pick a folder of MP3s and a `cover.jpg` for a new folder `Dune v02` inside a scanned folder: with the app as it is now, the preview fails (it can't read the new kinds); with the server's API alone (`POST /api/v1/directories/{id}/upload_previews`), the MP3s preview as `track` and the image as `cover`, all joining one book "Dune" v2
- [ ] With a session token, `curl http://localhost:8080/api/v1/books/ID/tracks -H 'Authorization: Bearer TOKEN'` for one of your M4B audiobooks with chapters: its chapters come with their names and starts, as your player shows them; for a FLAC folder, one entry per track, each with its length
- [ ] Open `http://localhost:8080/api/v1/books/ID/tracks/1` in a browser with the session (Firefox or Chrome with a header extension, or `curl -o track.flac …` and open the file): the track plays, and in the browser seeking to its middle starts there at once
