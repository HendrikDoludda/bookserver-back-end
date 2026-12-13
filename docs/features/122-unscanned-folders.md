# Folders the book server doesn't scan

State: in progress

A folder added with scanning off holds media for another server, such as a Plex library's folder:
admins upload video, subtitle and artwork files into it as they do books, and the book server never
scans or watches it. Whether it is scanned is chosen when it is added.

## Build
- [x] 2.5 h · Migration 0032: `directories.scanned`; a folder added with `scanned: false` gets no library of its own and adopts no books; the directory list says which; API 10 [BE]
- [x] 2.5 h · Start-up, adding a folder and every scan skip unscanned folders; scanning one answers 409 `directory_not_scanned` [BE]
- [x] 2 h · Uploads into an unscanned folder take video, subtitle, artwork and nfo files, without the book rules, refuse any other file with `not_a_media_file`, and hand nothing to the scans [BE]
- [x] 1 h · An upload into an unscanned folder needs a non-empty root, so an unplugged drive's mount point takes none [BE]
- [x] 1 h · A preview names a media file as media, without a series [BE]
- [x] 2 h · The directory form's "Scan this folder for books" switch, and the list's mark without Scan for an unscanned folder; the app built for API 10 [FE]
- [x] 2 h · The upload screen picks and previews media files for an unscanned folder [FE]
- [x] 0.5 h · Texts for the switch, the mark and the errors, English and German [BE]
- [ ] 1 h · Check by hand: add your Plex movies folder with scanning off, upload a video and its subtitle into a new folder in it, and Plex shows it after its scan; the book server's scans leave it alone
