# Public

## Commands
| Key | Command |
|---|---|
| `certbot-mac` | `brew install certbot` |
| `certbot-linux` | `sudo apt install certbot` |
| `certificate` | `sudo certbot certonly --standalone -d PASTE_DOMAIN --deploy-hook "install -d -o $USER -m 700 $HOME/bookserver-tls && install -o $USER -m 600 \"\$RENEWED_LINEAGE/fullchain.pem\" $HOME/bookserver-tls/cert.pem && install -o $USER -m 600 \"\$RENEWED_LINEAGE/privkey.pem\" $HOME/bookserver-tls/key.pem"` |
| `lan-ip-mac` | `ipconfig getifaddr en0` |
| `lan-ip-linux` | `hostname -I` |
| `renew-mac` | `sudo sh -c "crontab -l > /var/root/crontab.new 2>/dev/null; echo '17 3 * * * $(command -v certbot) renew --quiet' >> /var/root/crontab.new && crontab /var/root/crontab.new && rm /var/root/crontab.new"` |
| `run` | `BIND_ADDRESS=0.0.0.0 TLS_CERT_FILE=$HOME/bookserver-tls/cert.pem TLS_KEY_FILE=$HOME/bookserver-tls/key.pem cargo run` |

## Run
1. Check that the connection has its own public IPv4 address: the router's WAN or Internet address is the one a "what is my IP" site shows. Behind CGNAT or DS-Lite — a WAN address in `100.64.0.0/10`, `10.`, `192.168.`, or none but IPv6 — no forwarded port can be reached; stay on [Tailscale](tailscale.md).
2. Give the server's computer a fixed address on the LAN: a DHCP reservation in the router.
3. Point a name at the public address: a domain's `A` record, or a dynamic-DNS name. A router's Dynamic DNS setting keeps it current when the address changes.
4. On the router, forward TCP port 443 to the server's LAN address, port 8080 (its `PORT`), and TCP port 80 to the same address, port 80, for the certificate.
5. Install certbot — [`certbot-mac`](#commands) or [`certbot-linux`](#commands).
6. Get the certificate — [`certificate`](#commands), with `PASTE_DOMAIN` the name. Let's Encrypt checks the name through port 80; certbot keeps the files readable by root only, so its deploy hook copies them into `~/bookserver-tls`, readable by you, now and at every renewal.
7. On Linux, the certbot package renews by itself. On macOS, add the renewal to root's crontab, once — [`renew-mac`](#commands). The server reads the files again once a day.
8. If Tailscale served the server, turn that off — [`serve-off`](tailscale.md#commands): it forwards plain HTTP, and the server now answers HTTPS only.
9. Start the server — [`run`](#commands). The downloaded server takes the same settings before `./bookserver`; in Docker, see [`run-https`](docker.md#commands) with `PASTE_CERT_FOLDER` as `~/bookserver-tls`. The log says `Starting server on https://0.0.0.0:8080`. If macOS asks whether to accept incoming connections, allow them.
10. Find the server's LAN address, the one step 2 reserved — [`lan-ip-mac`](#commands) (`en0` is the Mac's first network port; try `en1` if it prints nothing) or [`lan-ip-linux`](#commands) (its first address).
11. In the app, the server address is `https://PASTE_DOMAIN`, and the local address `https://` followed by that LAN address, `:` and the server's `PORT` — such as `https://192.168.1.20:8080`. At home the app connects to the local one, checked against the domain's certificate; without it, home works only if the router reaches its own public address (NAT loopback).
