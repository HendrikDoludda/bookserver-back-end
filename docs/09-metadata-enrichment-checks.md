# 09 Metadata enrichment — hand checks

## Step 10 · Finding a series' details online, in the app (asks the real AniList, and changes Vinland Saga)
- [ ] Stop the server and start it again with `cargo run` — the new texts and the cover-address check are compiled in
- [ ] Back up the database first, as using an entry replaces a real series' details: `sqlite3 "$HOME/Library/Application Support/com.hendrikdoludda.bookserver/app_data.sqlite" "VACUUM INTO '$HOME/Library/Application Support/com.hendrikdoludda.bookserver/backup-before-09-step-10.sqlite'"` prints nothing, and the file `backup-before-09-step-10.sqlite` is now in that folder
- [ ] Start the app from `bookserver-front-end` with `flutter run -d macos` — the new screen is compiled in — and sign in as your admin
- [ ] User menu → Manage → Series → Vinland Saga: the form has "Find details online" above "Merge into another series"
- [ ] Change the form's description to `test` and Save; open Vinland Saga again: its description reads `test`
- [ ] Find details online: a screen of that name opens with `Vinland Saga` in Search and lists AniList's entries — each with its cover (a grey placeholder where there is none), title, years such as `2005–2025`, authors and the start of its description; `Exact title` shows under the entry named exactly Vinland Saga, and only there
- [ ] Change the search to `Vinland` and press Enter: another list; change it to `xyzzy nothing` and click the magnifier: `Nothing found. Try another search.`
- [ ] Search `Vinland Saga` again and click its entry: `Use the details of Vinland Saga?`; Cancel leaves the list as it was
- [ ] Click it again and Use: the search and the form both close, and the list of series shows
- [ ] Open Vinland Saga again: its description is AniList's again, not `test`
- [ ] Back on the home screen, Manga test shows Vinland Saga with AniList's cover
- [ ] User menu → Manage → Series → Hellboy BPRD (only in a books library) → Find details online: `No online source covers the library type of this series.` and no list
