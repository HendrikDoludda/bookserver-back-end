# Photo library

State: blocked

**Blocked:** needs the modular core ([94](94-modular-core.md)) — photos are a module with tables of its own, scanned through 94's split along the library type — and per-library permissions ([92](92-per-library-permissions.md)), so a photo library reaches only the users it is assigned to.

A photo library on the server: each image is a photo and each folder an album, shown as a timeline
by the date taken, with thumbnails written at scan time. A folder of images is an image-folder book
in every other library; in a Photos library it is an album.

## Build
- [ ] 2 h · Migration: `photo_albums` — directory, path, parent album — and `photo_items` — album, path, taken at, width and height as shown, camera, whether it holds a location, fingerprint [DB]
- [ ] 4 h · `LibraryType::Photos` (`photos`), and the scan of its directories through 94's split: each JPEG, PNG, WebP or GIF a photo — HEIC and RAW per their decisions — and each folder holding photos an album, nested as the folders are; only a changed file read again, by size and nanosecond time [BE]
- [ ] 2 h · A photo's details from its EXIF through `kamadak-exif`: taken at (`DateTimeOriginal`, else the file's modified time), its orientation, the camera's make and model, whether it holds GPS coordinates; width and height through `imagesize`, swapped for an orientation that turns it [BE]
- [ ] 3 h · A thumbnail per photo at scan time: 512 px on its longer side, turned by its EXIF orientation, a JPEG named by the photo's id in a `photo_thumbnails/` folder of the data folder, written under a temporary name as covers are, and deleted with its photo [BE]
- [ ] 3 h · `GET /photos/albums` (the top albums), `GET /photos/albums/{id}` (its albums, and its photos by date taken, paged) and `GET /photos/timeline` (every photo, newest first, paged, with each month's count) [BE]
- [ ] 1.5 h · `GET /photos/items/{id}` — its details, never its coordinates — `GET /photos/items/{id}/thumbnail`, and `GET /photos/items/{id}/file`, the original through `serve_file` [BE]
- [ ] 1.5 h · Every photo route answers only albums and photos of a library the caller is assigned to, through 92's check — 404 for the rest, as for an unknown id [BE]
- [ ] 0.5 h · Texts for the timeline, albums, the viewer and the details, English and German [BE]
- [ ] 1 h · `LibraryType.photos` in the app and a client for the photo routes [FE]
- [ ] 5 h · Timeline: a grid of thumbnails under month headings, newest first, loaded page by page, with a scroll thumb that shows the month; a photo library in the sidebar opens it [FE]
- [ ] 3 h · Albums: a grid of albums, each shown by its first photo; an album's albums, then its photos [FE]
- [ ] 4 h · The viewer: swipe between photos, pinch and double-tap zoom; the thumbnail at once, the original as it arrives; the date, camera and size in a sheet [FE]
- [ ] 2 h · Check by hand: a Photos library scanned — albums as its folders, photos by date taken, a portrait photo upright in the grid and the viewer; an account not assigned to it sees neither the library nor a photo; swipe and zoom on the phone; a photo opened over the remote address

## Open decisions
- [ ] HEIC, an iPhone's format: `libheif` through `libheif-rs` — a C library (LGPL) shipped beside the server as PDFium is — the pure-Rust `heic` crate, or left out? — blocks: the scan. Suggested: left out until the formats item shows it is needed; a HEIC is then reported as a file the scan can't read.
- [ ] RAW files (`.dng`, `.cr3`, `.nef`, `.arw`): left out, or shown through the JPEG preview most of them embed? — blocks: the scan. Suggested: left out, skipped as any file that is no photo.
- [ ] Coordinates in a served original: sent as they are, or stripped? — blocks: the original's route. Suggested: as they are — only users assigned to the library reach the file, the details never send them, and stripping means rewriting each file as it is served, which breaks range requests.
- [ ] Videos in a photo folder — a phone's `.mov` and `.mp4`: skipped, or played as they are with `media_kit` ([108](108-media-server-video.md))? — blocks: the scan. Suggested: skipped here; a feature of their own once 108's player exists.
- [ ] A preview between thumbnail and original for the viewer, written at scan time? — blocks: the viewer. Suggested: none — add one only if originals open too slowly over the remote address.

## Missing information
- [ ] Which formats the photos are in — camera JPEGs, an iPhone's HEIC, RAW — and roughly how many — answered by: you, from your photo folders
