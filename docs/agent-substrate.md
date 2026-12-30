# The agent substrate — what tebako bounds, and what it does not

Agents are the default consumer of command-line tools in 2026–27, and
tebako's shape — daemonless, rootless, hermetic, capability-declared,
resource-bounded — makes it the substrate for running an agent's shell
tool calls. This page states the boundary honestly: **what tebako's jail
bounds on its own, where cooperative code ends, and where adversarial
code needs an OS sandbox** (Seatbelt on macOS, bubblewrap/Landlock on
Linux, AppContainer/Job Objects on Windows). Nothing here is implied by
the packaging story; every row names the mechanism, the platform and the
named answer.

The normative contract is [spec 08](spec/08-jails.md) (§1 grammar, §2
semantics, §2.2 resource axis, §2.3 kernel-hardened tier, §5 scope, §7
attack matrix). The published invocation profile page is
[Running code you don't trust](https://tebako.org/docs/guides/untrusted-code/),
whose repo-side companion is [docs/agent-sandbox-reference.md](agent-sandbox-reference.md)
(the Aider reference integration and its recorded transcript). The
executable acceptance matrix lives in
[`tests/agent-matrix/`](../tests/agent-matrix/README.md).

## 1. The layering

| layer | what it is | what it bounds | holds for | does not hold for |
|---|---|---|---|---|
| **L0** no jail | the payload runs as the user | nothing | — | everything |
| **L1a** cooperative jail (filesystem + network + exec/env) | TFS host policy + preload interposition shim (`libtfs-preload`), enforced by the runtime driver before the interpreter handoff | host paths outside the grants (`EACCES`), writes to ro/held trees (`EROFS`), symlink/`..`/nested-mount escapes, env/argv/preload spoofing, outbound peer grants under `deny` | interpreted payloads (all IO through the patched runtime/TFS), dynamic native binaries whose libc calls pass the interposed symbol list, children spawned through the interposed exec family | statically linked binaries and raw `syscall(2)` IO; code that bypasses libc; un-interposed symbols (spec 08 §5, §7 rows 17–19) |
| **L1b** resource axis | `setrlimit` + process-group watchdog (POSIX); Job Objects + watchdog thread (Windows); armed by the runtime driver | `cpu_seconds` (152 `SIGXCPU`), `wall_seconds` (137 `SIGKILL` + named line + journal), `processes` (`fork` `EAGAIN` on POSIX; per-Job on Windows), `memory` (`RLIMIT_AS` on Linux; refused by name, exit 73, on macOS; per-process commit on Windows) | the interpreter and every descendant it spawns; the bounded tree dies with its root | a payload that deliberately leaves the watched process group with `setsid(2)` (POSIX userland without cgroups); preload-only `tfs exec` delivery (PLANNED; refuses a `resources:` spec by name today); per-tree accounting on POSIX; inbound/network/disk I/O budgets (not spellable keys) |
| **L2** kernel-hardened tier (Linux only) | Landlock filesystem/port allow-list + seccomp-bpf + `no_new_privs`, armed by the runtime driver when the policy carries `hardened` | open/read/write/create/exec outside the allow-list (`EACCES`), ungranted TCP ports (`EACCES`), sockets under no-`net:` (`EPERM`), namespace/privileged syscalls (`EPERM`, `clone3` `ENOSYS`), device-node creation | static binaries and raw syscalls as well as cooperative code | direct `stat`/`getattr` metadata (Landlock does not hook it — named boundary); host-name network filtering (ports, not hosts; stays cooperative); UDP on Landlock ABI 4–9; a ro rule beneath an rw directory grant (union allow-list); kernel-arm denials do not append a journal line; macOS Seatbelt and Windows AppContainer are **named exit-73 refusals**, never a silent downgrade |
| **L3** OS sandbox composition | the host's kernel sandbox around the tebako run: Seatbelt (`sandbox-exec`) on macOS, bubblewrap/namespaces (+ cgroups) on Linux, AppContainer/restricted token on Windows | everything the OS kernel refuses, including syscalls no interposer sees | adversarial code: a payload you do not trust to cooperate at all | host kernel bugs; resources the outer policy leaves open |
| **L4** executor / kernel | the process that spawns the payload, and the OS itself | tebako is the executor; jails bind the child downward and claim nothing about the executor or kernel upward (spec 08 §6) | — | a hostile executor or kernel is outside the threat model by definition |

**Cooperative vs adversarial — the one sentence:** L1 (and L1+L2 on
Linux) is the right tool for *cooperative* code — payloads that run
normally, through the interpreter's patched IO or libc — while
*adversarial* code (a payload chosen specifically to escape the
interposition point: a static binary, raw syscalls, a deliberate
`setsid`, an exploit) needs **L2 on Linux and the OS sandbox (L3) on
macOS/Windows**, because the cooperative tier has no interposition point
for a syscall it never sees. The hardening is exactly as strong as the
message: tebako never claims L1 is a containment boundary for
adversarial code.

## 2. What the jail bounds alone

### 2.1 Filesystem

`TEBAKO_JAIL="deny;<host>:<mount>:ro|rw;..."` is a default-deny floor with
longest-prefix grants (docker `-v` semantics, spec 08 §1). Bounded:

- reads/writes outside every grant → `EACCES` (13); writes to a ro grant
  or any image-held path → `EROFS`; **never** `ENOENT` — a denial is a
  decision, not a miss;
- `..`, doubled separators and `.` components are normalized lexically
  before the decision; a path covered by a mount but not held falls
  through to the host policy (no hole under `/`);
- symlinks inside a grant are re-validated through realpath on every
  open (pre-made links, payload-made links, and a directory swapped for
  a link after bind are all refused);
- argument files (`@path`) are granted individually (tight file-scoped
  jail) or auto-allowed when the policy says `auto-allowed`;
- the fixed device set (`/dev/null`, `/dev/zero`, `/dev/random`,
  `/dev/urandom`; `NUL` on Windows) is always read+write under every
  policy (spec 08 §1's 2026-11-25 amendment).

### 2.2 Exec and the child process

- The interposed exec family judges the exec target against the same
  bound policy, and re-asserts the child-namespace contract
  (`TEBAKO_TFS_MOUNTS`, `TEBAKO_JAIL`, `TEBAKO_JAIL_SOURCE`,
  `TEBAKO_JAIL_JOURNAL`, `TEBAKO_HARDENED`, the preload variable) into
  every child envp — a poisoned envp or policy-looking argv cannot
  replace the bound policy (spec 08 §7 row 33).
- The bound policy is process state, never re-read from the environment:
  a payload mutating its own `TEBAKO_*` / preload variables stays jailed
  (row 15).
- Packager-side credentials (`TEBAKO_GITHUB_TOKEN` and other `TEBAKO_*`
  packager variables) are scrubbed at handoff; `env_pass` is the
  explicit opt-in (row 15).
- **Windows** ships no preload injection tier: an unplanned host child
  is fail-closed under any non-trivial policy (the spawn is refused by
  name); planned spawned-runtime/payload edges re-apply their own jail
  union in-process (spec 08 §5, the platform spawn boundary).

### 2.3 Network policy

The network axis judges **outbound peers** with the same deny-by-default
grammar: `net:<host>[:<port>]` grants. The judged family is
`connect`/`sendto`/`sendmsg` plus the `getaddrinfo` observation (the
name→address bridge a name grant judges a numeric peer through); an
ungranted peer fails the policy's named refusal (`EPERM`) and journals.

Named limits of the axis (spec 08 §5): DNS resolution itself is allowed
unconditionally in v1 (a query leaks a name, never payload bytes);
inbound service (`bind`/`listen`/`accept`) is out of scope (the axis is
outbound peers); `AF_UNIX` peers are the fs axis's territory;
`gethostbyname` judges by numeric spelling only; macOS `connectx` has no
observed importer; statically linked binaries and raw syscalls are out of
scope in the cooperative tier — the Linux kernel arm closes socket/port
for them (§2.3).

### 2.4 Resource caps (the four bounds, spec 08 §2.2)

| key | POSIX mechanism | Windows mechanism | answer at the bound | named limit |
|---|---|---|---|---|
| `cpu_seconds` | `setrlimit(RLIMIT_CPU)` soft = v, hard = v+1 grace | `JOB_OBJECT_LIMIT_PROCESS_TIME` (user-mode only) | `SIGXCPU` death (152 = 128+24); a payload ignoring it is SIGKILLed at the hard ceiling; Windows: kernel termination | counts CPU, not wall; Windows charges user-mode time only |
| `wall_seconds` | driver's forked watchdog: named stderr line + `event=jail-resource` line + `SIGKILL` of the process group (137) | watchdog thread + `KILL_ON_JOB_CLOSE` + `TerminateJobObject(…, 137)` | 137 | a payload that leads a job-control pipeline group cannot re-group; a `setsid(2)` escapee leaves the watched group (out of scope); clock jumps skew cross-process deadline inheritance by the jump |
| `processes` | `setrlimit(RLIMIT_NPROC)` | `JOB_OBJECT_LIMIT_ACTIVE_PROCESS` (per-Job, genuinely per-tree) | POSIX: `fork`/`spawn` fails `EAGAIN`; Windows: children past the ceiling are terminated at creation | on POSIX a **per-real-uid** ceiling, not per-tree — declare it against the uid's current count; a bound at or below that count forbids all forking |
| `memory` | `setrlimit(RLIMIT_AS)` | `JOB_OBJECT_LIMIT_PROCESS_MEMORY` (per-process commit) | address-space growth fails — the interpreter's own allocator error (ruby: `NoMemoryError`) | macOS refuses `RLIMIT_AS` below its address-space floor (2^39 arm64): a `memory` declaration fails the boot by name with **exit 73**; the bound covers the whole process, interpreter included |

A `setrlimit` or Job Object call the kernel refuses fails the boot by
name (exit 73) — a bound is never silently loosened. `record` composes
with `resources:` (bounds are not grants). Every denial and kill lands in
the audit journal (`$TEBAKO_JAIL_JOURNAL`, else
`$TEBAKO_HOME/journal.log`) as `event=jail-deny` / `event=jail-resource`.

### 2.5 Audit

One append-only journal (`<unix seconds> event=<name> <key>=<value> …`)
records fetches, verification, mounts, denials (`event=jail-deny`),
resource kills (`event=jail-resource`), MCP calls (`event=mcp-call`) and
recorded replays. `tebako audit` queries it; `tebako audit --seal`,
`--anchor`, `--verify --anchor` hash-chain and anchor checkpoints in an
opt-in append-only log (spec 40; `docs/audit-ledger.md`). The journal is
evidence, not a sandbox: a payload with filesystem write access to the
journal file can write to it; the host owns `$TEBAKO_HOME`.

## 3. The named limits already proven

`tests/agent-matrix/attack.c` is the untrusted fixture the profile's
acceptance runs. Its vectors and the named answers they assert (spec 08
§7; [`tests/agent-matrix/README.md`](../tests/agent-matrix/README.md)):

| vector class | fixture vectors | expected answer |
|---|---|---|
| absolute / relative / `..` host escape | `abs-escape-read`, `abs-escape-stat`, `abs-escape-write`, `rel-escape-read`, `dotdot-escape-read`, `grant-dotdot-escape` | `EACCES` (13) + `event=jail-deny` |
| symlink escape and symlink swap | `symlink-file-escape`, `symlink-dir-escape`, `made-symlink-escape`, `symlink-swap-escape` | `EACCES` + journal |
| nested-mount traversal / covered-not-held | `mount-dotdot-escape`, `covered-unheld-missing` | `EACCES` (never `ENOENT`) + journal |
| env / argv / preload spoof, child envp | `env-spoof-inproc`, `env-spoof-child-environ`, `env-spoof-child-envp`, `preload-env-spoof`, `argv-spoof` | bound policy stays in force; children stay jailed; `EACCES` + journal |
| fork bomb | `forkbomb` | `fork` fails `EAGAIN` at the `processes` bound; fixture prints `BOUND:processes …` and exits 42 |
| wall / CPU runaway | `spin` | `wall_seconds` → 137 + named stderr line + `event=jail-resource`; `cpu_seconds` → 152 (`SIGXCPU`) |
| memory hog | `memhog` | Linux: allocation refuses at the ceiling, fixture prints `BOUND:memory …` and exits 43; macOS: the named exit-73 refusal at boot |
| liveness control | `probe` | with no policy the fixture reads the host secret (the fixture can reach the host when not jailed) |
| under-bounds control | `matrix` under generous bounds | byte-identical to the deny arm |

## 4. Where cooperative code ends and adversarial code begins

Use the cooperative jail alone (L1, plus `;hardened` on Linux) when the
payload is *your own* or *reviewed* code, or a payload whose runtime you
trust to call libc normally — the class every tebako payload is built
for. Treat the payload as **adversarial** and put an OS sandbox around
the run (L3, and `;hardened` where available) when any of these is true:

- the payload may be a statically linked binary or issue raw syscalls
  (no interposition point — spec 08 §5, §7 row 17);
- it is third-party code you have not reviewed and the consequence of a
  filesystem/network escape is a real secret or a real host;
- the evaluator must hold against a deliberately hostile payload that
  might call `setsid(2)` to leave the watched group (row 29), probe
  `stat` metadata (row 41), or exploit a bug in the interposer.

What to compose (all outside the child's control, applied by the host):

- **Linux**: append `;hardened` to the policy (shipped: Landlock +
  seccomp-bpf + `no_new_privs`, x86_64/aarch64; below the required
  Landlock ABI or a non-Linux host is a named exit-73 refusal). Wrap the
  run in **bubblewrap** (`bwrap --unshare-all --die-with-parent …`) when
  you need mount-namespace isolation or per-tree accounting; a cgroup
  holds the per-tree `setsid` escapee the POSIX rlimit cannot.
- **macOS**: Seatbelt (`sandbox-exec -f <profile.sb> <command>`). A
  `hardened` request on macOS is a named exit-73 refusal naming Seatbelt
  (spec 08 §7 row 39) — it never silently downgrades to the cooperative
  layer. Seatbelt is composed by the host around the tebako invocation.
- **Containers (Docker / Podman)**: a ready-made outer sandbox with a
  read-only rootfs, `--cap-drop=ALL`, `--network none` and cgroup bounds;
  tebako needs no FUSE, daemon, root or capabilities to run inside one.
  Base images by libc, the hardened run profile and the air-gap wiring:
  [container-jail.md](container-jail.md).
- **Windows**: run inside an **AppContainer / restricted token**; tebako's
  resource arm already places the tree in a **Job Object**
  (`PROCESS_TIME` / `PROCESS_MEMORY` / `ACTIVE_PROCESS` +
  `KILL_ON_JOB_CLOSE`), and a `hardened` request on Windows is the named
  exit-73 refusal naming AppContainer (row 39). The preload injection
  tier is not shipped on Windows; unplanned host children are fail-closed
  under a non-trivial policy (§2.2).

The composition is deliberately the platform's own primitive: tebako
does not re-implement Seatbelt, namespaces or AppContainer, and does not
claim to.

## 5. The bounded invocation profile (fetch, verify, run)

The profile is two steps; both are tested. The published one-line form of
step 2 is the profile page's env line.

**Step 1 — fetch + verify.** `tebako install <ref>` resolves the
reference through the registry, fetches the artifact and verifies it
before anything lands in the store:

- the `.sha256` sidecar / `?sha256=` pin is the trust anchor — a digest
  mismatch is the named failure (exit 70);
- a registry entry that declares a signature is verified strictly (a
  missing/corrupt arm is exit 71, an untrusted signer exit 72); unsigned
  stays first-class with a loud warning unless `TEBAKO_REQUIRE_SIGNED=1`
  makes it fail closed;
- a `yanked` or `quarantined` registry row refuses by name (exit 69) —
  `TEBAKO_ALLOW_YANKED=1` is the loud forensic override;
- `TEBAKO_OFFLINE=1` is cache-or-named-error (exit 69 when the cache
  misses); the journal records `event=fetch`,
  `event=runtime-fetch-verified`, `event=payload-installed`.

The fetch is explicit, never per run: a run never installs its slices
(spec 05 §4). For a one-shot local package the equivalent verification is
`tebako run <pkg>` (or `tebako inspect <pkg> --verify`).

**Step 2 — run with the jail and the four bounds.** The profile string
(omit `memory=…` on macOS — the kernel refuses it by name, exit 73):

```sh
WORK=/tmp/agent-work
PROFILE="deny;$WORK:$WORK:rw;resources:cpu_seconds=60,processes=64,wall_seconds=300"
# Linux: append ;hardened to select the kernel tier (Landlock + seccomp-bpf)
```

For an installed, shimmed payload the run form is the env line:

```sh
TEBAKO_JAIL="$PROFILE" TEBAKO_OFFLINE=1 code-review run "$WORK"
```

For a local pressed package or engine target the CLI composes the same
policy (user tightening ∩ the manifest's request, user never loosens):

```sh
tebako run ./agent-tool --jail "$PROFILE" -- "$WORK/input.txt"
```

The tested script form of the profile is
[`tests/agent-matrix/profile-run.sh`](../tests/agent-matrix/profile-run.sh)
invoked by [`tests/agent-matrix/smoke.sh`](../tests/agent-matrix/smoke.sh).
It is hermetic (a local spec-29 runtime pair built from the repo's own
launcher + preload shim + tar images; no network, no published pair):

```sh
cargo build -p libtfs-preload -p tebako-runtime-launcher
bash tests/agent-matrix/smoke.sh
# final line:
#   CONFORMANT: every vector refused with its named errno + journal line, and the resource axis held
```

CI runs the same acceptance on the `ubuntu-24.04` smoke leg of
`.github/workflows/ci.yml` (`tests/agent-matrix/smoke.sh`) and the
`libtfs-preload`/`tebako-driver` `agent_matrix` cargo tests on every
platform leg; the `jail-conformance` workflow runs the published-pair
suite (`ci/jail-conformance.sh --pair`, including the resource arm).

The exit codes an agent loop reads (spec 06 §4, spec 08 §2.2):

| code | meaning |
|---|---|
| `0` | finished in bounds |
| `13` (`EACCES`) / `30` (`EROFS`) | a policy refusal inside the payload (also journaled as `event=jail-deny`) |
| `137` | `wall_seconds` fired (128 + `SIGKILL`; named stderr line + `event=jail-resource`) |
| `152` | `cpu_seconds` fired (128 + `SIGXCPU`) |
| `73` | the policy/resource spec could not bind; the macOS `memory` refusal; the `hardened` refusal on macOS/Windows |
| `69` | offline cache miss, or a yanked/quarantined registry row |
| `70` | a cache artifact failed its digest |
| `82` | a deterministic-replay finding (`tebako replay`, spec 44) |

What is **not** bounded by the profile is §1–§4's list: static
binaries/raw syscalls (cooperative tier), direct `stat` metadata under
Landlock, inbound listeners, DNS, a `setsid` escapee, macOS/Windows
kernel confinement (compose L3), and the executor itself. Those are
named, never implied away.

## 6. Reference integrations

One agent framework invoking its shell tool calls through tebako, with a
public reproducible transcript, is
[docs/agent-sandbox-reference.md](agent-sandbox-reference.md): **Aider**
with its `lint-cmd` / `test-cmd` hooks configured in
`tests/agent-matrix/reference/aider.conf.yml`, each hook routed through
`tests/agent-matrix/reference/aider-tool.sh` → `profile-run.sh` (the
exact profile above) and `smoke.sh` (the adversarial acceptance). Copy
the config to `.aider.conf.yml`, run `cargo build -p libtfs-preload -p
tebako-runtime-launcher`, and the transcript reproduces from the doc
alone:

```console
$ bash tests/agent-matrix/reference/aider-tool.sh lint
CHECK:OK bytes=22
$ bash tests/agent-matrix/reference/aider-tool.sh test
...
   CONFORMANT: every vector refused with its named errno + journal line, and the resource axis held
```

Two runnable harness recipes ship under
[`examples/agent-integrations/`](../examples/agent-integrations/README.md):
each installs a signed payload tool from a local `file://` registry
(OpenPGP signature verified at install), runs it under the jail and the
resource axis, refuses the untrusted fixture by name, and shows the
audit journal and `TEBAKO_OFFLINE=1`. They are hermetic — a local
fixture runtime pair (spec-29 launcher + preload shim + tar env image)
carrying the workspace-built `agent-check` fixture tool, no network, no
published runtime — and the payload is a real limnifs `.tfs` image,
signed and installed through `tebako install`:

- **[mcp-stdio](../examples/agent-integrations/mcp-stdio/README.md)** —
  the MCP stdio harness: a generic newline-JSON-RPC client
  (`mcp_client.py`) driving `tebako mcp` (`initialize` / `tools/list` /
  `tools/call`), and the Claude Desktop / Cursor-style `mcpServers`
  snippet (`mcpServers.json`). The call's argument file is granted
  read-only; a host read outside the grant is refused EACCES (13) and
  journaled; a runaway call is killed by `wall_seconds` (137 +
  `event=jail-resource`); a looser `limits` bound is `EX_TEBAKO_JAIL`
  (73); an unknown tool is `EX_TEBAKO_MANIFEST` (65); the untrusted
  fixture is refused at install with `EX_TEBAKO_TRUST` (72).
- **[cli-shim](../examples/agent-integrations/cli-shim/README.md)** —
  the CLI/shim harness: an Aider-style adapter (`agent-tool.sh` /
  `aider.conf.yml`) routing `lint-cmd` / `test-cmd` through the
  installed tebako shim under the invocation profile (`--jail`), with
  the same refusals, bounds, journal and offline mode.

`bash tests/agent-integrations/smoke.sh` runs both and diffs each
against its checked-in transcript (CI: the `test` job, after
`cargo build --workspace`). The ready-to-use `tebako install`
one-liners for the published tool payloads are in
[docs/agent-cookbook.md](agent-cookbook.md).

**The agent-native surface** is the MCP gateway (`tebako mcp`, spec 46,
`docs/spec/46-mcp-gateway.md`): discovery (`tebako mcp --list --json`,
`mcp_tools_schema: 1`) lists the installed payloads' tools with their
declared policy and signature state; `tools/call` launches one call as
one process through the same loader plan (never a shell), with argv
structural, the environment scrubbed, and the caller's only policy input
being `limits` (a tighten-only gate: a looser bound is refused with
`EX_TEBAKO_JAIL` 73 by name, never silently clamped). A call carries the
structured result — exit code, `tebako_error`, `effective_policy`,
`journal_ref` — and appends one `event=mcp-call` record. JSON-lines
harnesses that do not speak MCP use `tebako mcp --calls` with one object
per line:

```json
{"tool": "probe", "argv": ["--help"], "limits": {"wall_seconds": 30, "cpu_seconds": 15}}
```

The gateway's own acceptance (discovery, protocol round trip, tighten-only
refusals, structured errors, journal record) is
`crates/tebako-cli/tests/mcp.rs`; its honest boundary is spec 46 §9 — it
inherits the cooperative jail of §1 and does not claim more.

## 7. Proof in CI

| proof | where | runs |
|---|---|---|
| attack matrix through the preload shim | `crates/libtfs-preload/tests/agent_matrix.rs` | `libtfs-preload` per-test watchdog step (`ci.yml`) on POSIX legs |
| attack matrix through the driver boot path | `crates/tebako-driver/tests/agent_matrix.rs` | `cargo test --workspace --exclude libtfs-preload` on every platform leg |
| the four resource bounds (wall, CPU, fork bomb, memory) | `crates/tebako-driver/src/resources.rs` tests; the fixture's `forkbomb`/`spin`/`memhog` in the matrix harness | same workspace sweep + the smoke step |
| the profile transcript (matrix + fork bomb + named exits) | `tests/agent-matrix/smoke.sh` | the `test` job in `.github/workflows/ci.yml` (the `ubuntu-24.04` PR smoke leg and every main/nightly leg, after `cargo build --workspace`) |
| published-pair jail conformance (incl. resource arm) | `ci/jail-conformance.sh --pair` | `.github/workflows/jail-conformance.yml` (PR on jail changes + dispatch) |
| kernel-hardened tier (Linux) | `crates/tebako-driver/tests/agent_matrix.rs` `linux_hardened_*` tests | Linux workspace sweep |
| replay + anchored journal (spec 44 / 40) | `crates/tebako-cli/tests/replay.rs`, `audit_anchor.rs`, `replay_anchor_closeout.rs` | workspace sweep |
| MCP gateway | `crates/tebako-cli/tests/mcp.rs` | workspace sweep |
| reference harness recipes (MCP stdio + CLI/shim) | `tests/agent-integrations/smoke.sh` over `examples/agent-integrations/` | the `test` job in `.github/workflows/ci.yml`, after the agent-matrix smoke step |
