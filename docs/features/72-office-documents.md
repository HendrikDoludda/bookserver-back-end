# Office documents

State: in progress

Word, Excel and PowerPoint files of a reports library's folder ([Report folders](128-report-folders.md)), opened
and edited in the app beside its Markdown files. A save patches the original: only the XML of what changed is
replaced, and what the app can't edit stays as it was. Word comes first: text, bold, italic, headings and lists,
written on Save, without live sync or history.

## Build
- [x] 0.2 h · `.docx` files as reports of the kind `word`, by their ending; broken or encrypted ones named in the scan's report; the routes for Markdown texts answer 409 `report_is_document` for one [BE]
- [x] 0.5 h · Reading a Word document into blocks: paragraphs with their heading, list and pieces of text, and kept elements for the rest; read-only when signed, protected or in the strict format [BE]
- [x] 0.4 h · Patching the changed paragraphs into the original, every other part copied as it is, and reading the result back before it counts [BE]
- [x] 0.3 h · `GET` and `PUT /reports/{id}/document`, 409 `report_changed` when the file changed since it was opened; `kind` on a new report, a Word one from a built-in template [BE]
- [x] 0.2 h · Word files in the list with an icon of their own; New offers Markdown or Word [FE]
- [x] 0.2 h · A document's blocks as the editor's document and back [FE]
- [x] 0.3 h · The Word editor: toolbar, Save, a question before unsaved changes are left, the conflict and read-only messages [FE]
- [ ] 0.5 h · Word documents checked by hand
- [ ] ? h · Excel: cell values and formulas [BE] [FE]
- [ ] ? h · PowerPoint: the text in existing boxes [BE] [FE]
