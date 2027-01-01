#!/usr/bin/env bash
set -euo pipefail

root_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root_dir"

cargo build --release -p lanting-execution --bin lanting-local-executor

case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*)
    cargo build --release -p lanting-sandbox-win \
      --bin lanting-sandbox-win --features windows-sandbox
    cp target/release/lanting-sandbox-win.exe target/release/lanting-local-executor.exe
    ;;
esac
