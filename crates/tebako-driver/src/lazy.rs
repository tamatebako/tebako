//! The LAZY_SEEDING env-image mount (spec 39 §4/§5/§6): the driver
//! state-detects the handoff path's on-disk state — the sealed image
//! file present is today's whole-file mount; the image ABSENT with a
//! valid `<image>.lazy.json` descriptor beside it is the lazy mount:
//! a caching remote byte source over the descriptor's origin, mounted
//! through `tfs::mount::build_from_source`, with the background seal
//! thread filling the remaining groups and committing the sealed
//! entry. A pre-lazy driver fails CLOSED on the same entry (the image
//! is absent; the ordinary named unavailable error fires — spec 39
//! §9's locked interaction).
//!
//! The state machine and the source construction are
//! `tfs::lazy_entry`'s (the preload shim rebuilds the same mount from
//! `TEBAKO_TFS_MOUNTS` in the interpreter's own engine instance, so
//! both consumers share one owner); this module supplies the driver's
//! policies: the range transport (tebako-http's one agent), the named
//! exit codes, and the background seal thread.
//!
//! The failure classes (spec 39 §6's table, the driver's own codes):
//! 65 — descriptor/blksum malformed, a malformed `TEBAKO_LAZY_SEAL`;
//! 69 — the mount-open sidecar fetch, a cache-only (offline) open, a
//! compiled-out `backend-remote`; 70 — the sidecar's pin or the
//! blksum/image-sha cross-check; 74 — block-cache IO. Mid-mount group
//! failures ride the errno channel (EIO on the touching read) — the
//! byte source names them on the tebako-log; this module never sees
//! them.

#[cfg(not(target_os = "wasi"))]
use std::path::PathBuf;
#[cfg(not(target_os = "wasi"))]
use std::sync::Arc;

#[cfg(not(target_os = "wasi"))]
use tfs::source::{SourceError, SourceErrorKind};
#[cfg(not(target_os = "wasi"))]
use tpkg::lazy::SealOutcome;

use crate::driver::DriverError;
use crate::EX_TEBAKO_MANIFEST;
#[cfg(not(target_os = "wasi"))]
use crate::EX_TEBAKO_SHA;
use crate::EX_TEBAKO_UNAVAILABLE;

/// The background seal's operator switch (spec 39 §5):
/// `TEBAKO_LAZY_SEAL=0` disables the seal thread (seeding stays
/// on-demand only); a malformed value is the named 65. Not in tpkg's
/// SETTINGS table — a run-time operator knob, not a press setting (the
/// RUNTIME_LAZY precedent).
const LAZY_SEAL: tpkg::settings::Setting = tpkg::settings::Setting {
    config: None,
    env: Some("TEBAKO_LAZY_SEAL"),
    cli: None,
    doc: "disable the lazy env image's background seal thread",
    default: true,
};

/// The handoff path's on-disk state — `tfs::lazy_entry::EntryState`,
/// the one owner of the state machine.
#[cfg(not(target_os = "wasi"))]
pub(crate) use tfs::lazy_entry::EntryState as EnvImageState;

/// State-detect the env-image handoff path. A PRESENT but torn
/// descriptor is the named 65 (never a guess, never a silent heal —
/// the store scan's rule at mount time); store IO keeps its 74.
#[cfg(not(target_os = "wasi"))]
pub(crate) fn env_image_state(image_path: &str) -> Result<EnvImageState, DriverError> {
    tfs::lazy_entry::entry_state(image_path).map_err(|e| {
        DriverError::new(
            e.exit_code(),
            format!("the lazy seed descriptor for '{image_path}': {e}"),
        )
    })
}

/// `TEBAKO_OFFLINE` truthiness — the store convention's spelling
/// (`1|true|yes`, case-insensitive; tebako-resolve's `cache::offline`
/// owns the convention).
#[cfg(not(target_os = "wasi"))]
pub(crate) fn offline(value: Option<String>) -> bool {
    tfs::lazy_entry::offline(value.as_deref())
}

/// The WASI preview1 lazy surface (spec 17 §1a): the descriptor is a
/// tpkg document, so the three-state detection is the same state
/// machine, but the build carries no `backend-remote` feature and
/// preview1 has no sockets — a LAZY_SEEDING entry is refused by name
/// (`ENOTSUP`), never a silent whole-file fallback.
#[cfg(target_os = "wasi")]
pub(crate) use wasi_lazy::EnvImageState;

#[cfg(target_os = "wasi")]
mod wasi_lazy {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use tpkg::lazy::LazySeed;

    use crate::driver::DriverError;

    /// The handoff path's on-disk state (the `tfs::lazy_entry::EntryState`
    /// shape: the descriptor is `tpkg::lazy`'s document).
    #[derive(Debug)]
    pub(crate) enum EnvImageState {
        /// The sealed image file is present — the ordinary whole-file mount.
        Sealed,
        /// LAZY_SEEDING: the image is absent and the descriptor beside it
        /// validates.
        Seeding {
            entry_dir: PathBuf,
            image_base: String,
            seed: LazySeed,
        },
        /// Neither file nor descriptor — the caller's ordinary whole-file
        /// error path fires.
        Absent,
    }

    pub(crate) fn env_image_state(image_path: &str) -> Result<EnvImageState, DriverError> {
        let path = Path::new(image_path);
        if path.is_file() {
            return Ok(EnvImageState::Sealed);
        }
        let (Some(entry_dir), Some(image_base)) =
            (path.parent(), path.file_name().and_then(|n| n.to_str()))
        else {
            return Ok(EnvImageState::Absent);
        };
        match tpkg::lazy::read_descriptor(entry_dir, image_base) {
            Ok(Some(seed)) => Ok(EnvImageState::Seeding {
                entry_dir: entry_dir.to_path_buf(),
                image_base: image_base.to_string(),
                seed,
            }),
            Ok(None) => Ok(EnvImageState::Absent),
            Err(e) => Err(DriverError::new(
                e.exit_code(),
                format!("the lazy seed descriptor for '{image_path}': {e}"),
            )),
        }
    }

    /// `TEBAKO_OFFLINE` truthiness — the store convention's spelling
    /// (`tpkg::lazy`'s one owner of the byte layer uses the same rule).
    pub(crate) fn offline(value: Option<String>) -> bool {
        value
            .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false)
    }

    /// The lazy range mount is compiled out under wasm32-wasip1: preview1
    /// has no sockets and the build has no `backend-remote` feature. The
    /// named `ENOTSUP` refusal (spec 17 §1a) fires before any mount is
    /// attempted.
    pub(crate) fn open_lazy_source(
        _entry_dir: &Path,
        _image_base: &str,
        seed: &LazySeed,
        _offline: bool,
    ) -> Result<Arc<dyn tfs::source::ByteSource>, DriverError> {
        Err(super::preview1_lazy_refusal(&seed.source))
    }

    /// Preview1 has no threads and the lazy path is refused before this
    /// point; nothing is spawned.
    pub(crate) fn spawn_seal_thread(
        _source: &Arc<dyn tfs::source::ByteSource>,
        _entry_dir: PathBuf,
        _image_base: String,
    ) {
    }
}

/// The background-seal resolution: default ON (the setting's declared
/// default), `TEBAKO_LAZY_SEAL` overrides per key, a malformed value is
/// the named 65 (fail-closed, never a silent clamp).
pub(crate) fn seal_enabled(value: Option<String>) -> Result<bool, DriverError> {
    tpkg::settings::resolve_bool(&LAZY_SEAL, None, value, None)
        .map_err(|e| DriverError::new(EX_TEBAKO_MANIFEST, e.to_string()))
}

/// The preview1 lazy-range-mount refusal (spec 17 §1a, named ENOTSUP):
/// the range transport needs sockets and the `backend-remote` feature —
/// neither exists on wasm32-wasip1 — so a LAZY_SEEDING entry is refused
/// by name rather than silently mounting nothing or fetching whole-file.
#[cfg(any(target_os = "wasi", test))]
fn preview1_lazy_refusal(source: &str) -> DriverError {
    DriverError::new(
        EX_TEBAKO_UNAVAILABLE,
        format!(
            "ENOTSUP: the lazy range mount for '{source}' is unavailable under wasm32-wasip1 preview1 (no sockets, no backend-remote); refusing rather than falling back to a whole-file fetch"
        ),
    )
}

/// A byte-source failure's driver class (spec 39 §6's table).
#[cfg(not(target_os = "wasi"))]
fn source_error(e: SourceError) -> DriverError {
    let code = match e.kind {
        SourceErrorKind::Invalid => EX_TEBAKO_MANIFEST,
        SourceErrorKind::Fetch | SourceErrorKind::Unsupported => EX_TEBAKO_UNAVAILABLE,
        SourceErrorKind::Integrity => EX_TEBAKO_SHA,
        SourceErrorKind::Io => crate::EX_TEBAKO_IO,
    };
    DriverError::new(code, format!("the lazy env image: {e}"))
}

/// The driver's lazy transport: `file://` reads from disk (the
/// test/airgap spelling), everything else rides tebako-http's one agent
/// (https + the loopback carve-out — the transport's enforcement, one
/// layer down). A non-200 document GET is the named 69, never a guess.
#[cfg(not(target_os = "wasi"))]
struct HttpTransport {
    url: String,
}

#[cfg(not(target_os = "wasi"))]
impl tfs::lazy_entry::LazyTransport for HttpTransport {
    fn range(
        &self,
        offset: u64,
        len: usize,
        if_range: Option<&str>,
    ) -> Result<tfs::source_remote::RangeFetchAnswer, String> {
        let range = tebako_http::ByteRange {
            offset,
            len: len as u64,
        };
        match tebako_http::get_range(&self.url, range, if_range, None) {
            Ok(tebako_http::RangeAnswer::Partial(body)) => {
                Ok(tfs::source_remote::RangeFetchAnswer::Partial {
                    bytes: body.bytes,
                    etag: body.etag,
                })
            }
            Ok(tebako_http::RangeAnswer::Full(body)) => {
                Ok(tfs::source_remote::RangeFetchAnswer::Full {
                    bytes: body.bytes,
                    etag: body.etag,
                })
            }
            Err(e) => Err(e.to_string()),
        }
    }

    fn document(&self, url: &str) -> Result<Vec<u8>, String> {
        if let Some(path) = url.strip_prefix("file://") {
            // The remainder is not always a path: RFC 8089 makes a windows
            // drive spelling `/C:/x`, so the one inverse owns the peel.
            return std::fs::read(tebako_http::file_path_from_url(path))
                .map_err(|e| format!("{url}: {e}"));
        }
        let response = tebako_http::get_raw(url, Some("application/json"), None)
            .map_err(|e| format!("{url}: {e}"))?;
        if response.status != 200 {
            return Err(format!(
                "{url}: status {} — the blksum sidecar must be a 200",
                response.status
            ));
        }
        Ok(response.body)
    }
}

/// Open the lazy mount's byte source. Offline (TEBAKO_OFFLINE=1): the
/// CACHE-ONLY arm — no sidecar fetch, cached groups serve, a miss is
/// EIO on the touching read (spec 39 §6's offline at group
/// granularity). Online: the sidecar anchors first, then the source
/// wraps tebako-http's `get_range` (the spec 39 §8 closure shape —
/// the transport's retry law rides inside).
#[cfg(not(target_os = "wasi"))]
pub(crate) fn open_lazy_source(
    entry_dir: &std::path::Path,
    image_base: &str,
    seed: &tpkg::lazy::LazySeed,
    offline: bool,
) -> Result<Arc<tfs::source_remote::RemoteByteSource>, DriverError> {
    let transport = Arc::new(HttpTransport {
        url: seed.source.clone(),
    });
    tfs::lazy_entry::open_source(entry_dir, image_base, seed, offline, transport)
        .map_err(source_error)
}

#[cfg(target_os = "wasi")]
pub(crate) use wasi_lazy::{env_image_state, offline, open_lazy_source, spawn_seal_thread};

/// The boot-set prefetch's operator knob (spec 39 §4): the in-flight
/// range-request bound of the boot burst. Absent = 4; a malformed
/// value is the named 65 (the RUNTIME_LAZY / LAZY_SEAL rule: fail
/// closed, never a silent clamp).
pub(crate) const PREFETCH_CONCURRENCY_ENV: &str = "TEBAKO_PREFETCH_CONCURRENCY";

/// The boot-set prefetch's scheduler from the operator's value
/// (`TEBAKO_PREFETCH_CONCURRENCY`).
#[cfg(not(target_os = "wasi"))]
pub(crate) fn prefetch_scheduler(
    value: Option<String>,
) -> Result<tfs::prefetch::RangeScheduler, DriverError> {
    tfs::prefetch::RangeScheduler::from_env_value(value.as_deref())
        .map_err(|e| DriverError::new(EX_TEBAKO_MANIFEST, e))
}

/// The boot-set prefetch at mount open (spec 39 §4): the seed
/// descriptor's `startup` list is mapped onto group indices and fetched
/// in ONE bounded-parallel burst, every verified group installed into
/// the block cache. An empty boot set, a sealed entry, a cache-only
/// (offline) source, and a stale index past the image's end all fetch
/// nothing — the report says so and the demand path answers as before.
/// Best-effort BY LAW: no failure escapes; every group the burst did
/// not land is demand-paged on its touching read.
#[cfg(not(target_os = "wasi"))]
pub(crate) fn prefetch_boot_set(
    source: &tfs::source_remote::RemoteByteSource,
    seed: &tpkg::lazy::LazySeed,
    scheduler: &tfs::prefetch::RangeScheduler,
) -> tfs::source_remote::PrefetchReport {
    let indices = seed.startup_groups();
    if indices.is_empty() {
        return tfs::source_remote::PrefetchReport::default();
    }
    source.prefetch_groups(&indices, scheduler)
}

/// Report the lazy boot's numbers (spec 39 §4's `boot-bytes` measure):
/// one tebako-log journal line (`event=lazy-boot …`) and one trace
/// event (op `prefetch`). `boot_bytes` is sampled HERE — at the mount,
/// before the seal thread starts and before the interpreter's first
/// read — so it is exactly the wire bytes the driver's boot phase
/// fetched (the mount-open prefix walk included). Both channels are
/// best-effort: the journal is opened at the mount, outside any
/// context lock (the journal fd discipline), and a disarmed trace bus
/// costs one branch.
#[cfg(not(target_os = "wasi"))]
pub(crate) fn report_lazy_boot(
    source: &tfs::source_remote::RemoteByteSource,
    image_base: &str,
    startup: usize,
    scheduler: &tfs::prefetch::RangeScheduler,
    prefetch: &tfs::source_remote::PrefetchReport,
) {
    let boot_bytes = source.fetched_bytes();
    if let Some(journal) = tfs::journal::open_journal() {
        tfs::journal::journal_lazy_boot(
            &journal,
            &tfs::journal::LazyBoot {
                image: image_base,
                startup,
                groups: prefetch.groups.len(),
                cached: prefetch.cached,
                seeded: prefetch.seeded,
                failed: prefetch.failed.len(),
                bytes: prefetch.bytes,
                boot_bytes,
                concurrency: scheduler.concurrency(),
            },
        );
    }
    let verdict = if prefetch.groups.is_empty() {
        "skipped"
    } else if prefetch.failed.is_empty() {
        "ok"
    } else {
        "partial"
    };
    if let Some(start) = tfs::trace::Start::now() {
        tfs::trace::emit(
            tfs::trace::Event::new(tfs::trace::Op::Prefetch, image_base, verdict)
                .detail("startup", tfs::trace::num(startup))
                .detail("groups", tfs::trace::num(prefetch.groups.len()))
                .detail("cached", tfs::trace::num(prefetch.cached))
                .detail("seeded", tfs::trace::num(prefetch.seeded))
                .detail("failed", tfs::trace::num(prefetch.failed.len()))
                .detail("bytes", tfs::trace::num(prefetch.bytes))
                .detail("boot_bytes", tfs::trace::num(boot_bytes))
                .detail("concurrency", tfs::trace::num(scheduler.concurrency()))
                .dur(start),
        );
    }
}

/// The background seal thread (spec 39 §5): fill the remaining groups
/// around demand (on-demand reads always preempt — group fetches run
/// lock-free, and a same-group publish is decided by the install's
/// under-lock re-check, never by queueing behind a fetch), then the
/// seal commit flips the entry to SEALED. Best-effort BY LAW: a
/// failure is a tebako-log line, never a failed run — the next open
/// resumes from the block map. The thread detaches; the interpreter
/// boot never waits on it.
#[cfg(not(target_os = "wasi"))]
pub(crate) fn spawn_seal_thread(
    source: &Arc<tfs::source_remote::RemoteByteSource>,
    entry_dir: PathBuf,
    image_base: String,
) {
    let source = Arc::clone(source);
    std::thread::spawn(move || {
        loop {
            let missing = match source.missing_groups() {
                Ok(missing) => missing,
                Err(e) => {
                    tebako_log::log!(
                        tebako_log::Level::Warn,
                        "driver",
                        "lazy: the background seal of {image_base} cannot read the block map (the run is unaffected; the next open resumes): {e}"
                    );
                    return;
                }
            };
            if missing.is_empty() {
                break;
            }
            for index in missing {
                if let Err(e) = source.seed_group(index) {
                    tebako_log::log!(
                        tebako_log::Level::Warn,
                        "driver",
                        "lazy: the background seal of {image_base} paused on group {index} (the run is unaffected; the next open resumes): {e}"
                    );
                    return;
                }
            }
        }
        match tpkg::lazy::seal_entry(&entry_dir, &image_base) {
            Ok(SealOutcome::Sealed { bytes, groups }) => {
                tebako_log::log!(
                    tebako_log::Level::Debug,
                    "driver",
                    "lazy: sealed {image_base} ({bytes} bytes, {groups} groups) — the entry is SEALED"
                );
            }
            Ok(SealOutcome::AlreadySealed) => {
                tebako_log::log!(
                    tebako_log::Level::Debug,
                    "driver",
                    "lazy: {image_base} was already sealed (a concurrent sealer committed first)"
                );
            }
            Err(e) => {
                tebako_log::log!(
                    tebako_log::Level::Warn,
                    "driver",
                    "lazy: the seal commit of {image_base} failed (the run is unaffected; the next open resumes): {e}"
                );
            }
        }
    });
}
// ---------------------------------------------------------------------
// the spec 39 §10 PR-4 e2e (the loader-side wire, file:// source)
// ---------------------------------------------------------------------

#[cfg(all(test, not(target_os = "wasi")))]
mod tests {
    use super::*;
    use std::path::Path;
    use tpkg::lazy::{Blksum, LazySeed};

    /// The fixture image: a small tree plus ~5 MiB of incompressible
    /// bytes (two 4 MiB groups) written as a limnifs image on disk,
    /// with its blksum sidecar beside it (the tfs lazy_remote fixture's
    /// shape, file://-served).
    fn fixture_image() -> (tempfile::TempDir, PathBuf, Blksum) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().join("tree");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("hello.txt"), b"hello, lazy driver\n").unwrap();
        let mut big = vec![0u8; 5 * 1024 * 1024];
        let mut state = 0x9E3779B97F4A7C15u64;
        for chunk in big.chunks_mut(8) {
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            let bytes = state.wrapping_mul(0x2545F4914F6CDD1D).to_le_bytes();
            chunk.copy_from_slice(&bytes[..chunk.len()]);
        }
        std::fs::write(root.join("big.bin"), &big).unwrap();
        let mut config = limnifs_write::WriteConfig::default_v0_1();
        config.dictionaries.enabled = false;
        let artifact =
            limnifs_write::write_directory_with_config(&root, &config).expect("write succeeds");
        assert!(
            artifact.metadata_sidecar.is_none(),
            "the fixture tree must keep its metadata inline"
        );
        let mut image = artifact.bytes;
        for slab in &artifact.slabs {
            image.extend_from_slice(&slab.bytes);
        }
        let image_path = tmp.path().join("image.tfs");
        std::fs::write(&image_path, &image).unwrap();
        let blksum = Blksum::from_image_bytes(&image);
        std::fs::write(tmp.path().join("image.tfs.blksum.json"), blksum.render()).unwrap();
        (tmp, image_path, blksum)
    }

    /// The LAZY_SEEDING store entry around the fixture: the descriptor
    /// present (file:// source), the image ABSENT.
    fn seed_entry(image_path: &Path, blksum: &Blksum) -> (tempfile::TempDir, String, LazySeed) {
        let entry = tempfile::tempdir().expect("entry");
        let seed = LazySeed {
            source: tebako_http::file_url(image_path),
            sha256: blksum.sha256.clone(),
            blksum_sha256: tpkg::lazy::sha256_hex(blksum.render().as_bytes()),
            size_bytes: blksum.size_bytes,
            group_count: blksum.group_count(),
            startup: Vec::new(),
        };
        tpkg::lazy::write_descriptor(entry.path(), "image.tfs", &seed).unwrap();
        (entry, "image.tfs".to_string(), seed)
    }

    fn light_seed() -> LazySeed {
        LazySeed {
            source: "file:///x.tfs".to_string(),
            sha256: "a".repeat(64),
            blksum_sha256: "b".repeat(64),
            size_bytes: tpkg::lazy::LAZY_GROUP_SIZE,
            group_count: 1,
            startup: Vec::new(),
        }
    }

    #[test]
    fn env_image_state_classifies_the_three_states_and_the_torn() {
        let tmp = tempfile::tempdir().unwrap();
        let image = tmp.path().join("img.tfs");
        let image = image.to_str().unwrap();
        // Absent: nothing on disk — the caller's ordinary error path.
        assert!(matches!(
            env_image_state(image).unwrap(),
            EnvImageState::Absent
        ));
        // Seeding: a valid descriptor, the image absent.
        let seed = light_seed();
        tpkg::lazy::write_descriptor(tmp.path(), "img.tfs", &seed).unwrap();
        match env_image_state(image).unwrap() {
            EnvImageState::Seeding { seed: got, .. } => assert_eq!(got, seed),
            _ => panic!("expected Seeding"),
        }
        // Sealed: the image present wins outright.
        std::fs::write(image, b"x").unwrap();
        assert!(matches!(
            env_image_state(image).unwrap(),
            EnvImageState::Sealed
        ));
        std::fs::remove_file(image).unwrap();
        // Torn: a garbage descriptor is the named 65, never a guess.
        std::fs::write(tmp.path().join("img.tfs.lazy.json"), b"not json").unwrap();
        let err = env_image_state(image).unwrap_err();
        assert_eq!(err.code, 65, "{err:?}");
        assert!(err.message.contains("img.tfs"), "{err:?}");
    }

    #[test]
    fn the_preview1_lazy_refusal_is_named_enotsup() {
        let err = preview1_lazy_refusal("https://example.test/x.tfs");
        assert_eq!(err.code, crate::EX_TEBAKO_UNAVAILABLE);
        assert!(err.message.starts_with("ENOTSUP:"), "{err:?}");
        assert!(err.message.contains("wasm32-wasip1"), "{err:?}");
        assert!(
            err.message.contains("https://example.test/x.tfs"),
            "{err:?}"
        );
    }

    #[test]
    fn the_settings_arms_parse_and_name_the_malformed() {
        assert!(!offline(None));
        assert!(offline(Some("YES".to_string())));
        assert!(!offline(Some("0".to_string())));
        assert!(seal_enabled(None).unwrap());
        assert!(!seal_enabled(Some("0".to_string())).unwrap());
        let err = seal_enabled(Some("maybe".to_string())).unwrap_err();
        assert_eq!(err.code, 65, "{err:?}");
        assert!(err.message.contains("TEBAKO_LAZY_SEAL"), "{err:?}");
    }

    #[test]
    fn the_lazy_wire_mounts_seeds_and_seals_the_entry() {
        let (_t, image_path, blksum) = fixture_image();
        let (entry, image_base, seed) = seed_entry(&image_path, &blksum);
        let source = open_lazy_source(entry.path(), &image_base, &seed, false).expect("opens");
        let byte_source: Arc<dyn tfs::source::ByteSource> = source.clone();
        let mount_point = format!("/lazy-seal-{}", std::process::id());
        let mount = tfs::mount::build_from_source(byte_source, &mount_point).expect("mounts");
        // A touching read answers the golden bytes through the wire.
        let mut buf = [0u8; 32];
        let n = mount.backend.pread("hello.txt", &mut buf, 0).expect("read");
        assert_eq!(&buf[..n], b"hello, lazy driver\n");
        // The probe window: big.bin's tail MiB (its second group — the
        // bytes the post-commit read must still answer).
        let mut probe = vec![0u8; 1024 * 1024];
        let n = mount
            .backend
            .pread("big.bin", &mut probe, 4 * 1024 * 1024)
            .expect("the probe read seeds the tail group");
        assert_eq!(n, probe.len());
        // The seal thread fills the remaining groups and commits; the
        // entry flips SEALED (image + anchor, descriptor + blocks gone).
        spawn_seal_thread(&source, entry.path().to_path_buf(), image_base.clone());
        let sealed_image = entry.path().join(&image_base);
        let sidecar = entry.path().join(format!("{image_base}.sha256"));
        // Wait for the TERMINAL state, not the first write: the seal thread
        // commits image → anchor → cleanup in order, and slow filesystems
        // (windows-gnu under AV scan) expose the gap (#664).
        for _ in 0..200 {
            if sealed_image.is_file()
                && sidecar.is_file()
                && !tpkg::lazy::descriptor_path(entry.path(), &image_base).exists()
                && !tpkg::lazy::blocks_dir(entry.path(), &image_base).exists()
                && !tpkg::lazy::blksum_cache_path(entry.path(), &image_base).exists()
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(sealed_image.is_file(), "the seal thread installs the image");
        assert!(sidecar.is_file(), "the seal thread installs the anchor");
        assert!(!tpkg::lazy::descriptor_path(entry.path(), &image_base).exists());
        assert!(!tpkg::lazy::blocks_dir(entry.path(), &image_base).exists());
        assert!(
            !tpkg::lazy::blksum_cache_path(entry.path(), &image_base).exists(),
            "the seal retires the LAZY_SEEDING-state cache too"
        );
        // The sealed bytes are byte-identical with the origin's.
        assert_eq!(
            tpkg::lazy::sha256_hex(&std::fs::read(&sealed_image).unwrap()),
            seed.sha256
        );
        // The entry now state-detects SEALED — the lazy machinery is
        // out of the loop entirely.
        assert!(matches!(
            env_image_state(sealed_image.to_str().unwrap()).unwrap(),
            EnvImageState::Sealed
        ));
        // The LIVE mount still serves after the commit retired its
        // block files: reads switch to the sealed image (the bench's
        // lazy cold-boot race — the preload shim's materialization
        // died on the retired blocks with EIO before the fix).
        let mut after = vec![0u8; 1024 * 1024];
        let n = mount
            .backend
            .pread("big.bin", &mut after, 4 * 1024 * 1024)
            .expect("the live mount serves past the seal commit");
        assert_eq!(n, after.len());
        assert_eq!(after, probe, "the post-commit bytes are the golden ones");
        // The regression guard bypasses the backend's read cache: a
        // DIRECT source read, so the bytes must come from the block
        // cache or — post-commit — the sealed image. The unfixed
        // source re-fetched the retired group into the removed block
        // directory and the read died EIO; the fix serves the span
        // from the sealed image.
        use tfs::source::ByteSource;
        let golden = std::fs::read(&image_path).unwrap();
        let span = source
            .read_at(2 * 1024 * 1024, 4096)
            .expect("the live source serves past the seal commit");
        assert_eq!(
            &golden[2 * 1024 * 1024..2 * 1024 * 1024 + 4096],
            &span[..],
            "the direct source read answers the golden bytes"
        );
        drop(mount);
    }

    #[test]
    fn the_prefetch_concurrency_knob_is_fail_closed() {
        assert_eq!(
            prefetch_scheduler(None).unwrap().concurrency(),
            tfs::prefetch::DEFAULT_CONCURRENCY
        );
        assert_eq!(
            prefetch_scheduler(Some("8".to_string()))
                .unwrap()
                .concurrency(),
            8
        );
        let err = prefetch_scheduler(Some("lots".to_string())).unwrap_err();
        assert_eq!(err.code, 65, "{err:?}");
        assert!(
            err.message.contains("TEBAKO_PREFETCH_CONCURRENCY"),
            "{err:?}"
        );
    }

    #[test]
    fn the_boot_set_prefetch_covers_the_mount_open_and_the_first_reads() {
        let (_t, image_path, blksum) = fixture_image();
        let (entry, image_base, mut seed) = seed_entry(&image_path, &blksum);
        // The boot set: the metadata prefix's group (group 0) — where
        // hello.txt and the inline metadata live in this fixture.
        seed.startup = vec![tpkg::lazy::StartupEntry {
            path: "/hello.txt".to_string(),
            digest: tpkg::lazy::sha256_hex(b"hello, lazy driver\n"),
            offset: 0,
            length: 4096,
        }];
        tpkg::lazy::write_descriptor(entry.path(), &image_base, &seed).unwrap();
        assert_eq!(seed.startup_groups(), vec![0]);
        let source = open_lazy_source(entry.path(), &image_base, &seed, false).expect("opens");
        let scheduler = prefetch_scheduler(None).unwrap();
        let report = prefetch_boot_set(&source, &seed, &scheduler);
        assert_eq!(report.groups, vec![0]);
        assert_eq!(report.seeded, 1, "{report:?}");
        assert!(report.failed.is_empty(), "{report:?}");
        // The burst pulled exactly group 0's bytes; the counter (the
        // boot-bytes measure) agrees.
        let boot_bytes = source.fetched_bytes();
        assert_eq!(boot_bytes, report.bytes);
        assert_eq!(boot_bytes, tpkg::lazy::LAZY_GROUP_SIZE);
        // The mount open and the boot-set file's first read serve from
        // the cache: no byte crosses the wire.
        let byte_source: Arc<dyn tfs::source::ByteSource> = source.clone();
        let mount_point = format!("/lazy-boot-{}", std::process::id());
        let mount = tfs::mount::build_from_source(byte_source, &mount_point).expect("mounts");
        let mut buf = [0u8; 32];
        let n = mount.backend.pread("hello.txt", &mut buf, 0).expect("read");
        assert_eq!(&buf[..n], b"hello, lazy driver\n");
        assert_eq!(
            source.fetched_bytes(),
            boot_bytes,
            "the boot set covered the mount open and the first read"
        );
        // Outside the boot set: the touching read demand-pages.
        let mut probe = vec![0u8; 1024 * 1024];
        let n = mount
            .backend
            .pread("big.bin", &mut probe, 4 * 1024 * 1024)
            .expect("the demand read");
        assert_eq!(n, probe.len());
        assert!(source.fetched_bytes() > boot_bytes);
        // A seed without a boot set fetches nothing at open.
        let (_t2, image_path2, blksum2) = fixture_image();
        let (entry2, image_base2, seed2) = seed_entry(&image_path2, &blksum2);
        let plain = open_lazy_source(entry2.path(), &image_base2, &seed2, false).expect("opens");
        let report = prefetch_boot_set(&plain, &seed2, &scheduler);
        assert!(report.groups.is_empty());
        assert_eq!(report.seeded, 0);
        assert_eq!(plain.fetched_bytes(), 0);
    }

    #[test]
    fn a_cache_only_open_prefetches_nothing_and_the_boot_record_never_gates_the_boot() {
        let (_t, image_path, blksum) = fixture_image();
        let (entry, image_base, mut seed) = seed_entry(&image_path, &blksum);
        seed.startup = vec![tpkg::lazy::StartupEntry {
            path: "/hello.txt".to_string(),
            digest: tpkg::lazy::sha256_hex(b"hello, lazy driver\n"),
            offset: 0,
            length: 4096,
        }];
        tpkg::lazy::write_descriptor(entry.path(), &image_base, &seed).unwrap();
        let offline = open_lazy_source(entry.path(), &image_base, &seed, true).expect("opens");
        let scheduler = prefetch_scheduler(None).unwrap();
        let report = prefetch_boot_set(&offline, &seed, &scheduler);
        assert!(report.groups.is_empty());
        assert_eq!(offline.fetched_bytes(), 0);
        // The boot record (spec 39 §4's `boot-bytes` line) lands in the
        // journal best-effort: the reported numbers are the burst's own
        // and the source's cumulative counter.
        let online = open_lazy_source(entry.path(), &image_base, &seed, false).expect("opens");
        let journal_path = entry.path().join("journal.log");
        std::env::set_var("TEBAKO_JAIL_JOURNAL", &journal_path);
        let burst = prefetch_boot_set(&online, &seed, &scheduler);
        let boot_bytes = online.fetched_bytes();
        report_lazy_boot(&online, &image_base, seed.startup.len(), &scheduler, &burst);
        std::env::remove_var("TEBAKO_JAIL_JOURNAL");
        let journal = std::fs::read_to_string(&journal_path).expect("the journal line landed");
        assert!(journal.contains("event=lazy-boot"), "{journal}");
        assert!(
            journal.contains(&format!("image={image_base}")),
            "{journal}"
        );
        assert!(journal.contains("startup=1"), "{journal}");
        assert!(
            journal.contains(&format!("boot_bytes={boot_bytes}")),
            "{journal}"
        );
        assert!(journal.contains("seeded=1"), "{journal}");
    }

    #[test]
    fn the_offline_cache_only_open_serves_seeded_groups_and_names_the_miss() {
        let (_t, image_path, blksum) = fixture_image();
        let (entry, image_base, seed) = seed_entry(&image_path, &blksum);
        // Seed group 0 ONLINE (the mount-open prefix), then go offline.
        let online = open_lazy_source(entry.path(), &image_base, &seed, false).unwrap();
        online.seed_group(0).expect("group 0 seeds");
        drop(online);
        let source = open_lazy_source(entry.path(), &image_base, &seed, true)
            .expect("the cache-only open needs no network");
        let byte_source: Arc<dyn tfs::source::ByteSource> = source.clone();
        let mount_point = format!("/lazy-offline-{}", std::process::id());
        let mount = tfs::mount::build_from_source(byte_source, &mount_point)
            .expect("the offline mount opens from the cached prefix");
        let mut buf = [0u8; 32];
        let n = mount
            .backend
            .pread("hello.txt", &mut buf, 0)
            .expect("cached read");
        assert_eq!(&buf[..n], b"hello, lazy driver\n");
        // An UNseeded group's touching read is EIO — never a fabricated
        // zero-fill, never a silent short read (spec 39 §6).
        let mut miss = vec![0u8; 8192];
        let err = mount
            .backend
            .pread("big.bin", &mut miss, 4 * 1024 * 1024 + 10)
            .expect_err("a miss offline is EIO");
        assert_eq!(err, libc::EIO);
        drop(mount);
    }

    #[test]
    fn a_blksum_cache_miss_fetches_and_writes_through() {
        let (_t, image_path, blksum) = fixture_image();
        let (entry, image_base, seed) = seed_entry(&image_path, &blksum);
        // No install-time prefetch: the cache is absent…
        let cache = tpkg::lazy::blksum_cache_path(entry.path(), &image_base);
        assert!(!cache.exists());
        // …the mount-open fetches (the file:// fixture) and writes through.
        let source = open_lazy_source(entry.path(), &image_base, &seed, false).expect("opens");
        assert!(cache.is_file(), "the write-through landed");
        let cached = tpkg::lazy::read_blksum_cache(entry.path(), &image_base, &seed).unwrap();
        assert_eq!(cached, Some(blksum));
        drop(source);
        // The origin sidecar going away changes nothing now: the
        // re-open rides the write-through cache.
        std::fs::remove_file(format!("{}.blksum.json", image_path.display())).unwrap();
        open_lazy_source(entry.path(), &image_base, &seed, false)
            .expect("the write-through cache serves the re-open");
    }

    #[test]
    fn the_prefetched_blksum_cache_makes_the_mount_open_zero_network() {
        let (_t, image_path, blksum) = fixture_image();
        let (entry, image_base, seed) = seed_entry(&image_path, &blksum);
        // The install's prefetch (the shim's plan commit and the
        // bootstrap's seed both write it).
        tpkg::lazy::write_blksum_cache(entry.path(), &image_base, blksum.render().as_bytes())
            .unwrap();
        // The origin sidecar is gone: a mount-open that owed the wire a
        // sidecar GET would fail here (the group reads still ride the
        // origin image — the cache claim covers the BLKSUM only).
        std::fs::remove_file(format!("{}.blksum.json", image_path.display())).unwrap();
        let source = open_lazy_source(entry.path(), &image_base, &seed, false)
            .expect("the cached blksum needs no sidecar fetch");
        let byte_source: Arc<dyn tfs::source::ByteSource> = source.clone();
        let mount_point = format!("/lazy-cache-{}", std::process::id());
        let mount = tfs::mount::build_from_source(byte_source, &mount_point).expect("mounts");
        let mut buf = [0u8; 32];
        let n = mount.backend.pread("hello.txt", &mut buf, 0).expect("read");
        assert_eq!(&buf[..n], b"hello, lazy driver\n");
        drop(mount);
        // A cached file off the descriptor's pin is the named 70,
        // consulted BEFORE any fetch — never a silent drop-and-refetch.
        let mut repin = seed.clone();
        repin.blksum_sha256 = "f".repeat(64);
        let err = open_lazy_source(entry.path(), &image_base, &repin, false)
            .err()
            .expect("an off-pin blksum cache refuses the open");
        assert_eq!(err.code, 70, "{err:?}");
    }
}
