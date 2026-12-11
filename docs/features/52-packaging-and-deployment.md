# Packaging & deployment

State: in progress

The server as a Docker image, and serving HTTPS itself from certificate files — for
[public hosting](54-public-hosting.md), and through [103](103-local-and-remote-addresses.md) for
the LAN under the same name. [85](85-downloadable-builds.md)'s data folder stays outside the
image, so updates and new containers keep it. The desktop installers are
[112](112-desktop-installers.md).

## Build
- [x] 2 h · Graceful shutdown: `SIGTERM` (Unix only) and Ctrl-C stop the server, requests in flight get up to 8 s to finish — `docker stop` kills the process 10 s after `SIGTERM` — and then the process ends, so a blocking task left on a share that stopped answering (`within`, `folder_watch.rs`) can't hold it [BE]
- [x] 3 h · Serve through `axum-server` 0.9, plain and with a certificate (feature `tls-rustls`: the certificate parsed by rustls into `RustlsConfig::from_config`, `RustlsAcceptor`), HTTP/1.1 only as before, each connection with its address (`into_make_service_with_connect_info::<SocketAddr>()`); with a certificate set, HTTPS only: no plain-HTTP listener for `tailscale serve` ([54](54-public-hosting.md)). The certificate is for the server's public name: at home the app reaches the LAN address under that name ([103](103-local-and-remote-addresses.md)), and a server without a domain stays behind `tailscale serve` [BE]
- [x] 1 h · `TLS_CERT_FILE` and `TLS_KEY_FILE`, both or neither; an unreadable or invalid one stops the start, naming the setting [BE]
- [x] 2 h · Read the certificate files again once a day and swap a renewed certificate in without a restart (`RustlsConfig::reload_from_config`); a failed reload keeps the old one and warns [BE]
- [x] 0.25 h · ARCHITECTURE.md's HTTPS rule: in the server with a certificate set, else at `tailscale serve`
- [x] 3 h · Docker image, `amd64`, from 85's `linux-x64` download: `debian:bookworm-slim` with `ca-certificates`, which the HTTPS lookups to metadata providers ([09](09-metadata-enrichment.md)) check certificates against; a non-root user; the data folder a volume (`DATA_DIR=/data`); `BIND_ADDRESS=0.0.0.0` — a published port reaches the container's network interface, not its `127.0.0.1`; an exec-form `ENTRYPOINT`, so `SIGTERM` reaches the server [BE]
- [x] 2 h · Publish the image on `ghcr.io` for each published release (`release: published`, once the draft was checked) as `<version>` and `latest`, with the workflow's own token, once it answers and stops on `SIGTERM` within 9 s; `run-deploy/docker.md`, which publishes the port on `127.0.0.1` unless a certificate is set [BE]
- [x] 0.5 h · Put `LICENSE` and 85's licence notices (`THIRD_PARTY_LICENSES.html` and PDFium's) into the Docker image [BE]
- [ ] 0.5 h · Check by hand: a self-signed certificate for `localhost`, made with `openssl`, serves the admin page at `https://localhost:PORT/admin/` after the browser's warning, and `http://` to that port shows no page
- [ ] 1 h · Check by hand: the image built from a draft release's Linux download on the work Mac starts, shows the setup code in `docker logs`, keeps its data when the container is made again, and `docker stop` ends it at once
