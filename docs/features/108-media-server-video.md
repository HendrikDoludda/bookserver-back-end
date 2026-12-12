# Video from Plex, Jellyfin and Emby

State: in progress

The app plays video from the media servers people already run — Plex, Jellyfin and Emby: it signs
in to them, lists their movie and show libraries and plays with `media_kit`, whose libmpv decodes
nearly any file on the device. Each media server does its own scanning, metadata, intro and credits
detection and transcoding; the book server isn't involved.

## Build
- [x] 7 h · Spike in a scratch app outside both repos, on the published `media_kit` (else its main at a pinned commit): on macOS (sandboxed), the Android emulator, the iOS simulator and Linux (built on Ubuntu 22.04, run on Debian 12) an https video plays with `tls-verify=yes`; a self-made certificate is refused, also behind an HLS playlist; `tls-ca-file` shows whether a CA file is needed; whether `Media.httpHeaders` reach HLS segments and follow a redirect to another host; the screen stays on; each platform's libmpv/FFmpeg licence (Windows' too) and size gain recorded. Stops for a decision if a platform can't check certificates, needs a shipped CA bundle, is GPL, needs the sandbox off or builds only from main, or if one Linux bundle can't run on both [FE]
- [x] 1 h · The player's capabilities — the containers and the video and audio codecs every shipped build decodes (not VC-1 or TrueHD), and text subtitles only, since media_kit draws them itself (image ones such as PGS are burned in by the server) — rendered as Jellyfin's device profile [FE]
- [x] 1 h · A request helper for every media-server API call: never follows redirects, times out, turns network failures into `ConnectionException`, refuses an absolute or other-origin path [FE]
- [x] 3 h · The account's media servers in one secure-storage item, `media_servers` — owner (book server origin, user id), a confirmed mark, one record per server — kept by a `MediaServersController` with Downloads' owner rule; writes one at a time, dropped for an old owner; `signOutAll` deletes the item first, then ends each session in parallel, best effort [FE]
- [ ] 4 h · Jellyfin sign-in (10.10 or newer), with the `MediaServer` interface and its typed errors: `System/Info/Public` checks kind and version; `AuthenticateByName` with the `MediaBrowser` header and a random `DeviceId` per record; `Sessions/Logout` [FE]
- [ ] 3 h · Jellyfin browsing and images: `/UserViews` movies and shows, `/Items` 200 at a time, a show's seasons and episodes, details with the resume place, `/MediaSegments` intro and outro, `/Items/{id}/Images/Primary` [FE]
- [ ] 3 h · Jellyfin playback and reports: `PlaybackInfo` with the device profile gives direct play or a `TranscodingUrl`, its key taken out; `DELETE /Videos/ActiveEncodings`; the three `/Sessions/Playing` reports [FE]
- [ ] 3 h · Plex sign-in and servers: a PIN typed at `plex.tv/link`, polled each second; the account's servers from `/api/v2/resources`, ticked to add; each record keeps its server's own `accessToken`; https connections local, then remote, relay last, each matched by `/identity`'s `machineIdentifier` before a token goes there; a shared token ends with its last record [FE]
- [ ] 3 h · Plex browsing and images: `/library/sections` movies and shows, `/all` paged by `X-Plex-Container-Start`/`Size`, `/children`, `/library/metadata/{id}?includeMarkers=1` with markers, `viewOffset` and streams, `/photo/:/transcode` [FE]
- [ ] 3 h · Plex playback and reports: the capabilities rendered as `X-Plex-Client-Profile-Extra`; the universal decision with it gives the part's file or `start.m3u8`; `…/universal/stop`; `/:/timeline` [FE]
- [ ] 2 h · Emby sign-in, as a dialect of the Jellyfin adapter: its headers and `/emby/` paths [FE]
- [ ] 2 h · Emby browsing, images and chapter markers (`IntroStart`, `IntroEnd`, `CreditsStart`, credits running to the end), on its `/Users/{id}/…` routes [FE]
- [ ] 1 h · Emby playback and reports [FE]
- [ ] 4 h · Settings' media servers section, not on the web page: each server's name, kind, address and state; Add — Plex's code, then its tick list; Jellyfin's and Emby's form, https only, no path, not the book server's address; per server Sign in again, Sign out, and Remove after a question [FE]
- [ ] 1.5 h · Signing out of the book server signs out of and deletes the media servers, their count in its question beside the downloads' [FE]
- [ ] 1 h · Change server on the login screen deletes the media servers kept for that server, named in its question [FE]
- [ ] 0.5 h · Changing the public address signs out of and deletes the media servers, as it deletes the downloads, their count in its question [FE]
- [ ] 3 h · Home: one section per media server under the book server's libraries — also when those are empty, failed or offline — with a fold button, its libraries' cards and its own status line with Reload [FE]
- [ ] 3 h · The library sidebar: shortcuts, then one folding group per server, the book server's headed by its host; folds kept on the device; a media library opens in place [FE]
- [ ] 2 h · A media library's poster grid with progress, and `MediaImage` loading a media server's pictures with its header [FE]
- [ ] 2 h · A show's seasons and its episode rows: 16:9 picture, number, title, length, progress [FE]
- [ ] 1.5 h · An item's details: poster, title, year, length, summary, and Play or "Resume from 1:23:45" [FE]
- [ ] 6 h · The player screen behind a `VideoEngine` seam: opens at the server's place, the start for a finished item; the app's own controls — play, pause, seek, audio and subtitle tracks, fullscreen keeping them; `media_kit` as published, with CocoaPods back in the iOS and macOS builds; the `media_kit` packages kept out of the web page [FE]
- [ ] 1.5 h · "Skip intro" and "Skip credits" while one is on screen, where the server has the times [FE]
- [ ] 2.5 h · Reports: started at the first frame; progress every 10 s, on pause and in the background; stopped at the end, on close and when the session ends, which also ends the transcode; a failed report dropped [FE]
- [ ] 3 h · A loopback proxy the player plays through: on 127.0.0.1 behind a random secret path, forwarding to the one media server's origin through `LocalRoutes.client` — the system's certificate checks, no redirect followed — and adding the token itself, so libmpv never holds one [FE]
- [ ] 1.5 h · The player's libmpv options: `config=no`, `load-scripts=no`, `ytdl=no`, `cache-on-disk=no` (media_kit turns it on, and it fails without a cache folder), the demuxer's protocol whitelist cut to `tcp,http,crypto,data` as libmpv reaches only the proxy, error logs only [FE]
- [ ] 1 h · Platform settings: iOS's local-network text naming media servers and its audio session set to playback (media_kit leaves it at SoloAmbient, which the silent switch mutes), Android's audio focus [FE]
- [ ] 1 h · Linux: the build's Docker image moves from Ubuntu 22.04 to Debian 12, with `libmpv-dev` and `make`; the run doc names `libmpv2`, for Debian 12, Ubuntu 24.04 and newer [FE]
- [ ] 1 h · The licences of what media_kit's builds ship — mpv (LGPL 2.1 or later), FFmpeg (LGPL 3 or later, built with `--enable-version3` for mbedTLS) and each library bundled beside them — in the app's licence list, with where their sources are; Linux ships none, it uses the distribution's libmpv [FE]
- [ ] 2 h · A quality choice in the player — "Original", the default, or a lower bitrate: the old session stopped and its transcode ended, reopened at the same place; kept until the app closes [FE]
- [ ] 1 h · Texts for Settings' media servers, the sign-out questions and the errors, English and German [BE]
- [ ] 0.5 h · Texts for Home's sections and the sidebar's groups, English and German [BE]
- [ ] 0.5 h · Texts for the browse screens, English and German [BE]
- [ ] 0.5 h · Texts for the player and its skip buttons, English and German [BE]
- [ ] 0.5 h · Texts for the quality choice, English and German [BE]
- [ ] 2 h · Check by hand on Plex and Jellyfin: sign in, browse, play an MKV with subtitles, switch tracks, fullscreen, skip an intro, stop and resume on another device at the same place; a lower quality picked mid-play continues at the same place, shows as a transcode on the server's dashboard, and the next item plays at it too; the sidebar's groups fold and stay folded after a restart; Sign out deletes the media servers
- [ ] 0.5 h · Check by hand on Emby: the same
- [ ] 1 h · Check by hand on the Android phone, the iPhone (sound with the silent switch on), the Windows PC and a Linux desktop: an item plays and the screen stays on

## Missing information
- [ ] Test servers — Jellyfin 12, Plex and Emby — answered by: you, before their adapters
- [ ] Intro and credits times — Plex Pass, a Jellyfin segment plugin, Emby Premiere — answered by: you; without them, the check is that no Skip button shows
- [ ] Plex's remote-play rules for third-party apps — answered by: one play over a non-local connection
- [ ] Emby's limits on third-party playback without Premiere — answered by: the first play on your Emby
- [ ] The syntax of `X-Plex-Client-Profile-Extra`, which Plex documents nowhere — answered by: your Plex server's answers, in its playback task
