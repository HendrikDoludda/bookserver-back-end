# Account changes in the app

State: in progress

Signed in, a user changes their password, username or email address in the app, from an Account
section at the top of Settings. The server's routes exist (`PUT /api/v1/account/password`,
`/account/username`, `/account/email` and `POST /account/email/confirm`); only the app's side is
missing.

## Build
- [x] 0.5 h · Texts for the Account section and its three screens, English and German, in a new `account` namespace [BE]
- [x] 0.5 h · `ApiClient.putForStatus`: a PUT that answers its status, so a 202 can be told from a 204 [FE]
- [x] 1.5 h · `AccountApi`: the account's email; change the password, the username and the email address — a code sent or changed at once — and confirm the code [FE]
- [ ] 1.5 h · Settings' Account section, above Language: the username and the email address from `AccountController`, which `UserMenu` passes on; each row opens its screen, and after a change Settings shows what changed and reloads the account [FE]
- [ ] 1.5 h · Change password: the current password, the new one twice; this device stays signed in, the others are signed out [FE]
- [ ] 1 h · Change username: one field, prefilled [FE]
- [ ] 3 h · Change email address: the new address and the password, then the code mailed there, with Send code again and Use another address; changed at once while mail is off [FE]
- [ ] 0.5 h · Check by hand: each change in the app, with Mailpit for the email code
