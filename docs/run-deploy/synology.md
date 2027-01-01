# Synology

## Commands
| Key | Command |
|---|---|
| `user` | `id PASTE_DSM_USER` |
| `graphics` | `ls -ln /dev/dri` |
| `serve` | `sudo tailscale serve --bg 8080` |
| `update` | `cd /volume1/docker/bookserver && sudo docker compose pull && sudo docker compose up -d` |

## compose.yaml
```yaml
services:
  bookserver:
    image: ghcr.io/hendrikdoludda/bookserver:latest
    container_name: bookserver
    restart: unless-stopped
    user: "PASTE_UID:PASTE_GID"
    group_add:
      - "PASTE_GRAPHICS_GROUP"
    devices:
      - /dev/dri:/dev/dri
    ports:
      - "127.0.0.1:8080:8080"
    environment:
      SCAN_THREADS: "1"
    volumes:
      - /volume1/docker/bookserver/data:/data
      - /volume1/PASTE_MOVIES_FOLDER:/media/movies
      - /volume1/PASTE_SHOWS_FOLDER:/media/shows
```

## Run
1. Install Container Manager from the Package Center; it needs DSM 7.2 and, for this image, an Intel or AMD processor.
2. Turn on SSH in DSM under Control Panel → Terminal & SNMP, and sign in from a computer as an admin: `ssh PASTE_ADMIN@PASTE_NAS_ADDRESS`. Turn it off again after the last step.
3. Look up the numbers of the DSM user the server runs as — [`user`](#commands): `uid` is `PASTE_UID`, `gid` is `PASTE_GID`. Under Control Panel → Shared Folder this user needs read and write access to `docker` and to each films folder; read alone is enough for a folder without uploads.
4. Look up the group of the graphics chip — [`graphics`](#commands): the fourth column of `renderD128` is `PASTE_GRAPHICS_GROUP`, often 937. Without that file the NAS has no chip to use: leave out `group_add` and `devices` with their lines. Never open it to everyone with `chmod 777`, as some guides do.
5. In File Station, signed in as the user of step 3, create `bookserver` in the shared folder `docker`, and `data` in it. The database, covers and backups go there.
6. In Container Manager → Project, create a project named `bookserver` at `/docker/bookserver` from the [compose.yaml](#composeyaml) above, every `PASTE_…` replaced; add a line under `volumes` for each further folder.
7. Read the setup code in the container's log. A moment after the start the log also says what converts pictures: `VAAPI` is the graphics chip, `the processor alone` means it can't be used.
8. Install Tailscale by hand from [its packages](https://pkgs.tailscale.com/stable/), where Find my model names the file — it no longer supports the one in the Package Center — sign in, and turn on MagicDNS and HTTPS Certificates as in [tailscale.md](tailscale.md). Then let it answer HTTPS for the server — [`serve`](#commands). The port itself stays closed to the network.
9. Sign up the first account in the app at the address `serve` printed, and add the folders under Manage → Folders by their paths in the container: `/media/movies`, `/media/shows`.
10. With 2 GB of memory, set one conversion at a time under Manage → Conversion.
11. Update to a new release — [`update`](#commands).
