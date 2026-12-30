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
#   LANTING_NSH_ROOT_PUBLIC_KEY_PEM  inline root public key for unsigned CI jobs
#   LANTING_NSH_PUBLIC_KEY_PEM       inline release public key for unsigned CI jobs
#   LANTING_CLIENT_VERSION        version override for nsh.json and artifact names
#   LANTING_CLIENT_BUILD          build override for nsh.json and artifact names
#   LANTING_CLIENT_DISPLAY_NAME   display name (default: Lanting)
#   LANTING_ALLOW_UNSIGNED=1      allow ad-hoc/debug builds without store signing
#   LANTING_SKIP_MANIFEST=1       build installers only (CI matrix jobs)
#   LANTING_SKIP_CHECKSUMS=1      leave checksums to the finalize job
#   LANTING_RELEASE_BASE_URL      GitHub Release asset base URL
#   LANTING_RELEASE_NOTES         release notes file
#   LANTING_RELEASE_SIGNING_KEY   optional OpenSSL key for SHA256SUMS.sig

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${LANTING_RELEASE_OUT_DIR:-$ROOT_DIR/dist/client}"
NSH_VERSION="${LANTING_NSH_VERSION:-0.11.1}"
APP_ID="com.lanting.client"
DISPLAY_NAME="${LANTING_CLIENT_DISPLAY_NAME:-Lanting}"
export CARGO_TARGET_DIR="${LANTING_RELEASE_CARGO_TARGET_DIR:-$ROOT_DIR/target/nsh-release}"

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
    "$("$MISE_BIN" where "nsh@${NSH_VERSION}")/bin/nsh" "$@"
  elif command -v mise >/dev/null 2>&1; then
    "$(mise where "nsh@${NSH_VERSION}")/bin/nsh" "$@"
  elif [[ -x "$HOME/.local/bin/mise" ]]; then
    "$("$HOME/.local/bin/mise" where "nsh@${NSH_VERSION}")/bin/nsh" "$@"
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

zip_bundle() {
  local src="$1" dst="$2"
  "$PYTHON" - "$src" "$dst" <<'PY'
import os
import shutil
import sys

src, dst = sys.argv[1], sys.argv[2]
if os.path.exists(dst):
    os.remove(dst)
shutil.make_archive(dst[:-4], "zip", root_dir=os.path.dirname(src), base_dir=os.path.basename(src))
PY
}

take_file() {
  local dir="$1" pattern="$2" dest="$3"
  local matches=()
  local file
  shopt -s nullglob
  for file in "$dir"/$pattern; do
    case "$(basename "$file")" in
      lanting-*) continue ;;
    esac
    [[ -f "$file" ]] && matches+=("$file")
  done
  if ((${#matches[@]} != 1)); then
    echo "expected exactly one $pattern in $dir, found ${#matches[@]}" >&2
    exit 1
  fi
  mv "${matches[0]}" "$OUT_DIR/$dest"
}

take_preferred() {
  local dir="$1" preferred="$2" fallback="$3" dest="$4"
  local matches=()
  local file
  shopt -s nullglob
  for file in "$dir"/$preferred; do
    [[ -f "$file" ]] && matches+=("$file")
  done
  if ((${#matches[@]} == 1)); then
    mv "${matches[0]}" "$OUT_DIR/$dest"
    return 0
  fi
  for file in "$dir"/$fallback; do
    [[ -f "$file" ]] && matches+=("$file")
  done
  if ((${#matches[@]} == 1)); then
    mv "${matches[0]}" "$OUT_DIR/$dest"
    return 0
  fi
  echo "expected one $preferred or $fallback in $dir, found ${#matches[@]}" >&2
  exit 1
}

first_dir() {
  local dir
  shopt -s nullglob
  for dir in "$1"/*; do
    if [[ -d "$dir" ]]; then
      printf '%s\n' "$dir"
      return 0
    fi
  done
  return 1
}

if (($# > 0)); then
  targets=("$@")
else
  read -r -a targets <<<"${LANTING_RELEASE_TARGETS:-web linux}"
fi

manifest_version="$("$PYTHON" -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$ROOT_DIR/apps/client/nsh.json")"
manifest_build="$("$PYTHON" -c 'import json,sys; print(json.load(open(sys.argv[1]))["build"])' "$ROOT_DIR/apps/client/nsh.json")"
VERSION="${LANTING_CLIENT_VERSION:-$manifest_version}"
BUILD="${LANTING_CLIENT_BUILD:-$manifest_build}"

stage="$(mktemp -d "${TMPDIR:-/tmp}/lanting-client-release.XXXXXX")"
trap 'find "$stage" -depth -delete 2>/dev/null || true' EXIT
mkdir -p "$stage/client" "$OUT_DIR"
tar -C "$ROOT_DIR/apps/client" \
  --exclude=.nsh \
  --exclude=./.nsh \
  --exclude=./target \
  --exclude='./ext/*/target' \
  -cf - . | tar -C "$stage/client" -xf -

release_key="${LANTING_NSH_RELEASE_KEY:-}"
release_cert="${LANTING_NSH_RELEASE_CERT:-}"
root_public="${LANTING_NSH_ROOT_PUBLIC_KEY:-}"
release_public="${LANTING_NSH_PUBLIC_KEY:-}"
if [[ -n "${LANTING_NSH_ROOT_PUBLIC_KEY_PEM:-}" ]]; then
  root_public="$stage/nsh-root.pub"
  printf '%s\n' "$LANTING_NSH_ROOT_PUBLIC_KEY_PEM" >"$root_public"
fi
if [[ -n "${LANTING_NSH_PUBLIC_KEY_PEM:-}" ]]; then
  release_public="$stage/nsh-release.pub"
  printf '%s\n' "$LANTING_NSH_PUBLIC_KEY_PEM" >"$release_public"
fi
if [[ -n "$release_key" ]]; then
  release_cert="${release_cert:?set LANTING_NSH_RELEASE_CERT}"
  root_public="${root_public:?set LANTING_NSH_ROOT_PUBLIC_KEY}"
  release_public="${release_public:-${release_key%.secret}.pub}"
  if [[ ! -f "$release_key" || ! -f "$release_cert" ||
        ! -f "$root_public" || ! -f "$release_public" ]]; then
    echo "release signing material is incomplete" >&2
    exit 1
  fi
elif [[ -n "$root_public" || -n "$release_public" ]]; then
  if [[ -z "$root_public" || -z "$release_public" ||
        ! -f "$root_public" || ! -f "$release_public" ]]; then
    echo "set both updater public keys to valid files or PEM values" >&2
    exit 1
  fi
else
  echo "LANTING_NSH_RELEASE_KEY is unset; building unsigned installers" >&2
fi

"$PYTHON" - "$stage/client/nsh.json" "$VERSION" "$BUILD" "$release_public" "$root_public" <<'PY'
import json
import pathlib
import sys

path = pathlib.Path(sys.argv[1])
manifest = json.loads(path.read_text())
manifest["version"] = sys.argv[2]
manifest["build"] = int(sys.argv[3])
release_public = sys.argv[4].strip()
root_public = sys.argv[5].strip()
if release_public:
    manifest["updater"] = {
        "github": "lanting-ai-labs/lanting",
        "publicKey": pathlib.Path(release_public).read_text().strip(),
        "packages": {"roots": [pathlib.Path(root_public).read_text().strip()]},
    }
    manifest["extensions"] = {
        "api": "1.0",
        "roots": [pathlib.Path(root_public).read_text().strip()],
        "source": "runtime",
    }
path.write_text(json.dumps(manifest, indent=2) + "\n")
PY

icon_args=()
if [[ -f "$stage/client/icon.svg" ]]; then
  icon_args+=(--icon "$stage/client/icon.svg")
fi
common=(package "$stage/client" --name "$DISPLAY_NAME" --id "$APP_ID" \
  --app-version "$VERSION" --build "$BUILD" "${icon_args[@]}")

for target in "${targets[@]}"; do
  target_out="$stage/out-$target"
  mkdir -p "$target_out"
  case "$target" in
    macos)
      args=("${common[@]}" --target macos --arch universal --out "$target_out")
      if [[ -n "${LANTING_MACOS_SIGN_ID:-}" ]]; then
        args+=(--sign "$LANTING_MACOS_SIGN_ID")
      elif [[ "${LANTING_ALLOW_UNSIGNED:-0}" == "1" ]]; then
        args+=(--sign -)
      else
        echo "set LANTING_MACOS_SIGN_ID or LANTING_ALLOW_UNSIGNED=1 for macOS" >&2
        exit 1
      fi
      if [[ -n "${LANTING_MACOS_PROFILE:-}" ]]; then
        args+=(--profile "$LANTING_MACOS_PROFILE")
      fi
      if [[ "${LANTING_MACOS_FORMAT:-}" == "pkg" ]]; then
        args+=(--format pkg --installer-sign "${LANTING_MACOS_INSTALLER_SIGN:?set LANTING_MACOS_INSTALLER_SIGN}")
      fi
      run_nsh "${args[@]}"
      shopt -s nullglob
      macos_archives=("$target_out"/*.tar.gz)
      shopt -u nullglob
      if ((${#macos_archives[@]} > 0)); then
        for archive in "${macos_archives[@]}"; do
          name="$(basename "$archive")"
          platform=""
          case "$name" in
            *-"$VERSION"-macos-*.tar.gz)
              platform="${name#*-"$VERSION"-}"
              platform="${platform%.tar.gz}"
              ;;
          esac
          if [[ -n "$platform" ]]; then
            mv "$archive" "$OUT_DIR/lanting-${VERSION}-${platform}.tar.gz"
          else
            mv "$archive" "$OUT_DIR/lanting-${VERSION}-macos-universal.tar.gz"
          fi
        done
      else
        app_dir="$(first_dir "$target_out")"
        zip_bundle "$app_dir" "$OUT_DIR/lanting-${VERSION}-macos-universal.zip"
      fi
      if [[ -n "${LANTING_MACOS_FORMAT:-}" && "${LANTING_MACOS_FORMAT}" == "pkg" ]]; then
        take_file "$target_out" '*.pkg' "lanting-${VERSION}-macos-universal.pkg"
      fi
      ;;
    windows)
      run_nsh "${common[@]}" --target windows --out "$target_out"
      take_preferred "$target_out" "*-${VERSION}-windows-x86_64.zip" '*.zip' \
        "lanting-${VERSION}-windows-x86_64.zip"
      if [[ -n "${LANTING_WINDOWS_PFX:-}" ]]; then
        run_nsh "${common[@]}" --target windows --format msix \
          --sign "$LANTING_WINDOWS_PFX" --out "$target_out"
        take_file "$target_out" '*.msix' "lanting-${VERSION}-windows-x86_64.msix"
      fi
      ;;
    linux)
      run_nsh "${common[@]}" --target linux --format deb --out "$target_out"
      take_preferred "$target_out" "*-${VERSION}-linux-x86_64.tar.gz" '*.tar.gz' \
        "lanting-${VERSION}-linux-x86_64.tar.gz"
      take_file "$target_out" '*.deb' "lanting-${VERSION}-linux-amd64.deb"
      ;;
    web)
      if ! command -v wasm-bindgen >/dev/null 2>&1; then
        echo "wasm-bindgen-cli 0.2.129 is required for the web target: cargo install wasm-bindgen-cli --version 0.2.129 --locked" >&2
        exit 1
      fi
      bindgen_version="$(wasm-bindgen --version | awk '{print $2}')"
      if [[ "$bindgen_version" != "0.2.129" ]]; then
        echo "wasm-bindgen-cli 0.2.129 is required for the web target (found $bindgen_version)" >&2
        exit 1
      fi
      args=("${common[@]}" --target web --out "$target_out")
      if [[ -n "${LANTING_WEB_ASSET_URL:-}" ]]; then
        args+=(--asset-url "$LANTING_WEB_ASSET_URL")
      fi
      run_nsh "${args[@]}"
      web_dir="$(first_dir "$target_out")"
      zip_dir_contents "$web_dir" "$OUT_DIR/lanting-${VERSION}-web.zip"
      ;;
    ios)
      if [[ -n "${LANTING_IOS_SIGN_ID:-}" && -n "${LANTING_IOS_PROFILE:-}" ]]; then
        run_nsh "${common[@]}" --target ios --out "$target_out" \
          --sign "$LANTING_IOS_SIGN_ID" --profile "$LANTING_IOS_PROFILE"
        take_file "$target_out" '*.ipa' "lanting-${VERSION}-ios-arm64.ipa"
      elif [[ "${LANTING_ALLOW_UNSIGNED:-0}" == "1" ]]; then
        run_nsh "${common[@]}" --target ios-simulator --out "$target_out"
        app_dir="$(first_dir "$target_out")"
        zip_bundle "$app_dir" "$OUT_DIR/lanting-${VERSION}-ios-simulator.zip"
      else
        echo "set LANTING_IOS_SIGN_ID and LANTING_IOS_PROFILE or LANTING_ALLOW_UNSIGNED=1 for iOS" >&2
        exit 1
      fi
      ;;
    android)
      args=("${common[@]}" --target android --format apk --out "$target_out")
      if [[ -n "${LANTING_ANDROID_KEYSTORE:-}" ]]; then
        args+=(--keystore "$LANTING_ANDROID_KEYSTORE")
        args+=(--key-alias "${LANTING_ANDROID_KEY_ALIAS:?set LANTING_ANDROID_KEY_ALIAS}")
      elif [[ "${LANTING_ALLOW_UNSIGNED:-0}" != "1" ]]; then
        echo "set LANTING_ANDROID_KEYSTORE or LANTING_ALLOW_UNSIGNED=1 for Android" >&2
        exit 1
      fi
      run_nsh "${args[@]}"
      take_file "$target_out" '*.apk' "lanting-${VERSION}-android-universal.apk"
      if [[ -n "${LANTING_ANDROID_KEYSTORE:-}" || "${LANTING_ANDROID_BUILD_AAB:-0}" == "1" ]]; then
        aab_args=("${args[@]}")
        for i in "${!aab_args[@]}"; do
          if [[ "${aab_args[$i]}" == "apk" ]]; then
            aab_args[$i]="aab"
          fi
        done
        run_nsh "${aab_args[@]}"
        take_file "$target_out" '*.aab' "lanting-${VERSION}-android-universal.aab"
      fi
      ;;
    *)
      echo "unsupported target: $target" >&2
      exit 2
      ;;
  esac
done

if [[ -n "$release_key" && "${LANTING_SKIP_MANIFEST:-0}" != "1" ]]; then
  app_package="$OUT_DIR/lanting-${VERSION}-${BUILD}.nshpkg"
  run_nsh publish "$stage/client" \
    --key "$release_key" --cert "$release_cert" \
    --app-version "$VERSION" --build "$BUILD" \
    --out "$app_package"

  LANTING_EXTENSION_OUT_DIR="$OUT_DIR/extensions" \
  LANTING_CLIENT_VERSION="$VERSION" \
  LANTING_CLIENT_BUILD="$BUILD" \
  LANTING_NSH_VERSION="$NSH_VERSION" \
  LANTING_NSH_RELEASE_KEY="$release_key" \
  LANTING_NSH_RELEASE_CERT="$release_cert" \
  LANTING_NSH_PUBLIC_KEY="$release_public" \
  "$ROOT_DIR/scripts/publish-skill-extension.sh"
  zip_dir_contents "$OUT_DIR/extensions" "$OUT_DIR/lanting-extension-${VERSION}-${BUILD}.zip"
  find "$OUT_DIR/extensions" -depth -delete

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

if [[ "${LANTING_SKIP_CHECKSUMS:-0}" != "1" ]]; then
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
fi

echo "release artifacts written to $OUT_DIR"
