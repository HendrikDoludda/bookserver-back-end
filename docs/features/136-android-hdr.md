# HDR on Android

State: blocked

**Blocked:** there is no Android device with an HDR display to check the picture on; an emulator
shows only whether a video plays.

HDR10, HLG and Dolby Vision reach an Android device's HDR display. libmpv can't put them out there,
as `media_kit_hdr` ([131](131-video-playback.md)) has no Android version, so a second engine plays
them; until then Android shows HDR in SDR.

## Build
- [ ] ? h · The spike on the Android device: Media3 on a `SurfaceView`, with 131's samples: colours, what reaches the display, seeking, subtitles, Flutter's controls on top, playing from the `LoopbackProxy`, dropped frames, size gained [FE]
- [ ] ? h · Second `VideoEngine` on Android for HDR10, HLG and Dolby Vision: Media3 on a `SurfaceView`, reaching nothing but the `LoopbackProxy` [FE]
- [ ] ? h · On Android the engine is chosen per file from its HDR format and the display; one that fails to open hands the file to the next, at the same place [FE]
- [ ] ? h · The player's Info names the engine and, for it, Dolby Vision, HDR10 or HLG [FE]
- [ ] ? h · Check by hand on the Android device: 131's samples play with the right colours, sound and subtitles; Dolby Vision and HDR show as such
