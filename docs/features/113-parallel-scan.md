# Parallel scan

State: in progress

Several threads read books or photos at once during a scan, so a first scan of a large library ends sooner.
It pays off for CBZ, EPUB, image-folder and photo libraries: PDFium does one thing at a time across every
thread (pdfium-render's `thread_safe` lock), so PDFs gain only their hashing and the JPEG encoding
of their cover.

## Build
- [x] 8 h · Worker threads hash and read the details and covers of new and changed books while one writer stores them, in the order the walk found them, so moved and duplicate files end as they do today; the stall watchdog hears every worker, and a stalled scan names the book its writer waits for [BE]
- [x] 4 h · The photo scan on the same worker threads: they hash new and changed photos, read their details and make their thumbnails before the rows are stored, while one writer stores them in the order the walk found them, so moved photos end as they do today; copies of one photo make its thumbnail once; the pictures being unpacked together stay under the 400 MB one may take today (`MAX_BYTES`), and HEICs share the 4 threads each uses alone today (`HEIC_THREADS`) [BE]
- [x] 0.5 h · `SCAN_THREADS` sets how many threads read: 1 to 16, else the server stops at start; without it, the number of cores up to 4; 1 reads one book at a time, as before — documented in [local.md](../run-deploy/local.md) [BE]
- [x] 0.5 h · `ScanMeasures` answers `threads`, and the log line at a scan's end names it, as step times summed over threads can exceed the scan's total [BE]
- [x] 1 h · Manage → Scans shows "Read by N threads at once" below the last scan's step times, for 2 or more [FE]
- [x] 0.25 h · Texts for the thread count, English and German [BE]
- [ ] 0.5 h · Measure by hand: a release build scans a CBZ or EPUB library, then a photo library, each from an empty catalog with `SCAN_THREADS=1`, then with the default; the second ends sooner
