# Intro and credits detection

State: blocked

**Blocked:** needs the server's own videos and ffmpeg from [132](132-video-library.md).

The server finds where intros and credits start and end in its own movies and episodes, so the player's
Skip intro, Skip credits and Next episode work as they do for media servers; admins correct the times.

## Build
- [ ] ? h · Migration: `video_segments` — file, as two versions differ in their times; intro, recap or credits; start and end in ms, the end after the start; found by chapter, sound, picture or hand [DB]
- [ ] ? h · Migration: `video_fingerprints` — a file's sound fingerprints, so a new episode is compared without reading the season again; deleted when the file changes [DB]
- [ ] ? h · Chapters named as intro, opening, recap, credits or ending, in English and German, give the times first [BE]
- [ ] ? h · Fingerprints of an episode's sound with `rusty-chromaprint`, ffmpeg decoding it: the first 25 %, at most 10 minutes, for the intro and the last 7.5 minutes for the credits [BE]
- [ ] ? h · Episodes of one season compared in pairs: the longest stretch of 15 to 120 s they share is the intro, one of 15 to 450 s near the end the credits; one that only a single pair shares is dropped once the season has more. Written from the method, not from Intro Skipper's code: that is GPL 3, the server MIT [BE]
- [ ] ? h · Credits of movies, and of episodes that share none, by black frames (ffmpeg's `blackframe`) in the last 15 minutes of a movie or 7.5 of an episode, decoding keyframes alone so a Synology manages 4K [BE]
- [ ] ? h · Starts and ends moved to a silence close by (ffmpeg's `silencedetect`) [BE]
- [ ] ? h · Detection as a background job after a scan, one file at a time, waiting while a video is converted; an admin starts it for a library, a show or one item, and sees how far it is [BE]
- [ ] ? h · `PUT` and `DELETE` of a file's times, admins only; a time set or removed by hand stays through every later detection until the admin resets it [BE]
- [ ] ? h · An item's details answer its times, and the app's adapter hands them on as `MediaSegment`s [BE] [FE]
- [ ] ? h · Editor on a movie's and an episode's page, admins only: each part's start and end typed in or taken from the player's place, played from 3 s before to check, removed, or reset to what was detected [FE]
- [ ] ? h · Texts for the editor and the detection, English and German [BE]
- [ ] ? h · Check by hand: a season with a cold open, one whose intro changes midway, and a movie; correct one, detect again, and the correction is still there

## Open decisions
- [ ] Ask an online database of times (TheIntroDB, IntroDB) before detecting? — blocks: nothing yet; a yes adds a task. Suggested: no — it tells an outside service what you have, and its times are off for another cut of the film.
