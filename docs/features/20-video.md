# Video library & direct play

State: blocked

**Blocked:** needs the modular core ([94](94-modular-core.md)) — video is its second module.

The same server that streams books also streams video: one machine, one copy of the files, no
second media server. The app plays files directly with range requests and decodes them on the
device, so the server never transcodes. The second door, for Infuse, is
[70](70-webdav-for-infuse.md).

## Build
- [ ] ? h · Video in the data model, per the data-model decision — today `LibraryType` (`Books | Comics | Magazines | Documents | Others`) and `BookFormat` have no video variants, and no table has season or episode columns [DB] [BE]
- [ ] ? h · Video files upload through [05](05-uploads-and-ingestion.md)'s folder upload: its kinds of file and its preview take the video kinds the scanner reads [BE]
- [ ] ? h · Scanner accepts video files: `book_format` knows only `pdf`, `epub` and `cbz`, and `page_media_type` only `jpg`, `jpeg`, `png` and `webp`, so an `.mkv` is skipped [BE]
- [ ] ? h · Identify video files without hashing them whole — `read_contents` runs BLAKE3 over the entire file for every new file, which means reading gigabytes per video; use size plus modification time, or hash only a prefix [BE]
- [ ] ? h · Direct-play endpoint for video, built like `request_file`: `serve_file` hands the request to `tower_http`'s `ServeFile`, which already gives Range / 206 / `If-Range` / `HEAD` — no hand-rolled range code, no transcoding [BE]
- [ ] ? h · In-app video player that decodes on the device (e.g. Flutter's `media_kit`, which bundles ffmpeg — an app dependency, not a Rust crate) [FE]
- [ ] ? h · Check by hand: the app plays an MKV and an MP4 end to end while the server's CPU stays flat (no transcode process)

## Open decisions
- [ ] Where does video live in the data model: nullable video columns on `books` / `series`, or its own table and struct? — blocks: video in the data model. Suggested: decide when video starts — for movies, series with seasons and episodes, and originals.
