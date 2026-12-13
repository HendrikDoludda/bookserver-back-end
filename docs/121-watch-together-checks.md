# 121 · Watch together — checks

Two accounts on two devices (say the Mac and a phone), each signed in to the same Jellyfin server with its own sign-in.

- [x] On device A, a movie's page → Watch together: the player opens paused where Resume would play, with the room's code; Copy code puts it on the clipboard as `ABCD-2345`
- [x] On device B, Home → Join watch together, typing the code in small letters and without the dash: the same movie opens at the same place, paused; on both, the room's chip shows the code and its panel both names
- [x] Play on B: both hold, the panel saying who is loading and who is ready, then start within about a second of each other
- [x] Pause on A: B pauses at the same place. A jump on B — the seek bar, the arrow keys, a chapter, Skip intro — moves A there, and both play on together
- [x] Set one device's quality to the lowest, or slow its network: the other waits at most 10 s after a play or a jump, then plays; the slow one catches up by jumping to the room's place
- [x] In an episode, Next episode on one device — the button beside Skip credits, or the count down at its end — moves both to the next episode
- [x] In a room the ⋮ menu has Quality and Info but no Speed; each device's quality, audio and subtitles stay its own
- [x] Leave in B's room panel: B plays on alone, and A's panel no longer lists B
- [x] Close the player on A too, the last one in the room: joining its code again says no open room has it
- [x] After ten wrong codes in a row, the next try says "Too many wrong room codes"
- [x] An account without that Jellyfin server added gets "This room plays from … Add that server first", and isn't left in the room
- [x] Stop the book server while both are in a room: both players say the room has ended within a second or two, and play on alone
- [ ] Over the server's public address (Tailscale), the other device follows a pause within about a second
- [ ] Disable account B in Manage → Users while it is in a room: within 15 minutes its player says the room has ended
