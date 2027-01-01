# Own video library

State: in progress

The book server holds movies and shows itself, in time as the only server for them: it scans their
folders, fetches their details from TMDB, and shows' from TVmaze too, and sends each file as it is, for the device to decode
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

### 1 Catalog and scan
- [x] ? h · Library types Movies and Shows, owned by the video module, one folder each; neither becomes the other while it holds rows [BE]
- [x] ? h · Video's first migration: movies, shows, seasons, episodes, their files with tracks and chapters [DB]
- [x] ? h · ffprobe found on the `PATH`, where Homebrew installs or by `FFMPEG_PATH`, and run under limits; tried with real films and a playlist posing as one (`real_ffprobe`) [BE]
- [x] ? h · Names read as Plex and Jellyfin read them; samples, extras and a disc's own folders skipped [BE]
- [x] ? h · The scan takes `.mkv`, `.mp4`, `.m4v`, `.mov`, `.avi`, `.webm`, `.ts` and `.m2ts`; a moved or renamed one keeps its row [BE]
- [x] ? h · Subtitle files and pictures beside a video taken in [BE]
- [ ] ? h · ffmpeg in the Docker image as Debian 13's package, with Intel's graphics driver, and in the run guides; the image built and a scan run in it — open: building it, for which this Mac has no Docker [BE]
- [x] ? h · A server started on an empty data folder scans a generated library of each type, and again after files were renamed, replaced and deleted [BE]

### 2 Browse and play
- [x] ? h · Migration: `video_progress` — each user's place in a movie or an episode, watched or not, when — and the search index of titles [DB]
- [x] ? h · Who sees what: each route answers 404 for what the caller can't see, lists and search leave it out [BE]
- [x] ? h · Browse routes: movies, shows, seasons, episodes with their files, sorted, filtered and paged; next episode and continue watching; search; `ApiVersions::SERVED.current` 34 [BE]
- [x] ? h · Videos, the subtitle files beside them and pictures sent by their row's id, with range requests [BE]
- [x] ? h · The place in an item saved and read, watched set by hand for a movie, an episode, a season or a show, and offline progress taken in by its time, as a book's [BE]
- [x] ? h · The book server as one more `MediaServer` adapter, signed in with the app's own session, which renews its token during a film [FE]
- [x] ? h · Its libraries among the book server's own on Home and in the sidebar, Continue watching on top of Home, its titles in the search, Watch together on it, and Movies and Shows as types in Manage [FE]
- [x] ? h · An item's versions in the player's menu; no Quality there and no order by rating while the server offers neither [FE]
- [x] ? h · The app's buffer: 60 s ahead, at most 150 MB on a computer and 64 MB on a phone, instead of media_kit's 32 MB, which is 3 s of an 80 Mbit/s film [FE]
- [ ] ? h · Check by hand: a real Dolby Vision film is stored with its profile, which no film ffmpeg makes here can show [BE]

### 3 Details from TMDB and TVmaze
- [x] ? h · The key store for providers (`ProviderKeyCipher`, its routes) moves from books to the core, books' behaviour unchanged [BE]
- [ ] ? h · Migration: `video_metadata`, apart from what the files state so a rescan never overwrites it — provider, its id, the IMDb id, texts, genres, rating, when it was fetched — with people and their roles, seasons and episodes [DB]
- [ ] ? h · TMDB through the core's `providers`, with the admin's key: movies, shows, seasons, episodes, people, pictures, and the IMDb and TVDB ids; a sensitive library never goes online [BE]
- [ ] ? h · People and genres shown, genres as a filter, and the order by rating [BE] [FE]
- [ ] ? h · A bulk pass after a scan stores only a sure match; an admin picks among candidates, corrects or forgets one — forgotten, no pass matches it again — and sees the titles without one [BE] [FE]
- [ ] ? h · One language for the server's details, English where TMDB has none in it; an admin changes it [BE] [FE]
- [ ] ? h · Details and pictures from TMDB fetched again before they are 6 months old, else deleted: its terms allow no longer cache [BE]
- [ ] ? h · A title's pictures are the local ones, else the provider's [BE]
- [ ] ? h · TMDB's logo and notice where the app shows its details, and a link to the item's IMDb page [FE]
- [ ] ? h · Manage: the TMDB key, the language, the pass, the titles without a match [FE]
- [x] ? h · A name without spaces gives its year, a film's at its end and a show's before the episode's number [BE]
- [x] ? h · Migration: entries, people and pictures kept by their source and its number, for more sources than one [DB]
- [x] ? h · TVmaze as a source for shows, without a key and off until an admin switches it on: asked where TMDB has no certain entry or no key; TMDB asked again every 30 days [BE]
- [x] ? h · Manage: the switch for TVmaze; Find details asks TMDB or TVmaze for a show; TVmaze credited with its licence and the show's page [FE]
- [ ] ? h · Real answers of TMDB, through your key, compared with the field names the tests were written with; until then nothing above that asks TMDB is ticked [BE]

### 4 Conversion
- [x] ? h · Hardware encoders tried at start and the first that works used, else the processor's; the same trial finds how HDR becomes SDR; VideoToolbox tried for real [BE]
- [ ] ? h · NVENC, Quick Sync and VAAPI tried on a computer that has them: their commands are written and unit-tested, never run [BE]
- [ ] ? h · Dolby Vision without a normal HDR layer (profile 5) converted where ffmpeg has `libplacebo`, tried on such a computer; elsewhere it is sent as it is [BE]
- [x] ? h · Playback decision: the app sends what the device plays and a bitrate limit; the server answers the file, repackaging, sound only or full conversion, with the reason; what this server doesn't convert is answered as the file, marked so, for the app to try [BE]
- [x] ? h · Converted to H.264 and AAC, HDR as SDR; a stream is a whole playlist with parts of 6 s, cut at the picture's own keyframes where only the sound is converted [BE]
- [x] ? h · Conversion sessions: the server cuts ffmpeg's output into parts in a folder of the playback's own; a seek past what is written starts ffmpeg anew there; it ends on stop, 60 s without a request, or server stop, and its files go, also at the next start [BE]
- [x] ? h · ffmpeg started under ffprobe's limits on what a video may open, and stopped with the server [BE]
- [x] ? h · The server's buffer: ffmpeg waits 3 minutes ahead of the player and goes on at 2, parts watched more than a minute ago are deleted, and no session starts with less than 3 GB free [BE]
- [x] ? h · An admin's setting for converting pictures: off, up to 1080p sources, or all, and how many at once; it starts at up to 1080p with a hardware encoder and off without one. Repackaging and sound alone are always on; one conversion too many is refused with its own error [BE]
- [x] ? h · Text subtitles inside a converted stream, one that is pictures drawn into it [BE]
- [x] ? h · The app asks how each film is played, lists the sounds and subtitles only a conversion carries, offers only qualities below the film's own, and says why a conversion broke off [FE]
- [x] ? h · Manage: the setting for conversions and those running [FE]
- [x] ? h · A real server on an empty data folder played through the app's own player library: sound alone, a lower quality, 4K, seeks both ways, the end, a stop; no ffmpeg and no files left [BE] [FE]

### 5 Uploads, Synology and last checks
- [x] ? h · Uploads into a scanned Movies or Shows folder take video, subtitle and artwork files, previewed as the scan will read them [BE] [FE]
- [x] ? h · Texts for the library, matching, conversions and their errors, English and German [BE]
- [x] ? h · `docker.md`: on a Mac the server runs outside Docker, which reaches no VideoToolbox [BE]
- [ ] ? h · `synology.md` for a DS220+ with 2 GB, its Intel GPU passed to Docker and the setting for conversions — open: following it once on the NAS, `tailscale serve` there included [BE]
- [ ] ? h · Check by hand on the Mac mini: a movie and a show scanned and matched; a file played as it is with the server's CPU flat; the same at a lower quality, with seeks, on a phone away from home; stopped and resumed on another device; no ffmpeg process and no segments left afterwards
- [ ] ? h · Check by hand on the Synology: a scan ends, and a 4K film plays as it is on every device while the server's CPU stays flat

## Open decisions
- [ ] Further sources beside TMDB and TVmaze? TVDB's API needs a paid subscription ($12 a year) of each user, or a negotiated licence — blocks: nothing yet; a yes adds a task. Suggested: once titles turn up that neither has, or numbers unlike your files.

## Missing information
- [ ] What a DS220+ converts at full speed on its GPU, and whether its 2 GB are enough for a scan — answered by: trying it there
