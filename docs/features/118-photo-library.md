# Photo library

State: completed

A photo library on the server: each image is a photo and each folder an album, shown as a timeline
by the date taken, with thumbnails written at scan time. A folder of images is an image-folder book
in every other library; in a Photos library it is an album.

## Build
- [x] ? h · The photos module: `crates/photos` (`bookserver_photos`), `ModuleId::Photos` (`photos`), `LibraryType::Photos` (`photos`), the server's Cargo feature and its registration, with no tables, routes or scanner yet [BE]
- [x] 2 h · The module's first migration: `photos_albums` — directory, path, parent album — and `photos_items` — album, directory, path, format, taken at, width and height as shown, camera, whether it holds a location, fingerprint, file hash [DB]
- [x] ? h · Check `heifer` on a few of your own HEIC files, before the scan is built on it: each decodes upright and in the right colours [BE]
- [x] 4 h · The scan of its directories through the core's `Scanner`: each JPEG, PNG, WebP, GIF or HEIC (`.heic`, `.heif`, through `heifer` pinned to 1.9.0 with its `heic` feature alone) a photo — RAW files and videos, a Live Photo's `.mov` among them, skipped as any file that is no photo — and each folder holding photos, itself or in a folder below it, an album, nested as the folders are — the added folder itself only for photos directly in it, and never around the others; only a changed file read again, by size and nanosecond time [BE]
- [x] ? h · A moved or renamed photo keeps its row, found by its hash, and a photo whose file is gone is deleted, both through `ScanContext` as music's tracks are; an album left empty goes too [BE]
- [x] 2 h · A photo's details from its EXIF through `kamadak-exif`: taken at (`DateTimeOriginal`, kept as the camera's local time without a time zone, else the file's modified time), its orientation, the camera's make and model, whether it holds GPS coordinates; width and height from the header, once turned [BE]
- [x] 3 h · A thumbnail per photo at scan time: 512 px on its longer side, turned by its EXIF orientation — not a HEIC, which `heifer` already turns —, a HEIC's colours converted to sRGB and any other's colour profile kept, no EXIF, a JPEG named by the file's hash in a `photos_thumbnails/` folder of the data folder, written under a temporary name as covers are, and deleted by the next scan once no photo has that hash; one that can't be made is reported and tried again at each scan, its photo stored [BE]
- [x] ? h · A picture over 100 megapixels is not decoded but reported by the scan, for every format: a small file can unpack to gigabytes [BE]
- [x] ? h · The photo lists and the month counts leave out HEIC photos when the app asks (`heic=false`), and the counts state how many photos there are in all and how many of them are listed [BE]
- [x] 3 h · `GET /photos/libraries/{id}/months` (its photos counted, by month), `…/items` (its photos, newest first) and `…/albums` (its top albums), `GET /photos/albums/{id}` (its albums and counts) and `…/items` (its photos, oldest first), the photos paged in SQL: a library holds too many to sort in Rust for every page [BE]
- [x] 1.5 h · `GET /photos/items/{id}` — its details, never its coordinates, only that it holds some — `GET /photos/items/{id}/thumbnail`, and `GET /photos/items/{id}/file`, the original through `serve_file`, unchanged and with its coordinates [BE]
- [x] 1.5 h · Every photo route answers only albums and photos of a library the caller sees (`visible_libraries`) — 404 for the rest, as for an unknown id [BE]
- [x] ? h · Texts for the timeline, English and German [BE]
- [x] ? h · Texts for the viewer and the details, English and German [BE]
- [x] ? h · Texts for albums, English and German [BE]
- [x] 1 h · The Scans screen and the scan's problem texts name no kind of file — "files", not "books" —, as a scan reads music and photos too, English and German, in the server's texts and the app's built-in English [BE+FE]
- [x] 1 h · `LibraryType.photos` in the app and a client for the timeline's routes — the other photo routes join it with the screens that use them [FE]
- [x] 5 h · Timeline: a grid of thumbnails under month headings, newest first, loaded page by page, with a scroll thumb that shows the month; a photo library on Home or in the sidebar opens it [FE]
- [x] 3 h · Albums: a grid of albums, each shown by its first photo; an album's albums, then its photos, without HEIC and with the timeline's count line where the device can't display it [FE]
- [x] ? h · The app finds out as the first photo library opens whether its device can display HEIC, by decoding a tiny one it ships with; where it can't, it asks for the timeline without HEIC, and the top of the library says "120 of 340 photos shown — the rest are in a format this device can't display" [FE]
- [x] 4 h · The viewer: swipe between photos, pinch and double-tap zoom; the thumbnail at once, the original as it arrives; the date, camera, size in pixels, file, album and whether the file holds a location in a sheet [FE]
- [x] 3 h · Slideshow in the viewer: a play button turns to the next photo after a set time, counted once the photo's original shows or has failed, and from the last to the first; the bar hides while it plays; a tap, a swipe, an arrow key, a zoom or the app leaving the screen pauses it [FE]
- [x] 1 h · The time per photo — 3, 5, 10, 30 or 60 seconds, 5 at first — in a menu of the viewer's bar, kept on the device [FE]
- [x] 0.5 h · The screen stays awake while the slideshow plays, through `wakelock_plus` [FE]
- [x] 0.25 h · Texts for the slideshow, English and German [BE]
- [x] 0.5 h · Check by hand: the slideshow on the phone and on the Mac
- [x] 2 h · Check by hand: a Photos library scanned — albums as its folders, photos by date taken, a portrait photo upright in the grid and the viewer, as JPEG and as HEIC; the count shown on a device without HEIC; swipe and zoom on the phone; a photo opened over the remote address
- [x] 0.25 h · Check by hand: an account not assigned to the Photos library sees neither the library nor a photo in the app
