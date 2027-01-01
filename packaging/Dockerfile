# Made from the release's linux-x64 download, unpacked, as the build context:
# docker build --platform linux/amd64 -f packaging/Dockerfile <unpacked folder>
# Trixie's glibc 2.41 is newer than the 2.35 of the ubuntu-22.04 runner the binary is built on.
FROM debian:trixie-slim

# The online sources' HTTPS certificates are checked against the system's store; ffmpeg and its
# ffprobe convert and read the videos. Intel's free driver encodes on a Gemini Lake chip only with
# firmware its host may not load, so the non-free one, under the MIT licence, is installed.
RUN sed -i 's/^Components: main$/Components: main non-free/' /etc/apt/sources.list.d/debian.sources \
    && apt-get update \
    && apt-get install --yes --no-install-recommends \
        ca-certificates ffmpeg intel-media-va-driver-non-free \
    && rm -rf /var/lib/apt/lists/*

# UID 1000 is the first user on most Linux hosts, so a books folder of theirs can take uploads.
RUN groupadd --gid 1000 bookserver \
    && useradd --uid 1000 --gid bookserver --no-create-home --shell /usr/sbin/nologin bookserver \
    && mkdir /data \
    && chown bookserver:bookserver /data

COPY . /opt/bookserver/

ENV DATA_DIR=/data
# A published port reaches the container's network interface, not its 127.0.0.1.
ENV BIND_ADDRESS=0.0.0.0
VOLUME /data
EXPOSE 8080
USER bookserver
# Exec form: the server is the container's first process, so `docker stop`'s SIGTERM reaches it.
ENTRYPOINT ["/opt/bookserver/bookserver"]
