# Volume descriptions

State: blocked

**Blocked:** the Metron and Comic Vine task waits for their live answers, at
[65](65-comic-metadata.md)'s checks.

Each book can carry a description of its own — what one volume or issue is about. The scan reads
it from the file, and a series matched online fills its books' from the provider's issues or
volumes. Every user opens it from a book's long-press or right-click menu, offered only when the
book has one.

## Build
- [x] 2.5 h · `scanner/descriptions.rs`: a book's description as its file states it — an EPUB's `dc:description`, a CBZ's or image folder's ComicInfo `<Summary>`, never a PDF's — as plain text, cut to 10 000 characters; read for a new book, and for a changed one only while it has none [BE]
- [x] 0.5 h · Migration 0017: fingerprints cleared for EPUB, CBZ and image books without a description, so the next scan reads each once [DB]
- [x] 1 h · Book lists (`GET /series/{id}/books`, the started books) send `has_description` instead of the description; `GET /books/{id}` keeps it [BE]
- [x] 0.5 h · Texts for the Info entry and sheet, English and German [BE]
- [x] 2 h · Info in a book card's menu, for every user, only when the book has a description: its title, volume number and description in a bottom sheet, loaded from `GET /books/{id}` [FE]
- [x] 1 h · A `#` before a file name's number marks its volume number — `Saga #12` is 12, as `Saga 012` is — so such issues can match theirs [BE]
- [ ] 3 h · A series matched through Metron or Comic Vine fetches its issues in the background, kept like entries — after a confirm, and in the bulk pass for each series it matches; a book without a description whose volume number is an issue's number takes that issue's description, and one without a display title its name ([17](17-display-titles.md)), in every mode never over one it has; a number that isn't whole matches nothing [BE]
- [x] 4 h · A series matched through Wikidata fetches the items that are part of it (P179, its number the qualifier P1545) in the background, kept like entries — after a confirm, and in the bulk pass for each series it matches; a book without a description whose volume number is a part's whole number takes the lead of that part's English Wikipedia article, fetched only for parts such a book matches; in every mode never over a description a book has [BE]
- [x] 1.5 h · A fill pass also describes the books still without a description in series already matched, through their match — no new match, only their volumes, so a volume added later takes one too [BE]

## Missing information
- [ ] Whether Metron's issue list carries each issue's description, else one request per book (Mokkari's schema has none in a list's issues) — answered by: a live call with the admin's Metron token, at 65's checks
- [ ] How Comic Vine pages a volume's issue list, and whether a list's issues carry their description — answered by: a live call with the admin's Comic Vine key, at 65's checks
