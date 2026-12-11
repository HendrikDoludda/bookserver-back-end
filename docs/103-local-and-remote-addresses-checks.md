# 103 · Local and remote addresses — checks

In the app, never with curl. The server runs at home as [public](run-deploy/public.md) sets it up:
HTTPS with the domain's certificate, its port forwarded. The app runs from this tree on the phone
and on the Mac. For the server address, use the domain; for the local address, the server's LAN
address and `PORT` ([public](run-deploy/public.md) steps 10–11). Start with no books downloaded:
changing the public address deletes them.

- [ ] On the phone, at home on Wi-Fi: Login → Change server. Type the server address and, as the local address, another device on your network with an HTTPS page of its own, such as the router's (`https://` and its address), then Connect. The local field says another device answers there. If the login screen follows instead, nothing answered with HTTPS there: Change server, and try another device.
- [ ] Then type the server's own local address and Connect. On an iPhone, a "Local Network" question gives the app's reason; allow it. The login screen follows; sign in.
- [ ] Still at home: Settings → Server marks "Local address" as **In use**, with a lock, and tapping that row opens nothing. Sign out and back in: the server's log line `event="sessions_ended"` names the phone's LAN address as `client`.
- [ ] Wi-Fi off, on mobile data: close the app and open it again. Covers and pages load at once, with no wait, and Settings marks "Server address" as **In use**, while "Local address" opens to change.
- [ ] Wi-Fi back on at home: send the app to the background and bring it back. Within a few seconds, Settings marks the local address in use again.
- [ ] At home, with the local address in use: Settings → Server address. The dialog says changing it signs you out. Type a different name, such as `other.` followed by the domain, and press "Sign out and change". The login screen says the server address changed. Then Change server, and set both addresses back.
- [ ] The same on the Mac, at home: connect with both addresses (macOS may ask about the local network too), and Settings marks the local address in use.
