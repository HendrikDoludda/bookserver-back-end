# Reports

State: in progress

Markdown texts in libraries of their own type: whoever sees the library reads and writes its
reports, synced live and editable offline. A report is a list of lines with ids of their own,
changed by small edits the server puts in one order and keeps in a log.

## Build
- [x] 0.2 h · The reports module: `crates/reports` (`bookserver_reports`), `ModuleId::Reports` (`reports`), no library type, the server's Cargo feature and its registration, and its first migration — `reports_documents`, `reports_lines` (each line names the one before it; a deleted one stays, marked) and `reports_ops` [DB]
- [x] 0.2 h · `GET` and `POST /reports`, `GET`, `PATCH` and `DELETE /reports/{id}`: the caller's reports, last changed first, a new one, its lines, its title, deleting it — 404 `not_found` to anyone but its owner, admins included; 409 `too_many_reports` past 1,000 of a user's [BE]
- [x] 0.3 h · Applying a batch of edits — `insert`, `edit`, `delete` — made on the revision the device last saw: an edit already in the log is skipped, a line changed since keeps its text and the edit becomes a line below it, a line deleted since comes back with the edit's text, and a line changed since is not deleted; the log holds what came of each edit, so replaying it gives the lines [BE]
- [x] 0.2 h · `POST /reports/{id}/ops`: at most 500 edits, all or none, answered with the edits the device doesn't have yet; 409 `report_full` past 10,000 lines or 2 MiB of text, 400 `invalid_request` for a line over 10,000 characters or with a line break [BE]
- [x] 0.2 h · `GET /reports/{id}/events?after=<revision>`: SSE of `ops`, `title` and `deleted`, woken by a `tokio::sync::watch` per open report and read from the log; it ends with the session's token, the report, the module switched off and the server's stop [BE]
- [x] 0.2 h · `GET /reports/{id}/versions`, `GET …/versions/{revision}` and `POST …/restorations`: the history, edits less than 5 minutes apart and in the same hour as one entry, the text at that point, and making it current again by adding edits [BE]
- [x] 0.3 h · Limit each report's history to 20 MiB: past it the oldest edits go until 15 MiB are left, and the lines as they were at that point are kept as the history's start [DB] [BE]
- [x] 0.1 h · Reading an event stream apart from the watch rooms' own events, for both to use [FE]
- [x] 0.2 h · The reports API and a report's lines: taking the server's edits in, and the edits between two texts [FE]
- [x] 0.3 h · Autosave 2 s after the last key, one batch under way at a time; edits made offline kept on the device per account and sent in order on reconnect; the kept reports deleted at sign-out, after a warning while edits wait [FE]
- [x] 0.2 h · Reports on Home and in the sidebar while the module is on, on Home also without a library or a connection: the list, a new report, renaming and deleting one [FE]
- [x] 0.3 h · The editor and its markdown preview — HTML in a report shown as text, no picture loaded from the internet —, another device's edits taken in live, the cursor kept in place [FE]
- [x] 0.2 h · The history, with restoring a version [FE]
- [x] 0.5 h · The checks by hand
- [x] 0.3 h · The `reports` library type, owned by the reports module: a migration that gives every report a library and a creator who may be gone, deleting the reports there are; 409 `library_has_reports` on deleting or retyping a library that holds any; no folder for such a library [DB] [BE]
- [x] 0.4 h · Everyone who sees the library reads, edits and restores its reports, only a report's creator and admins rename or delete it: `GET` and `POST /reports/libraries/{id}/items` in place of `/reports`, `library_id` and `can_manage` in each report, 1,000 reports per library, a stream that ends once its caller loses the library [BE]
- [x] 0.3 h · Reports libraries in the app: the type in the library form, a card on Home and an entry in the sidebar in place of the Reports shortcut, the kept reports on Home without a connection [FE]
- [x] 0.4 h · The list of a library's reports, Rename and Delete only for who may, and the copies on the device kept per library [FE]
- [ ] 0.5 h · Shared reports [checked by hand](../21-reports-checks.md)
