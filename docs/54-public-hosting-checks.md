# Public hosting — checks

Stop your server and start it again — [`run`](run-deploy/local.md#commands); it rebuilds with
migration 0031 and backs the database up before it migrates. The app changed too: run it again on
this Mac and on the Android emulator — `run-macos` and `run-device` in the app's
[local.md](../../bookserver-front-end/docs/run-deploy/local.md#commands). The Mac app is signed in
as your admin; the emulator makes throwaway accounts, deleted in the last app check.

- [ ] The start log says `Applied migration 0031 invites`
- [ ] Mac app, Manage → Users, the person-with-a-plus button at the top ("Invites"): "Open sign-up" is off, and the list says "No open invites. An invite lets one person create an account on this server within 7 days."
- [ ] The "+" button ("New invite"): a dialog "New invite code" shows a 16-character code and says it works for one account until a week from now. Copy, then a click beside the dialog: it stays open. Done: the list shows the invite, "Works until …" and "Made by <you> on <today>"
- [ ] On the emulator, sign out, then "Create an account" with a throwaway name and an address you can read, without a code: the form says "This server takes new accounts by invite only. Ask its admin for an invite code." and shows an "Invite code" field; "Create account" stays grey until the code is typed. Type the code: the account is made — the app goes on to the mailed code, or straight in without mail set up. In the Mac app, Reload on Invites: the invite is gone
- [ ] On the emulator, sign out and create a second throwaway with the same code: "This invite code is wrong, used or expired. Ask your server's admin for a new one."; with the app in Deutsch, first "Dieser Server nimmt neue Konten nur mit Einladung an. Bitte seinen Admin um einen Einladungscode." and with the code "Dieser Einladungscode ist falsch, schon benutzt oder abgelaufen. Bitte den Admin deines Servers um einen neuen."
- [ ] Mac app: a new invite, then its bin button ("Withdraw invite"): the row goes, and that code on the emulator gets the same "wrong, used or expired" text
- [ ] Mac app: turn "Open sign-up" on: it asks "Open sign-up to everyone?"; Cancel leaves it off. Again, then "Open sign-up": it is on, and the second throwaway signs up on the emulator without any code. Turn it off: it asks nothing
- [ ] Mac app, Manage → Users: each throwaway's menu → "Delete account" → Delete
- [ ] Stop the server and start it with `BIND_ADDRESS=0.0.0.0 cargo run`: the log warns `BIND_ADDRESS 0.0.0.0 reaches other machines over plain HTTP, so passwords and tokens cross the network readable. …`. Stop it at once — your network can reach it — and start it again with [`run`](run-deploy/local.md#commands)
