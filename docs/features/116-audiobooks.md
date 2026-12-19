# Audiobooks

State: blocked

**Blocked:** the Android setup can't be built on this Mac, which has no Android toolchain: it is verified once `build-apk` builds it on a machine with Android Studio.

The server hosts audiobooks as books — one audio file, or a folder of tracks — so series, authors,
progress, read state, plan to read, search, metadata and offline download work for them as they do
for an EPUB. The server streams each file as it is and the app's player decodes it: the server
transcodes nothing.

## Build
- [x] 1 h · Migration: `books.duration_ms`, a book's length summed over its tracks, and `books.narrator`; both `NULL` for every other format [DB]
- [x] 1.5 h · `BookFormat::Audio` (one `.m4b`) and `BookFormat::AudioFolder` (a folder of tracks in natural order), stored as `audio` and `audio_folder`, over `.m4b`, `.m4a`, `.mp3`, `.aac`, `.flac`, `.ogg`, `.oga`, `.opus`, `.wav`, `.aiff` and `.aif`: an `.m4b` is always a book of its own; the other audio files of a folder are the tracks of one book named after the folder, its name parsed for series and volume as an image folder's is; a directory's root holds no tracks, as it holds no pages; a folder holding tracks is an audio book whose images are its cover, never an image folder's pages [BE]
- [x] 1 h · Disc folders — `CD1`, `Disc 2`, `Disk_3`: `cd`, `disc` or `disk`, an optional separator, 1–3 digits — make one book of the folder holding them, its discs' tracks in natural order, when that folder holds no tracks itself and every visible subfolder of it has a disc name; a scan of one disc folder scans its book [BE]
- [x] 1.5 h · Series matching for audio books: a series holds audio books or the others, never both — an audio book and an ebook of the same title make two series [BE]
- [x] 1 h · A series merge that would mix audio books with other books answers 409 `mixed_series`, its text in English and German [BE]
- [x] 3 h · A book's details from its tags through `lofty`, read with the one open of its file as `file_details.rs` reads the other formats — a folder's from its first track: the album, else a single file's title, as `display_title`; the album artist, else the artist, as its author; the comment as its description — each only while the book has none, as for an EPUB; the length as `duration_ms`, a folder's summed over every track, replaced as a page count is [BE]
- [x] 1 h · The narrator from a `NARRATOR` Vorbis comment, an ID3v2 `TXXX:NARRATOR` frame or MP4's `©nrt` atom — each read by its name, as `lofty` has no key for it — only while the book has none [BE]
- [x] 2 h · A book's cover: the front picture its tags hold, else their first picture, else for a folder of tracks a `cover` or `folder` image (`.jpg`, `.jpeg`, `.png`, `.webp`; `audio_tracks::is_cover_image`) in it — written through `Covers` as a page's is [BE]
- [x] 1 h · A folder of tracks' fingerprint is a digest of its tracks' and its cover image's names, sizes and times, as an image folder's is of its pages [BE]
- [x] 3 h · Chapters from the file, read on request as a book's pages are, in `spawn_blocking`: an MP4's chapter track, else its `chpl` list, through our own bounded reader (at most 2 000 chapters, titles cut to 500 characters, each atom read at most 1 MiB); an MP3's ID3v2 `CHAP` frames; else one chapter per track named by its title tag — a title that is only the track's file name without its extension counts as none — else without a name, which the app shows by its number — each with its track and its start in milliseconds from that track's start [BE]
- [x] 2 h · `GET /books/{id}/tracks` — each track's number, name and duration, and the chapters — and `GET /books/{id}/tracks/{number}`, the track through `serve_file`, so the player seeks by range requests; a single file lists and plays as track 1; both, and `GET /books/{id}/file` for an `.m4b`, answer a standard audio media type (`audio/mp4`, not `audio/m4b`) [BE]
- [x] 1 h · `LibraryType::Audiobooks` (`audiobooks`), with Open Library and Wikidata as its providers and volume sources, as a books library has [BE]
- [x] 1.5 h · Uploads take audio files by the scan's rule: a single-file book as a book file, a track as a page is taken, under the folder rules (`uploads.rs`) [BE]
- [x] 0.5 h · An audio book refuses chapters added by hand and checkpoints, as a flowing EPUB refuses a chapter (`book_chapters.rs`, `checkpoints.rs`) [BE]
- [x] 0.5 h · `duration_ms` and `narrator` in `GET /books/{id}` and the book lists; the API version rises [BE]
- [x] 0.5 h · Texts for the player, the Audiobooks type, durations, speed, the sleep timer and a chapter without a name ("Chapter {number}"), English and German [BE]
- [x] 0.25 h · The note of `player.now_playing` also covers the Android notification channel it names — Settings → Apps → the app's notifications — not only the mini player [BE]
- [x] 1 h · `BrowseApi` reads the audio formats, `duration_ms`, `narrator` and the track list; `LibraryType.audiobooks` with its name in the library form; uploads read the `track` and `cover` kinds; an audio book opens no reader and offers no download until the player and its downloads come [FE]
- [x] 1.5 h · `audio_service` beside the app's `media_kit`, and `audio_service_mpris` on Linux; iOS declares background audio (`UIBackgroundModes`); macOS and Windows need nothing new; their licences come with the packages' in Flutter's notices, as [85](85-downloadable-builds.md)'s do [FE]
- [ ] 0.5 h · Android: `MainActivity` extends `AudioServiceActivity`, keeping the audio-focus channel; the manifest declares the `AudioService` (`mediaPlayback`), the `MediaButtonReceiver`, and the `WAKE_LOCK`, `FOREGROUND_SERVICE` and `FOREGROUND_SERVICE_MEDIA_PLAYBACK` permissions; the player's notification has a one-colour headphones icon (`drawable/ic_stat_audiobook`, kept from resource shrinking by `raw/keep.xml`) [FE]
- [x] 5 h · The player screen: cover, title and chapter; play and pause, back 15 s and forward 30 s, one seek bar over the whole book — a folder's tracks as one timeline — and the chapter list to jump to; an audio book's card opens it where a reader opens (`open_book.dart`); it pauses when another app or a call takes the sound, or the headphones are unplugged (`audio_session`) [FE]
- [x] 2 h · Speed from 0.5× to 3× in steps of 0.1, kept on the device; a sleep timer — 5 to 120 minutes of playing, or the chapter's end — that fades out over 10 s [FE]
- [x] 3 h · Playing on with the screen off or the app in the background, with the system's controls — lock screen, notification, media keys: play and pause, back 15 s and forward 30 s, the previous and next chapter, the bar to seek — through `audio_service` on Android, iOS, macOS and Linux; Windows, which it doesn't serve, plays on without them [FE]
- [x] 2 h · A mini player under every screen but those filling the window — the player's own, the readers, the video player — while a book is loaded: cover, title and chapter, play and pause, and Close, which unloads the book as the system's Stop does; a tap opens the player [FE]
- [x] 1.5 h · The place saved through `ProgressSaver` as milliseconds of `duration_ms` — every 15 s while playing, on pause and on leaving — and the book opened at the server's place; finished at the end or by hand, as a reader's is [FE]
- [x] 1 h · At the end, the next volume, as a reader offers it [FE]
- [x] 1 h · The book menu shows the duration and the narrator where it shows a book's pages or words [FE]
- [x] 3 h · Offline download: a single file whole through `GET /books/{id}/file`, a folder track by track with its track list; the player plays a stored copy from its files [FE]
- [x] 2 h · `ApiClient.download(…, resume: true)` keeps a broken-off file and its `<file>.resume` sidecar (`{etag, length}`, written before the first byte and after a flush every 8 MiB), and asks for the rest with `Range` and `If-Match`: a 206 from that length appends; a 200 writes from 0; a 412, a 416 or a 206 from elsewhere starts over once; a file is whole only without its sidecar [FE]
- [x] 1.5 h · A download keeps its book's `staging/<id>` across failures — emptied first when its `version.json` (the book's `last_modified`, `file_size` and page or track list) changed — fetches its files with `resume`, skips those already whole, and deletes it when the user cancels; a 404 for the book's own answer drops the download and its staging, with no badge [FE]
- [x] 1.5 h · The queue is kept in `queue.json` — each download's id, series and whether it failed, in order — and restored at start: waiting and running downloads go on by themselves, failed ones keep their badge; the start sweeps every staging entry no queued download owns [FE]
- [x] 0.25 h · A failed download's book menu offers Cancel download beside Download [FE]
- [x] 0.25 h · A test of `serve_file` holds what the app's resume relies on: `If-Match` with the served ETag plus `Range` answers 206, a stale ETag 412, a range past the end 416 [BE]
- [x] 0.25 h · A stop that comes while `download` reads what a broken-off download kept ends it with `DownloadCancelled` alone, no uncaught error [FE]
- [x] 0.25 h · A stopped download sends no more requests: a stop that comes while it reads what was kept, or while it turns a changed file away, ends it before it asks [FE]
- [ ] ? h · A track libmpv opens but can't decode — such as AAC inside a WAV, from `ffmpeg -i track.flac -c:a aac out.wav` — fails the player, which then shows `player.audio_failed` as it does for a track that doesn't open; a track that played and then breaks is still played past [FE]

## Missing information
- [ ] What libmpv reports for a track it opens but can't decode — an error message, the file ending with an error, or only a position that never moves — answered by: opening that WAV in the app with libmpv's log on

