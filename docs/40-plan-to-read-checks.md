# Plan to read — checks

- [ ] Back up the database before the server takes migration 22 — `sqlite3 "$HOME/Library/Application Support/com.hendrikdoludda.bookserver/app_data.sqlite" "VACUUM INTO '$HOME/Library/Application Support/com.hendrikdoludda.bookserver/backup-before-0022.sqlite'"`
- [ ] Stop and restart the server (`cargo run`): its log shows `Applied migration 0022 plan_to_read`, and the app still opens your libraries, a series and a search as before
