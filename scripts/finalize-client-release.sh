#!/usr/bin/env bash
set -euo pipefail

# Finalize a multi-platform release after per-target artifacts were collected.
#
# Required for signed OTA artifacts:
#   LANTING_NSH_RELEASE_KEY, LANTING_NSH_RELEASE_CERT,
#   LANTING_NSH_ROOT_PUBLIC_KEY, optional LANTING_NSH_PUBLIC_KEY
# Required always:
#   LANTING_CLIENT_VERSION, LANTING_CLIENT_BUILD
# Optional:
#   LANTING_RELEASE_OUT_DIR, LANTING_ALLOW_UNSIGNED=1, LANTING_RELEASE_BASE_URL,
#   LANTING_RELEASE_NOTES, LANTING_RELEASE_SIGNING_KEY

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${LANTING_RELEASE_OUT_DIR:-$ROOT_DIR/dist/release}"
NSH_VERSION="${LANTING_NSH_VERSION:-0.10.0}"
APP_ID="com.lanting.client"
VERSION="${LANTING_CLIENT_VERSION:?set LANTING_CLIENT_VERSION}"
BUILD="${LANTING_CLIENT_BUILD:?set LANTING_CLIENT_BUILD}"
mkdir -p "$OUT_DIR"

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
  elif command -v nsh >/dev/null 2>&1; then
    nsh "$@"
  else
    echo "nsh ${NSH_VERSION} is required" >&2
    exit 1
  fi
}

hash_file() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print $1}'
  else
    openssl dgst -sha256 "$1" | awk '{print $NF}'
  fi
}

zip_dir_contents() {
  local src="$1" dst="$2"
  "$PYTHON" - "$src" "$dst" <<'PY'
import os
import shutil
import sys

src, dst = sys.argv[1], sys.argv[2]
if os.path.exists(dst):
    os.remove(dst)
shutil.make_archive(dst[:-4], "zip", root_dir=src)
PY
}

release_key="${LANTING_NSH_RELEASE_KEY:-}"
if [[ -n "$release_key" ]]; then
  release_cert="${LANTING_NSH_RELEASE_CERT:?set LANTING_NSH_RELEASE_CERT}"
  root_public="${LANTING_NSH_ROOT_PUBLIC_KEY:?set LANTING_NSH_ROOT_PUBLIC_KEY}"
  release_public="${LANTING_NSH_PUBLIC_KEY:-${release_key%.secret}.pub}"
  [[ -f "$release_key" && -f "$release_cert" && -f "$root_public" && -f "$release_public" ]]
elif [[ "${LANTING_ALLOW_UNSIGNED:-0}" != "1" ]]; then
  echo "release signing key is required; set LANTING_NSH_RELEASE_KEY or LANTING_ALLOW_UNSIGNED=1" >&2
  exit 1
else
  echo "LANTING_NSH_RELEASE_KEY is unset; finalizing unsigned release assets" >&2
fi

stage="$(mktemp -d "${TMPDIR:-/tmp}/lanting-client-finalize.XXXXXX")"
trap 'find "$stage" -depth -delete 2>/dev/null || true' EXIT

if [[ -n "$release_key" ]]; then
  mkdir -p "$stage/client"
  tar -C "$ROOT_DIR/apps/client" \
    --exclude=.nsh \
    --exclude=./.nsh \
    --exclude=./target \
    --exclude='./ext/*/target' \
    -cf - . | tar -C "$stage/client" -xf -

  "$PYTHON" - "$stage/client/nsh.json" "$VERSION" "$BUILD" "$release_public" "$root_public" <<'PY'
import json
import pathlib
import sys

path = pathlib.Path(sys.argv[1])
manifest = json.loads(path.read_text())
manifest["version"] = sys.argv[2]
manifest["build"] = int(sys.argv[3])
release_public = pathlib.Path(sys.argv[4]).read_text().strip()
root_public = pathlib.Path(sys.argv[5]).read_text().strip()
manifest["updater"] = {
    "github": "lanting-ai-labs/lanting",
    "publicKey": release_public,
    "packages": {"roots": [root_public]},
}
manifest["extensions"] = {
    "api": "1.0",
    "roots": [root_public],
    "source": "runtime",
}
path.write_text(json.dumps(manifest, indent=2) + "\n")
PY

  app_package="$OUT_DIR/lanting-${VERSION}-${BUILD}.nshpkg"
  run_nsh publish "$stage/client" \
    --key "$release_key" --cert "$release_cert" \
    --app-version "$VERSION" --build "$BUILD" \
    --out "$app_package"

  extension_dir="$stage/extensions"
  LANTING_EXTENSION_OUT_DIR="$extension_dir" \
  LANTING_CLIENT_VERSION="$VERSION" \
  LANTING_CLIENT_BUILD="$BUILD" \
  LANTING_NSH_VERSION="$NSH_VERSION" \
  LANTING_NSH_RELEASE_KEY="$release_key" \
  LANTING_NSH_RELEASE_CERT="$release_cert" \
  LANTING_NSH_PUBLIC_KEY="$release_public" \
  "$ROOT_DIR/scripts/publish-skill-extension.sh"
  zip_dir_contents "$extension_dir" "$OUT_DIR/lanting-extension-${VERSION}-${BUILD}.zip"

  archives=()
  shopt -s nullglob
  for archive in "$OUT_DIR"/lanting-"$VERSION"-*; do
    [[ -f "$archive" ]] || continue
    name="$(basename "$archive")"
    case "$name" in
      lanting-"$VERSION"-macos-*.tar.gz|lanting-"$VERSION"-macos-*.zip|lanting-"$VERSION"-windows-*.zip|lanting-"$VERSION"-linux-*.tar.gz)
        archives+=("$archive")
        ;;
    esac
  done

  manifest_args=(update-manifest --entry "$stage/client" --key "$release_key" \
    --out "$OUT_DIR" --package "$app_package")
  if [[ -n "${LANTING_RELEASE_BASE_URL:-}" ]]; then
    base_url="${LANTING_RELEASE_BASE_URL%/}"
    manifest_args+=(--base-url "$base_url")
    ios_asset="$OUT_DIR/lanting-${VERSION}-ios-arm64.ipa"
    android_asset="$OUT_DIR/lanting-${VERSION}-android-universal.apk"
    if [[ -f "$ios_asset" ]]; then
      manifest_args+=(--link "ios=$base_url/$(basename "$ios_asset")")
    fi
    if [[ -f "$android_asset" ]]; then
      manifest_args+=(--link "android=$base_url/$(basename "$android_asset")")
    fi
  fi
  if [[ -n "${LANTING_RELEASE_NOTES:-}" ]]; then
    manifest_args+=(--notes "$LANTING_RELEASE_NOTES")
  fi
  run_nsh "${manifest_args[@]}" "${archives[@]}"
fi

(
  cd "$OUT_DIR"
  export LC_ALL=C
  : >SHA256SUMS
  for file in *; do
    [[ -f "$file" ]] || continue
    case "$file" in
      SHA256SUMS|SHA256SUMS.sig) continue ;;
    esac
    printf '%s  %s\n' "$(hash_file "$file")" "$file" >>SHA256SUMS
  done
  if [[ -n "${LANTING_RELEASE_SIGNING_KEY:-}" ]]; then
    openssl dgst -sha256 -sign "$LANTING_RELEASE_SIGNING_KEY" \
      -out SHA256SUMS.sig SHA256SUMS
  fi
)

echo "finalized release artifacts in $OUT_DIR"
for file in "$OUT_DIR"/*; do
  [[ -f "$file" ]] && printf '  %s\n' "$(basename "$file")"
done | sort
