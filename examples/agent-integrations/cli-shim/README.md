# CLI/shim harness (Aider-style hooks through the installed shim)

A CLI agent that runs its tools through a shell hook — the Aider shape:
`lint-cmd` after an edit, `test-cmd` after a change — routes each call
through the installed tebako shim inside the published invocation
profile ([docs/agent-substrate.md](../../../docs/agent-substrate.md) §5,
spec 08 §1–§2.2). The shim composes the payload's declared manifest
policy ∩ the profile's tightening (`--jail <spec>`), and the runtime
driver installs the jail and the bounds before the interpreter runs.

## Files

| file | role |
|---|---|
| `agent-tool.sh` | the adapter: `run <subcommand> [args…]`, `lint [files…]`, `test` — builds the profile for the workdir and invokes the shim with `--jail` |
| `aider.conf.yml` | the hook config: copy to your project's `.aider.conf.yml` |
| `recipe.sh` | the hermetic end-to-end recipe: install → lint hook → refused host read → wall bound → test hook → journal → untrusted fixture → offline |
| `transcript.txt` | the recorded, deterministic recipe output (the smoke diffs against it) |

## Wiring the harness

Copy `aider.conf.yml` to the project root:

```yaml
lint-cmd: "bash examples/agent-integrations/cli-shim/agent-tool.sh lint"
test-cmd: "bash examples/agent-integrations/cli-shim/agent-tool.sh test"
```

The granted workdir is the project root Aider runs in
(`TEBAKO_AGENT_WORKDIR`, default `$PWD`); `TEBAKO_HOME` names the store
holding the installed payload and its shim. The profile the adapter
applies:

```text
deny;$TEBAKO_AGENT_WORKDIR:$TEBAKO_AGENT_WORKDIR:rw;resources:cpu_seconds=30,processes=64,wall_seconds=60
```

override the bounds with `TEBAKO_AGENT_CPU`, `TEBAKO_AGENT_PROCESSES`,
`TEBAKO_AGENT_WALL`; `TEBAKO_AGENT_MEMORY` (e.g. `1G`) adds the `memory`
bound where the kernel supports it (macOS refuses `RLIMIT_AS` by name —
exit 73, spec 08 §7 row 30 — so it is off by default).

`agent-tool.sh run <subcommand> …` is the generic form: it invokes
`$TEBAKO_HOME/shims/agent-check --jail "$PROFILE" <subcommand> …`. Any
installed payload's shim takes the same `--jail` flag, so the same
adapter works for `jq`, `rg`, `metanorma`, … with the subcommand
replaced by the tool's own arguments.

## The recipe

```sh
cargo build -p tebako-cli -p tebako-shim -p tebako-runtime-launcher \
            -p libtfs-preload -p tfs-cli -p tebako-agent-fixture-tool
bash examples/agent-integrations/cli-shim/recipe.sh
```

It builds the shared hermetic fixture (see
[`../README.md`](../README.md)): a local `file://` registry with the
signed payload `agent-check 1.0.0`, a locally-built runtime pair, and
the untrusted fixture `untrusted-tool 1.0.0`. Then:

1. `tebako install local/agent-check@1.0.0` — the signature is verified
   against the trusted keyring; the shim lands in `$TEBAKO_HOME/shims`;
2. the **lint hook** (`agent-tool.sh lint input.txt`) — the tool reads
   the staged input inside the granted workdir: `SHOW:OK bytes=22`;
3. `agent-tool.sh run peek` with `AGENT_CHECK_PEEK=<secret>` — a host
   read outside the grant: exit 13 `PEEK:DENIED errno=13`, journal
   `event=jail-deny path=<secret> op=read source=manifest+user`;
4. `agent-tool.sh run spin` with `TEBAKO_AGENT_WALL=15` — exit 137, the
   named stderr line `resource bound exceeded (wall_seconds=15)`,
   journal `event=jail-resource bound=wall_seconds value=15 op=kill
   cause=wall source=manifest+user`;
5. the **test hook** (`agent-tool.sh test`) — the sandbox self-test: the
   tool shows the staged input (exit 0) and a `peek` at `/etc/hosts` is
   refused (13): `TEST:OK show=0 peek=13`;
6. `tebako install local/untrusted-tool@1.0.0` (against an empty local
   `TEBAKO_ANCHOR_BASE`) — refused `EX_TEBAKO_TRUST` (72);
7. `TEBAKO_OFFLINE=1`: the installed payload re-installs as a cache hit
   (exit 0), an uncached payload is refused `EX_TEBAKO_UNAVAILABLE` (69),
   and the lint hook still answers from the cache.

## Recorded transcript

```console
$ bash examples/agent-integrations/cli-shim/recipe.sh
== agent-integrations: cli-shim (installed shim through the invocation profile)
   install                  agent-check 1.0.0 — signature verified (signer <keyid>)
   lint hook                exit=0 SHOW:OK bytes=22 path=<root>/work/input.txt
   jailed peek              exit=13 PEEK:DENIED errno=13 path=<root>/secret/host-secret.txt + event=jail-deny
   wall bound               exit=137 resource bound exceeded (wall_seconds=15) + event=jail-resource
   test hook                TEST:OK show=0 peek=13
   journal                  1 event=jail-deny (the secret path), 1 event=jail-resource (wall_seconds=15)
   untrusted fixture        install refused EX_TEBAKO_TRUST 72 (signer <keyid> not trusted)
   offline                  cache hit 0; uncached install refused EX_TEBAKO_UNAVAILABLE 69; lint hook answered from the cache
== verdict
   OK: cli-shim — signed tool installed and dispatched through the shim under the jail profile; refusals, bounds, journal and offline mode named
```

`<root>` is the recipe's temp workspace and `<keyid>` the minted signer's
16-hex keyid; both are masked in `transcript.txt`.

## Honest boundaries

- The jail and the bounds are the runtime driver's (spec 08 §1–§2.2),
  installed when a **runtime-backed** payload boots. The fixture payload
  declares `runtime_requirement` and resolves the local fixture runtime
  pair, so the driver is in the process; a zero-runtime payload (a
  native binary materialized into the store tree) runs without a driver
  and its `--jail` spec is passed to it as `TEBAKO_JAIL` without an
  enforcer.
- The fixture runtime pair is a stand-in for a published runtime pair:
  the launcher prints its documented coverage note (spec 22 §3.6) and
  the interpreter process carries the injected preload shim — that is
  the layer the `PEEK:DENIED` refusal comes from.
- The jail is the cooperative tier: statically linked binaries and raw
  syscalls are out of scope (spec 08 §5, §7 row 17); on Linux the
  kernel-hardened tier (`hardened`) is requested by appending it to the
  profile, not by this adapter.
- The existing untrusted-profile reference (the adversarial matrix
  through `tests/agent-matrix/profile-run.sh`) is
  [docs/agent-sandbox-reference.md](../../../docs/agent-sandbox-reference.md).
