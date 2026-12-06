//! The windows native-data seam's host half (spec 22 §4a, tebako#1192).
//!
//! A native extension's OS-level IO (`CreateFileW`, CRT `fopen`, Rust
//! `std::fs`) never walks the interpreter's patched path, so an
//! in-image path (`A:/…`) is a missing file to it. POSIX covers the
//! same code by preload interposition below libc — windows alone has
//! the gap. The seam answers it without touching the ruby patch or the
//! gem: every `materialize_dirs` file extracts through the class-R
//! per-file protocol into the image's resources namespace, the driver
//! then assembles a UNION MIRROR at `<TEBAKO_EXEC_CACHE>/mirror/` —
//! hardlinks to the verified copies under the VFS spelling minus the
//! drive qualifier — and maps the VFS drive letter
//! (`DefineDosDeviceW`) at the mirror root. The native open of
//! `A:/lib/…` then resolves through the OS to the verified host bytes.
//!
//! ## Discipline
//!
//! - **Provenance stays per-image.** Extraction lands in
//!   `resources/<image-key>/` with the per-file digest record (the
//!   parent module's Rule R3); the mirror only ever hardlinks those
//!   verified copies. A mirror entry is never a byte source — the
//!   verified copy is.
//! - **Idempotent assembly.** An existing mirror entry hardlinked to
//!   the same verified copy is reused; an entry linked to DIFFERENT
//!   bytes (another image's or another product's declaration of the
//!   same VFS path) is replaced and the replacement is journaled at
//!   WARN — the union mirror's documented last-writer rule. Two
//!   tebako products declaring the same VFS path with different bytes
//!   on one windows session share one OS drive-letter namespace; the
//!   per-process isolation answer is spec 43's in-process
//!   interposition, not the mirror.
//! - **Copy fallback.** `CreateHardLink` can legitimately fail (the
//!   exec cache on FAT/exFAT/network volumes). The fallback is a plain
//!   copy: the bytes were already quota-accounted at extraction
//!   (tebako#1102), and the declarations themselves bound the mirror —
//!   the ceiling's worst case is twice the declared bytes.
//! - **The mapping is per-session and refreshed every boot**
//!   (`subst`-class, no admin). A pre-existing mapping to our mirror
//!   root is reused; a pre-existing mapping to anything else is the
//!   user's own drive and always wins (skipped, journaled at WARN). A
//!   crashed boot's stale mapping still resolves — it points at the
//!   stable content-verified mirror — so the seam never removes it;
//!   the OS drops session mappings at logoff (`subst A: /D` removes it
//!   by hand).
//! - **Discovery markers.** With the seam active the driver exports
//!   `TEBAKO_MATERIALIZED_MIRROR` (the mirror root) and
//!   `TEBAKO_VFS_DRIVE` (the mapped letter) into the handoff env, so a
//!   native-aware payload can also route explicitly instead of relying
//!   on the drive mapping.

#[cfg(any(windows, test))]
use std::path::Path;
use std::path::PathBuf;

#[cfg(any(windows, test))]
use super::io;
use super::DriverError;
use crate::driver::Env;

/// The discovery markers (spec 22 §4a §markers): exported into the
/// handoff env when the seam mapped the drive.
pub const MIRROR_ENV: &str = "TEBAKO_MATERIALIZED_MIRROR";
/// The mapped drive letter (e.g. `A:`), exported beside the mirror root.
pub const DRIVE_ENV: &str = "TEBAKO_VFS_DRIVE";

/// One extracted `materialize_dirs` file: its VFS spelling (mount-
/// joined, the form a native extension receives from the interpreter)
/// and its verified host copy in the image's resources namespace.
#[derive(Debug, Clone)]
pub struct SeamFile {
    /// The mount-joined VFS path (`A:/lib/ruby/…`).
    pub vfs: String,
    /// The class-R-verified host copy.
    pub host: PathBuf,
}

/// Activate the seam: assemble the union mirror of `seam` and map the
/// VFS drive at it. A no-op when nothing was declared. On POSIX the
/// preload interposition already serves native reads from the mounts —
/// the declaration is inert by design (spec 03 §2.4a).
pub fn activate(
    env: &dyn Env,
    runtime_root: &str,
    cache: &str,
    seam: &[SeamFile],
) -> Result<(), DriverError> {
    if seam.is_empty() {
        return Ok(());
    }
    #[cfg(not(windows))]
    {
        let _ = (env, runtime_root, cache, seam);
        Ok(())
    }
    #[cfg(windows)]
    {
        let mirror = assemble(cache, seam)?;
        let Some(drive) = crate::driver::vfs_drive(runtime_root) else {
            tebako_log::log!(
                tebako_log::Level::Debug,
                "driver",
                "materialize_dirs seam: runtime root '{runtime_root}' is not drive-shaped — no drive mapping"
            );
            return Ok(());
        };
        match os::map_seam_drive(&drive, &mirror) {
            SeamMap::Mapped | SeamMap::Reused => {
                env.set_var(MIRROR_ENV, &mirror.to_string_lossy());
                env.set_var(DRIVE_ENV, drive);
                tebako_log::log!(
                    tebako_log::Level::Debug,
                    "driver",
                    "materialize_dirs seam: {drive} -> {} ({} file(s))",
                    mirror.display(),
                    seam.len()
                );
            }
            SeamMap::Skipped => {}
        }
        Ok(())
    }
}

/// The mapping's outcome (spec 22 §4a's decision): created, reused
/// (already ours), or skipped (the user's own drive wins).
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SeamMap {
    Mapped,
    Reused,
    Skipped,
}

/// Assemble the union mirror: `<cache>/mirror/<vfs-minus-drive>` →
/// hardlink of each verified copy. Idempotent; the conflicting-entry
/// rule is replace-and-warn. Returns the mirror root. Compiled for
/// windows (the seam's platform) and tests.
#[cfg(any(windows, test))]
fn assemble(cache: &str, seam: &[SeamFile]) -> Result<PathBuf, DriverError> {
    let mirror = Path::new(cache).join("mirror");
    for f in seam {
        let target = mirror.join(rel_of(&f.vfs));
        let parent = target.parent().ok_or_else(|| {
            io(format!(
                "the mirror target '{}' has no parent directory",
                target.display()
            ))
        })?;
        std::fs::create_dir_all(parent).map_err(|e| {
            io(format!(
                "cannot create the mirror dir '{}': {e}",
                parent.display()
            ))
        })?;
        if target.exists() {
            if same_file(&target, &f.host) {
                continue;
            }
            tebako_log::log!(
                tebako_log::Level::Warn,
                "driver",
                "materialize_dirs seam: mirror entry '{}' replaces different bytes (another image's declaration of '{}' — the union mirror's last-writer rule)",
                target.display(),
                f.vfs
            );
            std::fs::remove_file(&target).map_err(|e| {
                io(format!(
                    "cannot replace the mirror entry '{}': {e}",
                    target.display()
                ))
            })?;
        }
        link_verified(&f.host, &target)?;
    }
    Ok(mirror)
}

/// The mirror's relative spelling of a VFS path: the drive qualifier
/// dropped (`A:/lib/x` → `lib/x`; a drive-less root contributes its
/// path verbatim).
#[cfg(any(windows, test))]
fn rel_of(vfs: &str) -> String {
    match crate::driver::vfs_drive(vfs) {
        Some(drive) => vfs[drive.len() + 1..].to_string(),
        None => vfs.trim_start_matches('/').to_string(),
    }
}

/// Link the verified copy into the mirror: hardlink (zero bytes, the
/// default), plain copy when the volume refuses links.
#[cfg(any(windows, test))]
fn link_verified(src: &Path, dst: &Path) -> Result<(), DriverError> {
    match std::fs::hard_link(src, dst) {
        Ok(()) => Ok(()),
        Err(_) => {
            std::fs::copy(src, dst).map_err(|e| {
                io(format!(
                    "cannot install the mirror entry '{}' (hardlink and copy both failed): {e}",
                    dst.display()
                ))
            })?;
            Ok(())
        }
    }
}

/// Are two host paths the same file (the idempotent-reuse check)?
#[cfg(any(windows, test))]
fn same_file(a: &Path, b: &Path) -> bool {
    same_file_impl(a, b)
}

/// The unix half of [`same_file`] (dev + inode).
#[cfg(all(unix, any(windows, test)))]
fn same_file_impl(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(ma), Ok(mb)) => ma.dev() == mb.dev() && ma.ino() == mb.ino(),
        _ => false,
    }
}

/// The windows half of [`same_file`]: the seam's FFI boundary reads the
/// volume serial and file index via `GetFileInformationByHandle` — the
/// stable FFI path: std's MetadataExt accessors
/// (`file_index`/`volume_serial_number`) are the unstable
/// `windows_by_handle` feature (E0658 on the windows-gnu leg).
#[cfg(windows)]
fn same_file_impl(a: &Path, b: &Path) -> bool {
    os::same_file(a, b)
}

/// The mapping's raw-target spelling (`\??\C:\…` — the NT
/// object-namespace path DefineDosDeviceW's DDD_RAW_TARGET_PATH
/// wants; SINGLE backslashes — a doubled `\\??\\` is a malformed NT
/// name, and the mapping it creates answers every open with
/// ERROR_INVALID_NAME (123), not a path error). Platform-neutral
/// string work, so it sits with the other testable helpers, not in
/// the windows-only `os` module.
#[cfg(any(windows, test))]
fn raw_target(path: &Path) -> String {
    format!("\\??\\{}", path.display().to_string().replace('/', "\\"))
}

/// The drive-mapping decision, pure (the seam's own §4a contract): a
/// free drive maps, a mapping to our mirror root reuses, anything else
/// is the user's drive and always wins.
#[cfg(any(windows, test))]
fn decide(existing: Option<&str>, ours: &str) -> SeamMap {
    match existing {
        None => SeamMap::Mapped,
        Some(target) if target.eq_ignore_ascii_case(ours) => SeamMap::Reused,
        Some(_) => SeamMap::Skipped,
    }
}

/// The windows FFI half: per-session DOS device mappings via the Win32
/// file-system surface, and the file-identity probe the mirror's
/// idempotent-reuse check needs. This module is the seam's FFI
/// boundary — the only `unsafe` in the materialize seam outside
/// `crate::ffi` (the tree.rs `lock` module's precedent).
#[cfg(windows)]
#[allow(unsafe_code)]
mod os {
    use super::{decide, raw_target, SeamMap};
    use std::path::Path;
    use windows_sys::Win32::Storage::FileSystem::{
        DefineDosDeviceW, GetFileInformationByHandle, GetLogicalDrives, QueryDosDeviceW,
        BY_HANDLE_FILE_INFORMATION,
    };

    const DDD_RAW_TARGET_PATH: u32 = 0x1;

    fn wide(s: &str) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt as _;
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    /// The drive letter's bit in GetLogicalDrives (`A:` is bit 0).
    fn drive_bit(drive: &str) -> u32 {
        let letter = drive.as_bytes().first().copied().unwrap_or(b'A');
        1u32 << (letter.to_ascii_uppercase() - b'A')
    }

    /// The current target of a DOS device mapping, when one exists.
    fn query(drive: &str) -> Option<String> {
        let name = wide(drive);
        let mut buf = vec![0u16; 2048];
        // SAFETY: QueryDosDeviceW on a NUL-terminated device name with a
        // caller-owned, correctly-sized output buffer.
        let n = unsafe { QueryDosDeviceW(name.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
        if n == 0 {
            return None;
        }
        let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }

    /// Are two host paths the same file: the volume serial + file index
    /// pair via GetFileInformationByHandle (the stable FFI path — std's
    /// MetadataExt accessors are the unstable windows_by_handle feature).
    pub fn same_file(a: &Path, b: &Path) -> bool {
        use std::os::windows::io::AsRawHandle as _;

        fn id(p: &Path) -> Option<(u32, u64)> {
            let f = std::fs::File::open(p).ok()?;
            let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
            // SAFETY: zeroed is a valid BY_HANDLE_FILE_INFORMATION
            // (POD, no ownership); the handle is a live file for the
            // call's duration.
            let ok = unsafe { GetFileInformationByHandle(f.as_raw_handle() as _, &mut info) };
            if ok == 0 {
                return None;
            }
            Some((
                info.dwVolumeSerialNumber,
                ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
            ))
        }

        match (id(a), id(b)) {
            (Some(x), Some(y)) => x == y,
            _ => false,
        }
    }

    /// Create the seam's drive mapping per [`decide`]. A real foreign
    /// drive wins (skipped + WARN); a DefineDosDevice failure degrades
    /// to the pre-seam behavior (WARN, never a boot failure — the
    /// payload's own engine choice still stands).
    pub fn map_seam_drive(drive: &str, mirror: &Path) -> SeamMap {
        let ours = raw_target(mirror);
        // SAFETY: GetLogicalDrives takes no arguments.
        let present = unsafe { GetLogicalDrives() } & drive_bit(drive) != 0;
        let existing = if present { query(drive) } else { None };
        match decide(existing.as_deref().filter(|_| present), &ours) {
            SeamMap::Skipped => {
                tebako_log::log!(
                    tebako_log::Level::Warn,
                    "driver",
                    "materialize_dirs seam: {drive} is already a real drive or foreign mapping ('{}') — the host wins; native reads of in-image paths stay unserved",
                    existing.unwrap_or_default()
                );
                SeamMap::Skipped
            }
            SeamMap::Reused => SeamMap::Reused,
            SeamMap::Mapped => {
                let name = wide(drive);
                let target = wide(&ours);
                // SAFETY: both strings are NUL-terminated wide buffers
                // owned by this call.
                let ok = unsafe {
                    DefineDosDeviceW(DDD_RAW_TARGET_PATH, name.as_ptr(), target.as_ptr())
                };
                if ok == 0 {
                    tebako_log::log!(
                        tebako_log::Level::Warn,
                        "driver",
                        "materialize_dirs seam: DefineDosDeviceW({drive}) failed ({}) — native reads of in-image paths stay unserved this boot",
                        std::io::Error::last_os_error()
                    );
                    return SeamMap::Skipped;
                }
                SeamMap::Mapped
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rel_of_drops_the_drive_and_keeps_the_path() {
        assert_eq!(rel_of("A:/lib/ruby/x"), "lib/ruby/x");
        assert_eq!(rel_of("A:/t/ssl/cert.pem"), "t/ssl/cert.pem");
        assert_eq!(rel_of("/__tfs__/lib/x"), "__tfs__/lib/x");
    }

    #[test]
    fn decide_maps_reuses_or_defers_to_the_host() {
        // The correct raw-target spelling: `\??\` with SINGLE
        // backslashes (the NT object namespace), never `\\??\\`.
        let ours = "\\??\\D:\\cache\\mirror";
        assert_eq!(decide(None, ours), SeamMap::Mapped);
        assert_eq!(decide(Some(ours), ours), SeamMap::Reused);
        // Case-insensitive (the windows filesystem's own rule).
        assert_eq!(
            decide(Some("\\??\\d:\\cache\\mirror"), ours),
            SeamMap::Reused
        );
        assert_eq!(decide(Some("\\??\\A:\\floppy"), ours), SeamMap::Skipped);
    }

    #[test]
    fn raw_target_uses_single_backslashes_in_the_nt_namespace() {
        // tebako#1192's press-time 123: a doubled `\\??\\` is a malformed
        // NT name and the mapping it creates answers every open with
        // ERROR_INVALID_NAME. The DefineDosDeviceW raw-target spelling is
        // `\??\` with single backslashes.
        let p = Path::new("D:/cache/mirror");
        let raw = raw_target(p);
        assert!(raw.starts_with("\\??\\"), "{raw}");
        assert!(!raw.starts_with("\\\\"), "{raw}");
        assert_eq!(raw, "\\??\\D:\\cache\\mirror");
    }

    #[test]
    fn assemble_links_idempotently_and_replaces_conflicts() {
        let dir = std::env::temp_dir().join(format!("tebako-mirror-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let host_a = dir.join("res/a/data/x.json");
        let host_b = dir.join("res/b/data/x.json");
        std::fs::create_dir_all(host_a.parent().unwrap()).unwrap();
        std::fs::create_dir_all(host_b.parent().unwrap()).unwrap();
        std::fs::write(&host_a, b"one").unwrap();
        std::fs::write(&host_b, b"two").unwrap();

        let seam = vec![
            SeamFile {
                vfs: "A:/data/x.json".to_string(),
                host: host_a.clone(),
            },
            SeamFile {
                vfs: "A:/data/sub/y.json".to_string(),
                host: host_a.clone(),
            },
        ];
        let mirror = assemble(dir.to_str().unwrap(), &seam).unwrap();
        let linked = mirror.join("data/x.json");
        assert_eq!(std::fs::read(&linked).unwrap(), b"one");
        assert!(same_file(&linked, &host_a));
        assert!(mirror.join("data/sub/y.json").exists());

        // Idempotent: same seam, same links, no error.
        assemble(dir.to_str().unwrap(), &seam).unwrap();

        // Conflict: a different image's bytes for the same VFS path
        // replace the entry (the last-writer rule).
        let conflict = vec![SeamFile {
            vfs: "A:/data/x.json".to_string(),
            host: host_b.clone(),
        }];
        assemble(dir.to_str().unwrap(), &conflict).unwrap();
        assert_eq!(std::fs::read(&linked).unwrap(), b"two");
        assert!(same_file(&linked, &host_b));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
