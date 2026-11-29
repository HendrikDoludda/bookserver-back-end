# Authors from files

State: in progress

A scan reads a book's author from the file itself where its format names one, instead of storing
`Unknown Author` for every book. The series screen, search ([11](11-search.md)), filtering by author
([42](42-sorting-filtering-and-paging.md)) and the bulk pass's choice by author
([09](09-metadata-enrichment.md)) rely on it.

## Build
- [x] 1.5 h · An EPUB's author: its package document's `dc:creator`s whose role is `aut` or not stated (`opf:role`, or EPUB 3's `<meta refines property="role">`), in order, each once, joined with ", "; at most 10 names of at most 200 characters [BE]
- [x] 0.5 h · A CBZ's or an image folder's author: its `ComicInfo.xml` `Writer` [BE]
- [x] 0.5 h · A scan writes a file's author only over `Unknown Author` — never over one an admin or a provider set, also when the file changes; PDFs are left out [BE]
- [x] 1 h · Books already stored get theirs once: migration 0014 marks every EPUB, CBZ and image-folder book still `Unknown Author` unread, so the next full scan reads each file once [DB] [BE]
