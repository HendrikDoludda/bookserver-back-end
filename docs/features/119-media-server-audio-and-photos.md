# Music, audiobooks and photos from media servers

State: blocked

**Blocked:** builds on [108](108-media-server-video.md)'s media-server adapters, and on the players and screens of [116](116-audiobooks.md), [117](117-music.md) and [118](118-photo-library.md).

The app plays the music and audiobooks and shows the photos that Plex, Jellyfin and Emby hold,
through 108's adapters, in the same screens and player as the book server's own. Each media server
sends the file as it is; the device decodes it.

## Build
- [ ] 2 h · The music, audiobook and photo screens read through one interface per kind, which the book server's client and each media server's adapter implement, per the screens decision [FE]
- [ ] 2 h · `MediaServer` gains music — artists, albums, an album's tracks, a track's address — audiobooks with their chapters and place, and photo albums with each photo's thumbnail and original address [FE]
- [ ] 5 h · Plex adapter: its music and photo libraries — audiobooks per the Plex audiobook decision — a track or an original played as its file, thumbnails resized by Plex at the grid's size [FE]
- [ ] 5 h · Jellyfin adapter: its music libraries, the audiobooks of its book libraries and its photo libraries — a track or an original played as its file, thumbnails resized by Jellyfin at the grid's size [FE]
- [ ] 2 h · Emby, built last: through the Jellyfin adapter where their APIs agree, as in 108 [FE]
- [ ] 1.5 h · An audiobook's place reported to its media server while it plays, as a video's is in 108 [FE]
- [ ] 1 h · The sidebar's media-server groups (108) list their music, audiobook and photo libraries, each opening the matching screens [FE]
- [ ] 0.5 h · Texts for media-server music, audiobooks and photos, English and German [BE]
- [ ] 2 h · Check by hand, on Plex and Jellyfin, then on Emby at the end: an album played, an audiobook stopped and resumed on another device at the same place, a photo album browsed and zoomed

## Open decisions
- [ ] The book server's and the media servers' music and photos in one set of screens, or in screens of their own? — blocks: the interface task. Suggested: one set, each kind read through one interface — and 117 and 118 then build their screens on it from the start.
- [ ] Plex has no audiobook library type — people keep audiobooks in a music library: shown as music, or as audiobooks in a library the user marks so? — blocks: the Plex adapter. Suggested: as audiobooks in a library the user marks, so they get the chapters, the place and the speed of [116](116-audiobooks.md)'s player.

## Missing information
- [ ] Plex's and Jellyfin's endpoints for music, audiobooks and photos, and which of them keeps an audiobook's place — answered by: their API docs, once 108's adapters exist
- [ ] Music, audiobooks and photos on the Plex and Jellyfin test servers — answered by: you, adding them when 108's Docker servers are set up
