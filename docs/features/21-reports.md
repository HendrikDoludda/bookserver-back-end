# Reports

State: in progress

Markdown texts a user writes in the app: private to them, synced live between their devices and
editable offline. A report is a list of lines with ids of their own, changed by small edits the
server puts in one order and keeps in a log.

## Build
- [x] 0.2 h · The reports module: `crates/reports` (`bookserver_reports`), `ModuleId::Reports` (`reports`), no library type, the server's Cargo feature and its registration, and its first migration — `reports_documents`, `reports_lines` (each line names the one before it; a deleted one stays, marked) and `reports_ops` [DB]
- [x] 0.2 h · `GET` and `POST /reports`, `GET`, `PATCH` and `DELETE /reports/{id}`: the caller's reports, last changed first, a new one, its lines, its title, deleting it — 404 `not_found` to anyone but its owner, admins included; 409 `too_many_reports` past 1,000 of a user's [BE]
- [x] 0.3 h · Applying a batch of edits — `insert`, `edit`, `delete` — made on the revision the device last saw: an edit already in the log is skipped, a line changed since keeps its text and the edit becomes a line below it, a line deleted since comes back with the edit's text, and a line changed since is not deleted; the log holds what came of each edit, so replaying it gives the lines [BE]
- [x] 0.2 h · `POST /reports/{id}/ops`: at most 500 edits, all or none, answered with the edits the device doesn't have yet; 409 `report_full` past 10,000 lines or 2 MiB of text, 400 `invalid_request` for a line over 10,000 characters or with a line break [BE]
- [x] 0.2 h · `GET /reports/{id}/events?after=<revision>`: SSE of `ops`, `title` and `deleted`, woken by a `tokio::sync::watch` per open report and read from the log; it ends with the session's token, the report, the module switched off and the server's stop [BE]
- [x] 0.2 h · `GET /reports/{id}/versions`, `GET …/versions/{revision}` and `POST …/restorations`: the history, edits less than 5 minutes apart as one entry, the text at that point, and making it current again by adding edits [BE]
- [ ] 0.3 h · Limit each report's history, so an account can't fill the disk, per the history decision [DB] [BE]
- [ ] 0.1 h · Reading an event stream apart from the watch rooms' own events, for both to use [FE]
- [ ] 0.2 h · The reports API and a report's lines: taking the server's edits in, and the edits between two texts [FE]
- [ ] 0.3 h · Autosave 2 s after the last key, one batch under way at a time; edits made offline kept on the device per account and sent in order on reconnect; the kept reports deleted at sign-out, after a warning while edits wait [FE]
- [ ] 0.2 h · Reports on Home and in the sidebar while the module is on: the list, a new report, renaming and deleting one [FE]
- [ ] 0.3 h · The editor and its markdown preview — HTML in a report shown as text, no picture loaded from the internet —, another device's edits taken in live, the cursor kept in place [FE]
- [ ] 0.2 h · The history, with restoring a version [FE]
- [ ] 0.5 h · Check by hand: two devices with the same report open see each other's edits, the same line edited on both while one is offline ends as two lines, and another account finds no trace of the report

## Open decisions
- [ ] How much history does a report keep, and what happens past it? — blocks: limiting the history. Suggested: 20 MiB of edits per report; past it the oldest are dropped and the lines as they were at that point kept as the history's start, so writing never stops and only the oldest versions go.
