# Book chapters — checks

## Server

Back up the database before the server's next start, which runs migration 24. The backup file
must not exist yet; change `before-0024` if it does:

`sqlite3 "$HOME/Library/Application Support/com.hendrikdoludda.bookserver/app_data.sqlite" "VACUUM INTO '$HOME/Library/Application Support/com.hendrikdoludda.bookserver/backup-before-0024.sqlite'"`

- [ ] `backup-before-0024.sqlite` lies in that folder
- [ ] Stop and restart the server — `cargo run` rebuilds it: its log says `Applied migration 0024 book_chapters`
