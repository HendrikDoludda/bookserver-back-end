# Account changes in the app

State: not started

Signed in, a user changes their password, username or email address in the app. The server's
routes exist (`PUT /api/v1/account/password`, `/account/username`, `/account/email` and
`POST /account/email/confirm`); only the app's screens are missing.

## Build
- [ ] ? h · `AccountApi`: change the password, the username and the email address, and confirm the email code [FE]
- [ ] ? h · Change password screen: current password, new one twice [FE]
- [ ] ? h · Change username [FE]
- [ ] ? h · Change email address, then the code mailed to the new one [FE]
- [ ] ? h · Check by hand: each change in the app, with Mailpit for the email code
