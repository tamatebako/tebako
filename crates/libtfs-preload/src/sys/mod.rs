//! The interposition layer — the ONLY module with `unsafe` in the crate.
//!
//! Delivery (spec 07 §8 tier 1):
//!
//! - **macOS** (`sys/macos.rs`): `__DATA,__interpose` tuples pointing at
//!   the shim functions below; injected with `DYLD_INSERT_LIBRARIES`. The
//!   original implementations are read back from the tuples (dyld
//!   interpose redirects even `dlsym(RTLD_NEXT)` results to the
//!   replacement — the tuple's replacee is the only preserved channel).
//! - **linux** (`sys/linux.rs`): the shim functions are exported under
//!   their libc names (`#[no_mangle]`); injected with `LD_PRELOAD`. The
//!   originals are resolved ONCE per symbol with `dlsym(RTLD_NEXT, …)` —
//!   the preloaded library precedes libc in the global scope, so the next
//!   match is always the original.
//!
//! Both platform modules expose the originals as `real_<name>() -> fn`;
//! the shim bodies below are platform-independent.
//!
//! Re-entrancy: the engine itself performs host IO (the mount family's
//! image read, `dlmap2file`'s host-cache extraction). Those calls re-enter
//! the interposed symbols (the shim's own references bind to the shim —
//! ELF interposition / dyld interpose are process-wide). `IN_ENGINE` marks
//! the thread as inside the engine; re-entrant calls pass straight through
//! to the real implementation without touching the engine (correct: engine
//! IO is host IO by definition, and the context lock would otherwise
//! deadlock).
//!
//! Fork children: the engine's backends are not fork-safe (see the
//! `IN_FORK_CHILD` guard below) — a `pthread_atfork` child handler arms a
//! process-global flag, and every engine entry in a fork child gets `None`
//! (the same "pass through to the real libc" answer re-entrancy gets).
//!
//! Early boot: interposed calls can arrive BEFORE the constructor's
//! mounts exist (an earlier-initialized dependency's constructor, or the
//! host allocator's own first init probing open/mmap). The `BOOT_LIVE`
//! gate bars the engine then (the same `None` answer), and on 64-bit
//! linux the thin-syscall bodies answer from a raw syscall layer —
//! nothing in the shim may allocate or dlsym inside the allocator's init
//! (tebako#527; sys/linux.rs's module doc has the full chain).

use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Mutex, OnceLock};

use tfs::backend::RawStat;
use tfs::context::TebakoCDirent;

use crate::route::{self, PathRoute};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macho_arch;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
pub(crate) mod statx_abi;

#[cfg(target_os = "linux")]
use linux as plat;
#[cfg(target_os = "macos")]
use macos as plat;

// ---------------------------------------------------------------------
// errno plumbing
// ---------------------------------------------------------------------

#[cfg(target_os = "macos")]
fn set_errno(e: c_int) {
    // SAFETY: __error() returns the thread's errno cell.
    unsafe { *libc::__error() = e };
}

#[cfg(target_os = "linux")]
fn set_errno(e: c_int) {
    // SAFETY: __errno_location() returns the thread's errno cell.
    unsafe { *libc::__errno_location() = e };
}

// ---------------------------------------------------------------------
// Re-entrancy guard (see the module docs)
// ---------------------------------------------------------------------

thread_local! {
    static IN_ENGINE: Cell<bool> = const { Cell::new(false) };

    /// The engine-IO depth, armed by the C ABI's materialization bodies
    /// (tebako#964; spec 22 §3.6's exe-shape seam). `IN_ENGINE` covers
    /// entries through THIS crate's route layer; it cannot cover a body
    /// that entered the engine through the C ABI, because in the exe
    /// shape the family and the consumer-facing `tebako_fs_*` are
    /// different scoped copies of the same engine (`__tebako_internal_`),
    /// and the family's view of the C ABI's thread is "just another
    /// caller". Left unmarked, an extraction's host writes re-enter the
    /// family: a recursive context-lock acquisition in the single-copy
    /// link (the probe's deadlock), a dlmap-prefix redirect of the
    /// engine's own cache tree in the two-copy exe (the runtime's
    /// phantom materialization, tebako-runtime-ruby#306). The depth is
    /// armed through the exported enter/leave pair below — the one
    /// process-wide home every tfs copy resolves by name — and checked
    /// in `engine_call` next to `IN_ENGINE`: engine IO is host IO.
    static ENGINE_IO_DEPTH: Cell<usize> = const { Cell::new(0) };
}

/// The C ABI's engine-IO mark (see `ENGINE_IO_DEPTH`): the
/// materialization family in any tfs copy arms it for the body's span.
/// Exported by name (never renamed in the exe-shape link unit — the
/// `exe-shape-symbols.txt` keep list) so the copy boundary is crossed by
/// `dlsym`, exactly the `tebako_preload_init` precedent.
#[no_mangle]
pub extern "C" fn tebako_engine_io_enter() {
    ENGINE_IO_DEPTH.with(|c| c.set(c.get() + 1));
}

/// The leave half of [`tebako_engine_io_enter`]. A leave without an
/// enter saturates at 0 (the guard is a depth, not a tripwire).
#[no_mangle]
pub extern "C" fn tebako_engine_io_leave() {
    ENGINE_IO_DEPTH.with(|c| c.set(c.get().saturating_sub(1)));
}

// ---------------------------------------------------------------------
// Fork-child guard (the 2026-08-22 preload fork/exec deadlock)
// ---------------------------------------------------------------------

/// Set in the child side of every `fork` (see `register_fork_guard`).
///
/// WHY: the engine's backends are not fork-safe. dwarfs-t's block cache
/// runs a worker pool whose threads die at `fork`; any backend-touching
/// route in the child — e.g. the execve materialization probe's
/// `__tpkg__/manifest.yaml` read behind a `/` mount — waits on a
/// promise/future that no dead thread will ever complete, wedging the
/// child permanently (proven against runtime 0.16.4: payload mounted at
/// `/`, payload spawns `git clone` → git's pre-exec helper child hangs in
/// `std::condition_variable::wait` inside the block-cache dispatch).
///
/// The guard makes every engine entry in a fork child answer `None`,
/// which every shim already maps to "pass through to the real libc /
/// fail safe". A fork child that goes on to `exec` therefore calls the
/// REAL execve with the original arguments, and the exec'd image
/// re-enters a fresh, healthy shim through the inherited preload env —
/// the spec 22 §3 child-namespace propagation never depended on engine
/// calls in the pre-exec window. A fork child that never execs sees the
/// host only; memfs fds it inherited answer EIO (they would be stale
/// copies of parent engine state even if served).
static IN_FORK_CHILD: AtomicBool = AtomicBool::new(false);

/// The pid the shim initialized in (stored by [`init`], the library
/// constructor). An interposed call carrying a DIFFERENT pid belongs to a
/// fork/vfork child in its pre-exec window. `pthread_atfork` covers
/// `fork(2)` (the `IN_FORK_CHILD` guard above) but glibc runs NO atfork
/// handlers for `vfork(2)` — and a vfork child shares the parent's whole
/// address space, so an engine entry there does not merely wait on dead
/// worker threads: its lazy initialization MUTATES memory the blocked
/// parent still owns. dash's `execvp` PATH search hits exactly this (the
/// 2026-09-03 dogfood-repro deadlock: the parent dash slept in
/// `kernel_clone`, the vfork child in `futex_wait` — deterministic under
/// Rosetta, a latent corruption/wedge natively). The pid gate is the
/// vfork backstop: one `getpid` per engine entry, truthful in a vfork
/// child because glibc ≥ 2.25 keeps no TLS pid cache. `exec` preserves
/// the pid, so the exec'd image's constructor re-stores the SAME value
/// and the gate re-opens exactly at exec.
static INIT_PID: AtomicI32 = AtomicI32::new(0);

/// True when the current process is not the one the shim initialized in
/// (a fork/vfork child before its exec). The `p != 0` arm keeps calls
/// made BEFORE the constructor ran pid-ungated; the boot gate
/// (BOOT_LIVE) bars those from the engine on its own terms — a
/// pre-constructor call is loader/ctor host IO by construction.
///
/// pub(crate): the route layer's virtual-cwd family (tebako#1149) gates
/// on the same decision — the pid gate is the vfork backstop for every
/// shim side effect, not only engine entries.
pub(crate) fn in_foreign_process() -> bool {
    let p = INIT_PID.load(Ordering::Relaxed);
    // SAFETY: plain libc call; no glibc pid cache exists to go stale.
    p != 0 && unsafe { libc::getpid() } != p
}

/// The atfork CHILD handler: arm the fork-child guard. Runs in the child,
/// on the forking thread, before the child's `fork` caller resumes.
///
/// Declared `unsafe` purely for signature compatibility: it coerces to
/// the (safe) `extern "C" fn()` slot some libc bindings declare.
unsafe extern "C" fn mark_fork_child() {
    // Relaxed is sufficient: the handler runs on the forking thread in
    // the child's address space, and fork copies ONLY that thread — the
    // store and every later load are same-thread program order.
    IN_FORK_CHILD.store(true, Ordering::Relaxed);
}

/// Register the atfork child handler. Called ONCE from [`init`] (the
/// library constructor's payload), unconditionally — cheap, and NOT
/// behind `route::initialize`'s OnceLock: the guard must exist in every
/// process that has the shim loaded, however it was configured.
///
/// A registration failure (ENOMEM) leaves the historical unguarded
/// behavior; following the trace-arm precedent that is a loud stderr
/// note, never an init error.
pub(crate) fn register_fork_guard() {
    // SAFETY: plain libc call; the handler is a valid extern "C" fn.
    let rc = unsafe { libc::pthread_atfork(None, None, Some(mark_fork_child)) };
    if rc != 0 {
        eprintln!(
            "libtfs-preload: pthread_atfork registration failed (rc={rc}); \
             fork children keep the engine (deadlock risk)"
        );
    }
}

// ---------------------------------------------------------------------
// The boot gate (tebako#527 — sys/linux.rs's module doc has the full
// deadlock chain)
// ---------------------------------------------------------------------

/// False until the constructor's mount pass completes. An interposed
/// call arriving before that is loader/ctor/allocator host IO — the VFS
/// mounts exist only after the constructor, so no engine answer can be
/// needed yet. The gate bars the engine ([`engine_call`] answers None —
/// every shim's "pass through to the real libc / fail safe" arm) and the
/// thin-syscall bodies answer from sys/linux.rs's raw syscall layer
/// instead, so NOTHING in the shim allocates or resolves a libc symbol
/// while the host allocator's own first init may be mid-flight holding
/// its non-recursive init lock. The static is process-fresh after exec,
/// exactly like INIT_PID.
static BOOT_LIVE: AtomicBool = AtomicBool::new(false);

/// The boot gate's read side (Acquire pairs the constructor's Release
/// store with the mounts' visibility).
fn boot_live() -> bool {
    BOOT_LIVE.load(Ordering::Acquire)
}

/// The early arm of a thin-syscall shim body: pre-gate, answer from the
/// raw syscall layer and return — before ANY other body statement runs
/// (an env lookup, a path normalize, a resolve_dirfd each allocates).
/// Linux 64-bit only; every other platform compiles the arm away (macOS
/// resolution is allocation-free interpose tuples; 32-bit linux keeps
/// the historical resolution — no shipped runtime is 32-bit).
macro_rules! boot_arm {
    // A conditional arm first (the `if`-led form can never parse as the
    // path-led one): faccessat — only the flags-less form has a raw
    // answer; glibc's flags emulation is not ours to re-create.
    (if $cond:expr; $raw:path, ($($arg:expr),*)) => {
        #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
        if !boot_live() && $cond {
            // SAFETY: forwarding the original arguments; the raw arm is
            // the byte-identical passthrough (sys/linux.rs).
            return unsafe { $raw($($arg),*) };
        }
    };
    ($raw:path, ($($arg:expr),*)) => {
        #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
        if !boot_live() {
            // SAFETY: as above.
            return unsafe { $raw($($arg),*) };
        }
    };
}

/// Run `f` (a route-layer engine call) unless this thread is already
/// inside the engine: re-entrant calls (the engine's own host IO) get
/// `None` and the shim passes them straight to the real implementation.
///
/// Fork children (between `fork` and any `exec`) get `None` first, for
/// the fail-safe reason on `IN_FORK_CHILD` above: the backends' worker
/// threads do not survive `fork`, so an engine call there would wait on
/// dead threads.
///
/// Pre-gate calls (before the constructor's mount pass completes) get
/// `None` too — the boot gate: the engine's first entry would allocate
/// into a host allocator whose own init may be mid-flight on this very
/// thread (tebako#527), and no truthful VFS answer can be needed before
/// the mounts exist.
///
/// pub(crate) for the TEST seam: a test that calls the route layer
/// directly must enter through this guard exactly like the shims do —
/// and it must wrap its WHOLE body in ONE engine_call (route_matrix is
/// the exemplar), not wrap each call. A nested engine_call returns
/// `None` (IN_ENGINE is already armed), so per-call wraps inside the
/// body would panic on unwrap; plain inner calls behave exactly like a
/// production shim re-entry under the armed guard. Unguarded direct
/// entry leaves IN_ENGINE unset, so the engine's own host IO (mount
/// reads, extraction writes, the policy layer's realpath re-validation)
/// re-enters the shims and self-deadlocks the context RwLock on glibc
/// (the 2026-08-21 and 2026-09-02 route_matrix ubuntu hangs; macOS test
/// binaries do not interpose in-process, so only Linux CI saw them).
pub(crate) fn engine_call<T>(f: impl FnOnce() -> T) -> Option<T> {
    engine_call_inner(
        IN_FORK_CHILD.load(Ordering::Relaxed)
            || in_foreign_process()
            || !boot_live()
            // tebako#851: a fetch in flight owns the process's path calls —
            // the resolver's settings reads must not re-enter the engine
            // behind the VFS read lock (deadlock).
            || crate::route::in_transport(),
        f,
    )
}

/// The gate body with the fork-child flag as an explicit input, so the
/// unit pin can exercise both arms without mutating process-global state
/// (a global-flag test would race the sibling tests that enter through
/// `engine_call`).
fn engine_call_inner<T>(in_fork_child: bool, f: impl FnOnce() -> T) -> Option<T> {
    if in_fork_child {
        return None;
    }
    // A C ABI materialization body in flight (any tfs copy's) owns the
    // process's path calls exactly like the route layer's own span: its
    // host IO passes through to the real libc untouched.
    if ENGINE_IO_DEPTH.with(|c| c.get()) > 0 {
        return None;
    }
    IN_ENGINE.with(|c| {
        if c.get() {
            return None;
        }
        c.set(true);
        let out = f();
        c.set(false);
        Some(out)
    })
}

// ---------------------------------------------------------------------
// Argument helpers
// ---------------------------------------------------------------------

/// Borrowed C path argument → &str. `None` (NULL or non-UTF-8) always
/// passes through to the real call verbatim: the kernel/libc answers for
/// NULL itself, and a non-UTF-8 path can never be memfs (the engine
/// rejects non-UTF-8 paths with EINVAL, so they are host paths by
/// construction — v1 limitation, documented in the crate docs).
///
/// # Safety
/// `ptr` must be NULL or point to a valid NUL-terminated string that
/// outlives the call (the intercepted-call contract).
unsafe fn c_path<'a>(ptr: *const c_char) -> Option<&'a str> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: per the caller contract above.
    let cstr = unsafe { CStr::from_ptr(ptr) };
    cstr.to_str().ok()
}

/// The dirfd's own path for openat/faccessat routing (None when
/// unresolvable — the route layer then keeps the relative path, which a
/// deny policy fails closed on).
#[cfg(target_os = "linux")]
fn resolve_dirfd(dirfd: c_int) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/self/fd/{dirfd}")).ok()
}

/// macOS: fcntl(F_GETPATH). PATH_MAX is 1024 on macOS.
#[cfg(target_os = "macos")]
fn resolve_dirfd(dirfd: c_int) -> Option<PathBuf> {
    let mut buf = vec![0u8; 1025];
    // SAFETY: buf is writable for 1025 bytes; F_GETPATH writes a
    // NUL-terminated path of at most 1024 bytes into it.
    let rc = unsafe { libc::fcntl(dirfd, libc::F_GETPATH, buf.as_mut_ptr().cast::<c_char>()) };
    if rc != 0 {
        return None;
    }
    let end = buf.iter().position(|&b| b == 0)?;
    Some(PathBuf::from(
        String::from_utf8_lossy(&buf[..end]).into_owned(),
    ))
}

/// The *at-family dirfd base (roadmap 39): `None` for absolute paths,
/// AT_FDCWD, memfs dirfds, and unknown negative dirfds — the strict
/// resolver handles each of those. CRITICAL: the fd branch gates on
/// `dirfd >= 0` — AT_FDCWD (-100) carries the TEBAKO_FD_FLAG bit, so a
/// bare bit test misroutes it into the memfs fd table (the bug class that
/// broke runtime builds; pinned in `route::tests::at_fdcwd_is_not_a_memfs_fd`).
fn at_base(dirfd: c_int, p: &str) -> Option<PathBuf> {
    if p.starts_with('/') || dirfd == libc::AT_FDCWD {
        return None;
    }
    if dirfd >= 0 && !route::is_memfs_fd(dirfd) {
        return resolve_dirfd(dirfd);
    }
    None
}

// ---------------------------------------------------------------------
// ABI translations (stat + dirent)
// ---------------------------------------------------------------------

/// Fill a native `struct stat` from the engine's RawStat — byte-for-byte
/// the engine's C-ABI fill (zeroed first; type bits + perms, size, mtime,
/// nlink 1).
// The S_IF* constant widths differ per platform (u16 on macOS, u32 on
// Linux): the widening `as u32` is required on macOS and an identity cast
// on Linux — mirrored from tfs's c_api fill_stat.
#[allow(clippy::unnecessary_cast)]
unsafe fn fill_stat(raw: &tfs::backend::RawStat) -> Result<libc::stat, i32> {
    use tfs::backend::EntryType;
    // SAFETY: a zeroed struct stat is a valid stat (the engine's C ABI
    // does exactly this).
    let mut out: libc::stat = unsafe { std::mem::zeroed() };
    let type_bits: u32 = match raw.entry_type {
        EntryType::File => libc::S_IFREG as u32,
        EntryType::Directory => libc::S_IFDIR as u32,
        // A link in an image is a stat-able entry (spec 11 §9).
        EntryType::Symlink => tfs::backend::S_IFLNK,
        EntryType::Other => return Err(libc::EINVAL),
    };
    out.st_mode = (type_bits | raw.perms) as libc::mode_t;
    out.st_size = raw.size as libc::off_t;
    out.st_mtime = raw.mtime as libc::time_t;
    out.st_nlink = 1 as _;
    Ok(out)
}

/// Per-memfs-handle storage for the dirent readdir returns (POSIX: valid
/// until the next readdir/closedir on the same stream).
static DIRENT_CACHE: Mutex<Option<HashMap<usize, Box<libc::dirent>>>> = Mutex::new(None);

/// The memfs-fd descriptor table: presence = the fd is OPEN (the shim's
/// liveness truth for the fd-verb commands), value = its close-on-exec
/// bit. A memfs fd is a shim-side flag-bit integer with NO kernel state,
/// so FD_CLOEXEC — set with O_CLOEXEC at open or with fcntl(F_SETFD) —
/// must live here: the real fcntl would EBADF on the fake fd. That is
/// the CPython io.FileIO boot blocker (the python runtime factory's
/// dogfood): FileIO.__init__ runs _Py_set_inheritable →
/// fcntl(F_GETFD) on the freshly opened fd with raise=1
/// (Modules/_io/fileio.c:451 → Python/fileutils.c get_inheritable), so
/// EVERY source open of the unpatched interpreter died before user code.
/// open/openat insert, close purges; fcntl reads/writes.
static FD_TABLE: Mutex<Option<HashMap<c_int, bool>>> = Mutex::new(None);

/// Record a freshly opened memfs fd with its close-on-exec state.
fn fd_table_note(fd: c_int, cloexec: bool) {
    FD_TABLE
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(fd, cloexec);
}

/// Drop a closed memfs fd: a flagged fd the table lacks is DEAD, and a
/// later fcntl on it is EBADF — exactly the kernel's answer.
fn fd_table_purge(fd: c_int) {
    if let Some(m) = FD_TABLE.lock().unwrap().as_mut() {
        m.remove(&fd);
    }
}

/// Translate a TebakoCDirent into the native `struct dirent` (name
/// NUL-terminated, d_type, d_namlen/d_reclen per platform, nonzero d_ino —
/// some consumers skip zero-inode entries).
fn fill_dirent(slot: &mut libc::dirent, entry: &TebakoCDirent) {
    // SAFETY: a zeroed struct dirent is valid; fields are filled below.
    *slot = unsafe { std::mem::zeroed() };
    let name_end = entry
        .d_name
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(entry.d_name.len());
    let name = &entry.d_name[..name_end];
    let len = name.len();
    let reclen = (std::mem::offset_of!(libc::dirent, d_name) + len + 1 + 7) & !7;
    #[cfg(target_os = "macos")]
    {
        slot.d_ino = 1;
        slot.d_seekoff = 0;
        slot.d_reclen = reclen as u16;
        slot.d_namlen = len as u16;
    }
    #[cfg(target_os = "linux")]
    {
        slot.d_ino = 1;
        slot.d_off = 0;
        slot.d_reclen = reclen as u16;
    }
    slot.d_type = entry.d_type;
    slot.d_name[..len].copy_from_slice(name);
    slot.d_name[len] = 0;
}

/// readdir on a memfs handle (shared by the readdir/readdir64 exports).
fn readdir_memfs(id: usize) -> *mut libc::dirent {
    match engine_call(|| route::vfs_readdir(id)) {
        Some(Ok(Some(entry))) => {
            let mut cache = DIRENT_CACHE.lock().unwrap();
            let map = cache.get_or_insert_with(HashMap::new);
            let slot = map
                .entry(id)
                // SAFETY: a zeroed struct dirent is valid (filled below).
                .or_insert_with(|| Box::new(unsafe { std::mem::zeroed() }));
            fill_dirent(slot, &entry);
            slot.as_mut() as *mut libc::dirent
        }
        // End of directory: NULL with errno untouched (glibc semantics).
        Some(Ok(None)) => std::ptr::null_mut(),
        Some(Err(e)) => {
            set_errno(e);
            std::ptr::null_mut()
        }
        // Re-entrant call during engine IO cannot happen for readdir (the
        // engine never reads host directories under the context lock in
        // the shim's RO configuration); fail safe.
        None => {
            set_errno(libc::EIO);
            std::ptr::null_mut()
        }
    }
}

// ---------------------------------------------------------------------
// The interposed functions
//
// Each one: parse the C arguments, ask the route layer, then either serve
// from the VFS, fail with the route's errno, or call the real libc
// implementation with the ORIGINAL arguments.
// ---------------------------------------------------------------------

/// Interposed `open`. Declared with a fixed third `mode` parameter.
///
/// ABI note (proven against Temurin 21's NIO opens): on Darwin arm64
/// VARIADIC arguments are passed ON THE STACK (the first variadic slot
/// at [sp, 0]), not in the next register — a fixed-parameter shim reads
/// garbage for `mode` there (file creations landed mode 0000). The
/// trampoline below hoists the stack-passed mode into the register
/// before the Rust body runs. x86_64 Darwin and Linux pass it in the
/// register, so the fixed declaration is correct there.
#[cfg_attr(target_os = "linux", no_mangle)]
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
pub unsafe extern "C" fn open(path: *const c_char, flags: c_int, mode: c_int) -> c_int {
    open_impl(path, flags, mode)
}

/// The Rust body of the open shim (entry point per ABI, see above).
#[no_mangle]
pub unsafe extern "C" fn open_impl(path: *const c_char, flags: c_int, mode: c_int) -> c_int {
    boot_arm!(plat::raw_open, (path, flags, mode));
    if std::env::var_os("TEBAKO_DEBUG_TFS").is_some() {
        eprintln!("[preload] open flags={flags:#o} mode={mode:#o}");
    }
    let Some(p) = (unsafe { c_path(path) }) else {
        // SAFETY: forwarding the original arguments.
        return unsafe { plat::real_open()(path, flags, mode) };
    };
    match engine_call(|| route::vfs_open(p, flags)) {
        Some(PathRoute::Vfs(fd)) => {
            fd_table_note(fd, flags & libc::O_CLOEXEC != 0);
            fd
        }
        Some(PathRoute::Denied(e)) => {
            set_errno(e);
            -1
        }
        Some(PathRoute::Host) | None => {
            // SAFETY: forwarding the original arguments to the real open.
            unsafe { plat::real_open()(path, flags, mode) }
        }
    }
}

/// Interposed `openat` (see `open` for the ABI note).
#[cfg_attr(target_os = "linux", no_mangle)]
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
pub unsafe extern "C" fn openat(
    dirfd: c_int,
    path: *const c_char,
    flags: c_int,
    mode: c_int,
) -> c_int {
    openat_impl(dirfd, path, flags, mode)
}

/// The Rust body of the openat shim (entry point per ABI, see above).
#[no_mangle]
pub unsafe extern "C" fn openat_impl(
    dirfd: c_int,
    path: *const c_char,
    flags: c_int,
    mode: c_int,
) -> c_int {
    boot_arm!(plat::raw_openat, (dirfd, path, flags, mode));
    if std::env::var_os("TEBAKO_DEBUG_TFS").is_some() {
        eprintln!("[preload] openat flags={flags:#o} mode={mode:#o}");
    }
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_openat()(dirfd, path, flags, mode) };
    };
    let routed = match route::resolve_at_strict(dirfd, p, at_base(dirfd, p)) {
        Ok(route::AtRoute::Routed(rp)) => rp,
        Ok(route::AtRoute::Real) => {
            return unsafe { plat::real_openat()(dirfd, path, flags, mode) };
        }
        Err(e) => {
            set_errno(e);
            return -1;
        }
    };
    match engine_call(|| route::vfs_open(&routed, flags)) {
        Some(PathRoute::Vfs(fd)) => {
            fd_table_note(fd, flags & libc::O_CLOEXEC != 0);
            fd
        }
        Some(PathRoute::Denied(e)) => {
            set_errno(e);
            -1
        }
        Some(PathRoute::Host) | None => unsafe { plat::real_openat()(dirfd, path, flags, mode) },
    }
}

/// Shared body of stat/lstat.
///
/// `route` is the engine call for the flavour: [`route::vfs_stat`] follows
/// symlink hops (POSIX stat), [`route::vfs_lstat`] does not (POSIX lstat).
///
/// # Safety
/// `orig`/`st` follow the intercepted-call contract; `real` is the
/// platform's original implementation.
unsafe fn stat_via(
    p: Option<&str>,
    orig: *const c_char,
    st: *mut libc::stat,
    route_fn: impl FnOnce(&str) -> PathRoute<RawStat>,
    real: impl FnOnce(*const c_char, *mut libc::stat) -> c_int,
) -> c_int {
    let Some(p) = p else {
        return real(orig, st);
    };
    if st.is_null() {
        return real(orig, st);
    }
    match engine_call(|| route_fn(p)) {
        // SAFETY: st is a valid struct stat pointer per the call contract.
        Some(PathRoute::Vfs(raw)) => {
            // tebako#1057: a dlmap-tree spelling whose copy is on the
            // host answers the copy's own stat — the memfs RawStat has
            // no dev/ino and fill_stat zeroes the pair, and a zeroed
            // pair breaks every consumer whose walk keys on (st_dev,
            // st_ino): a spawned child handed a `chdir` into an in-image
            // directory spins in libc's getcwd fallback walk at 100%
            // (the metanorma html-xml check's 1200s timeouts on macOS).
            // The probe must go through `real` — an existence check via
            // the interposed surface (Path::exists → stat) re-enters
            // this function and overflows the stack on Linux, where the
            // exported symbol shadows libc's process-wide. The image
            // entry remains the answer for a tail whose copy never
            // landed.
            if is_dlmap_tree(p) && real(orig, st) == 0 {
                return 0;
            }
            match unsafe { fill_stat(&raw) } {
                Ok(s) => {
                    unsafe { *st = s };
                    0
                }
                Err(e) => {
                    set_errno(e);
                    -1
                }
            }
        }
        Some(PathRoute::Denied(e)) => {
            set_errno(e);
            -1
        }
        Some(PathRoute::Host) | None => real(orig, st),
    }
}

/// A path inside the extraction tree: the per-process `tebako-dl-<hex>`
/// leaf or the persistent `tebako-dlcache/<image-key>` tier (mirrors the
/// engine's own markers — tfs::context's is_dlmap_marker +
/// DLCACHE_MARKER).
fn is_dlmap_tree(path: &str) -> bool {
    path.split('/').any(|component| {
        component == "tebako-dlcache"
            || component
                .strip_prefix("tebako-dl-")
                .is_some_and(|hex| !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()))
    })
}

/// Interposed `stat`.
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn stat(path: *const c_char, st: *mut libc::stat) -> c_int {
    boot_arm!(plat::raw_stat, (path, st));
    unsafe {
        stat_via(c_path(path), path, st, route::vfs_stat, |o, s| {
            plat::real_stat()(o, s)
        })
    }
}

/// Interposed `lstat`: the entry itself, links never followed.
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn lstat(path: *const c_char, st: *mut libc::stat) -> c_int {
    boot_arm!(plat::raw_lstat, (path, st));
    unsafe {
        stat_via(c_path(path), path, st, route::vfs_lstat, |o, s| {
            plat::real_lstat()(o, s)
        })
    }
}

/// Shared body of readlink/readlinkat (spec 11 §9): the stored target,
/// never followed. The engine's answer is copied out; a buffer shorter
/// than the target truncates, exactly as POSIX readlink(2) specifies.
///
/// # Safety
/// `orig`/`buf`/`size` follow the intercepted-call contract.
unsafe fn readlink_via(
    p: Option<&str>,
    orig: *const c_char,
    buf: *mut c_char,
    size: libc::size_t,
    real: impl FnOnce(*const c_char, *mut c_char, libc::size_t) -> libc::ssize_t,
) -> libc::ssize_t {
    let Some(p) = p else {
        return real(orig, buf, size);
    };
    if buf.is_null() || size == 0 {
        return real(orig, buf, size);
    }
    match engine_call(|| route::vfs_readlink(p)) {
        Some(PathRoute::Vfs(target)) => {
            let bytes = target.as_bytes();
            let n = bytes.len().min(size);
            // SAFETY: buf holds `size` writable bytes and n <= size.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf.cast::<u8>(), n) };
            n as libc::ssize_t
        }
        Some(PathRoute::Denied(e)) => {
            set_errno(e);
            -1
        }
        Some(PathRoute::Host) | None => real(orig, buf, size),
    }
}

/// Interposed `readlink`.
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn readlink(
    path: *const c_char,
    buf: *mut c_char,
    size: libc::size_t,
) -> libc::ssize_t {
    boot_arm!(plat::raw_readlink, (path, buf, size));
    unsafe {
        readlink_via(c_path(path), path, buf, size, |o, b, n| {
            plat::real_readlink()(o, b, n)
        })
    }
}

/// Interposed `readlinkat` (linux only — no such libc symbol exists on
/// macOS, so there is nothing to interpose there). tebako#1247: bun
/// imports the *at spelling — its only call today is the host's
/// `/proc/self/exe`, but a VFS path resolved through it would escape
/// the interposition entirely. The (dirfd, path) pair resolves through
/// the *at-family gate exactly like `faccessat`, and the routed path
/// answers through `readlink`'s stored-target body; a pass-through
/// hands the ORIGINAL (dirfd, path) pair to libc verbatim.
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn readlinkat(
    dirfd: c_int,
    path: *const c_char,
    buf: *mut c_char,
    size: libc::size_t,
) -> libc::ssize_t {
    boot_arm!(plat::raw_readlinkat, (dirfd, path, buf, size));
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_readlinkat()(dirfd, path, buf, size) };
    };
    let routed = match route::resolve_at_strict(dirfd, p, at_base(dirfd, p)) {
        Ok(route::AtRoute::Routed(rp)) => rp,
        Ok(route::AtRoute::Real) => {
            return unsafe { plat::real_readlinkat()(dirfd, path, buf, size) };
        }
        Err(e) => {
            set_errno(e);
            return -1;
        }
    };
    unsafe {
        readlink_via(Some(routed.as_str()), path, buf, size, |o, b, n| {
            plat::real_readlinkat()(dirfd, o, b, n)
        })
    }
}

/// Interposed `fstat` (fd-flag dispatch, no path).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn fstat(fd: c_int, st: *mut libc::stat) -> c_int {
    boot_arm!(plat::raw_fstat, (fd, st));
    if route::is_memfs_fd(fd) {
        if st.is_null() {
            set_errno(libc::EFAULT);
            return -1;
        }
        return match engine_call(|| route::vfs_fstat(fd)) {
            // SAFETY: st is valid per the call contract.
            Some(Ok(raw)) => match unsafe { fill_stat(&raw) } {
                Ok(s) => {
                    unsafe { *st = s };
                    0
                }
                Err(e) => {
                    set_errno(e);
                    -1
                }
            },
            Some(Err(e)) => {
                set_errno(e);
                -1
            }
            None => {
                set_errno(libc::EIO);
                -1
            }
        };
    }
    unsafe { plat::real_fstat()(fd, st) }
}

/// Interposed `access`.
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn access(path: *const c_char, mode: c_int) -> c_int {
    boot_arm!(plat::raw_access, (path, mode));
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_access()(path, mode) };
    };
    match engine_call(|| route::vfs_access(p, mode)) {
        Some(PathRoute::Vfs(())) => 0,
        Some(PathRoute::Denied(e)) => {
            set_errno(e);
            -1
        }
        Some(PathRoute::Host) | None => unsafe { plat::real_access()(path, mode) },
    }
}

/// Interposed `faccessat`. The `flags` bits (AT_SYMLINK_NOFOLLOW,
/// AT_EACCESS) only refine the real call — the VFS answer is the same
/// (no symlink duality; effective == real ids in the delivery model).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn faccessat(
    dirfd: c_int,
    path: *const c_char,
    mode: c_int,
    flags: c_int,
) -> c_int {
    boot_arm!(if flags == 0; plat::raw_faccessat, (dirfd, path, mode));
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_faccessat()(dirfd, path, mode, flags) };
    };
    let routed = match route::resolve_at_strict(dirfd, p, at_base(dirfd, p)) {
        Ok(route::AtRoute::Routed(rp)) => rp,
        Ok(route::AtRoute::Real) => {
            return unsafe { plat::real_faccessat()(dirfd, path, mode, flags) };
        }
        Err(e) => {
            set_errno(e);
            return -1;
        }
    };
    match engine_call(|| route::vfs_access(&routed, mode)) {
        Some(PathRoute::Vfs(())) => 0,
        Some(PathRoute::Denied(e)) => {
            set_errno(e);
            -1
        }
        Some(PathRoute::Host) | None => unsafe { plat::real_faccessat()(dirfd, path, mode, flags) },
    }
}

/// Interposed `opendir`. Memfs handles are the engine's small-integer ids
/// cast to `DIR *` (host `DIR *` values are heap pointers — never small
/// integers, so the registry-membership test cannot confuse them).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn opendir(path: *const c_char) -> *mut libc::DIR {
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_opendir()(path) };
    };
    match engine_call(|| route::vfs_opendir(p)) {
        Some(PathRoute::Vfs(id)) => id as *mut libc::DIR,
        Some(PathRoute::Denied(e)) => {
            set_errno(e);
            std::ptr::null_mut()
        }
        Some(PathRoute::Host) | None => unsafe { plat::real_opendir()(path) },
    }
}

/// Interposed `readdir`.
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn readdir(dirp: *mut libc::DIR) -> *mut libc::dirent {
    if !dirp.is_null() && engine_call(|| route::dir_is_embedded(dirp as usize)) == Some(true) {
        return readdir_memfs(dirp as usize);
    }
    unsafe { plat::real_readdir()(dirp) }
}

/// Interposed `dirfd` (roadmap 39): a memfs stream has NO host fd behind
/// it — the POSIX-honest answer is -1/ENOTSUP ("the implementation does
/// not support the association of a file descriptor with a directory").
/// Consumers that probe the fd degrade gracefully (Rust's read_dir calls
/// dirfd in its drop path before closedir); the stream itself keeps
/// working through the interposed readdir family. Host streams pass
/// through.
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn dirfd(dirp: *mut libc::DIR) -> c_int {
    if !dirp.is_null() && engine_call(|| route::dir_is_embedded(dirp as usize)) == Some(true) {
        set_errno(libc::ENOTSUP);
        return -1;
    }
    unsafe { plat::real_dirfd()(dirp) }
}

/// Linux: `readdir64` (glibc's LFS alias; same layout on 64-bit).
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn readdir64(dirp: *mut libc::DIR) -> *mut libc::dirent {
    if !dirp.is_null() && engine_call(|| route::dir_is_embedded(dirp as usize)) == Some(true) {
        return readdir_memfs(dirp as usize);
    }
    unsafe { plat::real_readdir64()(dirp) }
}

/// Interposed `closedir`.
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn closedir(dirp: *mut libc::DIR) -> c_int {
    if !dirp.is_null() && engine_call(|| route::dir_is_embedded(dirp as usize)) == Some(true) {
        if let Some(m) = DIRENT_CACHE.lock().unwrap().as_mut() {
            m.remove(&(dirp as usize));
        }
        return match engine_call(|| route::vfs_closedir(dirp as usize)) {
            Some(Ok(())) => 0,
            Some(Err(e)) => {
                set_errno(e);
                -1
            }
            None => {
                set_errno(libc::EIO);
                -1
            }
        };
    }
    unsafe { plat::real_closedir()(dirp) }
}

/// Interposed `read` (fd-flag dispatch).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn read(fd: c_int, buf: *mut c_void, nbyte: usize) -> libc::ssize_t {
    boot_arm!(plat::raw_read, (fd, buf, nbyte));
    if route::is_memfs_fd(fd) {
        if buf.is_null() && nbyte > 0 {
            set_errno(libc::EFAULT);
            return -1;
        }
        // SAFETY: caller guarantees buf/nbyte per the read contract;
        // empty when buf is NULL.
        let slice = unsafe {
            if buf.is_null() {
                &mut []
            } else {
                std::slice::from_raw_parts_mut(buf.cast::<u8>(), nbyte)
            }
        };
        return match engine_call(|| route::vfs_read(fd, slice)) {
            Some(Ok(n)) => n as libc::ssize_t,
            Some(Err(e)) => {
                set_errno(e);
                -1
            }
            None => {
                set_errno(libc::EIO);
                -1
            }
        };
    }
    unsafe { plat::real_read()(fd, buf, nbyte) }
}

/// Linux: `__read_chk` (the _FORTIFY_SOURCE=2 read wrapper). The check
/// wrapper lives inside libc and calls the syscall stub directly, so an
/// interposed `read` never sees a fortified caller — the debian/temurin
/// JDK's libjli imports this exact symbol for the jar END-record read
/// (spec 22 class E). The fortify contract: a request larger than the
/// compiler-known buffer aborts, otherwise it is a plain read.
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn __read_chk(
    fd: c_int,
    buf: *mut c_void,
    nbyte: usize,
    buflen: usize,
) -> libc::ssize_t {
    // The early arm keeps the fortify contract: the raw arm aborts
    // (SIGABRT) on an overflow request, matching __chk_fail's never-
    // return — glibc's own diagnostic print is cosmetic.
    boot_arm!(plat::raw___read_chk, (fd, buf, nbyte, buflen));
    if !route::is_memfs_fd(fd) {
        return unsafe { plat::real___read_chk()(fd, buf, nbyte, buflen) };
    }
    if nbyte > buflen {
        // glibc's __read_chk calls __chk_fail here; it never returns.
        unsafe { plat::real___chk_fail()() }
    }
    unsafe { read(fd, buf, nbyte) }
}

/// Interposed `pread` (fd position untouched).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn pread(
    fd: c_int,
    buf: *mut c_void,
    nbyte: usize,
    offset: libc::off_t,
) -> libc::ssize_t {
    boot_arm!(plat::raw_pread, (fd, buf, nbyte, offset));
    if route::is_memfs_fd(fd) {
        if buf.is_null() && nbyte > 0 {
            set_errno(libc::EFAULT);
            return -1;
        }
        // SAFETY: as in `read`.
        let slice = unsafe {
            if buf.is_null() {
                &mut []
            } else {
                std::slice::from_raw_parts_mut(buf.cast::<u8>(), nbyte)
            }
        };
        return match engine_call(|| route::vfs_pread(fd, slice, offset)) {
            Some(Ok(n)) => n as libc::ssize_t,
            Some(Err(e)) => {
                set_errno(e);
                -1
            }
            None => {
                set_errno(libc::EIO);
                -1
            }
        };
    }
    unsafe { plat::real_pread()(fd, buf, nbyte, offset) }
}

/// Interposed `lseek` (additive to the spec 07 §8 surface list: stdio
/// fseek on a memfs fd must stay on the VFS).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn lseek(fd: c_int, offset: libc::off_t, whence: c_int) -> libc::off_t {
    boot_arm!(plat::raw_lseek, (fd, offset, whence));
    if route::is_memfs_fd(fd) {
        return match engine_call(|| route::vfs_lseek(fd, offset, whence)) {
            Some(Ok(pos)) => pos,
            Some(Err(e)) => {
                set_errno(e);
                -1
            }
            None => {
                set_errno(libc::EIO);
                -1
            }
        };
    }
    unsafe { plat::real_lseek()(fd, offset, whence) }
}

// ---------------------------------------------------------------------
// The LFS *64 family (linux) — Rust std and _FILE_OFFSET_BITS=64 builds
// call the 64 variants directly (open64/stat64/fstat64/…), which are
// DISTINCT exported glibc symbols from the plain names. Same layouts,
// same routing — each delegates to its plain-name body.
// ---------------------------------------------------------------------

/// Linux: `open64` (the LFS alias of `open`).
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn open64(path: *const c_char, flags: c_int, mode: c_int) -> c_int {
    unsafe { open(path, flags, mode) }
}

/// Linux: `openat64` (the LFS alias of `openat`). glibc's fcntl.h
/// redirects `openat` to this DISTINCT symbol under `_FILE_OFFSET_BITS=64`
/// — Rust std's dir-walk openat callers bind it directly (the 0.16.6
/// linux-gnu runtime exe imports it — tebako#439). Same layout, same
/// routing: delegate to the plain-name body, exactly like `open64`.
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn openat64(
    dirfd: c_int,
    path: *const c_char,
    flags: c_int,
    mode: c_int,
) -> c_int {
    unsafe { openat(dirfd, path, flags, mode) }
}

/// Linux: `__openat_2` — the `_FORTIFY_SOURCE=2` three-argument `openat`.
/// The check happens at COMPILE time (glibc's bits/fcntl2.h rejects
/// O_CREAT/O_TMPFILE without a mode there); the runtime symbol IS plain
/// openat, so the shim delegates exactly like the LFS aliases — the
/// `__read_chk` precedent: the fortify entry is a DISTINCT exported symbol
/// that an interposed plain name never sees (the 0.16.6 runtime's vendored
/// C++ imports it — tebako#439).
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn __openat_2(dirfd: c_int, path: *const c_char, flags: c_int) -> c_int {
    // The fortify contract guarantees flags carry no O_CREAT/O_TMPFILE
    // (compile-time rejection), so the openat body's mode is unused.
    unsafe { openat(dirfd, path, flags, 0) }
}

/// Linux: `stat64` (the LFS alias of `stat`).
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn stat64(path: *const c_char, st: *mut libc::stat) -> c_int {
    boot_arm!(plat::raw_stat, (path, st));
    unsafe {
        stat_via(c_path(path), path, st, route::vfs_stat, |o, s| {
            plat::real_stat64()(o, s)
        })
    }
}

/// Linux: `lstat64` (the LFS alias of `lstat`).
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn lstat64(path: *const c_char, st: *mut libc::stat) -> c_int {
    boot_arm!(plat::raw_lstat, (path, st));
    unsafe {
        stat_via(c_path(path), path, st, route::vfs_lstat, |o, s| {
            plat::real_lstat64()(o, s)
        })
    }
}

/// Linux: `fstat64` (the LFS alias of `fstat`).
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn fstat64(fd: c_int, st: *mut libc::stat) -> c_int {
    boot_arm!(plat::raw_fstat, (fd, st));
    if route::is_memfs_fd(fd) {
        if st.is_null() {
            set_errno(libc::EFAULT);
            return -1;
        }
        return match engine_call(|| route::vfs_fstat(fd)) {
            // SAFETY: st is valid per the call contract.
            Some(Ok(raw)) => match unsafe { fill_stat(&raw) } {
                Ok(s) => {
                    unsafe { *st = s };
                    0
                }
                Err(e) => {
                    set_errno(e);
                    -1
                }
            },
            Some(Err(e)) => {
                set_errno(e);
                -1
            }
            None => {
                set_errno(libc::EIO);
                -1
            }
        };
    }
    unsafe { plat::real_fstat64()(fd, st) }
}

/// Linux: `pread64` (the LFS alias of `pread`).
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn pread64(
    fd: c_int,
    buf: *mut c_void,
    nbyte: usize,
    offset: libc::off_t,
) -> libc::ssize_t {
    unsafe { pread(fd, buf, nbyte, offset) }
}

/// Linux: `lseek64` (the LFS alias of `lseek`). The JDK launcher maps
/// `JLI_Lseek` to `lseek64` on glibc builds (spec 22 class E) — an
/// un-interposed `lseek64` on a flagged memfs fd is an immediate EBADF,
/// which is exactly how the launcher's zip END-record probe failed before
/// this alias existed ("Invalid or corrupt jarfile").
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn lseek64(fd: c_int, offset: libc::off_t, whence: c_int) -> libc::off_t {
    unsafe { lseek(fd, offset, whence) }
}

// ---------------------------------------------------------------------
// mmap / mmap64 (POSIX) — the JDK's libzip mmaps a jar's central
// directory at open (`USE_MMAP` is unconditional, `ZIP_Put_In_Cache`
// passes `usemmap=TRUE`). A flagged memfs fd reaching the real mmap is
// an immediate EBADF → MAP_FAILED, and libzip treats that as a hard
// open failure. Two tiers serve it (spec 20 + spec 07 §8):
//
// 1. The POSIX map tier (spec 20 §10.3): when the image carries a
//    page-aligned extent for the file's range, mmap the ARCHIVE FILE
//    directly — zero copy, the image's pages are the mapping's pages.
// 2. The materialize tier (fallback, named): a private anonymous
//    mapping pre-filled from the VFS. Every "no extent here" answer
//    (no index, compressed/inlined content, a COW overlay copy, a
//    union mount, an unaligned offset) lands here, never a broken
//    mapping.
//
// The consumer (the CEN scan, python's mmap module, git's pack
// windows) only reads. `munmap` needs no interpose: both tiers produce
// real kernel mappings (anonymous or file-backed).
// ---------------------------------------------------------------------

/// Try the POSIX map tier for a memfs fd (spec 20 §10.3): map the image
/// file directly when the engine reports a page-aligned extent covering
/// the requested range. `None` = the named fallback to the anonymous
/// fill (the caller keeps its read-and-fill).
#[cfg(unix)]
unsafe fn try_map_image_extent(
    addr: *mut c_void,
    len: usize,
    prot: c_int,
    flags: c_int,
    fd: c_int,
    offset: libc::off_t,
) -> Option<*mut c_void> {
    // mmap(2) requires a page-aligned file offset; an unaligned request
    // is the kernel's EINVAL to answer (never a silent alias).
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as libc::off_t;
    if page <= 0 || offset % page != 0 || len == 0 {
        return None;
    }
    let extent = match engine_call(|| route::vfs_map_extent(fd, offset as u64, len as u64))? {
        Ok(extent) => extent,
        Err(_) => return None, // ENOTSUP (or EBADF): named fallback
    };
    let path = std::ffi::CString::new(extent.archive).ok()?;
    let host = unsafe { plat::real_open()(path.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC, 0) };
    if host < 0 {
        return None;
    }
    // Forward only the mapping-kind flags: the caller's fd is read-only
    // memfs, so a writable MAP_SHARED was already refused above.
    let mflags = libc::MAP_PRIVATE
        | (flags & libc::MAP_FIXED)
        | (flags & libc::MAP_SHARED & !libc::MAP_PRIVATE);
    let p =
        unsafe { plat::real_mmap()(addr, len, prot, mflags, host, extent.offset as libc::off_t) };
    // mmap(2) keeps the file alive after the fd closes.
    unsafe { libc::close(host) };
    if p == libc::MAP_FAILED {
        return None;
    }
    Some(p)
}

/// Shared body of the POSIX mmap/mmap64 shims.
#[cfg(unix)]
unsafe fn mmap_memfs_or_host(
    addr: *mut c_void,
    len: usize,
    prot: c_int,
    flags: c_int,
    fd: c_int,
    offset: libc::off_t,
) -> *mut c_void {
    // MAP_ANONYMOUS and negative fds are never memfs: fd -1 (the
    // conventional anonymous companion) has every bit set, TEBAKO_FD_FLAG
    // included, so the bare bit test lies exactly as it does for AT_FDCWD
    // (route::resolve_at_strict's discipline). The JVM's very first
    // PaX-check mmap is anonymous and died here. The passthrough itself
    // never resolves a libc symbol: `real_mmap` answers through the raw
    // syscall on linux (sys/linux.rs) and the interpose tuple's replacee
    // on macOS, so a call landing here mid-allocator-init (jemalloc's
    // arena-base pages_map, tebako#527) cannot re-enter the allocator
    // through dlsym.
    if fd < 0 || flags & libc::MAP_ANONYMOUS != 0 || !route::is_memfs_fd(fd) {
        return unsafe { plat::real_mmap()(addr, len, prot, flags, fd, offset) };
    }
    // A MAP_SHARED writable mapping would promise persistence the
    // read-only memfs cannot honor; mmap(2) answers EACCES for exactly
    // that against a read-only fd.
    if flags & libc::MAP_SHARED != 0 && prot & libc::PROT_WRITE != 0 {
        set_errno(libc::EACCES);
        return libc::MAP_FAILED;
    }
    // Tier 1: the POSIX map tier (spec 20 §10.3) — the image file mapped
    // directly when a page-aligned extent covers the range.
    if let Some(p) = unsafe { try_map_image_extent(addr, len, prot, flags, fd, offset) } {
        return p;
    }
    // Tier 2: the anonymous sibling — same address request (MAP_FIXED
    // forwarded), private, fd -1. ALWAYS mapped writable regardless of
    // the caller's prot: the fill below stores the VFS bytes into it,
    // and a backing page created PROT_READ faults at the first fill
    // store (ubuntu-24.04 mmap-probe: SEGV addr == the fresh page, rip
    // in __memmove_avx_unaligned_erms — tebako run 31721085665). The
    // requested protection is restored by the mprotect after the fill.
    let aflags = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | (flags & libc::MAP_FIXED);
    let p = unsafe { plat::real_mmap()(addr, len, prot | libc::PROT_WRITE, aflags, -1, 0) };
    if p == libc::MAP_FAILED {
        return p;
    }
    // Fill [offset, offset+len) from the VFS. A region reaching past EOF
    // keeps the anonymous zero-fill where a real mapping would SIGBUS —
    // the documented deviation; every real consumer maps inside the file.
    let mut done = 0usize;
    while done < len {
        let slice = unsafe { std::slice::from_raw_parts_mut(p.cast::<u8>().add(done), len - done) };
        match engine_call(|| route::vfs_pread(fd, slice, offset + done as libc::off_t)) {
            Some(Ok(0)) => break, // EOF: leave the zero-fill
            Some(Ok(n)) => done += n,
            Some(Err(e)) => {
                unsafe { plat::real_munmap()(p, len) };
                set_errno(e);
                return libc::MAP_FAILED;
            }
            None => {
                unsafe { plat::real_munmap()(p, len) };
                set_errno(libc::EIO);
                return libc::MAP_FAILED;
            }
        }
    }
    // Drop the fill-time PROT_WRITE the caller did not ask for, so a
    // consumer write faults exactly as it would against a real mapping.
    if prot & libc::PROT_WRITE == 0 {
        // SAFETY: p/len name the live mapping; mprotect sets errno itself.
        if unsafe { plat::real_mprotect()(p, len, prot) } != 0 {
            unsafe { plat::real_munmap()(p, len) };
            return libc::MAP_FAILED;
        }
    }
    p
}

/// Interposed `mmap` (fd-flag dispatch). On macOS the tuple in
/// sys/macos.rs binds this body; on linux it is the exported symbol.
#[cfg(unix)]
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn mmap(
    addr: *mut c_void,
    len: usize,
    prot: c_int,
    flags: c_int,
    fd: c_int,
    offset: libc::off_t,
) -> *mut c_void {
    unsafe { mmap_memfs_or_host(addr, len, prot, flags, fd, offset) }
}

/// Linux: `mmap64` (the LFS alias of `mmap`; glibc builds of the JDK's
/// libzip call it by this name).
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn mmap64(
    addr: *mut c_void,
    len: usize,
    prot: c_int,
    flags: c_int,
    fd: c_int,
    offset: libc::off_t,
) -> *mut c_void {
    unsafe { mmap_memfs_or_host(addr, len, prot, flags, fd, offset) }
}

// ---------------------------------------------------------------------
// realpath family (spec 07 §8). glibc's realpath(3) walks the path
// with libc-INTERNAL stat/readlink aliases — invisible to LD_PRELOAD —
// so an un-interposed realpath canonicalizes a VFS path against the HOST
// root and leaks host symlink prefixes into the result (usrmerge
// `/lib -> usr/lib` turned a root-mounted payload's `/lib/…` jing jar
// into `/usr/lib/…`, which the VFS then could not serve — the JDK's
// `File.getCanonicalFile` canonicalizes every -jar/-cp classpath entry
// exactly this way: the dogfood linux-gnu ClassNotFoundException,
// 2026-09-03). The caller-side call from libjava.so rides the PLT, so
// this export DOES win for it; only libc's own internal realpath users
// stay uncovered. Semantics live in `route::vfs_realpath`: a path the
// VFS has is answered with its normalized VFS spelling; anything else
// forwards to the real call.
// ---------------------------------------------------------------------

/// The shared realpath body (macOS's `realpath$DARWIN_EXTSN` delegates
/// here; linux's `canonicalize_file_name` and `__realpath_chk` too).
///
/// # Safety
/// `path`/`resolved` follow the intercepted-call contract; a non-NULL
/// `resolved` must name a caller buffer of `PATH_MAX` bytes (the
/// realpath(3) contract).
unsafe fn realpath_impl(path: *const c_char, resolved: *mut c_char) -> *mut c_char {
    if std::env::var_os("TEBAKO_DEBUG_TFS").is_some() {
        eprintln!("[preload] realpath");
    }
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_realpath()(path, resolved) };
    };
    match engine_call(|| route::vfs_realpath(p)) {
        Some(PathRoute::Vfs(c)) => {
            let bytes = c.as_bytes_with_nul();
            if bytes.len() > libc::PATH_MAX as usize {
                set_errno(libc::ENAMETOOLONG);
                return std::ptr::null_mut();
            }
            if resolved.is_null() {
                // The glibc extension: a NULL buffer gets a malloc'd
                // result. `strdup` allocates from libc's malloc, so the
                // caller's `free(3)` is honored.
                unsafe { libc::strdup(c.as_ptr()) }
            } else {
                // SAFETY: `resolved` is the caller's PATH_MAX buffer and
                // `bytes` fits (checked above).
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        bytes.as_ptr().cast::<c_char>(),
                        resolved,
                        bytes.len(),
                    )
                };
                resolved
            }
        }
        Some(PathRoute::Denied(e)) => {
            set_errno(e);
            std::ptr::null_mut()
        }
        Some(PathRoute::Host) | None => {
            // The NULL-buffer arm must NOT ride the plain-dlsym realpath
            // on glibc: the default-version lookup can land on the
            // GLIBC_2.0 compat twin (`__old_realpath`), which EINVALs a
            // NULL buffer — Rust std's canonicalize only ever uses the
            // NULL arm, so every host canonicalize died there on
            // glibc 2.31 (the 0.16.19 boot-smoke legs, 2026-09-02).
            // canonicalize_file_name has no versioned twin and is exactly
            // the always-allocating spelling (see sys/linux.rs). The
            // reroute is glibc-SCOPED: musl has no canonicalize_file_name
            // at all (the RTLD_NEXT lookup panics — the 0.16.19 musl
            // smoke legs, same day) and no versioned-twin hazard to dodge
            // (no symbol versioning), so musl's NULL arm stays on the
            // plain realpath dlsym.
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            if resolved.is_null() {
                return unsafe { plat::real_canonicalize_file_name()(path) };
            }
            unsafe { plat::real_realpath()(path, resolved) }
        }
    }
}

/// Interposed `realpath`.
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn realpath(path: *const c_char, resolved: *mut c_char) -> *mut c_char {
    unsafe { realpath_impl(path, resolved) }
}

/// macOS: `realpath$DARWIN_EXTSN` — the extended-variant twin the SDK's
/// stdio.h routes modern builds to (same contract as `realpath`; the
/// `$DARWIN_EXTSN` difference lives in the UNIX03 legacy behavior the
/// VFS answer never had). Delegates exactly like the LFS aliases.
#[cfg(target_os = "macos")]
pub unsafe extern "C" fn realpath_darwin_extsn(
    path: *const c_char,
    resolved: *mut c_char,
) -> *mut c_char {
    unsafe { realpath_impl(path, resolved) }
}

/// Linux: `canonicalize_file_name` — the always-allocating realpath
/// spelling (glibc). Delegates; the NULL-buffer arm of `realpath_impl`
/// does the allocation.
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn canonicalize_file_name(path: *const c_char) -> *mut c_char {
    unsafe { realpath_impl(path, std::ptr::null_mut()) }
}

/// Linux: `__realpath_chk` — the `_FORTIFY_SOURCE` realpath. glibc's
/// check is runtime-only: a destination object known smaller than
/// PATH_MAX aborts; ours is the same test, then the plain body.
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn __realpath_chk(
    path: *const c_char,
    resolved: *mut c_char,
    resolvedlen: usize,
) -> *mut c_char {
    if resolvedlen < libc::PATH_MAX as usize {
        // glibc's __realpath_chk calls __chk_fail here; it never returns.
        unsafe { plat::real___chk_fail()() }
    }
    unsafe { realpath_impl(path, resolved) }
}

/// Interposed `close` (fd-flag dispatch; a memfs fd never reaches the
/// real close).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn close(fd: c_int) -> c_int {
    boot_arm!(plat::raw_close, (fd));
    unsafe { close_via(fd, || plat::real_close()(fd)) }
}

/// Interposed `close` body: a memfs fd is shim-side state (the CLOEXEC
/// table plus the engine's open-file description), everything else is
/// `real`. Shared by the `close` symbol and the `syscall` interposition —
/// libuv closes through `syscall(SYS_close)` (its no-cancellation
/// spelling), so a symbol-only interposition leaks the description and
/// hands the kernel a fake fd, which answers EBADF (tebako#935).
unsafe fn close_via(fd: c_int, real: impl FnOnce() -> c_int) -> c_int {
    if route::is_memfs_fd(fd) {
        fd_table_purge(fd);
        return match engine_call(|| route::vfs_close(fd)) {
            Some(Ok(())) => 0,
            Some(Err(e)) => {
                if std::env::var_os("TEBAKO_DEBUG_TFS").is_some() {
                    eprintln!("[preload] close fd={fd} -> errno={e}");
                }
                set_errno(e);
                -1
            }
            None => {
                set_errno(libc::EIO);
                -1
            }
        };
    }
    real()
}

/// Interposed `dup` (fd-flag dispatch; tebako#534 — libxml2's
/// xmlInputFromFd calls dup(fd) unconditionally, and every VFS fd died
/// EBADF on it). A memfs fd clones its open-file description in the
/// engine — the offset is SHARED (POSIX open-file-description
/// semantics); the clone carries FD_CLOEXEC OFF, as dup guarantees.
/// A host fd passes through untouched.
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn dup(fd: c_int) -> c_int {
    boot_arm!(plat::raw_dup, (fd));
    if !route::is_memfs_fd(fd) {
        // SAFETY: forwarding the original argument to the real dup.
        return unsafe { plat::real_dup()(fd) };
    }
    match engine_call(|| route::vfs_dup(fd, 0)) {
        Some(Ok(newfd)) => {
            fd_table_note(newfd, false);
            newfd
        }
        Some(Err(e)) => {
            set_errno(e);
            -1
        }
        None => {
            set_errno(libc::EIO);
            -1
        }
    }
}

/// Interposed `dup2` (fd-flag dispatch). A host-numbered SOURCE passes
/// through to the real dup2 untouched (the target is then the kernel's
/// business). A memfs source with a host-numbered TARGET is the
/// genuinely impossible case: the fd routing keys on the
/// `TEBAKO_FD_FLAG` bit, so a host number can never name a memfs
/// description — ENOTSUP, the named error, never EBADF-by-default
/// (spec 07 §8). A memfs-flagged target routes to the engine, which
/// atomically closes a live target (full alias/promotion semantics) and
/// rebinds the number to the source's description — the target then
/// resolves to the SAME VFS file. `dup2(a, a)` is the POSIX no-op,
/// liveness-checked by the engine (EBADF on a dead fd); FD_CLOEXEC on
/// the target is cleared by dup2 and left alone by the no-op.
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn dup2(old: c_int, new: c_int) -> c_int {
    boot_arm!(plat::raw_dup2, (old, new));
    if !route::is_memfs_fd(old) {
        // SAFETY: forwarding the original arguments to the real dup2.
        return unsafe { plat::real_dup2()(old, new) };
    }
    if !route::is_memfs_fd(new) {
        set_errno(libc::ENOTSUP);
        return -1;
    }
    match engine_call(|| route::vfs_dup2(old, new)) {
        Some(Ok(newfd)) => {
            if newfd != old {
                fd_table_purge(newfd);
                fd_table_note(newfd, false);
            }
            newfd
        }
        Some(Err(e)) => {
            set_errno(e);
            -1
        }
        None => {
            set_errno(libc::EIO);
            -1
        }
    }
}

/// Interposed `fcntl` (fd-flag dispatch). Only the descriptor commands
/// are meaningful on a memfs fd: F_GETFD/F_SETFD read/write the shim's
/// fd table; F_GETFL answers the truthful read-only status word (payload
/// images are always ro, spec 11 — O_RDONLY, never O_APPEND/O_NONBLOCK);
/// F_SETFL is an accepted no-op (a memfs read never blocks and there is
/// no kernel status word to mutate). The dup class (tebako#534) is the
/// engine's, like the dup/dup2 shims: F_DUPFD clones the open-file
/// description onto the lowest free number ≥ arg (FD_CLOEXEC OFF, per
/// POSIX), F_DUPFD_CLOEXEC does the same with FD_CLOEXEC ON — the clone
/// is a shim-managed fd carrying the same VFS target, never an
/// EBADF-by-default. Every other unrecognized command on a LIVE memfs fd
/// is EINVAL ("cmd is not valid" — the fd is open, so EBADF would lie).
/// A flagged-but-closed fd is EBADF. Host fds pass through untouched.
///
/// ABI note: fcntl is variadic like open, but its third argument is
/// COMMAND-dependent — `F_SETLKW`/`F_SETLK`/`F_GETLK`/`F_OFD_*` take a
/// `struct flock *`, the descriptor commands an `int`. The variadic slot
/// is therefore POINTER-width: the caller puts a 64-bit pointer in the
/// register (x86_64) or the [sp, 0] stack slot (Darwin arm64), and a
/// shim declaring that slot `c_int` reads only its low 32 bits —
/// `fcntl(fd, F_SETLKW, &flock)` then reached the kernel with a
/// truncated address and answered EFAULT (tebako#1376). The shim and its
/// body therefore take the slot at `libc::c_long` (pointer width on both
/// LP64 targets, `intptr_t`), forward that full-width value unchanged to
/// the real fcntl (whose own variadic read picks the width per `cmd`),
/// and narrow to `c_int` only where a descriptor command's int is the
/// semantic value (F_SETFD's flag bits, F_DUPFD's minimum).
///
/// On Darwin arm64 the third argument rides the STACK (the first variadic
/// slot at [sp, 0]), so the macOS tuple binds the trampoline
/// (sys/macos.rs), which hoists the full 64-bit slot into the
/// fixed-parameter register (`ldr x2, [sp]`, never `w2`) before the Rust
/// body runs. x86_64 Darwin and linux pass it in the register, so the
/// fixed declaration is correct there.
#[cfg_attr(target_os = "linux", no_mangle)]
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
pub unsafe extern "C" fn fcntl(fd: c_int, cmd: c_int, arg: libc::c_long) -> c_int {
    fcntl_impl(fd, cmd, arg)
}

/// The Rust body of the fcntl shim (entry point per ABI, see above).
#[no_mangle]
pub unsafe extern "C" fn fcntl_impl(fd: c_int, cmd: c_int, arg: libc::c_long) -> c_int {
    boot_arm!(plat::raw_fcntl, (fd, cmd, arg));
    if !route::is_memfs_fd(fd) {
        // SAFETY: forwarding the original arguments to the real fcntl —
        // the full-width slot, so pointer commands keep their pointer.
        return unsafe { plat::real_fcntl()(fd, cmd, arg) };
    }
    // The descriptor commands take an int (the arm64 caller may leave the
    // upper half of the slot undefined); the passthrough above is the
    // only arm that needs the pointer width.
    let arg = arg as c_int;
    let live = FD_TABLE
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|m| m.get(&fd).copied());
    let Some(cloexec) = live else {
        set_errno(libc::EBADF);
        return -1;
    };
    match cmd {
        libc::F_GETFD => {
            if cloexec {
                libc::FD_CLOEXEC
            } else {
                0
            }
        }
        libc::F_SETFD => {
            fd_table_note(fd, arg & libc::FD_CLOEXEC != 0);
            0
        }
        libc::F_GETFL => libc::O_RDONLY,
        libc::F_SETFL => 0,
        libc::F_DUPFD | libc::F_DUPFD_CLOEXEC => match engine_call(|| route::vfs_dup(fd, arg)) {
            Some(Ok(newfd)) => {
                fd_table_note(newfd, cmd == libc::F_DUPFD_CLOEXEC);
                newfd
            }
            Some(Err(e)) => {
                set_errno(e);
                -1
            }
            None => {
                set_errno(libc::EIO);
                -1
            }
        },
        _ => {
            set_errno(libc::EINVAL);
            -1
        }
    }
}

/// Linux: `fcntl64` (the LFS alias of `fcntl`). glibc's headers redirect
/// fcntl→fcntl64 whenever `_FILE_OFFSET_BITS=64` — which CPython's
/// pyconfig.h sets on every gnu build — so a gnu interpreter's PEP-446
/// cloexec probe (`get_inheritable`, Python/fileutils.c) names fcntl64,
/// never fcntl: unexported, the call bound glibc's real fcntl64 and the
/// shim's synthetic fd died EBADF at init_fs_encoding (tebako#529, the
/// python factory's gnu legs). Delegates like the other LFS aliases;
/// the descriptor-command semantics (and the early-boot raw arm) live in
/// `fcntl_impl`.
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn fcntl64(fd: c_int, cmd: c_int, arg: libc::c_long) -> c_int {
    fcntl_impl(fd, cmd, arg)
}

/// Interposed `mkdir` (write-class: memfs → EROFS, host → policy-gated).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn mkdir(path: *const c_char, mode: libc::mode_t) -> c_int {
    boot_arm!(plat::raw_mkdir, (path, mode));
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_mkdir()(path, mode) };
    };
    match engine_call(|| route::vfs_write_path(p)) {
        Some(Ok(())) | None => unsafe { plat::real_mkdir()(path, mode) },
        Some(Err(e)) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `unlink` (write-class).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn unlink(path: *const c_char) -> c_int {
    boot_arm!(plat::raw_unlink, (path));
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_unlink()(path) };
    };
    match engine_call(|| route::vfs_write_path(p)) {
        Some(Ok(())) | None => unsafe { plat::real_unlink()(path) },
        Some(Err(e)) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `rename` (write-class; both paths gated).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn rename(old: *const c_char, new: *const c_char) -> c_int {
    boot_arm!(plat::raw_rename, (old, new));
    let (Some(o), Some(n)) = (unsafe { c_path(old) }, unsafe { c_path(new) }) else {
        return unsafe { plat::real_rename()(old, new) };
    };
    match engine_call(|| route::vfs_rename(o, n)) {
        Some(Ok(())) | None => unsafe { plat::real_rename()(old, new) },
        Some(Err(e)) => {
            set_errno(e);
            -1
        }
    }
}

// ---------------------------------------------------------------------
// The path-mutating write-class family (tebako#1253): metadata, link,
// rmdir, truncate and the *at spellings of the already-covered write
// class. Same discipline as mkdir/unlink/rename: a mount-held path is
// EROFS, a host path is policy-gated (Rw), and the *at family resolves
// its dirfd pair exactly like openat/faccessat (AT_FDCWD is NOT a memfs
// fd — the resolve_at_strict discipline). A memfs descriptor on the
// fd-class symbols (fchmod/fchown/ftruncate/futimens) is EROFS: the
// images are read-only.
// ---------------------------------------------------------------------

/// The write-class gate for one path: `Ok(())` reaches libc (host path
/// allowed, or no engine answer — pre-boot, fork child, re-entrant);
/// `Err(e)` is the errno the shim reports.
fn write_gate(p: &str) -> Result<(), i32> {
    match engine_call(|| route::vfs_write_path(p)) {
        Some(Ok(())) | None => Ok(()),
        Some(Err(e)) => Err(e),
    }
}

/// The write-class gate for an *at `(dirfd, path)` pair. `AtRoute::Real`
/// (unknown negative dirfd) passes through untouched — the kernel
/// answers EBADF.
fn write_gate_at(dirfd: c_int, p: &str) -> Result<(), i32> {
    match route::resolve_at_strict(dirfd, p, at_base(dirfd, p))? {
        route::AtRoute::Real => Ok(()),
        route::AtRoute::Routed(rp) => write_gate(&rp),
    }
}

/// The fd-class write gate: a memfs descriptor is a read-only image
/// file (EROFS); a host descriptor passes through.
fn write_gate_fd(fd: c_int) -> Result<(), i32> {
    if route::is_memfs_fd(fd) {
        Err(libc::EROFS)
    } else {
        Ok(())
    }
}

/// Interposed `chmod` (write-class).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn chmod(path: *const c_char, mode: libc::mode_t) -> c_int {
    boot_arm!(plat::raw_chmod, (path, mode));
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_chmod()(path, mode) };
    };
    match write_gate(p) {
        Ok(()) => unsafe { plat::real_chmod()(path, mode) },
        Err(e) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `chown` (write-class).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn chown(
    path: *const c_char,
    owner: libc::uid_t,
    group: libc::gid_t,
) -> c_int {
    boot_arm!(plat::raw_chown, (path, owner, group));
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_chown()(path, owner, group) };
    };
    match write_gate(p) {
        Ok(()) => unsafe { plat::real_chown()(path, owner, group) },
        Err(e) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `lchown` (write-class; the entry itself, never followed).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn lchown(
    path: *const c_char,
    owner: libc::uid_t,
    group: libc::gid_t,
) -> c_int {
    boot_arm!(plat::raw_lchown, (path, owner, group));
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_lchown()(path, owner, group) };
    };
    match write_gate(p) {
        Ok(()) => unsafe { plat::real_lchown()(path, owner, group) },
        Err(e) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `fchmod` (fd-class write).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn fchmod(fd: c_int, mode: libc::mode_t) -> c_int {
    boot_arm!(plat::raw_fchmod, (fd, mode));
    match write_gate_fd(fd) {
        Ok(()) => unsafe { plat::real_fchmod()(fd, mode) },
        Err(e) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `fchown` (fd-class write).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn fchown(fd: c_int, owner: libc::uid_t, group: libc::gid_t) -> c_int {
    boot_arm!(plat::raw_fchown, (fd, owner, group));
    match write_gate_fd(fd) {
        Ok(()) => unsafe { plat::real_fchown()(fd, owner, group) },
        Err(e) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `fchmodat` (write-class *at).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn fchmodat(
    dirfd: c_int,
    path: *const c_char,
    mode: libc::mode_t,
    flags: c_int,
) -> c_int {
    boot_arm!(plat::raw_fchmodat, (dirfd, path, mode, flags));
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_fchmodat()(dirfd, path, mode, flags) };
    };
    match write_gate_at(dirfd, p) {
        Ok(()) => unsafe { plat::real_fchmodat()(dirfd, path, mode, flags) },
        Err(e) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `fchownat` (write-class *at).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn fchownat(
    dirfd: c_int,
    path: *const c_char,
    owner: libc::uid_t,
    group: libc::gid_t,
    flags: c_int,
) -> c_int {
    boot_arm!(plat::raw_fchownat, (dirfd, path, owner, group, flags));
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_fchownat()(dirfd, path, owner, group, flags) };
    };
    match write_gate_at(dirfd, p) {
        Ok(()) => unsafe { plat::real_fchownat()(dirfd, path, owner, group, flags) },
        Err(e) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `rmdir` (write-class).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn rmdir(path: *const c_char) -> c_int {
    boot_arm!(plat::raw_rmdir, (path));
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_rmdir()(path) };
    };
    match write_gate(p) {
        Ok(()) => unsafe { plat::real_rmdir()(path) },
        Err(e) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `truncate` (write-class).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn truncate(path: *const c_char, length: libc::off_t) -> c_int {
    boot_arm!(plat::raw_truncate, (path, length));
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_truncate()(path, length) };
    };
    match write_gate(p) {
        Ok(()) => unsafe { plat::real_truncate()(path, length) },
        Err(e) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `ftruncate` (fd-class write).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn ftruncate(fd: c_int, length: libc::off_t) -> c_int {
    boot_arm!(plat::raw_ftruncate, (fd, length));
    match write_gate_fd(fd) {
        Ok(()) => unsafe { plat::real_ftruncate()(fd, length) },
        Err(e) => {
            set_errno(e);
            -1
        }
    }
}

/// Linux: `ftruncate64` (the LFS alias of `ftruncate`).
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn ftruncate64(fd: c_int, length: libc::off_t) -> c_int {
    unsafe { ftruncate(fd, length) }
}

/// Linux: `truncate64` (the LFS alias of `truncate`).
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn truncate64(path: *const c_char, length: libc::off_t) -> c_int {
    unsafe { truncate(path, length) }
}

/// Interposed `utimes` (write-class; times are `struct timeval[2]` on
/// every platform, converted to the kernel's timespec by the raw arm).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn utimes(path: *const c_char, times: *const libc::timeval) -> c_int {
    boot_arm!(plat::raw_utimes, (path, times));
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_utimes()(path, times) };
    };
    match write_gate(p) {
        Ok(()) => unsafe { plat::real_utimes()(path, times) },
        Err(e) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `futimens` (fd-class write).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn futimens(fd: c_int, times: *const libc::timespec) -> c_int {
    boot_arm!(plat::raw_futimens, (fd, times));
    match write_gate_fd(fd) {
        Ok(()) => unsafe { plat::real_futimens()(fd, times) },
        Err(e) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `utimensat` (write-class *at; a NULL path is the fd form
/// POSIX shares with futimens).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn utimensat(
    dirfd: c_int,
    path: *const c_char,
    times: *const libc::timespec,
    flags: c_int,
) -> c_int {
    boot_arm!(plat::raw_utimensat, (dirfd, path, times, flags));
    if path.is_null() {
        return match write_gate_fd(dirfd) {
            Ok(()) => unsafe { plat::real_utimensat()(dirfd, path, times, flags) },
            Err(e) => {
                set_errno(e);
                -1
            }
        };
    }
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_utimensat()(dirfd, path, times, flags) };
    };
    match write_gate_at(dirfd, p) {
        Ok(()) => unsafe { plat::real_utimensat()(dirfd, path, times, flags) },
        Err(e) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `link` (write-class; both paths gated, like rename).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn link(old: *const c_char, new: *const c_char) -> c_int {
    boot_arm!(plat::raw_link, (old, new));
    let (Some(o), Some(n)) = (unsafe { c_path(old) }, unsafe { c_path(new) }) else {
        return unsafe { plat::real_link()(old, new) };
    };
    match write_gate(o).and_then(|_| write_gate(n)) {
        Ok(()) => unsafe { plat::real_link()(old, new) },
        Err(e) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `linkat` (write-class *at; both paths gated).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn linkat(
    olddirfd: c_int,
    old: *const c_char,
    newdirfd: c_int,
    new: *const c_char,
    flags: c_int,
) -> c_int {
    boot_arm!(plat::raw_linkat, (olddirfd, old, newdirfd, new, flags));
    let (Some(o), Some(n)) = (unsafe { c_path(old) }, unsafe { c_path(new) }) else {
        return unsafe { plat::real_linkat()(olddirfd, old, newdirfd, new, flags) };
    };
    match write_gate_at(olddirfd, o).and_then(|_| write_gate_at(newdirfd, n)) {
        Ok(()) => unsafe { plat::real_linkat()(olddirfd, old, newdirfd, new, flags) },
        Err(e) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `symlink` (write-class; the link path is gated, the target
/// is content).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn symlink(target: *const c_char, linkpath: *const c_char) -> c_int {
    boot_arm!(plat::raw_symlink, (target, linkpath));
    let Some(p) = (unsafe { c_path(linkpath) }) else {
        return unsafe { plat::real_symlink()(target, linkpath) };
    };
    match write_gate(p) {
        Ok(()) => unsafe { plat::real_symlink()(target, linkpath) },
        Err(e) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `symlinkat` (write-class *at; the link path is gated).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn symlinkat(
    target: *const c_char,
    newdirfd: c_int,
    linkpath: *const c_char,
) -> c_int {
    boot_arm!(plat::raw_symlinkat, (target, newdirfd, linkpath));
    let Some(p) = (unsafe { c_path(linkpath) }) else {
        return unsafe { plat::real_symlinkat()(target, newdirfd, linkpath) };
    };
    match write_gate_at(newdirfd, p) {
        Ok(()) => unsafe { plat::real_symlinkat()(target, newdirfd, linkpath) },
        Err(e) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `mkdirat` (write-class *at).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn mkdirat(dirfd: c_int, path: *const c_char, mode: libc::mode_t) -> c_int {
    boot_arm!(plat::raw_mkdirat, (dirfd, path, mode));
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_mkdirat()(dirfd, path, mode) };
    };
    match write_gate_at(dirfd, p) {
        Ok(()) => unsafe { plat::real_mkdirat()(dirfd, path, mode) },
        Err(e) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `renameat` (write-class *at; both path pairs gated).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn renameat(
    olddirfd: c_int,
    old: *const c_char,
    newdirfd: c_int,
    new: *const c_char,
) -> c_int {
    boot_arm!(plat::raw_renameat, (olddirfd, old, newdirfd, new));
    let (Some(o), Some(n)) = (unsafe { c_path(old) }, unsafe { c_path(new) }) else {
        return unsafe { plat::real_renameat()(olddirfd, old, newdirfd, new) };
    };
    match write_gate_at(olddirfd, o).and_then(|_| write_gate_at(newdirfd, n)) {
        Ok(()) => unsafe { plat::real_renameat()(olddirfd, old, newdirfd, new) },
        Err(e) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `unlinkat` (write-class *at; AT_REMOVEDIR is rmdir's twin
/// — the same write-class gate).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn unlinkat(dirfd: c_int, path: *const c_char, flags: c_int) -> c_int {
    boot_arm!(plat::raw_unlinkat, (dirfd, path, flags));
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_unlinkat()(dirfd, path, flags) };
    };
    match write_gate_at(dirfd, p) {
        Ok(()) => unsafe { plat::real_unlinkat()(dirfd, path, flags) },
        Err(e) => {
            set_errno(e);
            -1
        }
    }
}

/// Interposed `dlopen`: a memfs library is materialized through the
/// engine's `dlmap2file` host cache and the REAL dlopen loads that copy;
/// a host library passes through (policy-gated like any read). Failures
/// return NULL; dlerror() text is dyld/ld.so-internal and cannot be set
/// portably (errno carries the cause; documented).
///
/// Not exported from the exe shape: the runtime exe defines its own
/// class-L `dlopen` (spec 22 §2), and two strong definitions cannot
/// link. The exe shape is the file-IO family only (§3.6).
#[cfg_attr(all(target_os = "linux", not(feature = "exe-shape")), no_mangle)]
pub unsafe extern "C" fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void {
    if path.is_null() {
        return unsafe { plat::real_dlopen()(path, mode) };
    }
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_dlopen()(path, mode) };
    };
    match engine_call(|| route::vfs_dlmap(p)) {
        // SAFETY: `host` outlives the call.
        Some(PathRoute::Vfs(host)) => {
            // tebako#1083: the platform loader's async first-seen
            // assessment of a just-materialized copy is not
            // instantaneous — a dlopen inside the window fails
            // transiently and the same path loads tens of milliseconds
            // later. Retry bounded; a persistent failure reports as
            // before, only slower by the ladder.
            let mut handle = unsafe { plat::real_dlopen()(host.as_ptr(), mode) };
            let mut attempts_left = 5u32;
            let mut delay_ms = 50u64;
            while handle.is_null() && attempts_left > 0 {
                attempts_left -= 1;
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                delay_ms += 50;
                handle = unsafe { plat::real_dlopen()(host.as_ptr(), mode) };
            }
            handle
        }
        Some(PathRoute::Denied(e)) => {
            set_errno(e);
            std::ptr::null_mut()
        }
        Some(PathRoute::Host) | None => unsafe { plat::real_dlopen()(path, mode) },
    }
}

/// Interposed `fopen`: libSystem's stdio opens files through its own
/// internal syscall path (never the interposed `open` — the JVM's
/// `jvm.cfg` read proved it), so stdio consumers need their own hook.
/// The mode string decides the route (tebako#444):
///
/// - **Read-only modes** (`r` with no `+`): like dlopen, the engine
///   materializes the memfs original (`dlmap2file`, dlmap-prefix
///   redirect included) and the REAL fopen opens that copy.
/// - **Write-ish modes** (`w`/`a` bases, every `+` update form, the
///   `x`-forms — and any string glibc would EINVAL, fail-closed): the
///   spec 08 write gate, exactly like `open(O_WRONLY|O_CREAT|O_RDWR)` —
///   a memfs-HELD path is EROFS (payload images are always ro), a host
///   path is policy-gated BEFORE the real fopen touches it (deny →
///   EACCES, ro grant → EROFS, rw grant → the real fopen answers).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn fopen(path: *const c_char, mode: *const c_char) -> *mut libc::FILE {
    let (Some(p), Some(m)) = (unsafe { c_path(path) }, unsafe { c_path(mode) }) else {
        return unsafe { plat::real_fopen()(path, mode) };
    };
    if !route::fopen_mode_is_readonly(m) {
        return match engine_call(|| route::vfs_write_path(p)) {
            Some(Ok(())) | None => unsafe { plat::real_fopen()(path, mode) },
            Some(Err(e)) => {
                set_errno(e);
                std::ptr::null_mut()
            }
        };
    }
    match engine_call(|| route::vfs_fopen(p)) {
        // SAFETY: `host` outlives the call.
        Some(PathRoute::Vfs(host)) => unsafe { plat::real_fopen()(host.as_ptr(), mode) },
        Some(PathRoute::Denied(e)) => {
            set_errno(e);
            std::ptr::null_mut()
        }
        Some(PathRoute::Host) | None => unsafe { plat::real_fopen()(path, mode) },
    }
}

/// Interposed `creat` (the tebako#444 audit's adjacent-write finding):
/// `creat(path, mode)` IS `open(path, O_WRONLY|O_CREAT|O_TRUNC)` spelled
/// as its own libc symbol — glibc implements it over libc-internal open
/// aliases and libSystem as its own syscall stub, so an un-interposed
/// creat bypassed the jail's write gate on every platform. Routes
/// exactly like a write-mode `open`: a memfs-HELD path is EROFS, a host
/// path is policy-gated before the real creat runs. (Fixed two-argument
/// signature — not variadic, so no arm64 trampoline.)
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn creat(path: *const c_char, mode: c_int) -> c_int {
    boot_arm!(plat::raw_creat, (path, mode));
    let Some(p) = (unsafe { c_path(path) }) else {
        // SAFETY: forwarding the original arguments.
        return unsafe { plat::real_creat()(path, mode) };
    };
    let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC;
    match engine_call(|| route::vfs_open(p, flags)) {
        // Unreachable by construction (the engine never hands out a write
        // fd — the write gate answers EROFS first); kept for total
        // exhaustiveness, mirroring the open shim.
        Some(PathRoute::Vfs(fd)) => {
            fd_table_note(fd, false);
            fd
        }
        Some(PathRoute::Denied(e)) => {
            set_errno(e);
            -1
        }
        Some(PathRoute::Host) | None => unsafe { plat::real_creat()(path, mode) },
    }
}

/// Linux: `fopen64` (the LFS alias of `fopen`) — the tebako#439 hole.
/// libcrypto's `crypto/o_fopen.c` defines `_FILE_OFFSET_BITS=64` ITSELF
/// on linux ("aliases fopen to fopen64"), so `openssl_fopen` — every
/// `BIO_new_file` / `X509_LOOKUP_load_file` (ruby's
/// `X509::Store#add_file`/`set_default_paths`), `RAND_load_file`,
/// config read — binds `fopen64`, never `fopen` (the 0.16.6 linux-gnu
/// runtime exe: `openssl_fopen` is a tail-call to `fopen64@plt`; FLAC
/// and libstdc++'s `__basic_file::open` bind it too). Same layout, same
/// routing: delegate to the plain-name body (the `open64` precedent).
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn fopen64(path: *const c_char, mode: *const c_char) -> *mut libc::FILE {
    unsafe { fopen(path, mode) }
}

/// macOS's `fopen$DARWIN_EXTSN` (the extended-signature export the 64-bit
/// SDK binds) — the same body as `fopen`.
#[cfg(target_os = "macos")]
pub unsafe extern "C" fn fopen_darwin_extsn(
    path: *const c_char,
    mode: *const c_char,
) -> *mut libc::FILE {
    unsafe { fopen(path, mode) }
}

/// Shared body of the *at stat family (fstatat / fstatat64 / __fxstatat):
/// resolve the (dirfd, path) pair through the one-gate strict resolver,
/// serve memfs from the engine, pass host through with the ORIGINAL
/// arguments (`flags` only refines the real call — the VFS answer is the
/// same; no symlink duality).
///
/// # Safety
/// All pointers follow the intercepted-call contract; `real` is the
/// pass-through invoking the platform's original with its full arguments.
unsafe fn fstatat_via(
    dirfd: c_int,
    path: *const c_char,
    st: *mut libc::stat,
    real: impl FnOnce() -> c_int,
) -> c_int {
    let Some(p) = (unsafe { c_path(path) }) else {
        return real();
    };
    if st.is_null() {
        return real();
    }
    let routed = match route::resolve_at_strict(dirfd, p, at_base(dirfd, p)) {
        Ok(route::AtRoute::Routed(rp)) => rp,
        Ok(route::AtRoute::Real) => return real(),
        Err(e) => {
            set_errno(e);
            return -1;
        }
    };
    match engine_call(|| route::vfs_stat(&routed)) {
        // SAFETY: st is a valid struct stat pointer per the call contract.
        Some(PathRoute::Vfs(raw)) => match unsafe { fill_stat(&raw) } {
            Ok(s) => {
                unsafe { *st = s };
                0
            }
            Err(e) => {
                set_errno(e);
                -1
            }
        },
        Some(PathRoute::Denied(e)) => {
            set_errno(e);
            -1
        }
        Some(PathRoute::Host) | None => real(),
    }
}

/// Interposed `fstatat` (roadmap 39 — the *at family).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn fstatat(
    dirfd: c_int,
    path: *const c_char,
    st: *mut libc::stat,
    flags: c_int,
) -> c_int {
    boot_arm!(plat::raw_fstatat, (dirfd, path, st, flags));
    unsafe {
        fstatat_via(dirfd, path, st, || {
            plat::real_fstatat()(dirfd, path, st, flags)
        })
    }
}

/// Linux: `fstatat64` (the LFS alias; same layout on 64-bit).
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn fstatat64(
    dirfd: c_int,
    path: *const c_char,
    st: *mut libc::stat,
    flags: c_int,
) -> c_int {
    boot_arm!(plat::raw_fstatat, (dirfd, path, st, flags));
    unsafe {
        fstatat_via(dirfd, path, st, || {
            plat::real_fstatat64()(dirfd, path, st, flags)
        })
    }
}

/// Write one engine RawStat into a caller's `struct statx` and answer the
/// statx(2) success value. `stx_mask` names exactly the fields written.
///
/// # Safety
/// `stx` is a valid, non-null struct statx pointer per the call contract.
#[cfg(target_os = "linux")]
unsafe fn write_statx(raw: &tfs::backend::RawStat, stx: *mut statx_abi::statx) -> c_int {
    use tfs::backend::EntryType;
    #[allow(clippy::unnecessary_cast)] // identity on linux, required on macOS
    let type_bits: u32 = match raw.entry_type {
        EntryType::File => libc::S_IFREG as u32,
        EntryType::Directory => libc::S_IFDIR as u32,
        // A link in an image is a stat-able entry (spec 11 §9): node's
        // module resolution lstats its way along every path component.
        EntryType::Symlink => tfs::backend::S_IFLNK,
        EntryType::Other => {
            set_errno(libc::EINVAL);
            return -1;
        }
    };
    // SAFETY: a zeroed struct statx is valid. Field-by-field assignment:
    // statx_timestamp's padding is private (libc-version dependent).
    let mut out: statx_abi::statx = unsafe { std::mem::zeroed() };
    out.stx_mode = (type_bits | raw.perms) as u16;
    out.stx_size = raw.size as u64;
    out.stx_nlink = 1;
    out.stx_mtime.tv_sec = raw.mtime;
    out.stx_mtime.tv_nsec = 0;
    out.stx_mask = statx_abi::STATX_TYPE
        | statx_abi::STATX_MODE
        | statx_abi::STATX_NLINK
        | statx_abi::STATX_SIZE
        | statx_abi::STATX_MTIME;
    unsafe { *stx = out };
    0
}

/// Interposed `statx` body: the engine's RawStat fills the answer, or
/// `real` runs (host path, unarmed, already inside the engine). Shared by
/// the `statx` symbol and the `syscall` interposition — libuv reaches
/// statx through `syscall(2)`, where no libc symbol is involved.
#[cfg(target_os = "linux")]
unsafe fn statx_via(
    dirfd: c_int,
    path: *const c_char,
    flags: c_int,
    stx: *mut statx_abi::statx,
    real: impl FnOnce() -> c_int,
) -> c_int {
    if stx.is_null() {
        return real();
    }
    let nofollow = flags & libc::AT_SYMLINK_NOFOLLOW != 0;
    // AT_EMPTY_PATH: the FD is the subject, not a path. libuv's `fstat` is
    // exactly this call once statx is available (`statx(fd, "",
    // AT_EMPTY_PATH, …)`), so a memfs fd must answer from the engine's
    // fstat table — forwarding it would hand the kernel a fake fd and a
    // path it cannot resolve (tebako#935's second face: node's
    // `readFile` died at `fstat` before it ever read a byte).
    if flags & libc::AT_EMPTY_PATH != 0 && route::is_memfs_fd(dirfd) {
        return match engine_call(|| route::vfs_fstat(dirfd)) {
            Some(Ok(raw)) => unsafe { write_statx(&raw, stx) },
            Some(Err(e)) => {
                set_errno(e);
                -1
            }
            None => {
                set_errno(libc::EIO);
                -1
            }
        };
    }
    // AT_EMPTY_PATH with a HOST fd is the ordinary `fstat` fast path: the
    // kernel's answer is the right one, and an empty path is not a path.
    if flags & libc::AT_EMPTY_PATH != 0 {
        return real();
    }
    let Some(p) = (unsafe { c_path(path) }) else {
        return real();
    };
    let routed = match route::resolve_at_strict(dirfd, p, at_base(dirfd, p)) {
        Ok(route::AtRoute::Routed(rp)) => rp,
        Ok(route::AtRoute::Real) => return real(),
        Err(e) => {
            set_errno(e);
            return -1;
        }
    };
    let answer = engine_call(|| {
        if nofollow {
            route::vfs_lstat(&routed)
        } else {
            route::vfs_stat(&routed)
        }
    });
    match answer {
        Some(PathRoute::Vfs(raw)) => unsafe { write_statx(&raw, stx) },
        Some(PathRoute::Denied(e)) => {
            set_errno(e);
            -1
        }
        Some(PathRoute::Host) | None => real(),
    }
}

/// Linux: `statx` (roadmap 39). The engine's RawStat fills the statx
/// answer; stx_mask reports exactly the fields written. The ABI comes
/// from statx_abi (libc on glibc, the uapi mirror on musl — libc
/// 0.2.189 has no musl statx, and musl itself lacks the wrapper before
/// 1.2.4).
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn statx(
    dirfd: c_int,
    path: *const c_char,
    flags: c_int,
    mask: libc::c_uint,
    stx: *mut statx_abi::statx,
) -> c_int {
    boot_arm!(plat::raw_statx, (dirfd, path, flags, mask, stx));
    unsafe {
        statx_via(dirfd, path, flags, stx, || {
            plat::real_statx()(dirfd, path, flags, mask, stx)
        })
    }
}

/// Interposed `fstat` body: a memfs fd answers from the engine, everything
/// else from `real`. Shared by the `fstat`/`__fxstat` shims and the
/// `syscall` interposition.
#[cfg(target_os = "linux")]
unsafe fn fstat_via(fd: c_int, st: *mut libc::stat, real: impl FnOnce() -> c_int) -> c_int {
    if !route::is_memfs_fd(fd) {
        return real();
    }
    if st.is_null() {
        set_errno(libc::EFAULT);
        return -1;
    }
    match engine_call(|| route::vfs_fstat(fd)) {
        // SAFETY: st is valid per the call contract.
        Some(Ok(raw)) => match unsafe { fill_stat(&raw) } {
            Ok(s) => {
                unsafe { *st = s };
                0
            }
            Err(e) => {
                set_errno(e);
                -1
            }
        },
        Some(Err(e)) => {
            set_errno(e);
            -1
        }
        None => {
            set_errno(libc::EIO);
            -1
        }
    }
}

/// Interposed `syscall(2)` — the one interposition that catches a caller
/// which names no libc wrapper at all.
///
/// libuv (node, and every runtime built on it) stats through
/// `syscall(SYS_statx, …)` directly, a probe it caches at first use:
/// strace on a real pair shows the kernel receiving
/// `statx(AT_FDCWD, "/__tfs__", …) = -1 ENOENT` while the shim is armed and
/// its `statx` symbol never runs. Symbol interposition cannot see such a
/// call, so on Linux every `fs.stat`/`lstat`/`realpath` inside a mount
/// answered ENOENT — node's `bin/npm` (a link, so resolution stats it) was
/// unreachable while `bin/node --version` worked, which is exactly the
/// split the factory smoke reported (tebako#935).
///
/// The dispatch is deliberately narrow: the three stat-family numbers are
/// answered from the mounts when the path routes there, and every other
/// syscall — including those same three against a HOST path — is the
/// byte-identical passthrough.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
#[no_mangle]
pub unsafe extern "C" fn syscall(
    number: libc::c_long,
    arg1: usize,
    arg2: usize,
    arg3: usize,
    arg4: usize,
    arg5: usize,
    arg6: usize,
) -> libc::c_long {
    boot_arm!(
        plat::raw_syscall,
        (number, arg1, arg2, arg3, arg4, arg5, arg6)
    );
    let real = || unsafe { plat::raw_syscall(number, arg1, arg2, arg3, arg4, arg5, arg6) };
    match number {
        libc::SYS_statx => unsafe {
            statx_via(
                arg1 as c_int,
                arg2 as *const c_char,
                arg3 as c_int,
                arg5 as *mut statx_abi::statx,
                || real() as c_int,
            ) as libc::c_long
        },
        libc::SYS_newfstatat => unsafe {
            fstatat_via(
                arg1 as c_int,
                arg2 as *const c_char,
                arg3 as *mut libc::stat,
                || real() as c_int,
            ) as libc::c_long
        },
        libc::SYS_fstat => unsafe {
            fstat_via(arg1 as c_int, arg2 as *mut libc::stat, || real() as c_int) as libc::c_long
        },
        libc::SYS_close => unsafe { close_via(arg1 as c_int, || real() as c_int) as libc::c_long },
        libc::SYS_execve => unsafe {
            execve_via(
                arg1 as *const c_char,
                arg2 as *const *mut c_char,
                arg3 as *const *mut c_char,
                |_envp| real() as c_int,
            ) as libc::c_long
        },
        _ => real(),
    }
}

/// `scandir`/`scandir64` — the whole-listing API (node's `fs.readdir`
/// path). glibc implements it on its own libc-INTERNAL opendir/readdir
/// aliases, which LD_PRELOAD cannot interpose, so a VFS directory answered
/// `ENOENT` even though `opendir` itself works. The shim therefore answers
/// the call: it opens the VFS handle, copies every entry into its own
/// malloc'd `struct dirent`, and applies the caller's filter and
/// comparator exactly as scandir(3) specifies — the array and every entry
/// are the caller's to `free(3)`, one by one, which is what libuv's
/// `uv_fs_scandir` does.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
unsafe fn scandir_via(
    path: *const c_char,
    namelist: *mut *mut *mut libc::dirent,
    filter: Option<unsafe extern "C" fn(*const libc::dirent) -> c_int>,
    compar: Option<
        unsafe extern "C" fn(*const *const libc::dirent, *const *const libc::dirent) -> c_int,
    >,
    real: impl FnOnce() -> c_int,
) -> c_int {
    let Some(p) = (unsafe { c_path(path) }) else {
        return real();
    };
    if namelist.is_null() {
        return real();
    }
    let id = match engine_call(|| route::vfs_opendir(p)) {
        Some(PathRoute::Vfs(id)) => id,
        Some(PathRoute::Denied(e)) => {
            set_errno(e);
            return -1;
        }
        Some(PathRoute::Host) | None => return real(),
    };
    // Collect first: the engine's entry buffer is reused per call, and the
    // handle must be closed on EVERY exit path.
    let mut collected: Vec<tfs::context::TebakoCDirent> = Vec::new();
    let mut failure: Option<i32> = None;
    loop {
        match engine_call(|| route::vfs_readdir(id)) {
            Some(Ok(Some(entry))) => collected.push(entry),
            Some(Ok(None)) => break,
            Some(Err(e)) => {
                failure = Some(e);
                break;
            }
            None => {
                failure = Some(libc::EIO);
                break;
            }
        }
    }
    let _ = engine_call(|| route::vfs_closedir(id));
    if let Some(e) = failure {
        set_errno(e);
        return -1;
    }

    // Filter, allocate, sort — glibc's own order of operations.
    let kept: Vec<tfs::context::TebakoCDirent> = match filter {
        Some(f) => collected
            .into_iter()
            .filter(|entry| {
                let mut probe: libc::dirent = unsafe { std::mem::zeroed() };
                fill_dirent(&mut probe, entry);
                unsafe { f(&probe) != 0 }
            })
            .collect(),
        None => collected,
    };
    let count = kept.len();
    let array = unsafe {
        libc::malloc(std::mem::size_of::<*mut libc::dirent>() * count.max(1))
            as *mut *mut libc::dirent
    };
    if array.is_null() {
        set_errno(libc::ENOMEM);
        return -1;
    }
    for (index, entry) in kept.iter().enumerate() {
        let name_len = entry
            .d_name
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.d_name.len());
        let size = std::mem::size_of::<libc::dirent>() + name_len + 1;
        let slot = unsafe { libc::malloc(size) as *mut libc::dirent };
        if slot.is_null() {
            for done in 0..index {
                unsafe { libc::free(*array.add(done) as *mut libc::c_void) };
            }
            unsafe { libc::free(array as *mut libc::c_void) };
            set_errno(libc::ENOMEM);
            return -1;
        }
        fill_dirent(unsafe { &mut *slot }, entry);
        unsafe { *array.add(index) = slot };
    }
    if let Some(cmp) = compar {
        // Insertion sort: the comparator is the caller's and may be
        // arbitrarily expensive, so the array is small enough that a
        // quadratic pass is the honest choice (scandir's contract asks for
        // a sorted array, not a particular algorithm).
        for i in 1..count {
            let mut j = i;
            while j > 0 {
                let a: *const libc::dirent = unsafe { *array.add(j - 1) };
                let b: *const libc::dirent = unsafe { *array.add(j) };
                if unsafe { cmp(&a, &b) } <= 0 {
                    break;
                }
                unsafe { std::ptr::swap(array.add(j - 1), array.add(j)) };
                j -= 1;
            }
        }
    }
    unsafe { *namelist = array };
    count as c_int
}

/// Interposed `scandir` (the classic spelling).
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
#[no_mangle]
pub unsafe extern "C" fn scandir(
    path: *const c_char,
    namelist: *mut *mut *mut libc::dirent,
    filter: Option<unsafe extern "C" fn(*const libc::dirent) -> c_int>,
    compar: Option<
        unsafe extern "C" fn(*const *const libc::dirent, *const *const libc::dirent) -> c_int,
    >,
) -> c_int {
    boot_arm!(plat::raw_scandir, (path, namelist, filter, compar));
    unsafe {
        scandir_via(path, namelist, filter, compar, || {
            plat::real_scandir()(path, namelist, filter, compar)
        })
    }
}

/// Interposed `scandir64` (glibc's LFS alias; same layout on 64-bit —
/// this is the symbol node imports). glibc-only: musl has no
/// `scandir64` at all, and a missing dlsym aborts the shim.
#[cfg(all(target_os = "linux", target_env = "gnu", target_pointer_width = "64"))]
#[no_mangle]
pub unsafe extern "C" fn scandir64(
    path: *const c_char,
    namelist: *mut *mut *mut libc::dirent,
    filter: Option<unsafe extern "C" fn(*const libc::dirent) -> c_int>,
    compar: Option<
        unsafe extern "C" fn(*const *const libc::dirent, *const *const libc::dirent) -> c_int,
    >,
) -> c_int {
    boot_arm!(plat::raw_scandir64, (path, namelist, filter, compar));
    unsafe {
        scandir_via(path, namelist, filter, compar, || {
            plat::real_scandir64()(path, namelist, filter, compar)
        })
    }
}

// Linux: `openat2`? — NO: glibc exposes no `openat2` wrapper or symbol
// (only `SYS_openat2`), so there is nothing to interpose on linux-gnu; a
// raw `syscall(2)` caller bypasses userland interposition by
// construction (musl's wrapper is a later consideration).

/// Linux: `getdents64` (roadmap 39). VFS directory enumeration rides
/// opendir/readdir (a memfs directory can never be fd-opened — open
/// answers EISDIR), so a memfs fd here is a regular FILE and the honest
/// answer is ENOTDIR; host fds pass through.
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn getdents64(fd: c_int, dirp: *mut c_void, count: usize) -> libc::ssize_t {
    boot_arm!(plat::raw_getdents64, (fd, dirp, count));
    if route::is_memfs_fd(fd) {
        set_errno(libc::ENOTDIR);
        return -1;
    }
    unsafe { plat::real_getdents64()(fd, dirp, count) }
}

/// Linux: `__xstat` (the pre-glibc-2.33 versioned stat entry — binaries
/// built against older glibc; roadmap 39).
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn __xstat(ver: c_int, path: *const c_char, st: *mut libc::stat) -> c_int {
    // The early arm drops `ver`: 64-bit linux has one stat ABI (the *64
    // delegation rationale below), so the raw stat IS every live ver's
    // answer.
    boot_arm!(plat::raw_stat, (path, st));
    unsafe {
        stat_via(c_path(path), path, st, route::vfs_stat, |o, s| {
            plat::real___xstat()(ver, o, s)
        })
    }
}

/// Linux: `__lxstat` (versioned lstat; memfs has no symlink duality).
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn __lxstat(ver: c_int, path: *const c_char, st: *mut libc::stat) -> c_int {
    boot_arm!(plat::raw_lstat, (path, st));
    unsafe {
        stat_via(c_path(path), path, st, route::vfs_lstat, |o, s| {
            plat::real___lxstat()(ver, o, s)
        })
    }
}

/// Linux: `__fxstat` (versioned fstat — fd-flag dispatch, no path).
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn __fxstat(ver: c_int, fd: c_int, st: *mut libc::stat) -> c_int {
    boot_arm!(plat::raw_fstat, (fd, st));
    if route::is_memfs_fd(fd) {
        if st.is_null() {
            set_errno(libc::EFAULT);
            return -1;
        }
        return match engine_call(|| route::vfs_fstat(fd)) {
            // SAFETY: st is valid per the call contract.
            Some(Ok(raw)) => match unsafe { fill_stat(&raw) } {
                Ok(s) => {
                    unsafe { *st = s };
                    0
                }
                Err(e) => {
                    set_errno(e);
                    -1
                }
            },
            Some(Err(e)) => {
                set_errno(e);
                -1
            }
            None => {
                set_errno(libc::EIO);
                -1
            }
        };
    }
    unsafe { plat::real___fxstat()(ver, fd, st) }
}

/// Linux: `__fxstatat` (versioned fstatat).
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn __fxstatat(
    ver: c_int,
    dirfd: c_int,
    path: *const c_char,
    st: *mut libc::stat,
    flags: c_int,
) -> c_int {
    boot_arm!(plat::raw_fstatat, (dirfd, path, st, flags));
    unsafe {
        fstatat_via(dirfd, path, st, || {
            plat::real___fxstatat()(ver, dirfd, path, st, flags)
        })
    }
}

/// Linux: `__xstat64` (the LFS64 versioned stat entry — the JDK's
/// libjava/libnio import it on glibc < 2.33 fortify builds, spec 22
/// class E). Delegates to `__xstat`: on glibc the *64 versioned entries
/// are literally the same addresses as the plain versioned ones (2.31
/// nm proof), the x86_64 layouts are identical, and the plain
/// `stat64`/`fstat64` dynamic symbols do NOT exist before glibc 2.33 —
/// the versioned entry is the only resolvable host passthrough there.
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn __xstat64(ver: c_int, path: *const c_char, st: *mut libc::stat) -> c_int {
    unsafe { __xstat(ver, path, st) }
}

/// Linux: `__lxstat64` (versioned LFS64 lstat; memfs has no symlink
/// duality). Same delegation rationale as `__xstat64`.
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn __lxstat64(ver: c_int, path: *const c_char, st: *mut libc::stat) -> c_int {
    unsafe { __lxstat(ver, path, st) }
}

/// Linux: `__fxstat64` (versioned LFS64 fstat — fd-flag dispatch). Same
/// delegation rationale as `__xstat64`.
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn __fxstat64(ver: c_int, fd: c_int, st: *mut libc::stat) -> c_int {
    unsafe { __fxstat(ver, fd, st) }
}

/// Linux: `__fxstatat64` (versioned LFS64 fstatat) — completes the
/// versioned stat family's *64 forms (tebako#439: the 0.16.6 linux-gnu
/// runtime exe imports it; previously the documented gap). Same
/// delegation rationale as `__xstat64`.
#[cfg(target_os = "linux")]
#[no_mangle]
pub unsafe extern "C" fn __fxstatat64(
    ver: c_int,
    dirfd: c_int,
    path: *const c_char,
    st: *mut libc::stat,
    flags: c_int,
) -> c_int {
    unsafe { __fxstatat(ver, dirfd, path, st, flags) }
}

/// Interposed `rewinddir` (roadmap 39): reset a memfs stream to its first
/// entry. Void — an unknown-handle error is surfaced via errno only.
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn rewinddir(dirp: *mut libc::DIR) {
    if !dirp.is_null() && engine_call(|| route::dir_is_embedded(dirp as usize)) == Some(true) {
        if let Some(Err(e)) = engine_call(|| route::vfs_rewinddir(dirp as usize)) {
            set_errno(e);
        }
        return;
    }
    unsafe { plat::real_rewinddir()(dirp) }
}

/// Interposed `telldir` (roadmap 39): the stream's position cookie (the
/// engine's readdir ordinal).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn telldir(dirp: *mut libc::DIR) -> libc::c_long {
    if !dirp.is_null() && engine_call(|| route::dir_is_embedded(dirp as usize)) == Some(true) {
        return match engine_call(|| route::vfs_telldir(dirp as usize)) {
            // c_long == i64 on every platform the shim targets.
            Some(Ok(pos)) => pos,
            Some(Err(e)) => {
                set_errno(e);
                -1
            }
            None => {
                set_errno(libc::EIO);
                -1
            }
        };
    }
    unsafe { plat::real_telldir()(dirp) }
}

/// Interposed `seekdir` (roadmap 39): set the stream's position to a
/// telldir cookie (clamped to end-of-directory).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn seekdir(dirp: *mut libc::DIR, pos: libc::c_long) {
    if !dirp.is_null() && engine_call(|| route::dir_is_embedded(dirp as usize)) == Some(true) {
        // c_long == i64 on every platform the shim targets.
        if let Some(Err(e)) = engine_call(|| route::vfs_seekdir(dirp as usize, pos)) {
            set_errno(e);
        }
        return;
    }
    unsafe { plat::real_seekdir()(dirp, pos) }
}

/// Interposed `readdir_r` (roadmap 39; the deprecated reentrant form —
/// the caller's `entry` is filled directly, no per-handle cache needed).
/// Returns 0 on success, the errno on error (its own contract, never -1).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn readdir_r(
    dirp: *mut libc::DIR,
    entry: *mut libc::dirent,
    result: *mut *mut libc::dirent,
) -> c_int {
    if entry.is_null() || result.is_null() {
        return libc::EINVAL;
    }
    // SAFETY: result is valid per the call contract (null-checked above).
    unsafe { *result = std::ptr::null_mut() };
    if !dirp.is_null() && engine_call(|| route::dir_is_embedded(dirp as usize)) == Some(true) {
        return match engine_call(|| route::vfs_readdir(dirp as usize)) {
            // SAFETY: entry is valid per the call contract.
            Some(Ok(Some(e))) => {
                unsafe { fill_dirent(&mut *entry, &e) };
                unsafe { *result = entry };
                0
            }
            Some(Ok(None)) => 0,
            Some(Err(e)) => e,
            None => libc::EIO,
        };
    }
    unsafe { plat::real_readdir_r()(dirp, entry, result) }
}

// ---------------------------------------------------------------------
// Child-env contract hardening (tebako#1270 — the env/argv spoof vector)
// ---------------------------------------------------------------------
//
// The preload process tree stays in the VFS and the jail by env
// propagation: a spawned child re-enters a fresh shim through the
// inherited `LD_PRELOAD` / `DYLD_INSERT_LIBRARIES` and re-binds the
// mounts + policy from `TEBAKO_TFS_MOUNTS` / `TEBAKO_JAIL*` (spec 22
// §3.4, spec 07 §8). A payload that clears or overwrites those variables
// and then spawns would otherwise leave the child unjailed — the env
// spoof vector. The contract captured at init is therefore re-asserted
// into every child envp the interposed exec family builds, replacing any
// payload-supplied value for the contract names. The process's own
// already-bound policy is process state (never re-read from env), so the
// in-process spoof is already inert; this closes the child seam too.

/// The env names the child-namespace propagation depends on.
const CHILD_ENV_CONTRACT_VARS: &[&str] = &[
    "TEBAKO_TFS_MOUNTS",
    "TEBAKO_MOUNT",
    "TEBAKO_JAIL",
    "TEBAKO_JAIL_SOURCE",
    "TEBAKO_JAIL_JOURNAL",
    "TEBAKO_HARDENED",
];

fn preload_var_name() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "DYLD_INSERT_LIBRARIES"
    }
    #[cfg(not(target_os = "macos"))]
    {
        "LD_PRELOAD"
    }
}

/// An owned, NUL-terminated envp rebuilt from the caller's vector plus the
/// captured contract entries. Held for the duration of one real exec/spawn
/// call (execve never returns on success; posix_spawn copies the envp
/// before returning).
pub(crate) struct OwnedEnv {
    _strings: Vec<CString>,
    ptrs: Vec<*mut c_char>,
}

impl OwnedEnv {
    pub(crate) fn as_envp(&self) -> *const *mut c_char {
        self.ptrs.as_ptr()
    }
}

/// The contract entries captured from the initializing environment
/// (`KEY=VALUE` strings). Empty when the shim was loaded inert (no mounts
/// and no jail configured) — the historical pass-through behavior.
static CHILD_ENV_CONTRACT: OnceLock<Vec<String>> = OnceLock::new();

/// Capture the child-namespace contract from the environment. Called once
/// at the head of [`init_checked`], before the mounts are established and
/// before any payload code can mutate the environment.
pub(crate) fn capture_child_env_contract() {
    let active = ["TEBAKO_TFS_MOUNTS", "TEBAKO_MOUNT", "TEBAKO_JAIL"]
        .iter()
        .any(|key| std::env::var(key).is_ok_and(|v| !v.trim().is_empty()));
    let mut entries: Vec<String> = Vec::new();
    if active {
        let preload = preload_var_name();
        if let Some(v) = std::env::var(preload).ok().filter(|v| !v.is_empty()) {
            entries.push(format!("{preload}={v}"));
        }
        for key in CHILD_ENV_CONTRACT_VARS {
            if let Some(v) = std::env::var(key).ok().filter(|v| !v.is_empty()) {
                entries.push(format!("{key}={v}"));
            }
        }
    }
    let _ = CHILD_ENV_CONTRACT.set(entries);
}

/// The bytes before the first `=` in one env entry.
fn env_entry_name(entry: &[u8]) -> &[u8] {
    match entry.iter().position(|&b| b == b'=') {
        Some(i) => &entry[..i],
        None => entry,
    }
}

/// Walk a NUL-terminated envp vector (a NULL vector is empty).
unsafe fn walk_env(envp: *const *mut c_char, mut f: impl FnMut(&CStr)) {
    if envp.is_null() {
        return;
    }
    let mut cur = envp;
    // SAFETY: envp is the intercepted call's NUL-terminated vector.
    while !(unsafe { *cur }).is_null() {
        // SAFETY: per the call contract each slot is a NUL-terminated string.
        f(unsafe { CStr::from_ptr(*cur) });
        // SAFETY: advancing within the vector; the NULL slot ends the walk.
        cur = unsafe { cur.add(1) };
    }
}

/// Rebuild `envp` for a child with the captured contract re-asserted.
/// `None` when the shim was loaded inert (nothing to enforce) — the caller
/// forwards the original pointer verbatim.
unsafe fn harden_child_env(envp: *const *mut c_char) -> Option<OwnedEnv> {
    let contract = CHILD_ENV_CONTRACT.get()?;
    if contract.is_empty() {
        return None;
    }
    let names: Vec<&[u8]> = contract
        .iter()
        .map(|e| env_entry_name(e.as_bytes()))
        .collect();
    let mut strings: Vec<CString> = Vec::new();
    // SAFETY: envp follows the intercepted call's contract.
    unsafe {
        walk_env(envp, |entry| {
            let name = env_entry_name(entry.to_bytes());
            if !names.contains(&name) {
                strings.push(entry.to_owned());
            }
        });
    }
    for entry in contract {
        if let Ok(c) = CString::new(entry.as_str()) {
            strings.push(c);
        }
    }
    let mut ptrs: Vec<*mut c_char> = strings.iter().map(|s| s.as_ptr().cast_mut()).collect();
    ptrs.push(std::ptr::null_mut());
    Some(OwnedEnv {
        _strings: strings,
        ptrs,
    })
}

/// The env names a nested package boot must NOT inherit: the outer
/// process's shim insertion and its mount/jail/runtime contract belong to
/// the OUTER package's namespace. A pressed package executable launched
/// from a payload bootstraps a fresh namespace of its own; carrying the
/// outer contract into it loads the outer shim into the inner bootstrap
/// and its runtime (the inner runtime then bound the outer mount table a
/// second time and segfaulted — tebako#1304).
const NESTED_BOOT_STRIP_VARS: &[&str] = &[
    "TEBAKO_TFS_MOUNTS",
    "TEBAKO_MOUNT",
    "TEBAKO_JAIL",
    "TEBAKO_JAIL_SOURCE",
    "TEBAKO_JAIL_JOURNAL",
    "TEBAKO_HARDENED",
    "TEBAKO_PRELOAD_SHIM",
    "TEBAKO_LOADER_INTERPOSED",
    "TEBAKO_OVERLAYS",
    "TEBAKO_DECRYPT",
    "TEBAKO_RUNTIME_IMAGE",
    "TEBAKO_RUNTIME_DLL",
    "TEBAKO_PACKAGE_PATH",
    "TEBAKO_MATERIALIZED_MIRROR",
    "TEBAKO_VFS_DRIVE",
];

/// Does this host path carry a tpkg trailer (a pressed package
/// executable)? `None` when the file cannot be opened at all (missing /
/// no permission); `Some(false)` for a readable non-package.
fn package_at(path: &CStr) -> Option<bool> {
    use std::io::{Read, Seek, SeekFrom};

    struct Fd(c_int);
    impl Read for Fd {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            // SAFETY: fd is open (owned by this struct) and buf is valid.
            let n = unsafe { plat::real_read()(self.0, buf.as_mut_ptr().cast(), buf.len()) };
            if n < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(n as usize)
            }
        }
    }
    impl Seek for Fd {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            let (offset, whence) = match pos {
                SeekFrom::Start(o) => (o as i64, libc::SEEK_SET),
                SeekFrom::End(o) => (o, libc::SEEK_END),
                SeekFrom::Current(o) => (o, libc::SEEK_CUR),
            };
            // SAFETY: fd is open (owned by this struct).
            let r = unsafe { plat::real_lseek()(self.0, offset as libc::off_t, whence) };
            if r < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(r as u64)
            }
        }
    }
    impl Drop for Fd {
        fn drop(&mut self) {
            // SAFETY: fd is open and owned by this struct.
            unsafe {
                plat::real_close()(self.0);
            }
        }
    }

    // SAFETY: path is a valid NUL-terminated string per the exec contract.
    let fd = unsafe { plat::real_open()(path.as_ptr(), libc::O_RDONLY) };
    if fd < 0 {
        return None;
    }
    Some(tpkg::read_from(&mut Fd(fd)).is_ok())
}

/// Does this host path carry a tpkg trailer (a pressed package
/// executable)? Probed through the shim's own `real_*` libc symbols so
/// the check never re-enters the interposed file-IO family. Any failure
/// (missing file, permission, not a package) answers false: the normal
/// child hardening then applies.
fn is_package_target(path: &CStr) -> bool {
    package_at(path).unwrap_or(false)
}

/// Rebuild `envp` with every entry whose name is in `drop_names` removed.
unsafe fn envp_without_names(envp: *const *mut c_char, drop_names: &[&[u8]]) -> OwnedEnv {
    let mut strings: Vec<CString> = Vec::new();
    // SAFETY: envp follows the intercepted call's contract.
    unsafe {
        walk_env(envp, |entry| {
            let name = env_entry_name(entry.to_bytes());
            if !drop_names.contains(&name) {
                strings.push(entry.to_owned());
            }
        });
    }
    let mut ptrs: Vec<*mut c_char> = strings.iter().map(|s| s.as_ptr().cast_mut()).collect();
    ptrs.push(std::ptr::null_mut());
    OwnedEnv {
        _strings: strings,
        ptrs,
    }
}

/// Rebuild `envp` for a nested package boot: the outer shim insertion
/// and namespace contract are stripped, never re-asserted. `None` when
/// the shim was loaded inert (nothing to strip).
unsafe fn strip_child_env_for_nested_boot(envp: *const *mut c_char) -> Option<OwnedEnv> {
    let contract = CHILD_ENV_CONTRACT.get()?;
    if contract.is_empty() {
        return None;
    }
    let mut names: Vec<&[u8]> = NESTED_BOOT_STRIP_VARS
        .iter()
        .map(|n| n.as_bytes())
        .collect();
    names.push(preload_var_name().as_bytes());
    Some(unsafe { envp_without_names(envp, &names) })
}

/// The child envp for one exec/spawn target: a nested package boot gets
/// the outer namespace contract stripped; every other child gets the
/// contract re-asserted (#1270).
unsafe fn child_env_for_target(target: &CStr, envp: *const *mut c_char) -> Option<OwnedEnv> {
    if is_package_target(target) {
        unsafe { strip_child_env_for_nested_boot(envp) }
    } else {
        unsafe { harden_child_env(envp) }
    }
}

/// `posix_spawnp` bare-name target: resolve the name against PATH (the
/// same search the real spawnp will run) and answer whether its first
/// readable candidate is a pressed package executable.
fn package_in_path(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if let Ok(c) = CString::new(candidate.to_string_lossy().as_bytes()) {
            // The first executable candidate is the one the real
            // spawnp will run; only it decides.
            let executable = unsafe { plat::real_access()(c.as_ptr(), libc::X_OK) } == 0;
            if executable {
                return package_at(&c).unwrap_or(false);
            }
        }
    }
    false
}

/// Interposed `execve` (roadmap 39): a MEMFS path is materialized through
/// the engine's `dlmap2file` host cache and the REAL execve loads that
/// copy (execve needs a host path); a host path execs the original
/// ungated — exec of a host binary is not an IO route in the policy's op
/// classes, and the child's own IO stays jailed via env propagation.
///
/// macOS: envp crosses the arm64e insertion gate (tebako#448,
/// `macho_arch`): a target whose Mach-O slices cannot load this dylib
/// (an arm64e slice dyld would prefer, or no host-arch slice at all) gets
/// a rebuilt envp WITHOUT `DYLD_INSERT_LIBRARIES` — dyld would TERMINATE
/// the child over the incompatible insertion otherwise.
// The exec class is not exported from the exe shape: the driver arms
// children through the injection export (spec 22 §3), and an exported
// exec arm would preempt the interpreter's own exec handling. The exe
// shape is the file-IO family only (§3.6).
#[cfg_attr(all(target_os = "linux", not(feature = "exe-shape")), no_mangle)]
pub unsafe extern "C" fn execve(
    path: *const c_char,
    argv: *const *mut c_char,
    envp: *const *mut c_char,
) -> c_int {
    boot_arm!(plat::raw_execve, (path, argv, envp));
    unsafe {
        execve_via(path, argv, envp, |envp| {
            plat::real_execve()(path, argv, envp)
        })
    }
}

/// Interposed `execve` body: a memfs path materializes to its host twin
/// (through the engine's exec answer) and the twin is exec'd, everything
/// else is `real`. Shared by the `execve` symbol and the `syscall`
/// interposition — bun (Zig) spawns through raw `syscall(SYS_execve)`, so
/// `bin/bunx` (a full copy of the interpreter, not a link) answered
/// ENOENT and every `bunx`/`bun run` child died before exec
/// (tebako#935).
unsafe fn execve_via(
    path: *const c_char,
    argv: *const *mut c_char,
    envp: *const *mut c_char,
    real: impl FnOnce(*const *mut c_char) -> c_int,
) -> c_int {
    let Some(p) = (unsafe { c_path(path) }) else {
        return real(envp);
    };
    let answer = engine_call(|| route::vfs_materialize_exec(p));
    match answer {
        // SAFETY: `host` and the gate's rebuilt envp outlive the call;
        // argv forwards verbatim.
        Some(PathRoute::Vfs(host)) => {
            let rebuilt = unsafe { child_env_for_target(host.as_c_str(), envp) };
            let envp = rebuilt.as_ref().map_or(envp, OwnedEnv::as_envp);
            #[cfg(target_os = "macos")]
            let gate = host
                .to_str()
                .ok()
                .and_then(|h| unsafe { macho_arch::strip_for_path_target(h, envp) });
            #[cfg(target_os = "macos")]
            let envp = gate.as_ref().map_or(envp, macho_arch::StrippedEnv::as_envp);
            unsafe { plat::real_execve()(host.as_ptr(), argv, envp) }
        }
        Some(PathRoute::Denied(e)) => {
            set_errno(e);
            -1
        }
        Some(PathRoute::Host) | None => {
            // The target's own envp is what the real call must carry: an
            // ordinary child gets the #1270 contract re-asserted; a
            // nested package boot gets the outer namespace stripped; and
            // on macOS a target that cannot load the shim needs the
            // insertion stripped, because dropping it here aborts dyld
            // instead (the e2e insert-probe pin, macOS x86_64 under
            // Rosetta).
            let rebuilt = unsafe { child_env_for_target(CStr::from_ptr(path), envp) };
            let envp = rebuilt.as_ref().map_or(envp, OwnedEnv::as_envp);
            #[cfg(target_os = "macos")]
            let gate = unsafe { macho_arch::strip_for_path_target(p, envp) };
            #[cfg(target_os = "macos")]
            let envp = gate.as_ref().map_or(envp, macho_arch::StrippedEnv::as_envp);
            let _ = p;
            real(envp)
        }
    }
}

/// Interposed `posix_spawn` (roadmap 39): the execve routing with the
/// spawn contract — the return IS the errno (never -1). The trace op is
/// `spawn` (spec 25 §2: a child is created — the stream's process-tree
/// signal), never `exec`. envp crosses the same macOS insertion gate as
/// execve (tebako#448); the gate's rebuilt envp is dropped after the
/// spawn returns — posix_spawn copies the environment into the child
/// before returning, so the buffer's drop is safe.
// The exec class is not exported from the exe shape: the driver arms
// children through the injection export (spec 22 §3), and an exported
// exec arm would preempt the interpreter's own exec handling. The exe
// shape is the file-IO family only (§3.6).
#[cfg_attr(all(target_os = "linux", not(feature = "exe-shape")), no_mangle)]
pub unsafe extern "C" fn posix_spawn(
    pid: *mut libc::pid_t,
    path: *const c_char,
    file_actions: *const libc::posix_spawn_file_actions_t,
    attrp: *const libc::posix_spawnattr_t,
    argv: *const *mut c_char,
    envp: *const *mut c_char,
) -> c_int {
    let Some(p) = (unsafe { c_path(path) }) else {
        return unsafe { plat::real_posix_spawn()(pid, path, file_actions, attrp, argv, envp) };
    };
    match engine_call(|| route::vfs_materialize_spawn(p)) {
        Some(PathRoute::Vfs(host)) => {
            let rebuilt = unsafe { child_env_for_target(host.as_c_str(), envp) };
            let envp = rebuilt.as_ref().map_or(envp, OwnedEnv::as_envp);
            #[cfg(target_os = "macos")]
            let gate = host
                .to_str()
                .ok()
                .and_then(|h| unsafe { macho_arch::strip_for_path_target(h, envp) });
            #[cfg(target_os = "macos")]
            let envp = gate.as_ref().map_or(envp, macho_arch::StrippedEnv::as_envp);
            unsafe { plat::real_posix_spawn()(pid, host.as_ptr(), file_actions, attrp, argv, envp) }
        }
        Some(PathRoute::Denied(e)) => e,
        Some(PathRoute::Host) | None => {
            let rebuilt = unsafe { child_env_for_target(CStr::from_ptr(path), envp) };
            let envp = rebuilt.as_ref().map_or(envp, OwnedEnv::as_envp);
            #[cfg(target_os = "macos")]
            let gate = unsafe { macho_arch::strip_for_path_target(p, envp) };
            #[cfg(target_os = "macos")]
            let envp = gate.as_ref().map_or(envp, macho_arch::StrippedEnv::as_envp);
            unsafe { plat::real_posix_spawn()(pid, path, file_actions, attrp, argv, envp) }
        }
    }
}

/// Interposed `posix_spawnp` (roadmap 39): an explicit path routes like
/// posix_spawn (the `spawn` trace op, spec 25 §2); a bare name is a host
/// PATH search (memfs dirs are not in the host PATH — pass through,
/// stated honestly in the crate docs; no VFS decision exists, so no
/// trace event). The macOS insertion gate (tebako#448) resolves a bare
/// name through the caller's PATH for its Mach-O probe (first readable
/// hit; unresolvable → passthrough unchanged) — the real spawnp's own
/// search still answers for the exec itself.
// The exec class is not exported from the exe shape: the driver arms
// children through the injection export (spec 22 §3), and an exported
// exec arm would preempt the interpreter's own exec handling. The exe
// shape is the file-IO family only (§3.6).
#[cfg_attr(all(target_os = "linux", not(feature = "exe-shape")), no_mangle)]
pub unsafe extern "C" fn posix_spawnp(
    pid: *mut libc::pid_t,
    file: *const c_char,
    file_actions: *const libc::posix_spawn_file_actions_t,
    attrp: *const libc::posix_spawnattr_t,
    argv: *const *mut c_char,
    envp: *const *mut c_char,
) -> c_int {
    let Some(p) = (unsafe { c_path(file) }) else {
        return unsafe { plat::real_posix_spawnp()(pid, file, file_actions, attrp, argv, envp) };
    };
    if !p.contains('/') {
        let rebuilt = if package_in_path(p) {
            unsafe { strip_child_env_for_nested_boot(envp) }
        } else {
            unsafe { harden_child_env(envp) }
        };
        let envp = rebuilt.as_ref().map_or(envp, OwnedEnv::as_envp);
        #[cfg(target_os = "macos")]
        let gate = unsafe { macho_arch::strip_for_spawnp_target(p, envp) };
        #[cfg(target_os = "macos")]
        let envp = gate.as_ref().map_or(envp, macho_arch::StrippedEnv::as_envp);
        return unsafe { plat::real_posix_spawnp()(pid, file, file_actions, attrp, argv, envp) };
    }
    match engine_call(|| route::vfs_materialize_spawn(p)) {
        Some(PathRoute::Vfs(host)) => {
            let rebuilt = unsafe { child_env_for_target(host.as_c_str(), envp) };
            let envp = rebuilt.as_ref().map_or(envp, OwnedEnv::as_envp);
            #[cfg(target_os = "macos")]
            let gate = host
                .to_str()
                .ok()
                .and_then(|h| unsafe { macho_arch::strip_for_path_target(h, envp) });
            #[cfg(target_os = "macos")]
            let envp = gate.as_ref().map_or(envp, macho_arch::StrippedEnv::as_envp);
            unsafe {
                plat::real_posix_spawnp()(pid, host.as_ptr(), file_actions, attrp, argv, envp)
            }
        }
        Some(PathRoute::Denied(e)) => e,
        Some(PathRoute::Host) | None => {
            let rebuilt = unsafe { child_env_for_target(CStr::from_ptr(file), envp) };
            let envp = rebuilt.as_ref().map_or(envp, OwnedEnv::as_envp);
            #[cfg(target_os = "macos")]
            let gate = unsafe { macho_arch::strip_for_path_target(p, envp) };
            #[cfg(target_os = "macos")]
            let envp = gate.as_ref().map_or(envp, macho_arch::StrippedEnv::as_envp);
            unsafe { plat::real_posix_spawnp()(pid, file, file_actions, attrp, argv, envp) }
        }
    }
}

// ---------------------------------------------------------------------
// The socket family (spec 08 §2's network axis)
//
// `connect`/`sendto`/`sendmsg` judge the destination against the bound
// policy's `net:` grants (the engine's `net_check`, journaled there);
// `getaddrinfo` is never gated (the DNS carve-out) — it OBSERVES: the
// name → address answer feeds the table the judgments bridge through.
// Non-INET families (AF_UNIX & kin) are the fs axis's territory and pass
// through untouched, as do pre-constructor/re-entrant/fork-child calls
// (the `engine_call` gate).
// ---------------------------------------------------------------------

/// Parse the peer of a `sockaddr`: `(address, port)` for AF_INET /
/// AF_INET6, `None` for every other family.
///
/// # Safety
/// `sa` must be NULL or point at a readable sockaddr of the family it
/// declares (the intercepted-call contract).
unsafe fn peer_of(sa: *const libc::sockaddr) -> Option<(std::net::IpAddr, u16)> {
    if sa.is_null() {
        return None;
    }
    let family = unsafe { (*sa).sa_family } as c_int;
    match family {
        libc::AF_INET => {
            let sin = unsafe { &*(sa as *const libc::sockaddr_in) };
            Some((
                std::net::IpAddr::from(u32::from_be(sin.sin_addr.s_addr).to_be_bytes()),
                u16::from_be(sin.sin_port),
            ))
        }
        libc::AF_INET6 => {
            let sin6 = unsafe { &*(sa as *const libc::sockaddr_in6) };
            Some((
                std::net::IpAddr::from(sin6.sin6_addr.s6_addr),
                u16::from_be(sin6.sin6_port),
            ))
        }
        _ => None,
    }
}

/// Judge one destination against the network policy. `None` = not judged
/// (non-INET family, NULL, or no live engine) — the caller passes through;
/// `Some(Ok(()))` = allowed; `Some(Err(EPERM))` = the jail's refusal.
fn net_gate(sa: *const libc::sockaddr) -> Option<Result<(), i32>> {
    let (ip, port) = unsafe { peer_of(sa) }?;
    engine_call(|| crate::net::judge(ip, port))
}

/// Interposed `socket`: under the enforced air-gap mode (tebako#1397) a
/// network-family socket (AF_INET/AF_INET6/AF_PACKET) is refused EPERM
/// before the kernel creates it, and the refusal journals
/// `event=jail-deny family=<f> op=socket`; every other policy and every
/// local family (AF_UNIX & kin) passes through untouched.
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn socket(domain: c_int, ty: c_int, protocol: c_int) -> c_int {
    match engine_call(|| tfs::context::context().read().unwrap().socket_check(domain)) {
        Some(Err(e)) => {
            set_errno(e);
            -1
        }
        Some(Ok(())) | None => unsafe { plat::real_socket()(domain, ty, protocol) },
    }
}

/// Interposed `connect`: an INET/INET6 destination is judged against the
/// policy's net grants; a refusal fails EPERM (the fs axis's named
/// refusal, journaled) before the kernel is ever asked.
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn connect(
    fd: c_int,
    addr: *const libc::sockaddr,
    len: libc::socklen_t,
) -> c_int {
    match net_gate(addr) {
        Some(Err(e)) => {
            set_errno(e);
            -1
        }
        Some(Ok(())) | None => unsafe { plat::real_connect()(fd, addr, len) },
    }
}

/// Interposed `sendto`: a datagram with an explicit INET/INET6 destination
/// is judged exactly like a connect (a connection-mode `sendto` — NULL
/// destination — was judged at its connect).
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn sendto(
    fd: c_int,
    buf: *const c_void,
    len: usize,
    flags: c_int,
    dest: *const libc::sockaddr,
    destlen: libc::socklen_t,
) -> isize {
    match net_gate(dest) {
        Some(Err(e)) => {
            set_errno(e);
            -1
        }
        Some(Ok(())) | None => unsafe { plat::real_sendto()(fd, buf, len, flags, dest, destlen) },
    }
}

/// Interposed `sendmsg`: the destination rides `msg_name`; judged exactly
/// like `sendto`.
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn sendmsg(fd: c_int, msg: *const libc::msghdr, flags: c_int) -> isize {
    let dest = if msg.is_null() {
        std::ptr::null()
    } else {
        // SAFETY: the caller's msghdr outlives the call.
        unsafe { (*msg).msg_name as *const libc::sockaddr }
    };
    match net_gate(dest) {
        Some(Err(e)) => {
            set_errno(e);
            -1
        }
        Some(Ok(())) | None => unsafe { plat::real_sendmsg()(fd, msg, flags) },
    }
}

/// Interposed `getaddrinfo`: NEVER gated (spec 08 §2's DNS carve-out — a
/// query leaks a name, never payload bytes, and a grant names hosts whose
/// addresses must resolve). The answer is OBSERVED into the net module's
/// table so a later connect of any returned address judges against the
/// name's grants. Observation failures (non-UTF-8 node) skip silently —
/// the resolve itself already happened.
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn getaddrinfo(
    node: *const c_char,
    service: *const c_char,
    hints: *const libc::addrinfo,
    res: *mut *mut libc::addrinfo,
) -> c_int {
    let rc = unsafe { plat::real_getaddrinfo()(node, service, hints, res) };
    if rc != 0 || node.is_null() || res.is_null() {
        return rc;
    }
    let Some(name) = (unsafe { c_path(node) }) else {
        return rc;
    };
    let mut addrs: Vec<std::net::IpAddr> = Vec::new();
    // SAFETY: rc == 0 — *res heads the freshly allocated addrinfo list.
    let mut cur = unsafe { *res };
    while !cur.is_null() {
        let ai = unsafe { &*cur };
        if let Some((ip, _)) = unsafe { peer_of(ai.ai_addr) } {
            addrs.push(ip);
        }
        cur = ai.ai_next;
    }
    crate::net::observe(name, addrs.into_iter());
    rc
}

// ---------------------------------------------------------------------
// Initialization (the library constructor's payload)
// ---------------------------------------------------------------------

/// Establish the namespace from the environment and report the verdict:
/// `Ok(())` when the mounts (and the jail, if any) are live, `Err(msg)`
/// when the configuration is malformed or an image will not mount.
///
/// Idempotent by construction: `route::initialize` is `OnceLock`-guarded,
/// so a second call re-runs the guards and returns the first verdict
/// without touching the mount table again. That property is what the EXE
/// shape relies on — the driver calls `tebako_preload_init` once at boot
/// head, and a later boot step calling it again is a no-op.
pub fn init_checked() -> Result<(), String> {
    // Capture the child-namespace env contract before any payload code can
    // mutate the environment (the env-spoof hardening, tebako#1270).
    capture_child_env_contract();
    // Record the initializing pid FIRST, before anything can fork/vfork:
    // the pid gate (see `INIT_PID`) is the only guard that reaches vfork
    // children — glibc runs no atfork handlers for vfork(2).
    INIT_PID.store(unsafe { libc::getpid() }, Ordering::Relaxed);
    // Arm the fork-child guard FIRST, before any mount can happen: a
    // backend worker pool comes into existence at mount time, and the
    // guard must already be registered before any later fork.
    register_fork_guard();
    // Enter through engine_call so the whole constructor mount pass runs
    // with IN_ENGINE set: the route layer's own host IO (opening the
    // package file, backend metadata reads) then passes through to the
    // real libc instead of re-entering the route layer and its context
    // lock — the unguarded direct entry self-deadlocked on ELF targets
    // when a mount pass under the guard did its own host IO (the
    // packed-mn linux-gnu hang, 2026-08-29). A fork child or a
    // re-entrant entry answers None and falls through to the direct
    // call.
    let result = match engine_call(route::initialize) {
        Some(r) => r,
        None => route::initialize(),
    };
    result?;
    // Open the boot gate LAST: only with the mounts live may interposed
    // calls reach the engine; pre-gate calls take the raw early arms
    // (tebako#527 — see BOOT_LIVE). Release pairs every boot_live() load.
    BOOT_LIVE.store(true, Ordering::Release);
    Ok(())
}

/// The constructor payload: establish the namespace from the environment.
/// Misformatted `TEBAKO_TFS_MOUNTS` / `TEBAKO_JAIL`, or an image that will
/// not mount, is a named configuration error: a clear stderr message
/// naming the variable and the offending token, then EX_CONFIG (78).
///
/// Compiled out for the EXE shape, where no constructor exists and the
/// driver calls `tebako_preload_init` instead.
#[cfg(not(feature = "exe-shape"))]
pub fn init() {
    if let Err(msg) = init_checked() {
        eprintln!("libtfs-preload: {msg}");
        // SAFETY: plain libc call.
        unsafe { libc::exit(crate::spec::EX_CONFIG) };
    }
}

// tebako#734 (spec 07 §8a): the virtual cwd. chdir into a VFS mount
// succeeds and records the point; chdir to a host path passes through
// and clears the virtual state. The route layer's relative-path
// resolution consults the recorded point.
//
// tebako#1063: the name export is LINUX-ONLY (LD_PRELOAD symbol
// precedence), exactly like the other 41 tuple-backed shims. An
// unconditional no_mangle exports `_chdir` from this dylib on macOS
// too, and the interpose tuple's `libc::chdir` replacee then
// self-resolves to OUR export at link time — dyld sees
// (replacement == replacee), the interpose no-ops, and a foreign
// caller's libSystem-bound chdir bypasses the shim entirely.
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn chdir(path: *const libc::c_char) -> libc::c_int {
    let Some(p) = c_path(path) else {
        return unsafe { plat::real_chdir()(path) };
    };
    match route::vfs_chdir_target(p) {
        route::ChdirTarget::Vfs(vfs_path) => {
            route::set_virtual_cwd(&vfs_path);
            0
        }
        route::ChdirTarget::Host => {
            let rc = unsafe { plat::real_chdir()(path) };
            if rc == 0 {
                route::clear_virtual_cwd();
            }
            rc
        }
    }
}

// Same tebako#1063 Linux-only export rule as chdir above.
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn fchdir(fd: libc::c_int) -> libc::c_int {
    let rc = unsafe { plat::real_fchdir()(fd) };
    if rc == 0 {
        route::clear_virtual_cwd();
    }
    rc
}

/// getcwd answers the VIRTUAL cwd when one is set (spec 07 §8a): the
/// process sees its in-image working directory, not the host's.
///
/// tebako#1063: the name export is LINUX-ONLY — see chdir.
///
/// tebako#1149: the POSIX allocate-for-me case. When `buf` is NULL the
/// shim allocates the answer with `libc::malloc` — `size` is the buffer
/// size to generate (0 means "allocate as necessary"), and the caller
/// owns the result (`free(3)`; ruby 4's `ruby_getcwd` calls exactly
/// `getcwd(NULL, 0)` and frees the answer — disassembly-verified in the
/// deployed exe). Before this arm the shim answered ERANGE for any
/// `size < len+1` — including every NULL `buf` — which `rb_sys_fail`
/// turned into `Errno::ERANGE` in `Dir.getwd`/`File.absolute_path`
/// whenever a thread held a virtual cwd.
///
/// tebako#1158 (macOS): with NO virtual cwd the host arm must not run
/// libSystem's getcwd either. That code keys on the (st_dev, st_ino) of
/// INTERPOSED stat answers twice — the fcntl(F_GETPATH) fast path's
/// identity double-check, and the walk-up fallback's `stat("/")` root
/// reference. fill_stat zeroes the pair for VFS answers (RawStat carries
/// no host identity), and the engine's synthetic namespace root makes "/"
/// itself a VFS answer whenever ANY mount is live — so a process whose
/// KERNEL cwd is a VFS-held spelling (the pkg postinstall's `cd /` with
/// the payload mounted at "/") declines the fast path (EINVAL on the
/// double-check) and then never terminates the walk: at "/" the same-dev
/// readdir scan matches the "." entry and the climb re-arrives at "/"
/// forever — 100% CPU, zero output, the issue's pkg warm-dispatch hang.
/// The macOS host arm therefore answers from the kernel's own channel
/// (proc_pidinfo — `plat::kernel_cwd`), which no interpose tuple can
/// re-enter; this also retires tebako#920's dyld-tuple readback quirk
/// for this symbol, whose readback is gone entirely. Linux is unchanged:
/// glibc's getcwd is the getcwd(2) syscall with no userland walk, so the
/// dlsym'd original stays the host arm there.
#[cfg_attr(target_os = "linux", no_mangle)]
pub unsafe extern "C" fn getcwd(buf: *mut libc::c_char, size: libc::size_t) -> *mut libc::c_char {
    if let Some(cwd) = route::virtual_cwd() {
        return unsafe { serve_cwd(cwd.as_bytes(), buf, size) };
    }
    host_cwd(buf, size)
}

/// Serve `bytes` (a cwd path without the NUL) through getcwd's POSIX
/// contract: a caller buffer must hold the path plus NUL (ERANGE when it
/// cannot); a NULL buffer is the allocate-for-me case (tebako#1149 —
/// `libc::malloc` of `size` bytes, exactly what the answer needs when
/// `size` is 0, the SAME ERANGE rule for a nonzero `size` that cannot
/// hold it; the caller frees). The errno spelling is per-platform:
/// __error on darwin, __errno_location on ELF (glibc and musl both).
unsafe fn serve_cwd(bytes: &[u8], buf: *mut libc::c_char, size: libc::size_t) -> *mut libc::c_char {
    // +1 for the NUL; ERANGE when the buffer cannot hold it.
    let need = bytes.len() + 1;
    if buf.is_null() {
        // The NULL arm (see getcwd's fn comment): generate a buffer of
        // `size` bytes — exactly what the answer needs when size is 0.
        let n = if size == 0 { need } else { size };
        if n < need {
            set_errno(libc::ERANGE);
            return std::ptr::null_mut();
        }
        let owned: *mut libc::c_char = unsafe { libc::malloc(n).cast() };
        if owned.is_null() {
            set_errno(libc::ENOMEM);
            return std::ptr::null_mut();
        }
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), owned.cast(), bytes.len());
            *owned.add(bytes.len()) = 0;
        }
        return owned;
    }
    if size < need {
        set_errno(libc::ERANGE);
        return std::ptr::null_mut();
    }
    // SAFETY: the caller guarantees `buf` holds `size` bytes, and the
    // check above proved `need` of them fit.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf.cast(), bytes.len());
        *buf.add(bytes.len()) = 0;
    }
    buf
}

/// The host arm, macOS: the kernel's own answer, never libSystem's
/// identity-keyed walk (see getcwd's tebako#1158 note).
#[cfg(target_os = "macos")]
fn host_cwd(buf: *mut libc::c_char, size: libc::size_t) -> *mut libc::c_char {
    match plat::kernel_cwd() {
        Ok(bytes) => unsafe { serve_cwd(&bytes, buf, size) },
        Err(e) => {
            set_errno(e);
            std::ptr::null_mut()
        }
    }
}

/// The host arm elsewhere: libc's own getcwd. On linux that is the
/// getcwd(2) syscall with no userland walk — immune to the tebako#1158
/// shape by construction.
#[cfg(not(target_os = "macos"))]
fn host_cwd(buf: *mut libc::c_char, size: libc::size_t) -> *mut libc::c_char {
    unsafe { plat::real_getcwd()(buf, size) }
}

// ---------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// The thread's errno cell, read the same way the shims set it.
    #[cfg(target_os = "macos")]
    fn errno() -> c_int {
        // SAFETY: __error() returns the thread's errno cell.
        unsafe { *libc::__error() }
    }

    #[cfg(target_os = "linux")]
    fn errno() -> c_int {
        // SAFETY: __errno_location() returns the thread's errno cell.
        unsafe { *libc::__errno_location() }
    }

    /// tebako#920 / tebako#1158: `getcwd` called from inside this library
    /// must answer — never recurse, never walk. In-process the shim IS the
    /// process's `getcwd`, so this exercises exactly the path that died
    /// with 506 frames of the same image offset: on macOS the host arm is
    /// the kernel channel unconditionally (no tuple readback exists for
    /// this symbol any more), on linux the dlsym'd original.
    #[test]
    fn getcwd_answers_without_a_virtual_cwd() {
        let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::route::clear_virtual_cwd();
        let mut buf = [0 as libc::c_char; 4096];
        let answered = unsafe { getcwd(buf.as_mut_ptr(), buf.len()) };
        assert!(
            !answered.is_null(),
            "getcwd answered null: errno {}",
            errno()
        );
        let answered = unsafe { std::ffi::CStr::from_ptr(answered) };
        let answered = answered.to_str().expect("a cwd is UTF-8 here");
        assert!(answered.starts_with('/'), "the cwd is absolute: {answered}");
        // The answer NAMES the directory the process is in (dev/ino, not a
        // string compare against another resolver).
        use std::os::unix::fs::MetadataExt;
        let named = std::fs::metadata(answered).expect("the answered path exists");
        let here = std::fs::metadata(".").expect("the process cwd exists");
        assert_eq!(
            (named.dev(), named.ino()),
            (here.dev(), here.ino()),
            "getcwd answered {answered}, which is not the process cwd"
        );
    }

    /// tebako#1158: the kernel channel's raw answer IS the process cwd.
    /// This pins `kernel_cwd`'s proc_pidinfo layout constants against the
    /// running kernel — a layout drift answers Err(ENOENT) or the wrong
    /// bytes, and fails loudly here instead of degrading every macOS
    /// host-arm getcwd.
    #[cfg(target_os = "macos")]
    #[test]
    fn kernel_cwd_matches_the_process_cwd() {
        use std::os::unix::ffi::OsStrExt as _;
        let bytes = super::macos::kernel_cwd().expect("the kernel answers the cwd");
        let here = std::env::current_dir().expect("the test process has a cwd");
        assert_eq!(bytes, here.as_os_str().as_bytes());
    }

    /// The same call must keep answering the VIRTUAL cwd once a chdir into
    /// the image set one — the fix must not trade one wrong answer for the
    /// other.
    #[test]
    fn getcwd_answers_the_virtual_cwd_when_one_is_set() {
        let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::route::set_virtual_cwd("/__tfs__/work");
        let mut buf = [0 as libc::c_char; 64];
        let answered = unsafe { getcwd(buf.as_mut_ptr(), buf.len()) };
        assert!(
            !answered.is_null(),
            "getcwd answered null: errno {}",
            errno()
        );
        let answered = unsafe { std::ffi::CStr::from_ptr(answered) };
        assert_eq!(answered.to_str().unwrap(), "/__tfs__/work");
        // ERANGE when the buffer cannot hold it, never a truncation.
        let mut small = [0 as libc::c_char; 4];
        assert!(unsafe { getcwd(small.as_mut_ptr(), small.len()) }.is_null());
        assert_eq!(errno(), libc::ERANGE);
        crate::route::clear_virtual_cwd();
    }

    /// tebako#1149 contract fix: POSIX `getcwd(NULL, 0)` — the
    /// allocate-for-me case ruby's `ruby_getcwd` uses (`Dir.getwd` /
    /// `File.absolute_path` route through it). The shim must allocate the
    /// answer (`libc::malloc`; the caller frees), never ERANGE a NULL
    /// buffer. Pre-fix this arm answered ERANGE for every virtual cwd,
    /// which is exactly the crash in the issue. The pointer is consumed
    /// with `libc::free` — the caller-ownership contract itself.
    #[test]
    fn getcwd_null_buf_allocates_the_virtual_cwd_answer() {
        let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::route::clear_virtual_cwd();
        crate::route::set_virtual_cwd("/__tfs__/work");
        let answered = unsafe { getcwd(std::ptr::null_mut(), 0) };
        assert!(
            !answered.is_null(),
            "getcwd(NULL, 0) answered null: errno {}",
            errno()
        );
        let answered_str = unsafe { std::ffi::CStr::from_ptr(answered) };
        assert_eq!(answered_str.to_str().unwrap(), "/__tfs__/work");
        // Caller ownership: the answer is a malloc copy, freed here with
        // the C library's own free exactly like ruby_getcwd does.
        unsafe { libc::free(answered.cast()) };
        // A NULL buf with a generous size allocates that size and still
        // answers the string; a NULL buf with a too-small size keeps the
        // caller-buffer arm's ERANGE rule (never a truncation).
        let big = unsafe { getcwd(std::ptr::null_mut(), 4096) };
        assert!(!big.is_null(), "errno {}", errno());
        assert_eq!(
            unsafe { std::ffi::CStr::from_ptr(big) }.to_str().unwrap(),
            "/__tfs__/work"
        );
        unsafe { libc::free(big.cast()) };
        assert!(unsafe { getcwd(std::ptr::null_mut(), 4) }.is_null());
        assert_eq!(errno(), libc::ERANGE);
        crate::route::clear_virtual_cwd();
    }

    /// tebako#1057: a stat on a landed dlmap-tree copy answers the
    /// HOST copy's own stat — the engine's dlmap redirect answers the
    /// image entry, whose memfs RawStat carries no dev/ino, and a
    /// zeroed pair spins every consumer whose walk keys on (st_dev,
    /// st_ino) — a spawned child parked in libc's getcwd fallback walk
    /// on macOS (the metanorma html-xml check's 1200s timeouts). The
    /// never-landed tail keeps the image's answer (the redirect's
    /// contract).
    #[test]
    fn stat_on_a_landed_dlmap_copy_answers_the_host() {
        use std::io::Write as _;
        let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("img.zip");
        let mut zw = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("content/data.bin", opts).unwrap();
        zw.write_all(&[b'X'; 1024]).unwrap();
        zw.start_file("content/ghost.bin", opts).unwrap();
        zw.write_all(&[b'Y'; 64]).unwrap();
        zw.finish().unwrap();

        let mp = format!("/tfsstat{}", std::process::id());
        let m = tfs::mount::build_from_file(zip_path.to_str().unwrap(), &mp).unwrap();
        let handle = tfs::context::context()
            .write()
            .unwrap()
            .mount_checked(m)
            .unwrap();

        // The landed copy: the dl tree on disk, spelling the image path
        // under the marker dir.
        let dl = dir.path().join("tebako-dl-a1b2c3");
        let copy = dl.join(mp.trim_start_matches('/')).join("content/data.bin");
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        std::fs::write(&copy, vec![b'X'; 1024]).unwrap();

        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        let cp = std::ffi::CString::new(copy.to_str().unwrap()).unwrap();
        let rc = unsafe { stat(cp.as_ptr(), &mut st) };
        assert_eq!(rc, 0, "stat errno: {}", errno());
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            let real = std::fs::metadata(&copy).unwrap();
            assert_eq!(
                st.st_ino,
                real.ino(),
                "the landed copy answers its own inode"
            );
        }

        // The never-landed spelling keeps the image's answer (rc 0,
        // size from the image) — the redirect's contract holds.
        let ghost = dl
            .join(mp.trim_start_matches('/'))
            .join("content/ghost.bin");
        let gp = std::ffi::CString::new(ghost.to_str().unwrap()).unwrap();
        let rc = unsafe { stat(gp.as_ptr(), &mut st) };
        assert_eq!(
            rc,
            0,
            "the image answers a never-landed tail: errno {}",
            errno()
        );

        tfs::context::context()
            .write()
            .unwrap()
            .unmount_handle(handle)
            .unwrap();
        drop(dir);
    }

    /// tebako#851: while a transport fetch is in flight the interposed
    /// surface must pass straight through to the host — the process-wide
    /// guard (not thread-local: the resolver runs on its own thread) is
    /// the gate, and it must win over a live boot.
    #[test]
    fn a_transport_fetch_forces_host_passthrough() {
        let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        assert!(!crate::route::in_transport());
        {
            let _g = crate::route::TransportGuard::enter();
            assert!(crate::route::in_transport());
        }
        assert!(!crate::route::in_transport());
        // Nested entries keep the window open until the last exits.
        let a = crate::route::TransportGuard::enter();
        let b = crate::route::TransportGuard::enter();
        drop(a);
        assert!(crate::route::in_transport());
        drop(b);
        assert!(!crate::route::in_transport());
    }

    /// tebako#1247: the `readlinkat` export routes the (dirfd, path) pair
    /// through the *at-family gate into `readlink`'s stored-target body —
    /// a covered link answers the image's target (bun imports the *at
    /// spelling, so a VFS path resolved through it must not escape the
    /// interposition), and a HOST link passes the original pair to libc
    /// verbatim. POSIX readlink never NUL-terminates: the answer is the
    /// returned count. Linux-only: the symbol itself does not exist on
    /// macOS.
    #[cfg(target_os = "linux")]
    #[test]
    fn readlinkat_routes_the_image_and_passes_the_host_through() {
        let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        // The image tree: a payload file and a link to it (the zip fixture
        // writer cannot express links — limnifs carries them, exactly like
        // route.rs's symlink seam).
        let root = dir.path().join("tree");
        std::fs::create_dir_all(root.join("lib/tool")).unwrap();
        std::fs::write(root.join("lib/tool/run.sh"), b"#!/bin/sh\necho rlat-ok\n").unwrap();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::os::unix::fs::symlink("../lib/tool/run.sh", root.join("bin/tool")).unwrap();
        let artifact = limnifs_write::write_directory_with_config(
            &root,
            &limnifs_write::WriteConfig::default_v0_1(),
        )
        .unwrap();
        let mut image = artifact.bytes;
        for slab in &artifact.slabs {
            image.extend_from_slice(&slab.bytes);
        }
        let img = dir.path().join("rlat.tfs");
        std::fs::write(&img, &image).unwrap();
        let mp = format!("/tfsrlat{}", std::process::id());
        let m = tfs::mount::build_from_file(img.to_str().unwrap(), &mp).unwrap();
        let handle = tfs::context::context()
            .write()
            .unwrap()
            .mount_checked(m)
            .unwrap();

        let link = std::ffi::CString::new(format!("{mp}/bin/tool")).unwrap();
        let mut buf = [0 as libc::c_char; 256];
        let n = unsafe { readlinkat(libc::AT_FDCWD, link.as_ptr(), buf.as_mut_ptr(), buf.len()) };
        assert!(n > 0, "readlinkat on the image link failed: {}", errno());
        assert_eq!(
            // SAFETY: buf holds n written bytes per the call above.
            unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), n as usize) },
            b"../lib/tool/run.sh",
            "the image's stored target answers, verbatim"
        );

        // The host pass-through: the original (dirfd, path) pair reaches
        // libc untouched — a HOST link answers its own target.
        std::fs::write(dir.path().join("target"), b"x").unwrap();
        std::os::unix::fs::symlink("target", dir.path().join("host-link")).unwrap();
        let host =
            std::ffi::CString::new(dir.path().join("host-link").to_str().unwrap().to_string())
                .unwrap();
        let n = unsafe { readlinkat(libc::AT_FDCWD, host.as_ptr(), buf.as_mut_ptr(), buf.len()) };
        assert!(n > 0, "readlinkat on the host link failed: {}", errno());
        assert_eq!(
            unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), n as usize) },
            b"target"
        );

        tfs::context::context()
            .write()
            .unwrap()
            .unmount_handle(handle)
            .unwrap();
    }

    /// The guard gate: a fork child never enters the engine (`None` is
    /// every shim's "pass through to the real libc / fail safe" answer);
    /// a normal thread enters, and re-entrancy still answers `None`. Both
    /// arms are exercised through `engine_call_inner`'s explicit flag
    /// input so this test never mutates process-global state (a global
    /// flag set here would race the sibling route tests that enter
    /// through `engine_call`).
    #[test]
    fn fork_child_gate_short_circuits_engine_call() {
        let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(engine_call_inner(true, || 42), None);
        assert_eq!(engine_call_inner(false, || 42), Some(42));
    }

    /// The atfork wiring, for real: register, `fork`, and have the CHILD
    /// answer whether the handler armed the flag. The child's post-fork
    /// work is one atomic load and `_exit` (async-signal-safe in
    /// practice); the parent asserts the exit code. The flag is set
    /// copy-on-write in the child's address space only — the parent's
    /// flag stays clear, so no sibling test is affected. Repeated
    /// registration across test runs is harmless (the handlers all set
    /// the same flag, and nothing else in this process forks).
    #[test]
    fn atfork_child_handler_arms_the_flag() {
        let _guard = crate::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        register_fork_guard();
        // SAFETY: plain fork; the child's post-fork work is an atomic
        // load + _exit, both safe after fork in a threaded process.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0, "fork failed: {}", std::io::Error::last_os_error());
        if pid == 0 {
            let rc = if IN_FORK_CHILD.load(Ordering::Relaxed) {
                0
            } else {
                42
            };
            // SAFETY: plain libc call; never returns.
            unsafe { libc::_exit(rc) };
        }
        let mut status = 0;
        // SAFETY: pid is our child; status is a writable out-parameter.
        assert_eq!(unsafe { libc::waitpid(pid, &mut status, 0) }, pid);
        assert!(libc::WIFEXITED(status), "child did not exit normally");
        assert_eq!(
            libc::WEXITSTATUS(status),
            0,
            "fork child saw the guard flag clear"
        );
    }

    /// tebako#1304: the nested package target probe recognizes only a
    /// file carrying a tpkg trailer — a plain executable/script is not a
    /// package target and keeps the ordinary child hardening.
    #[test]
    fn package_targets_are_recognized_by_their_tpkg_trailer() {
        let dir =
            std::env::temp_dir().join(format!("tfs-preload-pkg-target-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let plain = dir.join("plain.sh");
        std::fs::write(&plain, b"#!/bin/sh\necho hi\n").unwrap();
        let plain_c = CString::new(plain.to_string_lossy().as_bytes()).unwrap();
        assert!(!is_package_target(&plain_c));

        let pkg = dir.join("inner-package");
        {
            use std::io::Write as _;
            let mut file = std::fs::File::create(&pkg).unwrap();
            file.write_all(b"payloadbytes").unwrap();
            let manifest = tpkg::Manifest {
                slots: vec![tpkg::Slot::new(0, 12, tpkg::TPKG_FORMAT_ZIP, "/")],
                ..Default::default()
            };
            tpkg::write_to(&mut file, &manifest).unwrap();
        }
        let pkg_c = CString::new(pkg.to_string_lossy().as_bytes()).unwrap();
        assert!(is_package_target(&pkg_c));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The nested-boot env rebuild drops exactly the named entries and
    /// keeps every other variable byte-for-byte.
    #[test]
    fn envp_without_names_drops_the_named_entries() {
        let entries = [
            CString::new("KEEP=1").unwrap(),
            CString::new("TEBAKO_TFS_MOUNTS=/outer:/:/").unwrap(),
            CString::new("LD_PRELOAD=/cache/shim.so").unwrap(),
            CString::new("ALSO_KEEP=a=b").unwrap(),
        ];
        let mut ptrs: Vec<*mut c_char> = entries.iter().map(|s| s.as_ptr().cast_mut()).collect();
        ptrs.push(std::ptr::null_mut());
        let out = unsafe {
            envp_without_names(
                ptrs.as_ptr(),
                &[b"TEBAKO_TFS_MOUNTS".as_slice(), b"LD_PRELOAD".as_slice()],
            )
        };
        let got: Vec<String> = out.ptrs[..out.ptrs.len() - 1]
            .iter()
            .map(|p| unsafe { CStr::from_ptr(*p) }.to_str().unwrap().to_string())
            .collect();
        assert_eq!(got, vec!["KEEP=1".to_string(), "ALSO_KEEP=a=b".to_string()]);
    }
}
