#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${LANTING_PERF_OUT_DIR:-$ROOT_DIR/dist/perf}"
mkdir -p "$OUT_DIR"

cd "$ROOT_DIR"
cargo run -p lanting-agent --example stream_benchmark --release --offline \
  >"$OUT_DIR/agent-stream.json"

started="$(date +%s%N)"
PATH="$HOME/.local/bin:$PATH" mise x nsh@0.10.1 -- nsh test apps/client \
  >"$OUT_DIR/client-tests.log"
finished="$(date +%s%N)"
elapsed_ms="$(( (finished - started) / 1000000 ))"
printf '{"client_test_suite_ms": %s}\n' "$elapsed_ms" >"$OUT_DIR/client.json"

echo "performance baseline written to $OUT_DIR"
