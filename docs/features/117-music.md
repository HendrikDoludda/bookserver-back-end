# Music

State: in progress

A music library on the server: its audio files become tracks, grouped into albums and artists by
their tags, streamed as they are and played in the audiobook player, with a queue and each user's
playlists.

## Build
- [x] 1.5 h · The shared audio code (`crates/audio/src/tags.rs`) reads what music needs: album artists and track artists apart — Picard's `ARTISTS` list before the `ARTIST` tags —, disc and track number — a "3/12" read as 3 —, year and genres; `artists` stays as books reads it [BE]
- [x] 2 h · Music's first migration, in its own list: `music_artists` — name, `match_key` unique, one row per name across the server; `music_albums` — directory, title, album artist, `match_key` unique within its directory, year, cover; `music_tracks` — album, directory, path, title, disc and track number, genres, `duration_ms`, fingerprint, hash; `music_track_artists`, a track's artists in order; an album or an artist still named by a row can't be deleted [DB]
- [x] 1 h · Music's migration: `music_playlists` — owner (`user_id`, with a foreign key), name — and `music_playlist_entries` — playlist, position, track — each row deleted with its owner, playlist or track; a track may sit in a playlist more than once, and a user's playlists may share a name [DB]
- [x] 3 h · The generic scan code moves from books' scanner to the core, books' behaviour unchanged: `Measure`, file hashing and fingerprints, the root check, the drive guard (`ScanContext`: which rows are lost or gone) and `match_key` [BE]
- [x] 3 h · The music module's scan of its directories through the core's `Scanner`: each audio file a track, read through the shared audio code — title, track artists, album, album artist, disc and track number, year, genres, length; a file without tags takes its file name as title and its folder as album; only a changed file read again, by size and nanosecond time as a book's is [BE]
- [x] 1.5 h · A moved or renamed track keeps its row: a new file takes over the row with its hash that the scan lost, as a book does [BE]
- [x] 1.5 h · A track whose file is gone is deleted after the scan's inserts — never in a directory whose root is missing or unreadable, or holds no track when read whole, nor under a folder the walk couldn't read, as books' (`root_present`, `folder_scanner.rs`) [BE]
- [x] 2 h · Albums and artists: an album is its album artist's and album tag's, else — no album artist — its album tag's inside one folder — a disc folder (`CD1`, `Disc 2`) counting as the one above it —, always within one added directory; several album-artist tags are one album artist, joined by ", "; an artist is one row per name, found by its name lowercased and composed (NFC), as a series is; an album or artist left without tracks after a scan is deleted [BE]
- [x] 1 h · `Module::removing_directory`: a removed directory's tracks and albums, and the artists left without a track or an album [BE]
- [x] 2 h · The list, search and file-serving code books keeps private moves to the core, books' behaviour unchanged: `SortDirection`, paging, folded names and initials (`listing.rs`), the FTS5 expression (`search_words.rs`), `inside` (`stream_reader.rs`), `Picture::read` (`cover_image_retriever.rs`) and `is_cover_image` (the shared audio code) [BE]
- [x] 1.5 h · An album's cover: the front picture of the first of its tracks a scan reads that holds one, else a `cover` or `folder` image beside that track or above its disc folder — the rule moved from books' `audio_tracks::is_cover_image` into the shared audio code —, taken only while the album has none, written through `Covers` under its picture's BLAKE3, its name among the cover names music's `Module` gives the clean-up [BE]
- [x] 3 h · `GET /music/libraries/{id}/artists`, `GET /music/libraries/{id}/albums`, `GET /music/artists/{id}/albums` filtered by `library`, and `GET /music/albums/{id}/tracks`, sorted and paged as the browse lists are (`browse.rs`); an album's main artists are its album artist, else each of its tracks' first artist: the artist lists and an artist's albums hold main artists only; an album answers its one main artist, else `various_artists: true` for several; a library of another type answers 404; `GET /music/albums/{id}/cover`; `GET /music/tracks/{id}/file` through `serve_file`; `ApiVersions::SERVED.current` raised [BE]
- [x] 2 h · `GET /music/search` finds main artists by name, albums by title and tracks by title and every artist's name, under the FTS5 rule (`search.rs`) — music's own route, as `GET /search` is books' [BE]
- [x] 3 h · Playlists: `GET` and `POST /music/playlists`, `PATCH` and `DELETE /music/playlists/{id}`, `GET` and `PUT /music/playlists/{id}/tracks`, the PUT with the whole order — the caller's own only, `user_id` from the session [BE]
- [x] 0.5 h · Texts for the music screens, the queue and playlists, English and German [BE]
- [ ] 1 h · `LibraryType.music` in the app — a music library's form names its type Music, not Others — and a client for the music routes [FE]
- [ ] 0.5 h · The library form offers Search adult entries only for a library of a type books reads (`library_form_screen.dart`): the server refuses a change of it for a music library with 400 `invalid_request` [FE]
- [ ] 5 h · Browse: artists, an artist's albums, every album as a cover grid, an album's tracks; a music library in the sidebar opens them [FE]
- [ ] 1.5 h · Search shows the artists, albums and tracks of `GET /music/search` beside books' results [FE]
- [ ] 4 h · The audiobook player takes a queue: an album, a playlist or one track; Up next, shuffle, repeat one or all [FE]
- [ ] 3 h · Playlists: create, rename and delete; add from a track's or an album's menu; reorder and remove inside one [FE]
- [ ] 2 h · Offline download of an album or a playlist, track by track through the offline download queue [FE]
- [ ] 1.5 h · Check by hand: a tagged album and an untagged folder scanned with their covers; a compilation listed as one album; an album played with shuffle and repeat; a playlist made, reordered and played on another device; an album downloaded and played in airplane mode

## Open decisions
- [ ] Gapless playback between an album's tracks? — blocks: the queue. Suggested: only as far as the audiobook player's `media_kit` does it by itself.
