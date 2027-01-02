#!/usr/bin/env bash
# release-target-compile-check.sh — tebako#1403: compile-check every target
# release.yml builds, so a target-only compile error (e.g. a libc constant
# absent on aarch64-unknown-linux-musl — SYS_kexec_file_load, the v2.8.112
# release failure) fails PR/main CI instead of the release after publish
# has begun.
#
# `cargo check` only: no link, no codegen. Scope: the crates whose
# dependency closure is pure Rust — tpkg (Platform::host's target cfg arms),
# tfs with --no-default-features, and the pure-Rust support crates. The
# C-backed closures (tebako-driver, libtfs-preload, tebako-cli, tebako-pkg,
# tfs-cli, tebako-shim pull dwarfs-t-sys/sqfs-sys's CMake/vcpkg build,
# rnp-src's Botan and ring/aws-lc-rs's TLS C) need a per-target C/C++
# toolchain and vcpkg triplet, which a cheap cross-check leg does not
# carry — those stay covered by release.yml's native legs and by the
# workflow_dispatch rehearsal documented in docs/release-train.md.
#
# The target list is mirrored by the `release-target-check` job's
# `targets:` input in .github/workflows/ci.yml; the guard
# .github/workflows/lib/check-release-target-coverage.rb holds the three
# lists (this array, the job's rustup targets, release.yml's targets) in
# parity.
set -euo pipefail

targets=(
  aarch64-apple-darwin
  x86_64-apple-darwin
  x86_64-unknown-linux-gnu
  aarch64-unknown-linux-gnu
  x86_64-unknown-linux-musl
  aarch64-unknown-linux-musl
  x86_64-pc-windows-gnu
  aarch64-pc-windows-msvc
  aarch64-pc-windows-gnullvm
  wasm32-wasip1
)

pure_crates=(
  tpkg
  tebako-arscope
  tebako-json
  tebako-term
  tebako-log
  tebako-sbom
  sbom-cargo
  # The wasi-wasm32 release leg's portable bootstrap module and the
  # artifact-info card grammar it shares with the native loader
  # (tebako#1466): compile-checked on every target so the wasm leg's
  # crates cannot rot on a target-only error.
  tebako-artifact-info
  tebako-wasm-bootstrap
  # The wasm host form's contract layer + AOT cache (spec 17 §1a,
  # tebako#1457): default features only (no wasmtime), pure Rust, so the
  # cache layer and the tebako-wasm-aot surface stay buildable on every
  # release target.
  tebako-wasm
)
# tebako-advisory's default `http` feature pulls tebako-http (ureq +
# rustls + ring — a C-backed closure, like rnp/Botan above), so it is
# checked WITHOUT default features here (tebako#1459/#1480): the ring
# closure needs a per-target C toolchain the cheap cross-check leg does
# not carry and stays covered by release.yml's native legs.
advisory_pkg=(tebako-advisory)

cd "$(dirname "$0")/.."

pkg_args=()
for crate in "${pure_crates[@]}"; do
  pkg_args+=(-p "$crate")
done

for target in "${targets[@]}"; do
  echo "==> cargo check --target $target (pure-Rust crates)"
  cargo check --target "$target" "${pkg_args[@]}"
  echo "==> cargo check --target $target (tebako-advisory --no-default-features)"
  cargo check --target "$target" -p "${advisory_pkg[@]}" --no-default-features
  echo "==> cargo check --target $target (tfs --no-default-features)"
  cargo check --target "$target" -p tfs --no-default-features
done

echo "==> release-target compile check: PASS (${#targets[@]} targets)"
