#!/bin/sh
set -eu

umask 077
mkdir -p /etc/wireguard /run/wireguard
printf '%s' "$LANTING_WIREGUARD_CONFIG_B64" | base64 -d > /etc/wireguard/wg0.conf
wg-quick up wg0

setpriv --reuid=65534 --regid=65534 --clear-groups python3 /app/proxy.py &
child=$!

cleanup() {
    kill "$child" 2>/dev/null || true
    wait "$child" 2>/dev/null || true
    wg-quick down wg0 2>/dev/null || true
}
trap cleanup TERM INT EXIT

wait "$child"
