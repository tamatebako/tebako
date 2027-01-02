//! The routing layer: memfs or host-or-denied, decided against the tfs
//! engine's own answers so the shim's behavior is byte-for-byte the
//! engine's (longest-prefix dispatch, spec 08 host-policy gating).
//!
//! For every intercepted path call the rule is:
//!
//! 1. The engine answers (`Ok`) → the path is memfs; the caller is served
//!    from the VFS and never touches the host.
//! 2. `Err(ENOENT)` → "not ours, pass through" — the host-passthrough
//!    decision, already gated by the installed `host_policy` inside the
//!    engine (spec 08: allowed paths keep the historic ENOENT; denied
//!    paths answered EACCES/EROFS instead). The real libc call runs.
//! 3. `Err(ENODEV)` → nothing is mounted at all: the engine never
//!    consulted the policy, so the route layer runs `host_check`
//!    explicitly (jail-only mode: `TEBAKO_JAIL` without mounts).
//! 4. Any other `Err(e)` → the engine's answer for a memfs path
//!    (EROFS/EISDIR/ENOTDIR/…) or the jail's answer (EACCES/EROFS): the
//!    call fails with `e` and the host is never touched.
//!
//! Pure safe Rust over `tfs::context`; all `unsafe` lives in `crate::sys`.

#![forbid(unsafe_code)]

use std::path::PathBuf;

use tfs::backend::RawStat;
use tfs::context::{context, TebakoCDirent, TEBAKO_FD_FLAG};
use tfs::policy::{HardenedProfile, HostAccess, HostPolicy, JailSpec};

use crate::spec;

/// In-transport guard (tebako#851): while the shim's lazy transport
/// performs a fetch, the process's OWN machinery may call back into the
/// interposed libc surface — getaddrinfo reads the resolver's settings
/// files, and that `open` would re-enter the engine while the fetch's
/// read lock is held: a deadlock (the sampled stacks show
/// `getaddrinfo → networkd_settings_read_from_file → open_impl` on one
/// thread and the in-flight VFS read on the other). The guard is
/// PROCESS-WIDE (`AtomicUsize`, not thread-local) because the resolver
/// runs on its own thread; while it is set, every interposed call passes
/// through to the host (`engine_call` answers None), which is exactly the
/// transport's own machinery and never a payload's read.
///
/// The narrow exposure this admits — a concurrent payload read on another
/// thread during a fetch falling through to the host — is recorded in the
/// §9 test plan. The lock-free mount-prefix fast path
/// (`tfs::fastpath`, spec 22 §2.2, tebako#1447) now answers the
/// outside-every-mount class without the engine lock at all, so a path no
/// mount touches no longer depends on this guard; the guard stays for the
/// engine entries the fast path cannot prove (the fetch's own machinery).
static IN_TRANSPORT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// RAII entry into the transport window.
pub struct TransportGuard;

impl TransportGuard {
    pub fn enter() -> TransportGuard {
        IN_TRANSPORT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        TransportGuard
    }
}

impl Drop for TransportGuard {
    fn drop(&mut self) {
        IN_TRANSPORT.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Is a transport fetch in flight (any thread)?
pub fn in_transport() -> bool {
    IN_TRANSPORT.load(std::sync::atomic::Ordering::SeqCst) > 0
}

/// The route decision for a read-class path call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathRoute<T> {
    /// Answered by the VFS (the engine's value).
    Vfs(T),
    /// "Not ours, pass through" — the policy allows the host fall-through.
    Host,
    /// Fail with this errno (the jail's answer, or the engine's answer for
    /// a memfs path); the real libc call must NOT run.
    Denied(i32),
}

/// Map an engine path answer to a route decision (rules 1–4 above).
/// `need` is consulted only in the ENODEV (no-mounts) case, where the
/// engine never ran the policy check itself.
fn route_answer<T>(answer: Result<T, i32>, path: &str, need: HostAccess) -> PathRoute<T> {
    match answer {
        Ok(v) => PathRoute::Vfs(v),
        // The engine answered the host passthrough: remember the verdict
        // for this generation so the next probe of the same spelling
        // skips the engine (tfs::fastpath::note_host — the verdict memo,
        // never a descriptor).
        Err(e) if e == libc::ENOENT => {
            tfs::fastpath::note_host(path);
            PathRoute::Host
        }
        Err(e) if e == libc::ENODEV => match context().read().unwrap().host_check(path, need) {
            Ok(()) => {
                tfs::fastpath::note_host(path);
                PathRoute::Host
            }
            Err(e) => PathRoute::Denied(e),
        },
        Err(e) => PathRoute::Denied(e),
    }
}

/// open/openat routing: the engine dispatches, allocates the
/// `TEBAKO_FD_FLAG` fd, and gates the host fall-through (read vs write
/// need derived from the flags, exactly like the C ABI).
pub fn vfs_open(path: &str, flags: i32) -> PathRoute<i32> {
    let need = if (flags & libc::O_ACCMODE) == libc::O_RDONLY {
        HostAccess::Ro
    } else {
        HostAccess::Rw
    };
    // The lock-free host fast path (spec 22 §3.7, tebako#1447): a path
    // outside every mount, under a policy that never denies, is the host
    // passthrough the engine would answer — without its lock.
    if tfs::fastpath::host_open(
        path,
        tfs::open_flags::translate_caller(flags).is_read_only(),
    ) {
        return PathRoute::Host;
    }
    // The guard must drop BEFORE route_answer (its ENODEV branch
    // re-acquires the context): bind the answer in its own block.
    let answer = { context().write().unwrap().open(path, flags) };
    // tebako#831 (class 2): the mount ROOT claimed by an image is a
    // directory on both sides — a read-open of it is a host-ancestor
    // probe (V8's init walks the exe's ancestors from "/") that must
    // not die on the image's EISDIR: the host's answer is the honest
    // one (for the real root it is EISDIR too — the fall-through keeps
    // the semantics, only the ATTRIBUTION moves). Non-mount-point dirs
    // keep the image's answer (a payload reading its own dir gets the
    // image's EISDIR, POSIX-correct).
    match route_answer(answer, path, need) {
        PathRoute::Denied(e)
            if e == libc::EISDIR && context().read().unwrap().mount_point_taken(path) =>
        {
            PathRoute::Host
        }
        other => other,
    }
}

/// stat routing: the engine follows symlink hops (spec 11 §9), the way
/// POSIX stat(2) does.
pub fn vfs_stat(path: &str) -> PathRoute<RawStat> {
    if tfs::fastpath::host_stat(path) {
        return PathRoute::Host;
    }
    let answer = { context().read().unwrap().stat_following(path) };
    route_answer(answer, path, HostAccess::Ro)
}

/// lstat routing: the entry itself answers — a link reports `Symlink`
/// with its target's length as `size`, never the target's metadata.
pub fn vfs_lstat(path: &str) -> PathRoute<RawStat> {
    if tfs::fastpath::host_stat(path) {
        return PathRoute::Host;
    }
    let answer = { context().read().unwrap().stat(path) };
    route_answer(answer, path, HostAccess::Ro)
}

/// readlink routing: the stored target, never followed.
pub fn vfs_readlink(path: &str) -> PathRoute<String> {
    if tfs::fastpath::host_path_call(path) {
        return PathRoute::Host;
    }
    let answer = { context().read().unwrap().readlink(path) };
    route_answer(answer, path, HostAccess::Ro)
}

/// fstat on a memfs fd (re-dispatched by the fd's path, like the C ABI).
pub fn vfs_fstat(fd: i32) -> Result<RawStat, i32> {
    context().read().unwrap().fstat(fd)
}

/// opendir routing; the VFS answer is the raw dir-handle id the shim
/// returns as an opaque `DIR *`.
pub fn vfs_opendir(path: &str) -> PathRoute<usize> {
    if tfs::fastpath::host_path_call(path) {
        return PathRoute::Host;
    }
    let answer = { context().write().unwrap().opendir(path) };
    route_answer(answer, path, HostAccess::Ro)
}

/// access/faccessat routing. Read-class: existence/mode answered from the
/// memfs stat (a symlink is followed, as POSIX access(2) does). W_OK
/// against a memfs entry is EROFS (payload images are always ro, spec 11);
/// X_OK honors the entry's permission bits.
pub fn vfs_access(path: &str, mode: i32) -> PathRoute<()> {
    // access is a stat-class probe in the engine (stat_following): the
    // fast path answers it with the same event and counter.
    if tfs::fastpath::host_stat(path) {
        return PathRoute::Host;
    }
    let st = context().read().unwrap().stat_following(path);
    match st {
        Ok(raw) => {
            if mode == libc::F_OK {
                return PathRoute::Vfs(());
            }
            if mode & libc::W_OK != 0 {
                return PathRoute::Denied(libc::EROFS);
            }
            if mode & libc::X_OK != 0 && raw.perms & 0o111 == 0 {
                return PathRoute::Denied(libc::EACCES);
            }
            PathRoute::Vfs(())
        }
        Err(e) => match route_answer::<()>(Err(e), path, HostAccess::Ro) {
            PathRoute::Vfs(()) => unreachable!("an Err never routes to Vfs"),
            other => other,
        },
    }
}

/// dlopen routing: a memfs library is materialized via the engine's load
/// surface — the load tier (spec 22 §6): a memfd `/proc/self/fd/<N>` on
/// Linux where eligible, else the host-cache copy (`dlmap2file`, the
/// spec 07 §8 mechanism) — and the answer handed to the real dlopen; a
/// host library passes through, policy-gated like any read.
pub fn vfs_dlmap(path: &str) -> PathRoute<std::ffi::CString> {
    let answer = { context().write().unwrap().dlopen_load(path) };
    route_answer(answer, path, HostAccess::Ro)
}

/// fopen routing (read-only modes): like dlopen, the consumer needs a
/// real `FILE *` — the engine materializes the memfs original
/// (`dlmap2file`, dlmap-prefix redirect included) and the real fopen
/// opens that copy. Write-ish modes never route here: they gate through
/// [`vfs_write_path`] before the caller's real fopen answers for the
/// host path (tebako#444).
/// The trace surface is `open` (spec 25 §2: a stdio consumer is the
/// §4 materialize-candidate signal), never dlopen.
pub fn vfs_fopen(path: &str) -> PathRoute<std::ffi::CString> {
    let answer = { context().write().unwrap().dlmap2file_for_open(path) };
    route_answer(answer, path, HostAccess::Ro)
}

/// The fopen/freopen mode-string classification (tebako#444). A mode is
/// READ-ONLY exactly when it begins with `r` and carries no `+` anywhere
/// — the only class that can never write. Everything else is write-ish:
/// the `w`/`a` bases, every `+` update form (`r+`/`w+`/`a+`/`rb+`/…),
/// the `x`-forms (O_EXCL — always a `w` base or a `+` away), and any
/// string glibc would EINVAL (an empty mode, a non-rwa lead). The shim
/// gates the write-ish class through [`vfs_write_path`] — the SAME
/// spec 08 policy gate open(O_WRONLY/O_CREAT/O_RDWR) already rides —
/// before the real fopen touches the host; over-classifying a mode as
/// write-ish is fail-closed (more gating, never less), and under an open
/// policy the real fopen answers EINVAL for the garbage forms itself.
pub fn fopen_mode_is_readonly(mode: &str) -> bool {
    mode.starts_with('r') && !mode.contains('+')
}

// tebako#734 (spec 07 §8a): the VIRTUAL cwd. `None` = the host cwd
// (today's behavior — every relative path resolves against the host).
// `Some(vfs_path)` = chdir(2) landed on a VFS mount; relative paths
// resolve against the in-image point. Thread-local: the cwd is a
// per-thread property in POSIX (a forked child inherits a copy).
//
// tebako#1149: every access below is gated on the shim's pid gate
// (`crate::sys::in_foreign_process` — the vfork backstop, spec 22 §3.5).
// A vfork(2) child shares the parent's whole address space (CLONE_VM),
// so a write here lands in the PARENT thread's TLS cell and persists
// after the child execs: ruby's spawn applies a `chdir:` option
// child-side (`Open3.popen3(cmd, chdir: <in-image>)`), and an ungated
// write poisoned the calling thread's getcwd with a phantom VFS point.
// The gated no-op also removes the child's heap-allocating write into
// shared memory (POSIX bounds a vfork child to async-signal-safe work
// before exec). The gate covers reads too: a fork/vfork child sees NO
// virtual cwd, so fork-inheritance of the parent's point is lost — an
// accepted trade-off, consistent with the fork-child namespace policy
// (a pre-exec child sees the host only, `IN_FORK_CHILD`'s contract).
thread_local! {
    static VIRTUAL_CWD: std::cell::RefCell<Option<String>> = const {
        std::cell::RefCell::new(None)
    };
}

/// Record a successful chdir into a VFS point (spec 07 §8a). A no-op in
/// a fork/vfork child's pre-exec window (tebako#1149 — see the
/// `VIRTUAL_CWD` block above).
pub fn set_virtual_cwd(vfs_path: &str) {
    set_virtual_cwd_inner(crate::sys::in_foreign_process(), vfs_path);
}

/// The gate body with the foreign-process decision as an explicit input,
/// so the unit pin exercises both arms without mutating process-global
/// state (the `engine_call_inner` precedent).
fn set_virtual_cwd_inner(foreign: bool, vfs_path: &str) {
    if foreign {
        return;
    }
    // try_with: the interposed chdir can run from an exit handler after
    // the thread-local destructor ran — a dropped point, not a panic.
    let _ = VIRTUAL_CWD.try_with(|c| *c.borrow_mut() = Some(vfs_path.to_string()));
}

/// Clear the virtual cwd (chdir back to a host directory). A no-op in a
/// fork/vfork child's pre-exec window, exactly like the setter.
pub fn clear_virtual_cwd() {
    clear_virtual_cwd_inner(crate::sys::in_foreign_process());
}

/// The [`clear_virtual_cwd`] gate body (see [`set_virtual_cwd_inner`]).
fn clear_virtual_cwd_inner(foreign: bool) {
    if foreign {
        return;
    }
    let _ = VIRTUAL_CWD.try_with(|c| {
        c.borrow_mut().take();
    });
}

/// The current virtual cwd, if any (the interposed getcwd/realpath and
/// every relative-path resolution read this). Answers `None` in a
/// fork/vfork child's pre-exec window (tebako#1149): the child resolves
/// against the host cwd only, the same namespace the pid gate already
/// enforces for engine entries.
pub fn virtual_cwd() -> Option<String> {
    virtual_cwd_inner(crate::sys::in_foreign_process())
}

/// The [`virtual_cwd`] gate body (see [`set_virtual_cwd_inner`]).
fn virtual_cwd_inner(foreign: bool) -> Option<String> {
    if foreign {
        return None;
    }
    VIRTUAL_CWD.try_with(|c| c.borrow().clone()).unwrap_or(None)
}

/// Resolve a possibly-relative path against the EFFECTIVE cwd: the
/// virtual one when set (spec 07 §8a), the host's otherwise.
pub fn resolve_cwd_relative(path: &str) -> String {
    if path.starts_with('/') {
        return path.to_string();
    }
    match virtual_cwd() {
        Some(cwd) => normalize_lexical(&format!("{cwd}/{path}")),
        None => match std::env::current_dir() {
            Ok(host) => format!("{}/{}", host.to_string_lossy(), path),
            Err(_) => path.to_string(),
        },
    }
}

/// tebako#734 (spec 07 §8a): where a chdir lands. A VFS DIRECTORY
/// routes virtually; anything else (host path, or a VFS non-directory)
/// is the host's business — a non-directory VFS path fails the real
/// chdir's own ENOTDIR, honest as the kernel's.
pub enum ChdirTarget {
    Vfs(String),
    Host,
}

pub fn vfs_chdir_target(path: &str) -> ChdirTarget {
    let absolute = resolve_cwd_relative(path);
    match vfs_stat(&absolute) {
        PathRoute::Vfs(st) if st.entry_type == tfs::backend::EntryType::Directory => {
            ChdirTarget::Vfs(normalize_lexical(&absolute))
        }
        _ => ChdirTarget::Host,
    }
}

/// The VFS path a directory fd stands for, when it is a VFS handle
/// (the opendir interpose's handle table owns the mapping).
pub fn vfs_dirfd_path(_fd: libc::c_int) -> Option<String> {
    // The handle-table lookup rides the opendir interpose's registry;
    // wired there when that table gains the reverse index. Until then
    // fchdir on a VFS fd falls to the host (named per §8a's floor).
    None
}

/// realpath routing (spec 07 §8). glibc's realpath(3) walks the path
/// with libc-INTERNAL stat/readlink aliases that LD_PRELOAD cannot
/// interpose, so an un-interposed realpath canonicalizes a VFS path
/// against the HOST root: on usrmerge hosts (`/lib -> usr/lib`) a
/// root-mounted payload's `/lib/…` comes back as `/usr/lib/…`, a spelling
/// the VFS cannot serve — the JDK's `File.getCanonicalFile` canonicalizes
/// every `-jar`/`-cp` classpath entry exactly this way, which dropped the
/// payload's jing jar from the classpath (the dogfood linux-gnu
/// ClassNotFoundException, 2026-09-03;).
///
/// The discipline: a path that EXISTS in the VFS is answered with its
/// LINK-RESOLVED, lexically normalized VFS spelling — the host walk never
/// runs, so no host symlink prefix can leak into it, and an in-image link
/// answers its target's spelling, which is what `realpath(3)` owes its
/// callers (spec 11 §9: the same `follow_links` resolution `stat` uses,
/// bounded at 32 hops). A dangling link answers `ENOENT` and a cycle
/// `ELOOP`, as POSIX does. A path the VFS lacks (a legit host file
/// sitting under a `/` mount, `/etc/…` style) forwards to the real
/// realpath, exactly like the open/stat passthrough.
pub fn vfs_realpath(path: &str) -> PathRoute<std::ffi::CString> {
    // realpath(3) on an empty path answers ENOENT.
    if path.is_empty() {
        return PathRoute::Denied(libc::ENOENT);
    }
    // realpath is absolute-only: a relative input resolves against the
    // cwd first. The kernel never lets a process chdir into the VFS (the
    // VFS has no host directory entries), so the cwd is always host.
    let absolute = resolve_cwd_relative(path);
    let normalized = normalize_lexical(&absolute);
    let resolved = { context().read().unwrap().canonical(&normalized) };
    match route_answer(resolved, &normalized, HostAccess::Ro) {
        PathRoute::Vfs(resolved) => match std::ffi::CString::new(resolved) {
            Ok(c) => PathRoute::Vfs(c),
            // Unreachable: the resolved spelling derives from a NUL-free
            // C string and the transform never introduces one.
            Err(_) => PathRoute::Denied(libc::EINVAL),
        },
        PathRoute::Host => PathRoute::Host,
        PathRoute::Denied(e) => PathRoute::Denied(e),
    }
}

/// The lexical normalizer for the realpath answer — the same discipline
/// as `tfs::context`'s private `normalize` (`.` dropped, `a/..` resolved
/// lexically, `..` at the root clamped, duplicate slashes collapsed). The
/// input is absolute by construction (see the caller), so the result
/// always keeps its leading `/`.
fn normalize_lexical(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for component in path.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    format!("/{}", out.join("/"))
}

/// Write-class routing (mkdir/unlink/rename). A path a mount HOLDS is
/// EROFS (payload images are always ro; path-level writes would route
/// through a COW overlay, which the shim never mounts). A path merely
/// COVERED (the image holds nothing there) is a host path — the spec 08
/// passthrough, gated with a write need exactly like an uncovered one:
/// Ok(()) means "pass through to the real call". This is what keeps a
/// `/` mount from outlawing every host write.
pub fn vfs_write_path(path: &str) -> Result<(), i32> {
    if tfs::fastpath::host_path_call(path) {
        return Ok(());
    }
    let ctx = context().read().unwrap();
    if ctx.path_is_held(path) {
        return Err(libc::EROFS);
    }
    let verdict = ctx.host_check(path, HostAccess::Rw);
    drop(ctx);
    if verdict.is_ok() {
        tfs::fastpath::note_host(path);
    }
    verdict
}

/// rename routing: both paths gated, both write-class.
pub fn vfs_rename(old: &str, new: &str) -> Result<(), i32> {
    vfs_write_path(old)?;
    vfs_write_path(new)
}

/// True when `fd` is a memfs descriptor (the `TEBAKO_FD_FLAG` bit; a pure
/// bit test, no engine state — host fds never carry bit 30).
pub fn is_memfs_fd(fd: i32) -> bool {
    (fd & TEBAKO_FD_FLAG) != 0
}

/// True when `id` is a live memfs dir handle (the registry-membership
/// test, same as `tebako_fs_dir_is_embedded`).
pub fn dir_is_embedded(id: usize) -> bool {
    context().read().unwrap().dir_is_embedded(id)
}

pub fn vfs_read(fd: i32, buf: &mut [u8]) -> Result<usize, i32> {
    context().write().unwrap().read(fd, buf)
}

pub fn vfs_pread(fd: i32, buf: &mut [u8], offset: i64) -> Result<usize, i32> {
    context().read().unwrap().pread(fd, buf, offset)
}

/// The POSIX map tier's direct-map answer for an open memfs fd (spec
/// 20 §10.3): the archive path and the absolute host file offset of the
/// page-aligned image extent covering `[offset, offset + len)` of the
/// VFS file.
pub struct MapExtentRoute {
    pub archive: String,
    pub offset: u64,
    pub len: u64,
}

/// Ask the engine for a direct-map extent (the POSIX map tier). `Err(e)`
/// — `ENOTSUP` for every "no aligned extent here" case — is the NAMED
/// fallback: the shim keeps its read-and-fill mapping.
pub fn vfs_map_extent(fd: i32, offset: u64, len: u64) -> Result<MapExtentRoute, i32> {
    let ctx = context().read().unwrap();
    ctx.map_extent(fd, offset, len)
        .map(|(archive, extent)| MapExtentRoute {
            archive,
            offset: extent.offset,
            len: extent.len,
        })
}

/// `vfs_lseek`: the engine's file-position update (shared open-file
/// description semantics).
pub fn vfs_lseek(fd: i32, offset: i64, whence: i32) -> Result<i64, i32> {
    context().write().unwrap().lseek(fd, offset, whence)
}

pub fn vfs_close(fd: i32) -> Result<(), i32> {
    context().write().unwrap().close(fd)
}

/// The dup class (tebako#534): the engine clones the open-file
/// description (the offset is SHARED) onto a fresh flagged fd; `min` is
/// the fcntl(F_DUPFD) floor (0 for plain dup).
pub fn vfs_dup(fd: i32, min: i32) -> Result<i32, i32> {
    context().write().unwrap().dup(fd, min)
}

/// dup2 onto a memfs-flagged target number (the shim answers ENOTSUP
/// for a host-numbered target before routing here): the engine
/// atomically closes a live target and rebinds the number to the
/// source's description.
pub fn vfs_dup2(old: i32, new: i32) -> Result<i32, i32> {
    context().write().unwrap().dup2(old, new)
}

pub fn vfs_closedir(id: usize) -> Result<(), i32> {
    context().write().unwrap().closedir(id)
}

/// readdir on a memfs handle: Ok(Some(entry)) / Ok(None) at end / Err.
/// The entry is an owned copy (the engine's `current` buffer is reused by
/// the next readdir).
pub fn vfs_readdir(id: usize) -> Result<Option<TebakoCDirent>, i32> {
    let mut ctx = context().write().unwrap();
    match ctx.readdir_abi(id) {
        Ok(true) => Ok(ctx.dir_current(id)),
        Ok(false) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Resolve an openat/faccessat path for ROUTING: absolute paths and
/// AT_FDCWD-relative paths route as given (a relative path can never be
/// memfs — mount points are absolute — and the policy canonicalizes it
/// against the cwd); a dirfd-relative path joins the dirfd's own path
/// (`base`, resolved by the sys layer) so a mount point under it is found.
/// The real libc call always receives the ORIGINAL (dirfd, path) pair.
///
/// A memfs dirfd is ENOTDIR (memfs fds are regular files only — opening a
/// memfs directory fails EISDIR at open time). An unresolvable dirfd keeps
/// the relative path: under a deny policy the cwd-relative check then
/// fails closed (EACCES) for anything outside the grants.
pub fn resolve_at(dirfd: i32, path: &str, base: Option<PathBuf>) -> Result<String, i32> {
    match resolve_at_strict(dirfd, path, base)? {
        AtRoute::Routed(p) => Ok(p),
        // Unknown negative dirfd: keep the relative path (the real call
        // answers EBADF); the pre-strict behavior is preserved.
        AtRoute::Real => Ok(path.to_string()),
    }
}

/// The *at-family route resolution. CRITICAL discipline:
/// `AT_FDCWD` (-100) has the `TEBAKO_FD_FLAG` bit set, so the fd branch of
/// every *at shim MUST gate on `dirfd >= 0` — a bare
/// `tebako_fd_is_embedded`-style bit test misroutes AT_FDCWD-relative
/// paths into the memfs fd table (the exact bug class that broke runtime
/// builds; pinned by `at_fdcwd_is_not_a_memfs_fd` below).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AtRoute {
    /// Route this resolved path through the engine/policy.
    Routed(String),
    /// Pass the original (dirfd, path) pair to the real libc call
    /// verbatim (unknown negative dirfd — the kernel answers EBADF).
    Real,
}

/// Resolve an *at-family path. Absolute and AT_FDCWD-relative paths route
/// as given; a memfs dirfd is ENOTDIR; a valid host dirfd joins `base`
/// (its own path, resolved by the sys layer); any other negative dirfd
/// passes through untouched.
pub fn resolve_at_strict(dirfd: i32, path: &str, base: Option<PathBuf>) -> Result<AtRoute, i32> {
    if path.starts_with('/') {
        return Ok(AtRoute::Routed(path.to_string()));
    }
    if dirfd == libc::AT_FDCWD {
        // A relative `*at` spelling names a path beside the process's
        // working directory: the virtual one after a chdir into the image,
        // the host's otherwise. Either way the engine judges an ABSOLUTE
        // spelling, which is what the policy's grants are keyed by
        // (tebako#921). `resolve_cwd_relative` owns that decision, and it
        // can ask for the host cwd because `getcwd` no longer re-enters
        // the shim (tebako#920).
        return Ok(AtRoute::Routed(resolve_cwd_relative(path)));
    }
    if dirfd < 0 {
        return Ok(AtRoute::Real);
    }
    if is_memfs_fd(dirfd) {
        return Err(libc::ENOTDIR);
    }
    Ok(AtRoute::Routed(match base {
        Some(b) => b.join(path).to_string_lossy().into_owned(),
        None => path.to_string(),
    }))
}

/// telldir on a memfs handle: ordinal of the entry the next readdir
/// returns (index-based cookies, the engine's contract).
pub fn vfs_telldir(id: usize) -> Result<i64, i32> {
    context().read().unwrap().telldir(id)
}

/// seekdir on a memfs handle (cookies are telldir ordinals; past-the-end
/// clamps to end-of-directory).
pub fn vfs_seekdir(id: usize, pos: i64) -> Result<(), i32> {
    context().write().unwrap().seekdir(id, pos)
}

/// rewinddir on a memfs handle: back to the first entry.
pub fn vfs_rewinddir(id: usize) -> Result<(), i32> {
    context().write().unwrap().rewinddir(id)
}

/// execve/posix_spawn of a MEMFS path: materialize through
/// the engine's exec answer (`exec_materialize` — a home-layout mount
/// (the in-image manifest's `home` annotation, or the shipped
/// `java_home` alias) extracts WHOLE once
/// per process so the tool's self-relative data files (lib/modules,
/// lib/jvm.cfg) exist next to the binary; any other mount rides the
/// dlmap2file closure walk) and force the exec bit (zip-family backends
/// honestly report 0644). The routing is the dlopen rule: memfs → the
/// host copy; host-or-denied → the route's answer (an allowed host path
/// execs the original, a denied one fails EACCES/EROFS).
pub fn vfs_materialize_exec(path: &str) -> PathRoute<std::ffi::CString> {
    materialize_exec_route(path, false)
}

/// The posix_spawn/posix_spawnp surface (spec 25 §2, phase T2): the same
/// routing, emitted as a `spawn` trace event — the op token marks the
/// child-creating surface for the stream's process-tree regrouping.
pub fn vfs_materialize_spawn(path: &str) -> PathRoute<std::ffi::CString> {
    materialize_exec_route(path, true)
}

/// The shared exec/spawn route: the engine answers with the trace op the
/// syscall surface owns (`exec` for execve, `spawn` for posix_spawn).
fn materialize_exec_route(path: &str, spawn: bool) -> PathRoute<std::ffi::CString> {
    let answer = {
        let mut ctx = context().write().unwrap();
        if spawn {
            ctx.exec_materialize_for_spawn(path)
        } else {
            ctx.exec_materialize(path)
        }
    };
    match answer {
        Ok(host) => match ensure_exec_bit(&host) {
            Ok(()) => PathRoute::Vfs(host),
            Err(e) => PathRoute::Denied(e),
        },
        Err(e) => route_answer::<std::ffi::CString>(Err(e), path, HostAccess::Ro),
    }
}

/// OR 0111 into the materialized copy's mode (dlmap2file preserves the
/// image's perms, which may be 0644 — the kernel refuses those for exec).
fn ensure_exec_bit(host: &std::ffi::CString) -> Result<(), i32> {
    use std::os::unix::fs::PermissionsExt as _;
    let path = PathBuf::from(host.to_string_lossy().into_owned());
    let mode = std::fs::metadata(&path)
        .map_err(|e| e.raw_os_error().unwrap_or(libc::EIO))?
        .permissions()
        .mode();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode | 0o111))
        .map_err(|e| e.raw_os_error().unwrap_or(libc::EIO))
}

// ---------------------------------------------------------------------
// Shim initialization (the library constructor's payload)
// ---------------------------------------------------------------------

/// The kernel-hardened spec gate for the preload-only delivery (spec 08
/// §2.3): a hardened spec is legal here ONLY in a process that inherited
/// an armed kernel sandbox from a driver-hardened parent (the driver
/// exports `TEBAKO_HARDENED=kernel` after the arm succeeded and the exec
/// family re-asserts it). Anything else is a named refusal — the preload
/// constructor cannot arm Landlock/seccomp/Seatbelt/AppContainer and must
/// never silently downgrade to the cooperative layer.
fn check_hardened_preload(
    hardened: Option<HardenedProfile>,
    inherited_marker: Option<&str>,
) -> Result<(), String> {
    if let Some(profile) = hardened {
        // A driver-hardened parent exports its profile name
        // (`TEBAKO_HARDENED=kernel|strict`); anything else — an absent
        // marker, or a marker naming a profile looser than the one the
        // spec asks for — is a named refusal.
        let inherited = match inherited_marker {
            Some("kernel") => Some(HardenedProfile::Kernel),
            Some("strict") => Some(HardenedProfile::Strict),
            _ => None,
        };
        if inherited.is_none_or(|i| i.rank() < profile.rank()) {
            return Err(format!(
                "TEBAKO_JAIL: hardened profile '{}' requires the runtime driver's kernel arm (spec 08 §2.3); the preload-only delivery cannot arm it and refuses to silently downgrade",
                profile.as_str()
            ));
        }
    }
    Ok(())
}

/// Read `TEBAKO_TFS_MOUNTS` + `TEBAKO_JAIL` and establish the namespace:
/// mount each declared image through the engine (in-process), then install
/// the host policy. Mounts come FIRST — the mount family's image read is
/// itself policy-gated once a policy is active (spec 08 §3).
///
/// Both vars absent/empty → the shim is fully inert (every intercepted
/// call passes through). Idempotent: later calls return the first result.
pub fn initialize() -> Result<(), String> {
    static RESULT: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    RESULT.get_or_init(init_inner).clone()
}

/// Build the mount for one `TEBAKO_TFS_MOUNTS` declaration. A bare image
/// is state-detected exactly like the driver's env-image handoff
/// (spec 39 §9): the file present mounts whole; the file ABSENT with a
/// valid `<image>.lazy.json` descriptor beside it mounts the caching
/// remote byte source — the interpreter's engine must serve a
/// LAZY_SEEDING runtime root, or every stdlib read falls through to the
/// host and dies (tebako#848); neither file nor descriptor keeps the
/// ordinary named open error. The slot form
/// (`image:slot:mount`, spec 17 §2.1) resolves the slot's byte region
/// against the file's tpkg trailer first, so a packaged payload mounts its
/// region — never the whole package file (whose trailer the format sniff
/// would reject). The established mount carries the slot identity so a
/// re-export to a spawned child keeps the slot form.
fn build_decl(
    d: &spec::MountDecl,
    offline: bool,
    var: &str,
) -> Result<tfs::context::Mount, String> {
    let mount_error = |e: i32| {
        format!(
            "{var}: cannot mount {} at {}: {}",
            d.image,
            d.mount,
            errno_text(e)
        )
    };
    let Some(slot) = d.slot else {
        let state = tfs::lazy_entry::entry_state(&d.image)
            .map_err(|e| format!("{var}: {}: {e}", d.image))?;
        let tfs::lazy_entry::EntryState::Seeding {
            entry_dir,
            image_base,
            seed,
        } = state
        else {
            return tfs::mount::build_from_file(&d.image, &d.mount).map_err(mount_error);
        };
        let transport =
            std::sync::Arc::new(crate::transport::HttpTransport::new(seed.source.clone()));
        let source =
            tfs::lazy_entry::open_source(&entry_dir, &image_base, &seed, offline, transport)
                .map_err(|e| {
                    format!(
                        "{var}: cannot mount the lazy {} at {}: {e}",
                        d.image, d.mount
                    )
                })?;
        let byte_source: std::sync::Arc<dyn tfs::source::ByteSource> = source;
        let mut mount =
            tfs::mount::build_from_source(byte_source, &d.mount).map_err(mount_error)?;
        // The entry path is the identity a grandchild re-declares
        // (`tebako_fs_mounts` → the spawn hook's env): without it the
        // next process boots with no runtime root.
        tfs::mount::declare_archive(&mut mount, &d.image);
        return Ok(mount);
    };
    let mut file = std::fs::File::open(&d.image)
        .map_err(|e| mount_error(e.raw_os_error().unwrap_or(libc::EIO)))?;
    match tpkg::resolve_slot_region(&mut file, slot).map_err(|e| {
        format!(
            "{var}: cannot mount slot {slot} of {} at {}: {e}",
            d.image, d.mount
        )
    })? {
        // Slot 0 on a bare image IS the whole file; the mount stays
        // slot-less, so the re-exported form is the two-field spelling
        // (spec 17 §2.1's emit rule).
        tpkg::SlotRegion::Whole => {
            tfs::mount::build_from_file(&d.image, &d.mount).map_err(mount_error)
        }
        tpkg::SlotRegion::Region { offset, len } => {
            let mut mount = tfs::mount::build_from_file_at(&d.image, offset, len, &d.mount)
                .map_err(mount_error)?;
            mount.slot = Some(slot);
            Ok(mount)
        }
    }
}

/// Mount every declaration of one env variable (`TEBAKO_TFS_MOUNTS` or
/// its data-mount spelling `TEBAKO_MOUNT`, tebako#1454): same grammar,
/// same parser, same mount table. Errors name the variable that carried
/// the offending token.
///
/// A repeated mount point is a UNION member, not an error: the driver
/// serializes a union as the incumbent followed by its members at the
/// same point (spec 17 §2.1) — layer the later declaration over the
/// incumbent exactly as the parent's `mount_union` did. Decide
/// union-vs-exclusive BEFORE building: `build_decl` does host IO (the
/// slot form opens the package and the backend reader parses the region),
/// and on ELF targets the shim's own IO re-enters the interposed libc
/// symbols → the route layer → this same context lock, so a second
/// `build_decl` under the guard self-deadlocked the constructor (the
/// packed-mn linux-gnu hang, 2026-08-29). `mount_union`/`mount_checked`
/// are pure in-memory composition — no IO — safe under the guard.
fn mount_env(var: &str, spec_text: &str, offline: bool) -> Result<(), String> {
    if spec_text.trim().is_empty() {
        return Ok(());
    }
    let decls = spec::parse_mounts(spec_text).map_err(|e| format!("{var}: {e}"))?;
    for d in &decls {
        let mount = build_decl(d, offline, var)?;
        let mut guard = context().write().unwrap();
        let result = if guard.mount_point_taken(&mount.mount_point) {
            guard.mount_union(mount).map(|_| ())
        } else {
            guard.mount_checked(mount).map(|_| ())
        };
        result.map_err(|e| {
            format!(
                "{var}: cannot mount {} at {}: {}",
                d.image,
                d.mount,
                errno_text(e)
            )
        })?;
    }
    Ok(())
}

fn init_inner() -> Result<(), String> {
    // The trace bus (spec 25 §2): `TEBAKO_TRACE` arms the channel for ANY
    // tfs consumer — the preload delivery included; the driver is not the
    // only armer. Arm FIRST, before any mount, so the mount decisions land
    // on the stream. A failed arm is arm()'s loud-note disarm (law 1: the
    // run proceeds), never an init error. A spawned/exec'd child re-arms
    // from the inherited env at its own constructor (append-mode channel —
    // §2's re-derivation clause).
    if let Ok(path) = std::env::var(tfs::trace::TRACE_ENV) {
        if !path.trim().is_empty() {
            tfs::trace::arm(std::path::Path::new(&path));
        }
    }
    // The store convention's offline spelling (spec 39 §6): a lazy
    // declaration's cache-only arm — cached groups serve, a miss is EIO
    // on the touching read, never a fetch.
    let offline = tfs::lazy_entry::offline(std::env::var("TEBAKO_OFFLINE").ok().as_deref());
    let mounts_spec = std::env::var("TEBAKO_TFS_MOUNTS").unwrap_or_default();
    mount_env("TEBAKO_TFS_MOUNTS", &mounts_spec, offline)?;
    // The data-mount env (tebako#1454): `TEBAKO_MOUNT=<slice>:<guest>[:ro]`
    // — the launcher's read-only grant of a data slice at a guest path
    // for ANY process (no interpreter required). Composes with
    // `TEBAKO_TFS_MOUNTS`; both share the one mount-spec grammar and the
    // one mount table. The declaration IS the grant: an undeclared path
    // stays a host path (the jail's verdict decides its visibility).
    let data_mounts = std::env::var("TEBAKO_MOUNT").unwrap_or_default();
    mount_env("TEBAKO_MOUNT", &data_mounts, offline)?;
    let jail_spec = std::env::var("TEBAKO_JAIL").unwrap_or_default();
    // The enforced air-gap mode (tebako#1397): `TEBAKO_AIRGAP=1` forces
    // the network-deny policy even with no TEBAKO_JAIL at all; a malformed
    // value or a conflict with net: grants is a named error (never a
    // silent partial policy).
    let env_airgap = tpkg::jail::airgap_from_env(|k| std::env::var(k).ok())
        .map_err(|e| format!("TEBAKO_AIRGAP: {e}"))?;
    let jail_spec = if jail_spec.trim().is_empty() && env_airgap {
        "open;airgap".to_string()
    } else {
        jail_spec
    };
    if !jail_spec.trim().is_empty() {
        let mut spec = JailSpec::parse(&jail_spec).map_err(|e| format!("TEBAKO_JAIL: {e}"))?;
        if env_airgap {
            if !spec.net_grants.is_empty() {
                return Err(
                    "TEBAKO_AIRGAP: air-gap mode denies ALL network operations — TEBAKO_JAIL cannot carry net: grants under TEBAKO_AIRGAP=1".to_string(),
                );
            }
            spec.airgap = true;
        }
        // The kernel-hardened tier (spec 08 §2.3, tebako#1349): the
        // preload-only delivery cannot arm Landlock/seccomp/Seatbelt/
        // AppContainer. A spawned child of a driver-hardened tree inherits
        // the kernel sandbox (the driver exports `TEBAKO_HARDENED=kernel`
        // only AFTER the arm succeeded — re-asserted across the exec
        // family like the rest of the jail contract); an ordinary
        // preload-only run carrying the token is a NAMED refusal, never a
        // silent downgrade to the cooperative layer.
        let inherited_marker = std::env::var("TEBAKO_HARDENED").ok();
        check_hardened_preload(spec.hardened, inherited_marker.as_deref())?;
        // The mount-sidecar family (spec 08 §1a, tebako#1196): the ctx's
        // just-rebuilt mount table names the images whose entry dirs the
        // seal machinery writes (staged blocks, the `<img>.seal.part`
        // assembly, the descriptor commit) — granted rw with the trust
        // anchors read-only by longest prefix, or the boot dies at
        // `LazyStoreIo: read <img>.lazy.json: Operation not permitted`
        // (the darwin dogfood's shape on v0.17.20).
        let image_sources: Vec<std::path::PathBuf> = context()
            .read()
            .unwrap()
            .mount_decls()
            .iter()
            .map(|d| std::path::PathBuf::from(&d.image))
            .collect();
        let airgap = spec.airgap;
        let policy = HostPolicy::bind(spec.default, spec.mounts, spec.arg_files, spec.net_grants)
            .map_err(|e| format!("TEBAKO_JAIL: cannot bind policy: {}", errno_text(e)))?
            .with_airgap(airgap)
            .with_image_sources(&image_sources)
            .with_operator_store(|k| std::env::var(k).ok())
            .with_exec_cache(|k| std::env::var(k).ok());
        // The audit-journal source label: whoever exported TEBAKO_JAIL
        // names the composition (TEBAKO_JAIL_SOURCE); a direct env install
        // is attributed to the variable itself. The journal file opens
        // HERE, before the context guard (see `tfs::journal`).
        let source = std::env::var("TEBAKO_JAIL_SOURCE")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "TEBAKO_JAIL".to_string());
        let journal = if policy.never_denies() {
            None
        } else {
            // tebako#1055: a denying jail whose audit journal cannot be
            // opened would run UNRECORDED — indistinguishable from a jail
            // that never engaged. When the journal was explicitly
            // configured (TEBAKO_JAIL_JOURNAL), that failure refuses the
            // run by name; the implicit default-home journal keeps the
            // legacy best-effort shape.
            let explicit = std::env::var("TEBAKO_JAIL_JOURNAL")
                .ok()
                .filter(|s| !s.is_empty())
                .is_some();
            match tfs::journal::try_open_journal() {
                Ok(j) => j,
                Err((path, e)) if explicit => {
                    return Err(format!(
                        "TEBAKO_JAIL_JOURNAL: cannot open the audit journal {}: {} — refusing to run a denying jail unrecorded",
                        path.display(),
                        e
                    ))
                }
                Err(_) => None,
            }
        };
        context()
            .write()
            .unwrap()
            .set_host_policy(policy.with_source(source), journal);
    }
    Ok(())
}

/// Borrowed engine error text, lossy (for init messages).
pub fn errno_text(e: i32) -> String {
    tfs::errno::strerror_text(e).to_string()
}

#[cfg(test)]
mod tests {

    use super::*;
    use std::path::Path;

    #[test]
    fn hardened_spec_is_refused_without_the_inherited_kernel_marker() {
        let err = check_hardened_preload(Some(HardenedProfile::Kernel), None).unwrap_err();
        assert!(
            err.contains("hardened profile 'kernel'")
                && err.contains("refuses to silently downgrade"),
            "{err}"
        );
        assert!(
            check_hardened_preload(Some(HardenedProfile::Kernel), Some("kernel")).is_ok(),
            "a spawned child of a driver-hardened tree inherits the armed sandbox"
        );
        assert!(check_hardened_preload(None, None).is_ok());
        // Spec 08 §2.5: the `strict` profile needs an inherited `strict`
        // marker — a `kernel` parent never satisfies it, and a `strict`
        // parent admits a `kernel` spec.
        let err =
            check_hardened_preload(Some(HardenedProfile::Strict), Some("kernel")).unwrap_err();
        assert!(err.contains("hardened profile 'strict'"), "{err}");
        assert!(check_hardened_preload(Some(HardenedProfile::Strict), Some("strict")).is_ok());
        assert!(check_hardened_preload(Some(HardenedProfile::Kernel), Some("strict")).is_ok());
    }

    /// The LAZY_SEEDING fixture (spec 39 §4): a self-contained limnifs
    /// image over the origin (its blksum sidecar beside it), the seed
    /// descriptor in an entry whose IMAGE IS ABSENT. The payload is
    /// ~9 MiB of incompressible bytes so the image spans several block
    /// groups — a fully-seeded read would prove nothing about laziness.
    fn write_lazy_fixture(dir: &Path) -> (PathBuf, Vec<u8>, u64, u64) {
        let root = dir.join("lazy-tree");
        std::fs::create_dir_all(root.join("data")).unwrap();
        let golden = b"lazy-vfs-secret\n".to_vec();
        std::fs::write(root.join("data/secret.txt"), &golden).unwrap();
        let mut big = vec![0u8; 9 * 1024 * 1024];
        let mut state = 0x9E3779B97F4A7C15u64;
        for chunk in big.chunks_mut(8) {
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            let bytes = state.wrapping_mul(0x2545F4914F6CDD1D).to_le_bytes();
            chunk.copy_from_slice(&bytes[..chunk.len()]);
        }
        std::fs::write(root.join("data/big.bin"), &big).unwrap();
        let mut config = limnifs_write::WriteConfig::default_v0_1();
        config.dictionaries.enabled = false;
        let artifact = limnifs_write::write_directory_with_config(&root, &config).unwrap();
        assert!(
            artifact.metadata_sidecar.is_none(),
            "the fixture keeps its metadata inline"
        );
        let mut image = artifact.bytes;
        for slab in &artifact.slabs {
            image.extend_from_slice(&slab.bytes);
        }
        let origin = dir.join("origin");
        std::fs::create_dir_all(&origin).unwrap();
        let origin_image = origin.join("image.tfs");
        std::fs::write(&origin_image, &image).unwrap();
        let blksum = tpkg::lazy::Blksum::from_image_bytes(&image);
        std::fs::write(origin.join("image.tfs.blksum.json"), blksum.render()).unwrap();
        let entry = dir.join("entry");
        std::fs::create_dir_all(&entry).unwrap();
        let seed = tpkg::lazy::LazySeed {
            source: format!("file://{}", origin_image.display()),
            sha256: blksum.sha256.clone(),
            blksum_sha256: tpkg::lazy::sha256_hex(blksum.render().as_bytes()),
            size_bytes: blksum.size_bytes,
            group_count: blksum.group_count(),
            startup: Vec::new(),
        };
        tpkg::lazy::write_descriptor(&entry, "image.tfs", &seed).unwrap();
        (
            entry.join("image.tfs"),
            golden,
            blksum.group_count(),
            blksum.size_bytes,
        )
    }

    /// tebako#848: the child shim's re-mount knew only whole files — a
    /// LAZY_SEEDING declaration answered the host ENOENT (and, exported
    /// through TEBAKO_TFS_MOUNTS, exited the child 78 or left it with no
    /// runtime root). The declaration must state-detect the descriptor
    /// beside the absent image and mount the caching range source.
    #[test]
    fn a_lazy_seeding_declaration_mounts_and_reads_through_the_source() {
        let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let (image, golden, groups, size) = write_lazy_fixture(dir.path());
        assert!(!image.exists(), "the fixture is LAZY_SEEDING");
        let decl = spec::MountDecl {
            image: image.display().to_string(),
            slot: None,
            mount: "/lazy".to_string(),
        };
        let mount =
            build_decl(&decl, false, "TEBAKO_TFS_MOUNTS").expect("the lazy declaration mounts");
        // stat + pread — the interpreter's exact read surface.
        let st = mount.backend.stat("data/secret.txt").expect("stat");
        assert_eq!(st.size as usize, golden.len());
        let mut buf = vec![0u8; golden.len()];
        let n = mount
            .backend
            .pread("data/secret.txt", &mut buf, 0)
            .expect("pread");
        assert_eq!(&buf[..n], &golden[..]);
        // The declaration rides the mount for the next re-export (a
        // grandchild's `tebako_fs_mounts` must name this entry).
        assert_eq!(
            mount.archive_path.as_ref().unwrap().to_str().unwrap(),
            image.to_str().unwrap()
        );
        // The read stayed lazy: only the demanded groups were fetched.
        let blocks = tpkg::lazy::blocks_dir(image.parent().unwrap(), "image.tfs");
        let seeded = tpkg::lazy::scan_blocks(&blocks, size).unwrap();
        assert!(groups > 1, "the fixture spans several groups ({groups})");
        assert!(
            (seeded.len() as u64) < groups,
            "lazy: the read must not fetch the whole image ({seeded:?} of {groups})"
        );
    }

    /// A relative cwd spelling (".", "..", the empty literal) names the
    /// HOST's working directory: the route layer hands it to the engine
    /// verbatim, and the engine must answer "not ours" — never the
    /// synthesized namespace-root listing the spelling normalizes onto
    /// (tebako-runtime-ruby#326: Dir.children(".") on a host cwd came
    /// back as the VFS root, emptying mkmf's source glob).
    #[test]
    fn relative_cwd_spellings_route_to_the_host() {
        let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::sys::engine_call(|| {
            let dir =
                std::env::temp_dir().join(format!("libtfs-preload-relcwd-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let zip_path = dir.join("img.zip");
            {
                let file = std::fs::File::create(&zip_path).unwrap();
                let mut zw = zip::ZipWriter::new(file);
                let opts = zip::write::SimpleFileOptions::default();
                zw.add_directory("data/", opts).unwrap();
                zw.finish().unwrap();
            }
            let mp = format!("/tfsrelcwd{}", std::process::id());
            let m = tfs::mount::build_from_file(zip_path.to_str().unwrap(), &mp).unwrap();
            context().write().unwrap().mount_checked(m).unwrap();

            for spelling in [".", "..", ""] {
                assert_eq!(
                    vfs_opendir(spelling),
                    PathRoute::Host,
                    "opendir {spelling:?}"
                );
                assert_eq!(vfs_stat(spelling), PathRoute::Host, "stat {spelling:?}");
            }
            std::fs::remove_dir_all(&dir).unwrap();
        });
    }

    /// The whole route matrix in ONE test function: the engine context
    /// (mounts, policy) is process-global, so context-touching assertions
    /// must not race parallel tests.
    #[test]
    fn route_matrix() {
        let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // The 2026-09-02 discipline (supersedes the 08-21 per-call wraps):
        // the WHOLE matrix runs inside ONE engine_call — the production
        // re-entrancy guard. Route calls inside then behave exactly like a
        // production shim entry: the engine's own host IO (mount reads,
        // extraction writes, the policy layer's realpath re-validation —
        // canonicalize_lenient, policy.rs) re-enters the interposed symbols
        // in-process on linux, sees IN_ENGINE armed, and forwards to the
        // host. Unguarded direct entries self-deadlock the context RwLock
        // (write held → canonicalize → interposed realpath → vfs_realpath →
        // read request) — the 08-21 and 09-02 ubuntu CI hangs; macOS test
        // binaries do not interpose in-process, so only ubuntu CI saw them.
        crate::sys::engine_call(route_matrix_body);
    }

    fn route_matrix_body() {
        // ---- fixture: a zip image in a private temp dir ----
        let dir = std::env::temp_dir().join(format!("libtfs-preload-route-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let zip_path = dir.join("img.zip");
        {
            let file = std::fs::File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated)
                .unix_permissions(0o755);
            // Explicit directory entries: the zip backend addresses only
            // explicit "path/" dirs (C++ semantics).
            zw.add_directory("bin/", opts).unwrap();
            zw.add_directory("data/", opts).unwrap();
            zw.add_directory("dir/", opts).unwrap();
            zw.start_file("bin/tool", opts).unwrap();
            use std::io::Write as _;
            zw.write_all(b"#!/bin/false\n").unwrap();
            zw.start_file("data/secret.txt", opts.unix_permissions(0o644))
                .unwrap();
            zw.write_all(b"hello-vfs").unwrap();
            zw.start_file("dir/a.txt", opts.unix_permissions(0o644))
                .unwrap();
            zw.write_all(b"a").unwrap();
            zw.start_file("dir/b.txt", opts.unix_permissions(0o644))
                .unwrap();
            zw.write_all(b"b").unwrap();
            zw.finish().unwrap();
        }
        let mp = format!("/tfsroute{}", std::process::id());
        let m = tfs::mount::build_from_file(zip_path.to_str().unwrap(), &mp).unwrap();
        let handle = context().write().unwrap().mount_checked(m).unwrap();

        let secret = format!("{mp}/data/secret.txt");

        // ---- memfs read family ----
        let PathRoute::Vfs(fd) = vfs_open(&secret, libc::O_RDONLY) else {
            panic!("memfs open should route Vfs");
        };
        assert!(is_memfs_fd(fd));
        let mut buf = [0u8; 64];
        let n = vfs_read(fd, &mut buf).unwrap();
        assert_eq!(&buf[..n], b"hello-vfs");
        assert_eq!(vfs_read(fd, &mut buf).unwrap(), 0);
        assert_eq!(vfs_lseek(fd, 0, libc::SEEK_SET).unwrap(), 0);
        let n = vfs_pread(fd, &mut buf[..4], 1).unwrap();
        assert_eq!(&buf[..n], b"ello");
        let st = vfs_fstat(fd).unwrap();
        assert_eq!(st.size, 9);
        vfs_close(fd).unwrap();
        assert_eq!(vfs_close(fd), Err(libc::EBADF));

        // ---- stat / access / opendir ----
        let PathRoute::Vfs(st) = vfs_stat(&secret) else {
            panic!("memfs stat should route Vfs");
        };
        assert_eq!(st.size, 9);
        assert_eq!(vfs_access(&secret, libc::F_OK), PathRoute::Vfs(()));
        assert_eq!(vfs_access(&secret, libc::R_OK), PathRoute::Vfs(()));
        assert_eq!(
            vfs_access(&secret, libc::W_OK),
            PathRoute::Denied(libc::EROFS)
        );
        let tool = format!("{mp}/bin/tool");
        // The zip backend honestly hardcodes perms (0o644 files / 0o755
        // dirs — ZIP does not reliably store POSIX permissions), so a
        // FILE is never X_OK but a directory (the mount root) is. (Only
        // explicit dir entries are addressable in a zip — C++ semantics —
        // so this checks the root rather than "bin".)
        assert_eq!(
            vfs_access(&tool, libc::X_OK),
            PathRoute::Denied(libc::EACCES)
        );
        assert_eq!(vfs_access(&mp, libc::X_OK), PathRoute::Vfs(()));
        assert_eq!(
            vfs_access(&secret, libc::X_OK),
            PathRoute::Denied(libc::EACCES)
        );

        // ---- realpath routing (spec 07 §8 — the JDK
        // canonicalization gate; the dogfood linux-gnu jing
        // ClassNotFound). A path the VFS HAS answers with its normalized
        // VFS spelling — never the host walk, whose symlink prefixes
        // (usrmerge /lib→usr/lib) are the leak. The re-entrancy guard
        // discipline lives at the top of route_matrix now (one
        // engine_call for the whole body); these calls are plain route
        // entries, exactly what a production shim does inside its guard.
        let PathRoute::Vfs(rp) = vfs_realpath(&secret) else {
            panic!("memfs realpath should route Vfs");
        };
        assert_eq!(rp.to_str().unwrap(), secret);
        // Lexical normalization rides (`.`/`..`/duplicate slashes).
        let PathRoute::Vfs(rp) = vfs_realpath(&format!("{mp}//data/./sub/../secret.txt")) else {
            panic!("memfs realpath with dot components should route Vfs");
        };
        assert_eq!(rp.to_str().unwrap(), secret);
        // A mount root itself canonicalizes to its own spelling.
        let PathRoute::Vfs(rp) = vfs_realpath(&format!("{mp}/")) else {
            panic!("the mount root's realpath should route Vfs");
        };
        assert_eq!(rp.to_str().unwrap(), mp);
        // Covered-but-missing stays Host (a legit host file under a `/`
        // mount must still reach the host realpath — /etc/localtime
        // discipline).
        assert_eq!(
            vfs_realpath(&format!("{mp}/data/nope.txt")),
            PathRoute::Host
        );
        // Uncovered spellings forward, and the empty path is glibc's
        // ENOENT.
        assert_eq!(vfs_realpath("/etc"), PathRoute::Host);
        assert_eq!(vfs_realpath(""), PathRoute::Denied(libc::ENOENT));

        let PathRoute::Vfs(dir_id) = vfs_opendir(&format!("{mp}/dir")) else {
            panic!("memfs opendir should route Vfs");
        };
        assert!(dir_is_embedded(dir_id));
        let mut names = Vec::new();
        while let Some(e) = vfs_readdir(dir_id).unwrap() {
            let end = e
                .d_name
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(e.d_name.len());
            names.push(
                e.d_name[..end]
                    .iter()
                    .map(|&c| c as libc::c_int as u8 as char)
                    .collect::<String>(),
            );
        }
        assert_eq!(names, ["a.txt", "b.txt"]);
        vfs_closedir(dir_id).unwrap();
        assert!(!dir_is_embedded(dir_id));

        // ---- host passthrough (open policy), incl. mount-claimed-missing ----
        // These hold the context lock while the policy layer realpath
        // re-validates the host path — with realpath interposed, that
        // re-enters this crate in-process; the whole-test engine_call
        // (top of route_matrix) is what forwards that re-entry to the
        // host instead of self-deadlocking the context lock.
        assert_eq!(
            vfs_open("/etc/definitely-host", libc::O_RDONLY),
            PathRoute::Host
        );
        assert_eq!(vfs_stat("/etc/definitely-host"), PathRoute::Host);
        assert_eq!(
            vfs_open(&format!("{mp}/missing"), libc::O_RDONLY),
            PathRoute::Host,
            "a mount-claimed path absent from the image keeps the ENOENT pass-through"
        );
        assert_eq!(vfs_write_path("/tmp/libtfs-preload-route-write"), Ok(()));

        // ---- the open-side write gate (the tebako#444 audit): the
        // engine already gates write-mode opens — a HELD memfs path is
        // EROFS (spec 24 §5), a covered-but-not-held or uncovered write
        // passes through under the open policy ----
        assert_eq!(
            vfs_open(&secret, libc::O_WRONLY),
            PathRoute::Denied(libc::EROFS)
        );
        assert_eq!(
            vfs_open(&secret, libc::O_RDWR),
            PathRoute::Denied(libc::EROFS)
        );
        assert_eq!(
            vfs_open(
                &format!("{mp}/data/new.txt"),
                libc::O_WRONLY | libc::O_CREAT
            ),
            PathRoute::Denied(libc::EROFS),
            "a create inside a held tree is image territory — EROFS, never a host write"
        );
        assert_eq!(
            vfs_open(&format!("{mp}/missing"), libc::O_WRONLY | libc::O_CREAT),
            PathRoute::Host,
            "covered-but-not-held stays a host write under the open policy"
        );
        assert_eq!(
            vfs_open("/etc/definitely-host", libc::O_WRONLY | libc::O_CREAT),
            PathRoute::Host
        );

        // ---- exec/spawn trace surfaces (spec 25 §2, phase T2) ----
        // execve and posix_spawn share the engine's routing answer; the
        // trace op names the syscall surface. The bus is process-global:
        // armed for this block only, disarmed right after.
        let capture = dir.join("trace.jsonl");
        assert!(tfs::trace::arm(&capture), "the bus arms");
        // The extraction's host writes re-enter the shims in-process on
        // linux — safe here because the whole test rides the one
        // engine_call at the top of route_matrix (the 2026-08-21 ubuntu
        // CI hang was the unguarded form of exactly this entry).
        let PathRoute::Vfs(exec_host) = vfs_materialize_exec(&tool) else {
            panic!("memfs exec should route Vfs");
        };
        let PathRoute::Vfs(spawn_host) = vfs_materialize_spawn(&tool) else {
            panic!("memfs spawn should route Vfs");
        };
        assert_eq!(exec_host, spawn_host, "one routing answer, two surfaces");
        assert_eq!(
            vfs_materialize_spawn("/etc/definitely-host"),
            PathRoute::Host
        );
        tfs::trace::disarm();
        let text = std::fs::read_to_string(&capture).unwrap();
        let exec_line = text
            .lines()
            .find(|l| l.contains("\"op\":\"exec\""))
            .unwrap_or_else(|| panic!("an exec event was traced: {text}"));
        assert!(exec_line.contains("\"verdict\":\"routed:"), "{exec_line}");
        let spawn_lines: Vec<&str> = text
            .lines()
            .filter(|l| l.contains("\"op\":\"spawn\""))
            .collect();
        assert_eq!(
            spawn_lines.len(),
            2,
            "the memfs spawn and the host-passthrough spawn: {text}"
        );
        assert!(
            spawn_lines[0].contains("\"verdict\":\"routed:"),
            "{spawn_lines:?}"
        );
        assert!(
            spawn_lines[1].contains("\"verdict\":\"host\""),
            "the host fallthrough carries the exec row's host verdict: {spawn_lines:?}"
        );

        // ---- write-class gating: memfs is EROFS ----
        assert_eq!(vfs_write_path(&secret), Err(libc::EROFS));
        assert_eq!(vfs_rename("/tmp/a-x", &secret), Err(libc::EROFS));

        // ---- dir streams: rewind/tell/seek ----
        let PathRoute::Vfs(dir_id) = vfs_opendir(&format!("{mp}/dir")) else {
            panic!("memfs opendir should route Vfs");
        };
        assert!(vfs_readdir(dir_id).unwrap().is_some());
        assert_eq!(vfs_telldir(dir_id), Ok(1));
        assert!(vfs_readdir(dir_id).unwrap().is_some());
        assert_eq!(vfs_telldir(dir_id), Ok(2));
        assert!(vfs_readdir(dir_id).unwrap().is_none()); // end of stream
        vfs_rewinddir(dir_id).unwrap();
        assert_eq!(vfs_telldir(dir_id), Ok(0));
        assert!(vfs_readdir(dir_id).unwrap().is_some());
        vfs_seekdir(dir_id, 2).unwrap();
        assert!(vfs_readdir(dir_id).unwrap().is_none());
        assert_eq!(vfs_seekdir(dir_id, -1), Err(libc::EINVAL));
        vfs_closedir(dir_id).unwrap();
        assert_eq!(vfs_telldir(dir_id), Err(libc::EBADF));

        // ---- deny policy: host denied, memfs unaffected ----
        context().write().unwrap().set_host_policy(
            HostPolicy::bind(tfs::policy::PolicyDefault::Deny, vec![], vec![], vec![]).unwrap(),
            None,
        );
        assert_eq!(
            vfs_open("/etc/definitely-host", libc::O_RDONLY),
            PathRoute::Denied(libc::EACCES)
        );
        assert_eq!(
            vfs_stat("/etc/definitely-host"),
            PathRoute::Denied(libc::EACCES)
        );
        assert_eq!(
            vfs_opendir("/etc/definitely-host"),
            PathRoute::Denied(libc::EACCES)
        );
        assert_eq!(
            vfs_write_path("/tmp/libtfs-preload-route-write"),
            Err(libc::EACCES)
        );
        assert_eq!(
            vfs_dlmap("/etc/definitely-host"),
            PathRoute::Denied(libc::EACCES)
        );
        // The #444 audit, deny arm: write-mode opens of a host path are
        // EACCES by name, exactly like the read class.
        assert_eq!(
            vfs_open("/etc/definitely-host", libc::O_WRONLY | libc::O_CREAT),
            PathRoute::Denied(libc::EACCES)
        );
        assert_eq!(
            vfs_open("/etc/definitely-host", libc::O_RDWR),
            PathRoute::Denied(libc::EACCES)
        );
        let PathRoute::Vfs(fd) = vfs_open(&secret, libc::O_RDONLY) else {
            panic!("memfs is unaffected by a deny jail");
        };
        vfs_close(fd).unwrap();

        // ---- deny + an ro grant: reads pass, writes are EROFS ----
        context().write().unwrap().set_host_policy(
            HostPolicy::bind(
                tfs::policy::PolicyDefault::Deny,
                vec![tfs::policy::HostMountSpec {
                    host: PathBuf::from("/etc"),
                    mount: "/etc".to_string(),
                    access: HostAccess::Ro,
                }],
                vec![],
                vec![],
            )
            .unwrap(),
            None,
        );
        assert_eq!(
            vfs_open("/etc/definitely-host", libc::O_RDONLY),
            PathRoute::Host,
            "the ro grant still reads"
        );
        assert_eq!(
            vfs_open("/etc/definitely-host", libc::O_WRONLY | libc::O_CREAT),
            PathRoute::Denied(libc::EROFS)
        );

        // ---- jail-only mode: no mounts, ENODEV routes through host_check ----
        context().write().unwrap().set_host_policy(
            HostPolicy::bind(tfs::policy::PolicyDefault::Deny, vec![], vec![], vec![]).unwrap(),
            None,
        );
        context().write().unwrap().unmount_handle(handle).unwrap();
        assert_eq!(
            vfs_open("/etc/definitely-host", libc::O_RDONLY),
            PathRoute::Denied(libc::EACCES)
        );
        context()
            .write()
            .unwrap()
            .set_host_policy(HostPolicy::open(), None);
        assert_eq!(
            vfs_open("/etc/definitely-host", libc::O_RDONLY),
            PathRoute::Host
        );

        // ---- the mount-root EISDIR fall-through (tebako#831 class 2) ----
        // A payload mounted at the mount ROOT answers a read-open of the
        // point with the image's EISDIR — and the host fall-through must
        // still fire: the point exists on both sides, and a host-ancestor
        // probe (V8's init walks the exe's ancestors from "/") dies on
        // the image's answer otherwise (node's V8Platform::Initialize
        // assert, reproduced against the v2.8.47 pair before this fix).
        // Non-mount-point dirs keep the image's EISDIR (POSIX-correct).
        let root_img = dir.join("rootimg.zip");
        {
            let file = std::fs::File::create(&root_img).unwrap();
            let mut zw = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default();
            zw.add_directory("bin/", opts).unwrap();
            zw.start_file("bin/entry", opts).unwrap();
            use std::io::Write as _;
            zw.write_all(b"#!/bin/true\n").unwrap();
            zw.finish().unwrap();
        }
        let root_mount = tfs::mount::build_from_file(root_img.to_str().unwrap(), "/").unwrap();
        let root_handle = context()
            .write()
            .unwrap()
            .mount_checked(root_mount)
            .unwrap();
        assert_eq!(
            vfs_open("/", libc::O_RDONLY),
            PathRoute::Host,
            "the mount ROOT read falls through to the host (the image's EISDIR never poisons it)"
        );
        assert_eq!(
            vfs_open("/bin", libc::O_RDONLY),
            PathRoute::Denied(libc::EISDIR),
            "a NON-mount-point dir inside the image keeps the image's EISDIR"
        );
        context()
            .write()
            .unwrap()
            .unmount_handle(root_handle)
            .unwrap();

        // ---- resolve_at ----
        assert_eq!(resolve_at(99, "/abs/p", None).unwrap(), "/abs/p");
        // AT_FDCWD anchors at the effective cwd — the host's when no
        // virtual one is set (tebako#921/#920).
        let anchored = resolve_at(libc::AT_FDCWD, "rel/p", None).unwrap();
        assert!(
            anchored.ends_with("/rel/p") && anchored.starts_with('/'),
            "AT_FDCWD anchors: {anchored}"
        );
        assert_eq!(
            resolve_at(5, "rel/p", Some(PathBuf::from(&mp))).unwrap(),
            format!("{mp}/rel/p")
        );
        let flagged = 7 | TEBAKO_FD_FLAG;
        assert_eq!(resolve_at(flagged, "rel/p", None), Err(libc::ENOTDIR));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The link surface at the SHIM's own seam (spec 11 §9): a runtime's
    /// libc call arrives as `stat`/`lstat`/`readlink`, which the interposed
    /// symbols map onto `vfs_stat`/`vfs_lstat`/`vfs_readlink`. The C ABI's
    /// three verbs are pinned in tfs's own suite; this pins the layer the
    /// preload actually calls, so a regression in the mapping (rather than
    /// in the engine) cannot slip between the two suites.
    #[test]
    fn symlinks_route_through_the_shim_seam() {
        let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::sys::engine_call(symlink_route_body);
    }

    fn symlink_route_body() {
        let dir = std::env::temp_dir().join(format!("libtfs-preload-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.join("tree");
        std::fs::create_dir_all(root.join("lib/tool")).unwrap();
        std::fs::write(root.join("lib/tool/run.sh"), b"#!/bin/sh\necho link-ok\n").unwrap();
        std::os::unix::fs::symlink("../lib/tool/run.sh", root.join("bin-tool-link")).unwrap();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::os::unix::fs::symlink("../lib/tool/run.sh", root.join("bin/tool")).unwrap();
        // A cycle, so the ELOOP path is the shim's answer too.
        std::os::unix::fs::symlink("loop-b", root.join("loop-a")).unwrap();
        std::os::unix::fs::symlink("loop-a", root.join("loop-b")).unwrap();

        let artifact = limnifs_write::write_directory_with_config(
            &root,
            &limnifs_write::WriteConfig::default_v0_1(),
        )
        .unwrap();
        let mut image = artifact.bytes;
        for slab in &artifact.slabs {
            image.extend_from_slice(&slab.bytes);
        }
        let img = dir.join("links.tfs");
        std::fs::write(&img, &image).unwrap();

        let mp = format!("/tfslink{}", std::process::id());
        let mount = tfs::mount::build_from_file(img.to_str().unwrap(), &mp).unwrap();
        let handle = context().write().unwrap().mount_checked(mount).unwrap();
        let link = format!("{mp}/bin/tool");

        let payload = "#!/bin/sh\necho link-ok\n";
        // stat follows: the target's metadata.
        match vfs_stat(&link) {
            PathRoute::Vfs(st) => {
                assert_eq!(st.entry_type, tfs::backend::EntryType::File);
                assert_eq!(st.size, payload.len() as i64);
            }
            other => panic!("stat through a link must route Vfs, got {other:?}"),
        }
        // lstat reports the entry itself.
        match vfs_lstat(&link) {
            PathRoute::Vfs(st) => assert_eq!(st.entry_type, tfs::backend::EntryType::Symlink),
            other => panic!("lstat must report the link, got {other:?}"),
        }
        // readlink returns the stored target, verbatim.
        assert_eq!(
            vfs_readlink(&link),
            PathRoute::Vfs("../lib/tool/run.sh".to_string())
        );
        // open follows, and the bytes are the target's.
        let PathRoute::Vfs(fd) = vfs_open(&link, libc::O_RDONLY) else {
            panic!("open through a link must route Vfs");
        };
        let mut buf = [0u8; 64];
        let n = vfs_read(fd, &mut buf).unwrap();
        assert!(std::str::from_utf8(&buf[..n]).unwrap().contains("link-ok"));
        // A cycle is ELOOP, never a hang.
        assert_eq!(
            vfs_stat(&format!("{mp}/loop-a")),
            PathRoute::Denied(libc::ELOOP)
        );

        context().write().unwrap().unmount_handle(handle).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The AT_FDCWD regression pin: `AT_FDCWD` is -100, whose
    /// two's-complement form has the `TEBAKO_FD_FLAG` bit set — a bare
    /// `is_memfs_fd` bit test therefore lies for every *at shim. The fd
    /// branch gates on `dirfd >= 0` instead: AT_FDCWD paths route
    /// cwd-relative, never into the memfs fd table.
    #[test]
    fn at_fdcwd_is_not_a_memfs_fd() {
        let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // The trap itself: the bit IS set (this is exactly what made a
        // naive `tebako_fd_is_embedded(dirfd)` branch misroute).
        assert_eq!(libc::AT_FDCWD & TEBAKO_FD_FLAG, TEBAKO_FD_FLAG);
        assert!(is_memfs_fd(libc::AT_FDCWD), "the bit test alone lies");
        // …so the *at resolution special-cases AT_FDCWD BEFORE any bit
        // test: cwd-relative routing (anchored at the effective cwd, never
        // ENOTDIR and never the fd table).
        let routed = resolve_at_strict(libc::AT_FDCWD, "rel/x", None).unwrap();
        let AtRoute::Routed(path) = routed else {
            panic!("AT_FDCWD must route, got {routed:?}");
        };
        assert!(path.starts_with('/') && path.ends_with("/rel/x"), "{path}");
        // Other negative dirfds pass through to the real call (the kernel
        // answers EBADF) — never near the fd table either.
        assert_eq!(resolve_at_strict(-5, "rel/x", None).unwrap(), AtRoute::Real);
        // A genuine memfs fd is still ENOTDIR (memfs fds are regular
        // files; a memfs directory can never be fd-opened).
        let flagged = 7 | TEBAKO_FD_FLAG;
        assert_eq!(
            resolve_at_strict(flagged, "rel/x", None),
            Err(libc::ENOTDIR)
        );
        // Absolute paths ignore the dirfd entirely.
        assert_eq!(
            resolve_at_strict(libc::AT_FDCWD, "/abs/x", None).unwrap(),
            AtRoute::Routed("/abs/x".to_string())
        );
    }

    /// The tebako#444 mode classifier: read-only is exactly "r"-led with
    /// no update '+' anywhere; every other spelling is write-ish —
    /// fail-closed, so a mode glibc would EINVAL gates as write, never as
    /// read (under an open policy the real fopen answers EINVAL itself).
    #[test]
    fn fopen_mode_classification() {
        let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for ro in ["r", "rb", "re", "rm", "rbe", "r,ccs=UTF-8"] {
            assert!(fopen_mode_is_readonly(ro), "{ro:?} is read-only");
        }
        for w in [
            "w", "a", "w+", "a+", "r+", "rb+", "br+", "wx", "w+x", "ax", "wbx", "x", "wr", "q", "",
        ] {
            assert!(!fopen_mode_is_readonly(w), "{w:?} is write-ish");
        }
    }

    /// tebako#1149: the virtual-cwd family's pid gate. A fork/vfork child
    /// in its pre-exec window must neither write nor clear nor READ the
    /// thread's virtual cwd — with vfork(2) the child's write lands in
    /// the PARENT thread's TLS cell (ruby's spawn `chdir:` poisoned the
    /// calling thread's getcwd), and an inherited read would leak the
    /// parent's point into the child's namespace. Both arms are exercised
    /// through the gate bodies' explicit input so the test never mutates
    /// process-global state (the `engine_call_inner` precedent).
    /// One zip image with the given entries (the route tests' fixture
    /// shape — zip is the crate's mount-everywhere dev backend).
    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) -> PathBuf {
        let file = std::fs::File::create(path).unwrap();
        let mut zw = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(0o644);
        let mut dirs: Vec<&str> = Vec::new();
        for (name, bytes) in entries {
            if let Some(dir) = name.rsplit_once('/').map(|(d, _)| d) {
                if !dir.is_empty() && !dirs.contains(&dir) {
                    dirs.push(dir);
                    zw.add_directory(format!("{dir}/"), opts).unwrap();
                }
            }
            zw.start_file(*name, opts).unwrap();
            use std::io::Write as _;
            zw.write_all(bytes).unwrap();
        }
        zw.finish().unwrap();
        path.to_path_buf()
    }

    fn mount_zip(zip_path: &Path, mount_point: &str) -> i32 {
        let mount = tfs::mount::build_from_file(zip_path.to_str().unwrap(), mount_point).unwrap();
        context().write().unwrap().mount_checked(mount).unwrap()
    }

    /// The host fast path (spec 22 §3.7, tebako#1447) answers a path
    /// outside every mount WITHOUT the engine's context lock — and a
    /// covered path still takes it. The proof is the lock itself: one
    /// thread holds the exclusive guard while the other calls the route
    /// layer; the host probe returns at once, the in-image probe waits
    /// for the guard.
    #[test]
    fn the_host_fast_path_answers_around_the_context_lock() {
        let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let zip = write_zip(&dir.path().join("img.zip"), &[("data/x.txt", b"payload")]);
        let mp = format!("/tfsfast{}", std::process::id());
        crate::sys::engine_call(|| {
            mount_zip(&zip, &mp);
            let hold = std::time::Duration::from_millis(600);
            let holder = std::thread::spawn(move || {
                let _ctx = context().write().unwrap();
                std::thread::sleep(hold);
            });
            std::thread::sleep(std::time::Duration::from_millis(100));

            // Outside every mount: the filter answers, no lock taken.
            let host = "/etc/libtfs-preload-fastpath-absent";
            let started = std::time::Instant::now();
            assert_eq!(vfs_stat(host), PathRoute::Host);
            assert_eq!(vfs_lstat(host), PathRoute::Host);
            assert_eq!(vfs_access(host, libc::F_OK), PathRoute::Host);
            assert_eq!(vfs_open(host, libc::O_RDONLY), PathRoute::Host);
            assert_eq!(
                vfs_open(host, libc::O_WRONLY | libc::O_CREAT),
                PathRoute::Host
            );
            assert_eq!(vfs_write_path(host), Ok(()));
            assert_eq!(vfs_opendir(host), PathRoute::Host);
            let fast = started.elapsed();
            assert!(
                fast < std::time::Duration::from_millis(200),
                "a host path outside every mount must not wait for the context lock ({fast:?})"
            );

            // Covered by the mount: the engine decides, and the engine
            // waits for the exclusive guard.
            let started = std::time::Instant::now();
            let st = vfs_stat(&format!("{mp}/data/x.txt"));
            let slow = started.elapsed();
            assert!(
                matches!(st, PathRoute::Vfs(raw) if raw.size == 7),
                "the in-image stat answered from the image: {st:?}"
            );
            assert!(
                slow >= std::time::Duration::from_millis(300),
                "a covered path takes the engine lock ({slow:?})"
            );
            holder.join().unwrap();
            context().write().unwrap().unmount();
        });
    }

    /// The filter is an OPTIMISATION and the jail stays authoritative
    /// (spec 22 §3.7): every policy that can deny — a deny default, an
    /// open default with an ro grant (a write under it is EROFS), the
    /// record policy — takes the engine path, so the answer, the errno
    /// and the audit line are the engine's.
    #[test]
    fn the_host_fast_path_never_overrides_the_jail() {
        use tfs::policy::{HostMountSpec, PolicyDefault};
        let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let zip = write_zip(&dir.path().join("img.zip"), &[("data/x.txt", b"payload")]);
        let mp = format!("/tfsjail{}", std::process::id());
        let host = "/etc/libtfs-preload-jail-absent";
        crate::sys::engine_call(|| {
            mount_zip(&zip, &mp);

            // Open default, no grants: the fast path answers the host
            // passthrough for every class.
            assert_eq!(vfs_stat(host), PathRoute::Host);
            assert_eq!(
                vfs_open(host, libc::O_WRONLY | libc::O_CREAT),
                PathRoute::Host
            );

            // Open default with an ro grant on /etc: the namespace says
            // "no mount here" but the grant says "read only" — a
            // namespace-only fast path would wrongly pass the write.
            context().write().unwrap().set_host_policy(
                HostPolicy::bind(
                    PolicyDefault::Open,
                    vec![HostMountSpec {
                        host: PathBuf::from("/etc"),
                        mount: "/etc".to_string(),
                        access: HostAccess::Ro,
                    }],
                    vec![],
                    vec![],
                )
                .unwrap(),
                None,
            );
            assert_eq!(vfs_stat(host), PathRoute::Host, "the ro grant still reads");
            assert_eq!(
                vfs_open(host, libc::O_WRONLY | libc::O_CREAT),
                PathRoute::Denied(libc::EROFS),
                "the write against an ro grant is the engine's EROFS"
            );

            // Deny default, no grants: EACCES by name, for every class.
            context().write().unwrap().set_host_policy(
                HostPolicy::bind(PolicyDefault::Deny, vec![], vec![], vec![]).unwrap(),
                None,
            );
            assert_eq!(vfs_stat(host), PathRoute::Denied(libc::EACCES));
            assert_eq!(
                vfs_open(host, libc::O_RDONLY),
                PathRoute::Denied(libc::EACCES)
            );
            assert_eq!(
                vfs_access(host, libc::F_OK),
                PathRoute::Denied(libc::EACCES)
            );
            assert_eq!(vfs_opendir(host), PathRoute::Denied(libc::EACCES));
            assert_eq!(vfs_write_path(host), Err(libc::EACCES));
            // The image is unaffected by the jail either way.
            assert!(matches!(
                vfs_stat(&format!("{mp}/data/x.txt")),
                PathRoute::Vfs(raw) if raw.size == 7
            ));

            // Back to the open policy: the fast path resumes.
            context()
                .write()
                .unwrap()
                .set_host_policy(HostPolicy::open(), None);
            assert_eq!(vfs_stat(host), PathRoute::Host);
            context().write().unwrap().unmount();
        });
    }

    /// The verdict memo (tfs::fastpath::note_host): an in-mount-at-`/`
    /// host path is remembered after the engine answered it, and a mount
    /// change invalidates every remembered verdict — the memo is keyed by
    /// the published generation, never by the path alone.
    #[test]
    fn the_verdict_memo_dies_with_the_mount_table() {
        let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let root_zip = write_zip(
            &dir.path().join("root.zip"),
            &[("bin/entry", b"#!/bin/true\n")],
        );
        let etc_zip = write_zip(&dir.path().join("etc.zip"), &[("hosts", b"1.2.3.4 x\n")]);
        crate::sys::engine_call(|| {
            // A mount at `/` covers every absolute path: the filter cannot
            // clear anything, so the engine answers and the memo keeps it.
            context().write().unwrap().unmount();
            mount_zip(&root_zip, "/");
            assert_eq!(vfs_stat("/etc/hosts"), PathRoute::Host);
            assert_eq!(vfs_stat("/etc/hosts"), PathRoute::Host);

            // The mount table moves: a slice now holds the path. The
            // remembered verdict must be gone — the engine's answer wins.
            let handle = mount_zip(&etc_zip, "/etc");
            let st = vfs_stat("/etc/hosts");
            assert!(
                matches!(st, PathRoute::Vfs(raw) if raw.size == 10),
                "the new mount's image answers: {st:?}"
            );
            context().write().unwrap().unmount_handle(handle).unwrap();
            assert_eq!(vfs_stat("/etc/hosts"), PathRoute::Host);
            context().write().unwrap().unmount();
            assert_eq!(vfs_stat("/etc/hosts"), PathRoute::Host);
        });
    }

    /// 16 threads through the route layer at once (tebako#1447): every
    /// class of call — host stat/open/access/write-gate, in-image
    /// open+read+close, stat, opendir+readdir+closedir, EROFS — must
    /// answer correctly with no lock timeout and no wrong result.
    #[test]
    fn sixteen_threads_route_concurrently() {
        let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let zip = write_zip(
            &dir.path().join("img.zip"),
            &[("data/a.txt", b"alpha"), ("data/b.txt", b"bravo!")],
        );
        let mp = format!("/tfspar{}", std::process::id());
        crate::sys::engine_call(|| {
            mount_zip(&zip, &mp);
            let threads = 16;
            let iterations = 200;
            let mut handles = Vec::new();
            for t in 0..threads {
                let mp = mp.clone();
                handles.push(std::thread::spawn(move || {
                    crate::sys::engine_call(|| {
                        for i in 0..iterations {
                            // A host path outside every mount: the filter's
                            // answer, never the engine's lock.
                            let host = format!("/etc/libtfs-preload-par-{t}-{i}");
                            assert_eq!(vfs_stat(&host), PathRoute::Host);
                            assert_eq!(vfs_access(&host, libc::F_OK), PathRoute::Host);
                            assert_eq!(vfs_open(&host, libc::O_RDONLY), PathRoute::Host);
                            assert_eq!(vfs_write_path(&host), Ok(()));

                            // In-image: open, read, close on the engine's fd.
                            let a = format!("{mp}/data/a.txt");
                            let PathRoute::Vfs(fd) = vfs_open(&a, libc::O_RDONLY) else {
                                panic!("thread {t}: the in-image open must route Vfs");
                            };
                            let mut buf = [0u8; 16];
                            let n = vfs_read(fd, &mut buf).unwrap();
                            assert_eq!(&buf[..n], b"alpha", "thread {t} iteration {i}");
                            vfs_close(fd).unwrap();
                            assert_eq!(vfs_read(fd, &mut buf), Err(libc::EBADF));

                            let b = format!("{mp}/data/b.txt");
                            assert!(matches!(
                                vfs_stat(&b),
                                PathRoute::Vfs(raw) if raw.size == 6
                            ));
                            assert_eq!(vfs_write_path(&a), Err(libc::EROFS));

                            let PathRoute::Vfs(id) = vfs_opendir(&format!("{mp}/data")) else {
                                panic!("thread {t}: the in-image opendir must route Vfs");
                            };
                            let mut names = 0usize;
                            while vfs_readdir(id).unwrap().is_some() {
                                names += 1;
                            }
                            assert_eq!(names, 2, "thread {t} iteration {i}");
                            vfs_closedir(id).unwrap();
                        }
                    });
                }));
            }
            for handle in handles {
                handle.join().expect("no route thread panicked");
            }
            context().write().unwrap().unmount();
        });
    }

    /// The 16-way scaling measurement (tebako#1447): host-path `stat`
    /// throughput one thread against sixteen, printed for the record.
    /// The gate is the bench leg (spec 27 §11.3's `concurrency` cell);
    /// this pin only refuses a collapse (16 ways must at least match one
    /// way) so a shared 2-core runner cannot false-trip it.
    #[test]
    fn host_path_scaling_sixteen_way() {
        let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let zip = write_zip(&dir.path().join("img.zip"), &[("data/x.txt", b"payload")]);
        let mp = format!("/tfsscale{}", std::process::id());
        crate::sys::engine_call(|| {
            mount_zip(&zip, &mp);
            let per_thread = 200_000usize;
            // A pre-built path set: the measurement is the route layer's,
            // never the allocator's (a format! per iteration would time
            // the heap, not the probe). The spellings differ, as a real
            // interpreter's stats do, and every one stays outside every
            // mount.
            let paths: std::sync::Arc<Vec<String>> = std::sync::Arc::new(
                (0..256)
                    .map(|i| format!("/etc/libtfs-preload-scale-{i}"))
                    .collect(),
            );
            let run = |threads: usize| -> f64 {
                let started = std::time::Instant::now();
                let mut handles = Vec::new();
                for t in 0..threads {
                    let paths = std::sync::Arc::clone(&paths);
                    handles.push(std::thread::spawn(move || {
                        crate::sys::engine_call(|| {
                            for i in 0..per_thread {
                                std::hint::black_box(vfs_stat(&paths[(i + t) & 255]));
                            }
                        });
                    }));
                }
                for handle in handles {
                    handle.join().unwrap();
                }
                let elapsed = started.elapsed().as_secs_f64();
                (threads * per_thread) as f64 / elapsed
            };
            let _warmup = run(1);
            let single = run(1);
            let sixteen = run(16);
            let scaling = sixteen / single;
            eprintln!(
                "host-path route scaling: 1-way {single:.0} ops/s, 16-way {sixteen:.0} ops/s, speedup {scaling:.1}x"
            );
            assert!(
                scaling > 1.0,
                "16-way host-path throughput must not collapse below 1-way ({scaling:.2}x)"
            );
            context().write().unwrap().unmount();
        });
    }

    #[test]
    fn a_foreign_process_neither_writes_clears_nor_reads_the_virtual_cwd() {
        let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        clear_virtual_cwd_inner(false);
        // The foreign write is a no-op: the phantom point never lands.
        set_virtual_cwd_inner(true, "/__tfs__/phantom");
        assert_eq!(virtual_cwd_inner(false), None);
        // The foreign read answers None even when the parent recorded a
        // point — no inheritance into the child's namespace.
        set_virtual_cwd_inner(false, "/__tfs__/work");
        assert_eq!(virtual_cwd_inner(true), None);
        assert_eq!(virtual_cwd_inner(false), Some("/__tfs__/work".to_string()));
        // The foreign clear is a no-op: the parent's point survives.
        clear_virtual_cwd_inner(true);
        assert_eq!(virtual_cwd_inner(false), Some("/__tfs__/work".to_string()));
        clear_virtual_cwd_inner(false);
        assert_eq!(virtual_cwd_inner(false), None);
    }
}

#[test]
fn at_fdcwd_anchors_at_the_effective_cwd() {
    let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // No virtual cwd: the spelling anchors at the HOST cwd, because that is
    // the directory the process is in — the same absolute form the policy's
    // grants are keyed by (tebako#921). Asking for it is only possible
    // because `getcwd` no longer recurses (tebako#920).
    clear_virtual_cwd();
    let host = std::env::current_dir().expect("the host cwd answers in-process");
    let anchored = resolve_at_strict(libc::AT_FDCWD, "rel/x", None).unwrap();
    let AtRoute::Routed(path) = anchored else {
        panic!("AT_FDCWD must route, got {anchored:?}");
    };
    assert!(
        path.starts_with(&format!("{}/", host.to_string_lossy())),
        "anchored at {path} rather than under {host:?}"
    );
    assert!(path.ends_with("/rel/x"), "the tail is the spelling: {path}");
    // A process chdir'd into the image: the spelling becomes absolute
    // against the virtual cwd, which is what the policy judges
    // (tebako#921).
    set_virtual_cwd("/__tfs__/work");
    assert_eq!(
        resolve_at_strict(libc::AT_FDCWD, "rel/x", None).unwrap(),
        AtRoute::Routed("/__tfs__/work/rel/x".to_string())
    );
    // Lexical normalization applies to the joined form.
    assert_eq!(
        resolve_at_strict(libc::AT_FDCWD, "../y", None).unwrap(),
        AtRoute::Routed("/__tfs__/y".to_string())
    );
    clear_virtual_cwd();
}
