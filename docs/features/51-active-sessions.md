# Active sessions

State: in progress

A user sees where they are logged in — device, platform, last use — and can end any one of
those sessions. The `sessions` table already stores these columns.

## Build
- [x] 1.5 h · `GET /api/v1/account/sessions`: the current user's sessions with device name, platform, and created and last-used times, the asking one marked — never the token hashes, and only sessions whose refresh token hasn't run out (`refresh_token_valid_until > now`): a login removes the others only at the user's next login [BE]
- [x] 1 h · `DELETE /api/v1/account/sessions/{id}`: ends one of the current user's own sessions; any other id answers 404 [BE]
- [x] 3 h · "Signed-in devices" in Settings' Account section: each session with its device, platform and last use, and Sign out, asking first, on all but this device's [FE]
- [x] 1.5 h · The app sends the device's own name as `device_name`, through `device_info_plus` — the computer's name, the phone's name from its settings (Android's maker and model before 7.1, iOS's bare "iPhone"/"iPad"), the browser's on the web page, Linux's host name — else the OS name [FE]
- [x] 0.5 h · Texts for the screen and its question, English and German [BE]
- [ ] 0.5 h · Check by hand: the app lists the admin web page's session, which has no Settings of its own; ending one signs it out at its next step; this device has no End
