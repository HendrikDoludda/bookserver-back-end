# 116 · Audiobooks — checks

With the server and the app from this change.

- [ ] Start the server on your own database: it writes a backup into the data folder's `backups/` and starts, migrated to version 33
- [ ] Copy one of your FLAC audiobook folders, with its cover image, into a scanned folder that also holds an EPUB or CBZ of the same title, and scan: the audiobook is one book named after its folder, in a series of its own beside the other one's
- [ ] Replace one of that audiobook's tracks with another file under the same name and scan again: the scan report counts the book as updated
- [ ] In the app, the audiobook's card menu offers no Download, and its library and series open as the others do
- [ ] Scan your audiobook folders and note the scan report's bytes hashed and its slowest books
- [ ] Scan the Kizumonogatari folder again (the first scan after this change reads every book's details once more): in the database its row has the display title "KIZUMONOGATARI - Audiobook", the author "NISIOISIN, VOFAN", no narrator and a `duration_ms` of its tracks' lengths added up — the four in Downloads alone make 1 440 806 (24:01) — and it keeps the fallback cover
- [ ] Put a `cover.jpg` into that folder and scan: the book shows it as its cover
- [ ] Put an audiobook into a scanned folder as `Book/CD1/…` and `Book/CD2/…` and scan: it is one book named after `Book`, its length both discs' together; add a track to `CD2` and let the watcher scan it: still one book, now longer, and no book named after `CD2`
- [ ] In the app, merge the audiobook's series into the series of an ebook of the same title: the app shows "Audiobooks and other books can't share a series…" and both series stay as they were
- [ ] In the app's library form, make a library of the type Audiobooks, put the audiobook's series into it, and look its series up online: Open Library and Wikidata are offered, Open Library first
- [ ] In the app's upload screen, pick a folder of MP3s and a `cover.jpg` for a new folder `Dune v02` inside a scanned folder: the MP3s show the Track icon and the image the Cover image icon (hover or long-press for the name), all as one new series "Dune" v2
- [ ] With a session token, `curl http://localhost:8080/api/v1/books/ID/tracks -H 'Authorization: Bearer TOKEN'` for one of your M4B audiobooks with chapters: its chapters come with their names and starts, as your player shows them; for a FLAC folder, one entry per track, each with its length
- [ ] Open `http://localhost:8080/api/v1/books/ID/tracks/1` in a browser with the session (Firefox or Chrome with a header extension, or `curl -o track.flac …` and open the file): the track plays, and in the browser seeking to its middle starts there at once
- [ ] On a machine with Android Studio, build the APK (`build-apk` in the app's `docs/run-deploy/android.md`) and install it: the app starts, and a video from a media server still plays and pauses when another app starts playing sound
- [ ] In the macOS app, open one of your FLAC audiobooks from its card and press Play: it plays from the start; Forward 30 near a track's end goes on into the next track, Back 15 at a track's start back into the one before, and dragging the bar to the middle goes there once you let go
- [ ] Open an M4B with chapters: the chapter under the cover follows the playing, the list (top right) shows each chapter's name and start, the one playing marked, and choosing one plays from there
- [ ] Leave the player with Back while it plays: the book plays on; tap its card again: the same screen, still playing, from where it is
- [ ] On the phone, play an audiobook, then play a video in another app: the audiobook pauses; play it again and unplug the headphones (or disconnect the Bluetooth ones): it pauses
- [ ] In the macOS app, set the player's Speed to 1.5×: the voice is faster at the same pitch; quit the app, start it again and play the book: still 1.5×. Set the sleep timer to 5 min and play: its button counts down, the sound fades out over the last 10 s and the book pauses; play again at full sound. Set End of chapter: it pauses where the next chapter starts
