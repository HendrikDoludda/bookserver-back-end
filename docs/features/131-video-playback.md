# Video playback of nearly any file

State: in progress

The player shows nearly any video file on the device itself, in HDR where the display takes it and
in the right colours in SDR where it doesn't. `media_kit` is the only engine; Dolby Vision comes out
as HDR10. HDR on Android is [136](136-android-hdr.md).
Nothing is re-encoded on the device, and only a server's videos play, not files lying on it.

On Android and Windows, media_kit's builds (mpv 0.36, FFmpeg 6.0) lack TrueHD, PGS and libplacebo.
There and on Linux they draw into an 8-bit Flutter texture: HDR always ends as SDR, and Dolby
Vision 5 in wrong colours.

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
- [x] ? h · libmpv for macOS and iOS: `media_kit_hdr`'s build with the decoders of media_kit's `full` flavour, from a fork of its build scripts, as it lacks TrueHD; with it `media_kit_hdr`'s patched `media_kit_video`, and MoltenVK's, shaderc's, SPIRV-Tools' and SPIRV-Cross's Apache 2.0 notices [FE]
- [ ] ? h · libmpv for Android: media_kit's `full` build in place of `default`, for TrueHD and PGS, with what it adds in `capabilitiesFor`, VC-1 too [FE]
- [ ] ? h · libmpv for Windows: an LGPL build with libplacebo, such as zhongfly/mpv-winbuild's `mpv-dev-lgpl-x86_64`, kept with its sources where we host it, as builds there go after 30 days [FE]
- [x] ? h · The app's licence list and `libmpv_SOURCES.txt` name the new builds for macOS and iOS [FE]
- [ ] ? h · They name the new builds for Android and Windows [FE]
- [x] ? h · Audiobooks and music still play on the new libmpv builds for macOS and iOS [FE]
- [ ] ? h · The same on Android and Windows [FE]
- [ ] ? h · Check by hand: "Desktop builds" on GitHub is green once the app is pushed, so Linux and Windows still build with the changed packages [FE]
- [x] ? h · macOS and iOS: image subtitles — PGS, VobSub, DVB — drawn by libmpv: `libass: true` in media_kit's `PlayerConfiguration` [FE]
- [ ] ? h · Android, Windows and Linux: the same, with a font for Android; on mpv 0.36 it draws the first text subtitle twice, so check that on Android [FE]
- [x] ? h · macOS and iOS: interlaced video deinterlaced: libmpv's `deinterlace` is off by default [FE]
- [ ] ? h · Android, Windows and Linux: the same [FE]
- [x] ? h · macOS and iOS: HDR10, HDR10+ and HLG reach an HDR display through `HdrVideo`. Full screen is the window's alone, as a route of its own would restart the surface [FE]
- [ ] ? h · Windows: the same, if the spike shows it; elsewhere they are tone-mapped [FE]
- [x] ? h · iOS: the HDR surface switches HDR on itself (`wantsExtendedDynamicRangeContent`) for a PQ or HLG picture, in our copy of the plugin; MoltenVK does so on macOS only, so without it the screen stays at SDR brightness [FE]
- [x] ? h · iOS: 10-bit video decoded in hardware stays 10-bit and keeps its Dolby Vision data, without which Dolby Vision 8.4, which iPhones record, is far too bright. A change in the fork's libmpv build [FE]
- [x] ? h · macOS: the HDR surface carries no brightness metadata, which MoltenVK adds and macOS seems to dim the picture by, in our copy of the plugin [FE]
- [x] ? h · macOS and iOS: the picture stays black until it is drawn in the file's own colours, as libmpv learns them only with the first frame, which it has drawn as SDR by then [FE]
- [x] ? h · macOS: nothing asks libmpv for a property on the main thread while it sets up the HDR surface, also at a new file or size: the two would wait for each other for good [FE]
- [ ] ? h · Dolby Vision without a Dolby Vision display: profile 5 in its right colours, profiles 7 and 8 at least as their HDR10 or HLG base layer [FE]
- [x] ? h · `capabilitiesFor` lists what each platform plays, so on macOS and iOS Plex, Jellyfin and Emby send VC-1, TrueHD, MLP and image subtitles inside the file as they are, and convert only what is left [FE]
- [x] ? h · A file the device decodes too slowly — frames dropped for several seconds — offers the server's converted stream at the same place; where the server converts nothing, the player says the device is too slow for it [FE]
- [x] ? h · The player's Info names what reaches the display: HDR, SDR converted from HDR, or SDR. Not HDR10 or HLG, as libmpv puts out every HDR film in the same signal [FE]
- [x] ? h · Texts for Info and the offer of a converted stream, English and German [BE]
- [ ] ? h · Check by hand: Jellyfin and Emby convert for a slow device as asked: H.264, at most 1920 wide [FE]
- [ ] ? h · Check by hand on the MacBook Pro (its own XDR display shows HDR) and on the TV, connected to a computer by HDMI, an iPhone, the Windows PC and Linux, and in an Android emulator, which shows no HDR: every sample plays with the right colours, sound and subtitles; HDR shows as such on a display that has it, and Info says SDR, converted from HDR, on one that hasn't

## Missing information
- [ ] The subtitle formats in your files, and any film that is not Dolby Vision 8.1 with E-AC-3 Atmos in MKV or MP4, as the four looked at are — answered by: ffprobe over your library, whose folder you name
- [ ] The models of your TVs and monitors, for the formats each takes, and which computer goes on the TV — answered by: you
- [ ] HDR on Linux: `media_kit_hdr` needs a libmpv newer than any release — answered by: the next mpv release
