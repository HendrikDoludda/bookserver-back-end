# Commands

The database paths are the macOS default data folder; with `DATA_DIR` set, use that folder.

| Command | What it does | Destructive |
|---|---|---|
| `cargo check` | Type-check without building | no |
| `cargo build` | Build the server | no |
| `cargo test` | Run the automated tests | no |
| `cargo clippy` | Lint | no |
| `cargo fmt` | Format the code | no |
| `cd tests/fixtures/audio && sh -c 'S="-n -f lavfi -i anullsrc=r=8000:cl=mono -t 1 -map_metadata -1 -fflags +bitexact -flags +bitexact"; ffmpeg $S silence.flac && ffmpeg $S -c:a libmp3lame -b:a 8k silence.mp3 && ffmpeg $S -c:a aac -b:a 8k -f ipod silence.m4b'` | Make the audio tests' silent one-second fixtures, untagged; `-n` keeps a file that is already there. Needs ffmpeg with `libmp3lame` | no |
| `cd tests/fixtures/audio && sh -c 'S="-n -f lavfi -i anullsrc=r=8000:cl=mono -i chapters.ffmetadata -t 3 -map 0:a -map_metadata 1 -fflags +bitexact -flags +bitexact"; ffmpeg $S -c:a aac -b:a 8k -f ipod chapters.m4b && ffmpeg $S -c:a libmp3lame -b:a 8k chapters.mp3'` | Make the chapter tests' fixtures: three seconds of silence marking the chapters of `chapters.ffmetadata`, in an M4B's chapter track and `chpl` list and an MP3's `CHAP` frames; `-n` keeps a file that is already there. Needs ffmpeg with `libmp3lame` | no |
| `cargo install cargo-about --locked --features cli` | Install `cargo about`, once per machine — without the `cli` feature it installs no command | no |
| `cargo about generate --locked --fail about.hbs -o target/THIRD_PARTY_LICENSES.html` | Check every shipped crate's licence against `about.toml` and render their notices; stops, naming the crate, when a licence isn't accepted | no |
| `cargo install cargo-audit --locked` | Install `cargo audit`, once per machine | no |
| `cargo audit` | Check `Cargo.lock` against the RustSec advisories, as the release does before it ships; fails, naming the crate and the fixed version, on a listed vulnerability | no |
| `mkdir -p ~/bookserver-tls && openssl req -x509 -newkey rsa:2048 -nodes -keyout ~/bookserver-tls/key.pem -out ~/bookserver-tls/cert.pem -days 7 -subj /CN=localhost -addext subjectAltName=DNS:localhost` | Make a self-signed certificate for `localhost`, good for 7 days, and its key in `~/bookserver-tls/`, for [`run-https`](run-deploy/local.md#commands); a browser warns about it. Writes over the two files of an earlier run | no |
| `rustup target add aarch64-apple-darwin x86_64-apple-darwin` | Add both Mac CPU types as build targets, once per Mac — the macOS download holds both | no |
| `scripts/package.sh macos-universal ../bookserver-front-end/build/web` | Build the macOS download into `target/dist/`, with the admin page as the app's [web deploy steps](../../bookserver-front-end/docs/run-deploy/web.md) 1–2 leave it; `windows-x64` and `linux-x64` build on those systems (Git Bash on Windows). Needs `cargo about` and `jq` | no |
| `sqlite3 "$HOME/Library/Application Support/com.hendrikdoludda.bookserver/app_data.sqlite" "VACUUM INTO '$HOME/Library/Application Support/com.hendrikdoludda.bookserver/backup-NAME.sqlite'"` | Back up the database into a new file, with a `NAME` of your choice — a consistent copy even while the server runs; the file must not exist yet | no |
| `sqlite3 -cmd ".timeout 5000" "$HOME/Library/Application Support/com.hendrikdoludda.bookserver/app_data.sqlite" "BEGIN IMMEDIATE; INSERT INTO books_fts (books_fts) VALUES ('delete-all'); INSERT INTO books_fts (rowid, title, display_title, author, tags, numbers) SELECT * FROM books_search_text; INSERT INTO series_fts (series_fts) VALUES ('delete-all'); INSERT INTO series_fts (rowid, name) SELECT id, name FROM series; COMMIT;"` | Rebuild the search index from the stored books and series, in one transaction, for an index out of step with them; the books and series stay as they are. Needs sqlite3 3.43 or newer | no |
| `sqlite3 "$HOME/Library/Application Support/com.hendrikdoludda.bookserver/app_data.sqlite" "PRAGMA foreign_keys = ON; BEGIN; DELETE FROM library_elements; DELETE FROM books; DELETE FROM series; COMMIT;"` | Empty the catalog — every series and book row, with what hangs on them: users' reading modes, progress and plans to read, and the series' metadata matches and merged keys — and keep accounts, sessions, settings, the added folders and the libraries; stop the server first. The next scan fills each folder's library again; libraries filled by hand stay empty. The `PRAGMA` makes the deletes clear what depends on them, as the server's do; cover files stay in `covers/` | yes |
| `rm -f "$HOME/Library/Application Support/com.hendrikdoludda.bookserver/app_data.sqlite"*` | Delete the database and its WAL files — every account, session and catalog row; the next start recreates it, empty, from the migrations | yes |
