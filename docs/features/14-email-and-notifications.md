# Email & notifications

State: in progress

One sender that every email goes through: today the verification, password-reset and
email-change codes, later the [upload notices](05-uploads-and-ingestion.md). Plain-text bodies; the `SMTP_*`
environment variables configure it, or an admin in the app, whose settings win; without either,
email is off.

## Build
- [x] 1 h · Fix the recipient: `.to(vec![username, email])` turns the username into a second recipient address, so every verification and reset mail gets a bogus extra recipient that the SMTP server may reject — pass the name/address pair `.to((username, email))` [BE]
- [x] 3 h · Load the email config once at startup into an `AppState` router state next to `Arc<Database>`, as `enum Mailer { Smtp(…), Disabled, Capture(…) }` — `Capture` exists only in tests and records the outgoing mail; an enum because an `async fn` in a trait can't be called through `dyn`. `FromRef` impls keep the existing `State<Arc<Database>>` extractors working, and the signing key ([12](12-security-hardening.md)) uses the same state. Log once at startup when email is off [BE]
- [x] 0.5 h · Set a 30 s send timeout — `SmtpClientBuilder` defaults to one hour, so an unresponsive SMTP host holds the request that long [BE]
- [x] 2 h · `SMTP_TLS = starttls (default) | implicit | none` — `implicit_tls(false)` is hard-coded, and `connect()` then refuses a server without STARTTLS, such as a local Mailpit; `none` uses `connect_plain()` and is refused at startup while a password is set. `SMTP_USERNAME` and `SMTP_PASSWORD` become optional [BE]
- [x] 1 h · Send mail nobody waits for from a background task after the commit — the reset code first; the sign-up's verification code stays inline, because the user is waiting for it [BE]
- [x] 0.5 h · Mailpit and `SMTP_TLS` steps in `run-deploy/local.md`
- [ ] 2 h · After a password change or a confirmed email change (`account_management.rs`), mail a notice from a background task to the account's address — for an email change, the old one — so the owner learns of a change they didn't make [BE]
- [ ] 1 h · Migration: a one-row `email_settings` table — host, port, TLS mode, username, the password sealed with `Sealer` under a context of its own, the sender's address and name [DB]
- [ ] 3 h · The `Mailer` in `AppState` becomes replaceable while the server runs — one `Arc<RwLock<…>>` its clones share, as `Contact` does — built from the app's settings when they are set, else from the `SMTP_*` settings [BE]
- [ ] 3 h · `GET`, `PUT` and `DELETE /api/v1/email/settings`, admin only: the settings in effect and where they come from (`app`, `server` or `null`), the password answered only as `password_set`; a `PUT` passes the start-up settings' checks — `none` refused while a password is set — and replaces the `Mailer` [BE]
- [ ] 1.5 h · `POST /api/v1/email/test_mails`, admin only, at most one a minute: a test mail to the calling admin's own address, sent inline so the answer says whether it went out — an exception to the background-mail rule in `ARCHITECTURE.md`; a failure answers a key for what failed: connecting, TLS or the login [BE]
- [ ] 0.5 h · Texts for the settings screen, its errors and the test mail, English and German [BE]
- [ ] 4 h · Email settings under Manage: the settings in effect and where they come from; set, change or remove the app's; send a test mail [FE]
- [ ] 0.5 h · Check by hand with Mailpit: settings set in the app send a test mail and survive a restart; removing them brings back the `SMTP_*` settings
