#!/usr/bin/env bash
set -euo pipefail

# Build installers and signed NSH artifacts without committing signing keys.
#
# Required for a signed release:
#   LANTING_NSH_RELEASE_KEY       release secret key (.secret), outside the repo
#   LANTING_NSH_RELEASE_CERT      certificate from `nsh certify`
#   LANTING_NSH_ROOT_PUBLIC_KEY   root public key (.pub), outside the repo
# Optional:
#   LANTING_NSH_PUBLIC_KEY        release public key (.pub), defaults beside key
#   LANTING_RELEASE_BASE_URL      release asset base URL
#   LANTING_RELEASE_NOTES         release notes file

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${LANTING_RELEASE_OUT_DIR:-$ROOT_DIR/dist/client}"
NSH_VERSION="${LANTING_NSH_VERSION:-0.10.0}"
APP_ID="com.lanting.client"
export CARGO_TARGET_DIR="${LANTING_RELEASE_CARGO_TARGET_DIR:-$ROOT_DIR/target/nsh-release}"

run_nsh() {
  if command -v nsh >/dev/null 2>&1; then
    nsh "$@"
  elif command -v mise >/dev/null 2>&1; then
    mise x "nsh@${NSH_VERSION}" -- nsh "$@"
  else
    echo "nsh ${NSH_VERSION} is required" >&2
    exit 1
  fi
}

if (($# > 0)); then
  targets=("$@")
else
  read -r -a targets <<<"${LANTING_RELEASE_TARGETS:-web linux}"
fi

stage="$(mktemp -d "${TMPDIR:-/tmp}/lanting-client-release.XXXXXX")"
trap 'find "$stage" -depth -delete 2>/dev/null || true' EXIT
mkdir -p "$stage/client" "$OUT_DIR"
tar -C "$ROOT_DIR/apps/client" \
  --exclude=.nsh \
  --exclude=./.nsh \
  --exclude=./ext/*/target \
  --exclude='ext/*/target' \
  -cf - . | tar -C "$stage/client" -xf -

if [[ -n "${LANTING_NSH_RELEASE_KEY:-}" ]]; then
  release_key="$LANTING_NSH_RELEASE_KEY"
  release_cert="${LANTING_NSH_RELEASE_CERT:?set LANTING_NSH_RELEASE_CERT}"
  root_public="${LANTING_NSH_ROOT_PUBLIC_KEY:?set LANTING_NSH_ROOT_PUBLIC_KEY}"
  release_public="${LANTING_NSH_PUBLIC_KEY:-${release_key%.secret}.pub}"
  [[ -f "$release_key" && -f "$release_cert" && -f "$root_public" && -f "$release_public" ]]

  python3 - "$stage/client/nsh.json" "$release_public" "$root_public" <<'PY'
import json
import pathlib
import sys

path = pathlib.Path(sys.argv[1])
manifest = json.loads(path.read_text())
release_public = pathlib.Path(sys.argv[2]).read_text().strip()
root_public = pathlib.Path(sys.argv[3]).read_text().strip()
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
else
  echo "LANTING_NSH_RELEASE_KEY is unset; building unsigned installers" >&2
fi

for target in "${targets[@]}"; do
  case "$target" in
    macos)
      args=(package "$stage/client" --target macos --out "$OUT_DIR" --arch universal)
      if [[ -n "${LANTING_MACOS_SIGN_ID:-}" ]]; then
        args+=(--sign "$LANTING_MACOS_SIGN_ID")
      fi
      if [[ -n "${LANTING_MACOS_PROFILE:-}" ]]; then
        args+=(--profile "$LANTING_MACOS_PROFILE")
      fi
      run_nsh "${args[@]}"
      ;;
    windows)
      args=(package "$stage/client" --target windows --out "$OUT_DIR")
      if [[ -n "${LANTING_WINDOWS_PFX:-}" ]]; then
        args+=(--format msix --sign "$LANTING_WINDOWS_PFX")
      fi
      run_nsh "${args[@]}"
      ;;
    linux)
      run_nsh package "$stage/client" --target linux --format deb --out "$OUT_DIR"
      ;;
    web)
      args=(package "$stage/client" --target web --out "$OUT_DIR")
      if [[ -n "${LANTING_WEB_ASSET_URL:-}" ]]; then
        args+=(--asset-url "$LANTING_WEB_ASSET_URL")
      fi
      run_nsh "${args[@]}"
      ;;
    ios)
      : "${LANTING_IOS_SIGN_ID:?set LANTING_IOS_SIGN_ID}"
      : "${LANTING_IOS_PROFILE:?set LANTING_IOS_PROFILE}"
      run_nsh package "$stage/client" --target ios --out "$OUT_DIR" \
        --sign "$LANTING_IOS_SIGN_ID" --profile "$LANTING_IOS_PROFILE"
      ;;
    android)
      args=(package "$stage/client" --target android --out "$OUT_DIR")
      if [[ -n "${LANTING_ANDROID_KEYSTORE:-}" ]]; then
        args+=(--keystore "$LANTING_ANDROID_KEYSTORE")
        args+=(--key-alias "${LANTING_ANDROID_KEY_ALIAS:?set LANTING_ANDROID_KEY_ALIAS}")
      fi
      run_nsh "${args[@]}"
      ;;
    *)
      echo "unsupported target: $target" >&2
      exit 2
      ;;
  esac
done

if [[ -n "${LANTING_NSH_RELEASE_KEY:-}" ]]; then
  extension_pkg="$OUT_DIR/ai.lanting.skill-ui.nshpkg"
  run_nsh publish "$ROOT_DIR/apps/skill-extension" \
    --extension --host "$APP_ID" --api 1.0 \
    --key "$LANTING_NSH_RELEASE_KEY" --cert "$LANTING_NSH_RELEASE_CERT" \
    --out "$extension_pkg"

  archives=()
  while IFS= read -r -d '' archive; do
    name="$(basename "$archive")"
    if [[ "$name" =~ -[0-9]+\.[0-9]+\.[0-9]+-(macos|windows|linux|ios|android)- ]]; then
      archives+=("$archive")
    fi
  done < <(find "$OUT_DIR" -maxdepth 1 -type f \
    \( -name '*.tar.gz' -o -name '*.zip' -o -name '*.ipa' -o -name '*.apk' \) \
    -print0 | sort -z)

  if ((${#archives[@]} > 0)); then
    manifest_args=(update-manifest --entry "$stage/client" --key "$LANTING_NSH_RELEASE_KEY" --out "$OUT_DIR")
    if [[ -n "${LANTING_RELEASE_BASE_URL:-}" ]]; then
      manifest_args+=(--base-url "$LANTING_RELEASE_BASE_URL")
    fi
    if [[ -n "${LANTING_RELEASE_NOTES:-}" ]]; then
      manifest_args+=(--notes "$LANTING_RELEASE_NOTES")
    fi
    run_nsh "${manifest_args[@]}" "${archives[@]}"
  fi
fi

(
  cd "$OUT_DIR"
  find . -maxdepth 1 -type f \
    ! -name SHA256SUMS ! -name SHA256SUMS.sig -print0 \
    | sort -z | xargs -0 -r sha256sum >SHA256SUMS
  if [[ -n "${LANTING_RELEASE_SIGNING_KEY:-}" ]]; then
    openssl dgst -sha256 -sign "$LANTING_RELEASE_SIGNING_KEY" \
      -out SHA256SUMS.sig SHA256SUMS
  fi
)

echo "release artifacts written to $OUT_DIR"
