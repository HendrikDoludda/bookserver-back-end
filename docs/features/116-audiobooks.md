# Audiobooks

State: not started

The server hosts audiobooks as books — one audio file, or a folder of tracks — so series, authors,
progress, read state, plan to read, search, metadata and offline download work for them as they do
for an EPUB. The server streams each file as it is and the app's player decodes it: the server
transcodes nothing.

## Build
- [ ] 1 h · Migration: `books.duration_ms`, a book's length summed over its tracks, and `books.narrator`; both `NULL` for every other format [DB]
- [ ] 2 h · `BookFormat::Audio` (one file) and `BookFormat::AudioFolder` (a folder of tracks in natural order), stored as `audio` and `audio_folder`, over `.m4b`, `.m4a`, `.mp3`, `.opus`, `.ogg` and `.flac`, found by the scan per the one-or-several and disc-folder decisions; a folder holding tracks is an audio book whose images are its cover, never an image folder's pages [BE]
- [ ] 1.5 h · Series matching for audio books, per the same-title decision [BE]
- [ ] 3 h · A book's details from its tags through `lofty`, read with the one open of its file as `file_details.rs` reads the other formats — a folder's from its first track: the album, else a single file's title, as `display_title`; the album artist, else the artist, as its author; the comment as its description; the length as `duration_ms`, a folder's summed over every track — each only while the book has none, as for an EPUB [BE]
- [ ] 1 h · The narrator from the tag the narrator item names, only while the book has none [BE]
- [ ] 2 h · A book's cover: the front picture its tags hold, else their first picture, else for a folder of tracks a `cover` or `folder` image (`.jpg`, `.png`, `.webp`) in it — written through `Covers` as a page's is [BE]
- [ ] 1 h · A folder of tracks' fingerprint is a digest of its tracks' and its cover image's names, sizes and times, as an image folder's is of its pages [BE]
- [ ] 3 h · Chapters from the file, read on request as a book's pages are, in `spawn_blocking`: an MP4's chapter list or chapter track (`mp4ameta`), an MP3's ID3v2 `CHAP` frames, else one chapter per track named by its title tag, else its file name — each with its start in milliseconds from the book's start [BE]
- [ ] 2 h · `GET /books/{id}/tracks` — each track's number, name and duration, and the chapters — and `GET /books/{id}/tracks/{number}`, the track through `serve_file`, so the player seeks by range requests; a single file lists as one track and plays through `GET /books/{id}/file` [BE]
- [ ] 1 h · `LibraryType::Audiobooks` (`audiobooks`), with Open Library and Wikidata as its providers and volume sources, as a books library has [BE]
- [ ] 1.5 h · Uploads take audio files by the scan's rule: a single-file book as a book file, a track as a page is taken, under the folder rules (`uploads.rs`) [BE]
- [ ] 0.5 h · Chapters added by hand and checkpoints ([102](102-series-checkpoints.md)) in an audio book, per the hand-chapters decision [BE]
- [ ] 0.5 h · `duration_ms` and `narrator` in `GET /books/{id}` and the book lists; the API version rises [BE]
- [ ] 0.5 h · Texts for the player, the Audiobooks type, durations, speed and the sleep timer, English and German [BE]
- [ ] 1 h · `BrowseApi` reads the audio formats, `duration_ms`, `narrator` and the track list; `LibraryType.audiobooks` with its icon and name in the library form [FE]
- [ ] 2 h · The audio player package per the player decision, set up on Android, macOS, Windows and Linux; its licences join [85](85-downloadable-builds.md)'s notices [FE]
- [ ] 5 h · The player screen: cover, title and chapter; play and pause, back 15 s and forward 30 s, one seek bar over the whole book — a folder's tracks as one timeline — and the chapter list to jump to; an audio book's card opens it where a reader opens (`open_book.dart`) [FE]
- [ ] 2 h · Speed from 0.5× to 3× in steps of 0.1, kept on the device; a sleep timer — 5 to 120 minutes, or the chapter's end — that fades out [FE]
- [ ] 3 h · Playing on with the screen off or the app in the background, with the system's controls — lock screen, notification, media keys — per the player decision [FE]
- [ ] 2 h · A mini player above every screen while a book plays — cover, title, play and pause; a tap opens the player [FE]
- [ ] 1.5 h · The place saved through `ProgressSaver` as milliseconds of `duration_ms` — every 15 s while playing, on pause and on leaving — and the book opened at the server's place; finished at the end or by hand, as a reader's is [FE]
- [ ] 1 h · At the end, the next volume ([100](100-next-volume.md)) as a reader offers it [FE]
- [ ] 1 h · The book menu shows the duration and the narrator where it shows a book's pages or words [FE]
- [ ] 3 h · Offline download ([39](39-offline-download.md)): a single file whole through `GET /books/{id}/file`, a folder track by track with its track list; the player plays a stored copy from its files [FE]
- [ ] 2 h · Check by hand: an M4B with chapters and a folder of MP3s, each scanned with cover, title, author, narrator and duration; played, sought and resumed on another device at the same place; speed, the sleep timer and the lock-screen controls on the phone; a downloaded book played in airplane mode

## Open decisions
- [ ] When do audio files make one book, and when several? — blocks: the formats task, uploads. Suggested: an `.m4b` is always a book of its own; the other audio files of a folder are the tracks of one book named after the folder — its name parsed for series and volume as an image folder's is — and a directory's root holds no tracks, as it holds no pages.
- [ ] Disc folders — `CD1`, `Disc 2` — inside a book's folder: one book, or one each? — blocks: the formats task. Suggested: one book, its discs in natural order, when every subfolder holds only tracks.
- [ ] An ebook and an audiobook of the same title: one series, or two? — blocks: series matching. Suggested: two — a series holds audio books or the others, never both, so Next volume and the read counts never mix reading and listening.
- [ ] Which player package? — blocks: the package task, background playback. Suggested: `just_audio`, with `audio_service` for the system's controls and `just_audio_media_kit` as its player on Windows and Linux; `media_kit` alone, as [108](108-media-server-video.md) uses it, plays every format but brings no system controls.
- [ ] Chapters added by hand and checkpoints in an audiobook: at a time, or none? — blocks: the hand-chapters task. Suggested: none — both are refused for an audio book, as a chapter is for a flowing EPUB; its chapters come from its file.

## Missing information
- [ ] How the audiobooks lie on disk — single M4Bs, a folder of MP3s each, disc folders, several books in one folder — answered by: you, from your audiobook folders
- [ ] Which tag holds the narrator in your files — answered by: you, from a few of your audiobooks (`ffprobe` lists every tag)
- [ ] Which formats the chosen player plays on each platform — Ogg and Opus on macOS above all — answered by: a test file of each format on every platform, once the player is chosen
