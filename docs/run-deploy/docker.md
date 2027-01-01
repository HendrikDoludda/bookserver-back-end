# Docker

## Commands
| Key | Command |
|---|---|
| `run` | `docker run -d --name bookserver --restart unless-stopped -p 127.0.0.1:8080:8080 -v bookserver-data:/data -v PASTE_BOOKS_FOLDER:/books ghcr.io/hendrikdoludda/bookserver:latest` |
| `run-https` | `docker run -d --name bookserver --restart unless-stopped -p 8080:8080 -e TLS_CERT_FILE=/certs/PASTE_CERT_FILE -e TLS_KEY_FILE=/certs/PASTE_KEY_FILE -v PASTE_CERT_FOLDER:/certs:ro -v bookserver-data:/data -v PASTE_BOOKS_FOLDER:/books ghcr.io/hendrikdoludda/bookserver:latest` |
| `logs` | `docker logs bookserver` |
| `stop` | `docker stop bookserver` |
| `start` | `docker start bookserver` |
| `remove` | `docker rm bookserver` |
| `pull` | `docker pull ghcr.io/hendrikdoludda/bookserver:latest` |
| `build` | `docker build --platform linux/amd64 -f packaging/Dockerfile -t bookserver:local PASTE_UNPACKED_FOLDER` |

## Run
1. Install Docker. The image is for `amd64` computers: Intel or AMD; on Apple silicon Docker Desktop runs it emulated. On a Mac, Docker can't reach the graphics chip either, so to convert films run the server without it — [local.md](local.md). For a Synology, see [synology.md](synology.md).
2. Start the server — [`run`](#commands), with `PASTE_BOOKS_FOLDER` the full path of your books folder; repeat `-v <folder>:/books/<name>` for more folders. The database, covers and backups stay in the `bookserver-data` volume, so a new container keeps them.
3. Read the setup code in the log — [`logs`](#commands) — and sign up the first account in the app at `http://localhost:8080`. Every later account needs an invite from an admin, unless an admin opens sign-up to everyone.
4. Add each books folder in the app under Manage → Folders by its path in the container: `/books`, or `/books/<name>`.
5. Without a certificate the port is published on `127.0.0.1` only: plain HTTP stays on this computer. Other devices reach it through `tailscale serve` on this computer — [tailscale.md](tailscale.md). With a certificate, start it with [`run-https`](#commands) instead: `PASTE_CERT_FOLDER` holds the certificate and its key, which the container's user (UID 1000) must be able to read. The image listens on `0.0.0.0`, so the log warns about plain HTTP whenever no certificate is set; publishing on `127.0.0.1` is what keeps it on this computer. Docker Desktop and `tailscale serve` hand the server every client as one address, so sign-ins and sign-ups from all of them share one limit of ten a minute.
6. The server runs as UID 1000: uploads into a books folder, and the reports in a reports folder, need that user, or the folder's group, to be allowed to write there.
7. Stop it — [`stop`](#commands): requests under way get up to 8 s. [`start`](#commands) starts the same container again.
8. Update: [`pull`](#commands), [`stop`](#commands), [`remove`](#commands), then [`run`](#commands) as in step 2. The volume keeps the data; a version that migrates the database backs it up first.
9. Try a release's image before it is published: unpack its Linux download from the draft, build it in this repository at the release's tag — [`build`](#commands) — and run it as in step 2 with `bookserver:local` in place of the image's name.
