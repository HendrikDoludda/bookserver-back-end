# Packaging & deployment — checks

Build the admin page as the app's [web deploy steps](../../bookserver-front-end/docs/run-deploy/web.md)
1–2 say. Then, in this folder, make a test certificate for `localhost` — the `openssl` line in
[commands.md](commands.md) — stop your server, and start it with the page and the certificate;
it rebuilds with the new listener:

`ADMIN_WEB_DIR=../bookserver-front-end/build/web TLS_CERT_FILE=$HOME/bookserver-tls/cert.pem TLS_KEY_FILE=$HOME/bookserver-tls/key.pem cargo run`

- [ ] The start log says `Starting server on https://127.0.0.1:8080`
- [ ] https://localhost:8080/admin/ in a browser: a warning that the certificate isn't trusted (it is self-signed); accept it, and the admin page opens and signs in
- [ ] http://localhost:8080/admin/ shows no page: the browser says the connection was closed or reset
- [ ] Ctrl-C in the server's terminal: the log says `Stopping: requests under way get up to 8 seconds to finish`, then `Server stopped`, and the prompt is back at once
- [ ] Start it again with [`run`](run-deploy/local.md#commands), without the certificate: the log says `Starting server on http://127.0.0.1:8080`, and the app on this Mac works as before

Afterwards, `rm -r ~/bookserver-tls` deletes the test certificate.
