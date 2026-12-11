# PDF covers in helper processes

State: not started

PDF covers and page counts come from helper processes, each with its own PDFium, so several PDFs
are read at once: PDFium does one call at a time within a process, and decoding a scanned PDF's
page 1 is most of its scan time. A PDF that crashes PDFium then ends a helper, not the server.
Together with [113](113-parallel-scan.md), PDF libraries gain from threads too.

## Build
- [ ] ? h · The server binary, started as a PDF helper, reads PDF paths on stdin and answers each one's page count and page-1 cover on stdout, with its own PDFium [BE]
- [ ] ? h · The scan hands PDFs to helpers it keeps running; one that dies or stops answering costs that book only, as a panic does today, and a new one starts [BE]
- [ ] 0.5 h · Measure by hand: a release build scans your library from an empty catalog with helpers, then with one; details and covers take less with several

## Open decisions
- [ ] How many helpers run — 113's `SCAN_THREADS`, or a setting of their own — blocks: the second task
- [ ] How long a PDF may take before its helper counts as stuck — blocks: the second task
