# Bugfixes

State: in progress

Bugs that belong to no feature. They get fixed whenever it fits — this list never holds up a
tier.

## Build
- [ ] ? h · A comma inside one author's name — an EPUB's `dc:creator` "Miura, Kentaro" — no longer makes two authors, "Miura" and "Kentaro", in the author filter and a series' authors, per the author-comma decision (`authors.rs`, `browse.rs`) [BE]
- [ ] 1.5 h · Without the system's CA certificates — a bare container — the server still starts: it logs that online lookups are off, and a lookup answers 502 `provider_unavailable` (`MetadataProviders::new`, `src/main.rs`) [BE]
- [ ] 0.25 h · A text for a PDF page whose size is still loading, English and German [BE]
- [ ] 0.25 h · A PDF page not yet measured shows that text in place of the English "Retrieving page info..." written in `pdf_reader.dart` [FE]
- [ ] ? h · A track libmpv opens but can't decode — such as AAC inside a WAV, from `ffmpeg -i track.flac -c:a aac out.wav` — fails the audiobook player, which then shows `player.audio_failed` as it does for a track that doesn't open; a track that played and then breaks is still played past [FE]
- [ ] 0.5 h · The reader the scanner hands PDFium fills each block it asks for — reading again after a short read until the block is whole or the file ends — as pdfium-render's callback reads once and reports a half-filled block as read, which a network share may answer (`file_details.rs` `pdf`); tested with a reader that answers 1 byte at a time [BE]
- [x] 0.5 h · On Windows too, a scan's paths inside a directory — failures, slowest books, the book a running scan reads — have `/` between their names, as uploads' do (`scan_model::relative_path`) [BE]
- [x] 0.5 h · Downloads count as ready only once `account.json` names the account just switched to, so an offline start never opens the account before it (`downloads.dart` `_openAnswered`) [FE]
- [x] 0.2 h · A server the app doesn't fit can be changed for another from the screen that asks for the update, signed in or not, and a server forgotten while signed in ends the session (`change_server.dart`, `forgetServer`) [FE]

## Open decisions
- [ ] How does a comma inside one author's name survive: authors stored with another separator, or the comma in a name read from a file becoming a space? — blocks: the author-comma task. Suggested: the comma becomes a space as a file's names are read, as `PATCH /books/{id}` does — no stored name changes format.

## Missing information
- [ ] What libmpv reports for a track it opens but can't decode — an error message, the file ending with an error, or only a position that never moves — answered by: opening that WAV in the app with libmpv's log on
