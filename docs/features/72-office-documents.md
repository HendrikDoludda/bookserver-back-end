# Office documents

State: in progress

Word, Excel and PowerPoint files of a reports library's folder ([Report folders](128-report-folders.md)), opened
and edited in the app beside its Markdown files. A save patches the original: only the XML of what changed is
replaced, and what the app can't edit stays as it was. Of a Word document text, bold, italic, headings and
lists are edited, of a workbook a cell's content, bold and italic; both are written on Save, without live sync or
history.

## Build
- [x] 0.2 h · `.docx` files as reports of the kind `word`, by their ending; broken or encrypted ones named in the scan's report; the routes for Markdown texts answer 409 `report_is_document` for one [BE]
- [x] 0.5 h · Reading a Word document into blocks: paragraphs with their heading, list and pieces of text, and kept elements for the rest; read-only when signed, protected or in the strict format [BE]
- [x] 0.4 h · Patching the changed paragraphs into the original, every other part copied as it is, and reading the result back before it counts [BE]
- [x] 0.3 h · `GET` and `PUT /reports/{id}/document`, 409 `report_changed` when the file changed since it was opened; `kind` on a new report, a Word one from a built-in template [BE]
- [x] 0.2 h · Word files in the list with an icon of their own; New offers Markdown or Word [FE]
- [x] 0.2 h · A document's blocks as the editor's document and back [FE]
- [x] 0.3 h · The Word editor: toolbar, Save, a question before unsaved changes are left, the conflict and read-only messages [FE]
- [ ] 0.5 h · Word documents checked by hand
- [x] 0.3 h · `.xlsx` files as reports of the kind `excel`; the reading of zip and XML shared with Word (`office/`) [BE]
- [x] 0.4 h · Reading a workbook: sheets, cells as shown and as held, looks, merged, hidden, frozen and locked cells; read-only when signed or strict, a protected sheet on its own [BE]
- [x] 0.4 h · Patching the changed cells into the original, results that no longer hold removed, and reading the file back before it counts [BE]
- [x] 0.2 h · `GET` and `PUT /reports/{id}/workbook`, a new workbook from a built-in template; API version 22 [BE]
- [x] 0.3 h · Excel files in the list and under New; one frame for the Word and the Excel screen [FE]
- [x] 0.2 h · Typed text as a cell's value in German and English; unsaved changes over all sheets with undo and redo [FE]
- [x] 0.4 h · The sheet screen: cells, the line for a cell's content, bold and italic, sheet tabs, the messages for locked and outdated cells [FE]
- [ ] 0.5 h · Excel files checked by hand
- [ ] ? h · PowerPoint: the text in existing boxes [BE] [FE]
