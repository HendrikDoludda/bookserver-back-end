# Security hardening

State: in progress

The hardening a LAN + Tailscale home server actually needs: secrets and the database readable
only by their owner, and served files kept inside the library folders. What only matters on the
open internet came with public hosting.

## Build
- [x] 1 h · Write `secrets.toml` owner-only (`0600`): the temp file is created with `create_new` and mode `0o600` before the rename — after removing one a crash left behind — so the real path is never readable by others; an existing file with wider permissions is narrowed at every start, with a warning; Unix only (`#[cfg(unix)]`) [BE]
- [ ] ? h · Create the SQLite file owner-only (`0600`) [BE]
- [x] 1 h · Use the signing key: `Secrets::signing_key()` decodes it (anything but 32 bytes stops the server at start), and `main.rs` derives the TOTP encryption key from it into `CoreState` (`TotpCipher`) [BE]
- [x] 2 h · Serve only files inside their directory: `request_file` hands the stored `file_path` straight to `ServeFile` — canonicalize the book's path and its directory's, and a cover's path and the cover folder, compare with `Path::starts_with` (it compares whole components, so `/books-secret` doesn't match `/books`), and answer 404 otherwise, as the TODO at the top of `api_caller/library.rs` asks. Required once uploads put user-influenced names on disk [BE]
- [x] 0.5 h · The scan follows no symlink, to a file or a folder: a book read through one could lie outside its directory, and its page 1 would be served as its cover [BE]
- [x] 1 h · `cargo audit` in `release.yml`: a job of its own on Ubuntu that the release waits for, so no version ships with a dependency RustSec lists as vulnerable; commands.md runs it locally [BE]
- [x] 1 h · Dependencies cleared for `cargo audit`: zip 9 (an entry name it can't decode is skipped), rusqlite 0.43 with r2d2_sqlite 0.38 (bundled SQLite 3.54.1), mail-send without its `dkim` feature, `cargo update` for the rest [BE]
- [ ] ? h · Upgrade a password hash on login when its stored Argon2 parameters differ from the current defaults — `validate_submitted_password` already parses the PHC string; re-hash while the plaintext is still in scope (low priority) [BE]
- [ ] ? h · Configure CORS (`tower_http::cors::CorsLayer`, no new crate) once a browser client on another origin calls the API [BE]
- [ ] ? h · Open served files, and place uploads, through folder handles on Unix (`openat`/`renameat`), so a folder swapped for a symlink between the check and the open can't redirect a read or a write; Windows keeps today's check (`served_files.rs` `inside`) [BE]
- [ ] ? h · Answer only requests whose `Host` is allowed — `localhost`, the server's own addresses, its Tailscale name — so a site that rebinds its name to the server's address (DNS rebinding) can't call it from an admin's browser [BE]
- [ ] 1.5 h · At start, check that the stored two-factor secrets open with the key derived from `token_signing_key`, and stop with an error naming that setting when one doesn't — a changed key otherwise locks every two-factor user out without a word [BE]
- [ ] ? h · A way to change `token_signing_key` that first re-encrypts every stored two-factor secret under the new key; it uses `previous_token_signing_key` and its expiry date in `Secrets` (`config.rs`), today only written empty and never read, or removes them [BE]
- [ ] ? h · Drop the unmaintained `paste` (RUSTSEC-2024-0436), which only `lofty` brings in: update `lofty` once a version without it is out, so `cargo audit` no longer names it [BE]
- [ ] ? h · Check by hand: `ls -l` shows `-rw-------` on the SQLite file, and another local user can't read it
- [x] 0.25 h · Check by hand: after the dependency update, a CBZ and an EPUB still open and turn pages, and the test mail arrives
