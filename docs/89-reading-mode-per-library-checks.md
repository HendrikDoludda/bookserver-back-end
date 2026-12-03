# Reading mode per library — checks

## Server

Back up the database before the server's next start, which runs migration 23. The backup file
must not exist yet; change `before-0023` if it does:

`sqlite3 "$HOME/Library/Application Support/com.hendrikdoludda.bookserver/app_data.sqlite" "VACUUM INTO '$HOME/Library/Application Support/com.hendrikdoludda.bookserver/backup-before-0023.sqlite'"`

- [ ] `backup-before-0023.sqlite` lies in that folder
- [ ] Stop and restart the server — `cargo run` rebuilds it: its log says `Applied migration 0023 library_reading_modes`

## App

Run the app on this Mac — [`run-macos`](../../bookserver-front-end/docs/run-deploy/local.md#commands)
in the app's folder — signed in as an admin; a new build asks for the keychain: enter your Mac
password and click Always Allow.

Make a manga library first: Manage → Libraries → New library, name "Manga test", type Manga; find
"bobby" in the series search and tick the series of `bobby_make_believe_sample.cbz` (from
`~/Documents/BookserverTest/sample_reading_media`, no ComicInfo.xml); Save.

- [ ] A right click on a library's card on the home screen opens a menu: "Reading mode" over Right to left, Left to right, Continuous scroll and Default, Default ticked, and "Edit library" under a line
- [ ] From the "Manga test" card, the bobby series' CBZ opens right to left: the reader's mode button shows Right to left ticked
- [ ] Right click "Manga test" → Continuous scroll: opened again, the menu has it ticked, and the same book now scrolls
- [ ] In the reader, Left to right through its mode button; close the book and open it again: still left to right — the series' own mode beats the library's
- [ ] Right click "Manga test" → Default: Default is ticked again, and the book stays left to right
- [ ] Settings → Language → Deutsch: the menu reads "Lesemodus" over the modes and "Standard"
- [ ] Clean up: Manage → Libraries → "Manga test" → Delete; the series and its book stay
