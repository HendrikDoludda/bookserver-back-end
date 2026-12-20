# 94 · Modular core — checks

- [ ] With PDFium beside the binary, the start log says `PDFium loaded from …`, and a PDF added to a scanned directory shows its first page as cover
- [ ] `scripts/package.sh macos-universal ../bookserver-front-end/build/web` builds the macOS download, and its server's first log line names version 0.1.15
- [ ] A release build with every module logs `Modules compiled in: books, music, video`, and browses, reads, plays an audiobook, uploads and scans as before
- [ ] A folder added with a new music library — through `POST /api/v1/directories` with `"create_library": true, "library_type": "music"`, as the app offers no music type yet: no scan reads its files as books, Home doesn't list the library, and Manage → Libraries lists it without a series count
- [ ] Manage → Modules lists Books, Music and Video, all on, under the text on what switching one off does
- [ ] Video switched off: Watch together leaves a movie's page and Home at once, and a watch room open on another device ends; switched on again, both are back
- [ ] Books switched off: Home lists no book library after Reload, and a member's app neither after signing in again; switched on again, the libraries are back and Manage → Scans shows a scan of their folders
- [ ] Music switched off and on again: Manage → Modules keeps each switch where it was set after the server restarts
- [ ] A build from `cargo build --release --no-default-features --features books`, started on the same data folder, logs `Modules compiled in: books`, browses and reads as before, lists Books alone in Manage → Modules, and its full scan logs `The cover folder isn't tidied: music isn't compiled in…` and keeps every cover
- [ ] The full build started again on that data folder: everything as before
