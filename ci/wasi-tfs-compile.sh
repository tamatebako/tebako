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

# The spec-17 driver compiles for wasm32-wasip1 in its preview1-scoped
# form (spec 17 §1a): LimniFS-only tfs, no sockets, no threads, no
# process spawn. The paths that would need them are compiled out and
# answer named ENOTSUP refusals (lazy range mount, trust bridge,
# bounded consumption, tree lock, spawn planning) — this check keeps
# that build from rotting.
echo "==> cargo check -p tebako-driver --target ${target} (preview1-scoped driver)"
cargo check -p tebako-driver --target "${target}"

echo "==> cargo test -p tebako-wasm (preopen plan / spec-17 handoff)"
cargo test -p tebako-wasm

# The host shim's optional engine binding (wasmtime 48.0.12 — the newest
# patched release of the 48 line, which declares rust-version 1.95.0,
# the CI toolchain): OFF by default so no shipped tool links it; this leg
# keeps the binding compiling and its WASI probe tests running.
echo "==> cargo test -p tebako-wasm --features wasmtime (host shim engine binding)"
cargo test -p tebako-wasm --features wasmtime
