# Two-page spreads

State: in progress

The readers that turn pages can show two side by side, as a book or a manga volume lies open — a
setting on each device, since it suits a desktop or a tablet held sideways, not an upright phone.

## Build
- [ ] 1 h · A single / double page switch in the reader bar while pages turn — not in continuous scroll — and in a window wider than tall; kept in the device's preferences, single pages until switched [FE]
- [ ] 5 h · Double pages in the page turner — CBZ, image folders, fixed-layout EPUB — in a window wider than tall, single pages in one taller than wide, turning the device keeping the page: two pages side by side, the later one on the left when reading right to left; the first page, the cover, alone; a page wider than tall alone, by the sizes `GET /books/{id}/pages` sends or a fixed-layout page's own [FE]
- [ ] 1 h · A fixed-layout EPUB's page sizes read once at open, from each page's viewport alone [FE]
- [ ] 2 h · A fixed-layout EPUB pairs its pages as it declares them — `rendition:spread`, and the spine's `page-spread-left` and `page-spread-right` — instead of by the rules above [FE]
- [ ] 3 h · Double pages in the PDF reader through a pdfrx page layout, as `RightToLeftPagesLayout` lays its pages out right to left: paired by the sizes pdfrx has measured; a turn moves a pair and a zoom step fits it [FE]
- [ ] 1 h · With two pages on screen, the later one is the place saved, so the last pair still marks the book finished — also when it comes on screen without a turn [FE]
- [x] 0.5 h · Texts for the switch and for "Pages 4–5 of 200", English and German [BE]
- [ ] 0.5 h · Check by hand on a tablet held sideways and on the desktop: a manga CBZ right to left, a PDF and a fixed-layout EPUB in pairs, the cover alone, a two-page scan alone
