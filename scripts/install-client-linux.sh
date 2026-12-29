#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PREFIX="${LANTING_INSTALL_PREFIX:-$HOME/.local}"
DIST_DIR="${LANTING_RELEASE_OUT_DIR:-$ROOT_DIR/dist/client}"
APP_ID="com.lanting.client"
APP_DIR="$PREFIX/lib/$APP_ID"
ARCHIVE="${LANTING_CLIENT_LINUX_ARCHIVE:-}"

if [[ -z "$ARCHIVE" ]]; then
  shopt -s nullglob
  matches=("$DIST_DIR"/lanting-*-linux-x86_64.tar.gz)
  shopt -u nullglob
  if ((${#matches[@]} == 0)); then
    echo "missing Linux client archive under $DIST_DIR" >&2
    echo "build it first: LANTING_ALLOW_UNSIGNED=1 scripts/build-client-release.sh linux" >&2
    exit 1
  fi
  ARCHIVE="${matches[$((${#matches[@]} - 1))]}"
fi

if [[ ! -f "$ARCHIVE" ]]; then
  echo "client archive not found: $ARCHIVE" >&2
  exit 1
fi

stage="$(mktemp -d "${TMPDIR:-/tmp}/lanting-install.XXXXXX")"
trap 'find "$stage" -depth -delete 2>/dev/null || true' EXIT
tar -xzf "$ARCHIVE" -C "$stage"

payload="$stage/Lanting"
if [[ ! -x "$payload/Lanting" ]]; then
  echo "archive does not contain an executable Lanting payload" >&2
  exit 1
fi

install -d \
  "$APP_DIR" \
  "$PREFIX/bin" \
  "$PREFIX/share/applications" \
  "$PREFIX/share/icons/hicolor/256x256/apps" \
  "$PREFIX/share/metainfo"

install -m 0755 "$payload/Lanting" "$APP_DIR/Lanting"
install -d "$APP_DIR/nsh"
find "$APP_DIR/nsh" -mindepth 1 -delete
cp -R "$payload/nsh/." "$APP_DIR/nsh/"
install -m 0644 \
  "$payload/$APP_ID.png" \
  "$PREFIX/share/icons/hicolor/256x256/apps/$APP_ID.png"
install -m 0644 \
  "$payload/$APP_ID.metainfo.xml" \
  "$PREFIX/share/metainfo/$APP_ID.metainfo.xml"

sed "s|^Exec=Lanting|Exec=$APP_DIR/Lanting|" \
  "$payload/$APP_ID.desktop" \
  > "$PREFIX/share/applications/$APP_ID.desktop"
chmod 0644 "$PREFIX/share/applications/$APP_ID.desktop"

ln -sfn "$APP_DIR/Lanting" "$PREFIX/bin/Lanting"
ln -sfn "$APP_DIR/Lanting" "$PREFIX/bin/lanting"

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$PREFIX/share/applications" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -q -t -f "$PREFIX/share/icons/hicolor" >/dev/null 2>&1 || true
fi

echo "installed Lanting from $(basename "$ARCHIVE")"
echo "binary: $PREFIX/bin/lanting"
echo "desktop: $PREFIX/share/applications/$APP_ID.desktop"
