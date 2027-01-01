# Spec 08 — Jails: host-access policy

Normative specification of host-filesystem access control for running
payloads. Status: SHIPPED (roadmaps 09 + 30 + 35) — the TFS enforcement
point (§1–§3) is SHIPPED in `crates/tfs` (policy model,
`tebako_fs_host_policy`, per-route EACCES/EROFS gating, symlink
re-validation, jail acceptance suite); the `TEBAKO_JAIL` env form of the
policy (§1) is SHIPPED with roadmap 30's preload shim (`tfs exec --jail`
carries it to native binaries); manifest integration (§4 —
`capabilities.host` in `crates/tpkg`), the press/dispatch surfaces
(`tebako press --jail` writing the package manifest's `jail:` block,
`tebako run`/`tebako-shim` `--jail|--mount|--no-host`), the bootstrap's
manifest∩user composition at handoff, and the audit-journal logging of
violations (`event=jail-deny`) are SHIPPED with roadmap 35. Enforcement
exists because every file access already flows through the TFS layer —
one choke point covers every consumer. The RESOURCE axis (§2.2 — bounded
consumption: `cpu_seconds` / `memory` / `processes` / `wall_seconds`) is
SHIPPED for the runtime-driver delivery on both arms — POSIX (rlimits +
the forked wall watchdog; the 2026-11-22 amendment, closing the
2026-10-26 scar: a jail probe's child ran 96.9 % CPU for 1d21h
unnoticed — the jail confined access but nothing bounded consumption)
and windows (Job Objects + the watchdog thread; 2026-11-23,
tebako#1101). The preload-only (`tfs exec`) arm is PLANNED, named in
§2.2 and §7 — never silently unbounded. The §1 deny rule's device-node
amendment (2026-11-25, tebako#1128 — the fixed device set is exempt from
every deny stance) is SHIPPED with the verdict-layer change and the
conformance suite's `devnull`/`devnullspawn` vectors. The §1a
mount-sidecar amendment (2026-12-08, tebako#1196 — the mounted images'
seal machinery is implicitly granted: entry dir rw, trust anchors ro by
longest prefix) is SHIPPED with the bind-call-site derivation and the
conformance suite's sidecar vector. The KERNEL-HARDENED tier (§2.3 — the
additive `hardened` profile: Linux Landlock + seccomp-bpf +
`no_new_privs`, armed by the runtime driver) is SHIPPED for Linux
x86_64/aarch64; macOS (Seatbelt) and Windows (AppContainer/restricted
token + Job Object) are named fail-closed refusals (exit 73) with their
arms tracked as follow-ups — never a silent downgrade, and the
preload-only delivery refuses a hardened spec by name (§2.3, §7 rows
34–41). The KERNEL BOUNDS AND EGRESS TIER (§2.5 — the `strict` hardened
profile's cgroup v2 delegation arm for `memory.max` / `cpu.max` /
`pids.max`, the `cpu_max` CPU-rate bound, and the `netns: none |
loopback` network-namespace arm) is SHIPPED for Linux with the portable
plan/refusal tests green on every leg; its kernel execution is exercised
only on the Linux CI legs (the macOS/Windows runners prove the named
refusals).

## 1. Policy model (docker `-v` semantics)

```yaml
jail:
  default: open | deny          # open = today's behavior (cwd + writes pass through)
  mounts:
    - host: $HOME/sources
      mount: /work
      access: ro | rw
  argument_files: auto-allowed  # the input file you hand the command is allowed even under deny
```

**Three profiles:**
1. **full access** (`open`) — host cwd + writes pass through (today).
2. **directory-scoped** — cwd mapped to `/work`, rw; nothing else.
3. **file-scoped tight jail** (`deny` + argument files only) — run an
   untrusted payload against one input, nothing else.

**The `TEBAKO_JAIL` env form (the form the runtime driver and the preload
shim consume — the loader's wire spelling of a policy).** ABNF:

```abnf
policy      = default *(";" grant)
default     = "open" / "deny"
grant       = host-grant / argfile-grant / net-grant / resource-grant
            / hardened-grant
host-grant  = host-path ":" mount-path ":" access
host-path   = 1*(%x21-3A / %x3C-7E)        ; any visible char except ';'
mount-path  = 1*(%x21-3A / %x3C-7E)        ; the in-VFS point, same alphabet
access      = "ro" / "rw"
argfile-grant = "@" 1*(%x21-7E)            ; an argv file path, read-allowed
net-grant   = "net:" net-host [":" port]   ; an outbound peer grant (the
                                           ; network axis, §2)
net-host    = 1*(%x21-29 / %x2B-39 / %x3C-7E) ; a dns name or IP — no ':' or ';'
port        = 1*DIGIT
resource-grant = "resources:" assignment *("," assignment) ; §2.2 — the
                                           ; consumption bounds
assignment  = resource-key "=" resource-value
resource-key = "cpu_seconds" / "memory" / "processes" / "wall_seconds"
resource-value = 1*DIGIT [ memory-unit ]   ; decimal; zero is out of range
memory-unit = ("K" / "M" / "G") [ "B" ]    ; memory only, case-insensitive,
                                           ; 1024-based — a suffix on any
                                           ; other key is malformed
hardened-grant = "hardened" [ "=" hardened-value ] ; §2.3 — the kernel tier
hardened-value = "true" / "false" / "kernel" / "off"
airgap-grant = "airgap"                            ; the enforced air-gap mode (§2.4, tebako#1397)
```

`open` grants host cwd + writes (today's behavior); `deny` is the
default-deny floor. Each `;host:mount:access` grants the host path at the
mount point with the named access; `;@path` auto-allows an argument file
even under deny. The grammar's alphabet excludes `;` (the grant
separator); a windows drive-qualified floor spelling is NOT carried (the
right-split cannot — every consumer re-derives the floor at its own
bind, §2's inheritance rule). Examples: `deny;/home/u/src:/work:rw`,
`deny;/home/u/src:/work:rw;@/home/u/in.csv`, `open`. A network grant is
its own form: `deny;net:example.com` (the host, any port),
`deny;net:example.com:443` (one port), and the two compose with host
grants in any order. The resource grant (§2.2) is one comma-separated
directive — `deny;resources:cpu_seconds=60,wall_seconds=300`,
`open;resources:memory=256M,processes=64` — order-free with every other
grant form, duplicate keys a named error. Like `net:`, a `resources:`
token is never `host:mount:ro|rw` (a RELATIVE host path literally
starting `resources:` is pathological and loses the token). The
hardened profile (§2.3) is one directive: `deny;…;hardened`,
`hardened=true`, or `hardened=kernel` selects the kernel tier;
`hardened=false`/`hardened=off` explicitly selects the cooperative
compatibility mode (identical to omitting it). It requires the `deny`
default and cannot compose with `record`; a malformed value, a duplicate
directive, or a conflicting default is a named error, never a guess. The
YAML block form spells `hardened: true|false|kernel|off` (the same
`HostJail` model serves `capabilities.host`, the package `jail:` block,
and spec 23 D1's `needs.host` when that rename lands).

**The device-node exemption (2026-11-25 amendment, tebako#1128).** The
grammar governs host filesystem CONTENT; device files — `/dev/null`,
`/dev/zero`, `/dev/random`, `/dev/urandom` on POSIX; `NUL` on windows —
are process-essential kernel devices, not host content: no secret leaks
through them, and no payload widens its reach by opening them. The fixed
set is therefore always permitted read+write under EVERY policy — a deny
stance cannot deny it, and no grant narrows it (an ro bind over `/dev`
leaves `/dev/null` writable) — with no new grammar and no payload
opt-in: the exemption IS the jail semantics, applied at the verdict
(`HostPolicy::check`) ahead of every grant. The match is exact on the
canonical path: a lookalike (`/dev/nullify`), every other device node
(`/dev/sda`), and the device directory's enumeration all fall to the
policy's verdict — named-error discipline holds for anything the set
does not name. Like the floor (§2.1), the set amends only with a proven
platform-process consumer, never by anticipation. The evidence is the
metanorma tight-jail dogfood (run 45585078751, aarch64-macos):
`system(…, out: File::NULL)` — the gem ecosystem's adapter-probe idiom —
died `EPERM` on `/dev/null` under `deny;<cwd>:rw`, a jail that broke
programs without buying any confinement.

**The mount-sidecar family (2026-12-08 amendment, tebako#1196 — §1a).**
A mounted image is not just its backing file: the lazy-seal machinery
(spec 39) stages blocks into `<img>.tfs.blocks/`, assembles the sealed
image under `<img>.seal.part`, and commits `<img>.lazy.json` by
tmp+rename into the image's entry dir — and the boot itself reads the
descriptor, the digest anchor `<img>.sha256`, the origin marker
`<img>.origin`, the block manifest `<img>.blksum.json`, the signature
`<img>.asc`, and the pair-check `<img>.manifest.json` around it. On the
preload's delivery (spec 22 §3.6, darwin) the constructor installs the
bound policy before `main()`, so without a grant the driver's own seal
machinery dies under the payload's jail: the metanorma tight-jail
dogfood's aarch64-macos leg on runtime v0.17.20 (run 47974113703) failed
with `LazyStoreIo: read …/tebako-runtime-…macos-arm64.tfs.lazy.json:
Operation not permitted`, exit 255 — the second gated read of the family
(the quota resolve's `config.yaml` read was the first; the mount-quota
inheritance channel of spec 05 §4's 2026-12-07 amendment closed that
one). The family binds implicitly at every `HostPolicy::bind` call site
from the ctx's own mount table (`with_image_sources`, §2.1's floor
discipline — derived at every bind, never serialized, supersede-aware):
the image's entry dir is read-WRITE for the seal's staging, assembly,
and descriptor commit, and the trust-anchor family (`sha256`, `origin`,
`blksum.json`, `asc`, `manifest.json`) stays read-ONLY by longest prefix
so the store's integrity chain is unforgeable by the payload. The
payload's own lazy reads ride the ctx backend, not interposed opens —
this grant is the driver's seal machinery, not payload content, and
nothing is granted beyond what the process mounts anyway (the
loader-domain candidate of the issue's interim analysis was rejected for
exactly the widening this avoids: a store-home ro grant would have let
any jailed payload read every cached payload's bytes).

**The operator store grant (2026-12-09 amendment, tebako#1221 — §1b).**
The driver's own config/store resolution reads are its internal
operations, not payload host reads — the jail governs the payload's
host reads, never the driver's own. Under the deny default the
operator's declared CAs (`$TEBAKO_HOME/trust/ca/*.pem`, public keys and
certificates, never credentials) must stay readable for the boot's
trust-bundle merge (spec 17 §2.3), or `trust_store_pems` fails closed
with `cannot read the CA trust store …: Operation not permitted`, exit
255 — the metanorma tight-jail dogfood's aarch64-macos leg on runtime
v0.17.21 (run 48287504792), the read past the sidecar-fixed lazy
descriptor. The grant binds implicitly at every `HostPolicy::bind` call
site (`with_operator_store`, the same floor discipline as the sidecar
family — derived at every bind, never serialized, supersede-aware): the
operator store is read-ONLY and its ancestors join the traverse set, so
the boot's trust-bundle merge completes. `config.yaml` is NOT granted
here: it is credential-bearing and stays denied by design — the
mount-quota inheritance channel of spec 05 §4's 2026-12-07 amendment is
the deliberate answer, never a grant.

**The exec-cache grant (2026-12-10 amendment, tebako#1196's tight-jail
proof — §1b).** The driver's own materialization writes — the preload
shim and the native-closure copies under `<exec-cache>/tebako-dlcache/`
(the macOS persistent tier, tebako#1026) — are its internal machinery,
never payload host IO. Under the deny default a shim-declaring env image
otherwise dies at boot with `env image declares preload_shim … cannot be
materialized (Input/output error)`, exit 255 — the metanorma tight-jail
dogfood's aarch64-macos leg on runtime v0.17.22 (run 48490641909), the
write past the operator-store fix. The grant binds implicitly at every
`HostPolicy::bind` call site (`with_exec_cache`, the floor's discipline
— derived at every bind, never serialized, supersede-aware): the
`tebako-dlcache` namespace is read-WRITE (the materialize commit lands
there) and its ancestors join the traverse set. The base resolves exactly
like the writer's own: `TEBAKO_EXEC_CACHE`, else the process temp dir.
The per-process `tebako-dl-<hex>` leaf is NOT granted — it is
unauthorable by design (§3's note) and no evidenced consumer writes it
post-bind.

## 2. Semantics

- Writes to an `ro` mount fail `EROFS`; paths outside every mount fail
  `EACCES`. Payload images themselves are always ro (spec 11).
- Symlinks resolve inside the granted view: realpath checked at bind
  time, re-validated on each open.
- **Precedence (locked):** the package's manifest REQUESTS access
  (`capabilities.host`); the user can always TIGHTEN it
  (`tebako run --jail pkg`, `--mount src:/work:rw`, `--no-host`) — user
  policy always wins. Signed/trusted payloads may get wider latitude by
  policy choice, never by bypass.
- Violations are logged to the tebako audit journal with path + syscall
  class.
- **Network (the second axis — §1's grammar gains `net:` grants):**
  an outbound `connect` to an ungranted peer fails the policy's named
  refusal and journals the peer, exactly the fs axis's shape. Deny is the
  floor: with no `net:` grant, every outbound connection is refused. DNS
  resolution is allowed unconditionally — a query leaks a name, never
  payload bytes, and a grant names hosts whose addresses must resolve
  (the documented carve-out, in the manifest). User tightening intersects
  the manifest's network request exactly as on the fs axis: the tighter
  answer for every peer survives; the preload shim judges, never the
  payload.

## 2.1 The platform floor (locked 2026-08-14)

Every policy bound under the `deny` default gains the **platform
floor**: a fixed per-platform set of read-only grants covering the
surface a spawned interpreter or runtime physically cannot boot
without. The floor exists because the failure mode for a missing
platform grant was never a policy verdict — under a scratch-only jail
(`deny;<scratch>:<scratch>:rw`) the JVM crashed with a SIGSEGV at
`getMacOSXLocale` (its locale/framework init NULL-derefs when reads
under `/usr` are denied; spec 22 phase-E dogfood, 2026-08-13). A jail
whose denial crashes the child in someone else's library is wrongly
constructed: denying the platform surface never produced a working
process, so the floor grants it always.

- **Entries (evidence-driven):**
  - macOS — `/usr`, `/System`, `/Library` (the proven set above).
  - windows — `%SystemRoot%\System32` (the loader's DLL root; no
    process resolves its imports without it), `%SystemRoot%\SysWOW64`
    (the 32-bit view for 32-bit children), `%SystemRoot%\Fonts` (the
    GDI font tree GUI runtimes enumerate — the JVM's AWT init reads
    it). `%SystemRoot%` resolves at bind (`C:\Windows` when unset).
  - Other unix — none today; an entry joins a list only with a proven
    platform-process consumer, cited by run. The lists are amended by
    evidence, never by anticipation.
- **Supersede rule:** an authored mount covering a floor path (same or
  an ancestor prefix) supersedes the floor entry — the floor never
  narrows what the author allowed. Widening a floor path to `rw` is
  therefore one authored grant away; there is no way to drop a floor
  path short of not denying (see below) — that is the point of a floor.
- **Bind semantics:** the floor applies at `HostPolicy::bind` (§3's
  single choke), only under the `deny` default — under `open` it grants
  nothing the default does not already allow, so the no-policy path
  stays byte-identical (`never_denies` keeps its exact meaning). A
  floor path absent on the host is skipped silently (it is a courtesy
  surface, not an authored request whose absence must fail the bind).
- **Ancestor traverse (locked 2026-08-14; extended 2026-10-08):** every
  bound grant — authored mount, floor entry, or `@file` argument-file
  grant — implies its strict ancestors are
  traversable: each ancestor answers an exact-path READ — never a
  prefix (no sideways exposure), never a write. Canonicalization walks
  are universal: the JVM reads its cwd and every ancestor at VM init,
  and the factory's jailed_exec leg died with "Could not determine
  current working directory" when the chain was denied (PR #95 macOS
  legs). The `deny:arg` profile's file grants join the same rule
  (2026-10-08, tebako#539): a granted input file you cannot stat your
  way to is unusable — the JVM died at VM init under `deny:arg` with a
  granted file in a denied cwd chain. The set is derived at bind —
  never authored, never serialized.
  It is what makes an authored `$CWD`-style grant sufficient in
  practice: the payload names the directory it works in; the platform
  walk to reach it passes by construction.
- **Inheritance:** floor mounts are NOT serialized into `TEBAKO_JAIL` —
  the env grammar's `host:mount:ro|rw` right-split cannot carry a
  windows drive-qualified floor spelling, and it never needs to: every
  consumer re-derives the floor at its own bind (supersede makes that
  idempotent), so a spawned child's inherited spec plus its bind yields
  a policy identical to the parent's. Enforcement treats authored and
  floor mounts as one longest-prefix set.
- **The boundary (what never joins):** the floor is SYSTEM surface
  only. The workload's own tool tree (a JRE, a third-party install)
  and the user's home stay authored grants — an operator's `deny` must
  not silently read-expose private data, and the prefix grammar cannot
  express the "stat-only" grant the macOS CFPreferences home probe
  needs (spec 22 §3.4's journal-pinned chain, 2026-08-14: floor →
  named `jvm.cfg` error → named `InternalError` → boot with `<jre>:ro`
  + `<home>:ro`). The floor's promise is the end of the segfault
  class: every missing grant surfaces as the workload's own named
  error, pinned in the audit journal — never a crash in someone else's
  library.

## 2.2 The resource axis — bounded consumption (locked 2026-11-22; the windows arm, 2026-11-23)

The jail's first axis confines ACCESS (fs, network). The resource axis
bounds CONSUMPTION. The evidence for requiring it is ours: on
2026-10-26 a jail probe's child ran 96.9 % CPU for **1 day 21 hours**
before anyone noticed — the jail held, nothing bounded the runaway.
Hermetic is confined AND bounded; docker has cgroups, and the jail needs
the userland equivalent or "safer than a container" is false. Like the
jail, bounding is **opt-in**: a policy without `resources:` is
byte-identical to before (unbounded — today's behavior, always).

**The four bounds (MECE; the only spellable keys).** The YAML block form
(the payload manifest's `capabilities.host` and the package manifest's
`jail:` block, §4):

```yaml
resources:
  cpu_seconds: 60        # CPU time ceiling, seconds
  memory: 256M           # address-space ceiling, bytes — bare integer or
                         # a K/M/G (1024-based, case-insensitive, optional
                         # trailing B) suffix; both forms are bytes
  processes: 64          # process-count ceiling
  wall_seconds: 300      # wall-clock ceiling, seconds
```

The env form is one directive of comma-separated assignments
(`resources:cpu_seconds=60,memory=256M,processes=64,wall_seconds=300`),
order-free; any key may appear alone. Malformed input is a named error,
exit 73 (`EX_TEBAKO_JAIL`) — unknown or duplicated keys, empty or
non-numeric values, zero, `u64` overflow, a unit suffix on a non-memory
key — never a guess.

**Enforcement (the runtime driver — SHIPPED on POSIX and windows; the
preload-only arm PLANNED below).** The runtime driver installs the
resource arm in `apply_jail` — the same boot moment as the jail itself
(after the mounts, before the interpreter handoff), so the limits cover
the interpreter and every descendant it spawns (on POSIX the rlimits
inherit across fork/exec; on windows every child the interpreter spawns
is inside the parent's Job Object — either arm's preload-delivered
native child of a bounded tree is therefore kernel-bounded and never
re-applies). The mapping:

| key | POSIX mechanism | windows mechanism | the payload-visible answer at the bound |
|-----|-----------------|-------------------|------------------------------------------|
| `cpu_seconds` | `setrlimit(RLIMIT_CPU)` soft = v, hard = v+1 grace (bounded by the inherited hard limit) | `JOB_OBJECT_LIMIT_PROCESS_TIME` (per-process user-mode) | POSIX: `SIGXCPU` death (128+24 from the parent) at the soft ceiling on both Linux and macOS — Linux SIGKILLs directly when soft = hard, so the one-second hard grace preserves the named answer, and a payload that ignores SIGXCPU is SIGKILLed at the hard ceiling; windows: the kernel terminates the process at the ceiling (no signal spelling — the kernel's chosen exit) |
| `memory` | `setrlimit(RLIMIT_AS)` — Linux (the macOS kernel refuses realistic values, below) | `JOB_OBJECT_LIMIT_PROCESS_MEMORY` (per-process commit) | address-space growth fails — the interpreter's own allocator error (ruby: `NoMemoryError`) |
| `processes` | `setrlimit(RLIMIT_NPROC)` | `JOB_OBJECT_LIMIT_ACTIVE_PROCESS` (per-JOB — the per-tree primitive POSIX lacks) | POSIX: `fork`/`spawn` fails `EAGAIN`; windows: children past the ceiling are terminated at creation |
| `wall_seconds` | the driver's watchdog (below) | the driver's watchdog thread (below) + `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` | the named stderr line + the tree's kill (POSIX: the process group's `SIGKILL`; windows: `TerminateJobObject` at exit 137 — one verdict on both arms) |

The windows mapping is deliberate where the primitives do not line up:
`cpu_seconds` rides the per-process user-mode clock
(`JOB_OBJECT_LIMIT_PROCESS_TIME`) because Windows offers no user+kernel
ceiling — the job-wide aggregate (`JOB_OBJECT_LIMIT_JOB_TIME`) would let
one hungry child spend the tree's whole budget, and CPU rate control
throttles where the axis promises death (a throttled runaway is still
running at the deadline). `memory` is per-process commit
(`JOB_OBJECT_LIMIT_PROCESS_MEMORY`), never the per-job aggregate
(`JOB_OBJECT_LIMIT_JOB_MEMORY`): a sibling's footprint must not kill an
innocent process — the POSIX arm's per-process shape. `processes` is the
one bound where windows is the stronger arm:
`JOB_OBJECT_LIMIT_ACTIVE_PROCESS` is per-JOB — genuinely per-tree, the
primitive POSIX lacks without cgroups — so a bound at or below the
tree's current size forbids exactly the new children, never the uid's
unrelated processes. The job's `KILL_ON_JOB_CLOSE` flag arms exactly
when the watchdog arms (`wall_seconds`, below): the job's sole handle is
the arming process's, so the root's exit closes it and the kernel reaps
the tree — the windows spelling of die-with-root.

A `setrlimit` the kernel refuses (e.g. a spawned-runtime child whose
composed union would exceed the tree's inherited hard limit) fails the
boot by name, exit 73 — a bound is never silently loosened; on windows
the same posture covers the Job Object calls (a create, limit-set, or
assign the kernel refuses — e.g. a spawned-runtime child nesting under
the ancestor's job).

**Platform reality (macOS).** The macOS kernel refuses
`setrlimit(RLIMIT_AS)` for any value below its address-space floor —
2^39 bytes on arm64, the user map's maximum extent (measured 2026-11-22:
2^38 → `EINVAL`, 2^39 accepted; `RLIMIT_DATA` and `RLIMIT_RSS` share the
refusal and enforce nothing) — and nothing at or above the floor is a
bound. A `memory` declaration that cannot hold therefore fails the boot
by name (exit 73 — never a silent clamp): the axis is enforceable on
Linux; on macOS the named refusal IS the answer (§7 row 30), and row
26's control arm declares its memory bound on Linux only.

**The honesty notes (what the bounds ARE):**
- `cpu_seconds` counts CPU, not wall: a sleeping payload never reaches
  it. Pair with `wall_seconds` for runaways that do not burn. On windows
  the clock charges user-mode time only
  (`JOB_OBJECT_LIMIT_PROCESS_TIME`); kernel-mode time is uncharged —
  Windows exposes no user+kernel ceiling.
- `memory` covers the WHOLE process — the runtime's own footprint is
  inside the budget (a runtime that needs 300 MB dies under
  `memory: 256M` at boot; budget the interpreter).
- `processes` is `RLIMIT_NPROC`, a **per-real-uid** ceiling, not a
  per-tree one (linux counts tasks, macOS processes) — POSIX userland
  has no per-tree process primitive without cgroups (the named
  non-goal, §5). Declare it against the uid's current count; a bound at
  or below that count forbids ALL forking. On windows the same key is
  per-JOB — genuinely per-tree (`JOB_OBJECT_LIMIT_ACTIVE_PROCESS`, the
  table above). On Linux under `hardened=strict` (§2.5) the same key
  ALSO lands in the child cgroup's `pids.max` — the per-TREE primitive,
  which counts threads as tasks (budget the interpreter's threads).
- `wall_seconds` is the tree's wall-clock budget (below). Clock-set
  jumps skew the cross-process inheritance note below by their jump —
  wall is not a precision instrument across `adjtime`.

**The wall watchdog (the `wall_seconds` mechanism, POSIX).** The
tree-root driver — the first driver boot in the process tree that sees
the bound — ensures process-group ownership (`setpgid(0,0)` when not
already a group leader; a group leader cannot re-group and does not need
to), then forks a watchdog child and exports
`TEBAKO_RESOURCE_DEADLINE=<unix seconds>` (a contract variable — it
survives the tebako#737 scrub and flows to every descendant). The
watchdog polls on a 50 ms slice and fires on either condition:

1. **Deadline** — the named line
   (`tebako-driver: resource bound exceeded (wall_seconds=<n>) — the
   payload process group was killed`) on stderr, an
   `event=jail-resource bound=wall_seconds op=kill cause=wall` line in
   the audit journal (best effort, raw `open(2)`/`write(2)` — the
   watchdog is a post-fork child and touches no shared state), then
   `SIGKILL` to the process group.
2. **Root exit** — the arming process is gone (the watchdog watches its
   parent's pid): the same kill with `cause=root-exit`. **A bounded
   run's tree dies with its root** — the orphan class of the 2026-10-26
   scar closed by construction, transitively: every armed watchdog
   watches its own armer, so a middle layer's death reaps its subtree.

**The wall watchdog, windows.** The same plan algebra and the same
`TEBAKO_RESOURCE_DEADLINE` contract variable; the mechanism is a thread
inside the arming process, not a fork. The tree-root driver creates the
Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, assigns itself,
exports the deadline, and spawns the watchdog thread, which sleeps to
the deadline and fires: the same named stderr line (`tebako-driver:
resource bound exceeded (wall_seconds=<n>) — the payload process tree
was killed (the job object)`), the same `event=jail-resource
bound=wall_seconds op=kill cause=wall` journal line, then
`TerminateJobObject(job, 137)` — 137 because it is the POSIX arm's
observed number (128+9): one verdict on both arms. The root-exit reap
needs no watcher and writes no journal line: the job's sole handle is
the arming process's, so the root's exit closes it and the kernel kills
the tree (`KILL_ON_JOB_CLOSE`) — die-with-root enforced below userland;
nothing survives the root to journal `cause=root-exit`, and nothing
needs to.

**Deadline inheritance.** A descendant driver boot (the spec 30
spawned-runtime child) reads the inherited deadline: a descendant whose
composed `wall_seconds` is TIGHTER than the inherited remaining budget
re-groups its own subtree (a `setpgid` on POSIX, a nested Job Object on
windows) and arms its own watchdog at
`min(own, inherited)`; a descendant without a tighter wall arms nothing
(the root's watchdog covers it). The tree's ceiling therefore holds
through every composition — no spawn chain outlives the root's declared
wall. A malformed `TEBAKO_RESOURCE_DEADLINE` is a named error (exit 73):
the inheritance channel never degrades silently. `wall_seconds` is the
only inherited bound; the rlimits are kernel-inherited by construction
and the per-process composition (`union`, §4) still applies — clamped
by the kernel's inherited hard limits (above).

**Named boundaries (never implied):**
- A payload that calls `setsid(2)` deliberately leaves the watched
  group. POSIX userland without cgroups cannot hold a determined
  escapee; the escape requires the payload's own syscall and is OUT OF
  SCOPE (§5), exactly the static-binary class on the fs axis.
- A wall-bounded payload that LEADS a job-control pipeline group cannot
  re-group (POSIX forbids a group leader `setpgid`), so its watchdog's
  kill covers the whole job group — wrap it (`( pkg )`) to isolate.
- When the arming process was not already a group leader (a CI
  supervisor's child), re-grouping moves the payload out of the
  supervisor's signal group: the supervisor's SIGTERM/Ctrl-C no longer
  reaches it and the declared wall remains the ceiling. This is the
  tree-kill mechanism's price; it engages only when `wall_seconds` is
  declared.
- **Windows: SHIPPED (2026-11-23, tebako#1101)** — Job Objects with
  `JOB_OBJECT_LIMIT_PROCESS_TIME` / `JOB_OBJECT_LIMIT_PROCESS_MEMORY` /
  `JOB_OBJECT_LIMIT_ACTIVE_PROCESS` (+ `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`
  when the watchdog arms) and the watchdog thread's
  `TerminateJobObject(…, 137)` wall verdict. The honesty deltas against
  the POSIX arm: `cpu_seconds` charges user-mode time only; `memory` is
  per-process commit, never the per-job aggregate; `processes` is
  per-JOB — genuinely per-tree, the primitive POSIX lacks; and the
  `setsid` escape class has no windows spelling — the arm grants no
  breakaway (`JOB_OBJECT_LIMIT_BREAKAWAY_OK` /
  `JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK` are never set), so a windows
  payload cannot leave its job. The grammar is stable across both arms.
- **The preload-only delivery (`tfs exec`): PLANNED** — the preload
  constructor is the named seam for the same rlimits; today the
  `tfs exec` surfaces REFUSE a `resources:`-carrying spec by name (never
  a silent drop), and a preload-delivered child of a driver-rooted
  bounded tree is kernel-inherited-bounded (it re-parses the spec, so
  the directive parses there by design).
- `record` composes with `resources:` (bounds are not grants — the
  record rejection covers mounts, net grants, and argument files only);
  the watchdog's kill lands in the same journal.

## 2.3 The kernel-hardened tier (locked 2026-12-28, tebako#1349)

The cooperative preload/rlimit jail is strong for code that calls libc
through the interposed surface; statically linked binaries and raw
`syscall(2)` IO bypass it (§5). The kernel-hardened tier is an additive
opt-in profile that maps the SAME policy grants into kernel confinement
and arms it in the runtime driver before the interpreter handoff.

**Grammar.** One directive in the env form (order-free with every other
grant form):

- `hardened` / `hardened=true` / `hardened=kernel` selects the `kernel`
  profile;
- `hardened=strict` selects the `strict` profile: the kernel profile plus
  the kernel bounds tier and the kill-process privilege posture of §2.5;
- `hardened=false` / `hardened=off` explicitly selects the cooperative
  compatibility mode (identical to omitting `hardened`).

Composition of the profiles is by domination: `strict` dominates `kernel`
in both `intersect` and `union` — a payload can never weaken a user's
`strict` request down to `kernel`.

The YAML block form (`capabilities.host`, the package `jail:` block,
and — when spec 23 D1's `needs:` rename lands — `needs.host`, the same
`HostJail` model) spells `hardened: true|kernel` / `false|off`.
Malformed values (`hardened=`, `hardened=strict`), a duplicate directive,
`hardened` under `open`, and `hardened` composed with `record` are
named errors — a security profile never guesses. Composition
(`intersect`/`union`, §4) is monotone: a hardened profile on either side
survives the compose (a payload cannot weaken a user's hardened
request).

**Enforcement point.** The runtime driver builds the kernel plan from
the bound effective policy (`HostPolicy::kernel_grants`: authored
mounts, platform floor, implicit sidecar/operator/exec-cache grants,
argument files) and arms it LAST in the boot, after every driver-side
host operation (mounts, materialize, injection) and before the
interpreter handoff. The arm is per-process and inherited across
`exec`/`fork` (kernel-enforced by construction), so the interpreter and
every descendant — including a static native child that never loads the
preload shim — are confined. The preload-only delivery (`tfs exec`, a
bare shim) cannot arm a kernel sandbox: a hardened spec there is a named
refusal, never a silent downgrade; a spawned child of a driver-hardened
tree inherits the armed kernel sandbox and is admitted through the
internal contract marker `TEBAKO_HARDENED=kernel` (exported only after
the arm succeeds; re-asserted across the interposed exec family like
`TEBAKO_JAIL`).

**Mapping (Linux — SHIPPED on Linux x86_64/aarch64):**

| policy input | kernel mechanism |
|--------------|------------------|
| authored mounts (`host:mount:ro\|rw`) | Landlock `PATH_BENEATH` allow-list rule (rw adds write/create/remove/rename/truncate; EXECUTE granted for authored/floor grants) |
| platform floor + Linux loader floor (`/usr`, `/usr/local`, `/bin`, `/sbin`, `/lib`, `/lib32`, `/lib64`, `/etc/ld.so.cache`, `/etc/ld.so.conf`, `/etc/ld.so.conf.d`, `/etc/localtime`, `/etc/hosts`, `/etc/resolv.conf`, `/etc/nsswitch.conf`) | read-only Landlock rules (the dynamic loader/shared libraries a runtime cannot boot without; re-derived like the cooperative floor, never serialized) |
| argument files | read-only file rule, no EXECUTE (input data, never executed) |
| device-node set (§1 amendment) | read+write file rules, no EXECUTE |
| audit journal path | read+write file rule (operator machinery; kernel-arm denials themselves are not journaled) |
| no `net:` grants | seccomp-bpf denies `socket(AF_INET/AF_INET6/AF_PACKET)` (EPERM); Landlock ABI ≥ 4 also handles TCP connect deny-all (UDP connect/send on ABI ≥ 10); DNS is denied with the network floor |
| `net:host:port` grants | Landlock port rules allow exactly the pinned TCP ports (UDP connect/send on ABI ≥ 10); host-name/peer matching stays the cooperative layer's; a port-open grant (`net:host`, no port) is a named refusal (kernel port rules cannot spell "any port") |
| `resources:processes=1` | seccomp single-process arm: `clone` allowed only with `CLONE_THREAD`, `fork`/`vfork` denied; the rlimits/wall watchdog (§2.2) stay armed |
| namespaces / privileged syscalls | seccomp-bpf denies `unshare`, `setns`, `mount`/`umount2`/`pivot_root`/`chroot`/`mount_setattr`/`move_mount`/`open_tree`/`fsopen`/`fsmount`/`fspick`, `ptrace`, `process_vm_readv`/`process_vm_writev`, `kexec_load`/`kexec_file_load`, module loading, `bpf`, `perf_event_open`, `userfaultfd`, keyring syscalls, `open_by_handle_at`, `swapon`/`swapoff`, `reboot`, hostname/domainname, `acct`, `quotactl`, `syslog`, `personality`, `io_uring_setup`, `pidfd_getfd`, the clock-settime family, `iopl`/`ioperm` (x86_64) with EPERM; `clone` namespace flags denied and `clone3` forced to ENOSYS so callers fall back to `clone`; a foreign ABI kills the process (`SECCOMP_RET_KILL_PROCESS`) |
| privileges | `PR_SET_NO_NEW_PRIVS` before `landlock_restrict_self` and the seccomp filter |

**ABI gates and fail-closed refusals (never a silent downgrade).**

- The filesystem arm requires Landlock ABI ≥ 3 (the `TRUNCATE` right;
  without it `truncate(2)` on a denied path would bypass the rules) and
  a kernel that reports Landlock at all; the network allow-list requires
  ABI ≥ 4. A host below the required ABI, a kernel without Landlock, or
  a Linux architecture outside x86_64/aarch64 is a named error, exit 73
  (`EX_TEBAKO_JAIL`) — the run is refused rather than downgraded.
- **macOS (Seatbelt / `sandbox_init`) — PLANNED, named refusal:** the
  arm is a tracked follow-up (§7 row 39). A hardened spec on macOS is a
  named exit-73 refusal naming Seatbelt; the cooperative jail stays the
  only shipped tier there.
- **Windows (AppContainer/restricted token + Job Object) — PLANNED,
  named refusal:** the arm is a tracked follow-up (§7 row 39). A
  hardened spec on windows is a named exit-73 refusal naming
  AppContainer; never a silent fallback to the preload tier.
- **Preload-only delivery (`tfs exec`, bare shim) — named refusal:** the
  constructor/binding refuses a hardened spec by name unless the process
  inherited an armed kernel sandbox (`TEBAKO_HARDENED=kernel`).

**Coverage and honesty (what the Linux kernel arm IS and is not):**

- **Covered by the kernel (static binaries and raw syscalls
  included):** host file open/read/write/create/exec outside the
  allow-list (EACCES); `truncate(2)`/write operations on denied paths;
  TCP connection to an ungranted port under a port-pinned policy
  (EACCES) and all external sockets under a no-`net:` policy (EPERM);
  namespace creation and the privileged/escape syscall list (EPERM);
  device-node creation (`MAKE_CHAR`/`MAKE_BLOCK` never granted).
- **Named boundaries (never claimed):**
  - **Direct `stat`/`getattr` metadata is NOT mediated by Landlock.**
    The kernel does not hook `inode_getattr`/`statx`, so a direct raw
    `stat` of a denied path still succeeds (metadata only; its content
    cannot be opened and its binary cannot be executed). The cooperative
    preload layer continues to deny `stat` for interposed calls; a
    static binary's direct metadata probe is a documented gap (§7 row
    41), not a claim.
  - **Host-name/peer filtering remains cooperative.** Landlock network
    rules match ports, not hosts: a pinned port grant allows that TCP
    port to ANY address at the kernel layer; the preload's resolver/peer
    observation enforces the host name for interposed callers. On
    Landlock ABI 4–9 UDP connect/send is not kernel-handled (the
    cooperative layer covers it); ABI ≥ 10 extends the arm to UDP.
  - **Landlock is a union allow-list.** A read-only rule on a file
    beneath a read-write directory grant cannot narrow that directory in
    the kernel arm (the kernel accumulates allow rules); the cooperative
    longest-prefix check remains authoritative for read-only
    trust-anchor narrowing under a writable sidecar entry dir.
  - **Kernel-arm denials speak named errnos, not journal lines.**
    Landlock/seccomp refusals have no userspace hook to append
    `event=jail-deny`; the cooperative/preload denials keep the journal
    shape (§2). The journal file itself is granted read-write so the
    resource watchdog and preload denials still record.
  - **`record` cannot compose with `hardened`** (record is allow-all
    observation; there is no allow-list to kernel-enforce).
  - **`--tebako-extract`** under a hardened boot writes only within the
    allow-list; an extraction destination outside the grants is denied
    by the kernel (a named IO error), not silently exempted.

**Compatibility mode.** Absence of `hardened` (or explicit
`hardened=false`/`hardened=off`) is byte-identical to the cooperative
preload/rlimit jail — the same policy grammar and messages as before.

**Tests.** The grammar is pinned in `crates/tpkg/src/jail.rs`
(`tpkg::jail::tests`) and `crates/tfs/src/policy.rs` (`policy::tests`);
the plan mapping (grants, loader floor, device set, argument files,
journal, ports, single-process, fail-closed refusals) in
`crates/tebako-driver/src/hardened.rs`; the Linux kernel arm by a
raw-syscall probe child (open/exec/stat boundary/network/namespace vs
grant-covered controls) and the driver-boot integration child in
`crates/tebako-driver/tests/agent_matrix.rs`; the platform refusal in
the same non-Linux test. The cooperative `tests/agent-matrix` matrix
stays unchanged and green.

## 2.4 The enforced air-gap mode (locked 2026-12-30, tebako#1397)

`tebako run --airgap` (and `TEBAKO_AIRGAP=1` on every dispatch/loader
surface) turns on the enforced network-deny mode: **no network operation
of any kind reaches the payload**, independent of the filesystem default
or any `net:` grant.

- **Grammar.** One order-free `TEBAKO_JAIL` token: `airgap` (also the YAML
  block's `airgap: true`). It composes with `open` / `deny` / `record`
  and with the other axes. A policy combining `airgap` with `net:` grants
  is a named error — never a silent partial policy. A malformed
  `TEBAKO_AIRGAP` value is a named error (73 loader-side, 64 CLI).
- **Composition is monotone.** `intersect` (user tightening) and `union`
  (spawn) both preserve `airgap`; an airgapped side caps every network
  grant the other side requested. `--airgap` on `tebako run` also strips a
  package manifest's `network:` request.
- **Enforcement.**
  - Cooperative tier: the preload shim interposes `socket(2)` — under
    airgap `AF_INET`, `AF_INET6` and `AF_PACKET` fail `EPERM` before the
    kernel creates the socket, journaled as `<ts> event=jail-deny
    family=<inet|inet6|packet> op=socket source=<s>`; the existing
    `connect`/`sendto`/`sendmsg` judgment (`net_check`) denies every peer
    under airgap even when the default is `open`. Local families
    (`AF_UNIX` and kin) pass (the fs axis's territory).
  - Kernel-hardened tier (§2.3): the seccomp socket deny-all arm is
    forced whenever airgap is set and the Landlock network arm has no
    port grants; the kernel refusal is `EPERM`.
  - The driver exports `TEBAKO_AIRGAP=1` and the effective `TEBAKO_JAIL`
    spec carrying `airgap` (synthesizing `open;airgap` when only
    `TEBAKO_AIRGAP=1` was handed); the bootstrap, shim and runtime-own
    surfaces compose the same token and stay cache-only (no download,
    install or registry action — the CLI refuses those verbs by name and
    `tebako-http` refuses every fetch with the named `AirgapDenied`).
- **Named refusal.** A payload's network attempt fails with `EPERM` and a
  named `event=jail-deny … op=socket|connect source=…` journal line; a
  boot with a malformed `TEBAKO_AIRGAP` or an airgap/net-grant conflict
  fails exit 73 naming the variable/policy. The run receipt (§4.6 spec 40)
  records the airgap flag and the effective policy digest.

## 2.5 The kernel bounds and egress tier (locked 2027-01-01, tebako#1464)

§2.2 bounds consumption with rlimits and a userland watchdog; §2.3 maps
the filesystem/network GRANTS into Landlock and seccomp. Neither holds a
determined runaway with kernel authority: `RLIMIT_NPROC` is per-real-uid,
not per-tree; a memory hog survives until the allocator fails; POSIX has
no CPU-RATE ceiling at all; and a payload that bypasses the preload
interposition still sits on the host network. This tier closes those
gaps with the kernel's own accounting objects, opt-in under one profile
and one axis.

**Grammar.** Two additions, both additive — absent, every surface is
byte-identical to before:

- the `strict` hardened profile: `hardened=strict` in the env form,
  `hardened: strict` in the YAML block (`capabilities.host`, the package
  `jail:` block). It requires the deny default like `kernel`, refuses
  `record`, and dominates `kernel` under composition (§2.3);
- the `cpu_max` resource key (`resources:cpu_max=150%`, YAML
  `cpu_max: 150%`): the CPU-RATE ceiling, a **percentage of one core**
  with the `%` REQUIRED (a bare number would be ambiguous between percent
  and cores), up to three fractional digits (per-mille resolution),
  positive. `cpu_max` REQUIRES `hardened=strict` — it is the cgroup
  tier's bound and has no rlimit counterpart, so declaring it under any
  other profile (or on a platform without the tier) is a named error,
  never a silently unenforced bound;
- the `netns` axis: `netns=none` / `netns=loopback` in the env form,
  `netns: none | loopback` in the YAML block. A policy combining `netns`
  with `net:` grants is a named error — an isolated namespace has no
  route to any granted peer (the issue sketch's "allowlist" mode IS the
  existing `net:` grant axis: its kernel arm is §2.3's Landlock port
  rules, not a namespace). Composition keeps the tighter isolation in
  both `intersect` and `union`.

**The Linux cgroup v2 arm (`hardened=strict`, SHIPPED).** The runtime
driver creates a child cgroup named `tebako-<pid>` under the delegated
cgroup v2 directory it runs in, writes the limit files, places ITSELF in
it (the driver is linked into the interpreter, so the interpreter and
every descendant are inside by construction) and forks a reaper that
records the verdict and removes the cgroup when the root exits:

| bound | cgroup file | content | the answer at the bound | journal |
|-------|-------------|---------|--------------------------|---------|
| `memory` | `memory.max`, `memory.swap.max=0`, `memory.oom.group=1` | the byte ceiling | the kernel OOM-killer kills the process tree (SIGKILL → exit 137) | `<ts> event=jail-resource bound=memory value=<bytes> op=kill cause=cgroup-oom source=<s>` |
| `processes` | `pids.max` | the count | `fork`/`clone` fails `EAGAIN` at the ceiling — the PER-TREE bound (`RLIMIT_NPROC` stays armed beside it) | `<ts> event=jail-resource bound=processes value=<n> op=refuse cause=cgroup-pids source=<s>` |
| `cpu_max` | `cpu.max` | `<quota_us> 100000` (per-mille × 100) | the kernel THROTTLES the tree to the quota per 100 ms period — a rate bound is not a kill; a throttled payload is still running | none (no verdict to record) |

`cpu_seconds` and `wall_seconds` are not cgroup-expressible (cgroup v2
has no cumulative CPU-time ceiling and no wall clock): they keep the
§2.2 rlimit/watchdog arm unchanged. `memory.swap.max=0` makes the
declared memory bound the WHOLE footprint — a hog the kernel can page
out is not bounded — and `memory.oom.group=1` makes the OOM killer take
the tree, never one innocent sibling.

**Delegation.** The tier uses the standard cgroup v2 delegation model:
the driver derives its own cgroup from `/proc/self/cgroup` (the
`0::<path>` line under `/sys/fs/cgroup`), checks `cgroup.controllers`
for the controllers the declared bounds need, writes
`cgroup.subtree_control` to enable them, and creates the child cgroup
there. An operator (or a test) may name the delegated directory
explicitly with `TEBAKO_CGROUP_ROOT`. Every step is fail-closed with a
named message, exit 73 (`EX_TEBAKO_JAIL`): no cgroup v2 hierarchy (no
`0::` line), an unreadable `cgroup.controllers`, a missing controller, a
`cgroup.subtree_control` write the kernel refuses (the delegated cgroup
has processes of its own), a `cgroup.procs` write the kernel refuses, a
fork the reaper cannot get — the run is REFUSED rather than run
unbounded. Never a silent downgrade to the rlimit-only arm.

**The inheritance rule.** The arming boot exports `TEBAKO_CGROUP=<child
cgroup path>` (a contract variable, it survives the scrub). A descendant
driver boot honors the inherited cgroup and creates no nested one — the
tree's bound holds by construction, and `TEBAKO_JAIL`'s composed bounds
stay clamped by the ancestor's cgroup. The reaper's journal lines use
the §2.2 field shape, so `tebako audit` (`--event jail-resource`) and
the audit-event projection surface them through the existing pipeline.

**The Linux network-namespace arm (`netns`, SHIPPED).** The driver moves
the run into a fresh network namespace before the interpreter handoff:
`unshare(CLONE_NEWNET)` when the process holds CAP_SYS_ADMIN, else
`unshare(CLONE_NEWUSER | CLONE_NEWNET)` with the uid/gid maps written
(`0 <euid> 1`, `setgroups` denied) — the same uid mapped, so host file
access is unchanged and the namespace's only extra capability is
CAP_NET_ADMIN inside it. `netns: none` brings nothing up (no usable
interface: `connect` fails `ENETUNREACH`); `netns: loopback` brings `lo`
up through the control socket (`SIOCGIFFLAGS`/`SIOCSIFFLAGS`) — local
IPC over `127.0.0.1` works, no external egress exists. Under
`hardened=strict` with `netns: loopback` the Landlock network arm is
NOT armed (`NetworkPlan::NamespaceOnly`) and the seccomp socket-family
gate stays open for AF_INET/AF_INET6: the namespace IS the enforcement,
and Landlock's port rules (which cannot allow loopback alone) would
otherwise deny the very IPC the mode promises. Under `netns: none` the
seccomp AF_INET/AF_INET6 deny and the Landlock deny-all arm stay armed
(stricter, never looser). The arming boot exports `TEBAKO_NETNS=<mode>`;
a descendant honors the inherited mode and arms only a tighter one (a
fresh `loopback` namespace under a `none` parent would re-grant
loopback). A `netns:` declaration on macOS or Windows is a named refusal,
exit 73 — those platforms have no network-namespace machinery.

**The kill-process seccomp posture (`hardened=strict`).** Under `strict`
the §2.3 filter's privilege/namespace deny list (`unshare`, `setns`,
`mount` and the mount family, `ptrace`, `process_vm_readv/writev`,
kernel module loading, `kexec_load`/`kexec_file_load`, `bpf`,
`perf_event_open`, `userfaultfd`, the keyring syscalls,
`open_by_handle_at`, `swapon`/`swapoff`, `reboot`, hostname/domainname,
`acct`, `quotactl`, `syslog`, `personality`, `io_uring_setup`,
`pidfd_getfd`, the clock-settime family, `iopl`/`ioperm` on x86_64) and
the `clone` namespace flags return `SECCOMP_RET_KILL_PROCESS` instead of
`EPERM`: a payload has no business making those calls, and a killed
attempt cannot retry around a returned `EPERM`. Everything else —
the socket-family gate, `clone3` → `ENOSYS`, the single-process arm — is
unchanged. **Honest boundary:** the filter stays a DENY-LIST
(default-allow); a default-kill allowlist would have to enumerate every
syscall a Ruby/CPython/JVM interpreter reaches, per architecture, and
any omission would kill a legitimate boot. The strict posture is the
kill-on-attempt privilege list, not a syscall allowlist, and the spec
says so rather than implying otherwise.

**Exit codes and verdicts.** A bound hit is named by its answer: the
kernel OOM kill's exit is 137 (SIGKILL — the same number the §2.2 wall
kill hands every process), a `pids.max` hit is an `EAGAIN` to the
payload's `fork` (not an exit), and `cpu.max` throttles. The pre-flight
refusals (no delegation, missing controller, no cgroup v2, a platform
without the tier, `cpu_max` under a non-strict profile, `netns` on
macOS/Windows) are exit 73 (`EX_TEBAKO_JAIL`) with the named message.

**Honest limits (what this tier is NOT).**

- **Linux-only.** macOS (no cgroup v2, no network namespaces) and
  Windows (Job Objects already carry the §2.2 bounds; no cgroup rate
  ceiling, no namespace) answer the tier with the named exit-73 refusal.
- **Not a security boundary for a privileged payload.** A process that
  can write the cgroup tree (the delegated owner) can move itself out;
  the tier protects against a payload that is unprivileged relative to
  its own delegation (the ordinary case), exactly as §2.3 states.
- **The reaper is best-effort.** The limit verdict is journaled by a
  post-fork child (the §2.2 fork discipline). A payload that kills the
  reaper (its sibling) loses the journal line, never the bound — the
  kernel bound holds regardless; the cgroup directory then remains until
  an operator removes it.
- **`cpu_max` is a rate, not a budget.** It throttles; it never kills.
  Pair it with `cpu_seconds` and `wall_seconds`, which do terminate.
- **A nested boot does not tighten the cgroup.** The inherited cgroup
  bound holds for the whole tree; the descendant's own (tighter) bounds
  stay enforced by its rlimits and watchdog, not by a nested cgroup.
- **Kernel-verdict denials are not `jail-deny` journal lines.** The
  `jail-resource` events come from the reaper's own read of
  `memory.events` / `pids.events`; there is no per-allocation trace.

**Tests.** The grammar is pinned in `tpkg::jail::tests`
(`resources_cpu_max_*`, `cpu_max_needs_the_strict_profile_and_strict_composes_by_domination`,
`netns_*`) and `tfs::policy`'s `kernel_bounds_tier_tests`; the plan,
delegation refusal, controller check and limit-file writing in
`crates/tebako-driver/src/cgroup.rs` (portable — temp-dir fixtures on
every leg); the netns plan/id-map and the non-Linux named refusal in
`crates/tebako-driver/src/netns.rs`; the audit projection of the
`jail-resource` cgroup events in `crates/tebako-cli/tests/audit_events.rs`.
The kernel execution itself (a real cgroup, a real namespace) runs on
the Linux CI legs only.

## 3. Enforcement point (the single choke)

New TFS C ABI entry:

```c
int tebako_fs_host_policy(int default_open /* 0 = deny */,
                          const tebako_host_mount_t* mounts, size_t n_mounts,
                          const char* const* arg_files, size_t n_arg_files);
```

- The host-passthrough path of every IO route consults the policy:
  prefix match + access bit per mount. `tebako_fs_stat/open/opendir/…`
  return `EACCES` (denied) / `EROFS` (ro write). The denial errno is
  the access class per POSIX — `EPERM` is privilege/ownership
  semantics — and ruby's `Dir.glob` swallows `EACCES` as an empty
  enumeration while raising `EPERM`, so `EPERM` at this surface
  killed deny-jailed ruby boots whose prelude stub-scans a denied
  dir (tebako#1218). The denial is still a decision, never a miss
  (`ENOENT` would be a lie: the path exists and is refused).
- The policy is about HOST paths; memfs mounts are unaffected.
- Implemented in the Rust TFS (`crates/tfs`) — the same layer that owns
  routing, so bootstrap, runtime driver, `tebako run`, and `tfs` all
  enforce identically with no per-app work.

### Shipped semantics (crates/tfs, roadmap 09)

- The policy is **process state, not namespace state**:
  `tebako_fs_unmount` does not reset it (fail-closed); a later
  `tebako_fs_host_policy` call replaces it. Install it after the payload
  mounts are established — the mount family's image read is itself
  policy-gated once a policy is active.
- Gated host-passthrough decisions: `open` (read and write modes),
  `stat`, `opendir`, `dlmap2file`, `extract_all`'s destination (a host
  write), and the mount family's image read. An allowed host path keeps
  the historic answer ENOENT ("not ours, pass through") for reads AND
  writes — under `open` a host write attempt therefore answers ENOENT,
  not EROFS, so the consumer's pass-through can perform the write
  (profile 1: "cwd + writes pass through"). Held memfs content is
  byte-for-byte unchanged (write opens on it stay EROFS).
- The per-process materialization tree is NOT a host path for policy
  purposes (tebako#502, 2026-08-30): a dlmap-marker path
  (`…/tebako-dl-<hex>/…` — closure copies and the home-layout
  whole-tree roots `tebako-home-<handle>/…`) the image does not answer
  is the runtime's own extraction served by its host copy. Every route
  (`open`/`stat`/`opendir`/`dlmap2file`) answers it ENOENT without
  consulting the policy: the hex leaf is per-process (unauthorable at
  bind — the path does not exist to canonicalize), the content rode in
  through the ungated extraction writes, and the tree is removed at
  process exit. This is what lets a wrapper-pattern runtime (spec 22
  §3's exec cache) compose with a `deny` jail. Amended 2026-12-15
  (tebako#1196): the dlmap-prefix redirect fires only when the image
  ANSWERS the tail — `open` matches `stat`/`opendir` here — so
  host-owned scratch inside the per-process tree (the driver's
  `<leaf>/wrap-bin/<name>` launchers, the dlcache book-keeping) takes
  this same ungated ENOENT host-copy answer, never the memfs
  redirect's policy check on the memfs-spelled tail.
- "Host path" means **any path the mounts do not hold** — outside every
  mount, or covered by a mount but absent from its image (spec 11 §2):
  the app payload mounts at `/` and the host filesystem stays
  reachable exactly through this rule.
- **The consumer must route, not just the engine** (tebako#917): a
  runtime whose IO shims call this family only for the paths the mounts
  COVER hands every uncovered path to the kernel, where this policy
  cannot see it. Such a shim asks `int tebako_fs_host_guard(void)` — 1
  when the installed policy judges an uncovered path (a deny or record
  default) — and routes every absolute path through the family while it
  answers 1. An allowed path still answers ENOENT, the pass-through
  signal these shims already honour, so an unguarded run is unchanged
  and a guarded one denies where it said it would. Coverage is a
  namespace test; a namespace test is not an enforcement point.
- A mount's access bit applies even under an `open` default (an ro bind
  is ro in an otherwise open namespace, docker-style); longest host
  prefix wins on path-component boundaries; argument files are an exact
  read-only grant, even under deny.
- The device-node set (§1's 2026-11-25 amendment, tebako#1128) answers
  allowed for read AND write ahead of every grant — the verdict's first
  check after canonicalization, so the deny stance cannot deny it and an
  ro bind over `/dev` does not narrow it. The needs generator (spec 23
  §8) excludes the same set: a manifest never claims a device node.
- Bind-time realpath covers mount sources and argument files (a missing
  one fails the install with its errno); every gated decision
  re-canonicalizes the target, so symlinks swapped in after install
  resolve to their target and escapes fail EACCES.

## 4. Manifest integration

The payload manifest (spec 03) gains `capabilities.host` — the access the
payload was built to need (e.g. metanorma: read the input file's
directory, write the output directory) — whose block carries a `network:`
list of outbound peers the payload was built to need (deny-by-default
with explicit grants; a data-only payload needs no network). Dispatch
surfaces (spec 07)
compose: manifest request ∩ user policy = effective jail, on both axes.

Since the 2026-11-22 amendment the block also carries `resources:` (§2.2
— the four consumption bounds), authored in the YAML block form. The
composition rules on the resource axis mirror the access axes' locked
precedence: **intersect (request ∩ user tightening) is per-key MIN** —
the tighter bound wins; a key present on either side survives (the
user's silence is not a tightening; the manifest's silence keeps the
user's bound) — and **union (the spec 30 §4 spawn bridge) is per-key
MAX**, because the child must be able to do what EITHER side declared,
still clamped by the kernel's inherited hard limits and by the
inherited wall deadline (§2.2).

### Shipped surfaces (roadmap 35)

- **Model:** `crates/tpkg/src/jail.rs` owns the authored shape (YAML
  block ↔ `TEBAKO_JAIL` env form ↔ `--jail` cli spec: `open` | `deny` |
  `deny:arg` | a YAML file | the env grammar) and the locked precedence
  algebra (`intersect` / `effective`): deny defaults win; each side's
  grants are capped by the other side's allowance at the same prefix (ro
  is sticky, a user `--no-host` drops request grants); argument files
  union and `auto-allowed` resolves argv files into read-only grants at
  dispatch. The payload manifest's `capabilities.host` and the package
  manifest's `jail:` block are both this type.
- **Press:** `tebako press --jail <spec>` writes the policy into the
  type-2 package manifest's `jail:` block (spec 02 §5b / spec 03 §6);
  block-less packages are byte-identical to before.
- **Bootstrap:** composes package `jail:` ∩ `TEBAKO_JAIL` at handoff and
  exports the effective policy as `TEBAKO_JAIL` (+ `TEBAKO_JAIL_SOURCE`
  = `manifest` | `user` | `manifest+user`, + `TEBAKO_JAIL_JOURNAL` →
  `$TEBAKO_HOME/journal.log`). Malformed policy fails closed, exit 73
  (`EX_TEBAKO_JAIL`). No policy: nothing exported (legacy byte-identical).
- **Dispatch:** `tebako run <pkg> [--jail <spec>] [--mount
  <host:mount:ro|rw>]... [--no-host] [--] [args...]` and the same flags on
  `tebako-shim` (consumed before `--`; the payload mirror carries
  `capabilities.host` from install time).
- **Audit journal (§2):** every denial in the TFS layer appends `<ts>
  event=jail-deny path=<p> op=read|write source=<s>` to the tebako
  journal (`TEBAKO_JAIL_JOURNAL` > `$TEBAKO_HOME/journal.log` >
  `~/.tebako/journal.log`), best-effort — journaling never fails the
  operation it audits. One exception, at policy-install time (locked
  2026-11-14): when `TEBAKO_JAIL_JOURNAL` explicitly names the journal
  and that file cannot be opened for append, a policy that can deny
  refuses to install — a named error, not a run — because a denial
  without its record is indistinguishable from a policy that never
  engaged. The implicit default-home journal keeps the best-effort
  shape, and per-event write failures on an opened journal never fail
  the audited operation.

## 5. Scope (honest, locked 2026-07-26; the network axis joins, 2026-11-07; the platform spawn boundary, 2026-11-11)

Jails cover the FILESYSTEM and the NETWORK. The `network:` list is the
enforcement contract: deny-by-default with explicit grants, judged
in-process at the preload's socket family — the §1 `net:` grant names an
outbound peer, and a `connect` to an ungranted peer fails the policy's
named refusal and journals it, exactly the fs axis's shape. Coverage:
every IO route through TFS — all interpreted payloads AND native binaries
running under the preload interposition shim (spec 07 §8 tier 1, whose IO
flows through the same `host_policy`); the exe shape (spec 22 §3.6)
exports the socket family, so an interpreted payload's own `connect`
binds to the judgment. The judged family is `connect`/`sendto`/`sendmsg`
plus the `getaddrinfo` observation (the name → address bridge a name
grant judges a numeric peer through). NOT covered: statically-linked
binaries (direct syscalls, no interposition point), any process that
escapes the shim, DNS resolution (allowed unconditionally in v1 of
the axis: a query leaks a name, never payload bytes, and a grant names
hosts whose addresses must resolve), AF_UNIX peers (the fs axis's
territory, never net-judged), the legacy resolver (`gethostbyname` —
a payload resolving through it judges by numeric spelling only),
macOS's `connectx` (no importer observed), and INBOUND service
(`bind`/`listen`/`accept` — the axis is outbound peers; a jailed payload
that listens is v2 territory) — all stated honestly in the manifest
and docs. OS-level confinement is SHIPPED as the opt-in kernel-hardened
tier (§2.3) on Linux — Landlock + seccomp-bpf + `no_new_privs`, armed by
the runtime driver, covering static binaries and raw syscalls for
open/exec/network/namespaces (§7 rows 34–38); macOS (Seatbelt) and
Windows (AppContainer/restricted token + Job Object) are named
fail-closed refusals (exit 73) with their arms tracked as follow-ups
(§7 row 39), never silently downgraded. Direct `stat` metadata under
Landlock remains a named boundary (§2.3, §7 row 41), and host-name
network filtering on the kernel arm stays cooperative.

The shim's coverage is SYMBOL-level (tebako#439): a jail holds only for
the libc entry points the shim interposes — the named list in
`crates/libtfs-preload` (lib.rs "Interposed surface"), which includes
the LFS64/fortify/versioned twins (`open64`/`openat64`/`fopen64`,
`__read_chk`/`__openat_2`, the `__xstat` family through `__fxstatat64`)
because glibc hands `_FILE_OFFSET_BITS=64`/`_FORTIFY_SOURCE`/pre-2.33
callers DISTINCT symbols that never touch the plain names (the #439
hole: OpenSSL's `o_fopen.c` defines `_FILE_OFFSET_BITS=64` itself, so
every `BIO_new_file`/`X509_LOOKUP_load_file` bound `fopen64` straight to
libc). The WRITE class rides the same gate (tebako#444, closing the
pre-existing hole the #439 read-class audit left): `open`/`openat` with
`O_WRONLY`/`O_CREAT`/`O_RDWR` were policy-gated by the engine's open
from the start, and `fopen`'s write/append/update modes (`w`/`a` bases,
every `+` update form including `r+`, the `x`-forms) plus `creat` now
route through `host_policy` BEFORE the real libc call touches the host
— a jailed write outside an rw grant is EACCES by name, a write against
an ro grant EROFS, and a write naming a memfs-held path is EROFS under
any policy (payload images are always read-only). Known-uncovered at
this layer: the remaining fortify open family
(`__open_2`/`__open64_2`/`__openat64_2` — no importer observed in the
0.16.6 linux-gnu runtime) and raw `syscall(2)` IO. Separately, the
runtime EXE's own statically-linked native libraries are gated only for
symbols the exe itself defines (spec 22 §2: `dlopen`/`dlerror` today —
defining the file-IO family in the exe is follow-up wiring in the
runtime factory, tebako-runtime-ruby); an
interpreter's patched IO and preload-delivered children are covered.

**The platform spawn boundary (tebako#1021):** a jailed payload's
UNPLANNED host child — an arbitrary host binary the interpreter spawns
outside any declared edge (ruby's `IO.popen(["cat", secret])`) — is the
one place the two platforms diverge today. On POSIX the preload tier
(`LD_PRELOAD` / `DYLD_INSERT_LIBRARIES`, spec 22 §3) inherits into the
child: the interposed exec judges the exec target and the child's own
reads route through the same bound policy, so the shell-out vector is
judged exactly like an in-process one. Windows has no injection tier yet
(spec 22, phase W): a spawned host child would run plain-host with the
bound policy invisible to it, so under any non-trivial policy the
unplanned spawn boundary is FAIL-CLOSED — the interpreter's spawn path
asks `int tebako_fs_spawn_host_permitted(void)` and refuses the spawn by
name when it answers 0. The export answers 1 exactly while the bound
policy is TRIVIALLY OPEN — the open default with no mounts and no
argument files, i.e. there is nothing to enforce; a process that never
bound a policy is trivially open by construction — and 0 under any
non-trivial one. The refusal is strictly narrower than POSIX by
necessity: POSIX can judge the exec TARGET and permit a granted binary,
while on windows the child's READS would escape, so the whole unplanned
spawn is refused. PLANNED children are unaffected: the spec 30/32
spawned runtime/payload edges re-apply their own jail union in-process
from the `TEBAKO_JAIL` trio (spec 30 §4), so no inheritance is needed.
The divergence is tracked as tebako#1021 until the windows injection
tier lands.

## 6. Executor-layer trust (locked 2026-07-27)

Tebako is the EXECUTOR of everything it runs — the parent that spawns
and owns the child. Mediating a child's syscalls (preload interposition
for dynamic children, seccomp user-notification for static children on
Linux) is the execution contract, not hijacking: a hostile party would
have to become the executor or the kernel to hold the same position,
and both are outside the jail's threat model by definition. Jails bind
the CHILD downward; they claim nothing about the executor or kernel
upward.

## 7. Conformance: the attack matrix (locked 2026-10-23)

A jail is only as good as the attacks it has been shown to stop. Every
vector below is either **blocked and proven by a named test**, or
**named out of scope with the reason** — there is no third state. The
host-filesystem vectors live in `crates/tfs/tests/jails.rs`; the
environment vector lives beside its implementation
(`crates/tebako-driver/src/env_scrub.rs`); the resource axis's grammar
lives beside its owners (`crates/tpkg/src/jail.rs` the authored model,
`crates/tfs/src/policy.rs` the engine mirror — one grammar, one message
set) and its platform mechanisms beside their armer
(`crates/tebako-driver/src/resources.rs`), with the end-to-end arms
(fork bomb, infinite looper, under-bounds control) in the release-gate
suite's resource arm (`ci/jail-conformance.sh`). `tests/agent-matrix/`
holds the executable adversarial acceptance matrix (tebako#1270): the
untrusted fixture attempts the full vector set — absolute/relative/`..`
escapes, symlink escapes and swap, nested-mount traversal,
env/argv/preload spoofing, and a fork bomb — with
`crates/libtfs-preload/tests/agent_matrix.rs` (the injected shim),
`crates/tebako-driver/tests/agent_matrix.rs` (the driver boot path on
every platform that ships the jail) and `tests/agent-matrix/smoke.sh`
(the invocation-profile transcript) asserting each named errno, journal
line and resource bound. All run on every
platform leg of every CI run and therefore on every release: a
regression reddens the release matrix, not a dashboard nobody reads.

| # | vector | verdict | the proof |
|---|--------|---------|-----------|
| 1 | lexical escape: `..`, doubled separators, `.` components inside a grant | blocked | `dot_dot_paths_normalize_lexically` |
| 2 | symlink escape: a link inside a granted tree pointing at a denied sibling (directory and file level) | blocked (EACCES) | `symlink_escape_attempt_fails` |
| 3 | TOCTOU: the tree is swapped for a symlink AFTER the policy was bound | blocked (EACCES) | `symlink_swap_after_bind_fails_on_revalidation` — every open re-validates through realpath |
| 4 | case folding: a denied path asked for with different case on a case-insensitive host | blocked (EACCES) | `case_variants_of_a_denied_path_are_denied` — the decision is taken on the canonical path (macOS `realpath` returns the on-disk case), so it never depends on what the filesystem thinks about case |
| 5 | write into a held (image) tree | blocked (EROFS) | `ro_mount_refuses_writes_with_erofs` |
| 6 | write outside every grant under an rw mount | blocked (EACCES) | `directory_scoped_mount_rw_works_and_sibling_denies` |
| 7 | enumeration of a denied host directory | blocked (EACCES, nothing listed) | `deny_all_cannot_enumerate_or_read_but_memfs_is_unaffected` |
| 8 | reads/stats of a denied host file | blocked (EACCES, never ENOENT — the denial is a decision, not a miss) | `deny_all_cannot_enumerate_or_read_but_memfs_is_unaffected` |
| 9 | extract-all as an ungated host write | blocked (gated) | `extract_all_is_a_gated_host_write` |
| 10 | covered-but-not-held path under a `/` mount (the mount must not become a hole) | gated (the host decision runs) | `covered_but_not_held_paths_fall_through_to_the_host_decision` |
| 11 | image reads through the policy | gated | `mount_family_reads_the_image_through_the_policy` |
| 12 | unmount under a live policy | fail-closed | `policy_survives_unmount_fail_closed` |
| 13 | malformed policy spec | fail-closed (named) | `policy_install_validates_its_arguments` |
| 14 | argument-file grant: only the declared file, nothing beside it | blocked | `tight_jail_allows_only_the_argument_file` |
| 15 | packager/CI credentials reaching the payload: `TEBAKO_GITHUB_TOKEN` and every other packager-side `TEBAKO_*` variable past the handoff | blocked (blanked, never logged; `env_pass` is the explicit opt-in) | `the_packager_token_is_scrubbed_and_the_contract_kept`, `the_env_pass_opt_in_carries_its_declared_names`, `the_factory_smoke_contract_survives_the_scrub` (spec 03 §2.10, tebako#737) |
| 16 | Windows alternate data stream (`file.txt:stream`) on a denied base | PLANNED — the decision rides the base path (a stream suffix is not a path component), and the proof lands with the windows leg that can exercise it | — (named, not claimed) |
| 17 | statically-linked binary, or raw `syscall(2)` IO (cooperative tier) | OUT OF SCOPE in the cooperative tier — no interposition point; §5 states it in the manifest and the docs. The hardened kernel tier (§2.3, rows 34–38) covers open/exec/network for static-binary/direct-syscall code on Linux; direct `stat` metadata remains a named boundary (row 41) | §2.3, §5 |
| 18 | fortify open family still uncovered (`__open_2`/`__open64_2`/`__openat64_2`) | OUT OF SCOPE — no importer observed in the shipped runtimes; the symbol list is the interposed surface's SSOT | §5 |
| 19 | the runtime EXE's own statically-linked stat/open definitions | OUT OF SCOPE today — gated only for the symbols the exe defines (spec 22 §2); follow-up wiring lives in the runtime factory | §5 |
| 20 | a payload's own sockets (network confinement) | blocked (EPERM) from the 2026-11-07 amendment — the §1 `net:` grant + the preload's socket family (`connect`/`sendto`/`sendmsg` judged, `getaddrinfo` observed for the name bridge; DNS itself never gated); a `connect` to an ungranted peer is the policy's named refusal | `net::tests::deny_judges_by_numeric_and_observed_name`, `net::tests::ipv6_peers_judge_by_observed_name`, `policy::tests::net_check_denies_only_under_deny_and_matches_port`, `policy::tests::jail_spec_parses_net_grants` + `net_grants_env_round_trip`, `needs::tests::network_lines_draft_peer_entries_preferring_the_name` |
| 21 | a jailed payload opening a listener (inbound service: `bind`/`listen`/`accept`) | OUT OF SCOPE in v1 — the axis judges OUTBOUND peers; inbound confinement is a later layer, named here so nobody reads the axis as bidirectional | §5 |
| 22 | an unplanned spawned HOST child (ruby's `IO.popen(["cat", secret])`) reading what the policy denies the parent | blocked — POSIX by the inherited preload tier (the exec target and the child's own reads are both judged); windows by the fail-closed spawn boundary (§5): under any non-trivial policy the spawn itself is refused. The end-to-end windows leg rides the runtime-side patch (tebako#1021; the conformance suite's shellout line carries a named KNOWN-GAP until a published runtime pair calls the export) | `spawn_host_permitted_is_the_platform_spawn_boundary`, `policy::tests::trivially_open_is_exactly_the_unauthored_open_default`, the contract C harness's `spawn_host_permitted=1` line |
| 23 | a fork bomb under a declared `processes` bound | bounded — `fork` fails `EAGAIN` at the `RLIMIT_NPROC` ceiling; the bomb dies by name at the bound and the watchdog reaps its sleeper children with the root (§2.2's die-with-root) | the conformance suite's resource arm (`ci/jail-conformance.sh` — POSIX, `--pair`); `resources::tests` (the rlimit mapping + the syscall-level fork probes) |
| 24 | an infinite-looper under a declared `wall_seconds` bound | killed at the bound — the watchdog's named stderr line, the `event=jail-resource` journal line, the process group's `SIGKILL`; the observed exit is the signal | the conformance suite's `wall` arm; `resources::tests::the_watchdog_kills_the_group_at_the_deadline` |
| 25 | an infinite-looper under a declared `cpu_seconds` bound | `SIGXCPU` death at the `RLIMIT_CPU` ceiling | the conformance suite's `cpu` arm; the `resources::tests` rlimit mapping |
| 26 | an under-bounds control run (generous `cpu_seconds`/`memory`/`processes`/`wall_seconds` declared, nothing stressed) | passes byte-identically to the unbounded run — the axis never perturbs an in-budget payload (the memory declaration rides on Linux only; macOS omits it — the kernel's RLIMIT_AS floor, §2.2) | the conformance suite's `control` arm |
| 27 | windows resource enforcement | SHIPPED (2026-11-23, tebako#1101) — Job Objects (§2.2): `PROCESS_TIME` / `PROCESS_MEMORY` / `ACTIVE_PROCESS` (+ `KILL_ON_JOB_CLOSE` when the wall arms), the watchdog thread's exit-137 wall verdict, the kernel's close-at-exit reap; the fail-closed stub is gone | the conformance suite's windows resource arm (`ci/jail-conformance.sh` — windows, `--pair`); `resources::tests` (the job-limit mapping, the shared deadline algebra) |
| 28 | the preload-only delivery (`tfs exec`) of the resource axis | PLANNED — the preload constructor is the named seam; today the `tfs exec` surfaces refuse a `resources:`-carrying spec by name, and a driver-rooted bounded tree's native children are kernel-inherited-bounded (§2.2) | §2.2 |
| 29 | a payload calling `setsid(2)` to escape the wall group | OUT OF SCOPE — POSIX userland without cgroups cannot hold a determined escapee (the escape needs the payload's own syscall); cgroup-grade per-tree accounting is the named non-goal (§5) | §2.2 |
| 30 | a declared `memory` bound on macOS | refused by name at boot (exit 73) — the kernel refuses `RLIMIT_AS` below its 2^39-byte address-space floor (arm64); never a silent clamp | the conformance suite's macOS `memory-refusal` arm; `resources::tests`' rlimit mapping |
| 31 | a memory hog under a declared `memory` bound (Linux) | address-space growth fails at the `RLIMIT_AS` ceiling — the interpreter's own allocator answer (ruby: `NoMemoryError`, or its fatal-allocation abort), never a silent overshoot | the conformance suite's Linux `memory` arm |
| 32 | a fixed-set device node under a deny stance (`/dev/null`, `/dev/zero`, `/dev/random`, `/dev/urandom`; `NUL` on windows) — the `system(…, out: File::NULL)` idiom (tebako#1128) | exempt from the 2026-11-25 §1 amendment — always read+write under every policy, no grant narrows it; a lookalike (`/dev/nullify`) or any other node (`/dev/sda`) stays the policy's verdict | `policy::tests::device_nodes_are_exempt_under_deny_all` + `device_exemption_is_not_narrowed_by_a_grant` (the windows arm `nul_is_exempt_under_deny_all`), `jails.rs`'s `device_nodes_pass_through_under_deny_all_but_lookalikes_are_refused`, the driver boot leg `jail_deny_exempts_the_device_nodes`, the conformance suite's `devnull`/`devnullspawn` vectors |
| 33 | an env/argv/preload spoof — a payload mutates its `TEBAKO_*` / `TEBAKO_JAIL` / preload environment and spawns a child with a poisoned envp and policy-looking argv tokens | blocked — the bound policy is process state (never re-read from env), and the interposed exec family re-asserts the captured child-namespace contract (`TEBAKO_TFS_MOUNTS`, `TEBAKO_JAIL`, `TEBAKO_JAIL_SOURCE`, `TEBAKO_JAIL_JOURNAL`, `TEBAKO_HARDENED` and the preload variable) into every child envp; the child stays jailed and its denial journals | the agent acceptance matrix: `tests/agent-matrix/attack.c` through `crates/libtfs-preload/tests/agent_matrix.rs` + `crates/tebako-driver/tests/agent_matrix.rs`, and `tests/agent-matrix/smoke.sh` |
| 34 | direct raw `openat`/read of a denied host path under `hardened` (static-binary / no preload) | blocked (EACCES) — Landlock `PATH_BENEATH` allow-list; grant-covered read/write-create succeeds | `hardened::tests::linux_probe::linux_kernel_arm_denies_direct_syscall_probes_and_honors_grants`, `agent_matrix::linux_hardened_driver_boot_denies_direct_syscall_host_escapes` (Linux) |
| 35 | direct raw write/create outside every grant under `hardened` | blocked (EACCES) — no rule covers the parent; device-node creation additionally denied via the handled `MAKE_CHAR`/`MAKE_BLOCK` bits | `hardened::tests::linux_probe::linux_kernel_arm_denies_direct_syscall_probes_and_honors_grants` (Linux) |
| 36 | direct raw `execve` of a denied binary vs a granted binary under `hardened` | denied path EACCES; grant-covered executable runs | `hardened::tests::linux_probe::linux_kernel_arm_denies_direct_syscall_probes_and_honors_grants` (Linux) |
| 37 | direct network under `hardened`: `socket` under no-`net:` policy; port-pinned grant vs ungranted port | no-`net:` `socket(AF_INET)` EPERM (seccomp); pinned port connects (Landlock `NET_PORT` rule); ungranted port EACCES; a port-open `net:host` grant is a named plan refusal | `hardened::tests::linux_probe::linux_kernel_arm_denies_direct_syscall_probes_and_honors_grants`, `hardened::tests::plan_orders_and_dedupes_pinned_ports_and_refuses_port_open_grants` |
| 38 | namespace/privileged syscall under `hardened` (`unshare(CLONE_NEWUSER)`, `clone` namespace flags, `clone3`) | EPERM by the seccomp-bpf filter; `clone3` forced to ENOSYS; `resources:processes=1` denies non-thread `fork`/`clone` | `hardened::tests::linux_probe::linux_kernel_arm_denies_direct_syscall_probes_and_honors_grants` (Linux), `hardened::tests::plan_marks_single_process_and_refuses_a_non_deny_default` |
| 39 | `hardened` requested on macOS / Windows (no kernel arm shipped) | named fail-closed refusal, exit 73 — names Seatbelt / AppContainer and refuses to silently downgrade; no partial mount remains | `agent_matrix::hardened_profile_is_a_named_73_refusal_on_this_platform`, `hardened::tests::apply_refuses_the_hardened_profile_by_name_on_this_platform` |
| 40 | preload-only delivery (`tfs exec`, bare shim) carrying a hardened spec | named refusal — the preload constructor cannot arm the kernel tier; only an inherited `TEBAKO_HARDENED=kernel` child of a driver-hardened tree is admitted | `route::tests::hardened_spec_is_refused_without_the_inherited_kernel_marker` |
| 41 | direct `stat`/`getattr` metadata of a denied path under `hardened` | NAMED BOUNDARY — Landlock does not hook getattr, so direct raw `stat` succeeds (metadata only; content/exec remain denied); the cooperative preload still denies interposed `stat` | `hardened::tests::linux_probe::linux_kernel_arm_denies_direct_syscall_probes_and_honors_grants` pins the boundary |
| 42 | a payload opening a network socket under `airgap` (`--airgap` / `TEBAKO_AIRGAP=1`) | blocked (`EPERM`) before the socket exists — the preload's `socket` gate journals `event=jail-deny family=inet op=socket`; the connect/send family denies every peer regardless of default; a clean non-network run under airgap succeeds; an airgap + `net:` conflict or malformed `TEBAKO_AIRGAP` is a named 73 refusal | `libtfs-preload` `agent_matrix::airgap_mode_denies_socket_creation_and_allows_a_clean_run` (`tests/agent-matrix/attack.c` netsock mode), `tebako-driver` `agent_matrix::airgap_mode_binds_the_network_deny_policy_and_names_bad_inputs_73`, `tfs::policy::airgap_policy_tests`, `tpkg::jail::airgap_tests` |

Row 16 is the one open vector that is IN scope and not yet proven: it is
named here so nobody reads the matrix as "done", and it does not close
until a windows test stands behind it. Row 28 names the resource axis's
remaining open arm the same way — the axis ships driver-first (POSIX and
windows) and says so.
