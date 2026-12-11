# Scan insight & speed

State: in progress

A scan reports where its time goes — per step, per byte, its slowest books — so the scanner is
made faster from measurements on a real library, not guesses.

## Build
- [x] 0.25 h · Dev builds compile every dependency optimised — `[profile.dev.package."*"] opt-level = 3` in Cargo.toml, replacing the argon2-only entry; release builds don't change [BE]
- [x] 3 h · `ScanReport` times each step over the whole scan — walking the folders, hashing, reading details and covers, storing — and counts the bytes hashed; `FinishedScan` answers them as `measures` in `GET /api/v1/scan/status`, `null` for a scan that stopped early [BE]
- [x] 1.5 h · The scan keeps its 10 slowest books — path relative to its directory, format, size and time — and `FinishedScan` answers them [BE]
- [x] 1 h · `RunningScan` answers the book it is on, relative to its directory, and how long the scan has run [BE]
- [x] 0.5 h · A log line as a scan ends: its counts, step times, bytes hashed and books per second [BE]
- [x] 2.5 h · Manage → Scans shows the running scan's book and time, and the last scan's step times, bytes hashed and slowest books [FE]
- [x] 0.5 h · Texts for the new fields, English and German [BE]
- [x] 1 h · Measure by hand: a release build scans your library — 300 to 400 GB on an SSD — from an empty catalog, then again unchanged; the step times add up to about each scan's total
- [ ] 10 h · Once the measurement shows hashing or the covers of CBZ, EPUB and image-folder books taking most of a first scan: worker threads hash and read the details and covers of new and changed books while one writer stores them, in the order the walk found them, so moved and duplicate files end as they do today; PDF covers stay one at a time, as pdfium-render's lock (`thread_safe`) sequences every PDFium call; the stall watchdog hears every worker [BE]
