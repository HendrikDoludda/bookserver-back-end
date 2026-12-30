# Video playback of nearly any file

State: in progress

The player shows nearly any video file on the device itself, in HDR where the display takes it and
in the right colours in SDR where it doesn't. `media_kit` is the only engine; Dolby Vision comes out
as HDR10. HDR on Android is [136](136-android-hdr.md).
Nothing is re-encoded on the device, and only a server's videos play, not files lying on it.

Today media_kit's builds (mpv 0.36, FFmpeg 6.0) lack TrueHD, PGS and libplacebo, and draw into an
8-bit Flutter texture: HDR always ends as SDR, and Dolby Vision 5 in wrong colours.

```mermaid
flowchart TD
    F[File] --> H{HDR file and HDR display?}
    H -- no, or Android --> S[libmpv, tone-mapped to SDR]
    H -- yes --> G[libmpv on an HDR surface]
    G -- can't keep up --> C[Stream converted by the server, if it converts]
    S -- can't keep up --> C
```

## Build
- [x] ? h · Our copy of `media_kit_hdr` in `third_party/`, which the app takes its HDR surface and Apple's libmpv from, with its upstream version noted [FE]
- [ ] ? h · A Dolby Vision 7 sample, from your library or a public source; the others are made by `make_samples.sh` ([commands](../../../bookserver-front-end/docs/commands.md)) [FE]
- [ ] ? h · The spike on the Windows PC (`media_kit_hdr` on an LGPL libmpv): colours, what reaches the display, seeking, subtitles, Flutter's controls on top, playing from the `LoopbackProxy`, dropped frames, size gained [FE]
- [x] ? h · Check by hand: the Mac's spike [FE]
- [x] ? h · Check by hand: the iPhone's spike [FE]
- [ ] ? h · libmpv for macOS and iOS: `media_kit_hdr`'s build with the decoders of media_kit's `full` flavour, from a fork of its build scripts, as it lacks TrueHD; with it `media_kit_hdr`'s patched `media_kit_video`, and MoltenVK's, shaderc's, SPIRV-Tools' and SPIRV-Cross's Apache 2.0 notices [FE]
- [ ] ? h · libmpv for Android: media_kit's `full` build in place of `default`, for TrueHD and PGS [FE]
- [ ] ? h · libmpv for Windows: an LGPL build with libplacebo, such as zhongfly/mpv-winbuild's `mpv-dev-lgpl-x86_64`, kept with its sources where we host it, as builds there go after 30 days [FE]
- [ ] ? h · The app's licence list and `libmpv_SOURCES.txt` name the new builds [FE]
- [ ] ? h · Audiobooks and music still play on the new libmpv builds, on every platform [FE]
- [ ] ? h · Image subtitles — PGS, VobSub, DVB — drawn by libmpv: `libass: true` in media_kit's `PlayerConfiguration`, with a font for Android; on mpv 0.36 it draws the first text subtitle twice, so check that on Android [FE]
- [ ] ? h · Interlaced video deinterlaced: libmpv's `deinterlace` is off by default, in the HDR build too [FE]
- [ ] ? h · HDR10, HDR10+ and HLG reach an HDR display through `HdrVideo`, on each platform the spike shows it on; elsewhere they are tone-mapped. Full screen is the window's alone, as a route of its own would restart the surface [FE]
- [ ] ? h · iOS: the HDR surface switches HDR on itself (`wantsExtendedDynamicRangeContent`) for a PQ or HLG picture, in our copy of the plugin; MoltenVK does so on macOS only, so without it the screen stays at SDR brightness [FE]
- [ ] ? h · iOS: 10-bit video decoded in hardware stays 10-bit and keeps its Dolby Vision data; now it comes out as 8-bit BGRA without them, and Dolby Vision 8.4, which iPhones record, far too bright, as its HLG picture is taken for PQ. A change in the fork's libmpv build [FE]
- [ ] ? h · iOS: until then, and if no build does it, 10-bit video is decoded in software: right colours, but 4K at 60 frames dropped some after 10 s on an iPhone 15; check 4K at 24 frames, as films have, and the battery [FE]
- [ ] ? h · macOS: the HDR surface carries no brightness metadata. MoltenVK adds it, up to 10,000 nits for HDR10, from which macOS seems to dim a picture libmpv has already fitted to the display; changed in our copy of the plugin. Done when samples 01, 03, 06 and 09, now a little darker than in AetherEngine, look the same beside it [FE]
- [x] ? h · macOS and iOS: the picture stays black until it is drawn in the file's own colours, as libmpv learns them only with the first frame, which it has drawn as SDR by then [FE]
- [x] ? h · macOS: nothing asks libmpv for a property on the main thread while it sets up the HDR surface, also at a new file or size: the two would wait for each other for good [FE]
- [ ] ? h · Dolby Vision without a Dolby Vision display: profile 5 in its right colours, profiles 7 and 8 at least as their HDR10 or HLG base layer [FE]
- [ ] ? h · `PlayerCapabilities` states what this device plays instead of one constant, so Plex, Jellyfin and Emby send VC-1 — which the Mac's build already plays, and Android's should —, TrueHD and image subtitles as they are, and convert only what is left [FE]
- [ ] ? h · A file the device decodes too slowly — frames dropped for several seconds — offers the server's converted stream at the same place; where the server converts nothing, the player says the device is too slow for it [FE]
- [ ] ? h · The player's Info names what reaches the display: HDR10, HLG or tone-mapped [FE]
- [ ] ? h · Texts for Info and the offer of a converted stream, English and German [BE]
- [ ] ? h · Check by hand on the MacBook Pro (its own XDR display shows HDR) and on the TV, connected to a computer by HDMI, an iPhone, the Windows PC and Linux, and in an Android emulator, which shows no HDR: every sample plays with the right colours, sound and subtitles; HDR shows as such on a display that has it

## Missing information
- [ ] The subtitle formats in your files, and any film that is not Dolby Vision 8.1 with E-AC-3 Atmos in MKV or MP4, as the four looked at are — answered by: ffprobe over your library, whose folder you name
- [ ] The models of your TVs and monitors, for the formats each takes, and which computer goes on the TV — answered by: you
- [ ] HDR on Linux: `media_kit_hdr` needs a libmpv newer than any release — answered by: the next mpv release
