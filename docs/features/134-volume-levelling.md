# Even volume across videos

State: blocked

**Blocked:** needs the server's own videos and ffmpeg from [132](132-video-library.md).

The server measures how loud each video is, and the player evens it out, so a quiet film and a loud
episode play at the same volume. Optional — not scheduled.

## Build
- [ ] ? h · Migration: loudness (LUFS) and true peak of each audio track in `video_tracks` [DB]
- [ ] ? h · Both measured with ffmpeg's `ebur128` in the background job of [133](133-intro-and-credits.md) [BE]
- [ ] ? h · The player raises or lowers a track to the level aimed at, never so far that its peak clips, with a switch in Audio & subtitles kept on the device [FE]
- [ ] ? h · The same level in converted streams [BE]
- [ ] ? h · Texts for the switch, English and German [BE]
- [ ] ? h · Check by hand: a quiet film and a loud episode, one after the other, with the switch on and off

## Open decisions
- [ ] The level aimed at — blocks: the player's part. Suggested: −23 LUFS, broadcast's (EBU R 128) — films have the headroom for it; −16 as online video would clip them.
- [ ] Music too? — blocks: nothing yet; a yes adds a task. Suggested: later, as its own feature, from the files' ReplayGain tags.
