# The dev loop — `tebako dev`, `repl`, `debug`, schema support, `explain`

The inner loop for payload authors: edit a file, see the packaged payload
run again, break into it when you need to, get editor help on the manifest
YAML, and look up an exit code. Everything here rides the same press, the
same run plan and the same named exit codes the rest of the CLI uses.

## `tebako dev` — watch, re-press, run, restart

```
tebako dev [dir] [--once] [--no-run] [--poll-interval <ms>]
           [--watch-timeout <ms>] [-- <payload args>...]
```

Start it at your project root (`dir` defaults to the current directory).
The loop:

1. presses the project with `tebako press --accept` (the same press you
   run by hand — it writes the `Tebakofile` on the first cycle when one
   is absent, and reuses it after);
2. runs the pressed package in place, with the payload's args after `--`;
3. watches the project directory (a polling scan of file mtimes and
   sizes — `--poll-interval`, default 200 ms);
4. on a change, terminates the running child, re-presses and restarts.

Human output goes to **stderr** (`dev: …` lines), so the child's stdout
stays the payload's alone. Every cycle prints its measured timings:

```
dev: running /Users/you/.tebako/dev/app-8f3c2a1b4d0e/app (watching /Users/you/src/app)
dev: press 2140 ms, run 380 ms
```

`dev: press <n> ms` is the wall time of that press (with an unchanged
`Tebakofile` and a warm prefix it is far shorter than a cold press);
`run <n> ms` is how long the child ran before it exited or a change
restarted it.

Where the dev loop writes: the package and the press prefix live under
`$TEBAKO_HOME/dev/<project>-<hash>/` — the store's work area, **outside**
the watched tree. A package written inside the project root would trip
the press's in-root warning (a 5 s pause per cycle) and would re-trigger
the watcher on the loop's own output. The watcher skips `.git`,
`node_modules`, `target`, `__pycache__`, `.venv` and `.tebako-dev`.

Flags:

- `--once` — press and run exactly once, then exit with the child's own
  exit code (CI, and the timing proof).
- `--no-run` — press (and re-press on change) without running; every
  cycle prints `dev: press <n> ms, run skipped`.
- `--poll-interval <ms>` — watcher cadence (`>= 1`).
- `--watch-timeout <ms>` — stop watching after that much wall time and
  exit 0 (tests/CI; terminate the child on the way out). Cannot be
  combined with `--once`.

Ctrl-C (SIGINT) and SIGTERM terminate the running child and exit 130.
The child inherits the terminal, so the payload sees the interrupt too.

Honest note on the loop target: the issue's ≤ 2 s warm-loop target
assumes the incremental CDC/delta press (tebako#1445). This loop reuses
the current press as it is, so a warm cycle is bounded by the press's
own cost plus the child's run. The timing print makes that visible in
every cycle.

## `tebako repl <engine>`

```
tebako repl <engine> [-- <repl args>...]
```

Boots the engine's runtime through the same resolved store entry and
handoff wire `tebako run <engine>` uses, and starts the engine's
interactive evaluator in the interpreter's place:

| engine | REPL argv (after `--tebako-entry self`) |
|---|---|
| `ruby`, `jruby`, `truffleruby` | `-rirb -e IRB.start` (IRB ships in the stdlib the env image carries) |
| `python` | none — the bare interpreter is the REPL |
| `node` | none — bare node is the REPL |
| `bun` | `repl` |

Any other engine is refused by name (exit 64) — no REPL is invented for
an interpreter that has no interactive evaluator concept:

```
$ tebako repl java
Tebako script failed: tebako repl: the engine 'java' has no REPL — … (repl supports: ruby, jruby, truffleruby, python, node, bun) [64]
```

The REPL loads the runtime's env image (the standard library and the
gems the runtime carries). Gems vendored into a project's payload image
are not mounted beside the REPL yet — see Gaps in the dev-loop work;
run the payload (`tebako run <package>`) or `tebako dev` to exercise
those.

## `tebako debug` — lldb and gdb, in-VFS paths visible

```
tebako debug [--print] [--debugger lldb|gdb|<path>] <package> [-- <args>...]
tebako debug --attach <pid> [--print] [--debugger lldb|gdb|<path>]
```

The debugger is spawned directly (never through a shell) with the run
plan's environment — the same composed jail policy and handoff env
`tebako run` exports — and the package as the debuggee:

| host | launch | attach |
|---|---|---|
| macOS (Xcode CLT) | `lldb -- <package> [args...]` | `lldb -p <pid>` |
| Linux | `gdb --args <package> [args...]` (or `--debugger lldb`) | `gdb -p <pid>` |

The default debugger is `lldb` on macOS and `gdb` on Linux;
`--debugger <path>` selects another binary, and `--print` prints the
exact command line (with the exported env) instead of spawning:

```
$ tebako debug --print --debugger lldb ./hello -- --verbose
lldb -- /Users/you/src/app/hello --verbose
$ tebako debug --print --attach 4242 --debugger gdb
gdb -p 4242
```

The package mounts its images inside the driver: the payload's files
live at their **in-VFS** paths (the payload's mount point plus the
in-image path, e.g. `/__tpkg__/...` in the payload's manifest, and the
interpreter's runtime root `/__tfs__` for the env image). A backtrace or
an error from the payload names those paths; set the breakpoint on the
same path:

```
(lldb) breakpoint set --file /__tpkg__/local/app/bin/cli
(lldb) run
```

or, for gdb:

```
(gdb) break /__tpkg__/local/app/bin/cli:1
(gdb) run
```

Because the debugger is attached to the package (the bootstrap), it
breaks where the driver execs the runtime: set the breakpoint after the
handoff (`run`, then `process continue` past the loader if you break
inside the bootstrap), or use `--attach <pid>` on a payload that is
already running to get the runtime interpreter as the debuggee directly.

A missing debugger is the named exit 69 (the loader's unavailable class):

```
$ tebako debug ./hello   # no lldb/gdb on PATH
Tebako script failed: tebako debug: no debugger found ('lldb' is not on PATH) — install lldb/gdb or pass --debugger <path> [69]
```

## Manifest schema language support (VS Code, yaml-language-server)

The JSON Schemas for tebako's YAML documents ship inside the CLI and in
the repository's `schema/` directory. `tebako schema` exposes them:

```
tebako schema                    # the payload-manifest JSON Schema (default)
tebako schema package-manifest   # the L2 package manifest schema
tebako schema compose            # tebako.yaml (composition document)
tebako schema blksum             # a lazy-mount digest sidecar
tebako schema lazy-seed          # a lazy-seed sidecar
tebako schema --list             # every shipped schema with its canonical path
tebako schema --path             # the canonical path ($id) of the manifest schema
tebako schema --vscode           # the .vscode/settings.json yaml.schemas block
tebako schema --write <path>     # write the document to <path>, print the path
```

The canonical path (`$id`) of each schema is a tebako.org URL; the VS
Code YAML extension (yaml-language-server) validates a YAML file when
`yaml.schemas` in `.vscode/settings.json` maps that path to the file
globs:

```json
{
  "yaml.schemas": {
    "https://tebako.org/schemas/tpkg-manifest-v1.schema.json": ["**/__tpkg__/manifest.yaml", "**/*.tfs.manifest.yaml"],
    "https://tebako.org/schemas/tpkg-package-manifest-v1.schema.json": ["**/*.package-manifest.yaml", "**/BUNDLE.yaml"],
    "https://tebako.org/schemas/tebako-compose-v1.schema.json": ["**/tebako.yaml"],
    "https://tebako.org/schemas/tpkg-blksum-v1.schema.json": ["**/*.blksum.json"],
    "https://tebako.org/schemas/tpkg-lazy-seed-v1.schema.json": ["**/*.lazy-seed.json"]
  }
}
```

`tebako schema --vscode` prints exactly that block. To use the schema
without the website, write it beside your project and point the
association at the file:

```
mkdir -p .vscode
tebako schema --write .vscode/tpkg-manifest.schema.json
```

```json
{ "yaml.schemas": { ".vscode/tpkg-manifest.schema.json": "**/__tpkg__/manifest.yaml" } }
```

or per file, with the yaml-language-server directive at the top of the
YAML:

```yaml
# yaml-language-server: $schema=https://tebako.org/schemas/tpkg-manifest-v1.schema.json
```

## `tebako explain <code>`

Every named exit code the product raises, resolved by one table built
from the owning constants (spec 06 §4) plus the press family's
packaging-error rows:

```
$ tebako explain 84
exit code 84 — EX_TEBAKO_ADVISORY
  meaning: an advisory finding — an applied advisory snapshot or portable advisory bundle that is stale, absent where a freshness gate requires it, or whose recorded digests or VEX derivation disagree with its files
  spec:    spec 06 §4 (spec 50 §6)
  docs:    https://tebako.org/docs/reference/exit-codes/
  aliases: EX_ADVISORY
```

Accept a number, a constant name (`EX_TEBAKO_ADVISORY`, or an alias such
as `EX_COMPLETION`), or a packaging code (`130` / `PACKAGING_130`).
`tebako explain --list` prints every row. An unknown code is the named
usage error (exit 64), never a guess:

```
$ tebako explain 99
Tebako script failed: tebako explain: unknown exit code '99' — no named code in the registry (run `tebako explain --list`) [64]
```

| code | name | class |
|-----:|------|-------|
| 0 | `SUCCESS` | the operation completed |
| 64 | `EX_USAGE` | usage error (unknown command/option, malformed reference) |
| 65 | `EX_TEBAKO_MANIFEST` | trailer/manifest missing, corrupt, invalid |
| 66 | `EX_TEBAKO_ABI` | launcher_abi mismatch |
| 67 | `EX_TEBAKO_RUNTIME_REF` | unparseable/unsupported runtime_ref |
| 68 | `EX_TEBAKO_OVERLAY` | overlay/decrypt binding failure |
| 69 | `EX_TEBAKO_UNAVAILABLE` | runtime unresolvable (offline miss, refused download) |
| 70 | `EX_TEBAKO_SHA` | sha256 mismatch |
| 71 | `EX_TEBAKO_SIGNATURE` | invalid signature, or unsigned under `TEBAKO_REQUIRE_SIGNED=1` |
| 72 | `EX_TEBAKO_TRUST` | signer key not in the trusted keyring |
| 73 | `EX_TEBAKO_JAIL` | jail policy could not be applied |
| 74 | `EX_TEBAKO_IO` | filesystem/lock/install failure |
| 75 | `EX_TEBAKO_CONTRACT` | unsupported contract_version |
| 76 | `EX_TEBAKO_INSTALL` | install refused (`TPKG_FLAG_NO_INSTALL`) or needs the CLI |
| 77 | `EX_TEBAKO_CONTRACT_ERA` | contract era newer than the loader speaks |
| 78 | `EX_TEBAKO_LAYOUT` | ungranted `TEBAKO_MOUNT_ROOT` override |
| 79 | `EX_TEBAKO_CHECK` | a payload check FAILed (`tebako check`) |
| 80 | `EX_TEBAKO_LEDGER` | a ledger finding (`tebako audit --verify`) |
| 81 | `EX_TEBAKO_SOLVE` | a tree-solve finding |
| 82 | `EX_TEBAKO_REPLAY` | a replay finding (`tebako replay`) |
| 83 | `EX_TEBAKO_EVIDENCE` | an evidence finding (also `EX_EVIDENCE`, `EX_TEBAKO_COMPLIANCE`, `EX_COMPLETION`) |
| 84 | `EX_TEBAKO_ADVISORY` | an advisory finding (also `EX_ADVISORY`) |
| 101–144, 201 | packaging errors | the press family's gem-parity table (`tebako explain 130` etc.) |
| 255 | — | an unnamed CLI error (message names the cause) |

The normative table is spec 06 §4; `tebako explain` is rendered from the
same constants and the registry test asserts the two never drift.
