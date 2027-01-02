# 51 — Agent security: identity, scoped allowlists, the kill switch and SIEM evidence

**Status: SHIPPED.** Owner: `crates/tebako-cli/src/agent.rs` (identity,
policy, kill switch), `crates/tebako-cli/src/mcp.rs` (enforcement), `crates/tebako-cli/src/mcp_warm.rs` (the identity-scoped warm worker pool, spec 46 §10),
`crates/tebako-cli/src/egress.rs` (the §4.1 egress allowlist),
`crates/tebako-cli/src/mcp_secrets.rs` (the §4.2 secret descriptor
contract), `crates/tebako-cli/src/mcp_quota.rs` (the §4.3 quota window),
`crates/tebako-cli/src/mcp_http.rs` (the HTTP/SSE transport, spec 46
§2.3 — the same policy decision point as stdio),
`crates/tebako-cli/src/audit_report.rs` (the `--agent` evidence view),
`crates/tebako-cli/src/audit_event.rs` (CEF), `crates/tebako-cli/src/receipt.rs`
(receipt attribution). Built for tamatebako/tebako#1426; the §4.1–§4.3
ceilings for tamatebako/tebako#1455. The operator runbook is
[`docs/agent-security-runbook.md`](../agent-security-runbook.md).

## 1. The property

Every tool call the MCP gateway (`tebako mcp`, spec 46) makes is
attributable to a named agent identity with a unique credential, is
authorised by a deny-by-default allowlist, is bounded by capability
upper bounds it may only tighten, stops immediately when the operator
revokes the identity or halts the gateway, and leaves one journal record
— projectable as a compact CEF line — that answers the UK NCSC interim
agentic-AI guidance and the EU AI Act record-keeping / human-oversight
checklist item by item.

Nothing here changes an unmanaged gateway: with no `TEBAKO_AGENT_ID` the
gateway behaves exactly as spec 46 describes (except that the global
halt lock, when an operator sets it, refuses every call).

## 2. The identity and its policy document

An agent identity is `TEBAKO_AGENT_ID` in the gateway's (or receipt's)
environment:

```
[A-Za-z0-9][A-Za-z0-9._-]{0,63}      # one journal token, one file stem
```

and its credential is `TEBAKO_AGENT_CREDENTIAL` — a high-entropy token
whose `sha256` (lowercase hex) is the policy's `credential_sha256`. The
credential itself never enters the ledger, the report or the journal;
only the fingerprint does. A malformed `TEBAKO_AGENT_ID` is refused
(fail closed, `reason=identity`), never silently treated as unmanaged.

The policy document is authored YAML (spec 00 invariant 6) at
`$TEBAKO_HOME/agents/<id>.yaml`:

```yaml
agent:
  schema_version: 1
  id: build-agent
  description: "CI build agent"          # optional
  credential_sha256: "<64 lowercase hex>"
  tools: [probe, metanorma]              # deny-by-default allowlist; `*` = every tool
  limits:                                # optional tighten-only ceilings
    wall_seconds: 30
    memory: 128M
    cpu_seconds: 30
    processes: 16
  network:                               # optional egress allowlist (§4.1)
    allow:                               # deny-by-default: absent = no grant
      - api.example.com:443
      - 10.0.0.0/8:443                   # an IPv4 CIDR host
      - 10.0.0.0/8                       # any port
  secrets: [API_TOKEN, GITHUB_TOKEN]     # secret NAMES deliverable by fd (§4.2)
  quotas:                                # optional per-window ceilings (§4.3)
    calls_per_minute: 60
    bytes: 1048576
    wall_seconds: 120
```

- `agent.schema_version` must be `1`; `agent.id` must equal the file's
  stem; `credential_sha256` is required and must be 64 hex characters;
  `tools` defaults to empty (deny every tool); unknown keys are refused
  (`deny_unknown_fields` — a typo never silently loosens a policy).
- `limits` uses the one spec 08 §2.2 resources grammar (`memory`
  accepts a byte count or a `K`/`M`/`G` size string); a malformed
  limit fails the policy closed.
- `network.allow` entries use the jail's own `NetGrant` grammar
  (`host[:port]`) plus the IPv4 CIDR host form (`a.b.c.d/<0-32>[:
  port]`); an entry without a port grants any port; a malformed entry
  fails the policy closed (§4.1).
- `secrets` is a list of secret NAMES (`[A-Za-z_][A-Za-z0-9_]*`), unique
  within the policy — names only, never values (§4.2).
- `quotas` dimensions are positive integers; a zero budget is malformed
  and fails the policy closed (§4.3).
- A missing or malformed policy document refuses the call
  (`reason=identity`).

## 3. Gateway enforcement

The gateway resolves the identity on **every call** (spec 46 §4.7), in
this order:

1. **Global halt** — `$TEBAKO_HOME/agents/halt.lock` present ⇒ every
   call (identity or not) is refused, `reason=halted`.
2. **Identity env** — `TEBAKO_AGENT_ID` parsed; malformed ⇒
   `reason=identity`.
3. **Revocation** — `$TEBAKO_HOME/agents/<id>.revoked` present ⇒ refused,
   `reason=revoked`, naming the lock and the restore verb.
4. **Policy** — the document is loaded and validated; failure ⇒
   `reason=identity`.
5. **Credential** — `TEBAKO_AGENT_CREDENTIAL` must be present and its
   sha256 must equal the policy's `credential_sha256` (constant-time
   compare); otherwise `reason=credential` (the message says which).
6. **Allowlist** — the tool must be in `tools` (exact name, or the
   explicit `*` wildcard). A tool outside it is refused **by name**
   (`tool '<x>' is not in the allowlist of agent '<id>' …`),
   `reason=allowlist`, **before the tool is resolved** — an unknown tool
   an identity may not call is an allowlist refusal, not an
   unknown-tool one.
7. **Bounds** — see §4 (`reason=bounds`, 73).
8. **Egress** — every network grant the payload declares must be inside
   `network.allow` (`reason=egress`, 73, §4.1).
9. **Quotas** — the identity's window must have room for one more call
   (`reason=quota`, 73, §4.3).
10. **Secrets** — the granted descriptor pairs are computed and the
    contract must parse (`reason=secrets`, 73, §4.2); a malformed
    `TEBAKO_SECRET_FDS` fails the call closed when the identity declares
    secrets.

Steps 1–9 refuse before a process is planned: the refusal is a named
`EX_TEBAKO_JAIL` (73) result (step 9's exhaustion is the same result
class) and appends its `event=mcp-call` record with `decision=deny` and
the reason class. Every step runs in the process that executes the call —
the gateway for a cold call, the warm worker for a warm one — and on both
transports (stdio and HTTP/SSE, spec 46 §2.3): one policy point.

Every refusal is the named `EX_TEBAKO_JAIL` (73) result (spec 46 §5),
never a JSON-RPC error, and appends its `event=mcp-call` journal record
(§5). Because the locks are re-read on every call, a revocation or halt
written while the gateway process is alive takes effect on the very next
dispatch.

A session gateway's warm worker pool (spec 46 §10) is identity-scoped:
the pool key carries the agent identity, so two identities never share a
worker, and a worker runs the admission above itself on the one job it is
handed. A revocation lock kills that identity's pooled workers and the
halt lock kills every pooled worker: the gateway sweeps the locks before
each dispatch and a monitor thread re-reads them while the session is
alive. No worker of a revoked identity outlives the revocation.

## 4. Tool capability upper bounds {#bounds}

The payload manifest's declared capabilities are an **upper bound**, not
a hint (spec 46 §4.2):

- `tebako mcp --list --json` / `tools/list` surface them as each tool's
  `bounds` object — `filesystem` (`default`, `roots`), `network`
  (`[{host, port}]`) and `resources` (`cpu_seconds`, `memory`,
  `processes`, `wall_seconds`) — beside the full `effective_policy`.
- An agent policy's `limits:` may only **tighten** the payload's declared
  bounds; a key the policy sets looser than the declared bound is refused
  by name (`reason=bounds`, message names the key, the requested value
  and the declared bound). The effective agent ceiling is
  `declared ∩ agent`. `*`-style wildcards do not exist on bounds.
- The caller's `limits` may only tighten that effective ceiling — a
  looser or malformed value is refused by name (`reason=bounds`, 73),
  never silently clamped.
- The composed ceiling is exported exactly as before
  (`TEBAKO_JAIL` resources, `TEBAKO_JAIL_TIGHTENING`, source
  `manifest+user`).
- The ceiling's enforcement is the spec 08 resource axis: the four
  bounds above stay the agent-policy `limits:` grammar (an unknown key,
  including the spec 08 §2.5 `cpu_max` rate bound, is a named refusal at
  parse — the agent policy does not select the `strict` hardened profile
  on its own, so a rate bound has no kernel tier to hold it). The
  kernel-enforced tier (spec 08 §2.5: `hardened=strict` cgroup v2 bounds,
  `netns` egress isolation) is selected through `TEBAKO_JAIL` / the
  profile's `jail:` block (spec 48 §1.1); an agent run whose composed
  `TEBAKO_JAIL` carries `hardened=strict` gains the per-tree `pids.max`,
  the kernel OOM kill and the namespace egress arm, with the limit
  verdicts journaled as `jail-resource` events (spec 08 §2.5) and
  therefore visible in `tebako audit` beside the agent fields of §5.

### 4.1 Egress: the deny-by-default network allowlist

`agent.network.allow` is a CEILING over the network grants the payload
manifest declares (`capabilities.host.network` — spec 08 §4), in the
gateway's admission order (spec 46 §4.7). Owner:
`crates/tebako-cli/src/egress.rs`.

- **Deny by default.** An absent `network:` block (or an empty `allow:`)
  denies every declared grant: a payload that declares `network:` grants
  is refused under an identity whose policy does not allow them. A
  payload that declares no network grant is unaffected.
- **A ceiling, never a grant.** The allowlist never adds a peer the
  payload did not declare: a call whose declared grants are all inside
  the allowlist keeps the payload's own network axis unchanged
  (`TEBAKO_JAIL net:` is the manifest request as before). The allowlist
  only refuses.
- **Both axes must be covered.** An allowlist entry covers a declared
  grant when its host matches and its port covers the grant's: a named
  entry matches the same host name; a CIDR entry matches an IPv4 literal
  grant inside it (a host name is never matched by a CIDR); an entry
  without a port covers any port, while a grant that requests every port
  (`net:example.com`) is covered only by an entry that also names no
  port. A narrower entry never widens a ceiling.
- **Named refusal.** A declared grant outside the allowlist is refused
  before a process is planned: `EX_TEBAKO_JAIL` (73), the message naming
  the agent, the grant (`example.com:443`) and the allowlist, the
  journal `decision=deny reason=egress`.
- **Where it is enforced.** The gateway is the decision point for the
  payload's DECLARED grants; the gateway itself makes no outbound
  connection of its own for a call (the loader is cache-only, spec 46
  §9). The surviving grant is enforced against the payload's sockets by
  the jail's network axis (spec 08 §2) — cooperative in the userland
  tier — and by the kernel-hardened tier (spec 08 §2.3; the C12
  companion issue). The gateway does not claim a kernel guarantee it does
  not install.

### 4.2 Secrets: delivery by inherited file descriptor

A secret never travels through an environment variable, an argv token or
the journal. Owner: `crates/tebako-cli/src/mcp_secrets.rs`; the contract
is `TEBAKO_SECRET_FDS`.

- **The launcher's side.** The gateway's launcher opens one descriptor
  per secret and names them in the gateway's environment:
  `TEBAKO_SECRET_FDS=API_TOKEN=3,GITHUB_TOKEN=5` — comma-separated
  `<name>=<fd>` pairs, descriptors 3 and above, unique names and unique
  descriptors. The gateway never reads a value: it knows names and
  descriptor numbers only.
- **The identity's side.** `agent.secrets` lists the secret NAMES the
  identity may receive. The granted set is the policy list intersected
  with the contract.
- **Per call.** The payload process inherits exactly the granted
  descriptors, and its own `TEBAKO_SECRET_FDS` names the granted pairs
  alone (`API_TOKEN=3`). Every other secret descriptor the gateway holds
  is marked close-on-exec, so a payload can never read a secret its
  identity was not granted — even when the launcher handed the gateway
  all of them inheritable. The value is in no environment, no argument
  and no journal record; a payload reads it from its descriptor
  (`cat <&3`, `IO.for_fd(3)`).
- **Fail closed.** A malformed `TEBAKO_SECRET_FDS` refuses the call by
  name when the identity declares secrets (`reason=secrets`, 73). On a
  platform without inherited descriptors (Windows) a call with granted
  secrets is refused (`EX_TEBAKO_UNAVAILABLE`, 69, `reason=secrets`)
  rather than run without the secrets its identity was granted.
- **Not a custody mechanism.** The gateway guarantees the descriptor
  routing and the absence of the value from its own outputs and the
  journal; what the payload does with the bytes it reads is the
  payload's — a tool that prints its secret has printed it.

### 4.3 Quotas: calls/min, response bytes and a wall-clock budget

`agent.quotas` bounds what one identity may consume in a fixed 60-second
window. Owner: `crates/tebako-cli/src/mcp_quota.rs`.

| dimension | counts | parameter |
|---|---|---|
| `calls_per_minute` | admitted calls (executed or failed-to-spawn) | `calls_per_minute: <n>` |
| `bytes` | the response bytes the calls produced (stdout + stderr) | `bytes: <n>` |
| `wall_seconds` | the calls' own wall time (`duration_ms` summed) | `wall_seconds: <n>` |

- **The window.** One fixed 60-second window per identity, anchored at
  the identity's first call after the previous window closed
  (`$TEBAKO_HOME/agents/<id>.quota`: `window_start=<unix> calls=<n>
  bytes=<n> wall_ms=<n>`). A gateway restart — or a warm worker, which is
  its own process — sees the same window; the state is read and updated
  under an advisory `flock` on the file.
- **Named exhaustion.** A call that would find a dimension at or over its
  budget is refused before a process is planned: `EX_TEBAKO_JAIL` (73),
  the message naming the dimension, the budget and the observed value
  (`agent 'build' quota exhausted: calls_per_minute budget 60 exhausted
  (60/60 calls in the current 60s window)`), the journal `decision=deny
  reason=quota`.
- **A burst can overshoot.** The admission check and the post-call
  charge are separate lock acquisitions: calls of one identity already in
  flight can each pass the check before the first charge lands. The
  budget is enforced against a running total, not a reservation — the
  honest bound for concurrent calls (HTTP transport, warm pool).

## 5. Journal fields and SIEM export

Every `event=mcp-call` record (spec 46 §7, spec 40's line grammar)
carries four additional fields after `error=`:

```text
agent=<id|-> credential=<sha256|-> decision=<allow|deny> reason=<class|->
```

- `agent` — the `TEBAKO_AGENT_ID` identity (`-` when unmanaged).
- `credential` — the sha256 fingerprint of `TEBAKO_AGENT_CREDENTIAL`
  (`-` when none was presented).
- `decision` — `allow` when the call passed policy and was planned
  (whether or not the process succeeded), `deny` when it was refused
  before execution.
- `reason` — when denied, the refusal class: `allowlist`, `bounds`,
  `revoked`, `halted`, `credential`, `identity`, `policy` (reserved env
  names, unbindable policy), `schema` (a manifest-declared-parameter
  refusal, spec 46 §3.5), `egress` (§4.1), `quota` (§4.3), `secrets`
  (§4.2), `unknown-tool`, `io` (missing cwd), `plan`, `trust`; `-` when
  allowed.

The operator controls append `event=agent-revoke`,
`event=agent-restore`, `event=agent-halt` and `event=agent-resume`
(§6). `run-receipt` records (spec 40 §4.6) gain `agent` and
`agent_credential` fields; a receipt with an identity signs the
`tebako-run-receipt-v2` canonical payload (the v1 lines plus the two
agent lines); a receipt without one keeps the byte-identical v1 payload.

**CEF export** (`tebako audit export --format cef`, spec 40 §5.3):
one compact ArcSight CEF line per record:

```text
CEF:0|Tebako|tebako|<ver>|mcp-call|mcp-call <allow|deny>|<sev>|rt=<unix ms> suser=<agent> suid=<credential fp> act=<tool> outcome=<allow|deny> reason=<class|-> cs1Label=event cs1=mcp-call cs2Label=tool cs2=<tool> cs3Label=agent cs3=<agent> cs4Label=decision cs4=<allow|deny> cs5Label=reason cs5=<class|-> cs6Label=journal_id cs6=<journal_id> exit=<code|-> error=<code|-> duration_ms=<n> cs7Label=signature cs7=<state>
```

Severity: 3 for an allowed/other record, 7 for a tool-call denial, 8 for
a failed spawn, a `denial` event class, a `resource-kill` or an invalid
signature. The OTLP export carries the same fields as
`tebako.detail.agent`, `tebako.detail.credential`,
`tebako.detail.decision` and `tebako.detail.reason` attributes. The
redaction policy (spec 40 §5.4) applies to both.

## 6. The kill switch (operator control)

```
tebako agent list [--json]
tebako agent revoke <id> [--reason <text>]
tebako agent restore <id>
tebako agent halt [--reason <text>]
tebako agent resume
```

- `revoke <id>` writes the lock file `$TEBAKO_HOME/agents/<id>.revoked`
  (`ts=<unix>` / `reason=<token>`) and appends
  `event=agent-revoke agent=<id> reason=<token>` to the journal.
- `restore <id>` removes the lock file (idempotent: an unrevoked
  identity is reported and no record is written) and appends
  `event=agent-restore agent=<id>`.
- `halt` writes the global lock `$TEBAKO_HOME/agents/halt.lock` and
  appends `event=agent-halt reason=<token>`; `resume` removes it and
  appends `event=agent-resume`. Every `tebako mcp` call is refused with
  `reason=halted` while the lock exists.
- The locks reach a live gateway's warm worker pool (spec 46 §10):
  `revoke <id>` kills the identity's pooled workers, `halt` kills every
  pooled worker, and neither boots a replacement while the lock stands.
- A lock write that cannot be journaled is a named `EX_TEBAKO_IO` (74)
  error stating that the lock is nevertheless in place — the revocation
  is never rolled back, and it is never reported as unjournaled success.
- `list` (read-only) shows the identities, their allowlists, revoke
  state and the halt state; `--json` emits the `agent_list_schema: 1`
  document (`agent_list_schema`, `tebako_version`, `home`, `halted`,
  `halted_reason`, `agents[]`).
- The lock files are the single source of truth: an operator may remove
  or create them by hand in an emergency (the gateway re-checks on every
  call); the verbs keep the journal record in step.

The step-by-step incident runbook (revoke one identity, halt the host,
restore, evidence export, SIEM wiring) is
[`docs/agent-security-runbook.md`](../agent-security-runbook.md).

## 7. Evidence: `tebako audit report --agent <id>`

`tebako audit report --agent <id>` selects the records that name the
identity (`agent=<id>`, plus the global `agent-halt`/`agent-resume`
records) and adds an `agent_evidence` block to the report (spec 40
§5.5): the policy snapshot, lock state, `calls` / `allowed` /
`denials` / `bounds_hits` / `allowlist_denials` / `denials_by_reason`,
per-tool counts, `receipts` / `receipts_signed` / `receipts_valid`,
`revocations` / `restores` / `halts` / `resumes`, and an
`ncsc_checklist[]` of `{id, framework, item, status, evidence}`:

| id | framework | what it attests | satisfied when |
|---|---|---|---|
| `NCSC-1` | UK NCSC agentic-AI guidance | unique, attributable per-agent identity and credential | calls exist and every call's `credential` equals the policy's `credential_sha256` |
| `NCSC-2` | UK NCSC agentic-AI guidance | deny-by-default tool authorisation (allowlist) | a policy exists with an explicit allowlist (the `*` wildcard is `partial`; no policy is `gap`) |
| `NCSC-3` | UK NCSC agentic-AI guidance | least-privilege capability upper bounds (tighten-only) | the policy declares `limits:` or a bounds refusal was recorded |
| `NCSC-4` | UK NCSC agentic-AI guidance | emergency shutdown — revocation and global halt | the identity is revoked or a revocation record exists (available but unexercised is `partial`) |
| `NCSC-5` | UK NCSC agentic-AI guidance | comprehensive, tamper-evident audit logging | the journal anchor verifies (unsealed is `partial`, tampered is `gap`) |
| `EU-AI-ACT-12` | EU AI Act | Article 12 — record-keeping (automatic logging) | tool-call records exist in a verified-anchor ledger with no malformed lines |
| `EU-AI-ACT-14` | EU AI Act | Article 14 — human oversight (signed receipts, revocable authority) | attributed run receipts exist and all verify against the trusted keyring |

Statuses: `satisfied` / `partial` / `gap` / `not-exercised`. The report
stays offline: the policy document and locks are read from
`$TEBAKO_HOME/agents/` when present, and a missing policy is `gap`,
never invented.

## 8. Tests and implementation

Units in `crates/tebako-cli/src/agent.rs` (id grammar, credential
fingerprint, limits grammar, fail-closed env), `receipt.rs` (v1/v2
payload tag, round trip, legacy lines without agent keys) and
`audit_event.rs` (event classes). Integration tests in
`crates/tebako-cli/tests/mcp.rs`:

- two identities with distinct credentials and allowlists dispatch
  through one gateway; a tool outside an identity's allowlist is refused
  by name; an agent limit tightens the declared bound and a looser
  request is refused by name; the journal carries `agent`, `credential`,
  `decision` and `reason`;
- missing/wrong credentials, an unknown identity and a malformed
  `TEBAKO_AGENT_ID` fail closed (73) and the wrong credential never
  reaches the journal;
- a live stdio gateway fails closed on the very next call after
  `tebako agent revoke`; `restore`, `halt` (identity or not) and
  `resume` behave and are journaled;
- `tebako audit export --format cef` emits the tool-call CEF line
  (agent id + tool + decision/reason) and OTLP still carries the fields;
  `tebako audit report --agent <id>` renders the evidence block and the
  checklist in JSON and text;
- the §4.1 egress allowlist in `crates/tebako-cli/tests/mcp.rs`: a
  declared network grant inside the allowlist runs and stays the
  payload's own jail grant; outside it (an absent allowlist, a port
  mismatch, a CIDR that does not cover it) the call is refused by name
  (73) and journaled `reason=egress`; `agent list --json` reports the
  allowlist; the CIDR / host / port match is unit-tested in `egress.rs`;
- the §4.2 secret contract in `crates/tebako-cli/tests/mcp.rs`: a granted
  descriptor (fd 7) is read by the payload and named in the child's
  `TEBAKO_SECRET_FDS`; an ungranted descriptor is closed on exec and
  absent from the child's environment; the secret value appears in no
  environment, journal record or gateway output; a malformed
  `TEBAKO_SECRET_FDS` fails the call closed (`reason=secrets`); the
  contract parse is unit-tested in `mcp_secrets.rs`;
- the §4.3 quotas in `crates/tebako-cli/tests/mcp.rs`: `calls_per_minute`
  and `bytes` exhaustion are refused by name (73) and journaled
  `reason=quota`; two concurrent calls of one identity over the HTTP
  transport run in parallel, each in its own process with its own
  argument and its own journal record; the window, the roll and the
  three dimensions are unit-tested in `mcp_quota.rs`.

## 9. The honest boundary

- **The credential proves the process presented the token.** tebako
  verifies the sha256 against the policy at call time; custody of the
  token (how the harness was given it) is the operator's. A
  low-entropy secret is a weak credential — generate a random token.
- **Enforcement is the gateway's.** The identity policy governs calls
  made through `tebako mcp`; a payload invoked directly through the shim
  with a forged environment is outside this layer. The jail (spec 08)
  remains the containment boundary and is unchanged.
- **The kill switch is cooperative on the host.** Revocation refuses
  subsequent dispatches immediately; stopping a process already running
  a tool call is the OS sandbox's job (the resource watchdog / OS
  signals), not a gateway feature.
- **The report proves what the ledger recorded.** An unsealed journal is
  rewritable by anyone with write access; the checklist says `partial`
  for that reason. Anchor the journal (`tebako audit --seal`) for
  tamper-evidence.
- **Egress enforcement beyond admission is the jail's.** The gateway
  refuses a network grant the identity's allowlist does not cover, before
  the process exists; it cannot see or veto the sockets a payload opens
  after it starts — that is the cooperative jail (spec 08 §2) and the
  kernel-hardened tier (spec 08 §2.3). The allowlist narrows declared
  grants only; it does not create one, and an unmanaged gateway applies
  no allowlist at all.
- **Secrets are the launcher's to place.** The gateway never reads a
  secret; it passes through the descriptors its launcher named in
  `TEBAKO_SECRET_FDS`. Descriptor numbers are the launcher's choice, the
  payload can read any descriptor granted to it, and a payload that
  echoes its secret has echoed it. The contract guarantees absence from
  the environment, argv and journal — not confidentiality from the tool.
- **Quota state is a file, not a server.** The window lives in
  `$TEBAKO_HOME/agents/<id>.quota` under an advisory lock: a caller with
  write access to the store can reset it, and concurrent in-flight calls
  can overshoot a budget (§4.3). The quota is an operational guardrail,
  not an adversary-proof cap.
- **The checklist mapping is an evidence aid, not a certification.**
  `NCSC-1` … `NCSC-5` and `EU-AI-ACT-12/14` name the properties tebako
  can evidence from the ledger; an assessor's checklist may ask for more.
