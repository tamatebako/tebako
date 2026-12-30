#!/usr/bin/env bash
# agent-tool.sh — the CLI/shim harness adapter (tebako#1391).
#
# One agent tool call = one invocation of the installed tebako shim under
# the published invocation profile (spec 08 §1–§2: deny default + the
# workdir grant + the resource axis). The shim composes the payload's
# declared manifest policy ∩ this profile, hands the plan to the runtime
# driver, and the driver installs the jail and the bounds before the
# interpreter runs.
#
#   agent-tool.sh run <subcommand> [args...]   one tool call, verbatim
#   agent-tool.sh lint [file...]               the Aider lint hook: show
#                                              the first file (else the
#                                              staged input) in the workdir
#   agent-tool.sh test                         the Aider test hook: the
#                                              sandbox self-test — the tool
#                                              reads the staged input (0) and
#                                              a host read outside the grant
#                                              is refused (13)
#
# Environment:
#   TEBAKO_HOME              the store holding the installed payload + shim
#   TEBAKO_AGENT_WORKDIR     the granted workdir (default: $PWD)
#   TEBAKO_AGENT_SHIM        the shim to invoke
#                            (default: $TEBAKO_HOME/shims/agent-check)
#   TEBAKO_AGENT_WALL        wall_seconds bound (default: 60)
#   TEBAKO_AGENT_CPU         cpu_seconds bound (default: 30)
#   TEBAKO_AGENT_PROCESSES   processes bound (default: 64)
#   TEBAKO_AGENT_MEMORY      optional memory bound (e.g. 512M) — omitted by
#                            default: macOS refuses RLIMIT_AS by name (exit
#                            73, spec 08 §7 row 30)
set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=../lib/common.sh
source "$HERE/../lib/common.sh"

: "${TEBAKO_HOME:=${HOME}/.tebako}"
export TEBAKO_HOME
SHIM="${TEBAKO_AGENT_SHIM:-$TEBAKO_HOME/shims/agent-check}"
if [ ! -x "$SHIM" ]; then
  echo "agent-tool: no shim at $SHIM — install the payload first: tebako install agent-check" >&2
  exit 69
fi

WORKDIR="${TEBAKO_AGENT_WORKDIR:-$PWD}"
WORKDIR="$(cd "$WORKDIR" 2>/dev/null && pwd -P)" || {
  echo "agent-tool: workdir $WORKDIR does not exist" >&2
  exit 74
}
WALL="${TEBAKO_AGENT_WALL:-60}"
CPU="${TEBAKO_AGENT_CPU:-30}"
PROCS="${TEBAKO_AGENT_PROCESSES:-64}"
PROFILE="deny;$WORKDIR:$WORKDIR:rw;resources:cpu_seconds=$CPU,processes=$PROCS,wall_seconds=$WALL"
if [ -n "${TEBAKO_AGENT_MEMORY:-}" ]; then
  PROFILE="$PROFILE,memory=$TEBAKO_AGENT_MEMORY"
fi

# run <subcommand> [args...]: one jailed, bounded tool call through the shim
run() {
  "$SHIM" --jail "$PROFILE" "$@"
}

cmd="${1:-}"
shift || true
case "$cmd" in
  run)
    run "$@"
    ;;
  lint)
    file="${1:-$WORKDIR/input.txt}"
    if [ ! -f "$file" ]; then
      echo "agent-tool: no lint input at $file" >&2
      exit 74
    fi
    run show "$file"
    ;;
  test)
    run show "$WORKDIR/input.txt" || exit 1
    AGENT_CHECK_PEEK=/etc/hosts run peek >/dev/null 2>&1
    peek_rc=$?
    if [ "$peek_rc" = 13 ]; then
      echo "TEST:OK show=0 peek=13"
      exit 0
    fi
    echo "TEST:FAIL peek exited $peek_rc (expected 13 — the jail must refuse the host read)" >&2
    exit 1
    ;;
  *)
    echo "usage: agent-tool.sh <run <subcommand> [args...] | lint [file...] | test>" >&2
    exit 64
    ;;
esac
