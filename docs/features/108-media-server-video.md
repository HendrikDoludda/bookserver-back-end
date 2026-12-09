# Video from Plex, Jellyfin and Emby

State: not started

The app plays video from the media servers people already run — Plex, Jellyfin and Emby: it signs
in to them, lists their libraries and plays with `media_kit`, whose libmpv decodes nearly any file
on the device. Each media server does its own scanning, metadata, intro and credits detection and
transcoding; the book server isn't involved.

## Build
- [ ] 3 h · A `MediaServer` interface in the app — sign in, libraries, a library's items, a show's seasons and episodes, an item's details with its intro and credits times, what to play given the player's capabilities, reporting progress — the only thing the screens and the player talk to [FE]
- [ ] 2 h · Each user adds media servers on their own device — several, of any kind; each one's sign-in kept in secure storage, one record per server, as the book server's session is; signing out deletes it [FE]
- [ ] 1 h · The player's capabilities — the containers, video and audio codecs and subtitle formats libmpv plays — sent with every request for what to play [FE]
- [ ] 8 h · Plex adapter, built first together with Jellyfin's: sign-in by a PIN approved at `plex.tv/link`, its servers and their addresses from plex.tv, libraries, items, seasons and episodes, intro and credits markers; the transcoder's decision endpoint, given the capabilities, says whether the file plays as it is — the default — or Plex transcodes it; progress to `/:/timeline` [FE]
- [ ] 8 h · Jellyfin adapter, built first together with Plex's: address, username and password; libraries, items, seasons and episodes, intro and outro media segments (10.10 on); `PlaybackInfo` with a device profile from the capabilities says whether the file plays as it is or Jellyfin transcodes it; progress to `/Sessions/Playing/Progress` [FE]
- [ ] 3 h · Emby, built last once Plex and Jellyfin work: through the Jellyfin adapter where their APIs agree, with its own sign-in header and intro markers [FE]
- [ ] 2 h · Add, sign out of and remove a media server in Settings [FE]
- [ ] 2 h · The library sidebar groups libraries under their server's name — the book server's and each media server's — and each group folds; folded or not kept on the device [FE]
- [ ] 5 h · Browse: a media server's library as a poster grid of its movies and shows, a show's seasons and episodes, an item's details; not on the web page [FE]
- [ ] 6 h · Player: play, pause, seek, audio and subtitle tracks, full screen; starts at the media server's watch position; "Skip intro" and "Skip credits" while one is on screen, where the server has the times [FE]
- [ ] 2 h · A quality choice in the player — "Original", the default, or a lower bitrate that asks the media server for a transcode (Plex's decision endpoint, Jellyfin's `PlaybackInfo`), restarting at the same place; kept until the app closes [FE]
- [ ] 0.5 h · `media_kit`'s libmpv and ffmpeg licences join [85](85-downloadable-builds.md)'s licence notices [FE]
- [ ] 0.5 h · Texts for the media server screens, the sidebar groups and the player, English and German [BE]
- [ ] 2 h · Check by hand, on Plex and Jellyfin, then on Emby at the end: sign in, browse, play an MKV with subtitles, skip an intro, stop and resume on another device at the same place; a file the device can't play arrives transcoded; a lower quality picked mid-play continues at the same place, and the next item plays at it too; the sidebar's groups fold and stay folded after a restart

## Missing information
- [ ] The addresses of a Jellyfin and an Emby server to build and check against — answered by: you, setting them up in Docker when the work starts
