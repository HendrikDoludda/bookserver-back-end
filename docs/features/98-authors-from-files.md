# Authors from files

State: not started

A scan reads a book's author from the file itself where its format names one, instead of storing
`Unknown Author` for every book. The series screen, search ([11](11-search.md)), filtering by author
([42](42-sorting-filtering-and-paging.md)) and the bulk pass's choice by author
([09](09-metadata-enrichment.md)) rely on it.

## Build
- [ ] ? h · An EPUB's author from its package document's `dc:creator` [BE]
- [ ] ? h · A CBZ's or an image folder's author from its `ComicInfo.xml` `Writer` [BE]
- [ ] ? h · Books already stored get their author from their file once [BE]

## Open decisions
- [ ] Several creators: all of them, joined, or only those whose role is `aut` — blocks: the EPUB task
- [ ] Whether a scan replaces an author an admin or a provider set — blocks: the EPUB and CBZ tasks
- [ ] How stored books get theirs: the next full scan reads each file once more, or a one-off step — blocks: the stored-books task
