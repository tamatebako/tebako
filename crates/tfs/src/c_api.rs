//! The `tebako_fs_*` C ABI: extern "C" exports over the safe context.
//!
//! Together with `c_api_embed.rs` (the handle-based `tebako_img_*`
//! embedding ABI) this is the only unsafe surface in the crate — the
//! modules that touch raw pointers. Every export: validates arguments
//! (NULL → EINVAL), runs the safe implementation, and reports through
//! the thread-local errno channel (0 on success).
//!
//! String arguments are converted losslessly only when they are valid
//! UTF-8; non-UTF-8 paths fail with EINVAL (v1 limitation, matching every
//! real fixture; the C++ side treats paths as byte strings).

use std::ffi::{c_char, c_void, CStr};

use crate::backend::EntryType;
use crate::context::{context, TebakoCDirent, TEBAKO_FD_FLAG};
use crate::errno::{get_errno, set_errno, strerror};
use crate::mount;
use crate::policy::{HostAccess, HostMountSpec, HostPolicy, PolicyDefault};

/// Convert a borrowed C string argument to &str (EINVAL on NULL/non-UTF-8).
///
/// # Safety
/// `ptr` must be NULL or point to a valid NUL-terminated string that
/// outlives the call.
unsafe fn path_arg<'a>(ptr: *const c_char) -> Result<&'a str, i32> {
    if ptr.is_null() {
        return Err(libc::EINVAL);
    }
    // SAFETY: per the caller contract above.
    let cstr = unsafe { CStr::from_ptr(ptr) };
    cstr.to_str().map_err(|_| libc::EINVAL)
}

/// Anchor a VFS path at the caller's working directory (spec 08 §3).
///
/// Grants bind canonical and are therefore absolute, so a relative spelling
/// matched none of them: under a deny default a payload's own
/// `File.write("out.adoc")` was refused while the same file named absolutely
/// was allowed (tebako#921). The anchor lives HERE, at the ABI entry, and
/// never inside the policy check: a linked runtime reaches this surface with
/// no interposition armed, while a process with the preload shim cannot call
/// `getcwd` at all without recursing into the shim's own replacement
/// (tebako#920).
///
/// Windows drive-relative spellings ("C:foo") stay untouched — they name a
/// directory on that drive, not a file under the cwd, and the engine's own
/// normalization owns that grammar.
fn anchor_vfs_path(path: &str) -> std::borrow::Cow<'_, str> {
    let absolute = path.starts_with('/')
        || path.starts_with('\\')
        || (cfg!(windows) && path.as_bytes().get(1) == Some(&b':'));
    if absolute {
        return std::borrow::Cow::Borrowed(path);
    }
    match std::env::current_dir() {
        Ok(cwd) => std::borrow::Cow::Owned(cwd.join(path).to_string_lossy().into_owned()),
        Err(_) => std::borrow::Cow::Borrowed(path),
    }
}

/// Convert an OPTIONAL borrowed C string argument to Option<&str>
/// (NULL → None; non-UTF-8 → EINVAL).
///
/// # Safety
/// `ptr` must be NULL or point to a valid NUL-terminated string that
/// outlives the call.
unsafe fn optional_path_arg<'a>(ptr: *const c_char) -> Result<Option<&'a str>, i32> {
    if ptr.is_null() {
        return Ok(None);
    }
    // SAFETY: per the caller contract above.
    let cstr = unsafe { CStr::from_ptr(ptr) };
    cstr.to_str().map(Some).map_err(|_| libc::EINVAL)
}

/// Map the TEBAKO_MOUNT_* flag word to a MountMode (EINVAL otherwise;
/// negative values wrap to huge u32 and land on EINVAL too).
#[allow(clippy::cast_sign_loss)]
fn parse_mount_mode(mode: libc::c_int) -> Result<mount::MountMode, i32> {
    match mode as u32 {
        mount::TEBAKO_MOUNT_RO => Ok(mount::MountMode::ReadOnly),
        mount::TEBAKO_MOUNT_COW => Ok(mount::MountMode::Cow),
        mount::TEBAKO_MOUNT_RW => Ok(mount::MountMode::ReadWrite),
        _ => Err(libc::EINVAL),
    }
}

fn fail(err: i32) -> i32 {
    set_errno(err);
    -1
}

// ---------------------------------------------------------------------
// The engine-IO guard (tebako#964; spec 22 §3.6's exe-shape seam)
// ---------------------------------------------------------------------

/// A materialization body runs INSIDE the engine with the context lock
/// held, and its host writes (the dlmap cache's extraction) re-enter the
/// interposed family when the exe shape arms the family in-process.
/// Unmarked, that re-entry is a recursive context-lock acquisition in
/// the single-copy link (the probe's deadlock, tebako#964) and a
/// dlmap-prefix redirect of the engine's own cache tree in the two-copy
/// exe — the extract's `File::create` lands in the FAMILY's copy of the
/// cache while the caller is handed the phantom path its own copy never
/// wrote (the runtime's `cannot open shared object file` on the
/// materialized name, tebako-runtime-ruby#306).
///
/// The family's own `IN_ENGINE` cannot see these bodies: in the exe
/// shape the family and this C ABI are different scoped copies of the
/// same engine. The guard state therefore lives in exactly one place per
/// process — the preload crate exports `tebako_engine_io_enter` /
/// `tebako_engine_io_leave`, and the family's engine gate checks the
/// depth alongside `IN_ENGINE` ("engine IO is host IO by definition").
/// Every tfs copy resolves the pair once by `dlsym(RTLD_DEFAULT)` — the
/// `tebako_preload_init` precedent (tebako-driver's exe_shape). A
/// process without the family linked resolves nothing and the guard is
/// inert: nothing interposes, nothing needs marking.
///
/// Only the materialization family holds the guard: the extraction
/// writes are process-internal and never policy-gated (the tebako#502
/// contract), which is exactly the set of bodies whose host IO under
/// the lock can re-enter the family.
struct EngineIoGuard {
    leave: Option<unsafe extern "C" fn()>,
}

impl Drop for EngineIoGuard {
    fn drop(&mut self) {
        if let Some(leave) = self.leave {
            // SAFETY: resolved from the paired export; balances the
            // guard's enter.
            unsafe { leave() };
        }
    }
}

#[cfg(unix)]
fn engine_io_guard() -> EngineIoGuard {
    use std::sync::OnceLock;
    static PAIR: OnceLock<(
        Option<unsafe extern "C" fn()>,
        Option<unsafe extern "C" fn()>,
    )> = OnceLock::new();
    let (enter, leave) = PAIR.get_or_init(|| {
        // SAFETY: `RTLD_DEFAULT` is the documented pseudo-handle for the
        // global scope; the resolved value is the preload's exported
        // `unsafe`-free enter/leave, or null (absent family).
        unsafe {
            let resolve = |name: &std::ffi::CStr| {
                let p = libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr());
                (!p.is_null())
                    .then(|| std::mem::transmute::<*mut c_void, unsafe extern "C" fn()>(p))
            };
            (
                resolve(c"tebako_engine_io_enter"),
                resolve(c"tebako_engine_io_leave"),
            )
        }
    });
    match (enter, leave) {
        (Some(enter), Some(leave)) => {
            // SAFETY: the export's contract; balanced by the guard's drop.
            unsafe { enter() };
            EngineIoGuard {
                leave: Some(*leave),
            }
        }
        _ => EngineIoGuard { leave: None },
    }
}

#[cfg(not(unix))]
fn engine_io_guard() -> EngineIoGuard {
    // The file-IO family is POSIX; no shim ever shares a windows process
    // with this C ABI, so there is nothing to mark.
    EngineIoGuard { leave: None }
}

// ===================================================================
// Lifecycle Management
// ===================================================================

/// `tebako_fs_init_from_file`: mount an archive file (format auto-detected).
///
/// # Safety
/// C ABI entry point: pointer arguments must follow the C contract.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_init_from_file(
    archive_path: *const c_char,
    mount_point: *const c_char,
) -> libc::c_int {
    tebako_fs_init_from_file_at(archive_path, 0, 0, mount_point)
}

/// `tebako_fs_init_from_file_at`: mount a region of a file.
///
/// # Safety
/// C ABI entry point: pointer arguments must follow the C contract.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_init_from_file_at(
    archive_path: *const c_char,
    offset: u64,
    length: u64,
    mount_point: *const c_char,
) -> libc::c_int {
    let (archive_path, mount_point) = match (unsafe { path_arg(archive_path) }, unsafe {
        path_arg(mount_point)
    }) {
        (Ok(a), Ok(m)) => (a, m),
        _ => return fail(libc::EINVAL),
    };
    if mount_point.is_empty() {
        return fail(libc::EINVAL);
    }
    // Reading the image off the host is a host-passthrough decision:
    // the policy gates it (spec 08; a no-op under the default open policy).
    if let Err(e) = context()
        .read()
        .unwrap()
        .host_check(archive_path, HostAccess::Ro)
    {
        return fail(e);
    }
    let mount = match mount::build_from_file_at(archive_path, offset, length, mount_point) {
        Ok(m) => m,
        Err(e) => return fail(e),
    };
    match context().write().unwrap().init_mount(mount) {
        Ok(()) => {
            set_errno(0);
            0
        }
        Err(e) => fail(e),
    }
}

/// `tebako_fs_init`: mount an archive from memory.
///
/// # Safety
/// `data` must point to `size` readable bytes (the image is copied).
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_init(
    data: *const c_void,
    size: usize,
    mount_point: *const c_char,
) -> libc::c_int {
    if data.is_null() || size == 0 {
        return fail(libc::EINVAL);
    }
    let mount_point = match unsafe { path_arg(mount_point) } {
        Ok(m) => m,
        Err(e) => return fail(e),
    };
    if mount_point.is_empty() {
        return fail(libc::EINVAL);
    }
    // SAFETY: caller guarantees data/size validity; we copy immediately.
    let data = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size) };
    let mount = match mount::build_from_memory(data, mount_point) {
        Ok(m) => m,
        Err(e) => return fail(e),
    };
    match context().write().unwrap().init_mount(mount) {
        Ok(()) => {
            set_errno(0);
            0
        }
        Err(e) => fail(e),
    }
}

/// `tebako_fs_unmount`: unmount everything; safe to call repeatedly.
///
/// # Safety
/// C ABI entry point.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_unmount() {
    context().write().unwrap().unmount();
    set_errno(0);
}

/// `tebako_is_initialized`.
///
/// # Safety
/// C ABI entry point.
#[no_mangle]
pub unsafe extern "C" fn tebako_is_initialized() -> libc::c_int {
    i32::from(context().read().unwrap().is_mounted())
}

// ===================================================================
// File Operations
// ===================================================================

/// `tebako_fs_open` (read-only; fds carry TEBAKO_FD_FLAG).
///
/// # Safety
/// C ABI entry point: `path` must be a valid C string.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_open(path: *const c_char, flags: libc::c_int) -> libc::c_int {
    let path = match unsafe { path_arg(path) } {
        Ok(p) => anchor_vfs_path(p),
        Err(e) => return fail(e),
    };
    let path = path.as_ref();
    match context().write().unwrap().open(path, flags) {
        Ok(fd) => {
            set_errno(0);
            fd
        }
        Err(e) => fail(e),
    }
}

/// `tebako_fs_read`.
///
/// # Safety
/// `buf` must be writable for `count` bytes.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_read(
    fd: libc::c_int,
    buf: *mut c_void,
    count: usize,
) -> libc::ssize_t {
    if buf.is_null() && count > 0 {
        return fail(libc::EINVAL) as libc::ssize_t;
    }
    // SAFETY: caller guarantees buf/count validity.
    let buf = unsafe { std::slice::from_raw_parts_mut(buf.cast::<u8>(), count) };
    match context().write().unwrap().read(fd, buf) {
        Ok(n) => {
            set_errno(0);
            n as libc::ssize_t
        }
        Err(e) => fail(e) as libc::ssize_t,
    }
}

/// `tebako_fs_pread` (fd position untouched).
///
/// # Safety
/// `buf` must be writable for `nbyte` bytes.
// i64::from(off_t) is identity on LP64 but a real widening in the mingw
// CRT (off_t = i32) — the allow is platform-lint noise, not dead code.
#[allow(clippy::useless_conversion)]
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_pread(
    fd: libc::c_int,
    buf: *mut c_void,
    nbyte: usize,
    offset: libc::off_t,
) -> libc::ssize_t {
    if buf.is_null() && nbyte > 0 {
        return fail(libc::EINVAL) as libc::ssize_t;
    }
    let buf = unsafe { std::slice::from_raw_parts_mut(buf.cast::<u8>(), nbyte) };
    // the engine works in i64 offsets; the ABI's off_t is platform-sized
    // (i32 in the mingw CRT).
    match context().write().unwrap().pread(fd, buf, i64::from(offset)) {
        Ok(n) => {
            set_errno(0);
            n as libc::ssize_t
        }
        Err(e) => fail(e) as libc::ssize_t,
    }
}

/// `tebako_fs_map_extent`: the POSIX map tier's direct-map answer for an
/// open embedded fd (spec 20 §10.3) — the archive file and the absolute
/// host file offset of a page-aligned image extent covering
/// `[offset, offset + len)` of the fd's file, when one exists.
///
/// Returns 0 on success (the archive path NUL-terminated into `archive`,
/// the host offset into `out_offset`, the mapped length into `out_len`),
/// -1 on failure with errno set: `EINVAL` bad arguments, `EBADF` unknown
/// fd, `ERANGE` the path does not fit `archive_cap`, `ENOTSUP` the named
/// fallback (no index, no aligned extent, a transform above the image,
/// a range crossing the extent, or an unmappable offset — the caller
/// keeps the read-and-fill mapping).
///
/// # Safety
/// `archive` must be writable for `archive_cap` bytes; `out_offset` and
/// `out_len` must be writable.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_map_extent(
    fd: libc::c_int,
    offset: u64,
    len: u64,
    archive: *mut libc::c_char,
    archive_cap: usize,
    out_offset: *mut u64,
    out_len: *mut u64,
) -> libc::c_int {
    if archive.is_null() || out_offset.is_null() || out_len.is_null() || archive_cap == 0 {
        return fail(libc::EINVAL);
    }
    match context().read().unwrap().map_extent(fd, offset, len) {
        Ok((path, extent)) => {
            let bytes = path.as_bytes();
            if bytes.len() + 1 > archive_cap {
                return fail(libc::ERANGE);
            }
            // SAFETY: `archive` is writable for `archive_cap` bytes and
            // the length check above fits the path plus its NUL.
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), archive.cast::<u8>(), bytes.len());
                *archive.add(bytes.len()) = 0;
                *out_offset = extent.offset;
                *out_len = extent.len;
            }
            set_errno(0);
            0
        }
        Err(e) => fail(e),
    }
}

/// `tebako_fs_lseek`.
///
/// # Safety
/// C ABI entry point.
// i64::from(off_t): see tebako_fs_pread — platform-lint noise, not dead code.
#[allow(clippy::useless_conversion)]
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_lseek(
    fd: libc::c_int,
    offset: libc::off_t,
    whence: libc::c_int,
) -> libc::off_t {
    match context()
        .write()
        .unwrap()
        .lseek(fd, i64::from(offset), whence)
    {
        Ok(pos) => {
            set_errno(0);
            pos as libc::off_t
        }
        Err(e) => fail(e) as libc::off_t,
    }
}

/// `tebako_fs_close`.
///
/// # Safety
/// C ABI entry point.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_close(fd: libc::c_int) -> libc::c_int {
    match context().write().unwrap().close(fd) {
        Ok(()) => {
            set_errno(0);
            0
        }
        Err(e) => fail(e),
    }
}

// ===================================================================
// Directory Operations
// ===================================================================

/// `tebako_fs_opendir`.
///
/// # Safety
/// C ABI entry point: `path` must be a valid C string.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_opendir(path: *const c_char) -> *mut c_void {
    let path = match unsafe { path_arg(path) } {
        Ok(p) => anchor_vfs_path(p),
        Err(e) => {
            fail(e);
            return std::ptr::null_mut();
        }
    };
    let path = path.as_ref();
    match context().write().unwrap().opendir(path) {
        Ok(id) => {
            set_errno(0);
            id as *mut c_void
        }
        Err(e) => {
            fail(e);
            std::ptr::null_mut()
        }
    }
}

/// `tebako_fs_readdir` (pointer valid until next readdir/closedir).
///
/// # Safety
/// `dir` must be a handle from tebako_fs_opendir.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_readdir(dir: *mut c_void) -> *mut TebakoCDirent {
    if dir.is_null() {
        fail(libc::EBADF);
        return std::ptr::null_mut();
    }
    let mut ctx = context().write().unwrap();
    match ctx.readdir_abi(dir as usize) {
        Ok(true) => {
            set_errno(0);
            ctx.dir_current_ptr(dir as usize) as *mut TebakoCDirent
        }
        Ok(false) => {
            set_errno(0);
            std::ptr::null_mut()
        }
        Err(e) => {
            fail(e);
            std::ptr::null_mut()
        }
    }
}

/// `tebako_fs_closedir`.
///
/// # Safety
/// `dir` must be a handle from tebako_fs_opendir.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_closedir(dir: *mut c_void) -> libc::c_int {
    if dir.is_null() {
        return fail(libc::EBADF);
    }
    match context().write().unwrap().closedir(dir as usize) {
        Ok(()) => {
            set_errno(0);
            0
        }
        Err(e) => fail(e),
    }
}

/// `tebako_fs_dir_is_embedded`: registry-membership test.
///
/// # Safety
/// C ABI entry point.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_dir_is_embedded(dir: *mut c_void) -> libc::c_int {
    if dir.is_null() {
        return 0;
    }
    i32::from(context().read().unwrap().dir_is_embedded(dir as usize))
}

// ===================================================================
// Metadata Operations
// ===================================================================

/// The stat ABI the C consumers read (include/tebako/fs/c_api.h is the
/// single authority — keep these in lockstep; the layout asserts make
/// any drift a compile error on this side, exactly like the header's
/// `_Static_assert`s on theirs).
///
/// Windows pins the CRT `__stat64` layout (64-bit st_size, 56 bytes
/// with natural 8-byte alignment of the i64 fields): "struct stat"
/// means different structs to different CRT consumers (plain `stat`
/// has a 32-bit st_size; ruby's `stati128` a 64-bit one), which is how
/// the 2026-08-01 msys boot-smoke class happened (writer emitted
/// stat64, shims read plain stat, st_size landed on padding).
#[cfg(windows)]
#[repr(C)]
pub struct TebakoStat {
    // The fields are pub exactly like the C struct's (all C struct fields
    // are public; the header's own example reads st.st_size/st.st_mode) —
    // Rust consumers (tfs-cli, tebako-pkg) read them the same way.
    pub st_dev: u32,
    pub st_ino: u16,
    pub st_mode: u16,
    pub st_nlink: i16,
    pub st_uid: i16,
    pub st_gid: i16,
    pub st_rdev: u32,
    pub st_size: i64,
    pub st_atime: i64,
    pub st_mtime: i64,
    pub st_ctime: i64,
}

#[cfg(windows)]
const _: () = {
    assert!(std::mem::size_of::<TebakoStat>() == 56);
    assert!(std::mem::offset_of!(TebakoStat, st_size) == 24);
    assert!(std::mem::offset_of!(TebakoStat, st_mtime) == 40);
};

/// POSIX: the platform's own `struct stat` — the platform libc is the
/// authority and the libc crate mirrors it exactly.
#[cfg(not(windows))]
pub type TebakoStat = libc::stat;

/// Fill a caller's `struct tebako_stat` from a RawStat (zeroed first, like C++).
// The S_IF* constant widths differ per platform (u16 on macOS, u32 on
// Linux): the widening `as u32` is required on macOS and an identity cast
// on Linux, so the platform-dependent unnecessary_cast lint is allowed
// here deliberately.
#[allow(clippy::unnecessary_cast)]
fn fill_stat(st: *mut TebakoStat, raw: &crate::backend::RawStat) -> i32 {
    // SAFETY: caller guarantees `st` points to a valid struct tebako_stat.
    let out = unsafe { &mut *st };
    *out = unsafe { std::mem::zeroed() };
    let type_bits: u32 = match raw.entry_type {
        EntryType::File => libc::S_IFREG as u32,
        EntryType::Directory => libc::S_IFDIR as u32,
        // A link is a stat-able entry (spec 11 §9): S_IFLNK with the
        // target's length as st_size, the way POSIX lstat reports it.
        EntryType::Symlink => crate::backend::S_IFLNK,
        // Still EINVAL for devices/pipes: the VFS holds no such entries
        // for a consumer to act on.
        EntryType::Other => return libc::EINVAL,
    };
    // st_mode is mode_t on unix and wasi (u32), u16 in the pinned
    // windows tebako_stat.
    #[cfg(any(unix, target_os = "wasi"))]
    {
        out.st_mode = (type_bits | raw.perms) as libc::mode_t;
    }
    #[cfg(windows)]
    {
        out.st_mode = (type_bits | raw.perms) as u16;
    }
    out.st_size = raw.size as _;
    #[cfg(not(target_os = "wasi"))]
    {
        out.st_mtime = raw.mtime as _;
    }
    // wasi-libc's struct stat carries timespecs (`st_mtim`), not the
    // `st_mtime` alias the unix/windows structs expose.
    #[cfg(target_os = "wasi")]
    {
        out.st_mtim = libc::timespec {
            tv_sec: raw.mtime as _,
            tv_nsec: 0,
        };
    }
    out.st_nlink = 1 as _;
    0
}

/// `tebako_fs_stat`. POSIX stat: a symlink entry is followed (spec 11
/// §9) and the target's metadata answers. `ELOOP` past the hop bound.
///
/// # Safety
/// `path` must be a valid C string; `st` must point to a valid struct tebako_stat.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_stat(path: *const c_char, st: *mut TebakoStat) -> libc::c_int {
    if st.is_null() {
        return fail(libc::EINVAL);
    }
    let path = match unsafe { path_arg(path) } {
        Ok(p) => anchor_vfs_path(p),
        Err(e) => return fail(e),
    };
    let path = path.as_ref();
    match context().read().unwrap().stat_following(path) {
        Ok(raw) => {
            let rc = fill_stat(st, &raw);
            set_errno(rc);
            if rc == 0 {
                0
            } else {
                -1
            }
        }
        Err(e) => fail(e),
    }
}

/// `tebako_fs_lstat`. POSIX lstat: the entry itself answers — a symlink
/// reports `S_IFLNK` with the target's length as `st_size`, never the
/// target's metadata.
///
/// # Safety
/// `path` must be a valid C string; `st` must point to a valid struct tebako_stat.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_lstat(path: *const c_char, st: *mut TebakoStat) -> libc::c_int {
    if st.is_null() {
        return fail(libc::EINVAL);
    }
    let path = match unsafe { path_arg(path) } {
        Ok(p) => anchor_vfs_path(p),
        Err(e) => return fail(e),
    };
    let path = path.as_ref();
    match context().read().unwrap().stat(path) {
        Ok(raw) => {
            let rc = fill_stat(st, &raw);
            set_errno(rc);
            if rc == 0 {
                0
            } else {
                -1
            }
        }
        Err(e) => fail(e),
    }
}

/// `tebako_fs_readlink`. Copies a symlink's stored target into `buf`
/// (NUL-terminated) and answers the target's length, or -1 with EINVAL
/// when the entry is not a link. A buffer that cannot hold the target
/// and its NUL answers -1 with ERANGE — never a silent truncation, so
/// a caller that trusts the answer cannot act on a path that is not
/// the stored one.
///
/// # Safety
/// `path` must be a valid C string; `buf` must point to `size` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_readlink(
    path: *const c_char,
    buf: *mut c_char,
    size: usize,
) -> libc::ssize_t {
    if buf.is_null() {
        return fail(libc::EINVAL) as libc::ssize_t;
    }
    let path = match unsafe { path_arg(path) } {
        Ok(p) => anchor_vfs_path(p),
        Err(e) => return fail(e) as libc::ssize_t,
    };
    let path = path.as_ref();
    match context().read().unwrap().readlink(path) {
        Ok(target) => {
            let len = target.len();
            if len >= size {
                return fail(libc::ERANGE) as libc::ssize_t;
            }
            // SAFETY: the caller guarantees `buf` holds `size` writable
            // bytes and `len < size`, so the copy and its NUL fit.
            unsafe {
                std::ptr::copy_nonoverlapping(target.as_ptr(), buf.cast::<u8>(), len);
                *buf.add(len) = 0;
            }
            len as libc::ssize_t
        }
        Err(e) => fail(e) as libc::ssize_t,
    }
}

/// `tebako_fs_fstat`.
///
/// # Safety
/// `st` must point to a valid struct tebako_stat.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_fstat(fd: libc::c_int, st: *mut TebakoStat) -> libc::c_int {
    if st.is_null() {
        return fail(libc::EINVAL);
    }
    match context().read().unwrap().fstat(fd) {
        Ok(raw) => {
            let rc = fill_stat(st, &raw);
            set_errno(rc);
            if rc == 0 {
                0
            } else {
                -1
            }
        }
        Err(e) => fail(e),
    }
}

// ===================================================================
// Path Detection
// ===================================================================

/// `tebako_path_is_embedded`.
///
/// # Safety
/// `path` must be NULL (returns 0) or a valid C string.
#[no_mangle]
pub unsafe extern "C" fn tebako_path_is_embedded(path: *const c_char) -> libc::c_int {
    if path.is_null() {
        return 0;
    }
    // SAFETY: caller guarantees a valid C string.
    let path = unsafe { CStr::from_ptr(path) };
    match path.to_str() {
        Ok(p) => i32::from(context().read().unwrap().path_is_embedded(p)),
        Err(_) => 0,
    }
}

/// `tebako_fd_is_embedded`: TEBAKO_FD_FLAG bit check.
///
/// # Safety
/// C ABI entry point.
#[no_mangle]
pub unsafe extern "C" fn tebako_fd_is_embedded(fd: libc::c_int) -> libc::c_int {
    i32::from((fd & TEBAKO_FD_FLAG) != 0)
}

// ===================================================================
// Error Handling
// ===================================================================

/// `tebako_get_errno`: the thread-local error cell.
///
/// # Safety
/// C ABI entry point.
#[no_mangle]
pub unsafe extern "C" fn tebako_get_errno() -> libc::c_int {
    get_errno()
}

/// `tebako_strerror`: static message for an errno value (do not free).
///
/// # Safety
/// C ABI entry point.
#[no_mangle]
pub unsafe extern "C" fn tebako_strerror(err: libc::c_int) -> *const c_char {
    strerror(err).as_ptr().cast()
}

// ===================================================================
// Utility Functions
// ===================================================================

/// `tebako_get_mount_point` (valid until unmount; NULL when not mounted).
///
/// # Safety
/// C ABI entry point.
#[no_mangle]
pub unsafe extern "C" fn tebako_get_mount_point() -> *const c_char {
    match context().read().unwrap().compat_mount_point() {
        Some(cs) => cs.as_ptr(),
        None => std::ptr::null(),
    }
}

/// `tebako_get_archive_path` (NULL for memory mounts / not mounted).
///
/// # Safety
/// C ABI entry point.
#[no_mangle]
pub unsafe extern "C" fn tebako_get_archive_path() -> *const c_char {
    match context().read().unwrap().compat_archive_path() {
        Some(cs) => cs.as_ptr(),
        None => std::ptr::null(),
    }
}

/// `tebako_get_backend_name` (NULL when not mounted).
///
/// # Safety
/// C ABI entry point.
#[no_mangle]
pub unsafe extern "C" fn tebako_get_backend_name() -> *const c_char {
    match context().read().unwrap().compat_backend_name() {
        Some(name) => name.as_ptr(),
        None => std::ptr::null(),
    }
}

// ===================================================================
// ABI Version
// ===================================================================

/// `tebako_fs_abi_version`: the C ABI version of this library
/// (== TEBAKO_FS_ABI_VERSION in the headers).
///
/// # Safety
/// C ABI entry point.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_abi_version() -> libc::c_int {
    1
}

// ===================================================================
// Multi-Mount Management
// ===================================================================

/// Shared tail of the mount_* exports: insert the mount, report the handle.
fn finish_mount(
    result: Result<crate::context::Mount, i32>,
    out_handle: *mut libc::c_int,
) -> libc::c_int {
    let mount = match result {
        Ok(m) => m,
        Err(e) => return fail(e),
    };
    match context().write().unwrap().mount_checked(mount) {
        Ok(handle) => {
            // SAFETY: out_handle was NULL-checked by the caller.
            unsafe { *out_handle = handle };
            set_errno(0);
            0
        }
        Err(e) => fail(e),
    }
}

/// `tebako_fs_mount_from_file`.
///
/// # Safety
/// C ABI entry point: pointer arguments must follow the C contract.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_mount_from_file(
    archive_path: *const c_char,
    mount_point: *const c_char,
    out_handle: *mut libc::c_int,
) -> libc::c_int {
    // RO mount without an overlay (the historic behavior).
    tebako_fs_mount_from_file_with_mode(
        archive_path,
        mount_point,
        mount::TEBAKO_MOUNT_RO as libc::c_int,
        std::ptr::null(),
        out_handle,
    )
}

/// `tebako_fs_mount_from_file_with_mode` (spec 11 §3, additive): mount
/// with an explicit mode — TEBAKO_MOUNT_RO (0, the default),
/// TEBAKO_MOUNT_COW (1; `overlay_dir` required, created when missing),
/// TEBAKO_MOUNT_RW (2; ENOTSUP — no in-tree backend writes in place).
///
/// # Safety
/// C ABI entry point: pointer arguments must follow the C contract.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_mount_from_file_with_mode(
    archive_path: *const c_char,
    mount_point: *const c_char,
    mode: libc::c_int,
    overlay_dir: *const c_char,
    out_handle: *mut libc::c_int,
) -> libc::c_int {
    if out_handle.is_null() {
        return fail(libc::EINVAL);
    }
    let (archive_path, mount_point) = match (unsafe { path_arg(archive_path) }, unsafe {
        path_arg(mount_point)
    }) {
        (Ok(a), Ok(m)) => (a, m),
        _ => return fail(libc::EINVAL),
    };
    if mount_point.is_empty() {
        return fail(libc::EINVAL);
    }
    // Reading the image off the host is a host-passthrough decision (spec 08).
    if let Err(e) = context()
        .read()
        .unwrap()
        .host_check(archive_path, HostAccess::Ro)
    {
        return fail(e);
    }
    let mode = match parse_mount_mode(mode) {
        Ok(m) => m,
        Err(e) => return fail(e),
    };
    // The C ABI speaks the ungated programmatic overlay form (a store
    // directory, no declared write areas — spec 24's gated form is the
    // declarative surface, bound by the resolver/driver chain).
    let overlay = match unsafe { optional_path_arg(overlay_dir) } {
        Ok(o) => o.map(mount::Overlay::new),
        Err(e) => return fail(e),
    };
    finish_mount(
        mount::build_from_file_with_mode(archive_path, mount_point, mode, overlay.as_ref()),
        out_handle,
    )
}

/// `tebako_fs_mount_from_file_at`.
///
/// # Safety
/// C ABI entry point: pointer arguments must follow the C contract.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_mount_from_file_at(
    archive_path: *const c_char,
    offset: u64,
    length: u64,
    mount_point: *const c_char,
    out_handle: *mut libc::c_int,
) -> libc::c_int {
    // RO mount without an overlay (the historic behavior).
    tebako_fs_mount_from_file_at_with_mode(
        archive_path,
        offset,
        length,
        mount_point,
        mount::TEBAKO_MOUNT_RO as libc::c_int,
        std::ptr::null(),
        out_handle,
    )
}

/// `tebako_fs_mount_from_file_at_with_mode` (spec 11 §3, additive).
///
/// # Safety
/// C ABI entry point: pointer arguments must follow the C contract.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_mount_from_file_at_with_mode(
    archive_path: *const c_char,
    offset: u64,
    length: u64,
    mount_point: *const c_char,
    mode: libc::c_int,
    overlay_dir: *const c_char,
    out_handle: *mut libc::c_int,
) -> libc::c_int {
    if out_handle.is_null() {
        return fail(libc::EINVAL);
    }
    let (archive_path, mount_point) = match (unsafe { path_arg(archive_path) }, unsafe {
        path_arg(mount_point)
    }) {
        (Ok(a), Ok(m)) => (a, m),
        _ => return fail(libc::EINVAL),
    };
    if mount_point.is_empty() {
        return fail(libc::EINVAL);
    }
    // Reading the image off the host is a host-passthrough decision (spec 08).
    if let Err(e) = context()
        .read()
        .unwrap()
        .host_check(archive_path, HostAccess::Ro)
    {
        return fail(e);
    }
    let mode = match parse_mount_mode(mode) {
        Ok(m) => m,
        Err(e) => return fail(e),
    };
    let overlay = match unsafe { optional_path_arg(overlay_dir) } {
        Ok(o) => o.map(mount::Overlay::new),
        Err(e) => return fail(e),
    };
    finish_mount(
        mount::build_from_file_at_with_mode(
            archive_path,
            offset,
            length,
            mount_point,
            mode,
            overlay.as_ref(),
        ),
        out_handle,
    )
}

/// `tebako_fs_mount_from_memory`.
///
/// # Safety
/// `data` must point to `size` readable bytes (the image is copied).
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_mount_from_memory(
    data: *const c_void,
    size: usize,
    mount_point: *const c_char,
    out_handle: *mut libc::c_int,
) -> libc::c_int {
    // RO mount without an overlay (the historic behavior).
    tebako_fs_mount_from_memory_with_mode(
        data,
        size,
        mount_point,
        mount::TEBAKO_MOUNT_RO as libc::c_int,
        std::ptr::null(),
        out_handle,
    )
}

/// `tebako_fs_mount_from_memory_with_mode` (spec 11 §3, additive).
///
/// # Safety
/// `data` must point to `size` readable bytes (the image is copied).
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_mount_from_memory_with_mode(
    data: *const c_void,
    size: usize,
    mount_point: *const c_char,
    mode: libc::c_int,
    overlay_dir: *const c_char,
    out_handle: *mut libc::c_int,
) -> libc::c_int {
    if out_handle.is_null() {
        return fail(libc::EINVAL);
    }
    if data.is_null() || size == 0 {
        return fail(libc::EINVAL);
    }
    let mount_point = match unsafe { path_arg(mount_point) } {
        Ok(m) => m,
        Err(e) => return fail(e),
    };
    if mount_point.is_empty() {
        return fail(libc::EINVAL);
    }
    let mode = match parse_mount_mode(mode) {
        Ok(m) => m,
        Err(e) => return fail(e),
    };
    let overlay = match unsafe { optional_path_arg(overlay_dir) } {
        Ok(o) => o.map(mount::Overlay::new),
        Err(e) => return fail(e),
    };
    let data = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size) };
    finish_mount(
        mount::build_from_memory_with_mode(data, mount_point, mode, overlay.as_ref()),
        out_handle,
    )
}

/// `tebako_fs_unmount_handle`.
///
/// # Safety
/// C ABI entry point.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_unmount_handle(handle: libc::c_int) -> libc::c_int {
    match context().write().unwrap().unmount_handle(handle) {
        Ok(()) => {
            set_errno(0);
            0
        }
        Err(e) => fail(e),
    }
}

// ===================================================================
// Directory positioning
// ===================================================================

/// `tebako_fs_rewinddir`.
///
/// # Safety
/// `dir` must be a handle from tebako_fs_opendir.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_rewinddir(dir: *mut c_void) {
    if dir.is_null() {
        fail(libc::EBADF);
        return;
    }
    match context().write().unwrap().rewinddir(dir as usize) {
        Ok(()) => {
            set_errno(0);
        }
        Err(e) => {
            fail(e);
        }
    }
}

/// `tebako_fs_telldir`.
///
/// # Safety
/// `dir` must be a handle from tebako_fs_opendir.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_telldir(dir: *mut c_void) -> libc::c_long {
    if dir.is_null() {
        return fail(libc::EBADF) as libc::c_long;
    }
    match context().read().unwrap().telldir(dir as usize) {
        Ok(pos) => {
            set_errno(0);
            pos as libc::c_long
        }
        Err(e) => fail(e) as libc::c_long,
    }
}

/// `tebako_fs_seekdir` (index-based cookies).
///
/// # Safety
/// `dir` must be a handle from tebako_fs_opendir.
// i64::from(c_long): see tebako_fs_pread — platform-lint noise, not dead code.
#[allow(clippy::useless_conversion)]
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_seekdir(dir: *mut c_void, pos: libc::c_long) {
    if dir.is_null() {
        fail(libc::EBADF);
        return;
    }
    match context()
        .write()
        .unwrap()
        .seekdir(dir as usize, i64::from(pos))
    {
        Ok(()) => {
            set_errno(0);
        }
        Err(e) => {
            fail(e);
        }
    }
}

// ===================================================================
// Extraction
// ===================================================================

/// `tebako_fs_extract_all`.
///
/// # Safety
/// `dest_path` must be a valid C string.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_extract_all(dest_path: *const c_char) -> libc::c_int {
    let dest = match unsafe { path_arg(dest_path) } {
        Ok(d) => d,
        Err(e) => return fail(e),
    };
    match context()
        .write()
        .unwrap()
        .extract_all(std::path::Path::new(dest))
    {
        Ok(skipped_symlinks) => {
            // The count rides the debug journal; the C ABI's int return
            // stays status-only (0/errno).
            tebako_log::log!(
                tebako_log::Level::Debug,
                "tfs",
                "extract_all done skipped_symlinks={}",
                skipped_symlinks
            );
            set_errno(0);
            0
        }
        Err(e) => fail(e),
    }
}

// ===================================================================
// Dynamic Loading Support
// ===================================================================

/// `tebako_fs_dlalias2file`: the windows bare-name alias verdict at
/// load time (spec 22 §2.1, phase W2 — the covered surface's check; the
/// patched msys `dln.c` calls this for a presented name). A BARE name
/// (no path separator, no drive qualifier) matching a boot-registered
/// `library_aliases:` declaration VERBATIM, case-insensitively, answers
/// the alias's boot-materialized absolute host path; a path-carrying or
/// undeclared name is NULL with ENOENT (host-by-default — the name
/// passes to the OS loader untouched); a registered alias whose
/// materialized copy vanished under the process is NULL with EIO (the
/// tamper case — the C side raises the §5 verdict LoadError, never a
/// host shadow). The returned string is heap-allocated with libc
/// `malloc` — the C contract says the caller releases it with `free()`
/// (the `tebako_fs_dlmap2file` ownership contract).
///
/// # Safety
/// `name` must be a valid C string.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_dlalias2file(name: *const c_char) -> *mut c_char {
    let _io = engine_io_guard();
    let name = match unsafe { path_arg(name) } {
        Ok(n) => n,
        Err(e) => {
            fail(e);
            return std::ptr::null_mut();
        }
    };
    let host = match context().read().unwrap().dlalias2file(name) {
        Ok(h) => h,
        Err(e) => {
            fail(e);
            return std::ptr::null_mut();
        }
    };
    // Allocate with libc malloc so the C caller can free() the string.
    let bytes = host.as_bytes_with_nul();
    // SAFETY: malloc'd buffer of bytes.len(); copy then hand over ownership.
    let out = unsafe { libc::malloc(bytes.len()).cast::<c_char>() };
    if out.is_null() {
        fail(libc::ENOMEM);
        return std::ptr::null_mut();
    }
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr().cast(), out, bytes.len()) };
    set_errno(0);
    out
}

/// `tebako_fs_dlmap2file`: the dlopen consumer's path (the patched
/// interpreter `dln.c` is its caller) — the load surface, so the load tier
/// may serve a self-contained module from a memfd as `/proc/self/fd/<N>`
/// on Linux (spec 22 §6, tebako#1444), and the materialized copy by name
/// otherwise. The returned string is heap-allocated with libc `malloc` —
/// the C contract says the caller releases it with `free()`.
///
/// # Safety
/// `path` must be a valid C string.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_dlmap2file(path: *const c_char) -> *mut c_char {
    let _io = engine_io_guard();
    let path = match unsafe { path_arg(path) } {
        Ok(p) => anchor_vfs_path(p),
        Err(e) => {
            fail(e);
            return std::ptr::null_mut();
        }
    };
    let path = path.as_ref();
    let host = match context().write().unwrap().dlopen_load(path) {
        Ok(h) => h,
        Err(e) => {
            fail(e);
            return std::ptr::null_mut();
        }
    };
    // Allocate with libc malloc so the C caller can free() the string.
    let bytes = host.as_bytes_with_nul();
    // SAFETY: malloc'd buffer of bytes.len(); copy then hand over ownership.
    let out = unsafe { libc::malloc(bytes.len()).cast::<c_char>() };
    if out.is_null() {
        fail(libc::ENOMEM);
        return std::ptr::null_mut();
    }
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr().cast(), out, bytes.len()) };
    set_errno(0);
    out
}

/// `tebako_fs_exec_materialize`: the exec surface's materialization —
/// same malloc/free contract as `tebako_fs_dlmap2file`. A path inside a
/// home-layout mount (the in-image manifest's
/// `identity.annotations.home`, or the shipped `java_home` alias — the
/// payload root IS a tool home)
/// materializes the mount's WHOLE tree once per process and the answer
/// is the host twin inside that tree: a home's data files
/// (lib/modules, lib/jvm.cfg) never ride a linked-library closure, so
/// the dlmap2file answer boots a java that cannot find its boot class
/// path. Any other path answers exactly like `tebako_fs_dlmap2file`.
///
/// # Safety
/// `path` must be a valid C string.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_exec_materialize(path: *const c_char) -> *mut c_char {
    let _io = engine_io_guard();
    let path = match unsafe { path_arg(path) } {
        Ok(p) => anchor_vfs_path(p),
        Err(e) => {
            fail(e);
            return std::ptr::null_mut();
        }
    };
    let path = path.as_ref();
    let host = match context().write().unwrap().exec_materialize(path) {
        Ok(h) => h,
        Err(e) => {
            fail(e);
            return std::ptr::null_mut();
        }
    };
    // Allocate with libc malloc so the C caller can free() the string.
    let bytes = host.as_bytes_with_nul();
    // SAFETY: malloc'd buffer of bytes.len(); copy then hand over ownership.
    let out = unsafe { libc::malloc(bytes.len()).cast::<c_char>() };
    if out.is_null() {
        fail(libc::ENOMEM);
        return std::ptr::null_mut();
    }
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr().cast(), out, bytes.len()) };
    set_errno(0);
    out
}

/// `tebako_fs_exec_materialize_dir`: the spawn-chdir surface
/// (tamatebako/ruby#152) — an in-image DIRECTORY's host twin. A
/// home-layout mount answers the whole-tree twin; any other mount
/// extracts the subtree into the per-process dl tmpdir once per process
/// and answers it. A path no mount covers is NULL with ENOENT (the
/// spawn's chdir passes through and the child answers honestly — the
/// exec-materialize rule); a covered-but-file path is NULL with ENOTDIR
/// (the caller falls back to the file's materialized dirname). A
/// covered-but-unheld path is host territory by the mount law (spec 08 —
/// with the setup image at `/`, every host dir): the caller's own
/// spelling after the host-policy gate, never NULL — the ruby#157
/// consumer fail-closes on NULL.
///
/// # Safety
/// `path` must be a valid C string.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_exec_materialize_dir(path: *const c_char) -> *mut c_char {
    let _io = engine_io_guard();
    let path = match unsafe { path_arg(path) } {
        Ok(p) => anchor_vfs_path(p),
        Err(e) => {
            fail(e);
            return std::ptr::null_mut();
        }
    };
    let path = path.as_ref();
    let host = match context().write().unwrap().exec_materialize_dir(path) {
        Ok(h) => h,
        Err(e) => {
            fail(e);
            return std::ptr::null_mut();
        }
    };
    // Allocate with libc malloc so the C caller can free() the string.
    let bytes = host.as_bytes_with_nul();
    // SAFETY: malloc'd buffer of bytes.len(); copy then hand over ownership.
    let out = unsafe { libc::malloc(bytes.len()).cast::<c_char>() };
    if out.is_null() {
        fail(libc::ENOMEM);
        return std::ptr::null_mut();
    }
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr().cast(), out, bytes.len()) };
    set_errno(0);
    out
}

/// `tebako_fs_exec_dyld_insertion_honored`: would the platform's
/// preload-injection environment variable reach a spawn of this host
/// file? (packed-metanorma#305; spec 22 §3.1's macOS row.)
///
/// On darwin 23 dyld silently drops `DYLD_INSERT_LIBRARIES` when the
/// target image is hardened-runtime signed without the
/// `com.apple.security.cs.allow-dyld-environment-variables` entitlement
/// (spec 22 §2's "macOS 14 insertion drop") — such a child runs without
/// the preload shim and every in-image argv operand is dead in it. The
/// interpreter's spawn hook asks per spawn: `0` means bridge the
/// embedded operand tokens to their materialized host twins instead of
/// relying on the injection. Darwin 24+ honors the insertion; ELF has no
/// entitlement plane at all (`LD_PRELOAD` always rides), so this answers
/// `1` everywhere except the one named macOS shape.
///
/// The probe never fails closed: NULL/non-UTF-8 (EINVAL), an unreadable
/// file, a non-Mach-O file, or an unparseable signature all answer `1`
/// (the pre-probe behavior — attempt the injection; the spawn's own
/// error surface stands if the file never execs).
///
/// @param path Host path of the spawn target (a materialized twin, never
///        a VFS spelling — the probe reads the real file).
/// @return 1 = the injection is honored, 0 = it is stripped (errno via
///         tebako_get_errno(): EINVAL on a NULL or non-UTF-8 argument, 0
///         otherwise — the attempt answers carry no failure detail; the
///         spawn's own error surface stands).
///
/// # Safety
/// `path` must be a valid C string.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_exec_dyld_insertion_honored(path: *const c_char) -> libc::c_int {
    let _io = engine_io_guard();
    let path = match unsafe { path_arg(path) } {
        Ok(p) => p,
        Err(e) => {
            fail(e);
            return 1;
        }
    };
    let honored = crate::macho_dyld::dyld_insertion_honored(std::path::Path::new(path));
    set_errno(0);
    libc::c_int::from(honored)
}

/// `tebako_fs_mount_of`: the mount point of the longest-prefix mount
/// covering `path` — spec 22 phase 1's mount-decision helper, so an
/// interposed dlopen error line can name the mount (the later exec
/// interposition reuses the same decision). NULL with ENOENT when no
/// mount covers the path, EINVAL on a NULL/non-UTF-8 argument. The
/// returned string is heap-allocated with libc `malloc` — the C contract
/// says the caller releases it with `free()`.
///
/// # Safety
/// `path` must be a valid C string.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_mount_of(path: *const c_char) -> *mut c_char {
    let path = match unsafe { path_arg(path) } {
        Ok(p) => anchor_vfs_path(p),
        Err(e) => {
            fail(e);
            return std::ptr::null_mut();
        }
    };
    let path = path.as_ref();
    let Some(mount_point) = context().read().unwrap().mount_point_of(path) else {
        fail(libc::ENOENT);
        return std::ptr::null_mut();
    };
    // Allocate with libc malloc so the C caller can free() the string.
    let bytes = mount_point.as_bytes();
    // SAFETY: malloc'd buffer of bytes.len() + 1; copy + NUL-terminate,
    // then hand over ownership.
    let out = unsafe { libc::malloc(bytes.len() + 1).cast::<c_char>() };
    if out.is_null() {
        fail(libc::ENOMEM);
        return std::ptr::null_mut();
    }
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr().cast(), out, bytes.len()) };
    unsafe { *out.add(bytes.len()) = 0 };
    set_errno(0);
    out
}

/// `tebako_fs_mounts`: the mount table in the `TEBAKO_TFS_MOUNTS`
/// grammar ("image[:slot]:mount,image[:slot]:mount,…" — spec 17 §2.1),
/// heap-allocated with libc malloc (the caller `free()`s it); NULL when
/// nothing file-backed is mounted. A spawned child re-establishes the
/// namespace from this — the spawn hook writes it into the child's
/// environment.
///
/// # Safety
/// C ABI entry point; the returned string must be freed with libc
/// `free()`.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_mounts() -> *mut c_char {
    let Some(env) = context().read().unwrap().mounts_env() else {
        set_errno(0);
        return std::ptr::null_mut();
    };
    let bytes = env.as_bytes_with_nul();
    // SAFETY: malloc'd buffer of bytes.len(); copy then hand over ownership.
    let out = unsafe { libc::malloc(bytes.len()).cast::<c_char>() };
    if out.is_null() {
        fail(libc::ENOMEM);
        return std::ptr::null_mut();
    }
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr().cast(), out, bytes.len()) };
    set_errno(0);
    out
}

// ===================================================================
// Host-Access Policy (Jails, spec 08)
// ===================================================================

/// `tebako_host_mount_t` from spec 08 §3: one host-mount grant
/// (docker `-v host:mount:access` semantics).
#[repr(C)]
pub struct TebakoHostMount {
    /// Host directory; realpath-canonicalized at bind time.
    pub host: *const c_char,
    /// Virtual mount point the host dir is exposed at; must be absolute.
    pub mount: *const c_char,
    /// Access grant: 0 = read-only, 1 = read-write.
    pub access: libc::c_int,
}

/// `tebako_fs_host_policy`: install the host-access policy (spec 08 §3),
/// replacing any previous one.
///
/// `default_open != 0` keeps today's pass-through as the namespace default;
/// `default_open == 0` denies every host path not covered by a mount grant
/// or an argument file. Mount sources and argument files are
/// realpath-canonicalized NOW (a missing one fails the call with its
/// errno); enforcement re-canonicalizes on each IO route, so symlinks
/// swapped in after this call resolve to their target and escapes fail.
///
/// Enforcement: the host-passthrough path of every IO route — open, stat,
/// opendir, dlmap2file, extract_all's destination, and the mount family's
/// image read — answers EACCES (denied) / EROFS (write against an ro grant)
/// instead of the ENOENT that tells the consumer to fall through to the
/// host fs. memfs mounts are unaffected. The policy is process state:
/// `tebako_fs_unmount` does NOT reset it (fail-closed). Install it after
/// the payload mounts are established — the mount family itself is
/// policy-gated once a policy is active.
///
/// # Safety
/// C ABI entry point: `mounts` must point to `n_mounts` valid entries and
/// `arg_files` to `n_arg_files` C-string pointers; either may be NULL when
/// its count is 0.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_host_policy(
    default_open: libc::c_int,
    mounts: *const TebakoHostMount,
    n_mounts: usize,
    arg_files: *const *const c_char,
    n_arg_files: usize,
) -> libc::c_int {
    if n_mounts > 0 && mounts.is_null() {
        return fail(libc::EINVAL);
    }
    if n_arg_files > 0 && arg_files.is_null() {
        return fail(libc::EINVAL);
    }
    // SAFETY: counts NULL-checked above; entries valid per the C contract.
    let mounts: &[TebakoHostMount] = if n_mounts == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(mounts, n_mounts) }
    };
    let mut specs = Vec::with_capacity(n_mounts);
    for m in mounts {
        let (host, mount) = match (unsafe { path_arg(m.host) }, unsafe { path_arg(m.mount) }) {
            (Ok(h), Ok(v)) => (h, v),
            _ => return fail(libc::EINVAL),
        };
        let access = match m.access {
            0 => HostAccess::Ro,
            1 => HostAccess::Rw,
            _ => return fail(libc::EINVAL),
        };
        specs.push(HostMountSpec {
            host: std::path::PathBuf::from(host),
            mount: mount.to_string(),
            access,
        });
    }
    // SAFETY: same contract as mounts.
    let arg_files: &[*const c_char] = if n_arg_files == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(arg_files, n_arg_files) }
    };
    let mut files = Vec::with_capacity(n_arg_files);
    for &f in arg_files {
        match unsafe { path_arg(f) } {
            Ok(f) => files.push(std::path::PathBuf::from(f)),
            Err(e) => return fail(e),
        }
    }
    // The C ABI predates the record default (spec 23 §8): 0 = deny, nonzero
    // = open. Record rides the env channel (`TEBAKO_JAIL=record` →
    // `JailSpec`); extending this ABI is a separate additive step if an FFI
    // consumer ever needs it.
    let policy = match HostPolicy::bind(
        if default_open != 0 {
            PolicyDefault::Open
        } else {
            PolicyDefault::Deny
        },
        specs,
        files,
        vec![],
    ) {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    // The mount-sidecar family (spec 08 §1a, tebako#1196): the ctx's own
    // mount table names the images whose entry dirs the seal machinery
    // writes — granted rw with the trust anchors read-only by longest
    // prefix (staged blocks, the `<img>.seal.part` assembly, the
    // descriptor commit), or a constructor-installed policy kills the
    // boot with `LazyStoreIo: read <img>.lazy.json: Operation not
    // permitted`.
    let policy = policy
        .with_image_sources(&{
            context()
                .read()
                .unwrap()
                .mount_decls()
                .iter()
                .map(|d| std::path::PathBuf::from(&d.image))
                .collect::<Vec<std::path::PathBuf>>()
        })
        .with_operator_store(|k| std::env::var(k).ok())
        .with_exec_cache(|k| std::env::var(k).ok());
    // The audit-journal source label: the installer names itself via
    // TEBAKO_JAIL_SOURCE (the bootstrap/dispatch surfaces label the
    // composition `manifest` / `user` / `manifest+user`); a bare C-ABI
    // install is attributed to the entry point itself. The journal file is
    // resolved and opened HERE, before the context guard — a denial under
    // the lock is then a bare write(2) (see `crate::journal`; a policy
    // that can never deny gets no file).
    let source = std::env::var("TEBAKO_JAIL_SOURCE")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "tebako_fs_host_policy".to_string());
    let journal = if policy.never_denies() {
        None
    } else {
        crate::journal::open_journal()
    };
    context()
        .write()
        .unwrap()
        .set_host_policy(policy.with_source(source), journal);
    set_errno(0);
    0
}

/// `tebako_fs_host_guard`: 1 when the installed host-access policy decides
/// what an UNCOVERED host path may do, 0 otherwise.
///
/// A runtime's IO shims call the `tebako_fs_*` family for the paths the
/// mounts COVER, and hand every other path to the kernel. Coverage is a
/// namespace test, so under that predicate a deny policy never sees a host
/// path outside the mounts — it denies image-adjacent lookups and permits
/// every real host read (tebako#917). The shims ask this function and widen
/// their predicate to every absolute path while it answers 1; the allowed
/// case still answers ENOENT, which they already treat as host passthrough,
/// so an unguarded run is unchanged.
///
/// # Safety
/// Process-global state only; no pointers are taken.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_host_guard() -> libc::c_int {
    let guarded = context().read().unwrap().host_guarded();
    set_errno(0);
    libc::c_int::from(guarded)
}

/// `tebako_fs_spawn_host_permitted`: 1 when an UNPLANNED spawned host child
/// may run — an arbitrary host binary the interpreter spawns outside any
/// declared edge (ruby's `IO.popen(["cat", path])`) — 0 when the spawn
/// boundary refuses it (spec 08 §5, tebako#1021).
///
/// POSIX always answers 1: the preload tier (`LD_PRELOAD` /
/// `DYLD_INSERT_LIBRARIES`) inherits into the child, so the interposed
/// exec judges the exec target and the child's own reads route through
/// the same bound policy.
///
/// Windows has no injection tier (spec 22, phase W): a spawned host child
/// would run plain-host with the bound policy invisible to it, so under
/// any non-trivial policy the unplanned spawn boundary is FAIL-CLOSED —
/// the answer is 1 exactly while the bound policy is TRIVIALLY OPEN (the
/// open default with no mounts and no argument files; a process that
/// never bound a policy is trivially open by construction) and 0
/// otherwise. Stricter than POSIX by necessity: POSIX can judge the exec
/// TARGET and permit a granted binary, while on windows the child's READS
/// would escape, so the whole unplanned spawn is refused. Spec 30/32
/// PLANNED children are unaffected — the child re-applies its own jail
/// union in-process from the `TEBAKO_JAIL` trio.
///
/// # Safety
/// Process-global state only; no pointers are taken.
#[no_mangle]
pub unsafe extern "C" fn tebako_fs_spawn_host_permitted() -> libc::c_int {
    // POSIX: the preload tier carries the policy into the child, so the
    // spawn is always permitted — the policy is never consulted.
    #[cfg(not(windows))]
    {
        set_errno(0);
        1
    }
    // Windows: no injection tier exists to judge the child, so the spawn
    // boundary fails closed under any non-trivial policy.
    #[cfg(windows)]
    {
        let permitted = context().read().unwrap().host_trivially_open();
        set_errno(0);
        libc::c_int::from(permitted)
    }
}
