# Own video library

State: not started

The book server holds movies and shows itself, in time as the only server for them: it scans their
folders, fetches their details from TMDB and sends each file as it is, for the device to decode
([131](131-video-playback.md)). A server strong enough, such as a Mac mini M4, also converts for a slow
connection or device; one that isn't, such as a Synology, does without. The app shows them in the
screens it has for media servers.

```mermaid
flowchart TD
    A[App: item and what the device plays] --> Q{What fits?}
    Q -- everything --> D[File as it is, by range requests]
    Q -- all but the container --> R[Repackaged as HLS]
    Q -- all but the sound --> S[Picture copied, sound converted]
    Q -- not the picture, or the bitrate --> L{Does this server convert pictures?}
    L -- yes --> T[Converted, on the GPU]
    L -- no --> D
```

## Build

### Library
- [ ] ? h · Video's first migration, in its own list (`crates/video/migrations`): `video_movies`, `video_shows`, `video_seasons`, `video_episodes`; `video_files` — an item's versions, a file of several episodes naming each — with fingerprint, hash, container, length and bitrate; `video_tracks` — codec, language, channels, HDR and Dolby Vision profile, forced, default, or a subtitle file beside the video; `video_chapters` [DB]
- [ ] ? h · Migration: `video_progress` — each user's place in a movie or an episode, watched or not, when [DB]
- [ ] ? h · Migration: `video_metadata`, apart from what the files state so a rescan never overwrites it — provider, its id, the IMDb id, texts, genres, rating, when it was fetched — with people and their roles [DB]
- [ ] ? h · Library types Movies and Shows, owned by the video module: `Module`'s scanner, migrations, cover names and removed directories [BE]
- [ ] ? h · ffmpeg and ffprobe found at start, per the ffmpeg decision; without them the video module says so and scans nothing [BE]
- [ ] ? h · Names read as Plex and Jellyfin read them: `Movie (2019)`, versions, `S01E02`, `S01E01-E02`, specials, episodes by date, `{tmdb-…}`, `{tvdb-…}` and `{imdb-…}` ids; samples and extras skipped [BE]
- [ ] ? h · The scan through the core's `Scanner` takes `.mkv`, `.mp4`, `.m4v` and `.mov`: a new or changed file read with ffprobe, one that hangs given up on; a moved file keeps its row, found by a hash of its size, start and end instead of the whole file [BE]
- [ ] ? h · Subtitle files and local pictures beside a video taken in; its poster from the provider, else the local one [BE]
- [ ] ? h · Uploads into a scanned Movies or Shows folder take video, subtitle and artwork files, previewed as the scan will read them [BE] [FE]

### Details
- [ ] ? h · The key store for providers (`ProviderKeyCipher`, its routes) moves from books to the core, books' behaviour unchanged [BE]
- [ ] ? h · TMDB through the core's `providers`, with the admin's key: movies, shows, seasons, episodes, people, pictures, and the IMDb and TVDB ids; a sensitive library never goes online [BE]
- [ ] ? h · A bulk pass after a scan stores only a sure match; an admin picks among candidates, corrects or forgets one [BE] [FE]
- [ ] ? h · Details and pictures from TMDB fetched again before they are 6 months old, else deleted: its terms allow no longer cache [BE]
- [ ] ? h · TMDB's logo and notice where the app shows its details, and a link to the item's IMDb page [FE]

### Playing
- [ ] ? h · `GET /video/files/{id}/file` through `serve_file`, which has range requests already, for users who see the library [BE]
- [ ] ? h · Playback decision: the app sends what the device plays and a bitrate limit; the server answers the file, repackaging, sound only or full conversion, with the reason; a picture this server doesn't convert is answered as the file, marked so, for the app to try [BE]
- [ ] ? h · Conversion sessions: ffmpeg as a child process writes HLS in fMP4 into a folder of its own, one per playback; a seek past what is written starts it anew there; it ends on stop, 60 s without a request, sign-out or server stop, and its folder goes, also at the next start [BE]
- [ ] ? h · ffmpeg reads local files alone (`-protocol_whitelist`), and gets each path as one argument it can't take for an option or an address: a playlist posing as a video must reach nothing [BE]
- [ ] ? h · The server's buffer: ffmpeg pauses 3 minutes ahead of the player and goes on at 2, segments already watched are deleted, and no session starts while the drive is nearly full [BE]
- [ ] ? h · The app's buffer: 60 s ahead, at most 150 MB on a computer and 64 MB on a phone, instead of media_kit's 32 MB, which is 3 s of an 80 Mbit/s film [FE]
- [ ] ? h · Hardware encoders tried at start and the first that works used: VideoToolbox, NVENC, Quick Sync, VAAPI [BE]
- [ ] ? h · An admin's setting for converting pictures: off, up to 1080p sources, or all, and how many at once; it starts at up to 1080p with a hardware encoder and off without one. Repackaging and sound alone cost little and are always on; one conversion too many is refused with its own error [BE]
- [ ] ? h · HDR and Dolby Vision tone-mapped to SDR when converted for a device that shows neither [BE]
- [ ] ? h · Text subtitles sent as files of their own beside a converted stream, image ones burned in [BE]

### App
- [ ] ? h · Browse routes: libraries, movies, shows, seasons, episodes, people, sorted, filtered and paged as the lists are; next up and continue watching; search; `ApiVersions::SERVED.current` raised [BE]
- [ ] ? h · The place in an item saved and read, watched set by hand, and offline progress taken in by its time, as a book's [BE]
- [ ] ? h · The book server as one more `MediaServer` adapter, signed in with the app's own session, so the library, show, item and player screens and Watch together serve it unchanged [FE]
- [ ] ? h · Manage: the TMDB key, matching an item, the setting for conversions and those running [FE]
- [ ] ? h · The player's quality choice offers only what the server converts [FE]
- [ ] ? h · Texts for the library, matching, conversions and their errors, English and German [BE]
- [ ] ? h · `run-deploy/`: installing ffmpeg; on a Mac the server runs outside Docker, which reaches no VideoToolbox; a page for Synology, with its Intel GPU passed to Docker and the setting for conversions [BE]
- [ ] ? h · Check by hand on the Mac mini: a movie and a show scanned and matched; a file played as it is with the server's CPU flat; the same at a lower quality, with seeks, on a phone away from home; stopped and resumed on another device; no ffmpeg process and no segments left afterwards
- [ ] ? h · Check by hand on the Synology: a scan ends, and a 4K film plays as it is on every device while the server's CPU stays flat

## Open decisions
- [ ] Where does ffmpeg come from? — blocks: finding ffmpeg. Suggested: in the Docker image as Debian's package with the VAAPI driver for Intel GPUs, on the other platforms installed by the admin and found on the `PATH` or by `FFMPEG_PATH`; it runs as a program of its own, so the server stays MIT.
- [ ] TVDB as a second provider? Its API needs a paid subscription ($12 a year) of each user, or a negotiated licence — blocks: nothing yet; a yes adds a task. Suggested: once a show turns up that TMDB numbers unlike your files.
- [ ] H.264 alone as the format converted to, or HEVC and AV1 too? — blocks: hardware encoders. Suggested: H.264 with AAC — every device plays it; HEVC later, for HDR away from home.

## Missing information
- [ ] The Synology's exact model and memory: a DS220+ has an Intel Celeron J4025, so the `amd64` image fits it, but only 2 GB from the factory — answered by: you, in DSM under Control Panel → Info Center
- [ ] What a DS220+ converts at full speed on its GPU, and whether 2 GB are enough for a scan — answered by: trying it there
