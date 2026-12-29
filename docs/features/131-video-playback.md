# Video playback of nearly any file

State: not started

The player shows nearly any video file on the device itself, with HDR10, HLG and Dolby Vision where
the display takes them, and the right colours in SDR where it doesn't. `media_kit` stays the main
engine; a second one, behind the same `VideoEngine`, plays Dolby Vision where libmpv can't put it out.
Nothing is re-encoded on the device, and only a server's videos play, not files lying on it.

Today media_kit's builds (mpv 0.36, FFmpeg 6.0) lack VC-1, TrueHD, PGS and libplacebo, and draw into an
8-bit Flutter texture, so HDR always ends as SDR.

```mermaid
flowchart TD
    F[File] --> D{Dolby Vision, and the display takes it?}
    D -- yes --> N[Second engine: AVPlayer or Media3]
    D -- no --> H{HDR display?}
    H -- yes --> G[libmpv on an HDR surface]
    H -- no --> S[libmpv, tone-mapped to SDR]
    N -- fails --> H
    G -- can't keep up --> C[Stream converted by the server, if it converts]
    S -- can't keep up --> C
```

## Build
- [ ] ? h · Sample files in MKV, MP4 and MOV, the containers your library has, with their sources in the app's `commands.md`: Dolby Vision profiles 5, 7, 8.1 and 8.4, HDR10, HDR10+, HLG, VC-1, TrueHD, DTS-HD, PGS, 10-bit H.264, interlaced MPEG-2 [FE]
- [ ] ? h · Spike in a scratch app outside both repos, each sample through media_kit as shipped, [`media_kit_hdr`](https://github.com/getmydia/media_kit_hdr) (macOS, iOS, Windows), [AetherEngine](https://github.com/superuser404notfound/AetherEngine) (macOS, iOS) and Media3 on a `SurfaceView` (Android): colours, what reaches the display, seeking, subtitles, Flutter's controls on top, playing from the `LoopbackProxy`, dropped frames, licence and size gained. Stops for the decisions below [FE]
- [ ] ? h · libmpv builds with the VC-1, TrueHD and PGS decoders and libplacebo, for macOS, iOS, Android and Windows, per the licence decision; the app's licence list and `libmpv_SOURCES.txt` follow [FE]
- [ ] ? h · Image subtitles — PGS, VobSub, DVB — drawn by libmpv: media_kit sets `sub-visibility=no` and draws text alone [FE]
- [ ] ? h · HDR10, HDR10+ and HLG reach an HDR display through a native surface, on each platform the spike shows it on; elsewhere they are tone-mapped [FE]
- [ ] ? h · Dolby Vision without a Dolby Vision display: profile 5 in its right colours, profiles 7 and 8 at least as their HDR10 or HLG base layer [FE]
- [ ] ? h · Second `VideoEngine` on macOS and iOS for Dolby Vision, per the engine decision: it repackages the file for AVPlayer without re-encoding, and reaches nothing but the `LoopbackProxy`, as libmpv does [FE]
- [ ] ? h · Second `VideoEngine` on Android for Dolby Vision: Media3 on a `SurfaceView` [FE]
- [ ] ? h · The engine chosen per file from its Dolby Vision profile and the display; one that fails to open hands the file to the next, at the same place [FE]
- [ ] ? h · `PlayerCapabilities` states what this device plays instead of one constant, so Plex, Jellyfin and Emby send VC-1, TrueHD and image subtitles as they are, and convert only what is left [FE]
- [ ] ? h · A file the device decodes too slowly — frames dropped for several seconds — offers the server's converted stream at the same place; where the server converts nothing, the player says the device is too slow for it [FE]
- [ ] ? h · The player's Info names the engine and what reaches the display: Dolby Vision, HDR10, HLG or tone-mapped [FE]
- [ ] ? h · Texts for Info and the offer of a converted stream, English and German [BE]
- [ ] ? h · Check by hand on the MacBook Pro (its own XDR display shows HDR) and on the TV, connected to a computer by HDMI, an iPhone, an Android phone, the Windows PC and Linux: every sample plays with the right colours, sound and subtitles; Dolby Vision and HDR show as such on a display that has them

## Open decisions
- [ ] Dolby Vision on Apple: AetherEngine, or an engine of our own on AVPlayer? — blocks: the second engine on macOS and iOS. Suggested: AetherEngine if it passes the spike — it converts profile 7 to 8.1 and is LGPL 3 with an App Store exception, and runs on tvOS, where the Apple TV app ([135](135-apple-tv-app.md)) has no media_kit, but needs iOS 17.4 and macOS 14.4 and is one person's project.
- [ ] May a build ship a GPL libmpv? — blocks: the libmpv builds. `media_kit_hdr`'s Windows build is GPL 3, which would put that download under the GPL. Suggested: no — LGPL builds on every platform, made by us where nobody offers one.

## Missing information
- [ ] The video, sound and subtitle formats inside your MKV, MP4 and MOV files; those found decide which samples and decoders come first — answered by: ffprobe over your library
- [ ] The models of your TVs and monitors, for the formats each takes, and which computer goes on the TV — answered by: you
- [ ] Whether a Mac puts out Dolby Vision on an external display, or HDR10 only — answered by: the spike, on your TV
- [ ] The licence of `media_kit_hdr`'s macOS and iOS builds — answered by: their build scripts, in the spike
- [ ] Whether AetherEngine plays from an `http://127.0.0.1` address — answered by: the spike
- [ ] HDR on Linux: `media_kit_hdr` needs a libmpv newer than any release — answered by: the next mpv release
