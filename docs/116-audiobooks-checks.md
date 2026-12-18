# 116 · Audiobooks — checks

With the server from this change and the app as it is now.

- [ ] Start the server on your own database: it writes a backup into the data folder's `backups/` and starts, migrated to version 33
- [ ] Copy one of your FLAC audiobook folders, with its cover image, into a scanned folder that also holds an EPUB or CBZ of the same title, and scan: the audiobook is one book named after its folder, in a series of its own beside the other one's
- [ ] Replace one of that audiobook's tracks with another file under the same name and scan again: the scan report counts the book as updated
- [ ] In the app, the audiobook's card shows as an unsupported format, and its library and series still open
- [ ] Scan your audiobook folders and note the scan report's bytes hashed and its slowest books
- [ ] Scan the Kizumonogatari folder again (the first scan after this change reads every book's details once more): in the database its row has the display title "KIZUMONOGATARI - Audiobook", the author "NISIOISIN, VOFAN", no narrator and a `duration_ms` of its tracks' lengths added up — the four in Downloads alone make 1 440 806 (24:01) — and it keeps the fallback cover
- [ ] Put a `cover.jpg` into that folder and scan: the book shows it as its cover
