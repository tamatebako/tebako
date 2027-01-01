#!/usr/bin/env bash
# tamatebako/tebako#1451 — the zero-C default gate.
#
# The default build of every product crate must carry ZERO C/C++ IMAGE
# backends (spec 00 invariant 3, spec 20 §5): LimniFS is pure Rust and
# compiles everywhere Rust compiles with no system dependencies. The
# C/C++ image stack — `dwarfs-t` / `dwarfs-t-sys` (CMake + vcpkg) and
# `sqfs-sys` (squashfs-tools-ng via vcpkg) — enters ONLY through the
# explicit `legacy-backends` opt-in.
#
# This gate walks the DEFAULT dependency graph (normal + build edges, no
# dev-dependencies, default features) of every product crate and fails
# when a C/C++ image backend appears, or when a `-sys` crate outside the
# recorded exception does.
#
# The RNP/Botan exception (tamatebako/tebako#1452): the OpenPGP signing
# stack — rnp-rs / rnp-sys / rnp-src, botan-src / botan-sys, and the
# build-tool crates their build scripts pull (bindgen, clang-sys, cmake)
# plus aws-lc-rs / aws-lc-sys (the TLS/crypto provider under ureq and
# rustls) — stays in the default graph. It is the spec-09 trust engine,
# not an image backend; the zero-C arc here is the image backends.
#
# Usage: ci/zero-c-audit.sh [package ...]   (default: every product crate)

set -euo pipefail
cd "$(dirname "$0")/.."

PACKAGES=(
  tfs
  tfs-cli
  tebako-cli
  tebako-pkg
  tebako-bootstrap
  tebako-shim
  tebako-driver
  tebako-info
  tebako-verify
  tebako-runtime-launcher
  libtfs-preload
)
if [ "$#" -gt 0 ]; then PACKAGES=("$@"); fi

# C/C++ image backends: never in a default product graph.
DENY='^(dwarfs-t|dwarfs-t-sys|dwarfs-rs|sqfs-sys|squashfs-sys|squashfs-tools-ng|vcpkg|dwarfs)$'
# Every other `-sys` crate must be on the recorded exception list below.
SYS='-sys$'
# `linux-raw-sys` is NOT a C crate: it is pure Rust, generated Linux ABI
# constants (the `-sys` suffix is a name collision, no build script, no C
# compiler) and it rides rustix/errno on Linux targets only — which is
# why the macOS audit run never saw it (tebako#1480 CI caught it on the
# ubuntu leg).
ALLOW_SYS='^(aws-lc-sys|botan-sys|clang-sys|core-foundation-sys|linux-raw-sys|rnp-sys|security-framework-sys|windows-sys|windows-targets|windows_x86_64_.*|windows_aarch64_.*)$'
# Non-`-sys` crates that drive a C/C++ toolchain: allowed only through the
# crypto exception (they are `aws-lc-sys`'s / `rnp-sys`'s build deps).
ALLOW_TOOL='^(bindgen|cc|clang-sys|cmake)$'

fail=0
declare -a report=()

for pkg in "${PACKAGES[@]}"; do
  graph=$(cargo tree -p "$pkg" -e normal,build --prefix none --no-dedupe 2>/dev/null \
    | awk '{print $1}' | sort -u)
  if [ -z "$graph" ]; then
    echo "zero-c audit: could not read the dependency graph of '$pkg'" >&2
    exit 2
  fi
  bad=$(printf '%s\n' "$graph" | grep -E "$DENY" || true)
  if [ -n "$bad" ]; then
    echo "zero-c audit: FAIL — '$pkg' default graph carries a C/C++ image backend:" >&2
    printf '    %s\n' $bad >&2
    fail=1
  fi
  # A `-sys` crate outside the exception is a new C/C++ dependency
  # entering the default graph: fail closed and make the author record
  # the exception (or drop the dependency).
  stray=$(printf '%s\n' "$graph" | grep -E -e "$SYS" | grep -vE -e "$ALLOW_SYS" || true)
  if [ -n "$stray" ]; then
    echo "zero-c audit: FAIL — '$pkg' default graph carries an unrecorded -sys crate:" >&2
    printf '    %s\n' $stray >&2
    fail=1
  fi
  c_like=$(printf '%s\n' "$graph" | grep -E -e "$ALLOW_TOOL" || true)
  report+=("$(printf '%-24s %4s packages   C/C++-toolchain: %s' \
    "$pkg" "$(printf '%s\n' "$graph" | grep -c .)" \
    "$(printf '%s' "${c_like:-none}" | tr '\n' ' ')")")
done

for line in "${report[@]}"; do echo "$line"; done

if [ "$fail" -ne 0 ]; then
  echo "zero-c audit: FAILED (the default product graph must stay LimniFS-only; legacy backends are opt-in)" >&2
  exit 1
fi
echo "zero-c audit: OK — no C/C++ image backend in any default product graph"
