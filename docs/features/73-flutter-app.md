# Flutter app

State: in progress

The main client: one Flutter app for phone and desktop, built alongside the server so each
feature can be tested in it. The desktop version is a client only — the server's own desktop
install is [112](112-desktop-installers.md).

## Build
- [x] 1 h · Texts for the server-address, login and home screens and for failed connections, in `translations/en/frontend/` and `translations/de/frontend/` [BE]
- [x] 2 h · Replace the template app: the folder layout, and design tokens for the first screens [FE]
- [x] 2 h · Server address screen: an `https://` origin — `http://` in debug builds only — accepted when `GET /health` answers `pong` [FE]
- [x] 1 h · Network access: the INTERNET permission in Android's main manifest, the outgoing-network entitlement on macOS [FE]
- [x] 2 h · API client: Bearer tokens and JSON bodies to the server's origin, redirects never followed; `{"error": key}` answers become typed errors, a failed connection or a timeout a connection error [FE]
- [x] 2 h · Keep the server's origin, the device id and the session tokens as one record in the platform's secure storage — macOS's legacy keychain, no Android backup — and open the app on the screen the record calls for; an unreadable record, or one whose server this build may not use (`http://` in a release build), counts as none [FE]
- [x] 1 h · Refresh the session token when it has less than a minute left, and once after a 401; a refused refresh ends the session, a network failure doesn't [FE]
- [x] 1 h · Refresh runs one at a time: parallel requests wait for that single refresh instead of each starting their own [FE]
- [x] 1 h · Placeholder home: the libraries' names from `GET /api/v1/libraries`, with a reload action [FE]
- [x] 2 h · Android build — a universal release APK to sideload, signed with your own release key from `android/key.properties` (outside git); without it a release build stops [FE]
- [ ] 3 h · iOS release build on your own iPhone and iPad, signed with your free personal Apple team from your personal Mac; the signature lasts 7 days, then the app installs again from that Mac and keeps its session [FE]
- [ ] ? h · The iOS build keeps downloads out of the iCloud backup (`NSURLIsExcludedFromBackupKey` on their folder), as iOS backs up the app's support folder [FE]
- [ ] 0.5 h · Check by hand on the iPhone, installed from your personal Mac: the release build starts, signs in, opens a PDF, an EPUB and a CBZ, and is still signed in after it was closed; "Open in authenticator app" opens an authenticator app if one is on the phone; the work Mac's iOS simulator still runs the app
- [ ] 0.5 h · Check by hand on the iPad: the release build installs (iPadOS 15 or newer), starts, signs in and opens a PDF, an EPUB and a CBZ
- [x] 1 h · macOS release build, zipped to copy onto another Mac [FE]
- [ ] 2 h · Windows release build — the `windows/` folder, built on a Windows PC with Visual Studio's C++ workload [FE]
- [x] 2 h · Linux release build — the `linux/` folder, built in Docker on the Mac [FE]
- [ ] 0.5 h · Check by hand on the Windows PC: the release build starts, signs in, opens a PDF, an EPUB and a CBZ, and is still signed in after a restart
- [ ] 0.25 h · Check by hand on the Windows PC: a PDF deleted from Downloads right after its reader closes leaves Downloads at once, and its folder under the local AppData goes then or at the next start
- [ ] 0.5 h · Check by hand on a Linux desktop: the release build starts, signs in and opens a PDF, an EPUB and a CBZ
- [ ] 0.25 h · Check by hand on the Windows PC, at home: connected with the server address and the server's local address, Settings marks the local address in use, and the server's log names the PC's LAN address as `client`
- [ ] 0.25 h · Check by hand on a Linux desktop, at home: connected with the server address and the server's local address, Settings marks the local address in use, and the server's log names the machine's LAN address as `client`
- [ ] 1 h · Sign macOS debug builds with your free personal Apple team on your personal Mac — a per-Mac setting outside git, since the work Mac holds no personal certificate — so a rebuild reads the stored session without a keychain prompt [FE]
- [ ] ? h · Sign the macOS release build with an Apple Developer Program identity (Developer ID or the Mac App Store), so an update keeps keychain access to the stored session [FE]
- [x] 1 h · Turn built-in Kotlin on in the Android build (`android.builtInKotlin=true` in `android/gradle.properties`), so no plugin applies the Kotlin Gradle Plugin, which future Flutter versions refuse to build [FE]
- [ ] ? h · Upgrade desktop_drop once a release's Android build file no longer names the Kotlin Gradle Plugin and it works beside file_picker (0.9 doesn't): Flutter warns about 0.8.4 from that file's text, though built-in Kotlin skips the plugin, and a later Flutter may fail the build on it [FE]
- [x] 1 h · The app's builds carry Material Icons' licence — CC BY 4.0, the SDK's `material_fonts/MaterialIcons_LICENSE.txt` — which Flutter leaves out of their `NOTICES`: registered with `LicenseRegistry` (`lib/licences.dart`), so it shows wherever the app lists its licences [FE]
- [ ] 0.5 h · Android: `MainActivity` extends `AudioServiceActivity`, keeping the audio-focus channel; the manifest declares the `AudioService` (`mediaPlayback`), the `MediaButtonReceiver`, and the `WAKE_LOCK`, `FOREGROUND_SERVICE` and `FOREGROUND_SERVICE_MEDIA_PLAYBACK` permissions; the player's notification has a one-colour headphones icon (`drawable/ic_stat_audiobook`, kept from resource shrinking by `raw/keep.xml`) [FE]
- [ ] 1 h · Check by hand on a machine with Android Studio: build the APK (`build-apk` in the app's `docs/run-deploy/android.md`) and install it: the app starts, and a video from a media server still plays and pauses when another app starts playing sound; play an audiobook: its notification shows headphones as its small icon in the status bar, not a white square
- [ ] 0.25 h · Check by hand on the phone: play an audiobook, then play a video in another app: the audiobook pauses; play it again and unplug the headphones (or disconnect the Bluetooth ones): it pauses
- [ ] 0.25 h · Check by hand on the phone: an audiobook's Speed and sleep timer work as in the macOS app; the lock screen shows the book's cover, title and author, and its controls play, pause, go back 15 s and forward 30 s
- [ ] 0.25 h · Check by hand on the phone: download an audiobook, turn on airplane mode and play it: it plays and seeks; pause, turn airplane mode off and open the book on the Mac: it opens where the phone stopped
- [ ] 0.5 h · Check by hand on the phone: start downloading a large audiobook (an M4B of a few hundred MB, or a long FLAC folder) and, at about half, swipe the app away; open it again: the download goes on by itself from about the same percent, not from 0, and the book then plays to its end without a glitch where it was cut off
- [ ] 0.25 h · Check by hand in the Android app: each of the nine `Format …` audiobooks — M4A, MP3, AAC, Opus, WAV, AIFF, Ogg, M4B, FLAC — plays, seeks to its middle and shows its length
- [ ] 0.25 h · Check by hand in the iOS app: each of the nine `Format …` audiobooks — M4A, MP3, AAC, Opus, WAV, AIFF, Ogg, M4B, FLAC — plays, seeks to its middle and shows its length
- [ ] 0.25 h · Check by hand in the Windows app: each of the nine `Format …` audiobooks — M4A, MP3, AAC, Opus, WAV, AIFF, Ogg, M4B, FLAC — plays, seeks to its middle and shows its length
- [ ] 0.5 h · Check by hand in the Linux app: each of the nine `Format …` audiobooks — M4A, MP3, AAC, Opus, WAV, AIFF, Ogg, M4B, FLAC — plays, seeks to its middle and shows its length; the desktop's media keys and its media controls (MPRIS) play and pause it

## Open decisions
- [ ] When do the apps go into the App Store and Play Store? — blocks: signing the macOS release build. Suggested: once someone other than you uses the server; the Apple Developer Program fee also covers the macOS signing in [76](76-release-pipeline.md).
- [ ] A web frontend as well, eventually? — blocks: nothing yet. Suggested: decide once the app covers reading — under the API-first rule it would be one more client of the same API.
