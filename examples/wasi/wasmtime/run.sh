#!/usr/bin/env bash
# wasmtime CLI recipe — run the pressed hello under the stock wasmtime
# binary (spec 17 §1a). The preopens, env and argv are the spec-17 guest
# contract; a host shim (tebako-wasm-shim, #1309) does exactly this in
# process through `tebako_wasm::shim::run`.
#
# Needs:
#   - `wasmtime` on PATH (tested against the wasmtime CLI whose `--dir`
#     flag takes HOST::GUEST; older CLIs use `--mapdir GUEST::HOST`)
#   - a wasi-wasm32 runtime pair in $TEBAKO_HOME/runtimes/ (module +
#     .tfs env image + .sha256 anchor)
#   - $TEBAKO_HOME/bootstraps/<ver>-wasi-wasm32/tebako-bootstrap-<ver>-wasi-wasm32
#     (from a release built with the wasi-wasm32 leg), unless HELLO_TFS
#     already names a pressed payload
#
# Run:  bash examples/wasi/wasmtime/run.sh [args...]
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
APP_DIR="$(cd "$HERE/.." && pwd)"
TEBAKO_HOME="${TEBAKO_HOME:-$HOME/.tebako}"
TEBAKO="${TEBAKO_BIN:-tebako}"
AOT="${TEBAKO_WASM_AOT_BIN:-tebako-wasm-aot}"

command -v wasmtime >/dev/null 2>&1 || {
  echo "wasmtime CLI not found on PATH — install wasmtime or use the in-process host shim (spec 17 §1a)" >&2
  exit 69
}

# 1. Locate the wasi-wasm32 runtime pair (newest entry in the store).
pair_dir="$(ls -d "$TEBAKO_HOME"/runtimes/ruby-*-wasi-wasm32 2>/dev/null | sort | tail -n 1 || true)"
[ -n "$pair_dir" ] || {
  echo "no wasi-wasm32 runtime pair under $TEBAKO_HOME/runtimes — install one first (spec 05 §3, spec 17 §1a)" >&2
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

# 2. Press the hello payload (once) when none was supplied.
PAYLOAD="${HELLO_TFS:-$APP_DIR/hello.tfs}"
if [ ! -f "$PAYLOAD" ]; then
  echo "==> press $APP_DIR/hello.rb for wasm32-wasi"
  "$TEBAKO" press -r "$APP_DIR" -e hello.rb \
    --platform wasm32-wasi --mode shared-runtime --format limnifs \
    -o "$PAYLOAD"
fi

# 3. Precompile the runtime module into the tebako AOT cache (optional:
#    the stock wasmtime CLI keeps its own cache; this proves and warms
#    the store entry the in-process host shim loads).
if command -v "$AOT" >/dev/null 2>&1; then
  "$AOT" precompile "$module" --home "$TEBAKO_HOME" || true
fi

# 4. Run with the spec-17 guest contract: the env image's directory at
#    /tebako/env, the payload's directory at /tebako/payload/0, then the
#    driver flags verbatim.
exec wasmtime \
  --dir "$pair_dir::/tebako/env" \
  --dir "$(dirname "$PAYLOAD")::/tebako/payload/0" \
  --env "TEBAKO_RUNTIME_IMAGE=/tebako/env/$(basename "$env_image")" \
  "$module" \
  --tebako-image "/tebako/payload/0/$(basename "$PAYLOAD"):0:/__tfs__" \
  --tebako-entry "/__tfs__/local/hello.rb" \
  "$@"
