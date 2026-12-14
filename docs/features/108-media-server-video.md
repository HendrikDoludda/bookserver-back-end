# Video from Plex, Jellyfin and Emby

State: in progress

The app plays video from the media servers people already run — Plex, Jellyfin and Emby: it signs
in to them, lists their movie and show libraries and plays with `media_kit`, whose libmpv decodes
nearly any file on the device. Each media server does its own scanning, metadata, intro and credits
detection and transcoding; the book server isn't involved.

## Build
- [x] 7 h · Spike in a scratch app outside both repos, on the published `media_kit` (else its main at a pinned commit): on macOS (sandboxed), the Android emulator, the iOS simulator and Linux (built on Ubuntu 22.04, run on Debian 12) an https video plays with `tls-verify=yes`; a self-made certificate is refused, also behind an HLS playlist; `tls-ca-file` shows whether a CA file is needed; whether `Media.httpHeaders` reach HLS segments and follow a redirect to another host; the screen stays on; each platform's libmpv/FFmpeg licence (Windows' too) and size gain recorded. Stops for a decision if a platform can't check certificates, needs a shipped CA bundle, is GPL, needs the sandbox off or builds only from main, or if one Linux bundle can't run on both [FE]
- [x] 1 h · The player's capabilities — the containers and the video and audio codecs every shipped build decodes (not VC-1 or TrueHD), and text subtitles only, since media_kit draws them itself — kept in the file played, else delivered as files of their own; image ones such as PGS are burned in by the server — rendered as Jellyfin's device profile [FE]
- [x] 1 h · A request helper for every media-server API call: never follows redirects, times out, turns network failures into `ConnectionException`, refuses an absolute or other-origin path [FE]
- [x] 3 h · The account's media servers in one secure-storage item, `media_servers` — owner (book server origin, user id), a confirmed mark, one record per server — kept by a `MediaServersController` with Downloads' owner rule; writes one at a time, dropped for an old owner; `signOutAll` deletes the item first, then ends each session in parallel, best effort [FE]
- [x] 4 h · Jellyfin sign-in (10.10 or newer), with the `MediaServer` interface and its typed errors: `System/Info/Public` checks kind and version; `AuthenticateByName` with the `MediaBrowser` header and a random `DeviceId` per record; `Sessions/Logout` [FE]
- [x] 3 h · Jellyfin browsing and images: `/UserViews` movies and shows, `/Items` 200 at a time, a show's seasons and episodes, details with the resume place, `/MediaSegments` intro and outro, `/Items/{id}/Images/Primary` [FE]
- [x] 3 h · Jellyfin playback and reports: `PlaybackInfo` with the device profile — from the start, no subtitle burned in, another track only with the version it belongs to — gives direct play or a `TranscodingUrl`, its key taken out; `DELETE /Videos/ActiveEncodings`; the three `/Sessions/Playing` reports [FE]
- [x] 3 h · Plex sign-in and servers: a PIN typed at `plex.tv/link`, polled each second; the account's servers from `/api/v2/resources`, ticked to add; each record keeps its server's own `accessToken`; https connections local, then remote, relay last, each matched by `/identity`'s `machineIdentifier` before a token goes there; the account's sign-in ends at plex.tv with its last record [FE]
- [x] 3 h · Plex browsing and images: `/library/sections` movies and shows, `/all` paged by `X-Plex-Container-Start`/`Size`, `/children`, `/library/metadata/{id}?includeMarkers=1` with markers, `viewOffset` and streams, `/photo/:/transcode` [FE]
- [x] 3 h · Plex playback and reports: the app judges from the capabilities what plays as it is — Plex plays any file as it is when asked — and otherwise asks the universal decision, with `X-Plex-Client-Profile-Extra`, for H.264 in MPEG-TS, capped by `add-limitation`; another audio track or a subtitle to burn in is set on the file first (`PUT /library/parts`); the part's file or `start.m3u8`; `…/universal/stop`; `/:/timeline`, a termination ending playback [FE]
- [x] 2 h · Emby sign-in, as a dialect of the Jellyfin adapter: its headers and `/emby/` paths [FE]
- [x] 2 h · Emby browsing, images and chapter markers (`IntroStart`, `IntroEnd`, `CreditsStart`, credits running to the end), on its `/Users/{id}/…` routes [FE]
- [x] 1 h · Emby playback and reports [FE]
- [x] 4 h · Settings' media servers section, not on the web page: each server's name, kind, address and state; Add — Plex's code, then its tick list; Jellyfin's and Emby's form, https only, no path, not the book server's address; per server Sign in again, Sign out, and Remove after a question [FE]
- [x] 1.5 h · Signing out of the book server signs out of and deletes the media servers, their count in its question beside the downloads' [FE]
- [x] 1 h · Change server on the login screen deletes the media servers kept for that server, named in its question [FE]
- [x] 0.5 h · Changing the public address signs out of and deletes the media servers, as it deletes the downloads, their count in its question [FE]
- [x] 3 h · Home: one section per media server under the book server's libraries — also when those are empty, failed or offline — with a fold button, its libraries' cards and its own status line with Reload [FE]
- [x] 3 h · The library sidebar: shortcuts, then one folding group per server, the book server's headed by its host; folds kept on the device; a media library opens in place [FE]
- [x] 2 h · A media library's poster grid with progress, and `MediaImage` loading a media server's pictures with its header [FE]
- [x] 2 h · A show's seasons and its episode rows: 16:9 picture, number, title, length, progress [FE]
- [x] 1.5 h · An item's details: poster, title, year, length, summary, and Play or "Resume from 1:23:45" [FE]
- [x] 6 h · The player screen behind a `VideoEngine` seam: opens at the server's place, the start for a finished item; the app's own controls — play, pause, seek, audio and subtitle tracks, fullscreen keeping them; `media_kit` as published, with CocoaPods back in the iOS and macOS builds; the `media_kit` packages kept out of the web page [FE]
- [x] 1.5 h · "Skip intro" and "Skip credits" while one is on screen, where the server has the times [FE]
- [x] 2.5 h · Reports: started at the first frame; progress every 10 s, on pause and in the background; stopped at the end, on close and when the session ends, which also ends the transcode; a failed report dropped [FE]
- [x] 3 h · A loopback proxy the player plays through: on 127.0.0.1 behind a random secret path, forwarding to the one media server's origin through `LocalRoutes.client` — the system's certificate checks, no redirect followed — and adding the token itself, so libmpv never holds one [FE]
- [x] 1.5 h · The player's libmpv options: the demuxer's protocol whitelist cut to `tcp,http,crypto,data`, as libmpv reaches only the proxy; `ytdl=no` and `cache-on-disk=no` (media_kit turns it on, and it fails without a cache folder) set once libmpv runs; error logs only. `config` and `load-scripts` stay libmpv's defaults: media_kit 1.2 sets options only after libmpv starts, where they no longer change, and libmpv starts without a config, so no script loads from one [FE]
- [x] 1 h · Platform settings: iOS's local-network text naming media servers and its audio session set to playback (media_kit leaves it at SoloAmbient, which the silent switch mutes), Android's audio focus [FE]
- [x] 1 h · Linux: the build's Docker image moves from Ubuntu 22.04 to Debian 12, with `libmpv-dev` and `make`; the run doc names `libmpv2`, for Debian 12, Ubuntu 24.04 and newer [FE]
- [x] 1 h · The licences of what media_kit's builds ship — mpv (LGPL 2.1 or later), FFmpeg (LGPL 3 or later, built with `--enable-version3` for mbedTLS) and each library bundled beside them — in the app's licence list, with where their sources are; Linux ships none, it uses the distribution's libmpv [FE]
- [x] 2 h · A quality choice in the player — "Original", the default, or a lower bitrate: the old session stopped and its transcode ended, reopened at the same place; kept until the app closes [FE]
- [x] 1 h · Texts for Settings' media servers, the sign-out questions and the errors, English and German [BE]
- [x] 0.5 h · Texts for Home's sections and the sidebar's groups, English and German [BE]
- [x] 0.5 h · Texts for the browse screens, English and German [BE]
- [x] 0.5 h · Texts for the player and its skip buttons, English and German [BE]
- [x] 0.5 h · Texts for the quality choice, English and German [BE]
- [x] 2 h · Test content on `jf108` and `emby108`: a movie and a show named after public-domain titles, their metadata fetched; an MKV made with ffmpeg with named chapters, two audio tracks and three subtitles, one forced; the containers and the ffmpeg line in the app's `commands.md`, removing a container marked destructive [FE]
- [x] 1 h · A `plex108` test server on 127.0.0.1 with the same content, unclaimed: it fetches cast, reviews, chapters and ratings without a claim [FE]
- [x] 2 h · Fixtures recorded from the three: a movie's, a show's and an episode's details, Next up and On deck, Resume, a show's episodes, played and unplayed, sorted and filtered lists, a library's genres — scrubbed, review texts and people's names as placeholders [FE]
- [x] 2 h · Models: an item's details gain tagline, genres, studios, content rating, critic and audience ratings, years and status, people, reviews, chapters and its file (container, codecs, resolution, HDR, bitrate, audio); a track gains codec, channels, forced, default, hearing-impaired and external; `details()` takes a show [FE]
- [x] 5 h · Jellyfin and Emby read them from the single-item answer: people's pictures `/Items/{personId}/Images/Primary`, chapter pictures `/Items/{id}/Images/Chapter/{index}`, Emby's `Chapter` markers as chapters beside its intro and credits, the tracks' details [FE]
- [x] 5 h · Plex reads them with `includeChapters=1&includeReviews=1`: roles, directors, writers, genres, studio, content rating, ratings with their sources, tagline, reviews, chapters (without a picture where Plex made none), streams; a role's picture on another host fetched by the server's `/photo/:/transcode?url=` [FE]
- [x] 1.5 h · A show's Next up: Jellyfin's and Emby's `/Shows/NextUp`, Plex's `includeOnDeck=1` [FE]
- [x] 1 h · A show's episodes in order: Jellyfin's and Emby's `/Shows/{id}/Episodes`, Plex's `/allLeaves` [FE]
- [x] 1.5 h · Marking watched or unwatched: Jellyfin's `/UserPlayedItems/{id}`, Emby's `/Users/{id}/PlayedItems/{id}`, Plex's `/:/scrobble` and `/:/unscrobble` [FE]
- [x] 1.5 h · `SidebarScaffold` out of `ListScreen`, which is built on it unchanged [FE]
- [x] 1.5 h · `DetailHeader` and `ExpandableText` out of the series' header, which is built on them unchanged [FE]
- [x] 6 h · A show's page in the books' format: poster, title, years, content rating, ratings, genres, studios, overview with More, and Play or Resume from Next up; an Episodes tab with a season dropdown, opening at Next up's season, else the first regular one; the season screen gone [FE]
- [x] 5 h · A movie's or an episode's page in the same frame: poster or still, its line, ratings, genres, directors and writers, tagline, overview, the file line and Play or Resume; the sidebar when it was opened from a library [FE]
- [x] 2 h · A Cast tab on both pages: portraits with name and role or job [FE]
- [x] 2 h · A Reviews tab where the server has reviews: critic, publication, fresh or rotten, the text and its https link opened outside the app; the tabs follow their count once the page loads [FE]
- [x] 2.5 h · Mark watched or unwatched from a long press on a movie or a show card and on an episode row [FE]
- [x] 3 h · A media library sorted and filtered by its server — by name, year, date added or rating in either direction, watched or not (Plex: `unwatched=1` or `unwatched=0`), a genre — and the library's genres [FE]
- [x] 3.5 h · The library's sort and filter sheet, its order kept on the device, and the A–Z bar from the items' sort titles while ordered by name [FE]
- [x] 3 h · The player's engine sets the volume, the speed and the audio and subtitle offsets, and tells the decoded size, codec and hardware decoding [FE]
- [x] 3 h · Volume in the player: a mute button and a slider, ↑/↓ and M, the level kept on the device [FE]
- [x] 5 h · An Audio & subtitles panel in place of the two menus: each track with its details, Off, and audio and subtitle offsets from −10 to +10 s, held while the player is open [FE]
- [x] 3 h · Chapters from the server: ticks on the seek bar and a list with picture, name and time that seeks [FE]
- [x] 4 h · Seek-bar previews made on the device: a second, hidden video-only player on the same file (no read-ahead, software decoding, keyframe seeks) shows its picture and the time in a bubble while hovering on a desktop or dragging on touch, once the pointer rests, the latest position winning; a converted stream shows only the time; closed with the player and when the item changes [FE]
- [x] 3.5 h · A ⋮ menu in the player: Quality, Speed from 0.5× to 2×, and Info — direct play or converted and why, the source's and the decoded video's details [FE]
- [x] 5 h · Next episode: beside Skip credits while the credits run, and a 10 s countdown at the end with Play now and Cancel; the player switches items in place with full screen kept, and the page under it shows the last item played [FE]
- [x] 0.5 h · Texts for the show and item pages, Cast and Reviews, English and German [BE]
- [x] 0.5 h · Texts for marking watched and the library's sort and filter sheet, English and German [BE]
- [x] 1 h · Texts for the player's volume, panel, chapters, ⋮ menu and Next episode, English and German [BE]
- [x] 3 h · Plex: a library's collections (`/library/sections/{id}/collections`) and a collection's movies or shows in its own order (`/library/collections/{id}/children`), both paged; Jellyfin and Emby answer none; fixtures recorded from plex108 [FE]
- [x] 4.5 h · A Plex library's Collections button, shown while the library has some: the collections as posters with their count; one opens its movies or shows, which open, play and are marked watched as in the library [FE]
- [x] 0.5 h · Texts for a library's collections, English and German [BE]
- [x] 0.5 h · The sidebar's rows under a server's heading — its libraries, or why it has none — one step further in than the heading, which stays where it is [FE]
- [x] 0.25 h · The mouse pointer over the player hides with its controls and comes back with them [FE]
- [x] 0.5 h · The seek bar's preview shows only the film's picture, drawn from its own texture: as a media_kit `Video` inside the controls it drew the player's controls into itself [FE]
- [x] 2 h · Check by hand on Plex and Jellyfin: sign in, browse, play an MKV with subtitles, switch tracks, fullscreen, skip an intro, stop and resume on another device at the same place; a lower quality picked mid-play continues at the same place, shows as a transcode on the server's dashboard, and the next item plays at it too; the sidebar's groups fold and stay folded after a restart; Sign out deletes the media servers
- [x] 0.5 h · Check by hand on Emby: the same
- [x] 1 h · Check by hand on the Android phone, the iPhone (sound with the silent switch on), the Windows PC and a Linux desktop: an item plays and the screen stays on
- [x] 1 h · Check by hand on your servers: the show and item pages, Cast and Reviews, the season dropdown, a library's sort, filters and A–Z bar, marking watched
- [x] 1 h · Check by hand on your servers: volume, the Audio & subtitles panel and its offsets, chapters, Info, Speed, Next episode
- [x] 1 h · Check by hand on your servers, at home and away: seek-bar previews on a desktop and a phone, how long a picture takes, and only the time in a converted stream
- [ ] 0.5 h · Check by hand: a Plex video plays in the app away from home — on mobile data or another network — or, if Plex refuses a third-party app there, what the player says
- [x] 0.5 h · Check by hand on your Plex: a library's Collections, a collection's items in its own order, playing from one
