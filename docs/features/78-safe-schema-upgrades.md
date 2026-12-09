# Safe schema upgrades

State: not started

Upgrading the server must never cost data: back the database up before a new version migrates
it, and refuse to start against a schema newer than the binary knows. Today `migrations::run`
applies whatever is missing, with no backup and no check for versions it doesn't know.

## Build
- [ ] 2 h · When the database isn't fresh and a migration is pending, `Database::open` first writes a backup with `VACUUM INTO` — copying the `.sqlite` file is not a valid backup under `journal_mode = WAL` — to `backups/app_data-before-<NNNN>-<YYYYMMDD-HHMMSS>.sqlite` in the data folder, `NNNN` the first pending migration; a backup that fails stops the start. Every backup is kept; ARCHITECTURE.md's data-folder rule, `packaging/README.txt` and `run-deploy/local.md` name the folder [BE]
- [ ] 1 h · `migrations::run` refuses to start when `MAX(version)` in `schema_migrations` is higher than the last known migration, with its own `DatabaseError` variant and a startup error naming the backup folder [BE]
- [ ] 0.5 h · Check by hand: when a new version brings a migration, the backup taken before it exists and opens in `sqlite3` with the old schema version
