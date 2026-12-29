#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
KEYS_DIR="${LANTING_RELEASE_KEYS_DIR:?set LANTING_RELEASE_KEYS_DIR outside the repository}"
NSH_VERSION="${LANTING_NSH_VERSION:-0.10.1}"
APP_ID="${LANTING_CLIENT_APP_ID:-com.lanting.client}"
EXTENSION_ID="${LANTING_SKILL_EXTENSION_ID:-ai.lanting.skill-ui}"

resolved="$(realpath -m "$KEYS_DIR")"
case "$resolved" in
  "$ROOT_DIR"|"$ROOT_DIR"/*)
    echo "refusing to write signing keys inside the repository: $resolved" >&2
    exit 1
    ;;
esac

run_nsh() {
  if [[ -n "${NSH_BIN:-}" ]]; then
    "$NSH_BIN" "$@"
  elif [[ -n "${MISE_BIN:-}" ]]; then
    "$MISE_BIN" x "nsh@${NSH_VERSION}" -- nsh "$@"
  elif command -v mise >/dev/null 2>&1; then
    mise x "nsh@${NSH_VERSION}" -- nsh "$@"
  elif [[ -x "$HOME/.local/bin/mise" ]]; then
    "$HOME/.local/bin/mise" x "nsh@${NSH_VERSION}" -- nsh "$@"
  else
    nsh "$@"
  fi
}

umask 077
mkdir -p "$KEYS_DIR"
run_nsh keygen "$KEYS_DIR/root"
run_nsh keygen "$KEYS_DIR/release"
run_nsh certify \
  --root "$KEYS_DIR/root.secret" \
  --key "$KEYS_DIR/release.pub" \
  --apps "$APP_ID" \
  --apps "$EXTENSION_ID" \
  --days "${LANTING_RELEASE_CERT_DAYS:-365}" \
  --out "$KEYS_DIR/release.cert"

echo "root public key:     $KEYS_DIR/root.pub"
echo "release public key:  $KEYS_DIR/release.pub"
echo "release certificate: $KEYS_DIR/release.cert"
echo "Keep root.secret and release.secret offline; never commit them."
