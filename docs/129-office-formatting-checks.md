Restart the server and rebuild the app first: the server is API version 28 now, the app 27.

## Download

- [ ] On the Mac: a Word, an Excel and a PowerPoint file downloaded, each opens in its program without a repair message
- [ ] The same on a phone
- [ ] Change something, Download, "Save and download": the downloaded file has the change
- [ ] Change something, Download, "Download without them": the file lacks it, and the app still says "Not saved yet"
- [ ] A signed or protected document can be downloaded
- [ ] A large presentation over a mobile connection arrives whole

## Word

- [ ] `target/word-sample-looks.docx` opens in Word without a repair message, and each piece looks as its text says; "this part not bold" is thin
- [ ] With the app as it was before (API version 26): change a word in a copy of a document of your own that has colours, fonts and centred text; in Word all of them are still there
- [ ] `target/word-sample-tables.docx` opens in Word without a repair message; the second table looks as the line above it says
- [ ] A document of your own with tables, a word outside them changed in the app: in Word every table is as before

## Word in the app

On the Mac, with a copy of a document of your own:

- [ ] It looks much as in Word: fonts, sizes, colours, titles and alignment
- [ ] Each toolbar button on a few words and on several paragraphs, undone and redone; after saving, Word shows the same and opens it without a repair message
- [ ] Bold taken off a word in a heading; "No colour" on a word in a coloured heading
- [ ] Title, Subtitle, Quote and a style of the document's own chosen; Enter after a title goes on as plain text
- [ ] Text selected across a highlighted word: the selection can be seen
- [ ] Every colour can be read in dark mode
- [ ] The text of a slide is still edited as before, with bold and italic only

On a phone:

- [ ] The toolbar scrolls sideways, every button can be reached, and the keyboard stays open after a choice
- [ ] A document in Calibri opens, though the phone lacks the font
- [ ] Words typed with the keyboard's suggestions keep their look

## Excel

- [ ] The sample workbook with every new look opens in Excel without a repair message, and each cell looks as its text says
- [ ] The sample workbook with borders opens in Excel without a repair message: thin and thick lines, and a frame all around the merged cell
- [ ] The sample workbook of stage A opens in Excel without a repair message: A1 is underlined and red in both pieces and A2 isn't, each number in B4 to B10 shows as the text beside it says, D4:F6 is one cell, row 12 is high, and all of A14 can be read

## Excel in the app

On the Mac:

- [ ] Cells selected by dragging, Shift+click, Shift+arrows, row and column headers, the corner and Cmd+A; a drag held at the edge scrolls on
- [ ] Each toolbar button on several cells at once, undone as one step; after saving, Excel shows the same
- [ ] A border set and taken away between two cells that both had one
- [ ] Each number format on a number, a percentage and a date; a dimmed one shows properly once saved
- [ ] A column and a row dragged to another size, and several selected ones at once
- [ ] Cells merged, with the question if several hold something, undone and split
- [ ] Colours, borders and the selection can be told apart in dark mode
- [ ] Your own existing files still look right: text wraps only if the cell says so, stands at the bottom, and none is cut off

On a phone:

- [ ] A long press and drag selects, a plain drag scrolls
- [ ] The toolbar scrolls sideways and every button can be reached
- [ ] A selected column's and row's handle can be caught with a finger, and a tap on the header still selects it
- [ ] A large workbook scrolls smoothly

## Conditional formatting

- [ ] The sample workbook of stage C opens in Excel without a repair message, and in each column the cells its heading names are yellow, as in the app
- [ ] A rule added, changed, moved and deleted in the app is so in Excel under Home > Conditional Formatting > Manage Rules
- [ ] A file of your own with data bars, icons or formula rules: they are listed as not shown, and still there in Excel after a save
- [ ] A rule with "Ignore the rules below" and one below it for the same cells: only the upper one shows
- [ ] A colour scale and light fills can be read in dark mode
- [ ] On a phone: the rules can be opened, moved by their handle and edited, with the keyboard open too
