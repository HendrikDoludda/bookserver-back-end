# Offline download — checks

Start the server — [`run`](run-deploy/local.md#commands) — and the app on this Mac —
[`run-macos`](../../bookserver-front-end/docs/run-deploy/local.md#commands) in the app's folder —
signed in as yourself. "The server stopped" means Ctrl+C in the server's terminal. The Mac keeps
its downloads in `~/Library/Containers/com.hendrikdoludda.bookserver/Data/Library/Application Support/com.hendrikdoludda.bookserver/downloads/`
(Finder → Go → Go to Folder…). The phone checks need the app on the Android phone, signed in to
this server through Tailscale ([tailscale.md](run-deploy/tailscale.md)).

## Downloading — the Mac, the server running

- [ ] BookserverTest → right-click A throne stolen → Download: "Download 3 books?" with their size in all; Cancel downloads nothing. Download: the card's top left shows a filling ring; inside the series a waiting volume shows a clock, the running one a filling ring, a downloaded one a tick over a line
- [ ] goodforyou → Download, and while its ring fills, its menu → Cancel download: the mark goes, and the downloads folder holds nothing of it. Download it again and let it finish
- [ ] Download Moth Patrol (CBZ), Picture Book (image folder) and The Lantern Keepers, Volume 1 (EPUB, from its own card inside the series): each ends with the tick over a line, and its menu offers Delete download in place of Download
- [ ] Home → Downloads: A throne stolen, goodforyou, Moth Patrol, Picture Book and The Lantern Keepers in that order, with their covers; a series opens to its downloaded books, Volume 1 first

## Reading with the server stopped — the Mac

- [ ] Stop the server and press Reload on the home grid: "Can't reach the server. Check the address and your connection." with Reload under it, and the Downloads card alone below; Downloads opens with no sidebar button
- [ ] From Downloads, each opens and turns its pages: A throne stolen, Volume 1 (PDF) as sharp as from the server, its zoom steps working; goodforyou (fixed-layout EPUB) with its photos and text in place; The Lantern Keepers, Volume 1; Moth Patrol, Volume 1; Picture Book, read to page 12
- [ ] Quit the app (⌘Q) and start it again, the server still stopped: the same home grid with the Downloads card, and Picture Book opens at page 12
- [ ] Start the server again — [`run`](run-deploy/local.md#commands) — and press Reload: the libraries show, and Continue reading holds Picture Book; on the phone it opens at page 12

## A place read offline — the phone and the Mac

Download A throne stolen on the phone first.

- [ ] Newer wins: on the Mac, read A throne stolen, Volume 2 to page 10. Then on the phone, in airplane mode, read Volume 2 to page 20. Airplane mode off, Reload on the phone's home grid: on the Mac, Volume 2 opens at page 20
- [ ] Older loses: on the phone, in airplane mode, read Volume 3 to page 30. Then on the Mac read Volume 3 to page 40. Airplane mode off, Reload on the phone: Volume 3 opens at page 40 on the phone as well
- [ ] On the phone, download goodforyou, Moth Patrol, Picture Book and The Lantern Keepers, Volume 1; turn on airplane mode, close the app and start it again: the offline home grid with the Downloads card, and all five read as on the Mac

## Deleting — the Mac

- [ ] Downloads → A throne stolen's menu → Delete download: "Delete 3 downloaded books?" over "Only the copies on this device go; the server keeps the books." Cancel keeps them; Delete takes the series out of Downloads and its folders out of the downloads folder
- [ ] Inside Moth Patrol, Volume 1's menu → Delete download: gone at once, without a question; Volume 2 stays

## Signing out and changing the server — the Mac

- [ ] With books downloaded, the user menu → Sign out: "Sign out and delete … downloads?" with the number, over "Downloads belong to the account signed in, so signing out deletes them from this device." Cancel: still signed in, nothing deleted. Sign out: the login screen, and your account's folder is gone; signed in again, Downloads is empty
- [ ] Download Moth Patrol, Volume 1, then Settings → turn two-factor authentication off (set it up first if it is off): the login screen says "Two-factor authentication is off. Sign in again.", and the book is still in the downloads folder
- [ ] On that login screen, Change server: "Change the server and delete 1 download?" with its explanation; Cancel stays on the login screen
- [ ] Signed in as another account, if you have one: Downloads is empty and Moth Patrol has no mark, and its Sign out asks nothing. Signed in as yourself again: Moth Patrol, Volume 1 is back in Downloads
- [ ] Turn two-factor on and off again, then Change server → Change server: the server screen, and this server's folder is gone from the downloads folder

## In German

- [ ] Settings → Language → Deutsch: Download, Cancel download and Delete download in the menus, the Downloads card and its screen, and the questions before downloading a series, deleting, signing out and changing the server read naturally, with "du"
