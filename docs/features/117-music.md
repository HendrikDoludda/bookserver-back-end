# Music

State: not started

A music library on the server: its audio files become tracks, grouped into albums and artists by
their tags, streamed as they are and played in the audiobook player, with a queue and each user's
playlists.

## Build
- [ ] 2 h · Music's first migration, in its own list: `music_artists`; `music_albums` — title, album artist, year; `music_tracks` — album, disc and track number, title, genre, `duration_ms`, path, directory, fingerprint; `music_track_artists`, a track's artists in order [DB]
- [ ] 1 h · Music's migration: `music_playlists` — owner (`user_id`, with a foreign key), name — and `music_playlist_entries` — playlist, position, track — each row deleted with its owner, playlist or track [DB]
- [ ] 3.5 h · The music module's scan of its directories through 94's split: each audio file a track, read through 94's shared audio code — title, artists, album, album artist, disc and track number, year, genre, length; a file without tags takes its file name as title and its folder as album; only a changed file read again, by size and nanosecond time as a book's is [BE]
- [ ] 2 h · Albums and artists per the album decision; one left without tracks after a scan is deleted [BE]
- [ ] 1.5 h · An album's cover: its first track's front picture, else a `cover` or `folder` image in its folder — the rule moved from books' `audio_tracks::is_cover_image` into the shared audio code —, written through `Covers`, its name among the cover names music's `Module` gives the clean-up [BE]
- [ ] 3 h · `GET /music/artists`, `GET /music/artists/{id}/albums`, `GET /music/albums` and `GET /music/albums/{id}/tracks`, sorted and paged as the browse lists are (`browse.rs`); `GET /music/albums/{id}/cover`; `GET /music/tracks/{id}/file` through `serve_file` [BE]
- [ ] 2 h · Search finds artists, albums and tracks, under the FTS5 rule (`search.rs`) [BE]
- [ ] 3 h · Playlists: `GET` and `POST /music/playlists`, `PATCH` and `DELETE /music/playlists/{id}`, `PUT /music/playlists/{id}/tracks` with the whole order — the caller's own only, `user_id` from the session [BE]
- [ ] 0.5 h · Texts for the music screens, the queue and playlists, English and German [BE]
- [ ] 1 h · `LibraryType.music` in the app — a music library's form names its type Music, not Others — and a client for the music routes [FE]
- [ ] 0.5 h · The library form offers Search adult entries only for a library of a type books reads (`library_form_screen.dart`): the server refuses a change of it for a music library with 400 `invalid_request` [FE]
- [ ] 5 h · Browse: artists, an artist's albums, every album as a cover grid, an album's tracks; a music library in the sidebar opens them [FE]
- [ ] 4 h · The audiobook player takes a queue: an album, a playlist or one track; Up next, shuffle, repeat one or all [FE]
- [ ] 3 h · Playlists: create, rename and delete; add from a track's or an album's menu; reorder and remove inside one [FE]
- [ ] 2 h · Offline download of an album or a playlist, track by track through the offline download queue [FE]
- [ ] 1.5 h · Check by hand: a tagged album and an untagged folder scanned with their covers; a compilation listed as one album; an album played with shuffle and repeat; a playlist made, reordered and played on another device; an album downloaded and played in airplane mode

## Open decisions
- [ ] What makes an album? — blocks: albums and artists. Suggested: its album artist and album tags together; without an album artist, the album tag inside one folder — so a compilation whose tracks name different artists stays one album, listed under "Various artists".
- [ ] Gapless playback between an album's tracks? — blocks: the queue. Suggested: only as far as the audiobook player's `media_kit` does it by itself.

## Missing information
- [ ] How the music is tagged and laid out — tagged by a tool such as MusicBrainz Picard, or known only by its folder names — answered by: you, from your music folders
