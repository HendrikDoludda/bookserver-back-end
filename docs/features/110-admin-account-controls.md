# Account removal and recovery by admins

State: in progress

Admins disable or delete an account, and help a user who forgot their password or lost their
two-factor phone — in Manage → Users, without email and without hand-run SQL.

## Build
- [x] 1 h · Migration: `users.disabled_at`, NULL while the account works; `email_codes.mailed`, 0 for a code an admin handed out [DB]
- [x] 2.5 h · `PUT` and `DELETE /api/v1/users/{id}/disabled` for admins, never on their own account: disabling ends the account's sessions and its logins waiting for a code at once, and its login answers 403 `account_disabled` once its password checked out — checked where every session starts (`start_login`), in the transaction that writes the session, so neither email verification nor a disable racing a login lets one through; a refresh finds no session and answers 401, as for any ended one. The last-admin check on role changes counts enabled admins only, so the one enabled admin can't demote themselves [BE]
- [x] 2 h · `DELETE /api/v1/users/{id}` for admins, never on their own account: the account and what hangs on it — every table that references `users` cascades, [54](54-public-hosting.md)'s invites it made included [BE]
- [x] 2 h · `POST /api/v1/users/{id}/password_reset_code` for admins, never on their own account: a one-time reset code, valid for 24 hours, answered once and never mailed, redeemed through `POST /auth/password_reset/confirm` as an emailed one is, except that it never verifies the address; the account's mail counters stay as they are, and a code the user has mailed afterwards replaces it. A disabled account may redeem one — an admin can hand over a new password before enabling it [BE]
- [x] 1.5 h · `DELETE /api/v1/users/{id}/two_factor` for admins, never on their own account: the account's TOTP setup, recovery codes, sessions and pending logins go, as when its owner turns it off; with email on, the user gets a notice mail, as after a password change ([14](14-email-and-notifications.md)) [BE]
- [x] 0.5 h · `GET /api/v1/users` says whether each account is disabled and has two-factor on [BE]
- [x] 0.25 h · commands.md: the hand-run command that turns 2FA off goes
- [x] 3 h · Manage → Users, per account: disable and enable, and delete, asking first and naming what goes; reset password, showing the code once with a copy button, and turn two-factor off, asking first — none of them on your own account [FE]
- [x] 1 h · The password reset screen takes a code from an admin: "I have a code" goes straight to the code and the new password, with the address typed there, and asks for no mail [FE]
- [x] 0.5 h · Texts for the actions, their questions and errors, English and German [BE]
- [ ] 1 h · Check by hand: a disabled account is signed out on its phone and can't sign in, enabled again it can; a deleted account's progress is gone; a code from an admin resets a password on a server without email; two-factor turned off lets its user sign in with the password alone; Manage offers no disable or delete on your own account
