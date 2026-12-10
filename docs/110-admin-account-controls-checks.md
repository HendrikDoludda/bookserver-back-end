# Account removal and recovery by admins — checks

Start Mailpit — [`mailpit`](run-deploy/local.md#commands) — and restart the server with
[`run-mail`](run-deploy/local.md#commands); it rebuilds with migration 0029. Then, in the app's
folder, run `flutter run -d macos`. You need a throwaway member account, called T below, signed in
on another device such as the Android emulator: sign it up there; its code arrives in Mailpit at
http://localhost:8025. Only T is ever disabled or deleted — a delete can't be undone.

- [ ] Manage → Users: your own row's menu offers Make member and nothing else (Mark email as verified too, if yours isn't). T's row offers Make admin, Reset password, Disable account and Delete account
- [ ] Disable T: the question names T; Disable. T's row says "Disabled". On T's device, the next screen T opens signs T out. T signs in with the right password: "This account is disabled. Ask your server's admin to enable it again."; with a wrong one, the usual wrong-name-or-password text
- [ ] Enable T, which asks nothing: "Disabled" goes, and T signs in again
- [ ] On T's device, turn two-factor on (Settings → Account). On the Mac, Reload: T's row has the lock mark ("Two-factor authentication on") and the menu offers Turn two-factor off. Turn it off: the question names T; Turn off. The mark goes. Mailpit has a mail to T, "Two-factor authentication was turned off", saying T was signed out on every device. On T's device, the next screen T opens signs T out; signing in again asks for no code
- [ ] Reset password for T: a dialog with the code, naming T and a time a day from now. Copy shows "Copied."; a click beside the dialog leaves it open; Done closes it. Mailpit got no mail for it
- [ ] On T's device: sign out, "Forgot your password?", T's address, "I have a code". The screen says the code is from the admin. Enter it with a new password: back at the login with the address filled in, and T signs in with the new password. The same code a second time is refused
- [ ] Stop the server and start it with [`run`](run-deploy/local.md#commands), without mail — only if no mail settings are saved in Manage → Email; otherwise leave this one open. On T's device, "Forgot your password?", T's address, Send code: "This server can't send email. Ask its admin for a reset code, then tap "I have a code"."
- [ ] Switch the app to Deutsch: T's menu reads Passwort zurücksetzen, Konto deaktivieren, Konto löschen; the reset screen's second button "Ich habe einen Code"
- [ ] T opens a book and turns a few pages. Delete T: the question names T and what goes; Delete. T's row goes. On T's device, T is signed out, and signing in says wrong name or password. Sign T up again under the same name: nothing in Continue reading
