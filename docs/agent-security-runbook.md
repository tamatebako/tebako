# Agent security runbook — identity, allowlists, kill switch and SIEM evidence

This is the operator page for the agent identity layer of `tebako mcp`
(spec 51). It covers the policy model, the emergency shutdown procedure
and SIEM ingestion, and maps the evidence to the UK NCSC interim
agentic-AI guidance and the EU AI Act. The normative contract is
[spec 51](spec/51-agent-security.md); the gateway itself is
[spec 46](spec/46-mcp-gateway.md).

## 1. The policy model in one page

```
TEBAKO_AGENT_ID          the identity the gateway process runs as
TEBAKO_AGENT_CREDENTIAL  the credential whose sha256 the policy pins
$TEBAKO_HOME/agents/<id>.yaml       the policy document (authored YAML)
$TEBAKO_HOME/agents/<id>.revoked    the per-identity kill-switch lock
$TEBAKO_HOME/agents/halt.lock       the global kill-switch lock
```

1. **One identity per agent process.** Start the gateway with
   `TEBAKO_AGENT_ID` (and `TEBAKO_AGENT_CREDENTIAL`) set in its
   environment. The identity is resolved on **every call**, so a
   revocation or halt lands on the next dispatch of a running gateway.
2. **One policy document per identity**, denying by default:

```yaml
# ~/.tebako/agents/build-agent.yaml
agent:
  schema_version: 1
  id: build-agent
  description: "CI build agent — probes only, 5 s wall ceiling"
  credential_sha256: "<sha256 of the credential, lowercase hex>"
  tools: [probe]                 # the allowlist; anything else is refused by name
  limits:                        # tighten-only ceilings over the payload's declared bounds
    wall_seconds: 5
```

Generate the credential and its fingerprint (a random token, never a
password):

```sh
TOKEN=$(openssl rand -hex 32)
printf '%s' "$TOKEN" | shasum -a 256     # put this hex in credential_sha256
# give the gateway: TEBAKO_AGENT_CREDENTIAL=$TOKEN
```

3. **The manifest's declared bounds are the upper bound.** Discovery
   shows them:

```sh
tebako mcp --list --json | jq '.tools[] | {name, bounds}'
```

   `bounds` carries `filesystem` (`default` + `roots`), `network` and
   `resources` (`cpu_seconds`, `memory`, `processes`, `wall_seconds`).
   The agent policy's `limits:` and the caller's `limits` may only
   tighten them; a looser value is refused by name (exit 73,
   `reason=bounds`), never clamped.
4. **Every call is journaled** with `agent`, `credential` (the sha256
   fingerprint — never the token), `decision` (`allow`/`deny`) and
   `reason` (`allowlist`, `bounds`, `revoked`, `halted`, `credential`,
   `identity`, `policy`, `unknown-tool`, `io`, `plan`, `trust`).

Keep the credential out of the payload's environment: the gateway
scrubs the child environment and refuses `TEBAKO_*` in a caller's `env`,
so the agent credential never reaches the tool process.

## 2. Emergency shutdown (the kill switch)

Both controls are **immediate** (the gateway re-reads the lock on every
call) and **journaled**.

### Revoke one identity

```sh
tebako agent revoke build-agent --reason "incident-42: prompt injection in build logs"
# ... investigate / rotate the credential ...
tebako agent restore build-agent
```

- Writes `$TEBAKO_HOME/agents/build-agent.revoked` (lock file).
- Appends `event=agent-revoke agent=build-agent reason=incident-42:_prompt_injection_in_build_logs`.
- The next `tools/call` on any gateway running as `build-agent` returns
  the named `EX_TEBAKO_JAIL` (73) result, `reason=revoked`, and is
  journaled as `decision=deny reason=revoked`.
- A live gateway's warm worker pool (spec 46 §10) is identity-scoped:
  the identity's pre-booted workers are killed by the lock as well (the
  gateway re-reads the locks while the session is alive), so no worker of
  the revoked identity survives the revocation.
- `restore` removes the lock and appends `event=agent-restore`.

### Halt every agent tool call on the host

```sh
tebako agent halt --reason "drill"
# every tebako mcp call is now refused with reason=halted
tebako agent resume
```

- Writes `$TEBAKO_HOME/agents/halt.lock`; appends `event=agent-halt`.
- Every live gateway kills its pooled warm workers on the halt lock (spec
  46 §10); `resume` removes it and appends `event=agent-resume`.

### Break-glass

The lock files are the single source of truth. In an emergency you may
remove `agents/<id>.revoked` or `agents/halt.lock` directly; the next
call reflects it. Prefer the verbs so the journal records the action.

### What the kill switch does and does not stop

- It stops **subsequent dispatches** — every call the gateway would
  make after the lock exists fails closed.
- It does not kill a tool process already executing: stopping an
  in-flight run is the OS sandbox's or the resource watchdog's job
  (`wall_seconds` / `cpu_seconds` kill the bounded tree; spec 08 §2.2).
- Listing the fleet:

```sh
tebako agent list          # human form: id, state, tools
tebako agent list --json   # agent_list_schema: 1
```

## 3. SIEM ingestion

### CEF (syslog line per record)

```sh
tebako audit export --event mcp-call --format cef --out tool-calls.cef
```

One line per call:

```text
CEF:0|Tebako|tebako|2.8.83|mcp-call|mcp-call deny|7|rt=1761000002000 suser=build-agent suid=<sha256> act=signedtool outcome=deny reason=allowlist cs1Label=event cs1=mcp-call cs2Label=tool cs2=signedtool cs3Label=agent cs3=build-agent cs4Label=decision cs4=deny cs5Label=reason cs5=allowlist cs6Label=journal_id cs6=<64 hex> exit=- error=73 duration_ms=2 cs7Label=signature cs7=unknown
```

| CEF field | meaning |
|---|---|
| `suser` / `cs3` | the agent identity (`TEBAKO_AGENT_ID`) |
| `suid` | the credential fingerprint (sha256 hex) |
| `act` / `cs2` | the tool name |
| `outcome` / `cs4` | `allow` or `deny` |
| `reason` / `cs5` | refusal class when denied (`-` when allowed) |
| `cs1` | the journal event (`mcp-call`, `agent-revoke`, …) |
| `cs6` | the record's `journal_id` (sha256 of the journal line) |
| `cs7` | the signature state |
| `rt`, `exit`, `error`, `duration_ms` | unix millis, process exit, named error code, duration |

Severity is 3 (allow / other), 7 (tool-call denial), 8 (failed spawn,
`denial` class, `resource-kill`, invalid signature).

Ship it with your existing syslog forwarder — for example rsyslog:

```
# /etc/rsyslog.d/tebako-agent.conf
module(load="imfile")
input(type="imfile" File="/var/log/tebako-tool-calls.cef"
      Tag="tebako:" Severity="info" Facility="local5")
local5.* @@siem.example.net:514
```

or write the file and let a collector tail it:

```sh
tebako audit export --event mcp-call --format cef --out /var/log/tebako-tool-calls.cef
```

Run it on a timer (or after each session) to keep the file fresh; the
export is local-only — nothing is sent anywhere unless you forward it.

### OTLP

The existing OTLP export carries the same facts as span attributes:

```sh
tebako audit export --event mcp-call --format otlp-json \
  --otel-endpoint https://collector.example.net/v1/traces --send
```

`tebako.detail.agent`, `tebako.detail.credential`,
`tebako.detail.decision`, `tebako.detail.reason` ride every `mcp-call`
span beside the tool, policy and exit attributes (spec 40 §5.3).

### Redaction

`TEBAKO_AUDIT_REDACT` (comma-separated field keys or `-flag` argv
flags) applies to JSONL, OTLP and CEF alike (spec 40 §5.4). The agent
credential is never in the ledger in any form other than its sha256.

## 4. Evidence for the checklist

```sh
tebako audit --seal                                          # anchor the ledger
tebako audit report --agent build-agent --format json --out agent-evidence.json \
  --key <keyid>                                              # signed report + .sha256
```

The report's `agent_evidence` block summarizes the identity: calls,
allowed, denials, bounds hits, allowlist denials, per-tool counts,
signed/verified receipts, revocations/halts, the policy snapshot and
lock state — and the `ncsc_checklist[]` maps the evidence to the items
below.

| item | framework | what the report says |
|---|---|---|
| `NCSC-1` | UK NCSC interim agentic-AI guidance | unique, attributable per-agent identity and credential: every `mcp-call` carries the identity and a credential fingerprint matching the policy |
| `NCSC-2` | UK NCSC interim agentic-AI guidance | deny-by-default tool authorisation: the policy's explicit allowlist, and the allowlist refusals recorded |
| `NCSC-3` | UK NCSC interim agentic-AI guidance | least privilege: tighten-only capability upper bounds (agent limits and/or bounds refusals) |
| `NCSC-4` | UK NCSC interim agentic-AI guidance | emergency shutdown: revocation / halt records and the current lock state |
| `NCSC-5` | UK NCSC interim agentic-AI guidance | comprehensive, tamper-evident audit logging: the journal anchor verifies over the tool-call records |
| `EU-AI-ACT-12` | EU AI Act Art. 12 (record-keeping) | automatic logging of tool calls retained in the anchored ledger, no malformed lines |
| `EU-AI-ACT-14` | EU AI Act Art. 14 (human oversight) | attributed, signed run receipts verified against the trusted keyring and the revocation control |

Each item is `satisfied`, `partial`, `gap` or `not-exercised`, with an
`evidence` sentence stating exactly what the ledger records. The report
is offline and stays honest when something is missing: an unsealed
journal makes `NCSC-5` `partial`, a `tools: ["*"]` policy makes
`NCSC-2` `partial`, and an absent policy document is `gap`.

### A minimal end-to-end check

```sh
# 1. one identity, one policy, one call
TEBAKO_AGENT_ID=build-agent TEBAKO_AGENT_CREDENTIAL="$TOKEN" \
  tebako mcp --calls <<<'{"tool":"probe","argv":[]}'

# 2. revoke and prove the next call fails closed
tebako agent revoke build-agent --reason incident-42
TEBAKO_AGENT_ID=build-agent TEBAKO_AGENT_CREDENTIAL="$TOKEN" \
  tebako mcp --calls <<<'{"tool":"probe","argv":[]}'   # EX_TEBAKO_JAIL, "revoked"

# 3. export the evidence
tebako audit export --event mcp-call --format cef
tebako audit report --agent build-agent --json | jq '.agent_evidence.ncsc_checklist'
```
