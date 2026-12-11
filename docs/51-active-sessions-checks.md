# Active sessions — checks

Restart the server — [`run`](run-deploy/local.md#commands); it rebuilds with the sessions list.
Then, in the app's folder, run `flutter run -d macos`, and sign in again: the device name is sent
only at sign-in. For the web page, build it as the [web deploy steps](../../bookserver-front-end/docs/run-deploy/web.md)
say and open http://localhost:8080/admin/.

- [ ] On the Mac: sign out and in again. Settings → Account → Signed-in devices lists this Mac under its computer name (as in System Settings → General → About), with the laptop icon and "This device", and no Sign out beside it
- [ ] Sign in on the web page with the same account. Reload the Mac's list: the browser shows under its name (Safari, Firefox, Chrome…) with the globe icon, "Last used" a moment ago and Sign out. The web page has no Settings, so its own list is checked from the Mac only
- [ ] On the Mac, Sign out beside the browser: the question names it; Cancel keeps it. Sign out again and confirm: it leaves the list. In the browser, the next click that reaches the server (Reload in Manage → Users, say) shows the sign-in page
- [ ] On the Android emulator, sign in with the same account: the Mac's list shows it under the phone's name (Settings → About phone → Device name), with the phone icon
- [ ] Switch the app to Deutsch: "Angemeldete Geräte", "Dieses Gerät", "Zuletzt genutzt: …", and "Abmelden" beside the others
