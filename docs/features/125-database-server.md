# Database server instead of SQLite

State: blocked

**Blocked:** which database server it moves to is undecided; the task for long id lists can be built before that.

The server's data moves from the embedded SQLite file to a separate database server — MySQL,
MariaDB or PostgreSQL — so the server keeps up with large libraries.

## Build
- [ ] 1.5 h · Every query that takes a list of ids binds the whole list as one value — SQLite's `json_each`, later the chosen server's equivalent — never one placeholder per id: the core's `extract_batch`, books' `db_reading_progress::of_books` and music's four list queries in `db_music.rs`; a list of 40 000 ids reads in one statement, which today's 32 766-placeholder limit refuses [BE]

## Open decisions
- [ ] MySQL/MariaDB or PostgreSQL? — blocks: every task of the move
- [ ] Does SQLite stay the default for a server on one machine with the database server as an option — two backends to build and test — or is it replaced? — blocks: every task of the move
- [ ] How does an existing server's data move over: a one-time copy at start, or an export and import by hand? — blocks: the move of an existing server's data
- [ ] What replaces the FTS5 search indexes (books' and music's) and their accent folding? — blocks: search on the new database

## Missing information
- [ ] Where a large library gets slow today: SQLite's reads, its one writer during a scan, or the browse lists reading a whole library into Rust before they sort and page — answered by: measuring a generated library of, say, 50 000 albums and series
