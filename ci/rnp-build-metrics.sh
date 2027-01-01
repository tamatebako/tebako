#!/usr/bin/env bash
# rnp-build-metrics.sh — measure the vendored RNP stack's build cost
# (tebako#1452, spec 09 §12.5).
#
# RNP is the sole OpenPGP implementation (spec 09 §12): rnp-rs ->
# rnp-sys -> rnp-src, which builds librnp + json-c(deferred) + zlib +
# bzip2 from source, with botan-src building Botan beside it. This script
# reports what that costs — wall-clock compile time and the static-archive
# sizes the linker sees — so a pin bump or a flavor change can be compared
# against the recorded numbers instead of guessed at.
#
# Usage:
#   bash ci/rnp-build-metrics.sh                 # collect from $CARGO_TARGET_DIR (default ./target*)
#   bash ci/rnp-build-metrics.sh --build         # time a build first (use a CLEAN target dir)
#   bash ci/rnp-build-metrics.sh --build --target-dir <dir> [--json]
#
# --build runs `cargo build -p tebako-signer --timings` (the crate that
# owns the RNP flavor: vendored + pqc) in the given target dir and times
# it. A target dir that already holds the rnp artefacts reports the
# cached time instead — pass a fresh dir for the cold number.
#
# Never run this with `cargo test --release` (AGENTS.md build/test rule);
# the profile here is the dev profile, the same shape CI and local
# development use.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILD=0
JSON=0
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --build) BUILD=1; shift ;;
    --json) JSON=1; shift ;;
    --target-dir) TARGET_DIR="$2"; shift 2 ;;
    -h|--help) sed -n '2,26p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "rnp-build-metrics.sh: unknown argument '$1'" >&2; exit 64 ;;
  esac
done

ELAPSED=""
if [[ "$BUILD" == 1 ]]; then
  echo "rnp-build-metrics.sh: timing a build of tebako-signer in $TARGET_DIR (cold dir = cold number)" >&2
  START=$(date +%s)
  (cd "$ROOT" && CARGO_TARGET_DIR="$TARGET_DIR" cargo build -p tebako-signer --timings)
  END=$(date +%s)
  ELAPSED=$((END - START))
fi

# The static archives the RNP stack builds (rnp-src's vendored install
# prefix and rnp-sys's staged deps, plus the rnp-src Botan cache). The
# scan is scoped to those build dirs so the dwarfs/sqfs vcpkg copies of
# zlib/bzip2 never mix in. Sizes are the archives the linker consumes —
# the post-strip, post-LTO delta on the linked binary is smaller and is
# not this script's number.
find_archives() {
  local dir="$1"
  [[ -d "$dir" ]] || return 0
  find "$dir" \( -path '*/rnp-sys-*' -o -path '*/rnp-src-*' -o -path '*/rnp-src-botan-cache/*' \) \
       \( -name 'libbotan-3.a' -o -name 'librnp.a' -o -name 'libsexpp.a' \
       -o -name 'libz.a' -o -name 'libbz2.a' -o -name 'libjson-c.a' \) \
       -type f 2>/dev/null | sort
}

# One row per distinct (archive name, byte size): the same archive lands
# in several staging copies inside one build dir.
archive_rows() {
  local path name bytes
  declare -A seen=()
  while IFS= read -r path; do
    [[ -n "$path" ]] || continue
    name=$(basename "$path")
    bytes=$(stat -f%z "$path" 2>/dev/null || stat -c%s "$path")
    [[ -z "${seen[$name:$bytes]:-}" ]] || continue
    seen[$name:$bytes]="$path"
    printf '%s\t%s\t%s\n' "$name" "$bytes" "$path"
  done < <(find_archives "$TARGET_DIR")
}

ROWS=$(archive_rows)

if [[ "$JSON" == 1 ]]; then
  echo "{"
  echo "  \"schema\": \"rnp_build_metrics: 1\","
  echo "  \"target_dir\": \"$TARGET_DIR\","
  [[ -n "$ELAPSED" ]] && echo "  \"build_elapsed_seconds\": $ELAPSED,"
  echo "  \"archives\": ["
  first=1
  while IFS=$'\t' read -r name bytes path; do
    [[ -n "${name:-}" ]] || continue
    [[ $first == 1 ]] || echo ","
    first=0
    printf '    {"name": "%s", "bytes": %s, "path": "%s"}' "$name" "$bytes" "$path"
  done <<< "$ROWS"
  echo ""
  echo "  ]"
  echo "}"
  exit 0
fi

echo "target dir: $TARGET_DIR"
[[ -n "$ELAPSED" ]] && echo "cargo build -p tebako-signer (dev profile): ${ELAPSED}s"
if [[ -z "$ROWS" ]]; then
  echo "no RNP archives found under $TARGET_DIR — run with --build in a clean target dir"
  exit 0
fi
printf '%-20s %14s  %s\n' "archive" "bytes" "path"
while IFS=$'\t' read -r name bytes path; do
  [[ -n "${name:-}" ]] || continue
  printf '%-20s %14s  %s\n' "$name" "$bytes" "$path"
done <<< "$ROWS"
