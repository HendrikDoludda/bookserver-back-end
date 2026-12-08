# Email & notifications — checks

- [ ] Back up the database first — the `VACUUM INTO` line in [commands.md](commands.md); this build adds a migration. Then restart the server without mail ([`run`](run-deploy/local.md#commands)): the start log names `Applied migration 0027 email_settings` and `Email is off: SMTP_HOST is not set, and no settings were set in the app`.
- [ ] Start Mailpit and restart the server with mail ([`mailpit`, `run-mail`](run-deploy/local.md#commands)); the start log no longer says email is off. On a device that isn't signed in (signing out deletes that device's downloads): **Forgot your password?** → your account's email address → **Send code**. The mail with the code shows up at http://localhost:8025, as before.
