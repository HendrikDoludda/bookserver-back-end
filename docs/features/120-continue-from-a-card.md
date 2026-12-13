# Continue from a card

State: in progress

A play button on book series, movie and show cards opens the book or plays the video where the
user left off, without going through the series' or the item's page; a series not started or
finished opens at its first volume. Home gets a Continue watching row per media server.

## Build
- [x] 4 h · `GET /series/{id}/current_book`: the book the caller read last while unfinished, else the first unfinished book after it in list order — from the start when they read none there, a book only marked read counting as unread — else the first book; `null` for a series without books, 404 for an unknown one; API 9 [BE]
- [x] 3 h · A card's action: a round play button at the cover's bottom right, shown on hover or focus with a mouse and always on touch, with its own semantics; the app built for API 9 [FE]
- [x] 2.5 h · Book series cards in a library, Plan to read and search results open their current book, a finished one at its start [FE]
- [x] 1.5 h · Movie cards play at the server's place, from the start when it has none or the movie is watched [FE]
- [x] 1.5 h · Show cards play Next up at its place, else the first regular episode from the start; episode rows get a play button [FE]
- [x] 2.5 h · Each media server's Continue watching: Jellyfin's and Emby's Resume then Next up, an item in both listed once (Emby's Resume already holds next-up episodes, its Next up without a show is empty), Plex's On deck [FE]
- [x] 2.5 h · Home's Continue watching row at the top of each media server's section, folding with it [FE]
- [x] 0.5 h · Texts for the play buttons and the Continue watching row, English and German [BE]
- [ ] 1 h · Check by hand: a book series' button opens the volume you're on at your place, the first volume of one you haven't started or finished; a movie's and a show's button play where your server has you; Home's row on each of your media servers
