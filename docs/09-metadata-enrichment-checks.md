# 09 Metadata enrichment — hand checks

## Steps 11 and 11a · Library form and series details, in the app
- [ ] Stop the server and start it again with `cargo run` — the new texts are compiled in
- [ ] Back up the database first, as a library's pass can fill in series: `sqlite3 "$HOME/Library/Application Support/com.hendrikdoludda.bookserver/app_data.sqlite" "VACUUM INTO '$HOME/Library/Application Support/com.hendrikdoludda.bookserver/backup-before-09-step-11.sqlite'"` prints nothing, and the file `backup-before-09-step-11.sqlite` is now in that folder
- [ ] Start the app from `bookserver-front-end` with `flutter run -d macos` and sign in as your admin
- [ ] User menu → Manage → Libraries → New library (the + button): Type offers `Manga`, and the form has neither `Search adult entries` nor `Fetch details online`; leave it with Back
- [ ] Open the `Manga test` library that holds Vinland Saga (id 15 when I looked; the other one, 14, is empty): Type reads `Manga`, `Search adult entries` is off, and `Fetch details online` has its explanation under it
- [ ] Turn `Search adult entries` on and Save; open the library again: it is on, and `sqlite3 "$HOME/Library/Application Support/com.hendrikdoludda.bookserver/app_data.sqlite" "SELECT adult_metadata FROM library WHERE id = 15"` shows `1`. Turn it off again and Save: the same command shows `0`
- [ ] In that library's form, click `Fetch details online`: `Fetching details in the background.` shows at the bottom, and the form stays open
- [ ] Open `Favorites`, a books library, and click `Fetch details online`: `No online source covers this type of library yet.`
- [ ] Back on the home screen, open `Manga test`, then Vinland Saga: above its books show `2005–2025`, `Makoto Yukimura`, its description cut after 4 lines with `More` under it, and its tags as chips, each once
- [ ] Click `More`: the whole description shows, with `Less` under it; `Less` cuts it again
- [ ] Open a library holding `plath bell jar`, then that series: only its books show, nothing above them
- [ ] Sign in as a member (or ask one to): Vinland Saga's screen shows the same details
