# Account changes in the app — checks

Start Mailpit and the server with mail — steps 2–3 of [local.md](run-deploy/local.md#run) — and
open http://localhost:8025. Manage → Email should say the settings come from the server: while the
app's own (Gmail) are set, mail goes out through those instead.

Run the app on this Mac — [`run-macos`](../../bookserver-front-end/docs/run-deploy/local.md#commands)
in the app's folder — signed in to this server; a new build asks for the keychain: enter your Mac
password and click Always Allow. Open the admin page in a browser too — step 5 of local.md —
signed in as the same account: it is the "other device".

## The section

- [ ] Settings opens with Account at the top, above Language: Username with your name, Email address with your address, Password with "Change"
- [ ] Settings → Language → Deutsch: "Konto", "Benutzername", "E-Mail-Adresse", "Passwort · Ändern"; then back to English

## Username

- [ ] The field holds your name, and Save stays greyed out until you type another
- [ ] `a` is refused with "This username can't be used.", and the screen stays
- [ ] A new name closes the screen with "Username changed", and the row shows it
- [ ] Sign out and in again with the new name

## Password

- [ ] A wrong current password says "Your current password is wrong.", and the screen stays
- [ ] Two different new passwords say "The passwords don't match."
- [ ] The right ones close the screen with "Password changed. Your other devices were signed out."; the app stays signed in — open a library
- [ ] The admin page in the browser goes to its sign-in screen at its next step (reload it); the old password is refused there, the new one signs in

## Email address

- [ ] The screen shows "Your address now: …", and Send code stays greyed out until the new address and your password are both filled in
- [ ] A wrong password says "Your current password is wrong.", and the screen stays on its first step
- [ ] Send code: "We sent a code to …" names the new address, and Mailpit shows the code mail sent to it
- [ ] A wrong code says "This code is wrong or has expired."
- [ ] Send code again at once: "A new code is on its way, unless one went out less than a minute ago." shows, and no second mail arrives; a minute later, Send code again brings one
- [ ] Use another address goes back to the first step, the password still filled in
- [ ] The right code closes the screen with "Email address changed", and the row shows the new address
- [ ] Sign out and in again with the new address
- [ ] Mail off: stop the server, start it with [`run`](run-deploy/local.md#commands) and no settings under Manage → Email — Send code changes the address at once, "Email address changed", no code step
