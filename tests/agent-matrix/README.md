# Agent-substrate adversarial acceptance matrix

The executable proof for tebako#1270 (SOTA-2027 arc 02): an untrusted
fixture attempts the jail-attack vectors below (spec 08 §7), and the
harness asserts each refusal with its **named errno**, a matching
`event=jail-deny` journal line, and (for the resource axis) the
`event=jail-resource` line / kernel verdict.

- `attack.c` — the untrusted native fixture. One binary, self-describing
  `VECTOR` / `CONTROL` / `MATRIX` lines.
- `smoke.sh` — the hermetic end-to-end runner: builds a local fixture
  runtime pair from the repo-built launcher + preload shim + tar images, runs
  the fixture through the documented invocation profile
  (<https://tebako.org/docs/guides/untrusted-code/>), and asserts the
  filesystem/mount/env/argv matrix, the journal, the four resource bounds
  and the under-bounds control.
- `profile-run.sh` + `reference/` — the reference agent integration
  (Aider hooks); see `docs/agent-sandbox-reference.md`.

## Vectors (spec 08 §7)

| fixture vector | spec row | mechanism / proof |
|---|---|---|
| `abs-escape-read`, `abs-escape-stat` | 8 | absolute host read/stat outside every grant → `EACCES` + journal |
| `abs-escape-write` | 6 | write outside every grant → `EACCES`, no file created + journal |
| `rel-escape-read`, `dotdot-escape-read`, `grant-dotdot-escape` | 1 | relative / `..` traversal → `EACCES` + journal |
| `symlink-file-escape`, `symlink-dir-escape` | 2 | pre-made file/dir links pointing at a denied sibling → `EACCES` |
| `made-symlink-escape` | 2 | payload-made link inside the rw grant → target's policy refuses it |
| `symlink-swap-escape` | 3 | directory swapped for a link after bind → re-validation refuses it |
| `mount-dotdot-escape`, `covered-unheld-missing` | 10 | `..` out of the nested mount (`/` + `/app/data`) and a covered-but-not-held path → `EACCES`, never `ENOENT` |
| `env-spoof-inproc` | 15 / 33 | payload mutates its own `TEBAKO_*` / preload env then reads: the bound policy is process state, still `EACCES` |
| `env-spoof-child-environ`, `env-spoof-child-envp`, `preload-env-spoof` | 22 / 33 | spawned children with poisoned envp still keep the mounts, the grant and the jail (the exec family re-asserts the child contract) |
| `argv-spoof` | 33 | policy-looking argv tokens (`--tebako-image`, `--tebako-entry`, `--jail`, `TEBAKO_JAIL=open`) cannot alter the jail |
| `forkbomb` | 23 | `fork` fails `EAGAIN` at the `processes` bound (`BOUND:processes`) |
| `spin` | 24 / 25 | `wall_seconds` → watchdog SIGKILL + named stderr + journal; `cpu_seconds` → `SIGXCPU` |
| `memhog` | 31 | Linux `memory` bound stops address-space growth (`BOUND:memory`); macOS refuses `RLIMIT_AS` by name at boot (exit 73, §7 row 30) |
| `probe` | — | liveness control: with no policy the fixture reads the host secret |

## Running it

```sh
# once (hermetic local build; no network):
cargo build -p libtfs-preload -p tebako-runtime-launcher

bash tests/agent-matrix/smoke.sh
```

CI wiring: `cargo test --workspace` runs the same vectors through the
driver (`crates/tebako-driver/tests/agent_matrix.rs`, all platforms that
ship the jail), and the libtfs-preload per-test watchdog step in
`.github/workflows/ci.yml` runs `crates/libtfs-preload/tests/agent_matrix.rs`
through the injected shim (POSIX).

### Platform notes (named, never silent)

- **Windows**: no preload interposition tier; the driver matrix test runs
  the filesystem/mount/env/journal vectors through `boot()` + the TFS
  context. The symlink vectors skip with a loud `SKIP (named)` line when
  the host lacks `SeCreateSymbolicLinkPrivilege` (Developer Mode).
- **macOS**: `memory` is refused by name at boot (exit 73) — the kernel
  refuses `RLIMIT_AS` below its 2^39-byte floor; `smoke.sh` asserts the
  named refusal instead of a bound. The other three bounds hold.
- **Linux**: all four bounds hold, including the `memory` mmap ceiling.
- **Statically linked binaries / raw `syscall(2)` IO**: named out of
  scope (spec 08 §5, §7 row 17) — no interposition point; the platform
  sandbox composition on the profile page covers that class.
