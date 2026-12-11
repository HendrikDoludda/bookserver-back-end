# Public hosting

State: in progress

The server reachable from the open internet through a port forwarded on the router — over HTTPS
only, with sign-up by an admin's invite, and requests limited per client address. HTTPS comes
from [52](52-packaging-and-deployment.md)'s in-server TLS tasks; a server without a certificate
keeps working on the LAN and over Tailscale as it does.

## Build
- [x] 3 h · Rate-limit `register`, `verify_email`, `verify_email/resend`, `login`, `login/totp`, `login/recovery_code`, `password_reset` and `password_reset/confirm` under `/api/v1/auth/` to 10 a minute per client — not `refresh` or `logout` — through the test mail's limit ([14](14-email-and-notifications.md)), moved into a pace both share, kept per client in `AppState`, swept every minute, and off in the tests' state. The client is the connection's address ([52](52-packaging-and-deployment.md)): an IPv6 address by its /64, an IPv4 one written as IPv6 (`::ffff:…`) as IPv4; `X-Forwarded-For` is never read, so every `tailscale serve` user counts as one client, `127.0.0.1`. The ten are shared among the eight routes, counted by the `AuthPace` extractor, each handler's first argument. Over the limit: 429 `too_many_attempts` with `Retry-After`, as login's per-account throttle answers [BE]
- [x] 2 h · Connection time limits: a connection gets 30 s for its first request and for each request's head (`first_request_timeout`, `header_read_timeout` — which also closes an idle keep-alive connection), so half-open connections can't use up the server's open files [BE]
- [x] 1 h · Migration: an `invites` table — `id`, the code's BLAKE3 hash (`UNIQUE`), `created_by` (foreign key to `users`, `ON DELETE CASCADE`), `created_at`, `expires_at` (7 days on), `used_by` (the account it signed up, `ON DELETE CASCADE`) — and the open-sign-up switch, off, in a one-row table, as email settings are stored (0027) [DB]
- [x] 1 h · The `Invite` model with its `Insert` impl; `db_invites.rs` for what the traits can't express (`used_by IS NULL`, `expires_at > now`), and `db_sign_up_settings.rs` for the switch's row [BE]
- [x] 3 h · `POST /api/v1/invites` (answers the code once: 16 characters of the setup code's alphabet, stored and looked up as its `hash_token`, as recovery codes are), `GET /invites` (the open ones, without codes) and `DELETE /invites/{id}`, for admins [BE]
- [x] 2.5 h · Sign-up takes an invite code: one sign-up per invite, within its 7 days; an unknown, used or expired code is refused with `invalid_invite`, and the code is used up in the same transaction that creates the account — and released again when that account goes because its code mail failed. With the open-sign-up switch off — the default, on the LAN too — a sign-up without an invite is refused with `invite_required`, checked before the username and the address, so a stranger learns nothing about taken ones; the first account still needs only the setup code [BE]
- [x] 1.5 h · `GET` and `PUT /api/v1/settings/sign_up` for admins: the open-sign-up switch [BE]
- [x] 0.5 h · A warning at start when `BIND_ADDRESS` isn't a loopback address and there is no certificate — plain HTTP reaches the network; in a container, publish the port on `127.0.0.1` or set a certificate — as `SMTP_TLS=none` warns [BE]
- [ ] 3 h · Invites in Manage → Users: create one — its code shown once, with a copy button — list the open ones with their expiry, revoke one [FE]
- [ ] 1.5 h · An invite code field in the sign-up form, shown once the server answers `invite_required`, as the setup code field is; with the errors for an unknown, used or expired invite [FE]
- [ ] 1 h · The open-sign-up switch in Manage → Users [FE]
- [ ] 1.5 h · `run-deploy/public.md`: turn `tailscale serve` off, forward the port on the router, point the domain or dynamic-DNS name at it, get a certificate (certbot, with a deploy hook that copies the key where the server's user can read it — certbot keeps it readable by root only) and set the certificate settings — per [52](52-packaging-and-deployment.md)
- [ ] 0.25 h · `run-deploy/tailscale.md`: Tailscale serves a server without a certificate; one with a certificate is reached through its domain ([public.md](../run-deploy/public.md))
- [ ] 0.25 h · Rewrite ARCHITECTURE.md's hosting rule ("never public port-forwarding") for a forwarded port with HTTPS
- [ ] 0.5 h · Texts for the invites, the switch, the sign-up field and their errors, English and German [BE]
- [ ] 1 h · Check by hand, from a phone on mobile data: HTTPS connects and plain HTTP doesn't; sign-up without an invite is refused, with one it works once; an expired or revoked invite is refused; repeated logins get 429 from that phone while the Mac still signs in

## Missing information
- [ ] Does the home connection have its own public IPv4 address (no CGNAT or DS-Lite), and which domain or dynamic-DNS name points at it? Compare the router's WAN address with a "what is my IP" site — answered by: you, before `run-deploy/public.md` and the hand check
