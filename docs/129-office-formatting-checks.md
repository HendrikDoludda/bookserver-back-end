Restart the server and rebuild the app first: both are API version 29 now.

## Download

- [ ] On the Mac: a Word, an Excel and a PowerPoint file downloaded, each opens in its program without a repair message
- [ ] The same on a phone
- [ ] Change something, Download, "Save and download": the downloaded file has the change
- [ ] Change something, Download, "Download without them": the file lacks it, and the app still says "Not saved yet"
- [ ] A signed or protected document can be downloaded
- [ ] A large presentation over a mobile connection arrives whole
- [ ] A Markdown report downloaded right after typing, on the Mac and on a phone: it is a `.md` file with the last words in it
- [ ] The same without a connection: it says why nothing was downloaded

## Word

- [x] `target/word-sample-looks.docx` opens in Word without a repair message, and each piece looks as its text says; "this part not bold" is thin
- [x] With the app as it was before (API version 26): change a word in a copy of a document of your own that has colours, fonts and centred text; in Word all of them are still there
- [x] `target/word-sample-tables.docx` opens in Word without a repair message; the second table looks as the line above it says
- [x] A document of your own with tables, a word outside them changed in the app: in Word every table is as before

## Word in the app

On the Mac, with a copy of a document of your own:

- [x] It looks much as in Word: fonts, sizes, colours, titles and alignment
- [x] Each toolbar button on a few words and on several paragraphs, undone and redone; after saving, Word shows the same and opens it without a repair message
- [x] Bold taken off a word in a heading; "No colour" on a word in a coloured heading
- [x] Title, Subtitle, Quote and a style of the document's own chosen; Enter after a title goes on as plain text
- [x] Text selected across a highlighted word: the selection can be seen
- [x] Every colour can be read in dark mode
- [x] The text of a slide is still edited as before, with bold and italic only

On a phone:

- [x] The toolbar scrolls sideways, every button can be reached, and the keyboard stays open after a choice
- [x] A document in Calibri opens, though the phone lacks the font
- [x] Words typed with the keyboard's suggestions keep their look

## Word tables in the app

On the Mac, with a copy of a document of your own that has tables, and with `target/word-sample-tables.docx`:

- [x] The tables look much as in Word: column widths, fills and merged cells
- [x] A click on a cell opens it beside the document; its text typed and formatted, undone and redone with Cmd+Z too
- [x] A row and a column added and deleted, a cell filled; after saving, Word shows the same and opens it without a repair message
- [x] Several cells selected with Shift+click, merged, saved and split again; Word opens it without a repair message both times
- [x] A table inserted in the middle and at the end of the document, filled in and saved; Word opens it without a repair message
- [x] Typing goes on in a cell while a save runs, and nothing typed is lost
- [x] Text in filled cells can be read in dark mode

On a phone:

- [x] A tap opens a cell below the document, and it can be typed in with the keyboard open
- [x] A long press on a second cell selects the cells between
- [x] A table with many columns scrolls sideways, and the document still scrolls up and down over it

## Excel

- [x] The sample workbook with every new look opens in Excel without a repair message, and each cell looks as its text says
- [x] The sample workbook with borders opens in Excel without a repair message: thin and thick lines, and a frame all around the merged cell
- [x] The sample workbook of stage A opens in Excel without a repair message: A1 is underlined and red in both pieces and A2 isn't, each number in B4 to B10 shows as the text beside it says, D4:F6 is one cell, row 12 is high, and all of A14 can be read

## Excel in the app

On the Mac:

- [x] Cells selected by dragging, Shift+click, Shift+arrows, row and column headers, the corner and Cmd+A; a drag held at the edge scrolls on
- [x] Each toolbar button on several cells at once, undone as one step; after saving, Excel shows the same
- [x] A border set and taken away between two cells that both had one
- [x] Each number format on a number, a percentage and a date; a dimmed one shows properly once saved
- [x] A column and a row dragged to another size, and several selected ones at once
- [x] Cells merged, with the question if several hold something, undone and split
- [x] Colours, borders and the selection can be told apart in dark mode
- [x] Your own existing files still look right: text wraps only if the cell says so, stands at the bottom, and none is cut off

On a phone:

- [x] A long press and drag selects, a plain drag scrolls
- [x] The toolbar scrolls sideways and every button can be reached
- [x] A selected column's and row's handle can be caught with a finger, and a tap on the header still selects it
- [x] A large workbook scrolls smoothly

## Conditional formatting

- [x] The sample workbook of stage C opens in Excel without a repair message, and in each column the cells its heading names are yellow, as in the app
- [x] A rule added, changed, moved and deleted in the app is so in Excel under Home > Conditional Formatting > Manage Rules
- [x] A file of your own with data bars, icons or formula rules: they are listed as not shown, and still there in Excel after a save
- [x] A rule with "Ignore the rules below" and one below it for the same cells: only the upper one shows
- [x] A colour scale and light fills can be read in dark mode
- [x] On a phone: the rules can be opened, moved by their handle and edited, with the keyboard open too
