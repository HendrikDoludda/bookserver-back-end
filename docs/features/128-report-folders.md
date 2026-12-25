# Report folders

State: in progress

A reports library has a folder, and each report is a Markdown file in it: files already there appear
as reports, new ones are made there, and what other programs change comes in as edits. Live editing,
offline edits and the history work as before ([Reports](21-reports.md)).

## Build
- [x] 0.2 h · Reading the folder: the reports module's scanner, a migration that gives a report its file, moved files keeping their history, an unplugged drive deleting nothing [DB] [BE]
- [x] 0.3 h · Taking a file's outside changes in as edits, and writing edits into the file 2 s after the last one, 10 s at most, tried again each minute while the folder can't be written to [BE]
- [x] 0.1 h · Making, renaming and deleting a report does the same to its file; the rules for new names shared with uploads in the core [BE]
- [x] 0.1 h · Adding a folder makes a reports library or goes to one without a folder, whose reports are then written into it; `file` and `file_failed` in each report, `folder` for a new one, both in the event stream too; at most 10,000 reports made per library [BE]
- [x] 0.1 h · Add folder offers Reports, New library no longer does; a reports library without a folder shows admins an Add folder button [FE]
- [x] 0.1 h · Browsing a library's subfolders, also offline, and a new report going into the open one [FE]
- [x] 0.1 h · The delete warning names the file; the editor says when edits aren't in the file yet [FE]
- [ ] 0.5 h · [The checks by hand](../128-report-folders-checks.md)
