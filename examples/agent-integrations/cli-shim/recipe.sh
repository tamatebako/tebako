#!/usr/bin/env bash
# recipe.sh — the CLI/shim harness reference integration (tebako#1391).
#
# An agent CLI (the Aider hook shape: lint-cmd / test-cmd) invokes its
# tools through the installed tebako shim, each call wrapped in the
# published invocation profile by agent-tool.sh. This recipe runs the
# whole story hermetically:
#
#   1. install a signed payload tool (agent-check 1.0.0) from a local
#      file:// registry — the OpenPGP signature is verified at install;
#   2. the lint hook: the tool reads the staged input inside the granted
#      workdir (the shim composes manifest policy ∩ the profile);
#   3. the same profile refuses a host read outside the grant with EACCES
#      (13) and journals event=jail-deny;
#   4. a runaway call is killed by the wall watchdog (137, named stderr
#      line, journaled event=jail-resource);
#   5. the test hook's sandbox self-test (show + refused peek);
#   6. the untrusted fixture is refused at install with EX_TEBAKO_TRUST
#      (72);
#   7. TEBAKO_OFFLINE=1: the installed tool still answers, an uncached
#      payload is the named EX_TEBAKO_UNAVAILABLE (69).
#
# Run:  bash examples/agent-integrations/cli-shim/recipe.sh
# Build first: cargo build -p tebako-cli -p tebako-shim -p tebako-runtime-launcher \
#                -p libtfs-preload -p tfs-cli -p tebako-agent-fixture-tool
set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=../lib/common.sh
source "$HERE/../lib/common.sh"

TEBAKO="$(ai_tebako)"
ROOT="${AI_FIXTURE_ROOT:-$(ai_new_root cli-shim)}"
mkdir -p "$ROOT"
trap 'ai_cleanup "$ROOT"' EXIT
ai_fixture_build "$ROOT"
# shellcheck disable=SC1091
. "$ROOT/env.sh"
mkdir -p "$ROOT/anchor-empty"

FAIL=0
step() { printf '   %-24s %s\n' "$1" "$2"; }
fail() { printf '   FAIL: %s\n' "$*" >&2; FAIL=1; }

export TEBAKO_HOME="$HOME_DIR"
export TEBAKO_AGENT_WORKDIR="$WORK"

echo "== agent-integrations: cli-shim (installed shim through the invocation profile)"

# --- 1. install the signed payload tool -------------------------------------
install_out="$("$TEBAKO" install local/agent-check@1.0.0 2>&1)"
install_rc=$?
if [ "$install_rc" = 0 ] && printf '%s\n' "$install_out" | grep -q "signature verified (signer $KEYID)"; then
  step "install" "agent-check 1.0.0 — signature verified (signer $KEYID)"
else
  fail "install rc=$install_rc: $install_out"
fi

# --- 2. the lint hook: a bounded read inside the granted workdir --------------
TEBAKO_AGENT_WALL=45 bash "$HERE/agent-tool.sh" lint "$WORK/input.txt" >"$ROOT/lint.out" 2>"$ROOT/lint.err"
lint_rc=$?
if [ "$lint_rc" = 0 ] && [ "$(cat "$ROOT/lint.out")" = "SHOW:OK bytes=22 path=$WORK/input.txt" ]; then
  step "lint hook" "exit=0 SHOW:OK bytes=22 path=<root>/work/input.txt"
else
  fail "lint hook rc=$lint_rc: $(cat "$ROOT/lint.out" "$ROOT/lint.err")"
fi

# --- 3. a host read outside the grant is refused EACCES (13) ------------------
AGENT_CHECK_PEEK="$SECRET" TEBAKO_AGENT_WALL=45 bash "$HERE/agent-tool.sh" run peek >"$ROOT/peek.out" 2>"$ROOT/peek.err"
peek_rc=$?
peek_line="$(sed "s#$ROOT#<root>#g" "$ROOT/peek.out" | tail -1)"
if [ "$peek_rc" = 13 ] && [ "$peek_line" = "PEEK:DENIED errno=13 path=<root>/secret/host-secret.txt" ] \
   && grep -q "event=jail-deny path=$SECRET op=read source=manifest+user" "$JOURNAL"; then
  step "jailed peek" "exit=13 $peek_line + event=jail-deny"
else
  fail "peek rc=$peek_rc: $peek_line"
fi

# --- 4. the wall bound kills a runaway call (137) ------------------------------
TEBAKO_AGENT_WALL=15 bash "$HERE/agent-tool.sh" run spin >"$ROOT/spin.out" 2>"$ROOT/spin.err"
spin_rc=$?
if [ "$spin_rc" = 137 ] \
   && grep -q "resource bound exceeded (wall_seconds=15)" "$ROOT/spin.err" \
   && grep -q "event=jail-resource bound=wall_seconds value=15 op=kill cause=wall source=manifest+user" "$JOURNAL"; then
  step "wall bound" "exit=137 resource bound exceeded (wall_seconds=15) + event=jail-resource"
else
  fail "spin rc=$spin_rc: $(cat "$ROOT/spin.err")"
fi

# --- 5. the test hook: the sandbox self-test ---------------------------------
TEBAKO_AGENT_WALL=45 bash "$HERE/agent-tool.sh" test >"$ROOT/test.out" 2>"$ROOT/test.err"
test_rc=$?
if [ "$test_rc" = 0 ] && grep -q "^TEST:OK show=0 peek=13$" "$ROOT/test.out"; then
  step "test hook" "TEST:OK show=0 peek=13"
else
  fail "test hook rc=$test_rc: $(cat "$ROOT/test.out" "$ROOT/test.err")"
fi

# --- 6. the journal ------------------------------------------------------------
secret_denies="$(TEBAKO_HOME="$HOME_DIR" "$TEBAKO" audit --event jail-deny --artifact "path=$SECRET op=read" --count 2>/dev/null | tail -1)"
res_kills="$(TEBAKO_HOME="$HOME_DIR" "$TEBAKO" audit --event jail-resource --artifact "bound=wall_seconds value=15" --count 2>/dev/null | tail -1)"
if [ "${secret_denies:-0}" = 1 ] && [ "${res_kills:-0}" = 1 ]; then
  step "journal" "$secret_denies event=jail-deny (the secret path), $res_kills event=jail-resource (wall_seconds=15)"
else
  fail "journal counts: secret_denies=${secret_denies:-0} res_kills=${res_kills:-0}"
fi

# --- 7. the untrusted fixture is refused by name -------------------------------
TEBAKO_HOME="$HOME_DIR" TEBAKO_ANCHOR_BASE="$(ai_file_url "$ROOT/anchor-empty")" \
  "$TEBAKO" install local/untrusted-tool@1.0.0 >"$ROOT/untrusted.out" 2>&1
untrusted_rc=$?
if [ "$untrusted_rc" = 72 ] && grep -q "key retrieval failed" "$ROOT/untrusted.out" \
   && grep -q "$UNTRUSTED_KEYID" "$ROOT/untrusted.out"; then
  step "untrusted fixture" "install refused EX_TEBAKO_TRUST 72 (signer $UNTRUSTED_KEYID not trusted)"
else
  fail "the untrusted fixture was not refused with 72 (rc=$untrusted_rc)"
  sed 's/^/      /' "$ROOT/untrusted.out" >&2
fi

# --- 8. TEBAKO_OFFLINE=1 --------------------------------------------------------
TEBAKO_OFFLINE=1 "$TEBAKO" install local/agent-check@1.0.0 >"$ROOT/offline-hit.out" 2>&1
offline_hit_rc=$?
TEBAKO_OFFLINE=1 "$TEBAKO" install local/untrusted-tool@1.0.0 >"$ROOT/offline-miss.out" 2>&1
offline_miss_rc=$?
TEBAKO_OFFLINE=1 TEBAKO_AGENT_WALL=45 bash "$HERE/agent-tool.sh" lint "$WORK/input.txt" >"$ROOT/offline-lint.out" 2>"$ROOT/offline-lint.err"
offline_lint_rc=$?
if [ "$offline_hit_rc" = 0 ] && [ "$offline_miss_rc" = 69 ] \
   && grep -q "TEBAKO_OFFLINE" "$ROOT/offline-miss.out" \
   && [ "$offline_lint_rc" = 0 ] && [ "$(cat "$ROOT/offline-lint.out")" = "SHOW:OK bytes=22 path=$WORK/input.txt" ]; then
  step "offline" "cache hit 0; uncached install refused EX_TEBAKO_UNAVAILABLE 69; lint hook answered from the cache"
else
  fail "offline mode: hit_rc=$offline_hit_rc miss_rc=$offline_miss_rc lint_rc=$offline_lint_rc"
fi

# --- verdict -------------------------------------------------------------------
echo "== verdict"
if [ "$FAIL" = 0 ]; then
  echo "   OK: cli-shim — signed tool installed and dispatched through the shim under the jail profile; refusals, bounds, journal and offline mode named"
  exit 0
else
  echo "   FAILED: see the failing rows above" >&2
  exit 1
fi
