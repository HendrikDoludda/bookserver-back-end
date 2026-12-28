# Office formatting

State: in progress

More of a Word or Excel file edited in the app ([Office documents](72-office-documents.md)): text looks, fonts,
styles, alignment and tables in Word; the looks of cells, merging and conditional formatting in Excel. As there, a
save patches the original, and what the app can't edit stays as it was. Word, Excel,
PowerPoint and Markdown files can also be downloaded.

Colours are chosen from one fixed palette in both, the 15 of Word's highlighter: yellow, bright green, turquoise,
pink, blue, red, dark blue, teal, green, violet, dark red, dark yellow, dark grey, light grey, black; or none. Any
other colour a file has is shown and kept.

## Build

### Word
- [x] 0.4 h · Bold, italic, underline, strikethrough, text colour and highlight of a piece of text, read and written, each on, off or left to the style; `TextSpan` is shared with PowerPoint, which stays at bold and italic; a save that doesn't say it knows the looks (`looks`) leaves them as they are, so an older app strips none [BE]
- [x] 0.2 h · A paragraph's alignment read and written, its style's sent with the styles [BE]
- [x] 0.3 h · Font and font size of a piece of text read and written, its style's sent with the styles, theme fonts included [BE]
- [x] 0.3 h · A paragraph's style: Title, Subtitle, Quote and the document's own, sent as a list with their looks; one the document lacks added as headings are [BE]
- [x] 0.3 h · Changed copies of `fleather` 1.28.0 and `parchment` 1.27.0 in the app's repository, their MIT licences kept, with formats for font, font size and paragraph style, and the app deciding how a line and a piece are drawn; every change to them listed beside them for the next update [FE]
- [x] 0.3 h · Text looks and alignment in the Word editor and its toolbar; colours that stay readable in dark mode, as in a sheet [FE]
- [x] 0.4 h · Font, size and style in the Word editor and its toolbar: the document's fonts and a few common ones offered, one the device lacks drawn in the app's own [FE]
- [x] 0.5 h · A table read as rows of cells, each with its paragraphs, fill and merged area; it stays a kept block for an older app; one inside another table stays kept in its cell, one with tracked changes, irregular rows or more than 2,000 cells as a whole [BE]
- [x] 0.5 h · Changed cell texts and fills patched into the table, every other cell copied as it is, and read back before it counts [BE]
- [x] 0.4 h · Rows and columns added and deleted, a table that is no full rectangle refused; a new table with borders [BE]
- [x] 0.4 h · Table cells merged, their texts joined as Word does, and split again [BE]
- [x] 0.5 h · Tables drawn in the document; a tapped cell edited in a panel, as a slide's text is [FE]
- [x] 0.3 h · Inserting a table, a paragraph kept behind it since Word joins two that touch, adding and deleting rows and columns, not where they cut through a merged area, a cell's fill, with undo [FE]
- [x] 0.2 h · Selecting several cells of a table, merging and splitting them [FE]
- [x] 0.5 h · Word formatting and tables checked by hand

### Excel
- [x] 0.4 h · Underline, strikethrough, font size, text colour, fill, alignment both ways and line wrap in `Look` and `Change`, each written as a new look made from the cell's old one; a table's header and an array formula take looks, though no contents [BE]
- [x] 0.3 h · A cell whose text has pieces of different looks: a new look given to each piece too, which keep their own today, bold included [BE]
- [x] 0.3 h · Borders, thin or thick, read and written side by side of a cell, those under a merged one included; empty cells with a look of their own sent to the app without a large sheet passing the 200,000 cells it may have [BE]
- [x] 0.3 h · A cell's number format chosen from standard, number, thousands, currency (€, $ or £), percentage, date and text, with up to 10 decimals [BE]
- [x] 0.2 h · Column widths and row heights written; both refused on a protected sheet; a row whose height nobody set fits a larger text or a wrapped one again [BE]
- [x] 0.4 h · Selecting several cells, whole rows and columns, by drag, long press and Shift [FE]
- [x] 0.3 h · One change over all selected cells, undone as one step and within the 10,000 cells a save takes; whole rows and columns mean the part of the sheet in use [FE]
- [x] 0.4 h · The new looks drawn in the grid and set from the toolbar, a table's header included; none, all, outline and bottom as borders of the selected cells, where a line that goes is taken from the cell beside it too; the API version rises with it [FE]
- [x] 0.2 h · Column widths and row heights changed by dragging the header's edge [FE]
- [x] 0.3 h · Cells merged and split; refused over a table, an array formula, a pivot table or part of a merged area; the cells underneath are emptied but keep their looks, and take new ones [BE]
- [x] 0.2 h · Merge and split in the toolbar, with a question first when more than the top left cell holds something: the rest is lost, as in Excel [FE]
- [x] 0.5 h · Conditional formatting read and its looks worked out for the cells shown: comparisons, texts, duplicates, highest and lowest, colour scales; other rules, those with a formula or a number format included, listed as not shown and kept [BE]
- [x] 0.4 h · Rules of the kinds shown added, changed, deleted and reordered, every other rule copied as it is; those of a sheet with a pivot table's rules, or with more than 1,000, only read [BE]
- [x] 0.4 h · Conditional looks drawn in the grid, marked as outdated while a value is unsaved; a panel with the sheet's rules [FE]
- [x] 0.5 h · Excel formatting checked by hand

### Download
- [x] 0.2 h · `GET /reports/{id}/file`: a Word, Excel or PowerPoint file as it is on the disk, for whoever may read the report; its path checked to lie in the library's folder [BE]
- [x] 0.3 h · Download in the menu of the three screens, read-only files included, saved under the file's own name where the user chooses; with unsaved changes it asks first whether to save them [FE]
- [ ] 0.2 h · Downloads checked by hand on a phone and a computer: each kind opens in its Office program
- [x] 0.3 h · Markdown reports downloaded as `.md` the same way, one that is only in the database included: its lines written out as a file's would be [BE + FE]
