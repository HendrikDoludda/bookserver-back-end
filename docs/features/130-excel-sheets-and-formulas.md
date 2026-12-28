# Excel sheets & formulas

State: in progress

A workbook's sheets added, renamed and deleted in the app, and formulas that show their result while editing, with
suggestions as they are typed, in German too ([Office documents](72-office-documents.md)). A formula that can't be
calculated safely keeps the waiting icon, and Excel calculates everything anew when it opens the file.

## Build

### Sheets
- [x] 0.2 h · `sheet_change` in `PUT /reports/{id}/workbook`, alone in a save: `add`, an empty sheet at the end; names checked by Excel's rules; all sheet changes refused when the workbook's structure is protected [BE]
- [x] 0.2 h · `rename`: the name rewritten wherever the file names the sheet, texts such as `INDIRECT("Costs!A1")` left alone; refused when a part the server doesn't know names it [BE]
- [x] 0.1 h · `delete`: the sheet with the parts only it uses; refused for the last visible one, one with a pivot table and one named elsewhere [BE]
- [x] 0.3 h · A + beside the tabs, Rename and Delete in a tab's menu; unsaved changes saved first, and it says so [FE]

### Results
- [x] 0.2 h · Trial of `ironcalc_base` on about 80 formulas with known results and on hostile ones; it stops the feature's results if it fails [BE]
- [x] 0.4 h · Formulas without a valid result calculated, on opening and in a save, `TODAY` and `NOW` each time; limits on functions, cells read and length of texts [BE]
- [x] 0.3 h · `POST /reports/{id}/workbook/results`: the results the unsaved changes lead to, nothing written [BE]
- [ ] 0.3 h · Results shown while editing, asked for half a second after a change, one for an older state thrown away [FE]

### Assist
- [ ] 0.2 h · Formulas shown and typed in German: function names, `;`, decimal commas, `WAHR` and errors; English in the file [FE]
- [ ] 0.3 h · Function suggestions with descriptions, and the current argument named [FE]
- [ ] 0.1 h · A cell or area tapped while a formula is typed goes into it [FE]
- [ ] 0.5 h · Sheets and formulas checked by hand
