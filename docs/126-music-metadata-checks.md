# 126 Music metadata — hand checks

- [ ] An album tagged by Picard (its files carry a MusicBrainz release id): Manage › Online sources › Fetch album details matches it by that id; the album screen shows its type and genres, with "Details from MusicBrainz" and the licence line under them
- [ ] An untagged album that has exactly one release of its title, artist and number of tracks is matched by the same pass; a popular album with many pressings stays unmatched
- [ ] Online sources shows the pass's progress while it runs, and how it ended once done
- [ ] An album's menu › Find details on MusicBrainz: the search starts with its title and artist, the found releases show their covers, and other words search again
- [ ] Choosing a release for an album without a cover of its own gives it the release's cover. If it gets none and the server's log says a redirect was refused, the Cover Art Archive redirects over plain http: report it
- [ ] An album with its own cover keeps it after a match
- [ ] Forget MusicBrainz details: the album shows only what its files state again
- [ ] Without a contact — none at the server's start, none set in the app — Fetch album details and Find details say a contact is needed
- [ ] With books switched off, Online sources shows the contact and MusicBrainz, and the contact can be set
- [ ] An album of a library marked sensitive: Find details says the library is sensitive, and the pass skips it
- [ ] A member sees the genres, but no MusicBrainz choices in the album's menu
