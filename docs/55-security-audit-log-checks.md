# Security audit log — checks

Stop your server and start it with the admin page, its log also written to
`~/bookserver-audit.log` without colours — colour codes would hide `event=` from a search; it
rebuilds:

`NO_COLOR=1 ADMIN_WEB_DIR=../bookserver-front-end/build/web cargo run 2>&1 | tee ~/bookserver-audit.log`

The page is the one [52's checks](52-packaging-and-deployment-checks.md) build. You need T, the
throwaway member account from 110's checks, and the Android emulator. Each event writes one line
from `bookserver_backend::routes::audit`, ending in `client=127.0.0.1`. To tell the ids apart:

`sqlite3 "$HOME/Library/Application Support/com.hendrikdoludda.bookserver/app_data.sqlite" "SELECT id, username FROM users"`

- [ ] On the emulator's sign-in screen, T's name with the password `Tr0ub4dor-guess`: one `WARN` line `A login failed event="login_failed" user_id=<T> step="password"`
- [ ] The name `nobody-here`, any password: the same line without `user_id`
- [ ] T signs in: no line. Settings → Account → Change password: one line `event="password_changed" user_id=<T> sessions_ended="others"`
- [ ] In a browser, http://localhost:8080/admin/, sign in as you. In the Mac app, Settings → Account → Signed-in devices: Sign out beside the browser's row, and Sign out in the question: one line `event="sessions_ended" reason="signed_out_device" user_id=<you> session_id=…`
- [ ] Sign in again in the browser, then Sign out in the account menu at the top right: one line `event="sessions_ended" reason="logout" user_id=<you>`
- [ ] Mac app, Manage → Users, T's menu → Reset password, then Done: no line. On the emulator T signs out, then "Forgot your password?", T's address, "I have a code", the code and a new password: one line `event="password_reset" user_id=<T> sessions_ended="all"`
- [ ] T signs in, turns two-factor on (Settings → Account), signs out, and signs in with `000000` as the code from the app: one `WARN` line `event="login_failed" user_id=<T> step="code"`. Then T signs in with the right code
- [ ] Mac app, T's menu → Turn two-factor off → Turn off: one line `event="two_factor_removed" admin_id=<you> user_id=<T> was_on=true sessions_ended="all"`
- [ ] T's menu → Disable account → Disable: one line `event="account_disabled" admin_id=<you> user_id=<T> sessions_ended="all"`. Enabling T again writes no line
- [ ] Last, as it can't be undone, and signing T up again then needs an invite, which the app makes only once 54 reaches it — T's menu → Delete account → Delete: one line `event="account_deleted" admin_id=<you> user_id=<T> sessions_ended="all"`
- [ ] `grep -cE 'Tr0ub4dor-guess|nobody-here' ~/bookserver-audit.log` prints 0: the typed password and name are nowhere in the log
- [ ] `grep -cF "$(sed -n 's/^token_signing_key = "\(.*\)"$/\1/p' "$HOME/Library/Application Support/com.hendrikdoludda.bookserver/secrets.toml")" ~/bookserver-audit.log` prints 0: nor is the signing key

Afterwards, Ctrl-C stops the server, and `rm ~/bookserver-audit.log` deletes the log.
