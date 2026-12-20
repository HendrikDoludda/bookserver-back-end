# Desktop installers

State: not started

The server as a macOS `.dmg` and a Windows `.exe`, keeping [85](85-downloadable-builds.md)'s
data folder outside the app so updates keep it. Started from Finder or the Start menu it has no
window of its own; the [tray app](77-tray-app.md) gives it one.
[Desktop auto-update](25-desktop-auto-update.md) builds on the installers, and the
[release pipeline](76-release-pipeline.md) signs them.

## Build
- [ ] ? h · The desktop installs show the setup code the first sign-up needs (`SetupCode`) — an app started from Finder or the Start menu has no visible log [BE]
- [ ] ? h · macOS `.dmg`, unsigned for now — macOS refuses the first launch until it is allowed in System Settings → Privacy & Security; signing comes with [76](76-release-pipeline.md) [BE]
- [ ] ? h · Windows `.exe`, unsigned for now — SmartScreen warns before the first launch; signing comes with [76](76-release-pipeline.md) [BE]
- [ ] ? h · Put `LICENSE` and 85's licence notices (`THIRD_PARTY_LICENSES.html` and PDFium's) into the `.dmg` and the `.exe` [BE]
- [ ] ? h · After the first sign-up, the app lists the modules, all on, for the new admin to switch off through `PATCH /modules` ([94](94-modular-core.md)) [FE]
