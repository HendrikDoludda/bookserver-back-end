# Music, audiobooks and photos from media servers

State: blocked

**Blocked:** the adapters need Plex, Jellyfin and Emby test servers to build against, with music and
photos on each and an audiobook on Jellyfin and Emby.

The app plays the music and shows the photos that Plex, Jellyfin and Emby hold, and plays Jellyfin's
and Emby's audiobooks, through the app's media-server adapters, in the same screens and player as the
book server's own. Each media server sends the file as it is; the device decodes it.

## Build
- [x] 0.5 h · The music screens read artists, albums, tracks and covers through one `MusicSource`, which the book server implements; downloads, playlists and MusicBrainz stay the book server's own [FE]
- [x] 0.5 h · Each entry of the player's queue plays through its own source, so one queue can mix servers [FE]
- [x] 0.5 h · The player opens an audiobook through one interface: its tracks, chapters, cover, next volume, and where its place is read and saved [FE]
- [x] 0.5 h · The photo screens read albums, photos, thumbnails and originals through one `PhotoSource`; the month timeline is an optional part of it [FE]
- [ ] 2 h · `MediaServer` gains music — artists, albums, an album's tracks, a track's address — audiobooks with their chapters and place, and photo albums with each photo's thumbnail and original address [FE]
- [ ] 5 h · Plex adapter: its music and photo libraries, a library of audiobooks shown as music — a track or an original played as its file, thumbnails resized by Plex at the grid's size [FE]
- [ ] 5 h · Jellyfin adapter: its music libraries, the audiobooks of its book libraries and its photo libraries — a track or an original played as its file, thumbnails resized by Jellyfin at the grid's size [FE]
- [ ] 2 h · Emby, built last: through the Jellyfin adapter where their APIs agree, as for video [FE]
- [ ] 1.5 h · An audiobook's place reported to Jellyfin or Emby while it plays, as a video's is [FE]
- [ ] 1 h · The sidebar's and Home's media-server groups list their music, audiobook and photo libraries, each opening the matching screens [FE]
- [ ] 0.5 h · Texts for media-server music, audiobooks and photos, English and German [BE]
- [ ] 2 h · Check by hand, on Plex and Jellyfin, then on Emby at the end: an album played, a photo album browsed and zoomed, and on Jellyfin and Emby an audiobook stopped and resumed on another device at the same place

## Missing information
- [ ] Plex's, Jellyfin's and Emby's endpoints for music and photos, and Jellyfin's and Emby's for audiobooks, with how they list a book of several files — answered by: the test servers' answers
- [ ] Music and photos on the `plex108`, `jf108` and `emby108` test servers, and an audiobook on the last two — answered by: you, once they run
