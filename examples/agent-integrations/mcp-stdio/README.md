# MCP stdio harness (`tebako mcp`)

An MCP-speaking agent harness — Claude Desktop, Cursor, or any JSON-RPC
2.0 stdio client — drives the installed payload tools through
[`tebako mcp`](../../../docs/spec/46-mcp-gateway.md). The harness needs
no tebako flags: it starts `tebako mcp`, asks for `tools/list`, and calls
tools with a `limits` object that may only tighten the payload's declared
policy.

## Files

| file | role |
|---|---|
| `mcp_client.py` | a minimal generic MCP stdio client: sends a session file's JSON-RPC lines one at a time (newline-delimited, no `Content-Length` framing), awaits each `id`-carrying request's response, prints it, returns the server's exit status |
| `mcpServers.json` | the Claude Desktop / Cursor `mcpServers` snippet |
| `recipe.sh` | the hermetic end-to-end recipe: install → discovery → session → journal → untrusted fixture → offline |
| `transcript.txt` | the recorded, deterministic recipe output (the smoke diffs against it) |

## Wiring the harness

Copy the `mcpServers` block from `mcpServers.json` into Claude Desktop's
`claude_desktop_config.json` or Cursor's `~/.cursor/mcp.json`:

```json
{
  "mcpServers": {
    "tebako": {
      "command": "tebako",
      "args": ["mcp"],
      "env": { "TEBAKO_OFFLINE": "1" }
    }
  }
}
```

`tebako` must be on the harness's `PATH`. The payloads the server lists
are the ones installed in `TEBAKO_HOME` (default `~/.tebako`); a call
never fetches — install is the explicit verb (`tebako install …`), so
`TEBAKO_OFFLINE=1` is safe for the harness's own environment. Discovery
without a harness: `tebako mcp --list --json` (the
`mcp_tools_schema: 1` document). JSON-lines harnesses that do not speak
MCP use `tebako mcp --calls` with one call object per line.

## The recipe

```sh
cargo build -p tebako-cli -p tebako-shim -p tebako-runtime-launcher \
            -p libtfs-preload -p tfs-cli -p tebako-agent-fixture-tool
bash examples/agent-integrations/mcp-stdio/recipe.sh
```

It builds the shared hermetic fixture (see
[`../README.md`](../README.md)): a local `file://` registry with the
signed payload `agent-check 1.0.0`, a locally-built runtime pair, and
the untrusted fixture `untrusted-tool 1.0.0`. Then:

1. `tebako install local/agent-check@1.0.0` — the registry row declares
   the OpenPGP signature; the install verifies it against the trusted
   keyring (`signature verified (signer …)`) and registers the shim;
2. `tebako mcp --list --json` and `tools/list` — the tool descriptor
   reports `signature.state: verified` and the declared policy
   (`deny;resources:cpu_seconds=30,processes=64,wall_seconds=60`);
3. `tools/call` `show input.txt` with `cwd` = the workdir and
   `limits` = `{cpu_seconds: 10, processes: 16, wall_seconds: 45}` — the
   argument file is granted read-only (`@<workdir>/input.txt` in the
   effective jail), the tool answers `SHOW:OK bytes=22`;
4. `tools/call` `peek` with `env: {"AGENT_CHECK_PEEK": <secret>}` — the
   secret is not an argv token, so the argument-file rule does not grant
   it: the process exits 13 with `PEEK:DENIED errno=13` and the journal
   records `event=jail-deny path=<secret> op=read source=manifest+user`;
5. `tools/call` `spin` with `limits: {wall_seconds: 15}` — the wall
   watchdog kills the process group: exit 137, the named stderr line,
   `event=jail-resource bound=wall_seconds value=15 op=kill cause=wall`;
6. `tools/call ghost-tool` — a structured tool result with
   `tebako_error: {code: 65, name: EX_TEBAKO_MANIFEST}`;
7. `tools/call` `version` with `limits: {wall_seconds: 999}` — refused
   `EX_TEBAKO_JAIL` (73): a caller may only tighten the declared bound
   of 60;
8. `tebako install local/untrusted-tool@1.0.0` (against an empty local
   `TEBAKO_ANCHOR_BASE`) — refused `EX_TEBAKO_TRUST` (72): the signer is
   not in this store's keyring;
9. `TEBAKO_OFFLINE=1`: the installed payload re-installs as a cache hit
   (exit 0), an uncached payload is refused `EX_TEBAKO_UNAVAILABLE` (69),
   and a `tools/call` still answers from the cache.

The five `tools/call` requests append five `event=mcp-call` records to
`$TEBAKO_HOME/journal.log` (`tebako audit --event mcp-call`).

## Recorded transcript

```console
$ bash examples/agent-integrations/mcp-stdio/recipe.sh
== agent-integrations: mcp-stdio (tebako mcp, spec 46)
   install                  agent-check 1.0.0 — signature verified (signer <keyid>)
   discovery                tool=agent-check signature=verified policy=deny;resources:cpu_seconds=30,processes=64,wall_seconds=60
   call show                exit=0 SHOW:OK bytes=22 path=input.txt (argument file granted read-only)
   call peek                exit=13 PEEK:DENIED errno=13 path=<root>/secret/host-secret.txt (host read outside the grant)
   call spin                exit=137 (wall_seconds=15 watchdog; effective bound 15)
   call unknown tool        refused EX_TEBAKO_MANIFEST 65
   call loose limit         refused EX_TEBAKO_JAIL 73 (wall_seconds=999 > declared 60)
   journal                  5 event=mcp-call record(s); jail-deny + jail-resource lines present
   untrusted fixture        install refused EX_TEBAKO_TRUST 72 (signer <keyid> not trusted)
   offline                  cache hit 0; uncached install refused EX_TEBAKO_UNAVAILABLE 69; call answered agent-check 1.0.0
== verdict
   OK: mcp-stdio — signed tool installed and jailed through tebako mcp; refusals, bounds, journal and offline mode named
```

`<root>` is the recipe's temp workspace and `<keyid>` the minted signer's
16-hex keyid; both are masked in `transcript.txt`.

## Honest boundaries

- The jail and the bounds are the runtime driver's (spec 08 §1–§2.2),
  installed when a **runtime-backed** payload boots. The fixture payload
  declares `runtime_requirement` and resolves the local fixture runtime
  pair, so the driver is in the process; a zero-runtime payload on
  `tebako mcp` has no driver to install the composed policy (spec 46 §9).
- The fixture runtime pair is a stand-in for a published runtime pair:
  the launcher prints its documented coverage note (spec 22 §3.6) and
  the interpreter process carries the injected preload shim — that is
  the layer the `PEEK:DENIED` refusal comes from.
- The jail is the cooperative tier: statically linked binaries and raw
  syscalls are out of scope (spec 08 §5, §7 row 17); on Linux a payload
  may request the kernel-hardened tier (`hardened`), which the gateway
  does not compose today.
- The `wall_seconds=15` arm fires during or after the fixture runtime's
  first materialization (a debug-build boot is a few seconds): the
  watchdog, the named line and the journal record are the contract, not
  the time the payload spent spinning.
