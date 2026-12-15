#!/usr/bin/env bash
# ci/runtime-import-fixtures.sh — provenance + regeneration for the
# preload export-surface gate's runtime import fixtures
# (crates/libtfs-preload/tests/runtime_imports.rs).
#
# The gate diffs the preload shim's Linux export surface (glibc and musl)
# against the libc file-API symbols each wrapper-exe runtime binary
# imports, so an imported symbol the shim does not interpose is a named
# CI finding instead of a silent escape (the tebako#1247 readlinkat
# class). The fixtures are the REAL `nm -D --undefined-only` listings of
# the pinned upstream interpreter binaries — no hand-curated symbol set.
#
# Pinned binaries (tebako-runtime-bun 392cbd7 / tebako-runtime-node
# b935721, both on the tebako v2.8.103 line):
#
#   bun v1.4.5
#     x86_64-linux-gnu  bun-linux-x64-baseline.zip
#       https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-linux-x64-baseline.zip
#       sha256 dcb23a18a1c2fff12d57bcef696dbbb42eb67fde29f43816ecb595459a24c463
#       binary sha256 f05d28a3862f4b84395c7fa32480b835dd47482e80b7e7a49a115227f0c06083
#     x86_64-linux-musl bun-linux-x64-musl-baseline.zip
#       https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-linux-x64-musl-baseline.zip
#       sha256 96fb94108eed872ff623ed39007d6b5699a83a5d0086fcfba84921c18145e3e6
#       binary sha256 cf5d285ddbe256785a5121a3c113191a6b577504976374c7cfd5aedca609b720
#     aarch64-linux-gnu  bun-linux-aarch64.zip
#       https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-linux-aarch64.zip
#       sha256 18656a3bf0ea5641f5796ae4213b75255579a70a0fded2f337933785568cdf84
#       binary sha256 04778f1f42399a69d086853e9c7af4acf574b2f21a43d0dc673853d8b84a2923
#     aarch64-linux-musl bun-linux-aarch64-musl.zip
#       https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-linux-aarch64-musl.zip
#       sha256 d655765d3a0c0fdf707e27c7aa1a4f2c84f1bbc1f759db7e6e3d3c5be414396c
#       binary sha256 9c48986093073afec8b76a3e285303598dd2462f52748aecb65e4d94866e1ea3
#
#   node v24.24.0
#     x86_64-linux-gnu  node-v24.24.0-linux-x64.tar.gz
#       https://nodejs.org/dist/v24.24.0/node-v24.24.0-linux-x64.tar.gz
#       sha256 dde10a3a9dc4b3a942ecd0aef322dd9ed3ad869eebe7988cfba8101efd6ea937
#       binary sha256 33a44002e9325102d5c6b62ded489d780fa5de598991538bc3c83187718ce48f
#     x86_64-linux-musl node-v24.24.0-linux-x64-musl.tar.gz
#       https://unofficial-builds.nodejs.org/download/release/v24.24.0/node-v24.24.0-linux-x64-musl.tar.gz
#       sha256 88493a09f6c2e5c1d9606b96a8920c09645cef911c90c3a09ef37c9613d3d3f0
#       binary sha256 71c13858048d855f65a7dadb44d7b09e1fb782197f2415a38b7fb997c80bba1d
#     aarch64-linux-gnu  node-v24.24.0-linux-arm64.tar.gz
#       https://nodejs.org/dist/v24.24.0/node-v24.24.0-linux-arm64.tar.gz
#       sha256 b6f6681e3560e4d61ffbcd6686e25640624276f4b6b28015647bbeee0fb9a5a8
#       binary sha256 b8f5804352b9aa4f85b08680b5f0f9d98b3fa1f8962ba6666b81bc9d4e1bc04d
#     aarch64-linux-musl node-v24.24.0-linux-arm64-musl.tar.gz
#       https://unofficial-builds.nodejs.org/download/release/v24.24.0/node-v24.24.0-linux-arm64-musl.tar.gz
#       sha256 95cdad33dd2b3747250d46ff0e043c08be465099690a7d5ce82d077662931049
#       binary sha256 ad21bf029247e0a6b1b277beb4ed5cfb31f8b5932765bca5a2c174aefe33eecf
#
# Usage:
#   ci/runtime-import-fixtures.sh --refresh
#       Download the pinned archives, verify their digests, extract the
#       interpreter binaries, and rewrite every fixture listing.
#   ci/runtime-import-fixtures.sh --emit <fixture-name> <binary-path>
#       Emit one listing (e.g. bun-linux-x64-musl.nm) from a staged
#       wrapper-exe runtime binary without downloading anything.
#
# The listing is the tool's POSIX-format undefined dynamic symbol list,
# C-locale sorted so the fixture is byte-stable across nm implementations:
#
#   llvm-nm -D --undefined-only --format=posix <binary> | LC_ALL=C sort -u
#
# `nm` is used when `llvm-nm` is unavailable (GNU nm speaks the same
# POSIX format).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
FIXDIR="$ROOT/crates/libtfs-preload/tests/fixtures/runtime-imports"

die() {
  echo "runtime-import-fixtures: $*" >&2
  exit 1
}

nm_tool() {
  if command -v llvm-nm >/dev/null 2>&1; then
    echo llvm-nm
  elif command -v nm >/dev/null 2>&1; then
    echo nm
  else
    die "neither llvm-nm nor nm is on PATH"
  fi
}

emit_listing() { # $1 = fixture name (no .nm), $2 = binary
  local name="$1" bin="$2" out="$FIXDIR/$1.nm" tool
  [ -f "$bin" ] || die "no such binary: $bin"
  tool="$(nm_tool)"
  mkdir -p "$FIXDIR"
  "$tool" -D --undefined-only --format=posix "$bin" \
    | LC_ALL=C sort -u > "$out.tmp"
  mv "$out.tmp" "$out"
  echo "wrote $out ($(wc -l < "$out" | tr -d ' ') symbols, via $tool)"
}

verify_sha256() { # $1 = file, $2 = expected
  local actual
  if command -v sha256sum >/dev/null 2>&1; then
    actual="$(sha256sum "$1" | awk '{print $1}')"
  else
    actual="$(shasum -a 256 "$1" | awk '{print $1}')"
  fi
  [ "$actual" = "$2" ] || die "sha256 mismatch for $1: got $actual want $2"
}

refresh() {
  local tool
  # global so the EXIT trap can still resolve it once the function returns
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  tool="$(nm_tool)"
  echo "using $tool"

  fetch() { # $1 = url, $2 = output, $3 = sha256
    curl -fsSL -o "$2" "$1"
    verify_sha256 "$2" "$3"
  }

  fetch "https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-linux-x64-baseline.zip" \
    "$tmp/bun-gnu.zip" "dcb23a18a1c2fff12d57bcef696dbbb42eb67fde29f43816ecb595459a24c463"
  fetch "https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-linux-x64-musl-baseline.zip" \
    "$tmp/bun-musl.zip" "96fb94108eed872ff623ed39007d6b5699a83a5d0086fcfba84921c18145e3e6"
  fetch "https://nodejs.org/dist/v24.24.0/node-v24.24.0-linux-x64.tar.gz" \
    "$tmp/node-gnu.tar.gz" "dde10a3a9dc4b3a942ecd0aef322dd9ed3ad869eebe7988cfba8101efd6ea937"
  fetch "https://unofficial-builds.nodejs.org/download/release/v24.24.0/node-v24.24.0-linux-x64-musl.tar.gz" \
    "$tmp/node-musl.tar.gz" "88493a09f6c2e5c1d9606b96a8920c09645cef911c90c3a09ef37c9613d3d3f0"
  fetch "https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-linux-aarch64.zip" \
    "$tmp/bun-arm64-gnu.zip" "18656a3bf0ea5641f5796ae4213b75255579a70a0fded2f337933785568cdf84"
  fetch "https://github.com/oven-sh/bun/releases/download/bun-v1.4.5/bun-linux-aarch64-musl.zip" \
    "$tmp/bun-arm64-musl.zip" "d655765d3a0c0fdf707e27c7aa1a4f2c84f1bbc1f759db7e6e3d3c5be414396c"
  fetch "https://nodejs.org/dist/v24.24.0/node-v24.24.0-linux-arm64.tar.gz" \
    "$tmp/node-arm64-gnu.tar.gz" "b6f6681e3560e4d61ffbcd6686e25640624276f4b6b28015647bbeee0fb9a5a8"
  fetch "https://unofficial-builds.nodejs.org/download/release/v24.24.0/node-v24.24.0-linux-arm64-musl.tar.gz" \
    "$tmp/node-arm64-musl.tar.gz" "95cdad33dd2b3747250d46ff0e043c08be465099690a7d5ce82d077662931049"

  mkdir -p "$tmp/x"
  unzip -q -o "$tmp/bun-gnu.zip" -d "$tmp/x"
  unzip -q -o "$tmp/bun-musl.zip" -d "$tmp/x"
  unzip -q -o "$tmp/bun-arm64-gnu.zip" -d "$tmp/x"
  unzip -q -o "$tmp/bun-arm64-musl.zip" -d "$tmp/x"
  tar -xzf "$tmp/node-gnu.tar.gz" -C "$tmp/x"
  tar -xzf "$tmp/node-musl.tar.gz" -C "$tmp/x"
  tar -xzf "$tmp/node-arm64-gnu.tar.gz" -C "$tmp/x"
  tar -xzf "$tmp/node-arm64-musl.tar.gz" -C "$tmp/x"

  local bun_gnu="$tmp/x/bun-linux-x64-baseline/bun"
  local bun_musl="$tmp/x/bun-linux-x64-musl-baseline/bun"
  local bun_arm64_gnu="$tmp/x/bun-linux-aarch64/bun"
  local bun_arm64_musl="$tmp/x/bun-linux-aarch64-musl/bun"
  local node_gnu="$tmp/x/node-v24.24.0-linux-x64/bin/node"
  local node_musl="$tmp/x/node-v24.24.0-linux-x64-musl/bin/node"
  local node_arm64_gnu="$tmp/x/node-v24.24.0-linux-arm64/bin/node"
  local node_arm64_musl="$tmp/x/node-v24.24.0-linux-arm64-musl/bin/node"

  verify_sha256 "$bun_gnu" "f05d28a3862f4b84395c7fa32480b835dd47482e80b7e7a49a115227f0c06083"
  verify_sha256 "$bun_musl" "cf5d285ddbe256785a5121a3c113191a6b577504976374c7cfd5aedca609b720"
  verify_sha256 "$bun_arm64_gnu" "04778f1f42399a69d086853e9c7af4acf574b2f21a43d0dc673853d8b84a2923"
  verify_sha256 "$bun_arm64_musl" "9c48986093073afec8b76a3e285303598dd2462f52748aecb65e4d94866e1ea3"
  verify_sha256 "$node_gnu" "33a44002e9325102d5c6b62ded489d780fa5de598991538bc3c83187718ce48f"
  verify_sha256 "$node_musl" "71c13858048d855f65a7dadb44d7b09e1fb782197f2415a38b7fb997c80bba1d"
  verify_sha256 "$node_arm64_gnu" "b8f5804352b9aa4f85b08680b5f0f9d98b3fa1f8962ba6666b81bc9d4e1bc04d"
  verify_sha256 "$node_arm64_musl" "ad21bf029247e0a6b1b277beb4ed5cfb31f8b5932765bca5a2c174aefe33eecf"

  emit_listing bun-linux-x64-gnu "$bun_gnu"
  emit_listing bun-linux-x64-musl "$bun_musl"
  emit_listing bun-linux-arm64-gnu "$bun_arm64_gnu"
  emit_listing bun-linux-arm64-musl "$bun_arm64_musl"
  emit_listing node-linux-x64-gnu "$node_gnu"
  emit_listing node-linux-x64-musl "$node_musl"
  emit_listing node-linux-arm64-gnu "$node_arm64_gnu"
  emit_listing node-linux-arm64-musl "$node_arm64_musl"
}

case "${1:---refresh}" in
  --refresh)
    [ "$#" -le 1 ] || die "usage: $0 [--refresh | --emit <fixture-name> <binary>]"
    refresh
    ;;
  --emit)
    [ "$#" -eq 3 ] || die "usage: $0 --emit <fixture-name> <binary>"
    emit_listing "$2" "$3"
    ;;
  *)
    die "usage: $0 [--refresh | --emit <fixture-name> <binary>]"
    ;;
esac
