# Book chapters — checks

## Server

Back up the database before the server's next start, which runs migration 24. The backup file
must not exist yet; change `before-0024` if it does:

`sqlite3 "$HOME/Library/Application Support/com.hendrikdoludda.bookserver/app_data.sqlite" "VACUUM INTO '$HOME/Library/Application Support/com.hendrikdoludda.bookserver/backup-before-0024.sqlite'"`

- [ ] `backup-before-0024.sqlite` lies in that folder
- [ ] Stop and restart the server — `cargo run` rebuilds it: its log says `Applied migration 0024 book_chapters`

## App

Run the app on this Mac — [`run-macos`](../../bookserver-front-end/docs/run-deploy/local.md#commands)
in the app's folder — signed in as an admin; a new build asks for the keychain: enter your Mac
password and click Always Allow.

- [ ] A scanned PDF with a printed contents page — `A throne stolen V1`, if it has one: the contents button shows, also without an outline of its own, and Add chapter opens at the page on screen, as "Page X of Y" counts it
- [ ] Type three chapters from its printed contents page, each with the reader's number for its page: each goes to its page, and the sheet lists them by page — between the PDF's own outline entries, if it has any
- [ ] Edit one — a new name and page — and the sheet shows the change at once; Remove another, and it's gone at once
- [ ] An empty name, or a page of 0, one past the last or not a number, says so under its field, and nothing is saved
- [ ] With two pages on, Add chapter starts at the pair's first page, and a chapter goes to the pair that holds its page
- [ ] Hellboy BPRD Vol. 1: add a chapter on page 3; it goes there left to right, right to left, and in continuous scroll, where page 3's top comes to the top
- [ ] `dessertoftheday.epub`: a chapter sits among the book's own contents by its page and goes there
- [ ] `fitzgerald-great-gatsby V1.epub`, a flowing book: its contents list only its own entries, with no Add chapter
- [ ] Signed in as a member — another account: the chapters show and go to their pages, with no Add chapter, edit or remove
- [ ] A book that leaves the catalog takes its chapters along. Count the chapters — `sqlite3 "$HOME/Library/Application Support/com.hendrikdoludda.bookserver/app_data.sqlite" "SELECT COUNT(*) FROM book_chapters"` — then add one to `Elf_Receiver_Radio-Craft_August_1936` (in `sample_reading_media`) and move its file out: `mv "$HOME/Documents/BookserverTest/sample_reading_media/Elf_Receiver_Radio-Craft_August_1936.cbz" "$HOME/Desktop/"`. Once the folder was scanned and the book is gone from the app, the count is what it was before the add. Move it back — `mv "$HOME/Desktop/Elf_Receiver_Radio-Craft_August_1936.cbz" "$HOME/Documents/BookserverTest/sample_reading_media/"` — and it returns without chapters
