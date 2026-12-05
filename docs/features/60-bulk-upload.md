# Bulk upload

State: in progress

Several files in the upload screen ([05](05-uploads-and-ingestion.md)) at once: each previewed on
a line of its own, then sent one request after another, so one refused file doesn't stop the
rest. On a desktop, files can be dropped onto the screen.

## Build
- [x] 2 h · Several files in the upload screen: one line each with its preview, Rename and Remove; sent one after another, each line ending uploaded or refused with its text, the rest going on after a failure; Upload again sends what hasn't arrived; previews of more than 500 names asked in parts [FE]
- [ ] 1.5 h · Dropping files onto the upload screen on macOS, Windows and Linux (`desktop_drop`), joining the list as picked ones do; a dropped folder is refused with a note to drop its files [FE]
- [ ] 0.5 h · Check by hand: drop twenty CBZs, one of them taken — nineteen arrive, one is refused, and Retry after renaming it sends it
