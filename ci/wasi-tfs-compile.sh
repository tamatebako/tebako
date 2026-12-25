#!/usr/bin/env bash
# The wasm32-wasip1 build gate (tamatebako/tebako#1309, spec 17 §1a).
#
# The WASI target is LimniFS-only by construction: the C-backed format
# backends (dwarfs-t, squashfs-tools-ng) and the ENC transform's vendored
# crypto do not build for wasm32-wasip1, and tfs's lib.rs refuses that
# feature combination by name. This script proves the supported build form
# compiles cleanly for the wasm target and exercises the host-independent
# wasm host contract layer (`crates/tebako-wasm`).
set -euo pipefail

target="wasm32-wasip1"

echo "==> cargo check -p tfs --target ${target} (LimniFS-only)"
cargo check -p tfs --target "${target}" --no-default-features --features backend-limnifs

echo "==> cargo test -p tebako-wasm (preopen plan / spec-17 handoff)"
cargo test -p tebako-wasm
