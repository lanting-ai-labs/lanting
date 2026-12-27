#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${LANTING_EXTENSION_OUT_DIR:-$ROOT_DIR/dist/extensions}"
NSH_VERSION="${LANTING_NSH_VERSION:-0.10.0}"
: "${LANTING_NSH_RELEASE_KEY:?set LANTING_NSH_RELEASE_KEY}"
: "${LANTING_NSH_RELEASE_CERT:?set LANTING_NSH_RELEASE_CERT}"
release_public="${LANTING_NSH_PUBLIC_KEY:-${LANTING_NSH_RELEASE_KEY%.secret}.pub}"
[[ -f "$release_public" ]]

if command -v python3 >/dev/null 2>&1; then
  PYTHON=python3
elif command -v python >/dev/null 2>&1; then
  PYTHON=python
else
  echo "python3 or python is required" >&2
  exit 1
fi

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

mkdir -p "$OUT_DIR"
package="$OUT_DIR/ai.lanting.skill-ui.nshpkg"
stage="$(mktemp -d "${TMPDIR:-/tmp}/lanting-extension-release.XXXXXX")"
trap 'find "$stage" -depth -delete 2>/dev/null || true' EXIT
cp "$ROOT_DIR/apps/skill-extension/App.tsx" "$stage/App.tsx"
"$PYTHON" - "$ROOT_DIR/apps/skill-extension/nsh.json" "$stage/nsh.json" "$release_public" <<'PY'
import json
import os
import pathlib
import sys

manifest = json.loads(pathlib.Path(sys.argv[1]).read_text())
if os.environ.get("LANTING_CLIENT_VERSION"):
    manifest["version"] = os.environ["LANTING_CLIENT_VERSION"]
if os.environ.get("LANTING_CLIENT_BUILD"):
    manifest["build"] = int(os.environ["LANTING_CLIENT_BUILD"])
manifest["updater"] = {
    "github": "lanting-ai-labs/lanting",
    "publicKey": pathlib.Path(sys.argv[3]).read_text().strip(),
}
pathlib.Path(sys.argv[2]).write_text(json.dumps(manifest, indent=2) + "\n")
PY

version_args=()
if [[ -n "${LANTING_CLIENT_VERSION:-}" ]]; then
  version_args+=(--app-version "$LANTING_CLIENT_VERSION")
fi
if [[ -n "${LANTING_CLIENT_BUILD:-}" ]]; then
  version_args+=(--build "$LANTING_CLIENT_BUILD")
fi

run_nsh publish "$stage" \
  --extension \
  --host com.lanting.client \
  --api 1.0 \
  --key "$LANTING_NSH_RELEASE_KEY" \
  --cert "$LANTING_NSH_RELEASE_CERT" \
  "${version_args[@]}" \
  --out "$package"

manifest_args=(update-manifest
  --entry "$stage"
  --key "$LANTING_NSH_RELEASE_KEY"
  --package "$package"
  --out "$OUT_DIR")
if [[ -n "${LANTING_EXTENSION_BASE_URL:-}" ]]; then
  manifest_args+=(--base-url "$LANTING_EXTENSION_BASE_URL")
fi
run_nsh "${manifest_args[@]}"

echo "extension artifacts written to $OUT_DIR"
