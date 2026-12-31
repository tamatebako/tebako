//! Declarative boot materialization (spec 22 §4 class R): an image's
//! manifest MAY declare `materialize: [paths]` — absolute in-image paths
//! of regular files a C library must read through its OWN IO (the
//! OpenSSL CA cert is the canonical entry: the path must exist on the
//! host, the interpreter's patched IO never gets asked). The driver
//! extracts the declared paths after the mounts are established, before
//! the interpreter handoff — in both boot shapes (the standalone
//! env-image boot and the `--tebako-image` grammar).
//!
//! A declared cert (the `ssl/cert.pem` convention — the runtime env
//! image's OpenSSL trust store) additionally rides the handoff env: the
//! driver, the single owner of the materialized host path, exports
//! `SSL_CERT_FILE` pointing at the host copy (issue #437). The export is
//! deliberate, never a stomp: an unset/empty value is set, a stale
//! in-VFS spelling under the effective runtime mount root (inherited
//! from an outer tebako process — ruby's patched IO resolves it,
//! libcrypto's native CRT IO cannot) is rewritten, and a real host path
//! is the user's own configuration, which always wins. POSIX images
//! declare no cert, so nothing is set there — the platform default
//! store keeps flowing through the jail.
//!
//! Each declared path `P` lands at
//! `<TEBAKO_EXEC_CACHE>/resources/<image-key>/<P>` (the §6 convention):
//! the exec cache is the namespace every materialization of this boot
//! shares, and the image key is the same segregation idiom as the
//! cache root itself (the store sidecar's sha prefix, else the path key
//! — exec_cache.rs). The copy is whole-file, read-only, and verified
//! (Rule R3):
//!
//! - **Extraction** streams the mounted file to a per-process `part`
//!   staging file, hashing in flight with the tfs-merkle-1 file
//!   construction (`tpkg::merkle::FileHasher`), then re-reads the staged
//!   copy and refuses to install a copy that does not hash to the bytes
//!   the image served (exit 70). The digest record
//!   (`<P>.tfs-digest`) is renamed into place BEFORE the content file,
//!   so a crash never leaves content without its record — and content
//!   without a record is foreign by construction.
//! - **Reuse** (the write-once case): an earlier boot's copy is served
//!   only after it re-hashes to its recorded digest. A mismatch, a
//!   missing record, or a corrupt record is the cache tampered or
//!   corrupt — a named 70 (`EX_TEBAKO_SHA`, spec 06 §4's mismatch code),
//!   never a silently served corruption. The digest's trust chains to
//!   the image itself: verification of the image happens at
//!   fetch/install (spec 09), the record pins the cache copy to what
//!   the image served, and the per-boot rehash pins the copy to the
//!   record.
//! - A declared path absent from the image, or not a regular file, is
//!   the manifest lying — a named 65 (`EX_TEBAKO_MANIFEST`), never a
//!   skipped entry.
//!
//! Concurrent boots of one image race benignly: both stage distinct
//! `part` files and rename identical content (the image determines the
//! bytes), so the last rename wins with the same bytes. The namespace
//! is persistent across boots; stale `part` files are tmp-domain litter
//! the OS reaps.
//!
//! ## The trust bridge (spec 17 §2.3)
//!
//! When the dispatcher conveys a netconfig verdict into the handoff env
//! (`TEBAKO_TLS_PLATFORM_ROOTS` / `TEBAKO_EXTRA_CA` — tebako-http's
//! netconfig owns both spellings; env inheritance is the wire), the
//! declared cert materializes a MERGED bundle instead of the image's
//! bare `cert.pem`: the image roots + the enumerated platform store
//! (rustls-native-certs — the driver is not size-gated) in platform
//! mode, or the image roots + the `extra_ca` PEMs in additive mode. The
//! bundle lives beside the bare copy under the same resources namespace
//! (`ssl/cert-merged-<sha256 of the merge inputs>.pem` — content-keyed,
//! so a changed verdict never reads a stale merge) and carries the same
//! digest record + write-once + per-boot-rehash discipline. Fail closed
//! throughout: a malformed or unreadable `extra_ca` PEM, an
//! unenumerable (or empty) platform store, and a both-vars-set env are
//! named 65s — never a silent fall back to the image bundle alone, and
//! there is no verify-off spelling. With no verdict conveyed nothing
//! changes: the bare cert's bytes and the exported path are the
//! pre-bridge ones exactly.
//!
//! ## The operator CA store arm (tebako#541 — spec 22 §4 Rule R4)
//!
//! The machine-wide store `$TEBAKO_HOME/trust/ca/*.pem` (written only by
//! `tebako trust add|remove`) rides the same machinery without needing a
//! conveyed verdict: a declared cert merges the store PEMs into its
//! bundle (union with a verdict's inputs when both exist); NO declared
//! cert (the POSIX case — today's POSIX runtime images declare none)
//! with a non-empty store builds the whole bundle from the enumerated
//! platform store (the base bundle's owner — rendered to PEM at boot,
//! never a snapshot) plus the store, content-keyed under the fixed
//! `resources/store-trust/` namespace with the same record discipline,
//! and exports it per the cert_env precedence (the user's own host-path
//! `SSL_CERT_FILE` still wins). An empty or absent store is the
//! pre-store behavior bit for bit; a corrupt store file or an
//! unenumerable platform store on the arm's path is the named 65 — the
//! operator's declared CAs never silently drop out of a bundle.

#[cfg(not(target_os = "wasi"))]
use rustls_pki_types::pem::PemObject;
use std::path::{Path, PathBuf};

use tfs::context::context;
use tpkg::merkle::MerkleDigest;

use crate::driver::{env_var, errno_text, join_mount, DriverError, Env};
use crate::handoff::{ImageSource, ImageSpec};
use crate::{EX_TEBAKO_IO, EX_TEBAKO_MANIFEST, EX_TEBAKO_SHA};

/// The windows materialize tier (spec 17 §7): per-tree extraction into
/// the exec cache + the runtime-root rewiring. Windows-gated at the
/// call sites; the engine itself compiles everywhere so its tests run
/// on every leg.
pub mod mirror;
pub mod tree;

/// The digest record's suffix next to an extracted file (cache
/// bookkeeping — not a consumption path; spec 22 §6).
const RECORD_SUFFIX: &str = tfs::context::DLCACHE_RECORD_SUFFIX;

fn manifest(message: impl Into<String>) -> DriverError {
    DriverError::new(EX_TEBAKO_MANIFEST, message.into())
}

fn sha(message: impl Into<String>) -> DriverError {
    DriverError::new(EX_TEBAKO_SHA, message.into())
}

fn io(message: impl Into<String>) -> DriverError {
    DriverError::new(EX_TEBAKO_IO, message.into())
}

/// The handoff env variable the cert convention exports (issue #437).
const CERT_ENV: &str = "SSL_CERT_FILE";

/// The cert convention: a declared `materialize:` entry naming the
/// image's OpenSSL trust store ends with this path (component-aligned —
/// `/ssl/cert.pem` itself or any deeper spelling such as
/// `/foo/ssl/cert.pem`).
const CERT_SUFFIX: &str = "ssl/cert.pem";

/// Materialize every mounted image's declared `materialize:` paths (see
/// the module doc). Called per boot after the mounts and the jail,
/// before the interpreter handoff. The env image's own declarations
/// come first (the runtime's resources — the cert case), then each
/// payload triple's in order. When a declared cert materialized, the
/// trust bridge (spec 17 §2.3) merges the conveyed netconfig verdict
/// into it and the result's host path rides the handoff env
/// ([`export_cert`]).
pub fn extract(images: &[ImageSpec], env: &dyn Env, runtime_root: &str) -> Result<(), DriverError> {
    let Some(cache) = env_var(env, crate::exec_cache::VAR) else {
        // Unreachable through boot() — exec_cache::export runs first on
        // both paths — but the surface is contractual, never assumed.
        return Err(io(format!(
            "{} is not exported — the exec-cache export runs before materialization at boot",
            crate::exec_cache::VAR
        )));
    };
    // The first declared cert wins: the env image's (the runtime's own
    // trust store) ahead of any payload's, then triple order.
    let mut cert = None;
    let mut seam = Vec::new();
    if let Some(image) = env_var(env, "TEBAKO_RUNTIME_IMAGE") {
        let one = extract_image(&cache, Path::new(&image), runtime_root)?;
        cert = one.cert;
        seam.extend(one.seam);
    }
    for spec in images {
        let host = match &spec.source {
            ImageSource::File(path, _) => path.clone(),
            ImageSource::OwnSlot(_) => std::env::current_exe()
                .map_err(|e| io(format!("cannot determine own executable path: {e}")))?,
        };
        let one = extract_image(&cache, &host, &spec.mount)?;
        cert = cert.or(one.cert);
        seam.extend(one.seam);
    }
    // The windows native-data seam (spec 22 §4a, tebako#1192): assemble
    // the union mirror of the verified copies and map the VFS drive
    // letter at it, so a native extension's OS-level open of an
    // in-image path resolves to the host bytes. A no-op when no image
    // declared materialize_dirs; POSIX never engages (its preload
    // interposition already serves native reads from the mounts).
    crate::materialize::mirror::activate(env, runtime_root, &cache, &seam)?;
    // tebako#541 (spec 22 §4's store arm): the operator CA store rides
    // every cert decision — merged into an image bundle when one exists,
    // or forming the whole bundle (with the platform store as the base)
    // when none does. Empty store = the pre-store behavior bit for bit.
    let store = trust_store_pems(env)?;
    if let Some(hit) = cert {
        let cert = bridge_cert(env, &hit, &store, enumerate_platform_roots)?;
        export_cert(env, runtime_root, &cert);
    } else if !store.is_empty() {
        let bundle = store_trust_bundle(env, &cache, &store, enumerate_platform_roots)?;
        export_cert(env, runtime_root, &bundle);
    } else if trust_mode(env)?.is_some() {
        // The POSIX no-op case (no image declares a cert): the verdict
        // has nothing to merge into — the runtime's TLS stacks read the
        // platform defaults, which platform mode already is. Noted, never
        // silent at debug.
        tebako_log::log!(
            tebako_log::Level::Debug,
            "driver",
            "trust verdict conveyed but no image declares a cert — nothing to merge"
        );
    }
    Ok(())
}

/// A materialized declared cert: its host path, and the image's
/// resources dir (the trust bridge's merged bundle lives beside the
/// bare copy).
struct CertHit {
    host: PathBuf,
    dir: PathBuf,
}

/// The spec 17 §2.3 hook on the winning cert: with a conveyed verdict
/// or a non-empty operator store (tebako#541), the merged bundle's host
/// path; with neither, the bare cert's (byte-identical pre-bridge
/// behavior).
fn bridge_cert(
    env: &dyn Env,
    hit: &CertHit,
    store: &[PathBuf],
    enumerate_platform: fn() -> Result<Vec<Vec<u8>>, DriverError>,
) -> Result<PathBuf, DriverError> {
    match (trust_mode(env)?, store.is_empty()) {
        (None, true) => Ok(hit.host.clone()),
        (mode, _) => merge_bundle(hit, mode.as_ref(), store, enumerate_platform),
    }
}

/// What one mounted image's declarations produced: the first declared
/// cert when one materialized, and the directory arm's (VFS → verified
/// host copy) pairs for the windows native-data seam (spec 22 §4a).
struct ImageExtraction {
    cert: Option<CertHit>,
    seam: Vec<mirror::SeamFile>,
}

/// One mounted image's declarations. No manifest declares nothing
/// (plain images mount fine — the pre-manifest era and the boot-smoke
/// fixture case); a corrupt one is the image lying about its
/// self-description (the shared named 65).
fn extract_image(cache: &str, image: &Path, mount: &str) -> Result<ImageExtraction, DriverError> {
    let Some(manifest) = crate::driver::mounted_manifest_at(mount)? else {
        return Ok(ImageExtraction {
            cert: None,
            seam: Vec::new(),
        });
    };
    if manifest.materialize.is_empty() && manifest.materialize_dirs.is_empty() {
        return Ok(ImageExtraction {
            cert: None,
            seam: Vec::new(),
        });
    }
    let key = crate::exec_cache::image_key(image);
    let dir = Path::new(cache).join("resources").join(&key);
    let mut cert = None;
    for declared in &manifest.materialize {
        let target = extract_one(&dir, mount, declared, &key)?;
        if cert.is_none() && is_cert(declared) {
            cert = Some(CertHit {
                host: target,
                dir: dir.clone(),
            });
        }
    }
    // The directory arm (spec 22 §4a, tebako#1192): every regular file
    // under each declared subtree rides the same per-file protocol as
    // the materialize list above. The seam pairs (VFS → verified host
    // copy) flow back to extract() for the windows mirror assembly.
    let seam = extract_dirs(&dir, mount, &manifest.materialize_dirs, &key)?;
    Ok(ImageExtraction { cert, seam })
}

/// The directory arm's per-image walk, windows half: every declared
/// subtree extracts through [`extract_dir`]. POSIX serves native reads
/// by preload interposition, so a declaration there is inert by design
/// (spec 03 §2.4a) and nothing extracts.
#[cfg(windows)]
fn extract_dirs(
    dir: &Path,
    mount: &str,
    declared: &[String],
    image_key: &str,
) -> Result<Vec<mirror::SeamFile>, DriverError> {
    let mut seam = Vec::new();
    for d in declared {
        extract_dir(dir, mount, d, image_key, &mut seam)?;
    }
    Ok(seam)
}

/// The directory arm's per-image walk, POSIX half: inert by design.
#[cfg(not(windows))]
fn extract_dirs(
    dir: &Path,
    mount: &str,
    declared: &[String],
    image_key: &str,
) -> Result<Vec<mirror::SeamFile>, DriverError> {
    let _ = (dir, mount, declared, image_key);
    Ok(Vec::new())
}

/// Walk one declared subtree of the mounted image, windows + tests only
/// (the POSIX production path never calls it — the declaration is inert
/// there): every regular file
/// extracts through [`extract_one`] (the per-file class-R protocol —
/// staging, hash-in-flight, digest record, write-once reuse); a
/// declared-but-absent or non-directory root is the manifest lying
/// (named 65, the file rule's precedent); a symlink or special entry
/// inside the walk is a named 65 too — the seam mirrors regular files
/// and directories only (the tree tier's spelling rule, and windows
/// symlink creation is a privileged operation, so there is no honest
/// host spelling).
#[cfg(any(windows, test))]
fn extract_dir(
    dir: &Path,
    mount: &str,
    declared: &str,
    image_key: &str,
    seam: &mut Vec<mirror::SeamFile>,
) -> Result<(), DriverError> {
    let vfs = join_mount(mount, declared);
    let stat = context().read().unwrap().stat(&vfs).map_err(|e| {
        if e == libc::ENOENT {
            manifest(format!(
                "the image mounted at '{mount}' declares materialize_dirs '{declared}' but '{vfs}' is absent from the image — the payload's self-description lies"
            ))
        } else {
            io(format!(
                "cannot stat '{vfs}' in the mounted image: {}",
                errno_text(e)
            ))
        }
    })?;
    if stat.entry_type != tfs::EntryType::Directory {
        return Err(manifest(format!(
            "the image mounted at '{mount}' declares materialize_dirs '{declared}' but '{vfs}' is not a directory (materialize_dirs lists subtree roots) — the payload's self-description lies"
        )));
    }
    let root = declared.trim_end_matches('/').to_string();
    let mut stack = vec![root.clone()];
    while let Some(rel_dir) = stack.pop() {
        let vfs_dir = join_mount(mount, &rel_dir);
        let entries = context()
            .write()
            .unwrap()
            .image_read_dir(&vfs_dir)
            .map_err(|e| {
                io(format!(
                    "cannot read directory '{vfs_dir}' in the mounted image: {}",
                    errno_text(e)
                ))
            })?;
        for name in entries {
            let rel = format!("{rel_dir}/{name}");
            let vfs_entry = join_mount(mount, &rel);
            let entry_stat = context().read().unwrap().stat(&vfs_entry).map_err(|e| {
                io(format!(
                    "cannot stat '{vfs_entry}' in the mounted image: {}",
                    errno_text(e)
                ))
            })?;
            match entry_stat.entry_type {
                tfs::EntryType::File => {
                    let host = extract_one(dir, mount, &rel, image_key)?;
                    seam.push(mirror::SeamFile {
                        vfs: vfs_entry,
                        host,
                    });
                }
                tfs::EntryType::Directory => stack.push(rel),
                _ => {
                    return Err(manifest(format!(
                        "the image mounted at '{mount}' declares materialize_dirs '{declared}' but '{vfs_entry}' is not a regular file or directory (the seam mirrors regular files only) — the payload's self-description lies"
                    )));
                }
            }
        }
    }
    tebako_log::log!(
        tebako_log::Level::Debug,
        "driver",
        "materialized subtree declared={declared} files={}",
        seam.len()
    );
    Ok(())
}

/// The cert convention's name check (see [`CERT_SUFFIX`]).
fn is_cert(declared: &str) -> bool {
    let path = declared.trim_start_matches('/');
    path == CERT_SUFFIX || path.ends_with(&format!("/{CERT_SUFFIX}"))
}

/// Is `value` lexically under `root` (the stale in-VFS spelling check)?
/// Separator-insensitive (`\` reads as `/`); a drive-qualified root (the
/// windows spelling) compares ASCII-case-insensitively — the windows
/// filesystem's own rule — a POSIX root exactly.
fn under_root(value: &str, root: &str) -> bool {
    let value = value.replace('\\', "/");
    let root = root.replace('\\', "/");
    let root = root.trim_end_matches('/');
    if root.is_empty() {
        return false;
    }
    let (value, root) = match crate::driver::vfs_drive(root) {
        Some(_) => (value.to_ascii_lowercase(), root.to_ascii_lowercase()),
        None => (value, root.to_string()),
    };
    value == root || value.starts_with(&format!("{root}/"))
}

/// The `SSL_CERT_FILE` decision, pure (issue #437): the materialized
/// host path when the incoming value is absent (empty reads as absent —
/// the `env_var` filter) or points under the effective runtime mount
/// root (a stale in-VFS spelling); `None` — leave untouched — when the
/// incoming value is a real host path (the user's own configuration
/// always wins).
fn cert_env(current: Option<String>, cert_host: &str, effective_root: &str) -> Option<String> {
    match current {
        None => Some(cert_host.to_string()),
        Some(value) if under_root(&value, effective_root) => Some(cert_host.to_string()),
        Some(_) => None,
    }
}

/// Export the materialized cert's host path per [`cert_env`]'s decision.
fn export_cert(env: &dyn Env, runtime_root: &str, cert_host: &Path) {
    let cert_host = cert_host.to_string_lossy();
    if let Some(value) = cert_env(env_var(env, CERT_ENV), &cert_host, runtime_root) {
        tebako_log::log!(
            tebako_log::Level::Debug,
            "driver",
            "exported {CERT_ENV}={value}"
        );
        env.set_var(CERT_ENV, &value);
    }
}

// ---------------------------------------------------------------------
// The trust bridge (spec 17 §2.3) — see the module doc.
// ---------------------------------------------------------------------

/// The netconfig verdict vars (spec 04's network grammar). tebako-http's
/// netconfig owns the semantics and the export; the driver only READS
/// the spellings the dispatcher conveyed — env inheritance is the wire.
const TRUST_PLATFORM_ENV: &str = "TEBAKO_TLS_PLATFORM_ROOTS";
const TRUST_EXTRA_CA_ENV: &str = "TEBAKO_EXTRA_CA";

/// The conveyed verdict, parsed from the boot env.
#[derive(Debug)]
enum TrustMode {
    /// `TEBAKO_TLS_PLATFORM_ROOTS` — merge in the enumerated OS store.
    Platform,
    /// `TEBAKO_EXTRA_CA` — merge in these PEM files, in list order.
    ExtraCa(Vec<PathBuf>),
}

/// The verdict read, mirroring netconfig's own reads exactly: the
/// platform marker is PRESENCE-based (`var_os().is_some()` — a
/// set-but-empty value still selects the platform store), the extra-ca
/// list is empty-filtered (a set-but-empty value declares nothing).
/// Both at once is the netconfig layer's named error — the driver
/// still fails closed (65) rather than pick a winner: a
/// hand-constructed env could present both, and an ambiguous trust
/// verdict is never resolved by guessing.
fn trust_mode(env: &dyn Env) -> Result<Option<TrustMode>, DriverError> {
    let platform = env.var(TRUST_PLATFORM_ENV).is_some();
    let extra: Vec<PathBuf> = env_var(env, TRUST_EXTRA_CA_ENV)
        .map(|v| std::env::split_paths(&v).collect())
        .unwrap_or_default();
    match (platform, extra.is_empty()) {
        (true, false) => Err(manifest(format!(
            "{TRUST_PLATFORM_ENV} and {TRUST_EXTRA_CA_ENV} are both set — the trust verdict is ambiguous (the netconfig layer refuses this combination: the OS verifier cannot take added roots); unset one of them"
        ))),
        (true, true) => Ok(Some(TrustMode::Platform)),
        (false, false) => Ok(Some(TrustMode::ExtraCa(extra))),
        (false, true) => Ok(None),
    }
}

/// The merged bundle (spec 17 §2.3): the image's bare cert + the
/// conveyed trust material + the operator store's CAs (tebako#541 —
/// absent verdict and absent store never reach here), written as ONE PEM
/// file beside the bare copy, content-keyed by the merge inputs
/// (`cert-merged-<sha256(mode ‖ store ‖ bare bytes ‖ inputs)>.pem`) so a
/// changed verdict or store never reads a stale merge. An earlier
/// boot's bundle is served only after it re-hashes to its recorded
/// digest (the write-once discipline of every extraction). Fail closed:
/// a malformed or unreadable `extra_ca` PEM, an unenumerable or empty
/// platform store, a corrupt store file, is a named 65 — never the
/// image bundle alone.
fn merge_bundle(
    hit: &CertHit,
    mode: Option<&TrustMode>,
    store: &[PathBuf],
    enumerate_platform: fn() -> Result<Vec<Vec<u8>>, DriverError>,
) -> Result<PathBuf, DriverError> {
    // The bare copy is the verified, read-only materialization — reading
    // it back is the image's bytes by the record's construction.
    let image_pem = std::fs::read(&hit.host).map_err(|e| {
        io(format!(
            "cannot read the materialized cert '{}': {e}",
            hit.host.display()
        ))
    })?;
    use sha2::Digest as _;
    let mut key = sha2::Sha256::new();
    let mut extras: Vec<Vec<u8>> = Vec::new();
    match mode {
        #[cfg(not(target_os = "wasi"))]
        Some(TrustMode::Platform) => {
            key.update(b"platform\n");
            for der in enumerate_platform()? {
                key.update(&der);
                extras.push(pem_block(&der));
            }
        }
        #[cfg(target_os = "wasi")]
        Some(TrustMode::Platform) => {
            let _ = enumerate_platform;
            return Err(preview1_trust_refusal(
                "the platform trust store merge (TEBAKO_TLS_PLATFORM_ROOTS)",
            ));
        }
        Some(TrustMode::ExtraCa(paths)) => {
            key.update(b"extra-ca\n");
            for path in paths {
                let bytes = read_extra_ca(path)?;
                key.update(&bytes);
                extras.push(bytes);
            }
        }
        None => {}
    }
    if !store.is_empty() {
        key.update(b"store\n");
        for path in store {
            let bytes = read_store_ca(path)?;
            key.update(&bytes);
            extras.push(bytes);
        }
    }
    key.update(&image_pem);
    let key = crate::exec_cache::hex(&key.finalize());
    let parent = hit.host.parent().ok_or_else(|| {
        io(format!(
            "the materialized cert '{}' has no parent directory",
            hit.host.display()
        ))
    })?;
    let target = parent.join(format!("cert-merged-{key}.pem"));
    let label = "the merged cert bundle";
    if target.exists() {
        verify_recorded(&target, &hit.dir, label)?;
        return Ok(target);
    }
    let mut merged = image_pem;
    if !merged.ends_with(b"\n") {
        merged.push(b'\n');
    }
    for extra in &extras {
        merged.extend_from_slice(extra);
        if !merged.ends_with(b"\n") {
            merged.push(b'\n');
        }
    }
    install_synthesized(&target, &merged, label)?;
    tebako_log::log!(
        tebako_log::Level::Debug,
        "driver",
        "trust bridge merged {} extra block(s) into {}",
        extras.len(),
        target.display()
    );
    Ok(target)
}

/// The platform trust store, enumerated (spec 17 §2.3's platform mode) —
/// DER blocks in the store's own order, with every eMudhra/emSign
/// certificate removed (tebako-http's distrust policy; the CA never
/// enters a tebako-assembled bundle even when the OS store still carries
/// it). Fail closed: any enumeration error, or an empty store, is a
/// named 65 (an enterprise MITM CA that did not land must never degrade
/// into the image bundle alone).
#[cfg(not(target_os = "wasi"))]
fn enumerate_platform_roots() -> Result<Vec<Vec<u8>>, DriverError> {
    // rustls-native-certs' env-aware leg honors SSL_CERT_FILE /
    // SSL_CERT_DIR, but this enumeration must name the OS STORE: an
    // inherited SSL_CERT_FILE here is typically the stale in-VFS
    // spelling (the cert convention's own rewrite case), which native
    // IO cannot read — a false enumeration failure. Scrub the pair for
    // the call, restore after; a real user host-path SSL_CERT_FILE wins
    // at export precedence regardless (cert_env), so it is never the
    // merge's input.
    let saved: Vec<(&str, Option<std::ffi::OsString>)> = ["SSL_CERT_FILE", "SSL_CERT_DIR"]
        .into_iter()
        .map(|k| (k, std::env::var_os(k)))
        .collect();
    for (k, _) in &saved {
        std::env::remove_var(k);
    }
    let result = rustls_native_certs::load_native_certs();
    for (k, v) in saved {
        if let Some(v) = v {
            std::env::set_var(k, v);
        }
    }
    if !result.errors.is_empty() {
        return Err(manifest(format!(
            "{TRUST_PLATFORM_ENV} is set but the platform trust store could not be enumerated: {} ({} error(s)) — refusing to boot with the image bundle alone",
            result.errors[0],
            result.errors.len()
        )));
    }
    if result.certs.is_empty() {
        return Err(manifest(format!(
            "{TRUST_PLATFORM_ENV} is set but the platform trust store enumerated zero certificates — refusing to boot with the image bundle alone"
        )));
    }
    let der_certs: Vec<Vec<u8>> = result
        .certs
        .iter()
        .map(|c| c.as_ref().to_vec())
        .collect::<Vec<Vec<u8>>>();
    let (kept, dropped) = tebako_http::distrust::retain_trusted(der_certs);
    if dropped > 0 {
        tebako_log::log!(
            tebako_log::Level::Debug,
            "driver",
            "trust bridge: dropped {dropped} distrusted (eMudhra/emSign) certificate(s) from the platform store enumeration"
        );
    }
    if kept.is_empty() {
        return Err(manifest(format!(
            "{TRUST_PLATFORM_ENV} is set but every certificate in the platform trust store is distrusted (eMudhra/emSign) — refusing to boot with an empty merged bundle"
        )));
    }
    Ok(kept)
}

/// One DER block's PEM spelling (RFC 7468: `CERTIFICATE` armor,
/// 64-column base64, LF endings — the OpenSSL bundle grammar the image's
/// `cert.pem` already speaks).
#[cfg(not(target_os = "wasi"))]
fn pem_block(der: &[u8]) -> Vec<u8> {
    use base64ct::Encoding as _;
    let b64 = base64ct::Base64::encode_string(der);
    let mut out = Vec::with_capacity(b64.len() + 64);
    out.extend_from_slice(b"-----BEGIN CERTIFICATE-----\n");
    for line in b64.as_bytes().chunks(64) {
        out.extend_from_slice(line);
        out.push(b'\n');
    }
    out.extend_from_slice(b"-----END CERTIFICATE-----\n");
    out
}

/// Read + validate one `extra_ca` file — tebako-http's parse rule
/// mirrored at the consumption point (the loader plane validates at
/// fetch, the runtime at boot: different moments, same rule): every
/// certificate block parses, and at least one exists. A block that
/// belongs to the distrusted eMudhra hierarchy is the named 65 — the
/// CA never enters a tebako-assembled bundle, and a drop is never
/// silent. The bytes return verbatim — the merged bundle carries the
/// file's own spelling. A malformed or unreadable file is a named 65
/// (fail closed).
#[cfg(not(target_os = "wasi"))]
fn read_extra_ca(path: &Path) -> Result<Vec<u8>, DriverError> {
    let bytes = std::fs::read(path).map_err(|e| {
        manifest(format!(
            "cannot read the extra CA '{}' conveyed by {TRUST_EXTRA_CA_ENV}: {e}",
            path.display()
        ))
    })?;
    let mut count = 0usize;
    for item in rustls_pki_types::CertificateDer::pem_slice_iter(&bytes) {
        let der = item.map_err(|e| {
            manifest(format!(
                "the extra CA '{}' conveyed by {TRUST_EXTRA_CA_ENV} does not parse: {e} — expected PEM (-----BEGIN CERTIFICATE-----)",
                path.display()
            ))
        })?;
        if tebako_http::distrust::is_distrusted(&der) {
            return Err(manifest(format!(
                "the extra CA '{}' conveyed by {TRUST_EXTRA_CA_ENV} carries an eMudhra/emSign certificate — that CA is distrusted (2026-10 intermediate-key incident) and never enters a tebako trust set",
                path.display()
            )));
        }
        count += 1;
    }
    if count == 0 {
        return Err(manifest(format!(
            "no certificate block parses from the extra CA '{}' conveyed by {TRUST_EXTRA_CA_ENV} — expected PEM (-----BEGIN CERTIFICATE-----)",
            path.display()
        )));
    }
    Ok(bytes)
}

// ---------------------------------------------------------------------
// The operator CA store (tebako#541 — spec 22 §4's store arm)
// ---------------------------------------------------------------------

/// The operator CA store's PEM files (`<home>/trust/ca/*.pem`), sorted
/// by path for a deterministic merge key. An absent dir declares
/// nothing; an undiscoverable home declares nothing (debug-noted — boot
/// never fails because the operator store cannot be located); an
/// UNREADABLE existing dir is the named 65 (fail closed — the
/// operator's declared CAs must never silently drop out of the
/// bundle).
fn trust_store_pems(env: &dyn Env) -> Result<Vec<PathBuf>, DriverError> {
    let home = match tpkg::runtime_store::tebako_home(|k| env_var(env, k)) {
        Ok(home) => home,
        Err(e) => {
            tebako_log::log!(
                tebako_log::Level::Debug,
                "driver",
                "tebako home undiscoverable ({e}) — no trust store arm"
            );
            return Ok(Vec::new());
        }
    };
    let dir = tpkg::runtime_store::trust_ca_dir(&home);
    let read = match std::fs::read_dir(&dir) {
        Ok(read) => read,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(manifest(format!(
                "cannot read the CA trust store '{}': {e} — refusing to boot without the operator's declared CAs",
                dir.display()
            )))
        }
    };
    let mut pems = Vec::new();
    for entry in read {
        let entry = entry.map_err(|e| {
            manifest(format!(
                "cannot enumerate the CA trust store '{}': {e}",
                dir.display()
            ))
        })?;
        let path = entry.path();
        // Direct *.pem files only — a stray .DS_Store or subdirectory is
        // not the operator's declaration.
        if path.is_file() && path.extension().is_some_and(|ext| ext == "pem") {
            pems.push(path);
        }
    }
    pems.sort();
    Ok(pems)
}

/// Read + validate one trust-store CA file — the conveyed extra_ca's
/// parse rule at the store's own wording (every block parses, at least
/// one exists; the merged bundle carries the file's own spelling). A
/// block that belongs to the distrusted eMudhra hierarchy is a named 65
/// naming the removal verb — the CA never enters a tebako-assembled
/// bundle, and a drop is never silent. A corrupt store file is a named
/// 65 (fail closed) naming the same verb.
#[cfg(not(target_os = "wasi"))]
fn read_store_ca(path: &Path) -> Result<Vec<u8>, DriverError> {
    let bytes = std::fs::read(path).map_err(|e| {
        manifest(format!(
            "cannot read the trust store CA '{}': {e}",
            path.display()
        ))
    })?;
    let mut count = 0usize;
    for item in rustls_pki_types::CertificateDer::pem_slice_iter(&bytes) {
        let der = item.map_err(|e| {
            manifest(format!(
                "the trust store CA '{}' does not parse: {e} — expected PEM (-----BEGIN CERTIFICATE-----); fix the file or remove it with `tebako trust remove <name>`",
                path.display()
            ))
        })?;
        if tebako_http::distrust::is_distrusted(&der) {
            return Err(manifest(format!(
                "the trust store CA '{}' carries an eMudhra/emSign certificate — that CA is distrusted (2026-10 intermediate-key incident) and never enters a tebako trust set; remove it with `tebako trust remove <name>`",
                path.display()
            )));
        }
        count += 1;
    }
    if count == 0 {
        return Err(manifest(format!(
            "no certificate block parses from the trust store CA '{}' — expected PEM (-----BEGIN CERTIFICATE-----); fix the file or remove it with `tebako trust remove <name>`",
            path.display()
        )));
    }
    Ok(bytes)
}

/// The preview1 trust-bridge refusal (spec 17 §1a): the trust bridge
/// needs the OS trust store (an enumerated platform store) and the PEM
/// parse/distrust dependencies (tebako-http's distrust filter, rustls's
/// PEM parser) — under wasm32-wasip1 preview1 there is no platform
/// store and no sockets, and the build carries neither dependency, so
/// a request that names a trust-bridge input is refused by name
/// (ENOTSUP, the manifest class) rather than booting without it.
#[cfg(any(target_os = "wasi", test))]
fn preview1_trust_refusal(what: &str) -> DriverError {
    manifest(format!(
        "ENOTSUP: {what} is unavailable under wasm32-wasip1 preview1 (no OS trust store, no sockets, no PEM trust-bridge dependency); refusing rather than booting without the declared trust inputs"
    ))
}

#[cfg(target_os = "wasi")]
fn enumerate_platform_roots() -> Result<Vec<Vec<u8>>, DriverError> {
    Err(preview1_trust_refusal(
        "the platform trust store enumeration (TEBAKO_TLS_PLATFORM_ROOTS)",
    ))
}

#[cfg(target_os = "wasi")]
fn read_extra_ca(_path: &Path) -> Result<Vec<u8>, DriverError> {
    Err(preview1_trust_refusal(
        "the extra_ca trust merge (TEBAKO_EXTRA_CA)",
    ))
}

#[cfg(target_os = "wasi")]
fn read_store_ca(_path: &Path) -> Result<Vec<u8>, DriverError> {
    Err(preview1_trust_refusal("the operator CA trust store merge"))
}

/// The no-declared-cert arm (tebako#541 — the POSIX case: today's POSIX
/// runtime images declare no `ssl/cert.pem`): the bundle IS the
/// enumerated platform store (the base bundle's owner — rendered to PEM
/// at boot, never a snapshot) plus a conveyed extra_ca list plus the
/// operator store, content-keyed under the fixed `store-trust`
/// resources namespace with the same write-once record discipline as an
/// extraction. Platform enumeration fails closed exactly as the
/// platform-verdict merge does.
fn store_trust_bundle(
    env: &dyn Env,
    cache: &str,
    store: &[PathBuf],
    enumerate_platform: fn() -> Result<Vec<Vec<u8>>, DriverError>,
) -> Result<PathBuf, DriverError> {
    use sha2::Digest as _;
    let mut key = sha2::Sha256::new();
    key.update(b"store-trust\n");
    let mut blocks: Vec<Vec<u8>> = Vec::new();
    #[cfg(not(target_os = "wasi"))]
    for der in enumerate_platform()? {
        key.update(&der);
        blocks.push(pem_block(&der));
    }
    #[cfg(target_os = "wasi")]
    {
        let _ = enumerate_platform()?;
    }
    // A conveyed extra_ca verdict merges too (a platform verdict IS the
    // base; no verdict adds nothing).
    if let Some(TrustMode::ExtraCa(paths)) = trust_mode(env)? {
        for path in paths {
            let bytes = read_extra_ca(&path)?;
            key.update(&bytes);
            blocks.push(bytes);
        }
    }
    for path in store {
        let bytes = read_store_ca(path)?;
        key.update(&bytes);
        blocks.push(bytes);
    }
    let key = crate::exec_cache::hex(&key.finalize());
    let dir = Path::new(cache).join("resources").join("store-trust");
    let target = dir.join(format!("cert-merged-{key}.pem"));
    let label = "the trust store bundle";
    if target.exists() {
        verify_recorded(&target, &dir, label)?;
        return Ok(target);
    }
    let mut merged = Vec::new();
    for block in &blocks {
        merged.extend_from_slice(block);
        if !merged.ends_with(b"\n") {
            merged.push(b'\n');
        }
    }
    install_synthesized(&target, &merged, label)?;
    tebako_log::log!(
        tebako_log::Level::Debug,
        "driver",
        "trust store bundle: {} block(s) into {}",
        blocks.len(),
        target.display()
    );
    Ok(target)
}

/// Install synthesized bytes under the same write-once discipline as an
/// extraction (the trust bridge's merged bundle never rode the VFS):
/// stage, refuse a staged copy that does not hash to the intended bytes
/// (70), then the shared record-first tail.
fn install_synthesized(target: &Path, bytes: &[u8], label: &str) -> Result<(), DriverError> {
    let parent = target.parent().ok_or_else(|| {
        io(format!(
            "the materialization target '{}' has no parent directory",
            target.display()
        ))
    })?;
    std::fs::create_dir_all(parent).map_err(|e| {
        io(format!(
            "cannot create the resources dir '{}': {e}",
            parent.display()
        ))
    })?;
    let tmp = parent.join(format!(
        ".{}.part-{}",
        target
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default(),
        std::process::id()
    ));
    std::fs::write(&tmp, bytes)
        .map_err(|e| io(format!("cannot stage '{}': {e}", tmp.display())))?;
    let want = {
        let mut hasher = tpkg::merkle::FileHasher::new();
        hasher.update(bytes);
        hasher.finish()
    };
    if hash_host_file(&tmp)? != want {
        let _ = std::fs::remove_file(&tmp);
        return Err(sha(format!(
            "the staged copy of {label} does not match the synthesized bytes — installation is not faithful"
        )));
    }
    install_staged(target, &tmp, &want)
}

/// The install tail shared by extraction and synthesized content: the
/// digest record lands FIRST (content without a record is foreign by
/// construction — a crash between the renames leaves a harmless
/// record-only state the next pass overwrites), then the content, then
/// read-only (Rule R3).
fn install_staged(target: &Path, tmp: &Path, served: &MerkleDigest) -> Result<(), DriverError> {
    let parent = target.parent().ok_or_else(|| {
        io(format!(
            "the materialization target '{}' has no parent directory",
            target.display()
        ))
    })?;
    let record = format!("{}\n", tpkg::merkle::render_tree_hash(served));
    let record_tmp = parent.join(format!(
        ".{}{RECORD_SUFFIX}.part-{}",
        target
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default(),
        std::process::id()
    ));
    std::fs::write(&record_tmp, &record).map_err(|e| {
        io(format!(
            "cannot stage the digest record '{}': {e}",
            record_tmp.display()
        ))
    })?;
    std::fs::rename(&record_tmp, record_path(target)).map_err(|e| {
        io(format!(
            "cannot install the digest record for '{}': {e}",
            target.display()
        ))
    })?;
    std::fs::rename(tmp, target).map_err(|e| {
        io(format!(
            "cannot install the materialized '{}': {e}",
            target.display()
        ))
    })?;
    // Rule R3: read-only. After the rename so the staging writes never
    // race the attribute.
    set_readonly(target)
}

/// Rule R3's read-only install attribute (shared with the spec-17 §7
/// tree tier's per-file installs).
fn set_readonly(target: &Path) -> Result<(), DriverError> {
    let mut perms = std::fs::metadata(target)
        .map_err(|e| {
            io(format!(
                "cannot stat the materialized '{}': {e}",
                target.display()
            ))
        })?
        .permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(target, perms).map_err(|e| {
        io(format!(
            "cannot make the materialized '{}' read-only: {e}",
            target.display()
        ))
    })?;
    Ok(())
}

/// The record path of an extraction target (`<target>.tfs-digest`).
fn record_path(target: &Path) -> PathBuf {
    let mut p = target.as_os_str().to_os_string();
    p.push(RECORD_SUFFIX);
    PathBuf::from(p)
}

/// The merkle file digest of a host file, streamed.
fn hash_host_file(path: &Path) -> Result<MerkleDigest, DriverError> {
    let mut file = std::fs::File::open(path)
        .map_err(|e| io(format!("cannot read '{}': {e}", path.display())))?;
    let mut hasher = tpkg::merkle::FileHasher::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = std::io::Read::read(&mut file, &mut buf)
            .map_err(|e| io(format!("cannot read '{}': {e}", path.display())))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finish())
}

/// Stream one mounted regular file to a staging file, hashing in
/// flight; the returned digest commits the bytes the image served.
/// `tracker` is the per-mount materialization ceiling's in-flight
/// accountant (tebako#1102): each chunk is accounted BEFORE it lands,
/// and the crossing refuses mid-write — the staging file is abandoned,
/// never renamed into place (the tmp+rename discipline's atomicity).
fn stream_out(
    vfs: &str,
    tmp: &Path,
    mut tracker: Option<&mut tfs::quota::QuotaTracker>,
) -> Result<MerkleDigest, DriverError> {
    let mut ctx = context().write().unwrap();
    let fd = ctx.open(vfs, libc::O_RDONLY).map_err(|e| {
        io(format!(
            "cannot read '{vfs}' from the mounted image: {}",
            errno_text(e)
        ))
    })?;
    let result = (|| {
        let mut out = std::fs::File::create(tmp)
            .map_err(|e| io(format!("cannot stage '{}': {e}", tmp.display())))?;
        let mut hasher = tpkg::merkle::FileHasher::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = ctx.read(fd, &mut buf).map_err(|e| {
                io(format!(
                    "cannot read '{vfs}' from the mounted image: {}",
                    errno_text(e)
                ))
            })?;
            if n == 0 {
                break;
            }
            if let Some(tracker) = tracker.as_deref_mut() {
                tracker
                    .account(n as u64)
                    .map_err(|exceeded| io(exceeded.to_string()))?;
            }
            hasher.update(&buf[..n]);
            std::io::Write::write_all(&mut out, &buf[..n])
                .map_err(|e| io(format!("cannot stage '{}': {e}", tmp.display())))?;
        }
        Ok(hasher.finish())
    })();
    let _ = ctx.close(fd);
    result
}

/// Extract one declared path: whole-file, read-only, verified (the
/// module doc's protocol). `dir` is the image's resources namespace;
/// `image_key` is the mount's exec-cache segregation key (the quota
/// attribution, tebako#1102). Returns the materialized host path (fresh
/// or verified cache hit).
fn extract_one(
    dir: &Path,
    mount: &str,
    declared: &str,
    image_key: &str,
) -> Result<PathBuf, DriverError> {
    let vfs = join_mount(mount, declared);
    // Whole files only: a declared-but-absent or non-file path is the
    // manifest lying (Rule R3) — a named 65, never a skipped entry.
    let stat = context().read().unwrap().stat(&vfs).map_err(|e| {
        if e == libc::ENOENT {
            manifest(format!(
                "the image mounted at '{mount}' declares materialize '{declared}' but '{vfs}' is absent from the image — the payload's self-description lies"
            ))
        } else {
            io(format!("cannot stat '{vfs}' in the mounted image: {}", errno_text(e)))
        }
    })?;
    if stat.entry_type != tfs::EntryType::File {
        return Err(manifest(format!(
            "the image mounted at '{mount}' declares materialize '{declared}' but '{vfs}' is not a regular file (materialize lists whole files) — the payload's self-description lies"
        )));
    }
    // The manifest grammar (validated at parse: absolute, no '..'
    // components) makes this join namespace-safe by construction.
    let target = dir.join(declared.trim_start_matches('/'));
    if target.exists() {
        verify_recorded(&target, dir, declared)?;
        return Ok(target);
    }
    let parent = target.parent().ok_or_else(|| {
        io(format!(
            "the materialization target '{}' has no parent directory",
            target.display()
        ))
    })?;
    std::fs::create_dir_all(parent).map_err(|e| {
        io(format!(
            "cannot create the resources dir '{}': {e}",
            parent.display()
        ))
    })?;
    let tmp = parent.join(format!(
        ".{}.part-{}",
        target
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default(),
        std::process::id()
    ));
    // tebako#1102: the per-mount materialization ceiling — measured once
    // at write start (the cache-hit path above installs nothing and
    // never checks), then accounted in flight by stream_out. A
    // measurement failure refuses named (74), never an unmeasured write.
    let mut tracker = tfs::quota::QuotaTracker::begin(image_key, mount).map_err(io)?;
    let served = match stream_out(&vfs, &tmp, tracker.as_mut()) {
        Ok(served) => served,
        Err(e) => {
            // A quota refusal's staging is cleaned (the tmp sibling is
            // never left for the next run to trip over); other failures
            // keep the pre-quota litter rule.
            if tracker.as_ref().is_some_and(|t| t.exceeded()) {
                let _ = std::fs::remove_file(&tmp);
            }
            return Err(e);
        }
    };
    // The staged copy must carry exactly the bytes the image served —
    // the record describes the copy, or the boot never installs it.
    if hash_host_file(&tmp)? != served {
        let _ = std::fs::remove_file(&tmp);
        return Err(sha(format!(
            "the staged copy of '{declared}' does not match the bytes the image served — extraction is not faithful"
        )));
    }
    install_staged(&target, &tmp, &served)?;
    tebako_log::log!(
        tebako_log::Level::Debug,
        "driver",
        "materialized declared={declared} at={}",
        target.display()
    );
    Ok(target)
}

/// The write-once case: serve an earlier boot's copy only after it
/// re-hashes to its recorded digest. Anything else — a missing/corrupt
/// record, foreign content, a hash mismatch — is the cache tampered or
/// corrupt: a named 70, never a silently served corruption.
fn verify_recorded(target: &Path, dir: &Path, declared: &str) -> Result<(), DriverError> {
    if !target.is_file() {
        return Err(sha(format!(
            "the materialized '{declared}' in the exec cache is not a regular file — the cache is tampered or corrupt; remove '{}' to force re-extraction",
            dir.display()
        )));
    }
    let Ok(record) = std::fs::read_to_string(record_path(target)) else {
        return Err(sha(format!(
            "the materialized '{declared}' in the exec cache carries no digest record — refusing to serve unverified content; remove '{}' to force re-extraction",
            dir.display()
        )));
    };
    let Some(want) = tpkg::merkle::parse_tree_hash(record.trim()) else {
        return Err(sha(format!(
            "the digest record of '{declared}' in the exec cache is corrupt — remove '{}' to force re-extraction",
            dir.display()
        )));
    };
    let got = hash_host_file(target)?;
    if got != want {
        return Err(sha(format!(
            "the materialized '{declared}' in the exec cache fails verification against its recorded digest — the cache is tampered or corrupt; remove '{}' to force re-extraction",
            dir.display()
        )));
    }
    tebako_log::log!(
        tebako_log::Level::Debug,
        "driver",
        "materialize cache hit declared={declared} at={}",
        target.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preview1_trust_refusal_is_named_enotsup() {
        let err = preview1_trust_refusal("the platform trust store enumeration");
        assert_eq!(err.code, crate::EX_TEBAKO_MANIFEST);
        assert!(err.message.starts_with("ENOTSUP:"), "{:?}", err.message);
        assert!(err.message.contains("wasm32-wasip1"), "{:?}", err.message);
    }
    use std::cell::RefCell;
    use std::collections::HashMap;

    fn temp(tag: &str) -> PathBuf {
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "tebako-driver-materialize-{tag}-{}-{uniq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    struct MapEnv(RefCell<HashMap<String, String>>);

    impl Env for MapEnv {
        fn var(&self, key: &str) -> Option<String> {
            self.0.borrow().get(key).cloned()
        }
        fn set_var(&self, key: &str, value: &str) {
            self.0
                .borrow_mut()
                .insert(key.to_string(), value.to_string());
        }
        fn names_with_prefix(&self, prefix: &str) -> Vec<String> {
            self.0
                .borrow()
                .keys()
                .filter(|k| k.starts_with(prefix))
                .cloned()
                .collect()
        }
    }

    #[test]
    fn the_record_path_appends_its_suffix() {
        assert_eq!(
            record_path(Path::new("/r/lib/cacert.pem")),
            Path::new("/r/lib/cacert.pem.tfs-digest")
        );
        // A suffix-less name gains one; an existing extension is kept.
        assert_eq!(
            record_path(Path::new("/r/ICUDATA")),
            Path::new("/r/ICUDATA.tfs-digest")
        );
    }

    #[test]
    fn the_record_round_trips_and_detects_tampering() {
        let dir = temp("record");
        let target = dir.join("cert.pem");
        std::fs::write(&target, b"CERT\n").unwrap();
        let digest = hash_host_file(&target).unwrap();
        std::fs::write(
            record_path(&target),
            format!("{}\n", tpkg::merkle::render_tree_hash(&digest)),
        )
        .unwrap();
        // A faithful copy with its record verifies.
        verify_recorded(&target, &dir, "/cert.pem").unwrap();
        // A tampered copy fails verification by name (70).
        std::fs::write(&target, b"FORGED\n").unwrap();
        let err = verify_recorded(&target, &dir, "/cert.pem").unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_SHA, "{}", err.message);
        assert!(err.message.contains("/cert.pem"), "{}", err.message);
        // A corrupt record is the same family.
        std::fs::write(record_path(&target), b"not a digest\n").unwrap();
        let err = verify_recorded(&target, &dir, "/cert.pem").unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_SHA, "{}", err.message);
        // Content without a record is foreign — never served.
        std::fs::remove_file(record_path(&target)).unwrap();
        let err = verify_recorded(&target, &dir, "/cert.pem").unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_SHA, "{}", err.message);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_without_the_exec_cache_export_is_a_named_error() {
        // boot() always exports first; the surface is contractual.
        let env = MapEnv(RefCell::new(HashMap::new()));
        let err = extract(&[], &env, "/__tfs__").unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_IO, "{}", err.message);
        assert!(
            err.message.contains(crate::exec_cache::VAR),
            "{}",
            err.message
        );
    }

    #[test]
    fn extract_without_declarations_creates_nothing() {
        let dir = temp("no-decl");
        let env = env_with(&[
            (crate::exec_cache::VAR, dir.to_str().unwrap()),
            // Pin the operator store to an absent dir (tebako#541's arm
            // is the separate surface).
            ("TEBAKO_HOME", dir.join("home").to_str().unwrap()),
        ]);
        // No env image, no payload images: nothing to consult, nothing
        // created — and no cert declared, so the env stays untouched
        // (the POSIX no-op).
        extract(&[], &env, "/__tfs__").unwrap();
        assert!(!dir.join("resources").exists());
        assert!(!env.0.borrow().contains_key(CERT_ENV));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn env_with(pairs: &[(&str, &str)]) -> MapEnv {
        MapEnv(RefCell::new(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        ))
    }

    #[test]
    fn the_cert_convention_names_component_aligned_paths() {
        assert!(is_cert("/ssl/cert.pem"));
        assert!(is_cert("ssl/cert.pem"));
        assert!(is_cert("/foo/ssl/cert.pem"));
        // Not component-aligned — no false positive on a prefix.
        assert!(!is_cert("/my-ssl/cert.pem"));
        assert!(!is_cert("/ssl/cert.pem.bak"));
        assert!(!is_cert("/lib/libcrypto.so"));
    }

    #[test]
    fn under_root_is_separator_and_drive_case_insensitive() {
        // POSIX spellings compare exactly.
        assert!(under_root("/__tfs__/ssl/cert.pem", "/__tfs__"));
        assert!(!under_root("/__TFS__/ssl/cert.pem", "/__tfs__"));
        assert!(!under_root("/etc/ssl/cert.pem", "/__tfs__"));
        // A drive-qualified root (the windows spelling) compares
        // ASCII-case-insensitively and reads `\` as `/`.
        assert!(under_root("A:/t/ssl/cert.pem", "A:/t"));
        assert!(under_root("a:/t/ssl/cert.pem", "A:/t"));
        assert!(under_root("A:\\t\\ssl\\cert.pem", "A:/t"));
        assert!(!under_root("C:/Users/x/cert.pem", "A:/t"));
        // Boundary discipline: the root itself is under itself; a
        // sibling with a shared prefix is not.
        assert!(under_root("A:/t", "A:/t"));
        assert!(!under_root("/__tfs__x/ssl/cert.pem", "/__tfs__"));
        assert!(!under_root("A:/tx/ssl/cert.pem", "A:/t"));
    }

    #[test]
    fn cert_env_sets_rewrites_or_defers() {
        let host = "/tmp/tebako-exec-k/resources/i/ssl/cert.pem";
        // Unset → set to the materialized host path.
        assert_eq!(cert_env(None, host, "/__tfs__").as_deref(), Some(host));
        // Under the effective root → the stale in-VFS spelling rewrites,
        // POSIX and windows spellings alike.
        assert_eq!(
            cert_env(Some("/__tfs__/ssl/cert.pem".to_string()), host, "/__tfs__").as_deref(),
            Some(host)
        );
        assert_eq!(
            cert_env(Some("A:/t/ssl/cert.pem".to_string()), host, "A:/t").as_deref(),
            Some(host)
        );
        // A real host path outside the root is the user's own setting —
        // untouched.
        assert_eq!(
            cert_env(Some("/etc/ssl/cert.pem".to_string()), host, "/__tfs__"),
            None
        );
        assert_eq!(
            cert_env(Some("C:/Users/x/cert.pem".to_string()), host, "A:/t"),
            None
        );
    }

    #[test]
    fn export_cert_applies_the_decision_to_the_env() {
        // Unset → set.
        let env = env_with(&[]);
        export_cert(&env, "/__tfs__", Path::new("/cache/ssl/cert.pem"));
        assert_eq!(
            env.0.borrow().get(CERT_ENV).map(String::as_str),
            Some("/cache/ssl/cert.pem")
        );
        // Empty reads as unset (the env_var filter) → set.
        let env = env_with(&[(CERT_ENV, "")]);
        export_cert(&env, "/__tfs__", Path::new("/cache/ssl/cert.pem"));
        assert_eq!(
            env.0.borrow().get(CERT_ENV).map(String::as_str),
            Some("/cache/ssl/cert.pem")
        );
        // A stale in-VFS spelling inherited from an outer tebako process
        // rewrites to this boot's materialized copy.
        let env = env_with(&[(CERT_ENV, "A:/t/ssl/cert.pem")]);
        export_cert(&env, "A:/t", Path::new("C:/cache/ssl/cert.pem"));
        assert_eq!(
            env.0.borrow().get(CERT_ENV).map(String::as_str),
            Some("C:/cache/ssl/cert.pem")
        );
        // A real host path wins.
        let env = env_with(&[(CERT_ENV, "/etc/ssl/cert.pem")]);
        export_cert(&env, "/__tfs__", Path::new("/cache/ssl/cert.pem"));
        assert_eq!(
            env.0.borrow().get(CERT_ENV).map(String::as_str),
            Some("/etc/ssl/cert.pem")
        );
    }

    // -----------------------------------------------------------------
    // the trust bridge (spec 17 §2.3)
    // -----------------------------------------------------------------

    /// A materialized bare cert fixture: `<tmp>/ssl/cert.pem` + its
    /// CertHit (the resources dir is the temp root).
    fn cert_hit(tag: &str) -> (PathBuf, CertHit) {
        let dir = temp(tag);
        let ssl = dir.join("ssl");
        std::fs::create_dir_all(&ssl).unwrap();
        let host = ssl.join("cert.pem");
        std::fs::write(&host, pem_block(b"image-der-root")).unwrap();
        (dir.clone(), CertHit { host, dir })
    }

    fn never_enumerate() -> Result<Vec<Vec<u8>>, DriverError> {
        panic!("extra_ca mode never enumerates the platform store")
    }

    /// The pre-store spelling of the merge call (the store leg's own
    /// tests pass real paths).
    fn merge_bundle_no_store(
        hit: &CertHit,
        mode: &TrustMode,
        enumerate_platform: fn() -> Result<Vec<Vec<u8>>, DriverError>,
    ) -> Result<PathBuf, DriverError> {
        merge_bundle(hit, Some(mode), &[], enumerate_platform)
    }

    /// A temp home whose trust store carries the given (stem, der)
    /// CAs; answers the home and the store paths (sorted, the
    /// enumeration's own order).
    fn store_home(tag: &str, cas: &[(&str, &[u8])]) -> (PathBuf, Vec<PathBuf>) {
        let home = temp(tag);
        let ca_dir = tpkg::runtime_store::trust_ca_dir(&home);
        std::fs::create_dir_all(&ca_dir).unwrap();
        let mut paths = Vec::new();
        for (stem, der) in cas {
            let path = ca_dir.join(format!("{stem}.pem"));
            std::fs::write(&path, pem_block(der)).unwrap();
            paths.push(path);
        }
        paths.sort();
        (home, paths)
    }

    // -------------------------------------------------------------
    // The operator CA store arm (tebako#541)
    // -------------------------------------------------------------

    #[test]
    fn the_store_leg_enumerates_only_pem_files_sorted() {
        let (home, paths) = store_home("store-enum", &[("b", b"der-b"), ("a", b"der-a")]);
        let ca_dir = tpkg::runtime_store::trust_ca_dir(&home);
        // Not the operator's declaration: a stray note and a subdir.
        std::fs::write(ca_dir.join("notes.txt"), b"hi\n").unwrap();
        std::fs::create_dir_all(ca_dir.join("nested")).unwrap();
        let env = env_with(&[("TEBAKO_HOME", home.to_str().unwrap())]);
        assert_eq!(trust_store_pems(&env).unwrap(), paths);
        // An absent dir declares nothing.
        let empty = temp("store-enum-empty");
        let env = env_with(&[("TEBAKO_HOME", empty.to_str().unwrap())]);
        assert!(trust_store_pems(&env).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&empty);
    }

    #[test]
    fn the_store_leg_merges_into_the_image_bundle_without_a_verdict() {
        let (dir, hit) = cert_hit("store-merge");
        let (home, store) = store_home("store-merge", &[("corp", b"corp-der-root")]);
        let env = env_with(&[]);
        let merged = bridge_cert(&env, &hit, &store, never_enumerate).unwrap();
        let want = [pem_block(b"image-der-root"), pem_block(b"corp-der-root")].concat();
        assert_eq!(std::fs::read(&merged).unwrap(), want);
        assert!(std::fs::metadata(&merged).unwrap().permissions().readonly());
        assert!(record_path(&merged).is_file());
        // Same inputs reuse the same content-keyed path.
        let again = bridge_cert(&env, &hit, &store, never_enumerate).unwrap();
        assert_eq!(again, merged);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_store_leg_unions_with_a_conveyed_verdict() {
        let (dir, hit) = cert_hit("store-union");
        let (_home, store) = store_home("store-union", &[("corp", b"corp-der-root")]);
        fn one_root() -> Result<Vec<Vec<u8>>, DriverError> {
            Ok(vec![b"platform-der".to_vec()])
        }
        let env = env_with(&[(TRUST_PLATFORM_ENV, "1")]);
        let merged = bridge_cert(&env, &hit, &store, one_root).unwrap();
        // Image roots, then the platform store, then the operator store.
        let want = [
            pem_block(b"image-der-root"),
            pem_block(b"platform-der"),
            pem_block(b"corp-der-root"),
        ]
        .concat();
        assert_eq!(std::fs::read(&merged).unwrap(), want);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&_home);
    }

    #[test]
    fn the_store_leg_fails_closed_on_a_corrupt_store_file() {
        let (dir, hit) = cert_hit("store-corrupt");
        let (home, _) = store_home("store-corrupt", &[("good", b"good-der")]);
        let junk = tpkg::runtime_store::trust_ca_dir(&home).join("junk.pem");
        std::fs::write(&junk, b"not a pem\n").unwrap();
        let store =
            trust_store_pems(&env_with(&[("TEBAKO_HOME", home.to_str().unwrap())])).unwrap();
        let err = bridge_cert(&env_with(&[]), &hit, &store, never_enumerate).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{}", err.message);
        assert!(err.message.contains("junk.pem"), "{}", err.message);
        assert!(
            err.message.contains("tebako trust remove"),
            "{}",
            err.message
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_posix_arm_builds_the_store_bundle_on_the_platform_base() {
        let dir = temp("store-posix");
        let cache = dir.join("cache");
        let cache_s = cache.to_string_lossy().into_owned();
        let (home, store) = store_home("store-posix", &[("corp", b"corp-der-root")]);
        fn one_root() -> Result<Vec<Vec<u8>>, DriverError> {
            Ok(vec![b"platform-der".to_vec()])
        }
        let env = env_with(&[("TEBAKO_HOME", home.to_str().unwrap())]);
        let bundle = store_trust_bundle(&env, &cache_s, &store, one_root).unwrap();
        // The fixed namespace under the exec cache's resources tree.
        assert_eq!(
            bundle.parent().unwrap(),
            cache.join("resources").join("store-trust")
        );
        let want = [pem_block(b"platform-der"), pem_block(b"corp-der-root")].concat();
        assert_eq!(std::fs::read(&bundle).unwrap(), want);
        assert!(record_path(&bundle).is_file());
        // Reuse rehashes to the same path.
        let again = store_trust_bundle(&env, &cache_s, &store, one_root).unwrap();
        assert_eq!(again, bundle);
        // A conveyed extra_ca verdict joins the union.
        let ca = dir.join("extra.pem");
        std::fs::write(&ca, pem_block(b"extra-der")).unwrap();
        let env = env_with(&[
            ("TEBAKO_HOME", home.to_str().unwrap()),
            (TRUST_EXTRA_CA_ENV, ca.to_str().unwrap()),
        ]);
        let with_extra = store_trust_bundle(&env, &cache_s, &store, one_root).unwrap();
        assert_ne!(with_extra, bundle);
        let want = [
            pem_block(b"platform-der"),
            pem_block(b"extra-der"),
            pem_block(b"corp-der-root"),
        ]
        .concat();
        assert_eq!(std::fs::read(&with_extra).unwrap(), want);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_posix_arm_fails_closed_when_the_platform_store_wont_enumerate() {
        let dir = temp("store-posix-broken");
        let cache = dir.to_string_lossy().into_owned();
        let (_home, store) = store_home("store-posix-broken", &[("corp", b"corp-der-root")]);
        fn broken() -> Result<Vec<Vec<u8>>, DriverError> {
            Err(manifest("the store is a maze of twisty passages"))
        }
        let env = env_with(&[]);
        let err = store_trust_bundle(&env, &cache, &store, broken).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{}", err.message);
        assert!(err.message.contains("twisty passages"), "{}", err.message);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&_home);
    }

    #[test]
    fn extract_with_a_store_but_no_declared_cert_exports_the_posix_arm() {
        // No image declares a cert (today's POSIX runtime images) and
        // the operator store is non-empty: SSL_CERT_FILE gains the
        // store-trust bundle — the boot's only TLS trust input.
        let dir = temp("extract-store");
        let cache = dir.join("cache");
        let (home, _store) = store_home("extract-store", &[("corp", b"corp-der-root")]);
        let env = env_with(&[
            (crate::exec_cache::VAR, cache.to_str().unwrap()),
            ("TEBAKO_HOME", home.to_str().unwrap()),
        ]);
        extract(&[], &env, "/__tfs__").unwrap();
        let exported = env.0.borrow().get(CERT_ENV).cloned();
        let exported = exported.expect("SSL_CERT_FILE exported");
        let bundle = PathBuf::from(&exported);
        assert_eq!(
            bundle.parent().unwrap(),
            cache.join("resources").join("store-trust")
        );
        // The real platform store enumerated (this host has one).
        let text = std::fs::read(&bundle).unwrap();
        let count = rustls_pki_types::CertificateDer::pem_slice_iter(&text).count();
        assert!(count >= 2, "platform roots + the store CA: {count}");
        // A user-set host-path SSL_CERT_FILE wins over the arm.
        let dir2 = temp("extract-store-user");
        let env = env_with(&[
            (crate::exec_cache::VAR, dir2.to_str().unwrap()),
            ("TEBAKO_HOME", home.to_str().unwrap()),
            (CERT_ENV, "/etc/ssl/user-bundle.pem"),
        ]);
        extract(&[], &env, "/__tfs__").unwrap();
        assert_eq!(
            env.0.borrow().get(CERT_ENV).map(String::as_str),
            Some("/etc/ssl/user-bundle.pem")
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir2);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_trust_mode_read_mirrors_netconfig() {
        // Neither var → no verdict.
        assert!(trust_mode(&env_with(&[])).unwrap().is_none());
        // The platform marker is PRESENCE-based — a set-but-empty value
        // still selects the platform store (netconfig's own read).
        let env = env_with(&[(TRUST_PLATFORM_ENV, "")]);
        assert!(matches!(
            trust_mode(&env).unwrap(),
            Some(TrustMode::Platform)
        ));
        let env = env_with(&[(TRUST_PLATFORM_ENV, "1")]);
        assert!(matches!(
            trust_mode(&env).unwrap(),
            Some(TrustMode::Platform)
        ));
        // The extra-ca list is empty-filtered (set-but-empty declares
        // nothing) and splits on the OS path-list separator.
        let env = env_with(&[(TRUST_EXTRA_CA_ENV, "")]);
        assert!(trust_mode(&env).unwrap().is_none());
        let list = std::env::join_paths([Path::new("/a.pem"), Path::new("/b.pem")])
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let env = env_with(&[(TRUST_EXTRA_CA_ENV, list.as_str())]);
        match trust_mode(&env).unwrap() {
            Some(TrustMode::ExtraCa(paths)) => {
                assert_eq!(
                    paths,
                    vec![PathBuf::from("/a.pem"), PathBuf::from("/b.pem")]
                )
            }
            other => panic!("expected ExtraCa, got {other:?}"),
        }
        // Both at once: fail closed (65), never a guessed winner.
        let env = env_with(&[(TRUST_PLATFORM_ENV, "1"), (TRUST_EXTRA_CA_ENV, "/a.pem")]);
        let err = trust_mode(&env).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{}", err.message);
        assert!(err.message.contains(TRUST_PLATFORM_ENV), "{}", err.message);
        assert!(err.message.contains(TRUST_EXTRA_CA_ENV), "{}", err.message);
    }

    #[test]
    fn pem_block_renders_the_rfc7468_shape() {
        use base64ct::Encoding as _;
        // 48 bytes of DER → 64 base64 chars on one line; 72 bytes → a
        // 64-char line + a 32-char line (the 64-column wrap).
        let pem = String::from_utf8(pem_block(&[7u8; 48])).unwrap();
        assert_eq!(
            pem,
            format!(
                "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
                base64ct::Base64::encode_string(&[7u8; 48])
            ),
            "{pem}"
        );
        let pem = String::from_utf8(pem_block(&[9u8; 72])).unwrap();
        let lines: Vec<&str> = pem.lines().collect();
        assert_eq!(lines[0], "-----BEGIN CERTIFICATE-----");
        assert_eq!(lines[1].len(), 64);
        assert_eq!(lines[2].len(), 32);
        assert_eq!(lines[3], "-----END CERTIFICATE-----");
        // The block round-trips through the parser the additive mode
        // validates with.
        let parsed: Vec<_> = rustls_pki_types::CertificateDer::pem_slice_iter(pem.as_bytes())
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].as_ref(), &[9u8; 72][..]);
    }

    #[test]
    fn the_merged_bundle_keys_by_its_inputs_and_verifies() {
        let (dir, hit) = cert_hit("merge-extra");
        let ca = dir.join("corp.pem");
        let ca_bytes = pem_block(b"corp-der-root");
        std::fs::write(&ca, &ca_bytes).unwrap();
        let mode = TrustMode::ExtraCa(vec![ca]);
        let merged = merge_bundle_no_store(&hit, &mode, never_enumerate).unwrap();
        // Content-keyed name beside the bare copy.
        let name = merged.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("cert-merged-") && name.ends_with(".pem"),
            "{name}"
        );
        assert_eq!(merged.parent(), hit.host.parent());
        // The merge: image roots first, then the extra CA, verbatim.
        let want = [pem_block(b"image-der-root"), ca_bytes].concat();
        assert_eq!(std::fs::read(&merged).unwrap(), want);
        // Read-only, digest-recorded (Rule R3 + the write-once record).
        assert!(std::fs::metadata(&merged).unwrap().permissions().readonly());
        assert!(record_path(&merged).is_file());
        // Reuse: same inputs → the same path, served after rehash.
        let again = merge_bundle_no_store(&hit, &mode, never_enumerate).unwrap();
        assert_eq!(again, merged);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn changed_inputs_key_a_different_bundle() {
        let (dir, hit) = cert_hit("merge-keyed");
        let ca_a = dir.join("a.pem");
        let ca_b = dir.join("b.pem");
        std::fs::write(&ca_a, pem_block(b"corp-a")).unwrap();
        std::fs::write(&ca_b, pem_block(b"corp-b")).unwrap();
        let first = merge_bundle_no_store(
            &hit,
            &TrustMode::ExtraCa(vec![ca_a.clone()]),
            never_enumerate,
        )
        .unwrap();
        let second =
            merge_bundle_no_store(&hit, &TrustMode::ExtraCa(vec![ca_b]), never_enumerate).unwrap();
        assert_ne!(first, second);
        // Order is an input too.
        let ab = merge_bundle_no_store(
            &hit,
            &TrustMode::ExtraCa(vec![ca_a.clone(), dir.join("b.pem")]),
            never_enumerate,
        )
        .unwrap();
        let ba = merge_bundle_no_store(
            &hit,
            &TrustMode::ExtraCa(vec![dir.join("b.pem"), ca_a]),
            never_enumerate,
        )
        .unwrap();
        assert_ne!(ab, ba);
        // Platform mode keys differently from additive mode on the same
        // bytes (the mode tag is an input).
        fn one_root() -> Result<Vec<Vec<u8>>, DriverError> {
            Ok(vec![b"corp-a".to_vec()])
        }
        let platform = merge_bundle_no_store(&hit, &TrustMode::Platform, one_root).unwrap();
        assert_ne!(platform, first);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn platform_mode_merges_the_enumerated_store_as_pem() {
        let (dir, hit) = cert_hit("merge-platform");
        fn two_roots() -> Result<Vec<Vec<u8>>, DriverError> {
            Ok(vec![b"der-root-a".to_vec(), b"der-root-b".to_vec()])
        }
        let merged = merge_bundle_no_store(&hit, &TrustMode::Platform, two_roots).unwrap();
        let want = [
            pem_block(b"image-der-root"),
            pem_block(b"der-root-a"),
            pem_block(b"der-root-b"),
        ]
        .concat();
        assert_eq!(std::fs::read(&merged).unwrap(), want);
        // Every block parses back as a certificate.
        let text = std::fs::read(&merged).unwrap();
        let count = rustls_pki_types::CertificateDer::pem_slice_iter(&text).count();
        assert_eq!(count, 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_bridge_fails_closed_on_a_bad_extra_ca() {
        let (dir, hit) = cert_hit("merge-badca");
        // Unreadable → 65, naming the file and the var.
        let missing = dir.join("missing.pem");
        let err = merge_bundle_no_store(
            &hit,
            &TrustMode::ExtraCa(vec![missing.clone()]),
            never_enumerate,
        )
        .unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{}", err.message);
        assert!(err.message.contains("missing.pem"), "{}", err.message);
        assert!(err.message.contains(TRUST_EXTRA_CA_ENV), "{}", err.message);
        // No parseable certificate block → 65.
        let junk = dir.join("junk.pem");
        std::fs::write(&junk, b"not a pem\n").unwrap();
        let err = merge_bundle_no_store(&hit, &TrustMode::ExtraCa(vec![junk]), never_enumerate)
            .unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{}", err.message);
        assert!(
            err.message.contains("no certificate block"),
            "{}",
            err.message
        );
        // Nothing installed on the failure path.
        assert_eq!(
            std::fs::read_dir(hit.host.parent().unwrap())
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| e.file_name().to_string_lossy().starts_with("cert-merged-"))
                .count(),
            0
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_bridge_fails_closed_on_a_broken_platform_store() {
        let (dir, hit) = cert_hit("merge-badstore");
        fn broken() -> Result<Vec<Vec<u8>>, DriverError> {
            Err(manifest("the store is a maze of twisty passages"))
        }
        let err = merge_bundle_no_store(&hit, &TrustMode::Platform, broken).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{}", err.message);
        assert!(err.message.contains("twisty passages"), "{}", err.message);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tampered_merged_bundle_is_a_named_70() {
        let (dir, hit) = cert_hit("merge-tamper");
        let ca = dir.join("corp.pem");
        std::fs::write(&ca, pem_block(b"corp-der-root")).unwrap();
        let mode = TrustMode::ExtraCa(vec![ca]);
        let merged = merge_bundle_no_store(&hit, &mode, never_enumerate).unwrap();
        let mut perms = std::fs::metadata(&merged).unwrap().permissions();
        // Deliberate: the tamper case needs the read-only bundle
        // writable again (the same allow as boot.rs's tamper test).
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(&merged, perms).unwrap();
        std::fs::write(&merged, b"FORGED\n").unwrap();
        let err = merge_bundle_no_store(&hit, &mode, never_enumerate).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_SHA, "{}", err.message);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bridge_cert_defers_without_a_verdict() {
        let (dir, hit) = cert_hit("bridge-none");
        let env = env_with(&[]);
        let got = bridge_cert(&env, &hit, &[], never_enumerate).unwrap();
        assert_eq!(got, hit.host);
        // No merged bundle materialized.
        assert!(!hit.host.parent().unwrap().read_dir().unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("cert-merged-")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_with_a_verdict_but_no_declared_cert_is_a_noop() {
        // The POSIX case: no image declares a cert, so the verdict has
        // nothing to merge into — no export, no error (noted at debug).
        // TEBAKO_HOME pins the operator store to an absent dir (the
        // store arm is tebako#541's separate surface).
        let dir = temp("verdict-no-cert");
        let cache = dir.join("cache");
        let env = env_with(&[
            (crate::exec_cache::VAR, cache.to_str().unwrap()),
            (TRUST_PLATFORM_ENV, "1"),
            ("TEBAKO_HOME", dir.join("home").to_str().unwrap()),
        ]);
        extract(&[], &env, "/__tfs__").unwrap();
        assert!(!cache.join("resources").exists());
        assert!(!env.0.borrow().contains_key(CERT_ENV));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---------------------------------------------------------------
    // The directory arm (spec 22 §4a, tebako#1192): extract_dir walks a
    // declared subtree through the per-file class-R protocol and
    // collects the (VFS → verified copy) seam pairs.
    // ---------------------------------------------------------------

    use std::sync::MutexGuard as SyncGuard;

    // The mounts are process-global — the tests that mount serialize on
    // the crate-wide test lock (the tree.rs MountGuard pattern).
    struct MountGuard {
        _guard: SyncGuard<'static, ()>,
        tmp: PathBuf,
    }

    impl MountGuard {
        fn new(tag: &str) -> MountGuard {
            let g = crate::TEST_LOCK.lock().unwrap();
            context().write().unwrap().unmount();
            let tmp = temp(tag);
            MountGuard { _guard: g, tmp }
        }
    }

    impl Drop for MountGuard {
        fn drop(&mut self) {
            context().write().unwrap().unmount();
            let _ = std::fs::remove_dir_all(&self.tmp);
        }
    }

    fn build_zip(path: &Path, dirs: &[&str], files: &[(&str, &[u8])]) {
        use std::io::Write as _;
        let file = std::fs::File::create(path).expect("create zip");
        let mut w = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        for d in dirs {
            w.add_directory(*d, opts).unwrap();
        }
        for (name, content) in files {
            w.start_file(name, opts).unwrap();
            w.write_all(content).unwrap();
        }
        w.finish().unwrap();
    }

    fn mount(image: &Path, point: &str) {
        let m = tfs::mount::build_from_file(&image.display().to_string(), point).unwrap();
        context().write().unwrap().mount_checked(m).unwrap();
    }

    /// The fixture: a nested data subtree beside an unrelated top file.
    fn write_dirs_image(g: &MountGuard, name: &str) -> PathBuf {
        let p = g.tmp.join(name);
        build_zip(
            &p,
            &["lib/", "lib/data/", "lib/data/sub/"],
            &[
                ("lib/top.txt", b"top\n".as_slice()),
                ("lib/data/a.json", b"{\"a\":1}\n".as_slice()),
                ("lib/data/sub/b.json", b"{\"b\":2}\n".as_slice()),
            ],
        );
        p
    }

    #[test]
    fn extract_dir_walks_the_subtree_through_the_class_r_protocol() {
        let g = MountGuard::new("dirs-walk");
        let image = write_dirs_image(&g, "app.tfs");
        mount(&image, "/rt");
        let dir = g.tmp.join("cache").join("resources").join("k");
        let mut seam = Vec::new();
        extract_dir(&dir, "/rt", "/lib/data", "k", &mut seam).unwrap();
        // Both nested files landed as verified, read-only copies with
        // their digest records (the per-file protocol, not a shortcut).
        let a = dir.join("lib/data/a.json");
        let b = dir.join("lib/data/sub/b.json");
        assert_eq!(std::fs::read(&a).unwrap(), b"{\"a\":1}\n");
        assert_eq!(std::fs::read(&b).unwrap(), b"{\"b\":2}\n");
        assert!(std::fs::metadata(&a).unwrap().permissions().readonly());
        assert!(record_path(&a).is_file());
        assert!(record_path(&b).is_file());
        // The seam pairs mount-join the VFS spelling to the verified
        // copy — the mirror assembly's input.
        let vfs: Vec<&str> = seam.iter().map(|f| f.vfs.as_str()).collect();
        assert!(vfs.contains(&"/rt/lib/data/a.json"), "{vfs:?}");
        assert!(vfs.contains(&"/rt/lib/data/sub/b.json"), "{vfs:?}");
        assert!(seam.iter().all(|f| f.host.is_file()));
        // The unrelated top file did not join the walk.
        assert!(!dir.join("lib/top.txt").exists());
    }

    // The set_readonly(false) below is the point of the test: R3
    // installs read-only, and only an un-protected copy can be forged.
    #[allow(clippy::permissions_set_readonly_false)]
    #[test]
    fn extract_dir_reuses_the_verified_cache_on_a_second_walk() {
        let g = MountGuard::new("dirs-reuse");
        let image = write_dirs_image(&g, "app.tfs");
        mount(&image, "/rt");
        let dir = g.tmp.join("cache").join("resources").join("k");
        let mut seam = Vec::new();
        extract_dir(&dir, "/rt", "/lib/data", "k", &mut seam).unwrap();
        // The second walk serves the verified cache (the write-once
        // reuse path re-hashes against the records).
        let mut seam2 = Vec::new();
        extract_dir(&dir, "/rt", "/lib/data", "k", &mut seam2).unwrap();
        assert_eq!(seam2.len(), 2);
        // Tamper with one copy: the reuse path refuses by name (70).
        let a = dir.join("lib/data/a.json");
        let mut perms = std::fs::metadata(&a).unwrap().permissions();
        perms.set_readonly(false);
        std::fs::set_permissions(&a, perms).unwrap();
        std::fs::write(&a, b"FORGED\n").unwrap();
        let err = extract_dir(&dir, "/rt", "/lib/data", "k", &mut Vec::new()).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_SHA, "{}", err.message);
    }

    #[test]
    fn extract_dir_names_an_absent_root() {
        let g = MountGuard::new("dirs-absent");
        let image = write_dirs_image(&g, "app.tfs");
        mount(&image, "/rt");
        let dir = g.tmp.join("res");
        let err = extract_dir(&dir, "/rt", "/lib/nope", "k", &mut Vec::new()).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{}", err.message);
        assert!(err.message.contains("materialize_dirs"), "{}", err.message);
        assert!(err.message.contains("absent"), "{}", err.message);
    }

    #[test]
    fn extract_dir_names_a_file_root() {
        let g = MountGuard::new("dirs-fileroot");
        let image = write_dirs_image(&g, "app.tfs");
        mount(&image, "/rt");
        let dir = g.tmp.join("res");
        let err = extract_dir(&dir, "/rt", "/lib/top.txt", "k", &mut Vec::new()).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{}", err.message);
        assert!(err.message.contains("not a directory"), "{}", err.message);
    }
}
