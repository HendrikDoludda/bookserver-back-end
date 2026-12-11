# Safe schema upgrades — checks

The first start of this build moves your database from migration 0027 to 0030 (`series_scores`,
`admin_account_controls`, then `checkpoints`), with one backup before all three.
This check therefore belongs to whichever start comes first, including one for another check
file. From then on a build from before it refuses the database, and the backup is the way back.

- [ ] Stop the server and start it again — [`run`](run-deploy/local.md#commands). The start log shows `Backed up the database to …/backups/app_data-before-0028-<date>-<time>.sqlite before migration 0028`, then `Applied migration 0028 series_scores`, `Applied migration 0029 admin_account_controls` and `Applied migration 0030 checkpoints`
- [ ] `ls ~/Library/Application\ Support/com.hendrikdoludda.bookserver/backups/` lists that one file
- [ ] `sqlite3 ~/Library/Application\ Support/com.hendrikdoludda.bookserver/backups/app_data-before-0028-*.sqlite "SELECT MAX(version) FROM schema_migrations"` prints `27`
- [ ] `sqlite3 ~/Library/Application\ Support/com.hendrikdoludda.bookserver/app_data.sqlite "SELECT MAX(version) FROM schema_migrations"` prints `30`
- [ ] Stop the server and start it again: this time the log has no `Backed up` line, and `backups/` still holds one file
