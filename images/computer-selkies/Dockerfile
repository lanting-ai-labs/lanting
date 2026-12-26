# syntax=docker/dockerfile:1
# Optional M7 desktop-streaming image: Xvfb + GTK4 cairo + Selkies 2.3.1.
# Selkies is an independent MPL-2.0 process; the agent-facing computerd image
# remains separate.
FROM ubuntu:24.04

ENV DEBIAN_FRONTEND=noninteractive \
    GSK_RENDERER=cairo \
    LANG=C.UTF-8 \
    SELKIES_VERSION=2.3.1 \
    SELKIES_PORT=8080 \
    SELKIES_ENABLE_HTTPS=false

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
       ca-certificates \
       curl \
       dbus-x11 \
       fonts-dejavu-core \
       gtk-4-examples \
       libgtk-4-1 \
       python3 \
       python3-pip \
       xvfb \
    && python3 -m pip install --break-system-packages --no-cache-dir \
       "selkies==${SELKIES_VERSION}" \
    && rm -rf /var/lib/apt/lists/*

RUN groupadd --gid 1000 lanting \
    && useradd --uid 1000 --gid 1000 --create-home --shell /bin/bash lanting \
    && mkdir -p /workspace /home/lanting/.config/selkies \
    && chown -R lanting:lanting /workspace /home/lanting

WORKDIR /workspace
COPY --chown=lanting:lanting entrypoint.sh /usr/local/bin/lanting-desktop
RUN chmod 0755 /usr/local/bin/lanting-desktop
USER lanting
EXPOSE 8080

HEALTHCHECK --interval=15s --timeout=3s --retries=5 \
    CMD curl -fsS "http://127.0.0.1:${SELKIES_PORT}/healthz" >/dev/null || exit 1

ENTRYPOINT ["/usr/local/bin/lanting-desktop"]
