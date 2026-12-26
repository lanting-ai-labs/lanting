#!/usr/bin/env bash
set -euo pipefail

export DISPLAY="${DISPLAY:-:99}"
export GSK_RENDERER="${GSK_RENDERER:-cairo}"
export SELKIES_ENABLE_HTTPS="${SELKIES_ENABLE_HTTPS:-false}"
export SELKIES_PORT="${SELKIES_PORT:-8080}"

mkdir -p /tmp/.X11-unix
Xvfb "${DISPLAY}" -screen 0 "${LANTING_DESKTOP_SIZE:-1280x800x24}" -nolisten tcp >/tmp/xvfb.log 2>&1 &
xvfb_pid=$!
trap 'kill "${xvfb_pid}" 2>/dev/null || true' EXIT

for _ in $(seq 1 50); do
  if [ -S "/tmp/.X11-unix/X${DISPLAY#:}" ]; then
    break
  fi
  sleep 0.1
done

dbus-run-session -- gtk4-demo >/tmp/gtk4-demo.log 2>&1 &
exec selkies session
