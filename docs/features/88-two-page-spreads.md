# Two-page spreads

State: not started

The readers that turn pages can show two side by side, as a book or a manga volume lies open — a
setting on each device, since it suits a desktop or a tablet held sideways, not an upright phone.

## Build
- [ ] 1 h · A single / double page switch in the reader bar while pages turn, kept in the device's preferences [FE]
- [ ] 5 h · Double pages in the page turner — CBZ, image folders, fixed-layout EPUB: two pages side by side, the later one on the left when reading right to left; the first page, the cover, alone; a page wider than tall alone, by the sizes `GET /books/{id}/pages` sends or a fixed-layout page's own [FE]
- [ ] 2 h · A fixed-layout EPUB pairs its pages as it declares them — `rendition:spread`, and the spine's `page-spread-left` and `page-spread-right` — instead of by the rules above [FE]
- [ ] 3 h · Double pages in the PDF reader through a pdfrx page layout, as `RightToLeftPagesLayout` lays its pages out right to left [FE]
- [ ] 1 h · With two pages on screen, the later one is the place saved, so the last pair still marks the book finished [FE]
- [ ] 0.5 h · Texts for the switch, English and German [BE]
- [ ] 0.5 h · Check by hand on a tablet held sideways and on the desktop: a manga CBZ right to left, a PDF and a fixed-layout EPUB in pairs, the cover alone, a two-page scan alone

## Open decisions
- [ ] Double pages in continuous scroll too, or only while pages turn? — blocks: the switch. Suggested: only while pages turn — a scroll already shows pages one under another.
- [ ] In a window taller than wide — pairs anyway, or single pages? — blocks: the page-turner and PDF tasks. Suggested: single pages — two side by side on an upright phone are too small to read.
