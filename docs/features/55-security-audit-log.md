# Security audit log

State: not started

Failed logins, password changes and ended sessions are written to the server log as structured
`tracing` events, so they can be found later. Secrets never are.

## Build
- [ ] 2.5 h · Log failed logins, password changes and resets, ended sessions, and an admin disabling or deleting an account or turning its two-factor off ([110](110-admin-account-controls.md)) as structured `tracing` events (`tracing::warn!(user_id, client, event = "login_failed", …)`) with the account's id when it exists and the client's address — never the typed name, a password, a token (plain or hashed), a verification or reset code, or the signing key [BE]
- [ ] 0.5 h · Check by hand: each of those events writes exactly one log line, and searching the log for the submitted password, a session token or the signing key finds nothing
