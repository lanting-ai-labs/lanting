#!/usr/bin/env bash
set -euo pipefail

# Installs a per-user host computerd used by local/self-hosted Lanting.
# The daemon is token-protected because rootless Podman reaches the host
# through host.containers.internal, which requires a non-loopback bind.

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="${LANTING_COMPUTERD_BIN:-$ROOT_DIR/target/release/computerd}"
CONFIG_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/lanting"
ENV_FILE="${LANTING_SELFHOST_ENV:-$CONFIG_DIR/selfhost.env}"
UNIT_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
UNIT_FILE="$UNIT_DIR/lanting-computerd.service"

if [[ ! -x "$BIN" ]]; then
  echo "missing computerd binary: $BIN" >&2
  echo "build it first: cargo build --release -p lanting-computerd" >&2
  exit 1
fi

mkdir -p "$CONFIG_DIR" "$UNIT_DIR"
chmod 0700 "$CONFIG_DIR"

get_env() {
  local key="$1"
  if [[ -f "$ENV_FILE" ]]; then
    sed -n "s/^${key}=//p" "$ENV_FILE" | tail -n 1
  fi
}

token="${LANTING_COMPUTERD_TOKEN:-$(get_env LANTING_COMPUTERD_TOKEN)}"
token="${token:-$(openssl rand -hex 32)}"
addr="${LANTING_COMPUTERD_ADDR:-$(get_env LANTING_COMPUTERD_ADDR)}"
addr="${addr:-0.0.0.0:7777}"
workspace="${LANTING_COMPUTERD_WORKSPACE:-$(get_env LANTING_COMPUTERD_WORKSPACE)}"
workspace="${workspace:-$HOME}"
http_url="${LANTING_COMPUTERD_HTTP_URL:-$(get_env LANTING_COMPUTERD_HTTP_URL)}"
http_url="${http_url:-http://host.containers.internal:7777}"
ws_url="${LANTING_COMPUTERD_URL:-$(get_env LANTING_COMPUTERD_URL)}"
ws_url="${ws_url:-ws://host.containers.internal:7777/terminal}"
local_enabled="${LANTING_LOCAL_COMPUTER_ENABLED:-$(get_env LANTING_LOCAL_COMPUTER_ENABLED)}"
local_enabled="${local_enabled:-true}"

set_env() {
  local key="$1"
  local value="$2"
  local tmp
  tmp="$(mktemp "${TMPDIR:-/tmp}/lanting-env.XXXXXX")"
  if [[ -f "$ENV_FILE" ]]; then
    grep -v "^${key}=" "$ENV_FILE" >"$tmp" || true
  fi
  printf '%s=%s\n' "$key" "$value" >>"$tmp"
  mv "$tmp" "$ENV_FILE"
  chmod 0600 "$ENV_FILE"
}

set_env LANTING_COMPUTERD_ADDR "$addr"
set_env LANTING_COMPUTERD_WORKSPACE "$workspace"
set_env LANTING_COMPUTERD_TOKEN "$token"
set_env LANTING_COMPUTERD_HTTP_URL "$http_url"
set_env LANTING_COMPUTERD_URL "$ws_url"
set_env LANTING_LOCAL_COMPUTER_ENABLED "$local_enabled"

cat >"$UNIT_FILE" <<EOF
[Unit]
Description=Lanting local computer daemon
After=network.target

[Service]
Type=simple
EnvironmentFile=$ENV_FILE
ExecStart=$BIN
Restart=always
RestartSec=2

[Install]
WantedBy=default.target
EOF

systemctl --user daemon-reload
systemctl --user enable lanting-computerd.service
systemctl --user restart lanting-computerd.service
systemctl --user --no-pager --lines=5 status lanting-computerd.service || true
echo "local computerd installed for workspace: $workspace"
