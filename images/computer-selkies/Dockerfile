# syntax=docker/dockerfile:1
# Optional M7 desktop-streaming image: Xvfb + GTK4 cairo + Selkies.
# This image is intentionally separate from the default computerd image.
FROM ubuntu:24.04

ENV DEBIAN_FRONTEND=noninteractive \
    GSK_RENDERER=cairo \
    LANG=C.UTF-8

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
       ca-certificates \
       curl \
       dbus-x11 \
       fonts-dejavu-core \
       gtk-4-examples \
       libgtk-4-1 \
       python3 \
       xvfb \
    && rm -rf /var/lib/apt/lists/*

RUN groupadd --gid 1000 lanting \
    && useradd --uid 1000 --gid 1000 --create-home --shell /bin/bash lanting \
    && mkdir -p /workspace && chown lanting:lanting /workspace

WORKDIR /workspace
USER lanting
EXPOSE 8080

# Selkies is deployed as an independent process in the orchestration layer;
# the exact release artifact is pinned by the deployment image build.
CMD ["bash", "-lc", "Xvfb :99 -screen 0 1280x800x24 & export DISPLAY=:99; exec selkies"]
