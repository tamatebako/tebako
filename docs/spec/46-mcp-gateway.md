# 46 — The MCP gateway: agent-native tool execution (`tebako mcp`)

**Status: SHIPPED.** Owner: `crates/tebako-cli/src/mcp.rs` (and
`crates/tebako-cli/src/mcp_warm.rs` for the warm worker pool,
`crates/tebako-cli/src/mcp_http.rs` for the HTTP/SSE transport, and
`crates/tebako-cli/src/mcp_secrets.rs` / `mcp_quota.rs` for the secret
descriptor and quota surfaces). Discovery, the stdio MCP JSON-RPC
surface, the HTTP/SSE transport (§2.3), the JSON-lines call mode, the
tighten-only policy gate, the manifest-derived tool schemas (§3.5), the
structured result, the `event=mcp-call` journal record and the session's
warm worker pool (§10) are implemented and integration-tested. The
operator guide for the HTTP/SSE face is
[`docs/mcp-http-transport.md`](../mcp-http-transport.md). §9 names the honest boundary the gateway inherits
from the cooperative jail; the kernel-hardened tier is a companion issue,
not this spec.

## 1. The property

An agent harness should not construct `TEBAKO_JAIL`, environment,
resource limits and error parsing itself. `tebako mcp` is the product
surface over the primitives tebako already owns:

- **Discovery** — the callable tools of the installed store, with their
  payload identity, `.tfs` sha256, entrypoint, declared policy, runtime
  requirement and signature state.
- **Execution** — one call is one process launched through the normal
  tebako loader plan (`tebako_shim::dispatch::plan`: mounts, runtime
  resolution, spawn lock, interp env), never through a shell. argv is
  structural; the environment is scrubbed; the policy is composed from the
  payload's manifest request and the caller's ceilings, and the caller may
  only tighten.
- **Structured result** — exit code, named tebako error, stdout, stderr,
  duration, journal reference and the composed effective policy.
- **Audit** — every well-formed call appends one `event=mcp-call` record
  in the audit ledger's own line grammar (spec 40).
- **Warm workers** — a session keeps K pre-booted worker processes per
  (tool, runtime line, agent identity) and every call consumes one of
  them, so the loader side of the boot is amortized across the session
  (§10). One call per worker: no cross-call state, the same jail, bounds,
  journal record and result.

The gateway is daemonless and works fully offline: discovery reads the
store's manifest mirrors, and a call never fetches (a runtime absent from
the cache is the named `EX_TEBAKO_UNAVAILABLE`, 69 — install is the
explicit verb, spec 05 §4).

## 2. The CLI surface

```
tebako mcp                       stdio MCP JSON-RPC 2.0 server (default)
tebako mcp --http <loopback-addr> HTTP/SSE MCP server on a loopback socket
tebako mcp --list                human-readable discovery
tebako mcp --list --json         discovery document (`mcp_tools_schema: 1`)
tebako mcp --json                same as `--list --json`
tebako mcp --calls               JSON-lines call mode
```

The combinations are exclusive; anything else is the usage error
(`EX_USAGE`, 64). `--http` takes a numeric loopback `<ip>:<port>`
(`127.0.0.1:0` binds an ephemeral port and reports it on stderr); a
non-loopback address, a missing value or a non-numeric one is
`EX_USAGE` (64) by name. `--warm-worker` is the gateway's own hidden worker face
(§10), spawned by the warm pool — never a user surface, and never
combined with the faces above. Every `tebako mcp` invocation is a
machine-stdout verb:
the version banner and all diagnostics go to stderr; stdout carries the
protocol stream (or the discovery document, or the result lines) alone.
`--list` / `--list --json` / `--json` are read-only (spec 35 §1, spec 40
§1): no store-layout stamp, no network-config install, no journal write.
The server and `--calls` forms perform the store's normal startup checks.

### 2.1 The stdio MCP surface

One JSON-RPC 2.0 message per line on stdin, one response per line on
stdout (UTF-8, newline-delimited; no `Content-Length` framing). Blank
lines are ignored. A message with no `id` member is a notification and
never receives a response. Every response is flushed per line.

| method | result |
|---|---|
| `initialize` | `{protocolVersion: <echo of the request's protocolVersion, or "2025-06-18" when absent>, capabilities: {tools: {}}, serverInfo: {name: "tebako", version: <crate semver>}}` |
| `notifications/initialized` (and any `notifications/*`) | tolerated; no response |
| `ping` | `{}` |
| `tools/list` | `{tools: [<tool descriptor> …]}` (§3.2) |
| `tools/call` | the MCP tool result (§5.1) |
| `shutdown` | `null`, then the server exits 0 |
| `exit` | clean exit 0 (`null` result when sent with an `id`) |

stdin EOF is a clean shutdown (exit 0). An unknown request method is the
JSON-RPC error `-32601`.

### 2.2 Error classes

JSON-RPC protocol errors are returned as `{"jsonrpc":"2.0","id":…,
"error":{"code":…,"message":…}}`:

| code | condition |
|---|---|
| `-32700` | parse error (the line is not JSON) |
| `-32600` | invalid request (not an object, missing/wrong `jsonrpc`, missing `method`) |
| `-32601` | method not found |
| `-32602` | invalid params: `params` not an object, `tools/call` missing/non-string `name` or a malformed tool name, `arguments` not an object, or an argument value of the wrong JSON type (`argv` not an array of strings, `cwd` not a non-empty string, `env` not an object of strings, `limits` not an object). A member outside the gateway's four is a *parameter*: it is checked against the payload manifest's declared parameters and refused by name as a structured result (§3.5), never a protocol error |
| `-32603` | internal error (e.g. the store cannot be read during `tools/list`) |

A **well-formed** `tools/call` whose tool, policy or process fails is a
*tool result* with `isError: true` carrying the named `tebako_error`
(§5.2), never a JSON-RPC error. That includes an unknown tool name, a
tool refused by policy, a missing working directory and a process that
exited non-zero.

### 2.3 The HTTP/SSE transport (streamable HTTP)

`tebako mcp --http <loopback-addr>` serves the SAME JSON-RPC surface over
a loopback TCP socket — the streamable-HTTP MCP transport — for a client
that cannot spawn the gateway as a child. Owner:
`crates/tebako-cli/src/mcp_http.rs`; the operator guide is
[`docs/mcp-http-transport.md`](../mcp-http-transport.md).

| request | reply |
|---|---|
| `POST /mcp`, body = one JSON-RPC message | `200` + `application/json` (the response), or — with `Accept: text/event-stream` — `200` + `text/event-stream` carrying the response as one `event: message` frame (`data: <json>`) |
| `POST /mcp`, body = a notification (no `id`) | `202` + empty body |
| `GET /mcp` (`Accept: text/event-stream`) | `200` + `text/event-stream`: one `event: endpoint` frame (`data: /mcp`), then `: keepalive` comments every 15 s until the server stops |
| `shutdown` / `exit` | the reply, then the server ends (exit 0) — the stdio server's own clean shutdown |
| any other path | `404` (`{"error": …}`) |
| any other method on `/mcp` | `405` |
| a body sent chunked, or > 16 MiB | `501` / `400` |

**One policy point, both transports.** Every `POST /mcp` body is handed
to the one JSON-RPC dispatcher the stdio server uses
(`mcp::handle_message`), which calls the one per-call admission
(`execute_tool_call`): identity, halt, revocation, policy, credential,
allowlist, bounds (§4), the manifest-declared parameters (§3.5), the
egress ceiling, the quotas and the secret grants (spec 51 §4). A call
over HTTP and the same call over stdio therefore make the same decision,
return the same structured result and append the same `event=mcp-call`
record; only the framing differs. Protocol errors (`-32700` … `-32603`)
are the same JSON-RPC error objects, carried in the 200 reply's body (or
its SSE frame); an SSE-framed refusal is still a `200` with the result
object, never an HTTP error status.

**Loopback only, and an optional bearer token.** The identity model is
process-scoped (`TEBAKO_AGENT_ID` + `TEBAKO_AGENT_CREDENTIAL` from the
gateway's own environment, spec 51 §2), not per-connection, so the socket
binds a loopback address only and refuses a non-loopback peer (`403`).
With `TEBAKO_MCP_HTTP_TOKEN` set in the gateway's environment every
request must carry `Authorization: Bearer <token>` (constant-time
compare); a missing or mismatched token is `401` and is not a call — it
writes no journal record. The bound address is reported on stderr
(`tebako mcp: http listening on http://<addr>/mcp`); stdout stays idle.

**Parallel calls.** Each connection is served on its own thread, so
independent `tools/call` requests run concurrently. Each call is its own
process (a warm worker, §10, or the cold path), with its own working
directory, environment, journal record and result; what two concurrent
calls of one identity share is the quota window (spec 51 §4.3), which is
the point of a per-identity quota.

## 3. Discovery

### 3.1 The tool set

Discovery enumerates the commands the installed payloads declare —
`provides.entrypoints` exposures and `requires[].expose` exposures from
the manifest mirrors under `$TEBAKO_HOME/payloads/<name>/<version>.
manifest.yaml`, across every installed version — plus the user-tier
aliases, and resolves each through the shim's own version chain
(`tebako_shim::resolve`: `TEBAKO_<TOOL>_VERSION` → project pin → config
default → registry default). A candidate that resolves to nothing today
is omitted; a call naming it is refused by name. No network is consulted.

### 3.2 The descriptor

`tebako mcp --list --json` emits one document; `tools/list` returns the
same tool objects:

```json
{
  "mcp_tools_schema": 1,
  "tebako_version": "<crate semver>",
  "home": "<tebako home>",
  "tools": [
    {
      "name": "probe",
      "description": "Run the installed tebako tool \"probe\" (payload probe 1.0.0) — argv is passed structurally, never through a shell.",
      "inputSchema": { /* §3.3 */ },
      "payload": {"name": "probe", "version": "1.0.0"},
      "digest": {"sha256": "<64 lowercase hex>"},
      "entrypoint": {"name": "probe", "path": "/app/bin/probe"},
      "runtime_requirement": {"engine": "ruby", "constraint": ">= 3.3, < 5.0"},
      "signature": {"state": "unsigned", "keyid": null, "mechanism": null},
      "bounds": { /* §3.4: the manifest's declared capability upper bounds */ },
      "effective_policy": { /* §4.4; at discovery: the declared baseline */ }
    }
  ]
}
```

| field | meaning |
|---|---|
| `name` | the callable shim / command name |
| `payload.name`, `payload.version` | the resolved installed payload record |
| `digest.sha256` | the payload image's sha256: the install-time trust-anchor sidecar (`<version>.tfs.sha256`, spec 05 §4), else the computed image digest; `null` when neither is readable |
| `entrypoint.name`, `entrypoint.path` | the declared entry (`path` is `null` for an exposed spawn-edge name) |
| `runtime_requirement` | the entry's declaration as one object or an `any_of` array (`{engine, constraint, implementation?, abi?}`); a spawned-runtime edge's requirement; `null` for a zero-runtime/native entry or a provider-resolved executable edge |
| `signature.state` | `unsigned` (manifest `identity.signing.state: unsigned`), `verified` (signed AND the signer resolves in this store's verification keyring — trusted keyring, pins and embedded roots, spec 09 §4/§9), or `unverified` (signed but the signer is not trusted here today); `keyid` and `mechanism` (`openpgp`) ride along when signed |
| `bounds` | the tool manifest's declared capability **upper bounds** in compact form (§3.4) |
| `effective_policy` | the policy object of §4.4 — at discovery, the payload's declared manifest request composed with no caller tightening (`source: "manifest"`, or `null`/empty when the payload declares none) |

`mcp_tools_schema` is `1` forever: extensions add keys, never retype or
rename one.

### 3.3 The input schema

Every tool advertises the same minimal stable `inputSchema`:

```json
{
  "type": "object",
  "properties": {
    "argv": {"type": "array", "items": {"type": "string"}},
    "cwd": {"type": "string"},
    "env": {"type": "object", "additionalProperties": {"type": "string"}},
    "limits": {
      "type": "object",
      "properties": {
        "cpu_seconds": {"type": "integer", "minimum": 1},
        "memory": {"oneOf": [
          {"type": "integer", "minimum": 1},
          {"type": "string"}
        ]},
        "processes": {"type": "integer", "minimum": 1},
        "wall_seconds": {"type": "integer", "minimum": 1}
      },
      "additionalProperties": false
    }
  },
  "additionalProperties": false
}
```

- `argv` — payload arguments, one string per argv token, passed
  structurally (never joined, never interpolated by a shell). The
  gateway never parses loader flags (`--jail`, `--mount`, …) out of it;
  every token is the payload's.
- `cwd` — the process working directory; relative values resolve against
  the server's cwd; absent = the server's cwd. A missing or non-directory
  value is the named `EX_TEBAKO_IO` (74) refusal.
- `env` — extra environment entries (string values). Reserved names are
  refused with `EX_TEBAKO_JAIL` (73): `PATH`, every `TEBAKO_*` name, and
  the dynamic-loader variables (`LD_PRELOAD`, `LD_LIBRARY_PATH`,
  `DYLD_INSERT_LIBRARIES`, `DYLD_LIBRARY_PATH`,
  `DYLD_FORCE_FLAT_NAMESPACE`, `DYLD_FRAMEWORK_PATH`,
  `DYLD_FALLBACK_LIBRARY_PATH`, `DYLD_FALLBACK_FRAMEWORK_PATH`).
- `limits` — resource ceilings, parsed through the one spec 08 §2.2
  grammar (`tpkg::ResourceBounds::parse`: JSON numbers pass their decimal
  text; strings pass verbatim so `memory` accepts `256M`). Unknown keys,
  zero, overflow, non-numeric values and a unit suffix on a non-memory
  key are refused with `EX_TEBAKO_JAIL` (73) and the grammar's own
  message.

### 3.4 The declared bounds

`bounds` surfaces the manifest's declared capabilities as the ceiling a
call may never exceed (spec 51 §4, tighten-only):

```json
{
  "filesystem": {"default": "deny", "roots": [{"host": "/work", "mount": "/w", "access": "ro"}]},
  "network": [{"host": "example.com", "port": 443}],
  "resources": {"cpu_seconds": 60, "memory": 268435456, "processes": 64, "wall_seconds": 30}
}
```

`filesystem.default` is `open` / `deny` / `null` (no declared policy),
`roots` the declared mounts, `network` the declared peer grants, and
`resources` the four resource bounds (`null` where unbounded, memory in
bytes). The same facts appear in `effective_policy`; `bounds` is the
stable, minimal shape for an agent harness to read. A call whose
`limits` (or whose agent policy's `limits:`, spec 51 §4) exceed a
declared bound is refused **by name** with `EX_TEBAKO_JAIL` (73) — never
silently clamped.

### 3.5 The manifest-declared parameters

The payload manifest's entrypoint may declare its call surface
(`provides.entrypoints[].params`, spec 03 §2.2, additive — schema_minor
22): a list of `{name, type, description?, required?, argv?}` entries, the
ONE declaration a tool author writes. The gateway derives the tool's
`inputSchema` from it and binds the call's arguments to the entrypoint's
argv — never inventing a parameter the manifest does not declare:

- `tools/list` / `--list --json`: the `inputSchema.properties` object
  carries one property per declared parameter — its declared `type`
  (`string` | `integer` | `boolean`) and `description` — beside the
  gateway's own `argv`, `cwd`, `env` and `limits`. A declared
  `required: true` parameter appears in the schema's `required` array.
  A payload that declares no parameters advertises the §3.3 base schema
  unchanged.
- A `tools/call`'s `arguments` member outside the gateway's four is bound
  to the parameter of that name. Its JSON type must be the declared type
  (`string` ↔ `string`, `integer` ↔ an integer number, `boolean` ↔
  `true`/`false`). Each parameter contributes its argv tokens in
  declaration order — by default `--<name>` then the value for
  `string`/`integer`, and `--<name>` alone for a `boolean` that is
  `true` (a `false` boolean contributes nothing); a declared `argv:`
  template replaces the default, `{value}` being the rendered value. The
  caller's `argv` tokens follow the declared-parameter tokens.
- **An undeclared parameter is refused by name**: `EX_TEBAKO_MANIFEST`
  (65) as a structured result (never a JSON-RPC error), naming the
  argument and the parameters the manifest declares — `argument 'colour'
  is not declared by tool 'probe' — the payload manifest's entrypoint
  declares: pattern, count`. A missing `required` parameter and a value
  of the wrong JSON type are refused the same way, by name. The refusal
  is journaled (`decision=deny reason=schema`) like any other refusal
  before execution.

Declared parameters compose with everything else unchanged: the caller's
`argv`, `cwd`, `env` and `limits` keep their §3.3 meaning, the composed
argv is validated against the jail and the loader plan exactly as a bare
`argv` is, and a warm worker (§10) runs the same binding on the job it
is handed.

## 4. Policy composition (the tighten-only rule)

### 4.1 The composition

The payload's manifest request (`provides.capabilities.host`: default,
mounts, network grants, resources, argument files — spec 08 §4) is the
base policy. The caller's only policy input is `limits`: it becomes a
tightening jail (`default: open`, the requested `resources`) through the
spec 08 algebra (`tpkg::jail::effective` → `intersect`): per resource
key the tighter bound wins, the manifest's default, mounts, network
grants and argument-file rules are untouched. The caller cannot add a
grant, open the default, or change the network axis.

The composition's source label is spec 08's vocabulary: `manifest` (no
caller ceilings), `user` (caller ceilings over an undeclared payload
policy — the caller is the "user" of spec 08 §2), or `manifest+user`.
`effective_policy.source` and `TEBAKO_JAIL_SOURCE` always agree.

### 4.2 The tighten-only gate

A resource bound the payload declares is a ceiling, not a hint. For each
key in the caller's `limits`:

- payload declares a bound `d` and caller requests `c` with `c > d` →
  **refused** with `EX_TEBAKO_JAIL` (73), naming the key, the requested
  value and the declared bound (`limits.wall_seconds = 300 is looser than
  the payload's declared bound 30 …`). Never silently clamped to `d`.
- `c <= d` → accepted; the effective bound is `c`.
- payload declares no bound for that key → any valid `c` is accepted
  (tightening an unbounded axis).

This is deliberately stricter than the dispatch flags' silent
intersection (`tebako run --jail`): the gateway's contract is that a
caller asking for more than the payload allows is told so by name.

### 4.3 The hand-off environment

When the composed policy is not trivially open, the call exports, through
the loader plan's env:

- `TEBAKO_JAIL` — the composed env spec (`tpkg::HostJail::to_env_spec`,
  including the `resources:` directive);
- `TEBAKO_JAIL_SOURCE` — the source label;
- `TEBAKO_JAIL_JOURNAL` — `$TEBAKO_HOME/journal.log`.

When the caller tightened anything, `TEBAKO_JAIL_TIGHTENING` carries the
caller's tightening spec (the hereditary ceiling, spec 32 §4), exactly as
the dispatcher does. `argument_files: auto-allowed` argument files are
resolved against the call's `cwd`. The composed spec is bind-validated
before the process is planned (`HostPolicy::bind` on POSIX); a grant whose
host path cannot bind is the named 73 refusal.

### 4.4 The effective-policy object

```json
{
  "source": "manifest" | "user" | "manifest+user" | null,
  "jail": "<TEBAKO_JAIL env spec>" | null,
  "default": "open" | "deny" | null,
  "mounts": [{"host": "/x", "mount": "/w", "access": "ro"}],
  "network": [{"host": "example.com", "port": 443}],
  "resources": {"cpu_seconds": 60, "memory": 268435456, "processes": 64, "wall_seconds": 30},
  "argument_files": {"auto": false, "files": ["/abs/path"]}
}
```

`jail` is the exact `TEBAKO_JAIL` value applied (`null` when nothing is
exported: no policy, or a trivially open one). `resources` always carries
the four keys, `null` where unbounded; `memory` is always bytes. With no
policy at all, every field is `null`/empty.

### 4.5 The process environment and PATH

A call is spawned with an **empty** environment rebuilt from scratch:

1. an allowlist from the server's own environment — `HOME`, `TMPDIR`,
   `TEMP`, `TMP`, `USER`, `LOGNAME`, `LANG`, `LC_ALL`, `LC_CTYPE`, `TZ`,
   `SYSTEMROOT`, `COMSPEC`, `PATHEXT`, `WINDIR`, `TEBAKO_OFFLINE`;
2. `PATH` = the packaged binaries only: the payload's declared entrypoint
   bin directories (the materialized `.tree/` host directories for a
   zero-runtime dispatch; the in-VFS directories for a runtime dispatch),
   and nothing from the host `PATH` (empty string when the payload
   declares none). The runtime driver still prepends co-mounted
   dependencies' declared bin dirs (spec 22 §3.2);
3. the caller's `env` (validated, reserved names refused);
4. the loader plan's env (contract variables, `TEBAKO_JAIL*`, interp
   env) — the loader's values win over caller entries.

Host credentials (the agent harness's own tokens and `TEBAKO_*` secrets)
therefore never reach the payload.

### 4.6 One process, through the loader

The gateway resolves the tool with `tebako_shim::resolve`, composes the
jail env above, and calls `tebako_shim::dispatch::plan` with the payload
argv, `allow_download = false` (cache-only) and the trust bridge
(`tebako_shim::trust::apply`). The resulting `ExecPlan`'s program and
argv are spawned directly (`std::process::Command`, no shell), with stdin
bound to the null device, stdout/stderr captured, and the working
directory set to the call's `cwd`. No daemon is started. A session may
instead run the call in a warm worker (§10): the spawn shape is the same,
performed inside the worker process on the plan core its boot prepared.

### 4.7 Agent identity policy (spec 51)

With `TEBAKO_AGENT_ID` in the gateway's environment the gateway runs as
that agent identity (spec 51 §3):

- the identity's policy document `$TEBAKO_HOME/agents/<id>.yaml` is
  loaded on **every call** — a revocation (`agents/<id>.revoked`) or the
  global halt lock (`agents/halt.lock`) written by `tebako agent revoke`
  / `tebako agent halt` takes effect on the very next dispatch of an
  already-running gateway;
- `TEBAKO_AGENT_CREDENTIAL` must hash (`sha256`, lowercase hex) to the
  policy's `credential_sha256`; a missing or mismatched credential is
  refused by name (`reason=credential`);
- the tool must be in the policy's deny-by-default `tools:` allowlist
  (exact names, or the explicit `*` wildcard); a tool outside it is
  refused by name **before the tool is resolved** (`reason=allowlist`);
- the policy's `limits:` are a tighten-only ceiling over the payload's
  declared bounds: a looser agent limit is refused by name
  (`reason=bounds`), and the caller's `limits` may only tighten the
  result. The composed ceilings become the `manifest+user` effective
  policy exactly as §4.1 describes.

Further identity ceilings ride the same policy document (spec 51 §4):

- **Egress** (`agent.network.allow`, spec 51 §4.1) — a deny-by-default
  allowlist over the payload's declared `capabilities.host.network`
  grants. A declared grant outside it is refused by name
  (`reason=egress`, 73) before a process is planned; an absent allowlist
  denies every declared grant. The allowlist is a ceiling, never a grant:
  a grant inside it stays the declared grant.
- **Secrets** (`agent.secrets`, spec 51 §4.2) — the secret names the
  identity may receive by inherited file descriptor (`TEBAKO_SECRET_FDS`).
  The gateway hands the payload the granted descriptors only, marks every
  other secret descriptor close-on-exec, and puts no value in any
  environment, argument or journal record.
- **Quotas** (`agent.quotas`, spec 51 §4.3) — `calls_per_minute`,
  `bytes` and `wall_seconds` over one fixed 60-second window. An
  exhausted dimension is refused by name (`reason=quota`, 73) before a
  process is planned.

A malformed `TEBAKO_AGENT_ID` is refused (fail closed, `reason=identity`).
With no `TEBAKO_AGENT_ID` the gateway behaves exactly as §1–§7 describe
(an unmanaged process): no identity means no egress ceiling, no secret
grant, no quota. The journal record carries `agent`,
`credential`, `decision` and `reason` (§7); the refusals are
`EX_TEBAKO_JAIL` (73) results naming the agent and the tool. The policy
document grammar, the operator verbs and the runbook are spec 51.

## 5. The structured result

### 5.1 The MCP tool result

```json
{
  "content": [{"type": "text", "text": "<stdout, else stderr, else the error message>"}],
  "structuredContent": { /* §5.2 */ },
  "isError": false
}
```

`isError` is `true` when `tebako_error` is non-null or `exit_code` is not
0. The single text block is the error message when the loader/policy
refused, else `stdout` when non-empty, else `stderr`, else `""`.

### 5.2 The structured payload

| field | type | meaning |
|---|---|---|
| `exit_code` | integer or `null` | the process exit code (128 + signal on a POSIX signal death); `null` when no process ran |
| `tebako_error` | `null` or `{code, name, message}` | a named loader/policy error: the spec 06 §4 numeric code, its name (`EX_TEBAKO_JAIL`, …) and the message |
| `stdout` | string | the process's captured stdout (UTF-8 lossy) |
| `stderr` | string | the process's captured stderr (UTF-8 lossy) |
| `duration_ms` | integer | wall time spent handling the call |
| `journal_ref` | `null` or `{path, line}` | the `event=mcp-call` record this call appended (§7); `null` only for a protocol-invalid request (not journaled) |
| `effective_policy` | object | the §4.4 policy object actually applied |

A process that ran and exited non-zero has `exit_code: <n>` and
`tebako_error: null` — the tool's own failure is the tool's, not a
loader error.

### 5.3 The JSON-lines form (`--calls`)

`tebako mcp --calls` reads one flat JSON object per line on stdin:

```json
{"tool": "probe", "argv": ["--flag"], "cwd": "/work", "env": {"K": "V"}, "limits": {"wall_seconds": 10}}
```

`tool` is required; `argv`, `cwd`, `env` and `limits` follow §3.3 (any
unknown member is invalid). One result line is written per input line:

```json
{"mcp_call_schema": 1, "tool": "probe", "is_error": false,
 "exit_code": 0, "tebako_error": null, "stdout": "…", "stderr": "…",
 "duration_ms": 12, "journal_ref": {"path": "…/journal.log", "line": 5},
 "effective_policy": {…}}
```

The seven structured fields are flat at the top level alongside
`mcp_call_schema`, `tool` and `is_error`. A line whose JSON or argument
shape is invalid is an `EX_USAGE` (64) result line (`journal_ref: null`,
no journal record); a policy refusal is `EX_TEBAKO_JAIL` (73); an unknown
tool, or an argument the payload manifest's entrypoint does not declare
(§3.5), is `EX_TEBAKO_MANIFEST` (65) and is journaled; a tool process
failure is the process's own `exit_code` with `is_error: true`. A member
outside the gateway's four (`argv`, `cwd`, `env`, `limits`) is a declared
parameter, never a structural error. The mode processes every
line and exits 0 at EOF (an I/O error on stdin is 74).

## 6. Named errors and exit codes

The gateway reuses the spec 06 §4 set — no new codes:

| code | name | gateway use |
|---:|---|---|
| 64 | `EX_USAGE` | CLI usage; a structurally invalid `--calls` line |
| 65 | `EX_TEBAKO_MANIFEST` | unknown/unresolvable tool; a manifest/dispatch refusal (including a parameter the manifest does not declare, §3.5) |
| 69 | `EX_TEBAKO_UNAVAILABLE` | the tool is disabled or its runtime is not cached (calls never fetch) |
| 70–72 | `EX_TEBAKO_SHA` / `_SIGNATURE` / `_TRUST` | resolution failures carried through from the loader |
| 73 | `EX_TEBAKO_JAIL` | malformed/unknown/out-of-range or looser `limits`; reserved `env` names; an unboundable policy; an identity policy refusal (`reason=allowlist\|bounds\|revoked\|halted\|credential\|identity\|policy\|egress\|quota\|secrets`) |
| 74 | `EX_TEBAKO_IO` | missing `cwd`; spawn failure; stdin/stdout I/O failure |
| 75 | `EX_TEBAKO_CONTRACT` | a runtime contract refusal from the plan |

JSON-RPC `-326xx` codes (§2.2) are the protocol layer and are distinct
from these named codes.

## 7. Audit

Every well-formed call — a `tools/call` whose protocol shape validated,
or a `--calls` line whose shape validated, including an unknown-tool or
policy-refused call — appends exactly one record to
`$TEBAKO_HOME/journal.log` in the spec 40 §2.1 line grammar:

```text
<unix seconds> event=mcp-call tool=<name> payload=<name|-> version=<version|->
  digest=<sha256|-> policy=<TEBAKO_JAIL spec|-> source=<manifest|user|manifest+user|->
  limits=<resources spec|-> exit=<code|-> duration_ms=<n>
  outcome=<executed|refused|failed> error=<code|->
  agent=<id|-> credential=<sha256|-> decision=<allow|deny> reason=<class|->
```

(One line in the file; wrapped here for reading.) Fields carry no
whitespace (the jail spec and resource spec grammars exclude it; other
tokens are sanitized); absent values are `-`.

- `policy` is the exact `TEBAKO_JAIL` value applied; `limits` is the
  composed `resources:` payload (`cpu_seconds=…,memory=…,processes=…,
  wall_seconds=…`, memory in bytes) or `-`.
- `outcome`: `executed` — the process ran and exited (any exit code);
  `refused` — no process launched (unknown tool, policy refusal, plan
  failure, missing cwd); `failed` — the process could not be spawned.
- `error` is the named code when `tebako_error` is present, `-`
  otherwise; `exit` is the process exit code when it ran, `-` otherwise.
- `agent` is the `TEBAKO_AGENT_ID` identity (`-` without one),
  `credential` the sha256 fingerprint of `TEBAKO_AGENT_CREDENTIAL`
  (`-` when none was presented — the credential itself never enters the
  ledger), `decision` is `allow` for a call that passed policy and was
  planned (whether or not the process succeeded) and `deny` for a call
  refused before execution, and `reason` is the refusal class when
  denied: `allowlist`, `bounds`, `revoked`, `halted`, `credential`,
  `identity`, `policy`, `schema` (a manifest-declared-parameter refusal,
  §3.5), `egress`, `quota`, `secrets`, `unknown-tool`, `io`, `plan`,
  `trust` (`-` when allowed). Spec 51 §5 defines the vocabulary; the CEF export
  (spec 40 §5.3) projects it for SIEM ingestion.
- `journal_ref` in the result is the appended record's `{path, line}`
  (1-based line in the journal file).

Protocol-invalid requests (JSON-RPC errors, structurally invalid
`--calls` lines) are answered without a record — they are not calls. The
write is best-effort, like every journal writer: a failed append never
fails the call. `tebako audit --event mcp-call` queries the records.

## 8. Tests and implementation

Owner: `crates/tebako-cli/src/mcp.rs`; the machine contracts are
`docs/spec/schemas/mcp-gateway.yaml`. Integration tests live in
`crates/tebako-cli/tests/mcp.rs`:

- discovery lists a fixture payload's digest, entrypoint, declared policy
  and signature state (unsigned and signed-but-unverified), and
  `--json` alone equals `--list --json`;
- the stdio server round-trips `initialize` / `notifications/initialized`
  / `tools/list` / `tools/call` / `shutdown`, keeps stdout pure protocol
  JSON, scrubs host credentials, restricts `PATH` to the packaged bin
  dir and records the call in the journal with a matching `journal_ref`;
- a tighter ceiling is accepted and becomes the effective policy; a
  looser bound, zero, an unknown key, a bad memory unit, `PATH` and
  `TEBAKO_*` env are refused with 73; an unknown tool is refused with 65
  naming it; a tool process failure is an `isError` result with its exit
  code;
- JSON-RPC protocol errors (`-32700`, `-32601`, `-32602`) are errors while
  policy refusals and unknown tools stay structured results; `--calls`
  structural errors are `EX_USAGE` lines; protocol-invalid requests write
  no journal record;
- the HTTP/SSE transport (§2.3): the same four calls (an executed call, a
  bounds refusal, an allowlist refusal, an unknown tool) over stdio and
  over `POST /mcp` (JSON-framed and SSE-framed) produce identical
  structured results and identical `event=mcp-call` records, and the same
  `tools/list`; `GET /mcp` answers the `event: endpoint` frame; with
  `TEBAKO_MCP_HTTP_TOKEN` set a missing or mismatched bearer token is a
  `401` that writes no journal record; a non-loopback `--http` bind is a
  named 64 refusal;
- the manifest-declared parameters (§3.5): the tool's `inputSchema`
  carries the declared properties, types and `required` array; declared
  arguments bind to argv (default and custom `argv:` templates), compose
  with the caller's `argv`, and an undeclared parameter, a wrong type and
  a missing required parameter are refused by name (65, journaled
  `reason=schema`);
- the agent identity's egress allowlist (spec 51 §4.1): a declared grant
  inside the allowlist runs (and stays the payload's own `TEBAKO_JAIL`
  grant); a grant outside it — an empty allowlist, a port mismatch, a
  CIDR that does not cover it — is refused by name (73) and journaled
  `reason=egress`; secrets (spec 51 §4.2): a granted descriptor is read by
  the payload, an ungranted one is closed on exec, the value appears in
  no environment, journal record or gateway output, and a malformed
  `TEBAKO_SECRET_FDS` fails the call closed (`reason=secrets`); quotas
  (spec 51 §4.3): `calls_per_minute` and `bytes` exhaustion are refused
  by name and journaled `reason=quota`; two concurrent `tools/call`
  requests over HTTP run in parallel, each in its own process with its
  own argument and its own journal record;
- the warm worker pool (§10) on fixture payloads: a call made through a
  worker has a fresh worker process per call (one worker, one call), the
  same result — exit code, stdout, effective policy, bounds — and the
  same `event=mcp-call` journal record as the cold path, `TEBAKO_MCP_WARM
  =0` sends every call down the cold path (the payload's parent is the
  gateway itself), two agent identities never share a worker (each
  gateway's pool is its own, and a revocation of one identity leaves the
  other's pool and calls untouched), and a revocation or halt written
  mid-session kills the identity's pooled workers and the next call fails
  closed with `reason=revoked` / `reason=halted`.

## 9. The honest boundary

- **Cooperative-code jail.** The jail is the existing userland TFS policy
  (spec 08 §1–§2): it confines well-behaved payloads and the processes
  they spawn through the mounted runtime; it is not a kernel sandbox. The
  kernel-hardened tier is a separate issue.
- **Bounds are enforced by the runtime driver.** `cpu_seconds`, `memory`,
  `processes` and `wall_seconds` reach the process as the `TEBAKO_JAIL`
  env spec and are installed by the runtime driver (spec 08 §2.2) for a
  runtime payload. A zero-runtime entry has no driver: the gateway
  composes, validates and exports the bounds exactly as declared, but
  there is no driver in that process to install them — the preload-only
  arm is PLANNED in spec 08 §2.2, never implied here.
- **Trust is install-time.** Discovery reports the signature state from
  the manifest mirror and the current keyring; the store's `.sha256`
  anchor is what a call runs (spec 09 §4: verification happens at
  fetch/install, never per run). The gateway never re-verifies per call
  and never fetches.
- **No shell, no network from the loader.** The process is spawned
  directly; the loader is cache-only. The payload's own network access is
  governed by its manifest's `network` grants under a `deny` default
  (spec 08 §2) — under `open` the jail's network axis is as open as the
  filesystem axis.
- **`PATH` restriction is not a sandbox.** Restricting `PATH` to the
  packaged bins removes the host-PATH leak; an absolute host path is
  still governed by the jail policy, not by `PATH`.
- **Output is captured in memory.** stdout/stderr are returned whole in
  the result; there is no cap in this slice.
- **The warm pool amortizes the loader, not the interpreter.** §10
  pre-boots the loader side of a call (resolution + the plan's
  call-independent core) in a fresh worker process; every call still
  starts a fresh payload process, so the interpreter's own boot is a
  cold start per call by design.
- **Egress is a ceiling checked at admission.** The gateway checks every
  network grant a payload DECLARES against the identity's allowlist and
  refuses a grant outside it before a process is planned; a grant inside
  the allowlist is the payload's own jail network axis (spec 08 §2), and
  the gateway makes no outbound connection of its own for a call (the
  loader is cache-only). Whether the payload's actual sockets honour the
  grant is the cooperative jail's answer (spec 08 §9) and the
  kernel-hardened tier's (spec 08 §2.3) — a payload that opens a socket
  outside its declared grants is a jail violation, not a gateway one. The
  allowlist does not create a grant.
- **Secret custody is the launcher's.** The gateway never reads a secret
  value: it passes the granted descriptors through and names them in the
  child's `TEBAKO_SECRET_FDS`; the launcher's choice of descriptors and
  the payload's handling of the bytes it reads are the operator's. A
  granted descriptor is readable by the payload process (that is the
  contract) and the payload may print it — the gateway cannot un-know
  what the tool chooses to emit. On a platform without inherited
  descriptors the call is refused rather than run without its granted
  secrets.
- **The HTTP face is one session, one identity.** There is no
  per-connection identity or per-connection session id: the whole server
  runs as the identity in its own environment. A multi-identity HTTP
  front end is a supervisor running one gateway per identity.
- **A burst may overshoot a quota by the calls in flight.** The quota
  check and the charge are separate locked steps: concurrent calls of one
  identity can each pass the check before the first charge lands. The
  budget is enforced against a running total, not a reservation.
- **A pooled worker's resolution is its boot's snapshot.** A payload
  version or runtime installed mid-session is picked up by the next
  worker boot, not by an already-pooled worker: each call consumes a
  worker, so a change is visible within K calls. Nothing a per-call
  *decision* reads is snapshotted — the identity policy, the kill-switch
  locks, the caller's `limits`, `cwd` and argument files are read per
  call in the worker.

## 10. The warm worker pool {#warm}

A session gateway (`tebako mcp` in serve or `--calls` mode) keeps K
pre-booted worker processes per **(tool, runtime line, agent identity)**
for the session's lifetime — and never beyond it: the pool lives inside
the gateway process, nothing is installed or registered, and no daemon
outlives the session. Owner: `crates/tebako-cli/src/mcp_warm.rs`
(spawned by the two session modes of `crates/tebako-cli/src/mcp.rs`).

- **A worker is a real process.** The gateway spawns `tebako mcp
  --warm-worker` (a hidden face of the same binary — the gateway's own
  child, never a user surface) with the gateway's environment, home and
  working directory. Its boot runs the cold path's
  `tebako_shim::resolve::resolve` and
  `tebako_shim::dispatch::plan_parts` — the tool resolution and the
  call-independent core of the loader plan (program, argv prefix, mount
  triples, runtime resolution, spawn lock, interp/profile/JIT env) —
  then answers `ready` and waits for its one job.
- **One call per worker — no cross-call state.** A call consumes exactly
  one ready worker. The gateway writes one job line (the call's `tool`
  and `arguments` object) on the worker's stdin; the worker's own process
  runs the ordinary execution path — spec 51 admission (identity, halt,
  revocation, policy, credential, allowlist), the tighten-only gate
  (§4.2), jail composition and bind validation (§4.3),
  `PlanParts::finish` with this call's `argv` and jail env, the trust
  bridge, the spawn with the scrubbed environment and packaged `PATH`
  (§4.5), the capture and the `event=mcp-call` journal record (§7) —
  writes one result line and exits. Nothing a decision reads is baked
  into the prepared core: the identity, the caller's `limits`, the `cwd`
  and the auto-resolved argument files are read per call, in the worker.
- **Lazy warm-up.** Nothing boots until the first call of a key; that
  call boots K workers (default 2; `TEBAKO_MCP_WARM_WORKERS` overrides,
  clamped to 16), uses one and leaves the rest pooled. Each consumed
  worker is replaced in the background, so a call never pays for the next
  boot. A key whose boot the cold path would refuse (an unknown tool, an
  unresolvable runtime) warms nothing, and is remembered for the session
  so it never boots a worker again.
- **Kill switch and identity isolation** (spec 51 §6). The pool key
  carries the agent identity: two identities never share a worker, and a
  worker whose environment identity disagrees with the identity it was
  booted for refuses to boot. `tebako agent revoke <id>` kills that
  identity's pooled workers and `tebako agent halt` kills every one — the
  gateway sweeps the kill-switch locks before each dispatch and a monitor
  thread re-reads them (100 ms) while the session is alive. The revoked
  identity's next call is the ordinary `reason=revoked` refusal (§4.7):
  it fails closed, and no worker of that identity survives it.
- **Off switch and fallback.** `TEBAKO_MCP_WARM=0` disables the pool —
  every call takes the cold path exactly as §4.6 describes. A worker
  that cannot take the job (a refused boot, a dead or unreachable
  worker, a refused job) is never a call failure: the call takes the
  cold path and returns what the cold path returns. Once a job has been
  delivered, the call is never retried: a worker that dies mid-call is
  the named `EX_TEBAKO_IO` (74) result, journaled `reason=io` — at most
  one execution of any call.
- **The result, the journal and the receipt are the cold path's own.**
  The worker returns the flat `mcp_call_schema` object (§5.3) the cold
  path produces; the gateway renders `mcp_result()` / the `--calls` line
  from it. `duration_ms` is measured end to end by the gateway (for a
  warm call it includes the worker round trip); the worker's own
  `duration_ms` in the journal record is measured from job receipt.
- **The worker protocol is internal.** The gateway ⇄ worker lines
  (`tebako_mcp_warm_worker: 1` JSON on the worker's stdin/stdout pipes,
  the worker's stderr inherited as diagnostics) live inside one gateway
  process tree. It is not a published ABI and no other component speaks
  it.
