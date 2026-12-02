# Book file info

State: in progress

Every book's Info sheet shows its file — the name at the end of its path, its format and size —
and how long the book is: its pages, or a flowing EPUB's words.

## Build
- [x] 1 h · `GET /books/{id}` sends `file_name`: the last part of the stored path only — `Hellboy V1.cbz`, or an image folder's own name — never a folder above it [BE]
- [x] 1 h · A reader for the scan's details that beats the scan's heartbeat every 256 KB it reads, as hashing does [BE]
- [x] 3 h · The scan fills `page_count` with a book's details ([17](17-display-titles.md)'s `details_version`) — for a new book, a changed hash or stale details, replacing the stored count: a PDF's pages from a PDFium load of its own through that reader — a PDF read without PDFium stays unstamped —, a CBZ's from its central directory, an image folder's from its page list (`book_pages.rs`), a fixed-layout EPUB's from its spine; a flowing EPUB gets none; the cover retry no longer waits for a scan that changed nothing else [BE]
- [x] 2.5 h · The scan counts a flowing EPUB's words into `word_count` alongside: the text of its spine's documents through that reader, `<head>`, `<script>` and `<style>` left out, at most 8 MB a document and a total cap; a run of text between spaces holding a letter or a digit is a word, a Chinese or Japanese character one of its own [BE]
- [x] 2 h · The scan reads all of a book's details from one read of its package document or `ComicInfo.xml` — the cover's entry, authors, description, title, layout and spine, reading direction — instead of opening the file again for each [BE]
- [x] 1 h · A stamped book without a cover tries for one again only when its file changes; a PDF read without PDFium, left unstamped, keeps trying until PDFium is there [BE]
- [x] 0.5 h · `word_count` in the book answers, beside `page_count` [BE]
- [x] 2 h · Info in every book's menu, not only one with a description: its file name, format, size, and pages or words, above the description when it has one [FE]
- [x] 0.5 h · Texts: `browse.no_description` goes — the app no longer says a book has none, as every book offers Info — and `@info`'s note says every book offers it, in English and German [BE]
- [x] 0.5 h · Texts for the new lines, English and German [BE]
- [ ] 0.5 h · Check by hand: a PDF, a CBZ, an image folder, a fixed-layout and a flowing EPUB each show their file name and their pages or words
