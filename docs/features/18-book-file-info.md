# Book file info

State: not started

Every book's Info sheet shows its file — the name at the end of its path, its format and size —
and how long the book is: its pages, or a flowing EPUB's words.

## Build
- [ ] 1 h · `GET /books/{id}` sends `file_name`: the last part of the stored path only — `Hellboy V1.cbz`, or an image folder's own name — never a folder above it [BE]
- [ ] 3 h · The scan fills `page_count`: a PDF's pages from PDFium while it is loaded, a CBZ's or image folder's from its page list (`book_pages.rs`), a fixed-layout EPUB's from its spine; a flowing EPUB gets none [BE]
- [ ] 3 h · Migration: `books.word_count`; the scan counts a flowing EPUB's words in the text of its spine's documents [DB] [BE]
- [ ] 0.5 h · Migration: the fingerprints of every book without a `page_count` or a `word_count` cleared, so the next scan reads each once — one re-read with [17](17-display-titles.md)'s if both are built together [DB]
- [ ] 0.5 h · `word_count` in the book answers, beside `page_count` [BE]
- [ ] 2 h · Info in every book's menu, not only one with a description: its file name, format, size, and pages or words, above the description when it has one [FE]
- [ ] 0.5 h · Texts for the new lines, English and German [BE]
- [ ] 0.5 h · Check by hand: a PDF, a CBZ, an image folder, a fixed-layout and a flowing EPUB each show their file name and their pages or words
