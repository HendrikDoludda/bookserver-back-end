# Volume descriptions

State: not started

Each book can carry a description of its own — what one volume or issue is about. The scan reads
it from the file, and a series matched online fills its books' from the provider's issues or
volumes. Every user opens it from a book's long-press or right-click menu, offered only when the
book has one.

## Build
- [ ] 2.5 h · `scanner/descriptions.rs`: a book's description as its file states it — an EPUB's `dc:description`, a CBZ's or image folder's ComicInfo `<Summary>`, never a PDF's — as plain text, cut to 10 000 characters; read for a new book, and for a changed one only while it has none [BE]
- [ ] 0.5 h · Migration 0017: fingerprints cleared for EPUB, CBZ and image books without a description, so the next scan reads each once [DB]
- [ ] 1 h · Book lists (`GET /series/{id}/books`, the started books) send `has_description` instead of the description; `GET /books/{id}` keeps it [BE]
- [ ] 0.5 h · Texts for the Info entry and sheet, English and German [BE]
- [ ] 2 h · Info in a book card's menu, for every user, only when the book has a description: its title, volume number and description in a bottom sheet, loaded from `GET /books/{id}` [FE]
- [ ] 1 h · A `#` before a file name's number marks its volume number — `Saga #12` is 12, as `Saga 012` is — so such issues can match theirs [BE]
- [ ] 3 h · A series matched through Metron or Comic Vine fetches its issues, kept like entries; a book whose volume number is an issue's number takes that issue's description — a fill only where it has none, a confirm or re-match over it; a number that isn't whole matches nothing [BE]
- [ ] 4 h · A series matched through Wikidata fetches the items that are part of it (P179) with their number (P1545); a book whose volume number is one's takes that item's English Wikipedia summary, fetched only for parts a book matches, under the same modes [BE]

## Missing information
- [ ] Whether Metron's issue list carries each issue's description, else one request per book — answered by: a live call at the Metron task of [65](65-comic-metadata.md)
- [ ] How Comic Vine pages a volume's issue list — answered by: a live call at the Comic Vine task of [65](65-comic-metadata.md)
