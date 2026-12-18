# Downloadable builds

State: blocked

**Blocked:** its last check needs a Windows Pro machine (Windows Sandbox).

A zip per platform — macOS (Intel and Apple Silicon in one), Windows x64, Linux x64 — holding
the server, PDFium, the admin page, a README, `LICENSE` and the licence notices, built by GitHub Actions for each version
tag and published on this repo's Releases. The server keeps everything it writes in one data
folder, so it runs from wherever it was unpacked. Docker and HTTPS inside the server are
[52](52-packaging-and-deployment.md), the installers [112](112-desktop-installers.md).

## Build
- [x] 2 h · One data folder holds the database (`app_data.sqlite`), the covers (`covers/`) and `secrets.toml`: `DATA_DIR`, else the OS's local data folder for the identifier `com.hendrikdoludda.bookserver` (`ProjectDirs::from("com", "hendrikdoludda", "bookserver")`); a `DATA_DIR` that isn't a folder stops the start, naming it [BE]
- [x] 0.5 h · Log the version (`Cargo.toml`'s) and the data folder at start [BE]
- [x] 1 h · The fallback cover `example-cover.png` is compiled into the binary and written into the cover folder when it is missing [BE]
- [x] 1 h · Bind PDFium from the binary's folder first, then the working directory, then the system's library path [BE]
- [x] 0.5 h · `BIND_ADDRESS` defaults to `127.0.0.1` [BE]
- [x] 0.5 h · SQLite compiled into the binary (`rusqlite` feature `bundled`) [BE]
- [x] 0.5 h · MIT licence: `LICENSE` in this repo and the app's, `license = "MIT"` in `Cargo.toml`, and a License section in both READMEs [BE] [FE]
- [x] 2 h · Licence check and notices: `cargo about` accepts only the licences listed in `about.toml` and renders `THIRD_PARTY_LICENSES.html` [BE]
- [x] 1 h · `packaging/README.txt`, shipped in every download: starting the server on each OS, the setup code, the data folder and the settings, `tailscale serve`, and that the server is MIT-licensed (`LICENSE` beside it) [BE]
- [x] 2 h · `scripts/package.sh <platform> <page>`: the release binary as `bookserver` (macOS: both CPUs joined by `lipo`, ad-hoc signed), PDFium `chromium/7543` (`pdfium-mac-univ.tgz`, `pdfium-win-x64.tgz`, `pdfium-linux-x64.tgz`) checked against a pinned SHA-256 — its macOS library ships unsigned, so it is ad-hoc signed —, the README, `LICENSE`, the licence notices, PDFium's own (`LICENSE` and `licenses/` from its archive) in `pdfium/`, and every shipped crate's `NOTICE` file in `notices/`, zipped (`.tar.gz` on Linux) [BE]
- [x] 3 h · `.github/workflows/release.yml`: the tests on Ubuntu, macOS and Windows, a package per platform, and for a `v*` tag that matches `Cargo.toml`'s version a draft GitHub Release with the zips [BE]
- [x] 0.5 h · The tests compile on Windows: Unix-only test code under `#[cfg(unix)]`, and the watcher's non-UTF-8 case on Windows too (a lone UTF-16 surrogate) [BE]
- [x] 0.5 h · The tests pass on Windows: the walk test compares relative names joined by `/`, the rename and copy tests build their paths part by part, and the test of rows stored relative to the server's folder (only ever stored on Unix) and the three folder-replacement tests ([84](84-network-shares-and-removable-drives.md)) run on Unix only [BE]
- [x] 1 h · Release builds of the app accept `http://` to `localhost`, `127.0.0.1` and `::1`; every other address still needs `https://` [FE]
- [x] 0.5 h · `run-deploy/release.md`, and a Download section in the README
- [x] 0.5 h · Check by hand on your other Mac: the macOS download from the draft release starts after clearing its quarantine, logs the version, the data folder, PDFium and the setup code, gives a PDF a cover, and the phone app reaches it through `tailscale serve`
- [x] 0.5 h · Check by hand on your Windows PC: the Windows download starts without a firewall prompt, keeps its data in `%LOCALAPPDATA%\hendrikdoludda\bookserver\data` and gives a PDF a cover
- [x] ? h · Check by hand: someone who knows the project only roughly sets up a download from the draft release with nothing but its `README.txt`
- [x] 0.5 h · Check by hand: the Linux download in a Linux container (Docker on the work Mac) starts, logs the version, the data folder, PDFium and the setup code, and gives a PDF a cover the app shows
- [ ] ? h · The app's Licences page lists the AndroidX libraries Gradle links into the APK — Flutter's embedding's, `url_launcher_android`'s, `file_picker`'s, `audio_service`'s `androidx.media` — with their Apache 2.0 text, as `lib/licences.dart` lists the files bundled from outside the Dart packages [FE]
- [ ] 0.5 h · Check by hand: the Windows download on a Windows without Visual Studio (Windows Sandbox, on Windows Pro) starts and gives a PDF a cover without the Visual C++ Redistributable
