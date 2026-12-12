# syntax=docker/dockerfile:1.7
#
# Headless Xvfb + openbox + xterm/glxgears test target running RustDesk 1.5.5.

ARG DEBIAN_SUITE=trixie
ARG RUSTDESK_VERSION=1.5.5

FROM debian:${DEBIAN_SUITE}-slim
ARG RUSTDESK_VERSION

RUN set -eux; \
    export DEBIAN_FRONTEND=noninteractive; \
    apt-get update; \
    apt-get install -y --no-install-recommends \
      ca-certificates curl tini procps python3 dbus-x11 \
      xvfb xauth openbox xterm x11-apps x11-xserver-utils \
      mesa-utils libgl1 libglx-mesa0 libgl1-mesa-dri libegl1 libgles2 libdrm2 \
      libayatana-appindicator3-1 fonts-dejavu-core fonts-nanum; \
    curl -fsSL -o /tmp/rustdesk.deb \
      "https://github.com/rustdesk/rustdesk/releases/download/${RUSTDESK_VERSION}/rustdesk-${RUSTDESK_VERSION}-x86_64.deb"; \
    apt-get install -y --no-install-recommends /tmp/rustdesk.deb; \
    rm -f /tmp/rustdesk.deb; \
    rm -rf /var/lib/apt/lists/*; \
    mkdir -p /tmp/.X11-unix; \
    chmod 1777 /tmp/.X11-unix; \
    useradd --create-home --uid 10001 --shell /bin/bash rustdesk; \
    mkdir -p /home/rustdesk/Downloads /home/rustdesk/.config/rustdesk; \
    printf 'Hello from rustdesk test container!\n' > /home/rustdesk/Downloads/hello.txt; \
    chown -R rustdesk:rustdesk /home/rustdesk

# In a container without systemd-logind, RustDesk's platform::linux::is_prelogin()
# otherwise runs `getent passwd ""` and returns true, blocking start_ipc to
# `rustdesk --cm` and breaking file transfer.
RUN touch /.flatpak-info

COPY entrypoint.sh /usr/local/bin/entrypoint.sh
RUN chmod 755 /usr/local/bin/entrypoint.sh

WORKDIR /home/rustdesk
ENV HOME=/home/rustdesk LANG=C.utf8 LC_ALL=C.utf8
EXPOSE 21118
ENTRYPOINT ["/usr/bin/tini", "--"]
CMD ["/usr/local/bin/entrypoint.sh"]
