# Spec 43 — Windows native file interposition (the parity arc)

**Status: PLANNED (the design is locked here; nothing is implemented
yet).** Tracked as tebako#1192's Tier 3. Prerequisite reading: spec 22
(§4a's seam is the interim answer), spec 17 (the driver contract), spec
08 (the jail).

## 0. The gap this closes

POSIX serves **the whole process** through the VFS and the jail:
`libtfs_preload` rides `LD_PRELOAD` / `DYLD_INSERT_LIBRARIES` and
interposes the libc file-IO family below the interpreter, so Ruby and
native extensions (C `fopen`, Rust `std::fs`, anything else in the
address space) all funnel through the same mount table and the same
`HostPolicy`. Windows has no preload tier. The interpreter reads the
image because the ruby C source is patched to route its own IO through
the VFS at the synthesized drive root (`A:/t`); a native extension
calling `CreateFileW` (or any CRT/std wrapper of it) never walks that
patch. Two consequences (tebako#1192):

1. **Functional.** A native extension reading data shipped inside the
   image (locale data, models, databases, templates) fails on windows
   only, at a layer the host cannot distinguish from a missing file.
   Spec 22 §4a's `materialize_dirs` + union mirror + drive mapping
   answers the **declared-subtree** case; undeclared in-image reads
   still fail.
2. **Confinement.** Native code is outside the VFS jail: whatever the
   host token allows, a native extension can open, read, and write
   outside the payload. The jail that POSIX enforces for the whole
   process is interpreter-only on windows.

This spec is the full fix: in-process interposition of the native file
APIs, so every file call in the runtime process — interpreter or
extension — sees the same VFS and the same jail as on POSIX.

## 1. The shape: boot-time self-hooking, never injection

The windows driver runs **in-process**: the runtime executable is the
interpreter, and `boot()` (spec 17 §1) runs before any interpreter code.
The interposition engine is therefore installed by the driver itself,
in its own address space, at boot — after the mounts are established
and before the interpreter starts. There is no `CreateRemoteThread`, no
registry (`AppInit_DLLs` is rejected on sight — it is machine-global
and disabled under Secure Boot), no administrator requirement, and no
helper process. The hook engine is a MinHook-class inline-patch library
linked into the driver crate; the driver's own build is the only
delivery vehicle.

Because hooking happens before the interpreter starts, every module
loaded later (extension DLLs included) is covered by the same
ntdll-level patches — ntdll is loaded once per process, so patching its
exports covers every caller module uniformly. This is why the engine
hooks the **NT layer** and not the Win32 IATs: IAT patching must be
repeated per module and misses `GetProcAddress` users and CRT-internal
direct calls; NT-level inline patches cover all of them once.

## 2. The hook surface (locked)

Phase 1 (read parity — the 95% case: data packages are read-only, and
payload slices are 0444 by construction):

- `NtCreateFile`, `NtOpenFile` — the chokepoints. `CreateFileW`,
  `CreateFileA`, CRT `fopen`/`_wfopen`, Rust `std::fs`, and every
  higher-level open converges here.
- `NtQueryAttributesFile`, `NtQueryFullAttributesFile` — the
  `GetFileAttributes*`/`stat` family.
- `NtQueryDirectoryFile`, `NtQueryDirectoryFileEx` — directory
  enumeration (`FindFirstFile*`/`FindNextFile*`).
- `NtReadFile` — reads on virtualized handles (§3).
- `NtClose` — handle lifetime.

Phase 2 (write + mmap parity):

- `NtWriteFile`, `NtSetInformationFile` (rename/delete semantics),
  `NtDeleteFile` — writes. In-image writes stay a named error (slices
  are read-only); jail-relevant host writes are the point.
- `NtCreateSection`, `NtMapViewOfSection`, `NtUnmapViewOfSection` —
  memory-mapped files. An mmap of a VFS-backed handle must serve image
  bytes; the first implementation MAY instead answer a named error
  (`memmap on a VFS file is unsupported on windows`) when — and only
  when — a named error is more honest than a silent wrong answer, with
  the gem-visible surface documented (ruby's own `mmap` use, if any, is
  enumerated before this is allowed to ship).

## 3. Handle virtualization (locked)

An open whose path resolves **under a mount point** is served from the
tfs; every other path passes through to the real `NtCreateFile`
untouched. The VFS is not a host filesystem, so a hooked open cannot
return an OS handle; the engine virtualizes:

- A hooked `NtCreateFile` for an in-image path returns a **sentinel
  handle** — a value from a reserved range (the engine owns a table of
  sentinel → open-VFS-stream mappings).
- `NtReadFile`, `NtQueryInformationFile`-class calls, and `NtClose` on
  a sentinel are served from the tfs stream (position, size, EOF
  semantics matching the host's own behavior for regular files).
- `NtQueryDirectoryFile` on a sentinel directory handle serves the
  mount's entries, merging child mount points exactly as the
  interpreter-facing `opendir` does today (spec 17 §1's merge rule —
  one rule, two surfaces).
- Any NT call the engine does not hook that arrives on a sentinel is a
  named diagnostic, never a silent pass-through of a meaningless
  handle. The diagnostic names the API, the path, and the fact that the
  caller is a native read/write outside the covered surface.
- Sentinel values are chosen outside every host-allocated handle value
  the process can legitimately hold; the engine never confuses a real
  handle with a sentinel, and never closes a real handle by mistake.

Reads are exact: the bytes the host would see are the bytes the image
serves (the mount table is the single source — no second copy, no
materialization, no cache).

## 4. The jail at the hook (locked)

`HostPolicy::bind` (spec 08 §3) installs the jail after the mounts;
on windows the policy's path checks today apply inside the patched
interpreter IO only. Under this spec the same policy object is
consulted by the hooked `NtCreateFile`/`NtOpenFile` **before** the
path-resolution branch: an open the policy denies is denied with the
host's own access-denied status, whether the caller is the interpreter
or a native extension. One policy, one enforcement point per platform —
the preload's libc layer on POSIX, the NT layer on windows. Native
confinement parity is the acceptance, not a side effect.

## 5. Failure model

- Hook installation failure (an unexpected ntdll layout, a patch the
  engine refuses) is a **named boot error naming the API** — the
  runtime never boots half-interposed: the interpreter-only jail a
  silent fallback would leave is exactly the confinement lie this spec
  exists to kill. (Boot-time opt-out for emergencies:
  `TEBAKO_NO_NATIVE_HOOKS=1`, loud-journaled, restores the pre-spec-43
  behavior — interpreter-only coverage — and is documented as a
  confinement downgrade.)
- A native open of an undeclared in-image path under phase 1 behaves
  per §3 (it resolves under a mount and is served); nothing in-image is
  ever "missing" to natives under this spec — the spec 22 §4a seam's
  declared-subtree limitation does not carry over.
- Every sentinel-surface gap (§3) is a named diagnostic with the API
  and path, never a silent wrong answer.

## 6. Security review (required before merge)

Self-process inline hooks are standard sandbox technology (the same
shape as Detours-based file sandboxes), but the review is owed
explicitly:

- **AV heuristics.** The engine patches executable code pages in its
  own process at boot. Windows Defender and the common enterprise EDRs
  must be exercised on stock Windows (the release gate's windows legs)
  with the hook active: no detection, no behavioral block. A detection
  is a release blocker, never a waived finding.
- **Scope.** The engine patches only its own address space, at boot,
  before the interpreter; it never writes another process's memory,
  never touches the registry, never persists anything outside the exec
  cache.
- **Sentinel integrity.** The sentinel table is process-local; no
  sentinel value ever escapes into a child process (spawned children
  get their own boot and their own table — spec 17 §7's respawn rules
  carry over unchanged).

## 7. Test matrix (the acceptance gates)

- **Caller coverage.** On windows legs: CRT `fopen`+`fread`, Win32
  `CreateFileW`+`ReadFile`, and Rust `std::fs` each read an in-image
  file byte-for-byte; `GetFileAttributesW`, `FindFirstFileW`-family
  enumeration of an in-image directory matches the mount's entries
  (child mounts merged per spec 17 §1).
- **The metanorma class.** The #1192 reproduction becomes a permanent
  acceptance fixture: a native extension reading a data package from
  the image succeeds with the hook active (today it is the spec 22 §4a
  seam's case; under this spec it is the general case).
- **The jail.** A native extension attempting an open outside the jail
  policy is denied identically to the interpreter's own attempt
  (spec 08's conformance suite gains a native caller).
- **No regressions.** The interpreter's own patched IO, the spec 22
  classes, and the spawn/respawn rules pass unchanged — the hook is
  invisible to everything except native file calls.
- **Boot failure honesty.** Forced hook-install failure (test hook)
  yields the named boot error of §5; `TEBAKO_NO_NATIVE_HOOKS=1` boots
  with the documented downgrade journal.

## 8. Rollout

1. This spec (43) — design lock.
2. Phase 1 implementation (read parity) behind the §5 opt-out flag;
   the metanorma-class fixture green on windows legs.
3. The jail at the hook (§4) + the conformance-suite native caller.
4. Phase 2 (writes, mmap per §2's honesty rule).
5. Default-on in a release once 2–4 are green; the flag remains as the
   documented emergency downgrade.

Spec 22 §4a (`materialize_dirs:`) stays supported indefinitely — it is
the explicit, declarative answer for data packages and costs nothing
when the hook covers everything; the mirror and the hook compose (the
mirror serves declared subtrees even under `TEBAKO_NO_NATIVE_HOOKS=1`).
