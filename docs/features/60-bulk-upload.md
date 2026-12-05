# Bulk upload

State: in progress

Several files in the upload screen ([05](05-uploads-and-ingestion.md)) at once: each previewed on
a line of its own, then sent one request after another, so one refused file doesn't stop the
rest. On a desktop, files can be dropped onto the screen.

## Build
- [x] 2 h · Several files in the upload screen: one line each with its preview, Rename and Remove; sent one after another, each line ending uploaded or refused with its text, the rest going on after a failure; Upload again sends what hasn't arrived; previews of more than 500 names asked in parts [FE]
- [x] 0.25 h · The drop's texts in the `manage` namespace, English and German — what the screen says while files are dragged over it, and the note for dropped folders left out — and the app's built-in English refreshed from them [BE]
- [x] 1.5 h · Dropping files onto the upload screen on macOS, Windows and Linux (`desktop_drop`), joining the list as picked ones do; a dropped folder is refused with a note to drop its files [FE]
- [x] 0.5 h · The copies macOS makes of files and folders dropped from apps other than Finder (Mail, a browser, VS Code) deleted when the upload screen closes, never anything outside the app's temporary folder [FE]
- [ ] 0.5 h · Check by hand: drop twenty CBZs, one of them taken — nineteen arrive, one is refused, and after renaming it Upload sends it; a CBZ dragged from VS Code leaves no copy once the screen closes
