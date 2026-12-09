# Email & notifications

State: blocked

**Blocked:** the notices' hand check waits for [101](101-account-changes-in-app.md)'s screens; the checks file's Mailpit checks can be done meanwhile.

One sender that every email goes through: the verification, password-reset and email-change
codes, and the notices after a password or email change. Plain-text bodies; the `SMTP_*` environment variables configure it, or an admin in the
app, whose settings win; without either, email is off.

## Build
- [x] 1 h · Fix the recipient: `.to(vec![username, email])` turns the username into a second recipient address, so every verification and reset mail gets a bogus extra recipient that the SMTP server may reject — pass the name/address pair `.to((username, email))` [BE]
- [x] 3 h · Load the email config once at startup into an `AppState` router state next to `Arc<Database>`, as `enum Mailer { Smtp(…), Disabled, Capture(…) }` — `Capture` exists only in tests and records the outgoing mail; an enum because an `async fn` in a trait can't be called through `dyn`. `FromRef` impls keep the existing `State<Arc<Database>>` extractors working, and the signing key ([12](12-security-hardening.md)) uses the same state. Log once at startup when email is off [BE]
- [x] 0.5 h · Set a 30 s send timeout — `SmtpClientBuilder` defaults to one hour, so an unresponsive SMTP host holds the request that long [BE]
- [x] 2 h · `SMTP_TLS = starttls (default) | implicit | none` — `implicit_tls(false)` is hard-coded, and `connect()` then refuses a server without STARTTLS, such as a local Mailpit; `none` uses `connect_plain()` and is refused at startup while a password is set. `SMTP_USERNAME` and `SMTP_PASSWORD` become optional [BE]
- [x] 1 h · Send mail nobody waits for from a background task after the commit — the reset code first; the sign-up's verification code stays inline, because the user is waiting for it [BE]
- [x] 0.5 h · Mailpit and `SMTP_TLS` steps in `run-deploy/local.md`
- [x] 2 h · After a password change or a confirmed email change (`account_management.rs`), mail a notice from a background task to the account's address — for an email change, the old one, naming the new address — so the owner learns of a change they didn't make; none after a password reset, whose code went to that mailbox already [BE]
- [x] 1 h · Migration `0027_email_settings`: one row — host, port, TLS mode, username and the password sealed with `Sealer` under a context of its own (both or neither), the sender's address and name — read and written by `db_email_settings.rs` [DB]
- [x] 3 h · `MailSettings` in `AppState`: the start-up `Mailer` and the app's settings, shared by its clones as `Contact` is; every `State<Mailer>` gets the app's, else the start-up one; a stored password that doesn't open at start is logged and leaves the start-up settings in effect [BE]
- [x] 3 h · `GET`, `PUT` and `DELETE /api/v1/email/settings`, admin only: the settings in effect and where they come from (`app`, `server` or `null`), the password only as `password_set`, and `app_unreadable`; a `PUT` checks each field — the sender address as `check_email` does, no login without TLS — with a key per refusal, keeps the stored password when it leaves it out, and replaces the mailer [BE]
- [x] 1.5 h · `POST /api/v1/email/test_mails`, admin only: a test mail to the calling admin's own address in their language, sent inline and capped at 30 s, so the answer says whether it went out — an exception to the background-mail rule in `ARCHITECTURE.md`; a failure answers a key for what failed: connecting, TLS, the login or sending [BE]
- [x] 0.5 h · Texts for the settings screen, its errors and the test mail, English and German [BE]
- [x] 1.5 h · `ManageApi`: the email settings — read, set, removed — and the test mail, which waits past the server's 30 s [FE]
- [x] 4 h · Email settings under Manage: where the settings in effect come from; every field, the login following the address until edited, an empty password keeping the stored one; Save keeps the screen open for Send test mail; Remove after a question [FE]
- [x] 1.5 h · The test mail's limit: three at once, then one a minute, shared by the whole server; a 429 `test_mail_too_soon` with `Retry-After` past it [BE]
- [x] 0.25 h · `ManageApi`'s comment on the test mail's limit, and `en.json` refreshed for its new text [FE]
- [ ] 0.5 h · Check by hand with Mailpit: settings set in the app send a test mail and survive a restart; removing them brings back the `SMTP_*` settings
- [ ] 0.25 h · Check by hand with Mailpit: the notices after a password change and an email change — waits for [101](101-account-changes-in-app.md)'s screens
