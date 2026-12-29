# PDF covers in helper processes — manual checks

Each scan needs an empty catalog: start a release build with `DATA_DIR` naming a new folder.

- [ ] The start log says "PDFium loaded from …".
- [ ] A PDF library, scanned with `SCAN_THREADS=1` and then with the default: the second ends sooner, both found the same number of books, and covers and page counts show in the app.
- [ ] While a PDF scan runs, Activity Monitor lists several processes with the server's name. Force-quit a helper — double-clicking it shows the server as its parent process: the scan goes on, and Manage → Scans names one book it couldn't read.
- [ ] The next scan adds that book.
