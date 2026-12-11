# Public hosting — checks

Stop your server and start it again — [`run`](run-deploy/local.md#commands); it rebuilds with
migration 0031 and backs the database up before it migrates.

- [ ] The start log says `Applied migration 0031 invites`
- [ ] On the Android emulator, sign out and sign up a new account: the form answers "This server takes new accounts by invite only. Ask its admin for an invite code."; with the app in Deutsch, "Dieser Server nimmt neue Konten nur mit Einladung an. Bitte seinen Admin um einen Einladungscode."
- [ ] Stop the server and start it with `BIND_ADDRESS=0.0.0.0 cargo run`: the log warns `BIND_ADDRESS 0.0.0.0 reaches other machines over plain HTTP, so passwords and tokens cross the network readable. …`. Stop it at once — your network can reach it — and start it again with [`run`](run-deploy/local.md#commands)
