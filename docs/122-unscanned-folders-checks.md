# 122 · Folders the book server doesn't scan — checks

- [ ] In Manage → Folders → Add folder, turning "Scan this folder for books" off hides the library fields; add your Plex movies folder that way: its line says "Not scanned · uploads only" and has no Scan now
- [ ] In Scans, Scan all finishes without touching that folder: no new series, no problems listed under its path
- [ ] Restart the server: the log has `watching "…" for changes` for your books folders but not for the Plex folder, and a file copied into the Plex folder in Finder starts no scan in Scans
- [ ] Upload a video and its subtitle into a new folder in it, such as `Berserk (1997)/`: the preview calls both media files stored as they are, and they arrive under the names sent
- [ ] Plex shows the movie after its own scan of the library, with the subtitle
- [ ] In that folder, a `.cbz` or `.txt` is refused with the text that lists the media files it takes
- [ ] A folder already added for books can't be added again inside or around the Plex folder, and the Plex folder can't be added inside a books folder
- [ ] With the drive that holds the Plex folder unplugged (or its share disconnected), an upload into it says the folder can't be reached and writes nothing to the Mac's own disk
- [ ] An upload into a books folder still previews its series and its book appears about 15 seconds later
