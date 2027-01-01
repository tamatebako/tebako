//! # tfs — libtfs-rs
//!
//! The Rust implementation of libtfs: a read-only VFS for embedded archive
//! images, exporting the **`tebako_fs_*` C ABI** byte-for-byte per
//! `include/tebako/fs/c_api.h` in [libtfs](https://github.com/tamatebako/libtfs).
//! Built as `cdylib` (`libtfs.so`/`.dylib`/`.dll`) and `staticlib`
//! (`libtfs.a`/`.lib`), it is a drop-in: consumers cannot tell which
//! implementation they linked.
//!
//! ## Architecture
//!
//! ```text
//! Rust consumer ─► embed.rs ([`embed::Image`]: the stable embedding API —
//!                   │  one image, read-only, lazy-capable, no global state)
//! C consumer ──► c_api.rs / c_api_embed.rs (extern "C", the ONLY unsafe
//!                   │  modules: the global `tebako_fs_*` mount ABI and the
//!                   │  handle-based `tebako_img_*` embedding ABI)
//!                   │  arg validation, thread-local errno channel
//!                   ▼
//!                context.rs (FsContext: mount table, fd/dir tables,
//!                   │         longest-prefix dispatch — safe Rust)
//!                   ▼
//!                backend.rs (Backend trait; WritableBackend for the
//!                   │         composite write seam — spec 11 §4)
//!                   ├── backends_zip.rs  (ZIP via the pure-Rust `zip` crate)
//!                   ├── backends_tar.rs  (tar/tar.gz/tar.zst, offset index)
//!                   ├── backends_limnifs.rs (LimniFS via limnifs-core, spec 20)
//!                   ├── backends_cow.rs  (COW composite + whiteout journal)
//!                   ├── backends_hostdir.rs (host directory, the COW overlay)
//!                   ├── dwarfs           (external dwarfs-rs crate)
//!                   └── squashfs         (squashfs-tools-ng FFI)
//! ```
//!
//! ## Surface (milestone 2)
//!
//! ABI: `tebako_fs_abi_version` (== 1, byte-for-byte with libtfs main).
//! Lifecycle: `tebako_fs_init_from_file`, `tebako_fs_init_from_file_at`,
//! `tebako_fs_init`, `tebako_fs_unmount`, `tebako_is_initialized`.
//! Multi-mount: `tebako_fs_mount_from_file`, `..._from_file_at`,
//! `..._from_memory`, `tebako_fs_unmount_handle`. Files: `tebako_fs_open`,
//! `read`, `pread`, `lseek`, `close`, `stat`, `fstat`. Directories:
//! `tebako_fs_opendir`, `readdir`, `closedir`, `rewinddir`, `telldir`,
//! `seekdir`, `tebako_fs_dir_is_embedded`. Extraction/dlopen:
//! `tebako_fs_extract_all`, `tebako_fs_dlmap2file`. Utility:
//! `tebako_get_errno`, `tebako_strerror`, `tebako_get_mount_point`,
//! `tebako_get_archive_path`, `tebako_get_backend_name`,
//! `tebako_path_is_embedded`, `tebako_fd_is_embedded`. Mount modes (spec
//! 11 §3, additive): `tebako_fs_mount_from_file_with_mode`,
//! `..._from_file_at_with_mode`, `..._from_memory_with_mode` taking
//! `TEBAKO_MOUNT_RO` (0, default), `_COW` (1, HostDir overlay + whiteout
//! journal) or `_RW` (2, ENOTSUP — no in-tree backend writes in place).
//! The COW composite additionally carries the spec 24 §5 declarative
//! write gate: a mount built with declared write areas
//! ([`mount::Overlay::gated`], the Rust mount API) admits writes only
//! under them (EROFS otherwise, journaled `vfs-deny`); the
//! `TEBAKO_OVERLAYS` / `TEBAKO_DECRYPT` env grammars the resolver
//! exports and the driver consumes live in [`overlay_spec`].
//! Backends: LimniFS (spec 20 — `limnifs-core`, pure Rust, feature
//! `backend-limnifs`, **the default**: the default feature set is
//! LimniFS-only, tamatebako/tebako#1451), COW composite over any image
//! (`backends_cow` + `backends_hostdir`), and — opt-in only — ZIP
//! (`omnizip::zip`, feature `backend-zip`), tar/tar.gz/tar.zst
//! (pure-Rust offset index over `omnizip::tar` / `omnizip::deflate` /
//! `omnizip::zstd` — `backends_tar`, feature `backend-tar`), DwarFS
//! (external `dwarfs-rs` crate, feature `backend-dwarfs-t`), and
//! SquashFS via `crates/sqfs-sys` (feature `backend-squashfs`). The
//! umbrella `legacy-backends` turns the whole pre-LimniFS format stack
//! on at once; every compiled-out format answers the named `ENOTSUP`
//! at mount (spec 20 §5's compiled-out rule). Writes on
//! RO mounts fail EROFS; path-level writes on COW mounts route through
//! the context (`pwrite_path`/`truncate_path`/`mkdir_path`/`remove_path`);
//! the fd-based write family (spec 11 §7) is a later additive milestone.
//! Jails (spec 08): `tebako_fs_host_policy`
//! installs the host-access policy gating every host-passthrough path
//! decision (`crates/tfs/src/policy.rs`); denied paths fail EACCES, writes
//! against an ro grant EROFS, allowed paths keep today's ENOENT
//! pass-through, and every denial is journaled to the tebako audit
//! journal (`crates/tfs/src/journal.rs` — path, op class, policy source).
//! The spec 25 trace bus (`crates/tfs/src/trace.rs`, phase T1) emits one
//! structured JSONL event per interception decision — mount, open, stat,
//! dlopen, exec, materialize, jail — to the channel named by
//! `TEBAKO_TRACE` / the driver's `--tebako-trace` argument; disarmed it
//! costs one branch, and the envelope grammar lives in
//! `docs/spec/schemas/trace-event.yaml`.
//!
//! ## PLANNED (next milestones)
//!
//! The fd-based write family gated by mount mode; then the remaining
//! roadmap-13 format backends (iso9660, ext, FAT — pure Rust, detection
//! slots already ordered after the strong magics).

// WASI ships LimniFS-only: the C-backed format backends (dwarfs-t,
// squashfs-tools-ng) and the ENC transform's vendored crypto do not build
// for wasm32-wasip1 — a named compile failure beats an opaque C-toolchain
// error, and the mount layer answers ENOTSUP for the compiled-out formats.
#[cfg(all(
    target_os = "wasi",
    any(
        feature = "backend-dwarfs-t",
        feature = "backend-squashfs",
        feature = "enc"
    )
))]
compile_error!(
    "tfs on wasm32-wasip1 is LimniFS-only: build --no-default-features --features backend-limnifs (backend-dwarfs-t, backend-squashfs and enc are unavailable under WASI)"
);

pub mod backend;
pub mod backends_cow;
pub mod block_cache;

/// The tebako product ceiling on the **on-wire** (lz4-hc compressed)
/// inline LimniFS metadata blob, in bytes (spec 20 §6). LimniFS's own
/// default is 1 MiB (limnifs-core `DEFAULT_INLINE_METADATA_MAX_BYTES`,
/// "≤ 1 MiB by default" — spec §5.3); tebako images are self-contained
/// (no metadata sidecar is possible — the mount-open walk requires the
/// blob inline), so the press recipe inlines always and the backend
/// accepts up to this ceiling. A realistic payload fits with wide
/// headroom: the metanorma tree (≈38 700 entries) compresses to ≈7.9 MiB.
/// The writer threshold and the reader ceiling share this one value —
/// the tfs-cli/tebako-cli mkimage paths set the limnifs-write
/// `metadata_externalize_threshold` from it.
pub const LIMNIFS_INLINE_METADATA_MAX_BYTES: u32 = 64 * 1024 * 1024;

#[cfg(feature = "backend-dwarfs-t")]
pub mod backends_dwarfs;
#[cfg(feature = "enc")]
pub mod backends_enc;
pub mod backends_hostdir;
#[cfg(feature = "backend-limnifs")]
pub mod backends_limnifs;
#[cfg(feature = "backend-squashfs")]
pub mod backends_squashfs;
#[cfg(feature = "backend-tar")]
pub mod backends_tar;
pub mod backends_union;
#[cfg(feature = "backend-zip")]
pub mod backends_zip;
pub mod c_api;
pub mod c_api_embed;
pub mod context;
pub mod embed;
pub mod errno;
pub mod exec_closure;
pub mod fastpath;
pub mod journal;
#[cfg(feature = "backend-remote")]
pub mod lazy_entry;
pub mod load_tier;
mod macho_dyld;
/// The POSIX map tier (spec 20 §10.3): read-only mappings of VFS files
/// served from page-aligned image extents.
#[cfg(unix)]
pub mod map_tier;
pub mod metrics;
pub mod mount;
pub mod mount_spec;
pub mod needs;
pub mod open_flags;
pub mod overlay_spec;
/// The path-index side table (spec 20 §10) — tebako's own section after
/// a limnifs image's last slab; the map tier's extent records live here.
#[cfg(feature = "backend-limnifs")]
pub mod path_index;
pub mod policy;
#[cfg(feature = "backend-remote")]
pub mod prefetch;
pub mod quota;
#[cfg(feature = "enc")]
pub mod secure_buf;
pub mod source;
#[cfg(feature = "backend-remote")]
pub mod source_remote;
pub mod trace;
pub mod trace_exit;
pub mod tree_walk;
pub mod write;

pub use backend::{
    Backend, EntryType, MapExtent, PathIndexInfo, RawDirEntry, RawStat, WritableBackend,
};
#[cfg(feature = "enc")]
pub use backends_enc::{EncBackend, KeySource, ENOKEY};
/// ENC is compiled out (windows ships without rnp for now): the errno
/// code stays exported — an ENC mount attempt fails with named ENOTSUP
/// from the mount layer, never a silent skip.
#[cfg(not(feature = "enc"))]
pub const ENOKEY: i32 = 126;
pub use context::{TebakoCDirent, DT_DIR, DT_REG, TEBAKO_FD_FLAG, TEBAKO_FD_MAX};
pub use mount::{MountMode, TEBAKO_MOUNT_COW, TEBAKO_MOUNT_RO, TEBAKO_MOUNT_RW};
pub use policy::{
    HardenedProfile, HostAccess, HostMount, HostMountSpec, HostPolicy, JailSpec, JailSpecError,
};
#[cfg(feature = "backend-remote")]
pub use prefetch::RangeScheduler;
pub use source::{ByteSource, SourceError, SourceErrorKind};
#[cfg(feature = "backend-remote")]
pub use source_remote::{PrefetchReport, RangeFetch, RangeFetchAnswer, RemoteByteSource};
pub use write::{write_dwarfs_image, ImageWriteError};

/// Image-level metadata as JSON for an image file (item 24's
/// `image_info_json`), built straight from the backend — outside the
/// mount-table C ABI. `Err(ENOTSUP)` for backends without a metadata
/// surface, `Err(errno)` on open failures.
pub fn image_info_json(path: &str) -> Result<String, i32> {
    let mount = mount::build_from_file(path, "/mnt")?;
    mount.backend.image_info_json().ok_or(libc::ENOTSUP)
}
