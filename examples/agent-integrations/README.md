# Agent-framework reference integrations

Runnable recipes for wiring an agent harness to tebako (tebako#1391).
Each harness installs a **signed payload tool** from a local `file://`
registry (the OpenPGP signature is verified at install), runs it under
the jail and the resource axis, refuses the untrusted fixture by name,
shows the audit journal and `TEBAKO_OFFLINE=1` — and checks all of it
itself. The same story is written up in
[docs/agent-substrate.md](../../docs/agent-substrate.md) §6; the
install one-liners for published tools are in
[docs/agent-cookbook.md](../../docs/agent-cookbook.md).

| harness | directory | surface | wiring |
|---|---|---|---|
| MCP stdio | [`mcp-stdio/`](mcp-stdio/README.md) | `tebako mcp` (spec 46) | `mcpServers.json` (Claude Desktop / Cursor style) + a generic JSON-RPC stdio client |
| CLI / shim | [`cli-shim/`](cli-shim/README.md) | the installed `tebako-shim` under the invocation profile | `aider.conf.yml` (`lint-cmd` / `test-cmd`) → `agent-tool.sh` |

## Run it

```sh
cargo build -p tebako-cli -p tebako-shim -p tebako-runtime-launcher \
            -p libtfs-preload -p tfs-cli -p tebako-agent-fixture-tool
bash examples/agent-integrations/mcp-stdio/recipe.sh
bash examples/agent-integrations/cli-shim/recipe.sh
bash tests/agent-integrations/smoke.sh      # both recipes, diffed against their transcripts
```

`CARGO_TARGET_DIR` is honoured; the recipes find the binaries under
`${CARGO_TARGET_DIR:-<repo>/target}/debug` (or `TEBAKO_BIN`,
`TEBAKO_SHIM_BIN`, `LAUNCHER`, `SHIM`, `TFS_BIN`, `AGENT_CHECK_BIN`).
Each recipe runs in a fresh temp workspace and removes it on exit
(`KEEP=1` keeps it; `AI_FIXTURE_ROOT=<dir>` reuses one).

The recipes need `tar` and `python3` (the MCP client is Python 3, stdlib
only). Supported hosts: macOS (arm64/x86_64) and Linux gnu — the
platforms the cooperative jail ships on.

## What the fixture is (and is not)

Everything is hermetic — no network, no registry download, no published
runtime — but the payload is a real one:

- **The payload image** is a limnifs `.tfs` written by the product's own
  writer (`tfs mkimage`, the default format), carrying the embedded
  manifest `/__tpkg__/manifest.yaml` with a real merkle `tree_hash`, a
  signed identity (`signing: {state: signed, keyid: …, mechanism:
  openpgp}`) and a declared host policy (`default: deny`,
  `argument_files: auto-allowed`, `cpu_seconds: 30`, `processes: 64`,
  `wall_seconds: 60`). It is signed with a press-local key minted in the
  recipe's store; the `.asc` and its keyid are declared in the local
  registry row.
- **The runtime pair** is a local fixture — the same shape
  `tests/agent-matrix/` uses (spec-29 `tebako-runtime-launcher` + the
  preload shim + a tar env image whose `layout.yaml` declares
  `interpreter: /bin/agent-check`, `visibility: preload`) — standing in
  for a published runtime pair. Its interpreter is the workspace-built
  [`fixture-tool/`](fixture-tool) (`agent-check 1.0.0`): it reads the
  caller argv and prints stable verdict lines (`SHOW:OK`, `PEEK:DENIED`,
  `agent-check 1.0.0`). A runtime-backed payload is what makes the jail
  and the four bounds real: the runtime driver installs them before the
  interpreter runs.
- **The untrusted fixture** (`untrusted-tool 1.0.0`) is built and signed
  exactly like the trusted one, with a key minted in a different store
  that this store's keyring does not hold. Installing it is refused with
  `EX_TEBAKO_TRUST` (72) — the key retrieval runs against an empty local
  `TEBAKO_ANCHOR_BASE` directory so the refusal is hermetic too.

The fixture is built in `lib/common.sh` (`ai_fixture_build`) and shared
by both recipes.

## Platform notes

- **macOS** refuses `RLIMIT_AS` below its address-space floor (spec 08
  §7 row 30): a `memory` bound fails the boot by name with exit 73. The
  recipes declare no `memory` bound (the published profile's macOS form
  omits it). On Linux set `TEBAKO_AGENT_MEMORY=1G` (or add
  `,memory=…` to an MCP `limits` object) to include it.
- **The wall/CPU bounds are per process tree from boot**: the fixture
  runtime pair's first boot materializes the interpreter's closure
  (a few seconds on a debug build), so the recipe uses generous bounds
  (`wall_seconds=45`) for ordinary calls and a short one (`15`,
  watchdog kill, 137) for the runaway arm.
- The driver prints `TEBAKO_JAIL is bound but this runtime defines no
  file-IO family …` on the fixture runtime pair: the repo-built launcher
  is not the exe-shape archive the published runtimes link. The
  interpreter process still carries the injected preload shim, which is
  why the jail refusals (`PEEK:DENIED errno=13` + `event=jail-deny`)
  hold; the note is the launcher's documented coverage gap (spec 22
  §3.6), not a silent pass.
