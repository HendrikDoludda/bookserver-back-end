# Project state

Released: the server as `v0.1.15` and the app as preview builds, both on GitHub.

## Server

Every endpoint except the health check, the server's version, the auth routes and the translation
catalog needs a logged-in user.

- **Downloads** for macOS (Intel and Apple Silicon), Windows and Linux on the Releases page, with PDFium, the admin web page and a `README.txt` on starting it; everything the server writes lies in one data folder.
- **Safe upgrades**: the database is backed up before a new version migrates it, and the server refuses a database newer than it knows.
- **HTTPS** in the server from a certificate's files (`TLS_CERT_FILE`, `TLS_KEY_FILE`), a renewed one swapped in without a restart, or through `tailscale serve`; `BIND_ADDRESS` and `PORT` choose where it listens.
- **Public hosting** through a forwarded port ([public.md](run-deploy/public.md)): HTTPS only, sign-up by an admin's invite unless an admin opens it to everyone, and the auth routes limited per client address.
- **Version check** (`GET /api/v1/server`): the API versions the server serves, so an app too old or too new for it says which one to update.
- **Book folders** (`/api/v1/directories`, admin only): adding a folder, with a library of its own or none, scans it; removing one takes its books out of the catalog and leaves the files.
- **Folders not scanned** (admin only): a folder added with scanning off holds another server's media: uploads take video, subtitle, artwork and nfo files into it, and it is never scanned or watched.
- **Uploads** (admin only): files sent into a folder of an added directory, missing folders made, several at once; before anything is written, each name is previewed as the scan will read it.
- **Scanning** in the background, one scan at a time (`POST /api/v1/scan`, `POST /api/v1/directories/{id}/scan`, `GET /api/v1/scan/status`, admin only): PDF, EPUB, CBZ and image-folder books become book and series rows, with volume, decimal chapter and page from the file names — run-together names split, titles matched regardless of case or accent encoding — and one cover each, PDFs only with the PDFium library. A book's authors and description come from its file where it names them. Only changed files are read again, a moved or renamed file keeps its row, a deleted one leaves the catalog — never while its folder is unavailable — and a share that stops answering is given up on after 2 minutes.
- **Scan report**: what couldn't be read, each step's time, the bytes read and the slowest books.
- **Watching**: a change in an added folder is scanned by itself, about 10 seconds after the last one; a drive plugged back in is watched and scanned again.
- **Streaming** a book file with HTTP range requests (`GET /api/v1/books/{id}/file`) — only a file that lies inside its folder — and the pages of CBZ and image-folder books one by one (`GET /api/v1/books/{id}/pages…`).
- **Audiobooks**: one audio file or a folder of tracks — M4B, M4A, MP3, AAC, FLAC, Ogg, Opus, WAV, AIFF — is a book, with its title, authors, narrator, length and chapters from its tags and its cover from its folder or file; streamed as it is, track by track.
- **Browsing**: the libraries, a library's series and a series' books (`/api/v1/libraries…`, `/api/v1/series/{id}/books`), sorted by name, recently added, last modified, release year, number of books or score, either way, filtered by finished, tag or author, and paged; one book's details, the next book in its series, the book to continue in a series, and covers (`GET /api/v1/covers/{kind}/{id}`).
- **Search** (`GET /api/v1/search`): series and books by their names, titles, authors, tags and numbers.
- **Read state**: each user's place in every book and whether they finished it, the books they are in the middle of, and progress made offline taken in by its time.
- **Plan to read**: each user's list of the series they mean to read next.
- **Scores**: each user's own score for a series, 1 to 10, and the average of everyone's with how many scored.
- **Reading modes**: each user's right to left, left to right or continuous scroll, kept per series or per library; a manga library reads right to left from the start, otherwise the direction a `ComicInfo.xml` states, else continuous for a PDF and left to right for the rest.
- **Watch together**: rooms in which members watch one movie or episode, each from their own media-server sign-in, joined by a code; anyone plays, pauses or seeks, and after a play or a seek the room waits for everyone.
- **Online details** (admin only): descriptions, covers, tags, release years and authors from AniList, MangaDex, MangaUpdates, Open Library, Wikidata, Metron and Comic Vine — the last two with the admin's own key — per series or in a bulk pass, with a provider chosen per library and per lookup.
- **Volume descriptions**: a book without one of its own takes its volume's from its series' match, else from Wikidata found through the match's id, else from Open Library by its series' name and volume number.
- **Sensitive flag** (admin only): a sensitive library or series never goes online.
- **Hand-edited details** (admin only): a book's display title, authors, description, tags and numbers, and a series' details; a field typed by hand is never overwritten by a scan or a match.
- **Chapters and checkpoints** (admin only): a book's chapters typed in by hand, and the places in a series' volumes where its arcs and sub-arcs start.
- **Library and series management** (admin only): creating, editing and deleting libraries and choosing their series; editing series, merging one into another, and deleting one without books; choosing the cover a series or a library shows.
- **Sign-up** with email verification: the first account needs the setup code from the server's start log and becomes the admin; without email set up, an address counts as verified at once; an account left unverified for 48 hours frees its name and address.
- **Login and sessions** with username or email: a 15-minute session token and a rotating 30-day refresh token; repeated wrong passwords are throttled; each user sees the devices they are signed in on and signs any of them out.
- **Two-factor auth** with an authenticator app: ten single-use recovery codes that can be renewed, and a lock on wrong codes.
- **Password reset** by emailed code: it also confirms the email address and ends every session.
- **Account changes**: the password (the other sessions end), the username, and the email — confirmed by a code sent to the new address, or at once without email.
- **Email**: the codes and the notices after a password or email change, through the SMTP server an admin sets in the app, else the `SMTP_*` settings; a test mail checks them.
- **Language setting** per user: one of the languages the server offers; the mails are written in it, else in the default language, English.
- **Translation catalog** in English and German: the apps' texts by namespace, English wherever a language lacks one, sent with an ETag; admins add languages and write their texts in the app.
- **User management** (admin only): every account and its role, marking an email verified, disabling and deleting an account, handing out a reset code and turning two-factor off; the last admin stays an admin.
- **Security log**: failed logins, password changes and ended sessions written to the server log, never a secret.
- **Admin web page** at `/admin`: the app's sign-in and Manage screens in a browser.
- **Health check** (`GET /health`).

## App

- **Downloads** for macOS, Windows and Linux as unsigned preview builds on the app repo's Releases page.
- **Connecting** to a server by its address, and if wanted its local address too, used by itself at home; the login kept in the system's secure storage and the session renewed by itself.
- **Account screens**: login with username or email, the two-factor code or a recovery code, sign-up with the setup code or an invite, email verification, password reset and sign-out.
- **Settings**: the language, the server's addresses, the account's password, username and email, the devices signed in, two-factor auth with a QR code and recovery codes, and on phones and tablets a left- or right-handed layout.
- **Look**: light and dark, with a cyan or an orange highlight.
- **Browsing** the libraries, a library's series and a series' books as grids of covers, with their counts, how many a library lists, sort and filter controls — Last modified among them — and an A–Z bar; a play button on a series' card opens the book to continue; Continue reading, Downloads and Plan to read beside the libraries.
- **Series screen**: the cover beside its details, description, authors, tags and scores, and its checkpoints in story order.
- **Search** across series and books.
- **Book info**: its file's name, format and size, its length, and its volume's description.
- **Readers** for PDF, flowing and fixed-layout EPUB in the book's own style, CBZ and image folders, with two-page spreads and the next volume offered at the end.
- **Reader controls** in a bar that hides while reading: the reading mode per series or per library, zoom, the font size of flowing EPUBs, the book's table of contents and its chapters.
- **Offline download**: whole books kept on the device to read or play without a connection; a broken-off download goes on where it stopped, also after the app restarts.
- **Video from Plex, Jellyfin and Emby**: signed in from Settings, their movie and show libraries beside the books, sorted, filtered and with Plex's collections; show and movie pages with cast and reviews; a player with audio and subtitle tracks, chapters, quality, skip intro and credits, and the next episode; a play button on movie and show cards resumes where the user left off.
- **Audiobooks**: a player with chapters, speed, a sleep timer, a mini player under the books, the system's Now Playing and lock-screen controls, the place saved on the server, and the next volume at the end.
- **Watch together**: a room started from a movie's or an episode's page and joined from Home with its code; every player keeps to the room's place.
- **Manage screen** (admins only): folders, libraries and series, uploads, hand-edited details, online lookups and their keys, merging series, chapters, checkpoints, users and invites, scans, email settings and languages.
- **Version check**: says "Update the server" or "Update the app" when the two don't fit.
- **Languages**: English and German from the server's catalog, kept on the device and re-checked by its ETag; English built in for a start without the server.

Next milestone: 1.0 — Docker checked, the logo, and the Windows and iOS app builds — see the [checklist](build-checklist.md).
