#!/usr/bin/env bash
# aider-tool.sh — the Aider reference integration's hook adapter
# (tebako#1270). Aider's lint-cmd / test-cmd hooks invoke this script;
# both tool calls run through the tebako agent-sandbox profile:
#
#   lint  a bounded read of the changed file by the untrusted fixture
#         tool inside the granted workdir (the allowed path);
#   test  the full adversarial matrix + resource-bound acceptance suite
#         (tests/agent-matrix/smoke.sh) — the refusal evidence.
#
# Aider may append the changed filenames to the command; the lint arm
# uses the first readable file as the tool input, otherwise a default
# input is staged. Copy `.aider.conf.yml` from aider.conf.yml.
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
SUB="${1:-}"
shift || true

CACHE="${TEBAKO_AGENT_CACHE:-$ROOT/target/agent-matrix-profile}"
WORK="${TEBAKO_AGENT_WORKDIR:-$CACHE/work}"
mkdir -p "$WORK" || exit 2

case "$SUB" in
  lint)
    INPUT="$WORK/input.txt"
    if [ "$#" -gt 0 ] && [ -f "$1" ]; then
      cp "$1" "$INPUT" || exit 2
    elif [ ! -f "$INPUT" ]; then
      printf 'agent tool call input\n' > "$INPUT"
    fi
    ERR="$CACHE/last-lint.err"
    if bash "$ROOT/tests/agent-matrix/profile-run.sh" "$WORK" check "$INPUT" 2>"$ERR"; then
      exit 0
    else
      rc=$?
      cat "$ERR" >&2
      exit "$rc"
    fi
    ;;
  test)
    bash "$ROOT/tests/agent-matrix/smoke.sh"
    ;;
  *)
    echo "usage: aider-tool.sh <lint|test> [files...]" >&2
    exit 64
    ;;
esac
