# Kernel-enforced bounds and egress: the honest layering

Normative source: [spec 08](spec/08-jails.md) §2.2 (resource axis), §2.3
(kernel-hardened tier), §2.5 (kernel bounds and egress tier, tebako#1464).
This page states, platform by platform, **what tebako enforces on its own**
(in-process / userland policy) and **what it enforces only together with an
OS sandbox** (cgroup v2, Job Objects, Landlock, seccomp, network
namespaces), and the limits of each. Nothing here is aspirational: every
row names the mechanism that answers the bound.

## The two layers

**Layer 1 — tebako alone (no privileges, no OS sandbox).** The runtime
driver and the preload shim enforce what a process can decide about
itself:

- filesystem grants (`TEBAKO_JAIL`, `default: deny` + mounts) — interposed
  in-process through the TFS layer for every call the process makes through
  the C library; a static binary or a raw `syscall(2)` bypasses this layer;
- network peer grants (`net:`) and `airgap` — interposed `connect`/
  `sendto`/`socket`, same bypass caveat;
- the resource axis: `setrlimit` (`cpu_seconds`, `memory`, `processes`),
  the wall watchdog (`wall_seconds`) and the die-with-root process group;
- on Windows the same bounds ride Job Objects (the platform's own
  accounting object — available to any process, no delegation needed).

**Layer 2 — with the OS sandbox (opt-in, kernel authority).**

| mechanism | platform | profile / axis | what it adds over Layer 1 |
|---|---|---|---|
| Landlock + seccomp-bpf + `no_new_privs` | Linux x86_64/aarch64 | `hardened=kernel` | filesystem allow-list and privileged-syscall denies that hold for static binaries and raw syscalls; socket-family deny under no `net:` grants; TCP port rules |
| cgroup v2 (`memory.max`, `cpu.max`, `pids.max`) | Linux, with a delegated cgroup v2 directory | `hardened=strict` | per-TREE process ceiling (`pids.max`), kernel OOM kill at the memory ceiling, a CPU-RATE ceiling (`cpu_max`) — `RLIMIT_NPROC` is per-real-uid and POSIX has no rate primitive |
| network namespace (`unshare`) | Linux | `netns: none`, `netns: loopback` | no egress path exists at all (no route, no interface) — egress is not merely refused, it is absent |
| kill-process seccomp posture | Linux | `hardened=strict` | an attempt at a privileged/namespace syscall kills the process instead of returning `EPERM` |
| Job Objects | Windows | `resources:` (always) | per-JOB `JOB_OBJECT_LIMIT_ACTIVE_PROCESS` (per-tree), per-process commit/time limits, `KILL_ON_JOB_CLOSE` |

## Platform matrix: what is enforced where

| bound / axis | Linux (tebako alone) | Linux (`hardened=strict` / `netns`) | macOS | Windows |
|---|---|---|---|---|
| `cpu_seconds` | `RLIMIT_CPU` → `SIGXCPU` (exit 152) | same (unchanged) | same | `JOB_OBJECT_LIMIT_PROCESS_TIME` (user-mode time only) |
| `memory` | `RLIMIT_AS` — allocation fails | `memory.max` (+ swap 0, `oom.group=1`) → kernel OOM kill, exit 137 | **named refusal** (exit 73): the macOS kernel refuses realistic `RLIMIT_AS` values | `JOB_OBJECT_LIMIT_PROCESS_MEMORY` (per-process commit) |
| `processes` | `RLIMIT_NPROC` (per-real-uid) | + `pids.max` (per-tree; counts threads as tasks) | `RLIMIT_NPROC` (per-uid) | `JOB_OBJECT_LIMIT_ACTIVE_PROCESS` (per-JOB, per-tree) |
| `wall_seconds` | watchdog: named stderr line + `SIGKILL` to the group (exit 137) | same | same | watchdog thread + `TerminateJobObject(137)` |
| `cpu_max` (CPU rate) | **named refusal** (needs `hardened=strict`) | `cpu.max` — throttles, never kills | named refusal | named refusal (a rate cap throttles; the axis promises a bound) |
| `netns: none` | named refusal unless Linux | fresh network namespace, no interface (`ENETUNREACH`) | named refusal | named refusal |
| `netns: loopback` | named refusal unless Linux | fresh network namespace, `lo` up only | named refusal | named refusal |
| `airgap` / `net:` grants | interposed socket/connect | + seccomp socket deny / Landlock port rules | interposed | interposed |
| `hardened=kernel/strict` | Linux arm (Landlock ABI ≥ 3, seccomp) | shipped | named refusal (Seatbelt arm is a tracked follow-up) | named refusal (AppContainer arm is a tracked follow-up) |

A **named refusal** is exit 73 (`EX_TEBAKO_JAIL`) with a message saying
what is missing; tebako never silently drops a declared bound.

## The honest limits

- **tebako alone is a policy layer, not a security boundary against
  hostile native code.** A payload that never calls libc (a static binary,
  raw `syscall(2)`) bypasses Layer 1 entirely for filesystem and network
  grants. `hardened=kernel` (Landlock + seccomp) closes that gap on Linux;
  the `netns` axis closes the egress gap on Linux; macOS and Windows
  stand on their inner cooperative layer plus whatever outer sandbox
  the operator adds (a container, Seatbelt, AppContainer — see
  [container-jail.md](container-jail.md)).
- **The cgroup tier needs delegation.** `hardened=strict` requires a
  writable, delegated cgroup v2 directory (systemd `Delegate=yes`, or
  `TEBAKO_CGROUP_ROOT`). Without one the boot refuses (exit 73) — it does
  not fall back to rlimits. A process that owns the delegated directory
  can move itself out; the tier protects against a payload unprivileged
  relative to its own delegation, which is the ordinary case.
- **The limit verdict is journaled best-effort.** The cgroup reaper is a
  post-fork child (same discipline as the wall watchdog): it writes
  `event=jail-resource bound=memory … cause=cgroup-oom` (or `bound=processes
  … cause=cgroup-pids`) when the root exits. A payload that kills the
  reaper loses the journal line, never the bound.
- **`cpu_max` throttles; it does not kill.** Pair it with `cpu_seconds` and
  `wall_seconds`, which do terminate.
- **`pids.max` counts tasks (threads included).** A Ruby or JVM runtime
  needs headroom for its own threads; budget them.
- **The strict seccomp posture is kill-on-attempt for the privilege deny
  list, not a syscall allowlist.** A default-kill allowlist would have to
  enumerate every syscall each interpreter reaches; the filter stays a
  deny-list (default-allow) and the spec says so.
- **The netns arm is armed once at the boot that declares it.** A
  descendant driver boot honors the inherited namespace and arms only a
  tighter one; `TEBAKO_NETNS` carries the mode, so a payload cannot loosen
  it by clearing its own spec.

## Verifying locally

```console
$ tebako audit --event jail-resource          # the limit verdicts
$ tebako audit --json --event jail-resource   # projected records (bound=, cause=)
```

On Linux the tier's own plan, delegation refusal and limit-file writing
are unit-tested on every leg (temp-directory fixtures); the kernel
execution (a real cgroup, a real namespace) runs on the Linux CI legs.
