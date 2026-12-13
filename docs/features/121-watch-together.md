# Watch together

State: not started

People on the same book server watch a movie or an episode together, each from their own sign-in to
the same media server: a room on the book server keeps everyone at the same place. Anyone plays,
pauses or seeks; after a play or a seek the room waits for everyone. Others join with the room's
code.

## Build
- [ ] 4 h · Rooms in memory: a code, the media server's id and the item, the members; one room per user, ten members a room, a room ends 60 s after its last stream closes and at the server's stop [BE]
- [ ] 2 h · A room's state: play, pause, seek, item and ready, waiting after a play, a seek or a new item until every connected member is ready or 10 s pass [BE]
- [ ] 1 h · Wrong codes paced per user: 429 `too_many_room_codes` with `Retry-After` [BE]
- [ ] 3 h · Routes: start a room, join with its code, its state with the server's time, commands, leave; a non-member gets 404; API 11 [BE]
- [ ] 3 h · A room's event stream: its state, its members and its end, a keep-alive every 10 s, ending with its session [BE]
- [ ] 3 h · The app's room calls and event stream, reconnecting with a fresh sign-in; the app built for API 11 [FE]
- [ ] 2 h · The room's clock in the app: the offset from the shortest of three pings, again every minute [FE]
- [ ] 8 h · The player in a room: its actions sent as commands; the room's state played — waiting, playing at the room's place, a jump when more than 1.5 s off — a new item switching in place; speed hidden [FE]
- [ ] 2 h · Starting a room from an item's page, with its code to copy [FE]
- [ ] 2 h · Joining from Home with a code: the room's media server matched to one signed in, else why not [FE]
- [ ] 2 h · The room chip in the player: the code, the members ready or loading, Leave; playing on alone once the room ends [FE]
- [ ] 1 h · Texts for watching together and its errors, English and German [BE]
- [ ] 4 h · Check by hand with two accounts on two devices: start, join with the code, pause, seek and skip from either side, Next episode moves both, a slow device catches up, Leave, the server's stop ends the room
