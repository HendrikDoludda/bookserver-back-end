# Scan insight & speed — checks

Measured on a server of its own, so your catalog and the app's sign-in stay as they are:

1. In the app's folder, build the web page — [`build-web`](../../bookserver-front-end/docs/run-deploy/web.md#commands).
2. Stop your usual server, so nothing else reads the drive meanwhile.
3. In this folder: `DATA_DIR=~/bookserver-measure PORT=8090 ADMIN_WEB_DIR=../bookserver-front-end/build/web cargo run --release`. The first release build takes a few minutes; the start log then names a setup code.
4. Open http://localhost:8090/admin/, sign up with the setup code, and add your library folder (300 to 400 GB on the SSD) under Manage → Folders, with a library. That starts the first scan.

- [ ] While it runs, Manage → Scans shows "Now reading …" with a book that changes every 2 seconds, and "Running for" counting up
- [ ] When it ends, the Last scan card shows "Took …", Time per step with its four steps, "Hashed: …" about your library's size, and Slowest books, each with its format, size and time. Copy the server log's last line, "a scan of … books ended in …", into the chat
- [ ] The four steps add up to about "Took". A big gap is time no step measures: say so
- [ ] Scan all, without changing a file: "Hashed" is about 0 and every step much shorter. Copy that scan's log line too
- [ ] Switch to Deutsch: "Liest gerade …" and "Laufzeit: …" while it runs, "Dauer: …", "Zeit je Schritt", "Gehasht: …" and "Langsamste Bücher" once it ended

Afterwards, stop the server; `~/bookserver-measure` holds nothing but that server's catalog and covers.
