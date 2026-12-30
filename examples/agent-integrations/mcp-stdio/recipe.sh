#!/usr/bin/env bash
# recipe.sh — the MCP stdio reference integration (tebako#1391).
#
# An MCP-speaking agent harness (Claude Desktop / Cursor / any JSON-RPC
# stdio client) drives the installed tools through `tebako mcp` (spec 46).
# This recipe runs the whole story hermetically:
#
#   1. install a signed payload tool (agent-check 1.0.0) from a local
#      file:// registry — the registry declares its OpenPGP signature and
#      the install verifies it against the trusted keyring;
#   2. discover it over the protocol (tools/list) and on the CLI
#      (`tebako mcp --list --json`): signature verified, declared policy;
#   3. call it under the declared jail + the caller's tighten-only limits —
#      the argument file is granted, a host read outside the grant is
#      refused with EACCES (13) and journaled, the wall bound kills a
#      runaway with 137 and journals it;
#   4. a looser limit is refused (EX_TEBAKO_JAIL 73), an unknown tool is
#      refused (EX_TEBAKO_MANIFEST 65);
#   5. the untrusted fixture (signed by a key this store does not trust)
#      is refused at install with EX_TEBAKO_TRUST (72);
#   6. TEBAKO_OFFLINE=1: the installed tool still answers from the cache,
#      an uncached payload is the named EX_TEBAKO_UNAVAILABLE (69).
#
# Run:  bash examples/agent-integrations/mcp-stdio/recipe.sh
# Build first: cargo build -p tebako-cli -p tebako-shim -p tebako-runtime-launcher \
#                -p libtfs-preload -p tfs-cli -p tebako-agent-fixture-tool
set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=../lib/common.sh
source "$HERE/../lib/common.sh"

TEBAKO="$(ai_tebako)"
ROOT="${AI_FIXTURE_ROOT:-$(ai_new_root mcp-stdio)}"
mkdir -p "$ROOT"
trap 'ai_cleanup "$ROOT"' EXIT
ai_fixture_build "$ROOT"
# shellcheck disable=SC1091
. "$ROOT/env.sh"
mkdir -p "$ROOT/anchor-empty"

FAIL=0
step() { printf '   %-24s %s\n' "$1" "$2"; }
fail() { printf '   FAIL: %s\n' "$*" >&2; FAIL=1; }

echo "== agent-integrations: mcp-stdio (tebako mcp, spec 46)"

# --- 1. install the signed payload tool -------------------------------------
install_out="$(TEBAKO_HOME="$HOME_DIR" "$TEBAKO" install local/agent-check@1.0.0 2>&1)"
install_rc=$?
if [ "$install_rc" = 0 ] && printf '%s\n' "$install_out" | grep -q "signature verified (signer $KEYID)"; then
  step "install" "agent-check 1.0.0 — signature verified (signer $KEYID)"
else
  fail "install rc=$install_rc: $install_out"
fi

# --- 2. discovery ------------------------------------------------------------
TEBAKO_HOME="$HOME_DIR" "$TEBAKO" mcp --list --json >"$ROOT/discovery.json" 2>/dev/null
disc="$(python3 - "$ROOT/discovery.json" <<'PY'
import json, sys
doc = json.load(open(sys.argv[1]))
tools = doc["tools"]
assert doc["mcp_tools_schema"] == 1, doc["mcp_tools_schema"]
assert [t["name"] for t in tools] == ["agent-check"], [t["name"] for t in tools]
tool = tools[0]
assert tool["payload"] == {"name": "agent-check", "version": "1.0.0"}, tool["payload"]
assert tool["signature"]["state"] == "verified", tool["signature"]
policy = tool["effective_policy"]
assert policy["source"] == "manifest", policy
print(f"tool={tool['name']} signature={tool['signature']['state']} policy={policy['jail']}")
PY
)"
disc_rc=$?
if [ "$disc_rc" = 0 ] && [ -n "$disc" ]; then
  step "discovery" "$disc"
else
  fail "discovery document did not match"
fi

# --- 3. the stdio MCP session ------------------------------------------------
cat >"$ROOT/session.jsonl" <<EOF
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"agent-integrations-recipe","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"agent-check","arguments":{"argv":["show","input.txt"],"cwd":"$WORK","limits":{"cpu_seconds":10,"processes":16,"wall_seconds":45}}}}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"agent-check","arguments":{"argv":["peek"],"cwd":"$WORK","env":{"AGENT_CHECK_PEEK":"$SECRET"},"limits":{"wall_seconds":45}}}}
{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"agent-check","arguments":{"argv":["spin"],"cwd":"$WORK","limits":{"wall_seconds":15}}}}
{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"ghost-tool","arguments":{"argv":["--version"]}}}
{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"agent-check","arguments":{"argv":["version"],"limits":{"wall_seconds":999}}}}
{"jsonrpc":"2.0","id":8,"method":"shutdown"}
EOF
TEBAKO_HOME="$HOME_DIR" python3 "$HERE/mcp_client.py" --session "$ROOT/session.jsonl" -- "$TEBAKO" mcp \
  >"$ROOT/responses.jsonl" 2>"$ROOT/session.err"
client_rc=$?
if [ "$client_rc" != 0 ]; then
  fail "mcp_client.py exited $client_rc: $(cat "$ROOT/session.err")"
fi

python3 - "$ROOT/responses.jsonl" "$ROOT" "$SECRET" <<'PY' >"$ROOT/session.summary"
import json, sys
responses = {}
for line in open(sys.argv[1], encoding="utf-8"):
    line = line.strip()
    if not line:
        continue
    message = json.loads(line)
    responses[message["id"]] = message
root, secret = sys.argv[2], sys.argv[3]

def result(mid):
    return responses[mid]["result"]

assert result(1)["serverInfo"]["name"] == "tebako", result(1)
tools = result(2)["tools"]
assert tools[0]["name"] == "agent-check", tools[0]
assert tools[0]["signature"]["state"] == "verified", tools[0]["signature"]

show = result(3)
sc = show["structuredContent"]
assert sc["exit_code"] == 0 and sc["tebako_error"] is None, sc
assert sc["stdout"].strip() == "SHOW:OK bytes=22 path=input.txt", sc["stdout"]
assert "@" + root + "/work/input.txt" in sc["effective_policy"]["jail"], sc["effective_policy"]["jail"]
print("   call show                exit=0 SHOW:OK bytes=22 path=input.txt (argument file granted read-only)")

peek = result(4)["structuredContent"]
assert peek["exit_code"] == 13, peek
line = peek["stdout"].strip().replace(root, "<root>")
assert line == f"PEEK:DENIED errno=13 path=<root>/secret/host-secret.txt", line
print(f"   call peek                exit=13 {line} (host read outside the grant)")

spin = result(5)["structuredContent"]
assert spin["exit_code"] == 137, spin
assert spin["effective_policy"]["resources"]["wall_seconds"] == 15, spin["effective_policy"]["resources"]
print("   call spin                exit=137 (wall_seconds=15 watchdog; effective bound 15)")

ghost = result(6)["structuredContent"]
err = ghost["tebako_error"]
assert err["code"] == 65 and err["name"] == "EX_TEBAKO_MANIFEST", err
print("   call unknown tool        refused EX_TEBAKO_MANIFEST 65")

loose = result(7)["structuredContent"]
err = loose["tebako_error"]
assert err["code"] == 73 and err["name"] == "EX_TEBAKO_JAIL", err
assert "looser than the payload's declared bound 60" in err["message"], err["message"]
print("   call loose limit         refused EX_TEBAKO_JAIL 73 (wall_seconds=999 > declared 60)")

assert result(8) is None, result(8)
PY
summary_rc=$?
if [ "$summary_rc" = 0 ]; then
  cat "$ROOT/session.summary"
else
  fail "the MCP session responses did not match the contract"
fi

# --- 4. the audit journal ----------------------------------------------------
if grep -q "event=mcp-call tool=agent-check .* exit=0 duration_ms=[0-9]* outcome=executed error=-" "$JOURNAL" \
   && grep -q "event=mcp-call tool=agent-check .* exit=13 .* outcome=executed error=-" "$JOURNAL" \
   && grep -q "event=mcp-call tool=agent-check .* exit=137 .* outcome=executed error=-" "$JOURNAL" \
   && grep -q "event=mcp-call tool=ghost-tool .* outcome=refused error=65" "$JOURNAL" \
   && grep -q "event=mcp-call tool=agent-check .* outcome=refused error=73" "$JOURNAL" \
   && grep -q "event=jail-deny path=$SECRET op=read source=manifest+user" "$JOURNAL" \
   && grep -q "event=jail-resource bound=wall_seconds value=15 op=kill cause=wall source=manifest+user" "$JOURNAL"; then
  mcp_calls="$(TEBAKO_HOME="$HOME_DIR" "$TEBAKO" audit --event mcp-call --count 2>/dev/null | tail -1)"
  step "journal" "$mcp_calls event=mcp-call record(s); jail-deny + jail-resource lines present"
else
  fail "the audit journal is missing an expected record"
  sed 's/^/      /' "$JOURNAL" >&2
fi

# --- 5. the untrusted fixture is refused by name ------------------------------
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

# --- 6. TEBAKO_OFFLINE=1 ------------------------------------------------------
TEBAKO_HOME="$HOME_DIR" TEBAKO_OFFLINE=1 "$TEBAKO" install local/agent-check@1.0.0 >"$ROOT/offline-hit.out" 2>&1
offline_hit_rc=$?
TEBAKO_HOME="$HOME_DIR" TEBAKO_OFFLINE=1 "$TEBAKO" install local/untrusted-tool@1.0.0 >"$ROOT/offline-miss.out" 2>&1
offline_miss_rc=$?
cat >"$ROOT/offline-session.jsonl" <<'EOF'
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"agent-check","arguments":{"argv":["version"],"limits":{"wall_seconds":45}}}}
{"jsonrpc":"2.0","id":2,"method":"shutdown"}
EOF
TEBAKO_HOME="$HOME_DIR" TEBAKO_OFFLINE=1 python3 "$HERE/mcp_client.py" --session "$ROOT/offline-session.jsonl" -- "$TEBAKO" mcp \
  >"$ROOT/offline-responses.jsonl" 2>/dev/null
offline_call="$(python3 - "$ROOT/offline-responses.jsonl" <<'PY'
import json, sys
line = open(sys.argv[1]).readline()
sc = json.loads(line)["result"]["structuredContent"]
assert sc["exit_code"] == 0 and sc["stdout"].strip() == "agent-check 1.0.0", sc
print(sc["stdout"].strip())
PY
)"
if [ "$offline_hit_rc" = 0 ] && [ "$offline_miss_rc" = 69 ] \
   && grep -q "TEBAKO_OFFLINE" "$ROOT/offline-miss.out" \
   && [ "$offline_call" = "agent-check 1.0.0" ]; then
  step "offline" "cache hit 0; uncached install refused EX_TEBAKO_UNAVAILABLE 69; call answered $offline_call"
else
  fail "offline mode: hit_rc=$offline_hit_rc miss_rc=$offline_miss_rc call=$offline_call"
fi

# --- verdict -----------------------------------------------------------------
echo "== verdict"
if [ "$FAIL" = 0 ]; then
  echo "   OK: mcp-stdio — signed tool installed and jailed through tebako mcp; refusals, bounds, journal and offline mode named"
  exit 0
else
  echo "   FAILED: see the failing rows above" >&2
  exit 1
fi
