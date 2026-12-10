# Version check — checks

Stop and restart the server first — [`run`](run-deploy/local.md#commands); it rebuilds with the
new Try again text. Then in the app's folder, signed in on this Mac and with at least one book
downloaded, quit the app between checks (`q`). A new build asks for the keychain: enter your Mac
password and click Always Allow.

- [ ] `flutter run -d macos --dart-define=API_VERSION=99` — instead of Libraries, the app says "This server is too old for this app. Update the server, then try again." (German: "Dieser Server ist zu alt für diese App. Aktualisiere den Server und versuch es dann noch einmal.") above Try again (Erneut versuchen), without a Back button; Try again shows a bar while it asks and keeps the message
- [ ] `flutter run -d macos --dart-define=API_VERSION=0` — the app says "This app is too old for this server. Update the app, then try again." (German: "Diese App ist zu alt für diesen Server. Aktualisiere die App und versuch es dann noch einmal.")
- [ ] `flutter run -d macos` — Libraries as before, still signed in, and the downloaded book still under Downloads
- [ ] Stop the server, then `flutter run -d macos --dart-define=API_VERSION=99` — no update message: Libraries says "Can't reach the server. Check the address and your connection." above Reload and the Downloads card, as before
