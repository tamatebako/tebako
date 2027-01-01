//! The native-extension load tier (tebako#1444; spec 22 §6, the documented
//! interface's load-tier bullet): HOW a verified extraction reaches the
//! platform loader. Never WHAT the bytes are — every byte still streams
//! from the mounted image, is hashed in flight, and the staged copy is
//! re-read and verified before it serves or is reused (`dlcache_install` /
//! `dlcache_install_cloned` in `context.rs` own that protocol); the tier
//! only chooses the delivery:
//!
//! - **`Memfd` (Linux).** A self-contained native extension (a load module
//!   whose closure resolves no in-image dependency) is written into an
//!   anonymous `memfd_create` file and the loader is handed
//!   `/proc/self/fd/<N>`: the bytes never land on a filesystem. Eligible
//!   modules only — `$ORIGIN`-relative dependency probes cannot resolve
//!   through `/proc/self/fd`, so a module with an in-image dependency
//!   falls back by name to the materialized copy.
//! - **`Clone` (macOS).** The verified bytes land ONCE in the
//!   content-addressed blob store (`<exec-cache>/tebako-blobs/<sha256>`)
//!   and the namespace copy is delivered from it by `clonefile(2)` (an
//!   APFS clone: O(1), shared extents), a hardlink where cloning is
//!   unavailable, or a plain copy — the same bytes by construction.
//! - **`Baseline`.** The copy install exactly as before: the per-process
//!   leaf on Linux, the persistent image-keyed `tebako-dlcache` namespace
//!   on macOS, the exec-cache copy on Windows (the issue's "windows keeps
//!   the exec-cache copy").
//!
//! **Fallback is by name, never silent.** Any refusal — a non-APFS
//! volume, a failed `clonefile`, a seccomp filter or hardened kernel
//! denying `memfd_create`, an absent `/proc`, a module with an in-image
//! dependency — takes the baseline path, whose outcome the consumer sees
//! exactly as before. `TEBAKO_NO_LOAD_TIER=1` forces the baseline on
//! every platform (the documented operator knob).
//!
//! The engine here is platform-free except the two syscall wrappers
//! ([`clone_file`] — macOS; [`memfd_create`] — Linux); the tier a process
//! runs is chosen by [`platform_default`] and carried on the context as
//! `load_tier` so tests drive every branch on every leg.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The documented opt-out knob: a set, non-empty, non-`0` value forces the
/// baseline delivery on every platform (spec 22 §6).
pub const DISABLE_VAR: &str = "TEBAKO_NO_LOAD_TIER";

/// The content-addressed blob store's namespace under the exec-cache base
/// (`<base>/tebako-blobs/<sha256>`): the Clone tier's delivery source.
pub const BLOBS_MARKER: &str = "tebako-blobs";

/// Which delivery tier this process runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadTier {
    /// The copy install, unchanged (Windows' standing behavior).
    Baseline,
    /// macOS: content-addressed blob store + clonefile/hardlink delivery.
    Clone,
    /// Linux: `dlopen("/proc/self/fd/<N>")` straight from a memfd.
    Memfd,
}

impl LoadTier {
    /// The stable trace/audit spelling.
    pub const fn name(self) -> &'static str {
        match self {
            LoadTier::Baseline => "baseline",
            LoadTier::Clone => "clone",
            LoadTier::Memfd => "memfd",
        }
    }
}

/// How a blob reached its namespace copy (the trace detail's vocabulary).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// `clonefile(2)`: an APFS clone — new inode, shared extents.
    Clone,
    /// A hardlink: one inode under both names (zero blocks).
    Hardlink,
    /// A byte copy: the last-resort delivery (still the verified bytes).
    Copy,
}

impl Delivery {
    /// The stable trace spelling.
    pub const fn name(self) -> &'static str {
        match self {
            Delivery::Clone => "clone",
            Delivery::Hardlink => "hardlink",
            Delivery::Copy => "copy",
        }
    }
}

/// `TEBAKO_NO_LOAD_TIER`: unset, empty, or `0` leaves the tier armed; any
/// other value disarms it (spec 22 §6's knob grammar — a boolean knob,
/// never a value comparison on an unexpected spelling).
pub fn disabled_from(value: Option<&OsStr>) -> bool {
    value.is_some_and(|v| {
        let v = v.to_string_lossy();
        !v.is_empty() && v != "0"
    })
}

/// The tier a platform runs when the knob is not set: macOS clones from
/// the content-addressed store, Linux loads from a memfd, every other
/// platform (Windows included) keeps the baseline copy.
pub const fn platform_default(disabled: bool) -> LoadTier {
    if disabled {
        return LoadTier::Baseline;
    }
    if cfg!(target_os = "macos") {
        LoadTier::Clone
    } else if cfg!(target_os = "linux") {
        LoadTier::Memfd
    } else {
        LoadTier::Baseline
    }
}

/// The tier this process runs: the platform default, disarmed by the knob.
/// Resolved once per process — the knob is a launch-time operator choice.
pub fn current() -> LoadTier {
    use std::sync::OnceLock;
    static RESOLVED: OnceLock<LoadTier> = OnceLock::new();
    *RESOLVED
        .get_or_init(|| platform_default(disabled_from(std::env::var_os(DISABLE_VAR).as_deref())))
}

/// `clonefile(2)` when the platform has it — an APFS clone: O(1), no byte
/// copy, shared extents. `false` elsewhere and on any failure (the caller
/// falls through to the next delivery mechanism).
#[cfg(target_os = "macos")]
fn clone_file(src: &Path, dst: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt as _;
    let Ok(s) = std::ffi::CString::new(src.as_os_str().as_bytes()) else {
        return false;
    };
    let Ok(d) = std::ffi::CString::new(dst.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: both paths are valid NUL-terminated C strings that outlive
    // the call; clonefile reads them only.
    unsafe { libc::clonefile(s.as_ptr(), d.as_ptr(), 0) == 0 }
}

#[cfg(not(target_os = "macos"))]
fn clone_file(_src: &Path, _dst: &Path) -> bool {
    false
}

/// Deliver `src`'s bytes to `dst` (which must not exist), cheapest
/// mechanism first: an APFS clone, a hardlink (one inode, zero blocks),
/// a plain byte copy. Every mechanism delivers the SAME bytes — the
/// choice is storage, never content.
pub fn deliver(src: &Path, dst: &Path) -> Result<Delivery, i32> {
    if clone_file(src, dst) {
        return Ok(Delivery::Clone);
    }
    if std::fs::hard_link(src, dst).is_ok() {
        return Ok(Delivery::Hardlink);
    }
    std::fs::copy(src, dst)
        .map(|_| Delivery::Copy)
        .map_err(|_| libc::EIO)
}

/// The blob store's path for one content digest.
pub fn blob_path(root: &Path, digest: &str) -> PathBuf {
    root.join(digest)
}

/// A unique staging name inside the blob store: the digest is not known
/// until the stream completes, so the staging file is per-process +
/// monotonic (a racing installer stages elsewhere, identical bytes).
pub fn blob_stage_path(root: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    root.join(format!(
        ".part-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ))
}

/// True when `path` is a regular file whose bytes re-derive `digest`:
/// the content address verified before a blob is reused — a tampered or
/// corrupt blob is replaced by the freshly streamed bytes, never cloned.
pub fn blob_verified(path: &Path, digest: &str) -> bool {
    file_digest(path).as_deref() == Some(digest)
}

/// The file digest the exec cache's namespace records pin (and so the
/// blob's content address): lowercase hex of the sha256 over the
/// content's sha256 — the `tfs::context` in-flight hasher's finalize
/// step, rendered once here. The ONE spelling of the file construction:
/// a blob's name IS the digest its namespace record carries.
pub fn file_digest(path: &Path) -> Option<String> {
    use sha2::Digest as _;
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = sha2::Sha256::new();
    std::io::copy(&mut file, &mut hasher).ok()?;
    Some(finalize_digest(hasher.finalize().as_slice()))
}

/// The file-construction digest of an in-flight hasher's finalized
/// content hash — the rendering half of [`file_digest`], for the streams
/// that hash in flight (they never re-read what they wrote).
pub fn finalize_digest(content_sha256: &[u8]) -> String {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(content_sha256);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push(char::from_digit((b >> 4) as u32, 16).unwrap());
        out.push(char::from_digit((b & 0xf) as u32, 16).unwrap());
    }
    out
}

/// The memfd flags: close-on-exec (a child never inherits the anonymous
/// module) and `MFD_EXEC` (Linux ≥ 6.3's explicit-exec flag; kernels that
/// predate it answer EINVAL and the caller retries without it).
#[cfg(target_os = "linux")]
const MFD_CLOEXEC: u32 = 0x0001;
#[cfg(target_os = "linux")]
const MFD_EXEC: u32 = 0x0010;

/// Create an anonymous memory file (`memfd_create`) for a native
/// extension's bytes. Err(errno) when the kernel refuses — an old kernel
/// without the syscall (ENOSYS), a seccomp filter (EPERM/ENOSYS), a
/// hardened `vm.memfd_noexec` policy (EPERM): every refusal is the
/// caller's named fallback to the materialized copy.
#[cfg(target_os = "linux")]
pub fn memfd_create(name: &str) -> Result<std::fs::File, i32> {
    use std::os::fd::FromRawFd as _;
    let Ok(cstr) = std::ffi::CString::new(name) else {
        return Err(libc::EINVAL);
    };
    let mut last = libc::ENOSYS;
    for flags in [MFD_CLOEXEC | MFD_EXEC, MFD_CLOEXEC] {
        // SAFETY: `cstr` is a valid NUL-terminated name that outlives the
        // call; the syscall returns a fresh fd or -1.
        let fd = unsafe { libc::memfd_create(cstr.as_ptr(), flags) };
        if fd >= 0 {
            // SAFETY: the fd was just created and is owned by nobody else.
            return Ok(unsafe { std::fs::File::from_raw_fd(fd) });
        }
        last = std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::ENOSYS);
    }
    Err(last)
}

/// Off Linux there is no memfd: every caller falls back by name.
#[cfg(not(target_os = "linux"))]
pub fn memfd_create(_name: &str) -> Result<std::fs::File, i32> {
    Err(libc::ENOSYS)
}

/// True when the kernel will map `file` executable: a `PROT_EXEC` probe
/// map over the anonymous file, unmapped at once. A hardened
/// `vm.memfd_noexec` policy, or a seccomp filter that admits
/// `memfd_create` but not exec, refuses HERE — the caller falls back by
/// name instead of handing `dlopen` a path that cannot load.
#[cfg(target_os = "linux")]
pub fn memfd_is_executable(file: &std::fs::File) -> bool {
    use std::os::fd::AsRawFd as _;
    let len = match file.metadata() {
        Ok(m) if m.len() > 0 => m.len(),
        _ => return false,
    };
    let Ok(len) = usize::try_from(len) else {
        return false;
    };
    // SAFETY: an anonymous private probe map of our own fd, unmapped below.
    let addr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ | libc::PROT_EXEC,
            libc::MAP_PRIVATE,
            file.as_raw_fd(),
            0,
        )
    };
    if addr == libc::MAP_FAILED {
        return false;
    }
    // SAFETY: the inverse of the map above (our own probe mapping).
    unsafe { libc::munmap(addr, len) };
    true
}

/// Off Linux there is no memfd to probe.
#[cfg(not(target_os = "linux"))]
pub fn memfd_is_executable(_file: &std::fs::File) -> bool {
    false
}

/// The `dlopen` spelling of a retained memfd: `/proc/self/fd/<N>`. The fd
/// must stay open for the loader's read — [`retain`] keeps it for the
/// process's life.
#[cfg(unix)]
pub fn memfd_dlopen_path(file: &std::fs::File) -> String {
    use std::os::fd::AsRawFd as _;
    format!("/proc/self/fd/{}", file.as_raw_fd())
}

#[cfg(not(unix))]
pub fn memfd_dlopen_path(_file: &std::fs::File) -> String {
    String::new()
}

/// Retain a memfd for the life of the process: the loader opens
/// `/proc/self/fd/<N>` when the consumer calls `dlopen`, so the fd the
/// answer names must remain open. Process exit releases it — the loaded
/// module's mapping outlives the fd, as on every POSIX platform.
pub fn retain(fd: std::fs::File) {
    use std::sync::{Mutex, OnceLock};
    static RETAINED: OnceLock<Mutex<Vec<std::fs::File>>> = OnceLock::new();
    if let Ok(mut held) = RETAINED.get_or_init(|| Mutex::new(Vec::new())).lock() {
        held.push(fd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("tfs-load-tier-{tag}-{}-{uniq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_knob_disarms_on_any_non_zero_value() {
        assert!(disabled_from(Some(OsStr::new("1"))));
        assert!(disabled_from(Some(OsStr::new("true"))));
        assert!(disabled_from(Some(OsStr::new("yes"))));
        assert!(!disabled_from(Some(OsStr::new("0"))));
        assert!(!disabled_from(Some(OsStr::new(""))));
        assert!(!disabled_from(None));
    }

    #[test]
    fn the_platform_default_is_the_documented_matrix() {
        // The knob always forces the baseline.
        assert_eq!(platform_default(true), LoadTier::Baseline);
        let expected = if cfg!(target_os = "macos") {
            LoadTier::Clone
        } else if cfg!(target_os = "linux") {
            LoadTier::Memfd
        } else {
            LoadTier::Baseline
        };
        assert_eq!(platform_default(false), expected);
    }

    #[test]
    fn deliver_hands_over_the_identical_bytes() {
        let dir = temp("deliver");
        let src = dir.join("blob");
        let bytes = b"verified native-extension bytes";
        std::fs::write(&src, bytes).unwrap();
        for n in 0..3 {
            let dst = dir.join(format!("copy-{n}"));
            let how = deliver(&src, &dst).expect("a delivery mechanism");
            assert_eq!(std::fs::read(&dst).unwrap(), bytes, "{how:?}");
            // APFS clones only where the volume allows; a hardlink is the
            // same inode; a copy is its own inode and bytes.
            match how {
                Delivery::Clone | Delivery::Copy => {
                    assert!(!how.name().is_empty());
                }
                Delivery::Hardlink => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::MetadataExt as _;
                        let a = std::fs::metadata(&src).unwrap().ino();
                        let b = std::fs::metadata(&dst).unwrap().ino();
                        assert_eq!(a, b, "a hardlink shares the inode");
                    }
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_existing_destination_falls_through_to_the_copy_arm() {
        // clonefile and hardlink both refuse an existing target (EEXIST):
        // the byte copy is the arm that replaces it — which is why the
        // install protocol stages at a fresh .part name and renames.
        let dir = temp("deliver-exists");
        let src = dir.join("blob");
        std::fs::write(&src, b"a").unwrap();
        let dst = dir.join("target");
        std::fs::write(&dst, b"b").unwrap();
        let _ = deliver(&src, &dst);
        assert_eq!(std::fs::read(&dst).unwrap(), b"a");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tampered_blob_fails_its_content_address_check() {
        let dir = temp("blob-verify");
        let root = dir.join(BLOBS_MARKER);
        std::fs::create_dir_all(&root).unwrap();
        let bytes = b"the honest bytes";
        let digest = {
            use sha2::Digest as _;
            finalize_digest(sha2::Sha256::digest(bytes).as_slice())
        };
        let blob = blob_path(&root, &digest);
        std::fs::write(&blob, bytes).unwrap();
        assert!(blob_verified(&blob, &digest), "the honest blob verifies");
        std::fs::write(&blob, b"tampered").unwrap();
        assert!(
            !blob_verified(&blob, &digest),
            "the tampered blob never does"
        );
        assert!(!blob_verified(&root.join("absent"), &digest));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage_names_are_unique_and_never_the_digest() {
        let root = PathBuf::from("/cache");
        let a = blob_stage_path(&root);
        let b = blob_stage_path(&root);
        assert_ne!(a, b);
        let name = a.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with(".part-"), "{name}");
        assert!(name.contains(&std::process::id().to_string()), "{name}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_memfd_round_trips_its_bytes_through_proc_self_fd() {
        let fd = memfd_create("tebako-test").expect("memfd_create on linux");
        {
            use std::io::Write as _;
            (&fd).write_all(b"extension bytes").unwrap();
        }
        let path = memfd_dlopen_path(&fd);
        assert!(path.starts_with("/proc/self/fd/"), "{path}");
        assert_eq!(std::fs::read(&path).unwrap(), b"extension bytes");
        assert!(
            memfd_is_executable(&fd),
            "a standard kernel maps a memfd executable (a hardened vm.memfd_noexec runner declines, and the load surface falls back by name)"
        );
        retain(fd);
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn memfd_is_named_unsupported_off_linux() {
        // Not a silent empty file: the syscall answers ENOSYS, which is
        // the fallback-by-name signal the load surface keys on.
        let err = memfd_create("tebako-test").expect_err("ENOSYS off linux");
        assert_eq!(err, libc::ENOSYS);
        // The exec probe is Linux-only too: off Linux it never admits.
        let probe = temp("exec-probe");
        let file = probe.join("f");
        std::fs::write(&file, b"x").unwrap();
        let file = std::fs::File::open(&file).unwrap();
        assert!(!memfd_is_executable(&file));
        let _ = std::fs::remove_dir_all(&probe);
    }
}
