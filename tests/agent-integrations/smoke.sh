#!/usr/bin/env bash
# smoke.sh — the agent-integrations smoke (tebako#1391).
#
# Runs every reference-harness recipe in examples/agent-integrations/
# against a locally built fixture payload (a signed limnifs `.tfs` + a
# local fixture runtime pair; no network, no registry download) and
# asserts each recipe succeeds AND reproduces its checked-in transcript
# line-for-line (signer keyids masked by ai_normalize).
#
#   cargo build -p tebako-cli -p tebako-shim -p tebako-runtime-launcher \
#               -p libtfs-preload -p tfs-cli -p tebako-agent-fixture-tool
#   bash tests/agent-integrations/smoke.sh
#
# Exit 0 = every harness reproduced; 1 = a recipe failed or drifted;
# 2 = setup (missing binaries/tools).
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
# shellcheck source=../../examples/agent-integrations/lib/common.sh
source "$ROOT/examples/agent-integrations/lib/common.sh"
ai_require_binaries

TMP="$(mktemp -d "${TMPDIR:-/tmp}/tebako-agent-smoke.XXXXXX")" || exit 2
cleanup() { rm -rf "$TMP" 2>/dev/null || true; }
trap cleanup EXIT

FAIL=0
row() { printf '   %-24s %s\n' "$1" "$2"; }
fail() { printf '   FAIL: %s\n' "$*" >&2; FAIL=1; }

echo "== agent-integrations: reference harness smoke"

for harness in mcp-stdio cli-shim; do
  recipe="$ROOT/examples/agent-integrations/$harness/recipe.sh"
  transcript="$ROOT/examples/agent-integrations/$harness/transcript.txt"
  out="$TMP/$harness.out"
  err="$TMP/$harness.err"
  bash "$recipe" >"$out" 2>"$err"
  rc=$?
  ai_normalize <"$out" >"$TMP/$harness.norm"
  if [ "$rc" != 0 ]; then
    row "$harness" "FAILED rc=$rc"
    sed 's/^/      /' "$out" "$err" >&2
    FAIL=1
    continue
  fi
  if diff -u "$transcript" "$TMP/$harness.norm" >"$TMP/$harness.diff" 2>&1; then
    rows="$(grep -c '^   ' "$transcript")"
    row "$harness" "CONFORMANT — transcript reproduced ($rows rows)"
  else
    row "$harness" "FAILED — transcript drifted"
    sed 's/^/      /' "$TMP/$harness.diff" >&2
    FAIL=1
  fi
done

echo "== verdict"
if [ "$FAIL" = 0 ]; then
  echo "   CONFORMANT: both harness recipes reproduced their transcripts — signed install, jail + bounds, named refusals, journal, offline"
  exit 0
else
  echo "   FAILED: see the failing rows above" >&2
  exit 1
fi
