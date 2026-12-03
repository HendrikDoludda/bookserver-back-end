# Reading mode per library — checks

## Server

Back up the database before the server's next start, which runs migration 23. The backup file
must not exist yet; change `before-0023` if it does:

`sqlite3 "$HOME/Library/Application Support/com.hendrikdoludda.bookserver/app_data.sqlite" "VACUUM INTO '$HOME/Library/Application Support/com.hendrikdoludda.bookserver/backup-before-0023.sqlite'"`

- [ ] `backup-before-0023.sqlite` lies in that folder
- [ ] Stop and restart the server — `cargo run` rebuilds it: its log says `Applied migration 0023 library_reading_modes`

The app's checks follow with step 5.
