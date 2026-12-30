# Agent sandbox reference integration (Aider)

The invocation profile is published at
[Running code you don't trust](https://tebako.org/docs/guides/untrusted-code/)
and normatively specified in [spec 08](spec/08-jails.md) (§1 grammar,
§2 semantics, §2.2 resource axis, §5 scope, §7 attack matrix). This page
is the reference integration and its recorded transcript for
tebako#1270: one agent framework invoking its shell tool calls through
tebako under the profile, plus the adversarial acceptance matrix the
profile promises.

For the container shape of the outer sandbox (Docker or Podman as the
L3 layer around a tebako run, with base images by libc and a hardened
run profile), see [container-jail.md](container-jail.md) and the site
guide [Containers (Docker & Podman)](https://tebako.org/docs/guides/containers/).

## The reference harness and its config

The reference agent framework is **Aider**, configured through its
checked-in hook config
[`tests/agent-matrix/reference/aider.conf.yml`](../tests/agent-matrix/reference/aider.conf.yml):

```yaml
# .aider.conf.yml
lint-cmd: "bash tests/agent-matrix/reference/aider-tool.sh lint"
test-cmd: "bash tests/agent-matrix/reference/aider-tool.sh test"
```

Copy that file to the project root as `.aider.conf.yml` (Aider reads it
from there). Both hooks go through
[`tests/agent-matrix/reference/aider-tool.sh`](../tests/agent-matrix/reference/aider-tool.sh),
which invokes the sandbox profile wrapper
[`tests/agent-matrix/profile-run.sh`](../tests/agent-matrix/profile-run.sh):

| hook | tool call | what it proves |
|---|---|---|
| `lint` | `profile-run.sh <workdir> check <workdir>/input.txt` | the untrusted fixture tool reads its staged input inside the granted workdir |
| `test` | `tests/agent-matrix/smoke.sh` | the full adversarial matrix + the four resource bounds + the audit journal |

The profile applied by `profile-run.sh` is the published one-line policy
(`sandbox.yaml`-equivalent) from the profile page:

```text
TEBAKO_JAIL="deny;<workdir>:<workdir>:rw;resources:cpu_seconds=60,memory=512M,processes=64,wall_seconds=300"
```

On macOS the `memory=512M` term is omitted: the kernel refuses
`RLIMIT_AS` below its address-space floor, so a memory declaration fails
the boot by name with exit 73 (spec 08 §7 row 30), exactly as the profile
page states. `TEBAKO_OFFLINE=1` keeps the run cache-only; a warm run
never fetches.

On Linux (x86_64/aarch64) append `;hardened` to the policy to select the
kernel-hardened tier (spec 08 §2.3): Landlock filesystem/port allow-list
+ seccomp-bpf + `no_new_privs`, armed by the runtime driver, covering
static binaries and raw syscalls for open/exec/network/namespaces. A host
below the required Landlock ABI, or a non-Linux platform (the Seatbelt and
AppContainer arms are tracked follow-ups), is a named exit-73 refusal —
never a silent downgrade to the cooperative layer.

For an installed, shimmed payload the adapter command is exactly the
profile page's one env line (no repo build required):

```sh
TEBAKO_JAIL="deny;/tmp/agent-work:/tmp/agent-work:rw;resources:cpu_seconds=60,memory=512M,processes=64,wall_seconds=300" \
  TEBAKO_OFFLINE=1 code-review run /tmp/agent-work
```

The exit codes an agent loop reads are the named contract: `0` finished
in bounds; `137` the wall watchdog fired (128 + `SIGKILL`); `152` the CPU
cap fired (128 + `SIGXCPU`); `73` the policy/resource spec could not bind
(or the macOS memory refusal); `70` a cache artifact failed its digest;
`69` offline and the cache missed. Every denial/kill also lands in the
audit journal (`$TEBAKO_JAIL_JOURNAL`, else `$TEBAKO_HOME/journal.log`)
as `event=jail-deny` or `event=jail-resource`.

## Public transcript

Hermetic reproduction from a clean checkout (macOS 14 / Linux; no
network, no published runtime pair — the local runtime pair is built from
the repo's own spec-29 launcher + preload shim + the tar image backend):

```console
$ cargo build -p libtfs-preload -p tebako-runtime-launcher
$ bash tests/agent-matrix/reference/aider-tool.sh lint
CHECK:OK bytes=22
$ bash tests/agent-matrix/reference/aider-tool.sh test
== agent-matrix: jail attack fixture
   open probe               reads the host secret (probe live)
   fs/mount/env vectors     17/17 refused EACCES
   audit journal            26 denial line(s), source=agent-matrix
== agent-matrix: resource bounds
   wall_seconds             held — SIGKILL (137), named line + journal
   cpu_seconds              held — SIGXCPU (152)
   processes (fork bomb)    held — BOUND:processes children=0 (EAGAIN)
   memory (macOS refusal)   held — exit 73, the kernel's RLIMIT_AS floor
   control (under bounds)   held — byte-identical to the deny arm
== verdict
   CONFORMANT: every vector refused with its named errno + journal line, and the resource axis held
```

The lint hook's `CHECK:OK` is the untrusted fixture tool reading its
staged input through the granted workdir under the full profile. The
test hook's output is the acceptance matrix: every attack vector is
refused with `EACCES` (13) and a matching `event=jail-deny` line; the
positive controls show the mounts and the grant still serve; the resource
rows show the wall watchdog's named line + `event=jail-resource`, the
`SIGXCPU` CPU cap, the fork bomb's `EAGAIN` bound, the Linux memory
ceiling (or the macOS named exit-73 refusal), and the under-bounds
control byte-identical to the deny arm.

## Third-party reproduction (copy-pasteable)

```sh
git clone https://github.com/tamatebako/tebako.git
cd tebako
cargo build -p libtfs-preload -p tebako-runtime-launcher
bash tests/agent-matrix/smoke.sh
```

Expected final line: `CONFORMANT: every vector refused with its named
errno + journal line, and the resource axis held`. The same matrix also
runs in CI:

- `crates/libtfs-preload/tests/agent_matrix.rs` — the injected shim
  (POSIX, per-test watchdog step in `.github/workflows/ci.yml`);
- `crates/tebako-driver/tests/agent_matrix.rs` — the driver boot path
  (every platform that ships the jail; the Windows symlink vectors skip
  with a loud `SKIP (named)` line when the host has no symlink privilege);
- `crates/tebako-driver/src/resources.rs` tests — the resource-axis
  kernel bounds (`wall_seconds` named line + journal, `cpu_seconds` →
  `SIGXCPU`, the fork bomb's `EAGAIN`, Linux `memory` ceiling and macOS
  named refusal).

## Honest boundaries

- This transcript runs the checked-in fixture through a locally built
  spec-29 runtime pair (hermetic). The release gate's
  [`ci/jail-conformance.sh`](../ci/jail-conformance.sh) remains the
  published-pair proof; it and the matrix share the same named exits and
  journal shape.
- Windows ships the driver jail without the preload injection tier; the
  driver matrix test covers the shared policy path on the windows-gnu
  leg, and the preload-only vectors are POSIX-only by construction
  (spec 08 §5's platform spawn boundary).
- Statically linked binaries and raw `syscall(2)` IO are out of scope for
  userland interposition (spec 08 §5, §7 row 17); on Linux the opt-in
  `hardened` profile (§2.3, §7 rows 34–41) closes the open/exec/network
  class at the kernel (Landlock + seccomp-bpf), with direct `stat`
  metadata as a named boundary (row 41). macOS Seatbelt and Windows
  AppContainer arms are named refusals until they land (row 39).
- The Aider hooks are the framework integration surface; the transcript
  records their exact configured commands invoked directly for hermetic
  reproduction (no framework install or model network call is needed).
