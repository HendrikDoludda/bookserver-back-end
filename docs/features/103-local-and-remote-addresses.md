# Local and remote addresses

State: blocked

**Blocked:** waits for [54](54-public-hosting.md)'s check from a phone on mobile data, which needs
the server's public name — there is no local address to switch to until the public one works.

At home the app reaches the server at its local address, elsewhere at its public one, switching
by itself — many routers can't reach their own public address from inside (no NAT loopback).
Users type both; every URL keeps the public address's name, so the local path's certificate is
checked against it too.

## Build
- [ ] 2 h · The address screen at first start takes the public address and, if wanted, the local one — either alone works as today's single address does, HTTPS in release builds; with both, the local one's certificate is checked against the public name [FE]
- [ ] 2 h · The session record keeps both addresses; [46](46-several-servers.md)'s record per server carries them [FE]
- [ ] 4 h · The session's HTTP client — `SessionHttpClient`'s, so pdfrx's and `ServerImage`'s too — connects to the public address at once and tries the local one beside it for up to 2 seconds (`HttpClient.connectionFactory`); once the local one answers, new connections go there, the URL keeping the public name, so TLS checks the certificate against it and another device at that address gets no request. The factory returns `SecureSocket.secure(<socket to the local address>, host: <public name>)` in a `ConnectionTask.fromSocket`: `HttpClient` adds no TLS of its own to a factory's socket. Tried again at start, on resume and after a failed connection; not on the web page [FE]
- [ ] 2.5 h · Settings shows both addresses, the one in use marked and locked; the other one changes — the local one freely, the public one by signing out first, as changing server on the login screen does; the public one in use changes from the login screen [FE]
- [ ] 0.25 h · `run-deploy/public.md`: find the server's local address — its LAN IP and `PORT` — for the app's local address field
- [ ] 0.5 h · Texts for the address fields, the mark and the sign-out question, English and German [BE]
- [ ] 1 h · Check by hand: at home the app moves to the local address — Settings marks it in use, the server's log shows the LAN address — and on mobile data uses the public one without waiting; on another network where a different device has the local address, the app sends it nothing; the address in use can't be edited; changing the public address signs out

## Missing information
- [ ] Does that connection checked against the public name work on Windows and Linux, as on Android, iOS and macOS? — answered by: the hand check, run on a Windows and a Linux machine
