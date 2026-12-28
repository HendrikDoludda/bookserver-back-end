Restart the server and the app first: both are API version 31 now. Use copies of your own files.

## Sheets

- [ ] `target/excel-sample-sheets.xlsx` opens in Excel without a repair message: four sheets, the second called `Kosten & 'mehr' 2`, the last `Übersicht 2027`; none called `Gone`; A1 of the first and of the last says 37.5
- [ ] The + beside the tabs adds a sheet and shows it; with something unsaved, the dialog says that it is saved first, and it is
- [ ] Right-click a tab, or tap the open one: Rename; `a/b` and a name already there are refused while typing
- [ ] A file of yours with formulas or a chart over several sheets: rename a sheet they use, then open the file in Excel; no repair message, and the results and the chart are the same
- [ ] Delete a sheet a formula uses: refused, and it says why; delete one nothing uses: gone in Excel too, without a repair message
- [ ] On a phone: long press a tab for its menu; the + stays in view with many tabs, and the name's dialog fits above the keyboard
- [ ] In German: the new sheet is suggested as `Tabelle2`, and the menu and messages are German

## Results

- [ ] Change a number formulas use, on this sheet and on another: about half a second after Enter the new results are there, without a save; undo brings the old ones back
- [ ] Type a formula: the waiting icon turns into its result; closing without saving leaves the file as it was
- [ ] With the server stopped, change a number: the old results stay, greyed; with it running again, the next change brings new ones
- [ ] Type `=SUM(A1:A3)` and an `=IF(…)` over numbers and save: the results show without the waiting icon, and change after the next save when a number does
- [ ] The same file in Excel: no repair message, and the same results
- [ ] A file of yours with many formulas: change a number they use, save, and note some results; Excel shows the same ones
- [ ] `=TODAY()` in a cell shown as a date is today's, the next day as well
- [ ] `=RAND()` and `=A1/3&" €"` keep the waiting icon; Excel shows them
