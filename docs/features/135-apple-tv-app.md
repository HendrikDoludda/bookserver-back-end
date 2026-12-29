# Apple TV app

State: blocked

**Blocked:** needs the server's own videos ([132](132-video-library.md)) and a player for Apple devices
besides media_kit ([131](131-video-playback.md)). The spike can run together with 131's.

An app for the Apple TV out of the existing one: the same server client, controllers, player logic and
texts, with screens of its own made for the remote and the distance to the sofa. Flutter has no tvOS of
its own; the community's [flutter-tvos](https://github.com/fluttertv/flutter-tvos) builds for it.

```mermaid
flowchart TD
    M[lib/main.dart] --> U[lib/ui: phone and computer screens]
    T[lib/tv_main.dart] --> V[lib/tv: TV screens]
    U --> S[Shared: lib/data, lib/i18n, player logic]
    V --> S
```

## Build
- [ ] ? h · Spike on a real Apple TV: the app's dependencies build with `flutter-tvos` though pdfrx and media_kit have no tvOS version; AetherEngine shows a video in a platform view with Flutter's controls on top, from the `LoopbackProxy`; secure storage keeps a sign-in. Stops for the toolchain decision [FE]
- [ ] ? h · `PlayerController`, `RoomSync`, the playback reports and the media names, which use no widgets, move out of `lib/ui` to where both apps take them from; the app unchanged [FE]
- [ ] ? h · `lib/tv_main.dart` and the `tvos/` project: start-up as `admin_main.dart`'s, reaching no reader, media_kit or download code, held by a test as the web page's is [FE]
- [ ] ? h · Code that asks for iOS checked for tvOS, where `Platform.isIOS` is true too [FE]
- [ ] ? h · What the app keeps: the sign-in in the keychain; preferences and the catalog fetched or set anew when missing, as tvOS may delete an app's files at any time [FE]
- [ ] ? h · Sign-in by code on the server: the TV asks for a code and gets a secret of its own beside it; a signed-in user types the code in their app and allows the device, shown by name; the TV fetches its session once, with the secret, so a code read off the screen is worth nothing alone. Kept in memory, for 10 minutes, wrong codes slowed down per user, written to the security log [BE]
- [ ] ? h · The TV shows the code and waits for the session [FE]
- [ ] ? h · Settings in the app: Sign in a TV — type the code, see the device's name, allow or refuse; the TV is then among the signed-in devices, where it can be signed out [FE]
- [ ] ? h · The remote: every screen works with focus alone, the item in focus stands out, Back leads one step up, and focus returns to the card it left [FE]
- [ ] ? h · Home: Continue watching, next up, recently added, the libraries [FE]
- [ ] ? h · A library's grid with sort, filter and search; a show with seasons and episodes; a movie's page [FE]
- [ ] ? h · The player: `VideoEngine` on AetherEngine as the only engine; play, pause and seek by remote, audio and subtitle tracks, chapters, Skip intro and credits, next episode [FE]
- [ ] ? h · The TV switches to the film's HDR format and frame rate, and back [FE]
- [ ] ? h · Texts for the TV screens and the sign-in, English and German [BE]
- [ ] ? h · `run-deploy/tvos.md` in the app's repository: toolchain, build, install on the Apple TV — through TestFlight once there is an Apple Developer Program membership, until then with a free account, whose builds stop after 7 days [FE]
- [ ] ? h · Check by hand on the Apple TV: sign in, browse, play 131's samples, resume on another device, everything by remote; a wrong and an expired code refused; still signed in after a week

## Open decisions
- [ ] Flutter through `flutter-tvos`, or a Swift app? — blocks: everything after the spike. Suggested: Flutter if the spike passes — it shares the code below the screens; but it is a small community project with an engine of its own, tied to one Flutter version at a time. Swift would share only the server's API.
- [ ] What besides video — music, photos? — blocks: nothing yet; a yes adds tasks. Suggested: video first, then both; no books.
- [ ] Undecoded sound (Atmos, DTS:X) to a receiver? — blocks: nothing yet; a yes adds a task. Suggested: only if you have a receiver or soundbar that takes it.

## Missing information
- [ ] Your Apple TV's model: AetherEngine needs tvOS 17.4, and Dolby Vision a 4K model — answered by: you
