#!/usr/bin/env bash
# Wasmer CLI recipe — the same pressed hello under `wasmer run` (spec 17
# §1a). Wasmer's WASI preview1 host takes `--dir=HOST:GUEST` preopens
# and `--env`, and caches its own compiled module (Wasmer's cranelift
# backend compiles on first run, then the cache serves later runs).
#
# Needs:
#   - `wasmer` (>= 4) on PATH
#   - a wasi-wasm32 runtime pair in $TEBAKO_HOME/runtimes/ and (unless
#     HELLO_TFS is set) the wasi-wasm32 bootstrap asset for a press
#
# Run:  bash examples/wasi/wasmer/run.sh [args...]
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
APP_DIR="$(cd "$HERE/.." && pwd)"
TEBAKO_HOME="${TEBAKO_HOME:-$HOME/.tebako}"
TEBAKO="${TEBAKO_BIN:-tebako}"

command -v wasmer >/dev/null 2>&1 || {
  echo "wasmer CLI not found on PATH — install wasmer or use the in-process host shim (spec 17 §1a)" >&2
  exit 69
}

pair_dir="$(ls -d "$TEBAKO_HOME"/runtimes/ruby-*-wasi-wasm32 2>/dev/null | sort | tail -n 1 || true)"
[ -n "$pair_dir" ] || {
  echo "no wasi-wasm32 runtime pair under $TEBAKO_HOME/runtimes — install one first" >&2
  exit 69
}
env_image="$(ls "$pair_dir"/*.tfs 2>/dev/null | head -n 1 || true)"
[ -n "$env_image" ] || {
  echo "runtime entry $pair_dir has no .tfs env image" >&2
  exit 70
}
module="$(find "$pair_dir" -maxdepth 1 -type f ! -name '*.tfs' ! -name '*.sha256' ! -name '*.origin' ! -name 'sha256' | head -n 1)"
[ -n "$module" ] || {
  echo "runtime entry $pair_dir has no interpreter module" >&2
  exit 70
}

PAYLOAD="${HELLO_TFS:-$APP_DIR/hello.tfs}"
if [ ! -f "$PAYLOAD" ]; then
  echo "==> press $APP_DIR/hello.rb for wasm32-wasi"
  "$TEBAKO" press -r "$APP_DIR" -e hello.rb \
    --platform wasm32-wasi --mode shared-runtime --format limnifs \
    -o "$PAYLOAD"
fi

exec wasmer run \
  --dir="$pair_dir:/tebako/env" \
  --dir="$(dirname "$PAYLOAD"):/tebako/payload/0" \
  --env "TEBAKO_RUNTIME_IMAGE=/tebako/env/$(basename "$env_image")" \
  "$module" -- \
  --tebako-image "/tebako/payload/0/$(basename "$PAYLOAD"):0:/__tfs__" \
  --tebako-entry "/__tfs__/local/hello.rb" \
  "$@"
