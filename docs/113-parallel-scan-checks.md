# Parallel scan — manual checks

Each scan needs an empty catalog: start a release build with `DATA_DIR` naming a new folder.

- [ ] A CBZ or EPUB library, scanned with `SCAN_THREADS=1` and then with the default: the second ends sooner, and both found the same number of books.
- [ ] A photo library, the same way; its thumbnails show in the app.
- [ ] Manage → Scans says "Read by 4 threads at once" below the times of the second scan, and nothing of threads for the first.
- [ ] While a first scan runs, the app still lists and opens books without waiting.
