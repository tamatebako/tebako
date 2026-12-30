//! The shared payload cache (spec 05 §3–4), mirroring tebako-cli's
//! runtime-cache semantics exactly:
//!
//! ```text
//! <root>/payloads/<name>/<version>.tfs          registry payloads (0444)
//! <root>/payloads/<name>/<version>.tfs.sha256   trust anchor ("<sha>  <file>\n")
//! <root>/payloads/<name>/<version>.tfs.origin   source reference/URL
//! <root>/payloads/<name>/.install-<version>.lock   per-entry flock
//! <root>/tmp/<name>-<version>.<pid>.part        in-flight downloads
//! ```
//!
//! Installs are serialized per entry with a flock'd lockfile (120 s
//! timeout, stale-lock hint); a fetch lands in `tmp/` first, is
//! sha256-verified, and moves into place with an atomic rename — a
//! partial install is invisible. The `.sha256` marker IS the trust
//! anchor: present ⇒ the artifact was verified at install; never
//! re-verified per run. `TEBAKO_OFFLINE=1`: cache hit or hard error.

use std::fs;
use std::path::{Path, PathBuf};

use sha2::Digest as _;

use crate::error::ResolveError;
use crate::fetch::FetchedPayload;

const TMP_DIR: &str = "tmp";
/// Same-process disambiguator for tmp names (two plans of one process
/// can stage the same entry name concurrently; cross-process rides pid).
static TMP_SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Spec 05 §4: 120 s with stale-lock hint.
const LOCK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// `$TEBAKO_HOME` or the platform default — the grammar's single owner is
/// `tpkg::runtime_store::tebako_home` (spec 00 §8/§10; spec 05 §3.1's
/// bundle-sibling tier included). The `.` fallback preserves this
/// crate's infallible signature for the nothing-resolveable case.
pub fn default_cache_root() -> PathBuf {
    tpkg::runtime_store::tebako_home(|k| std::env::var(k).ok())
        .unwrap_or_else(|_| PathBuf::from("."))
}

/// TEBAKO_OFFLINE truthiness, identical to tebako-cli (`1|true|yes`).
pub fn offline() -> bool {
    let offline = std::env::var("TEBAKO_OFFLINE")
        .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);
    let airgap = std::env::var("TEBAKO_AIRGAP")
        .map(|v| {
            !matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "" | "0" | "false" | "no" | "off"
            )
        })
        .unwrap_or(false);
    offline || airgap
}

/// Whether the install produced the entry or it was already there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallStatus {
    Hit,
    Installed,
}

/// The outcome of [`PayloadCache::seed`] (the lazy-seed verb, spec 23
/// §13.4): never an overwrite, always loud on divergence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeedOutcome {
    /// The bytes verified against the pin and were placed (markers too).
    Seeded,
    /// The entry already existed with the SAME trust anchor — nothing to
    /// do (idempotent re-seed).
    AlreadySame,
    /// The entry already exists with a DIFFERENT trust anchor — reported,
    /// never overwritten (the cache holds registry bytes; the existing
    /// anchor stays authoritative).
    Conflict { existing_sha256: String },
}

/// A cached payload entry (artifact + trust anchor).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheEntry {
    pub name: String,
    pub version: String,
    /// `<root>/payloads/<name>/<version>.tfs`
    pub path: PathBuf,
    /// Digest from the trusted `.sha256` marker (never re-computed per run).
    pub sha256: String,
    /// Source URL/reference from the `.origin` marker, when present.
    pub origin: Option<String>,
    /// The resolving registry's canonical reference from the `.registry`
    /// marker (spec 37 §7's origin binding), when the bytes resolved
    /// through one — never an alias (aliases are local and volatile).
    pub registry: Option<String>,
}

/// The prune protected set: exact `(name, version)` pairs prune never
/// removes (`PayloadCache::prune`).
pub type ProtectedSet = std::collections::BTreeSet<(String, String)>;

/// The `payloads/` tree of the shared machine cache.
pub struct PayloadCache {
    root: PathBuf,
    lock_timeout: std::time::Duration,
}

impl PayloadCache {
    /// Cache at the default machine root.
    pub fn new() -> Self {
        Self::with_root(default_cache_root())
    }

    /// Cache at an explicit root (tests, `TEBAKO_HOME` overrides).
    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        PayloadCache {
            root: root.into(),
            lock_timeout: LOCK_TIMEOUT,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Test hook: shorten the flock wait.
    pub fn set_lock_timeout(&mut self, timeout: std::time::Duration) {
        self.lock_timeout = timeout;
    }

    fn validate_key(component: &str) -> Result<(), ResolveError> {
        let bad = component.is_empty()
            || component == "."
            || component == ".."
            || component
                .chars()
                .any(|c| c == '/' || c == '\\' || c.is_control());
        if bad {
            return Err(ResolveError::InvalidCacheKey {
                key: component.to_string(),
                reason: "cache names/versions must be non-empty and contain no path separators"
                    .to_string(),
            });
        }
        Ok(())
    }

    fn entry_file(&self, name: &str, version: &str) -> Result<PathBuf, ResolveError> {
        Self::validate_key(name)?;
        Self::validate_key(version)?;
        Ok(self
            .root
            .join("payloads")
            .join(name)
            .join(format!("{version}.tfs")))
    }

    fn lock_file(&self, name: &str, version: &str) -> PathBuf {
        self.root
            .join("payloads")
            .join(name)
            .join(format!(".install-{version}.lock"))
    }

    /// Cache lookup: a hit requires the artifact AND its trust anchor
    /// (mirroring tebako-cli's image-marker rule; a malformed anchor is a
    /// miss and triggers a re-install under the lock).
    pub fn get(&self, name: &str, version: &str) -> Result<Option<CacheEntry>, ResolveError> {
        let file = self.entry_file(name, version)?;
        let marker = sha_marker(&file);
        if !(file.is_file() && marker.is_file()) {
            return Ok(None);
        }
        let Ok(text) = fs::read_to_string(&marker) else {
            return Ok(None);
        };
        let Some(sha256) = text.split_whitespace().next() else {
            return Ok(None);
        };
        if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(None);
        }
        let origin = fs::read_to_string(origin_marker(&file))
            .ok()
            .map(|s| s.trim().to_string());
        let registry = fs::read_to_string(registry_marker(&file))
            .ok()
            .map(|s| s.trim().to_string());
        Ok(Some(CacheEntry {
            name: name.to_string(),
            version: version.to_string(),
            path: file,
            sha256: sha256.to_string(),
            origin,
            registry,
        }))
    }

    /// List the cached payloads (artifact + trust anchor present), sorted
    /// by name then version like tebako-cli's runtime `entries` —
    /// read-only, for the spec-15 `cache list --json` surface.
    pub fn list(&self) -> Vec<CacheEntry> {
        let base = self.root.join("payloads");
        let mut names: Vec<String> = Vec::new();
        if let Ok(children) = fs::read_dir(&base) {
            for child in children.flatten() {
                if child.path().is_dir() {
                    names.push(child.file_name().to_string_lossy().into_owned());
                }
            }
        }
        names.sort();
        let mut out = Vec::new();
        for name in names {
            let mut versions: Vec<String> = Vec::new();
            if let Ok(files) = fs::read_dir(base.join(&name)) {
                for file in files.flatten() {
                    let file_name = file.file_name().to_string_lossy().into_owned();
                    if let Some(version) = file_name.strip_suffix(".tfs") {
                        versions.push(version.to_string());
                    }
                }
            }
            versions.sort();
            for version in versions {
                if let Ok(Some(entry)) = self.get(&name, &version) {
                    out.push(entry);
                }
            }
        }
        out
    }

    /// Prune cached payload versions (the payload arm of `cache prune`,
    /// spec 15 §4): the same cutoff math as tebako-cli's runtime
    /// `Resolver::prune` — `all` drops everything, `older_than_days`
    /// drops entries whose artifact mtime is older than now − N days, and
    /// one of the two is required ([`ResolveError::PruneNeedsSelector`]).
    /// `(name, version)` pairs in `protected` are NEVER removed, even
    /// under `all` (the locked rule: prune never strands a pin — the
    /// caller builds the set from config defaults, disabled selectors,
    /// and the per-name newest floor). Removal deletes the version's
    /// whole record — `<v>.tfs`, the `.tfs.sha256`/`.tfs.origin`/
    /// `.tfs.registry` markers, the `<v>.manifest.yaml` mirror, a
    /// materialized `<v>.tree/`, the install lock — and the `<name>/` dir when it goes empty. Returns
    /// the removed pairs in `list()` order (name, then version).
    pub fn prune(
        &self,
        all: bool,
        older_than_days: Option<u64>,
        protected: &ProtectedSet,
    ) -> Result<Vec<(String, String)>, ResolveError> {
        if !all && older_than_days.is_none() {
            return Err(ResolveError::PruneNeedsSelector);
        }
        let cutoff = older_than_days
            .map(|d| std::time::SystemTime::now() - std::time::Duration::from_secs(d * 86_400));
        let mut removed = Vec::new();
        for entry in self.list() {
            let key = (entry.name.clone(), entry.version.clone());
            if protected.contains(&key) {
                continue;
            }
            let installed_at = fs::metadata(&entry.path)
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            if !(all || cutoff.is_some_and(|c| installed_at < c)) {
                continue;
            }
            let dir = self.root.join("payloads").join(&entry.name);
            // The artifact is 0444/readonly (item 30b) — clear the bit
            // first so removal works where readonly blocks unlink.
            make_writable(&entry.path).map_err(|e| cache_io("chmod", &entry.path, e))?;
            for file in [
                entry.path.clone(),
                sha_marker(&entry.path),
                origin_marker(&entry.path),
                registry_marker(&entry.path),
                dir.join(format!("{}.manifest.yaml", entry.version)),
                dir.join(format!(".install-{}.lock", entry.version)),
            ] {
                match fs::remove_file(&file) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(cache_io("pruning", &file, e)),
                }
            }
            let tree = dir.join(format!("{}.tree", entry.version));
            if tree.is_dir() {
                fs::remove_dir_all(&tree).map_err(|e| cache_io("pruning", &tree, e))?;
            }
            // Only succeeds when nothing else remains under the name.
            let _ = fs::remove_dir(&dir);
            removed.push(key);
        }
        self.collect_pool_garbage();
        Ok(removed)
    }

    /// Drop pool entries no surviving payload references. A pool entry is a
    /// second LINK to bytes a name also holds, so pruning a name never
    /// deletes the bytes the pool keeps — without this pass they would
    /// accumulate for the life of the store.
    ///
    /// The reference set is read from the `.sha256` markers (the anchor
    /// `get` trusts), not from the pool: a marker whose bytes were pruned
    /// mid-pass simply removes one more entry on the next prune. A race with
    /// an in-flight install can cost that install its pool entry (it keeps
    /// its own file link), never correctness.
    fn collect_pool_garbage(&self) {
        let dir = pool_dir(&self.root);
        let Ok(entries) = fs::read_dir(&dir) else {
            return;
        };
        let mut referenced: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        if let Ok(names) = fs::read_dir(self.root.join("payloads")) {
            for name in names.flatten() {
                let Ok(files) = fs::read_dir(name.path()) else {
                    continue;
                };
                for file in files.flatten() {
                    let path = file.path();
                    if path.extension().and_then(|e| e.to_str()) != Some("sha256") {
                        continue;
                    }
                    if let Ok(text) = fs::read_to_string(&path) {
                        if let Some(digest) = text.split_whitespace().next() {
                            referenced.insert(digest.to_ascii_lowercase());
                        }
                    }
                }
            }
        }
        for entry in entries.flatten() {
            let digest = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if referenced.contains(&digest) {
                continue;
            }
            let path = entry.path();
            let _ = make_writable(&path);
            let _ = fs::remove_file(&path);
        }
    }

    /// Spec 37 §7's origin binding: record WHICH registry resolved the
    /// entry — the canonical registry REFERENCE, never an alias (aliases
    /// are local and volatile; the marker must outlive config edits).
    /// Returns the previous binding when one stood AND differed — the
    /// caller journals that rebind (`install <alias>/<name>` is the only
    /// act that produces it); `Ok(None)` is a first bind or an
    /// idempotent re-mark. Marking an entry that is not installed is an
    /// error (an orphan marker would bind nothing).
    pub fn mark_registry(
        &self,
        name: &str,
        version: &str,
        registry: &str,
    ) -> Result<Option<String>, ResolveError> {
        let file = self.entry_file(name, version)?;
        if self.get(name, version)?.is_none() {
            return Err(ResolveError::CacheIo {
                op: "marking the origin registry of",
                path: file,
                reason: "the payload entry is not installed".to_string(),
            });
        }
        let marker = registry_marker(&file);
        let previous = fs::read_to_string(&marker)
            .ok()
            .map(|s| s.trim().to_string());
        fs::write(&marker, format!("{registry}\n")).map_err(|e| cache_io("marking", &marker, e))?;
        Ok(previous.filter(|p| p != registry))
    }

    /// The distinct origin-registry bindings across the cached versions
    /// of `name` (spec 37 §7) — the confinement set the resolution paths
    /// consult: a bound payload resolves through its origin registry
    /// only, and a same-named row anywhere else is never a silent
    /// upgrade. Sorted, deduped; empty = unbound (a legacy cache, a
    /// ref-form/local install, or a carried slice) and resolution
    /// behaves as before. Read-only, like `list`.
    pub fn bound_registries(&self, name: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        if Self::validate_key(name).is_err() {
            return out;
        }
        if let Ok(files) = fs::read_dir(self.root.join("payloads").join(name)) {
            for file in files.flatten() {
                let file_name = file.file_name().to_string_lossy().into_owned();
                if let Some(version) = file_name.strip_suffix(".tfs") {
                    if let Ok(Some(entry)) = self.get(name, version) {
                        if let Some(registry) = entry.registry {
                            if !out.contains(&registry) {
                                out.push(registry);
                            }
                        }
                    }
                }
            }
        }
        out.sort();
        out
    }

    /// `expected_sha256` when given (registry-supplied trust anchor), and
    /// place atomically under the per-entry flock. A digest mismatch
    /// deletes the download and caches nothing (spec 04 §3).
    pub fn install<F>(
        &self,
        name: &str,
        version: &str,
        expected_sha256: Option<&str>,
        fetch: F,
    ) -> Result<(CacheEntry, InstallStatus), ResolveError>
    where
        F: FnOnce() -> Result<FetchedPayload, ResolveError>,
    {
        let file = self.entry_file(name, version)?;
        if let Some(entry) = self.get(name, version)? {
            return Ok((entry, InstallStatus::Hit));
        }
        // spec 18 C13 (defense in depth — the loader binaries check at
        // their entry points): a store stamped by a newer tebako refuses
        // every install; a pre-versioning store is stamped once.
        crate::store::check_once(&self.root).map_err(|e| ResolveError::CacheIo {
            op: "checking the store layout of",
            path: self.root.clone(),
            reason: e.to_string(),
        })?;
        let lock_path = self.lock_file(name, version);
        self.with_entry_lock(&lock_path, || {
            if let Some(entry) = self.get(name, version)? {
                return Ok((entry, InstallStatus::Hit));
            }
            if offline() {
                return Err(ResolveError::Offline {
                    what: format!("payload {name}@{version}"),
                });
            }
            let fetched = fetch()?;
            if let Some(expected) = expected_sha256 {
                let expected = expected.to_ascii_lowercase();
                if fetched.sha256 != expected {
                    return Err(ResolveError::Sha256Mismatch {
                        origin: fetched.origin,
                        expected,
                        actual: fetched.sha256,
                    });
                }
            }
            self.place(&file, &fetched)?;
            Ok((
                CacheEntry {
                    name: name.to_string(),
                    version: version.to_string(),
                    path: file,
                    sha256: fetched.sha256,
                    origin: Some(fetched.origin),
                    registry: None,
                },
                InstallStatus::Installed,
            ))
        })
    }

    /// The fetch pipeline's commit arm (spec 05 §6): the bytes are
    /// ALREADY staged at `tmp` (streamed + pin-verified inline by the
    /// plan worker); this takes the entry lock, re-checks the hit,
    /// re-verifies the pin against the caller's anchor, and renames into
    /// place with the markers — `install`'s exact discipline for bytes
    /// that arrive as a file. `tmp` is always consumed (renamed on
    /// install, removed on a hit/mismatch).
    pub fn install_staged(
        &self,
        name: &str,
        version: &str,
        expected_sha256: Option<&str>,
        tmp: &Path,
        sha256: &str,
        origin: &str,
    ) -> Result<(CacheEntry, InstallStatus), ResolveError> {
        let file = self.entry_file(name, version)?;
        if let Some(entry) = self.get(name, version)? {
            let _ = fs::remove_file(tmp);
            return Ok((entry, InstallStatus::Hit));
        }
        crate::store::check_once(&self.root).map_err(|e| ResolveError::CacheIo {
            op: "checking the store layout of",
            path: self.root.clone(),
            reason: e.to_string(),
        })?;
        let lock_path = self.lock_file(name, version);
        let sha256 = sha256.to_ascii_lowercase();
        let origin = origin.to_string();
        self.with_entry_lock(&lock_path, || {
            if let Some(entry) = self.get(name, version)? {
                let _ = fs::remove_file(tmp);
                return Ok((entry, InstallStatus::Hit));
            }
            if offline() {
                let _ = fs::remove_file(tmp);
                return Err(ResolveError::Offline {
                    what: format!("payload {name}@{version}"),
                });
            }
            if let Some(expected) = expected_sha256 {
                let expected = expected.to_ascii_lowercase();
                if sha256 != expected {
                    let _ = fs::remove_file(tmp);
                    return Err(ResolveError::Sha256Mismatch {
                        origin: origin.clone(),
                        expected,
                        actual: sha256,
                    });
                }
            }
            let file_name = file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "payload".to_string());
            // Reuse a healthy pool entry instead of keeping the streamed
            // copy: stage a LINK to the pool's bytes beside the streamed
            // file and commit THAT, so the name and the pool end with one
            // inode. The link is committed directly — never by renaming over
            // an existing path, which Windows refuses — and any failure
            // leaves the streamed copy to commit instead.
            let pool = pool_file(&self.root, &sha256);
            let healthy = pool.is_file()
                && file_sha256(&pool)
                    .map(|actual| actual.eq_ignore_ascii_case(&sha256))
                    .unwrap_or(false);
            let mut staged = tmp.to_path_buf();
            if healthy {
                let sibling = tmp.with_extension("pool-link");
                let _ = fs::remove_file(&sibling);
                if fs::hard_link(&pool, &sibling).is_ok() {
                    let _ = fs::remove_file(tmp);
                    staged = sibling;
                }
            } else {
                publish_to_pool(&self.root, tmp, &sha256);
            }
            self.finish_place(&staged, &file, &file_name, &sha256, &origin)?;
            Ok((
                CacheEntry {
                    name: name.to_string(),
                    version: version.to_string(),
                    path: file,
                    sha256,
                    origin: Some(origin),
                    registry: None,
                },
                InstallStatus::Installed,
            ))
        })
    }

    /// The lazy-seed verb (spec 23 §13.4): place payload bytes the caller
    /// already holds (a carried slice read out of the running package)
    /// into the cache — sha256-verified against `expected_sha256` BEFORE
    /// anything lands, tmp+rename under the per-entry lock. NO offline
    /// gate: seeding moves local bytes, never the network. Never an
    /// overwrite: an existing entry with the same anchor is
    /// [`SeedOutcome::AlreadySame`] (idempotent), a different anchor is
    /// [`SeedOutcome::Conflict`] — the cached bytes win and the caller
    /// journals the divergence.
    pub fn seed(
        &self,
        name: &str,
        version: &str,
        expected_sha256: &str,
        origin: &str,
        mut reader: impl std::io::Read,
    ) -> Result<SeedOutcome, ResolveError> {
        let file = self.entry_file(name, version)?;
        let expected = expected_sha256.to_ascii_lowercase();
        if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ResolveError::InvalidCacheKey {
                key: format!("{name}@{version}"),
                reason: "the seed pin must be 64 hex".to_string(),
            });
        }
        if let Some(entry) = self.get(name, version)? {
            return Ok(if entry.sha256 == expected {
                SeedOutcome::AlreadySame
            } else {
                SeedOutcome::Conflict {
                    existing_sha256: entry.sha256,
                }
            });
        }
        // The same defense-in-depth store gate as install (spec 18 C13).
        crate::store::check_once(&self.root).map_err(|e| ResolveError::CacheIo {
            op: "checking the store layout of",
            path: self.root.clone(),
            reason: e.to_string(),
        })?;
        let lock_path = self.lock_file(name, version);
        let origin = origin.to_string();
        self.with_entry_lock(&lock_path, || {
            if let Some(entry) = self.get(name, version)? {
                return Ok(if entry.sha256 == expected {
                    SeedOutcome::AlreadySame
                } else {
                    SeedOutcome::Conflict {
                        existing_sha256: entry.sha256,
                    }
                });
            }
            let (tmp, file_name) = self.tmp_path(&file)?;
            let result = (|| {
                let mut hasher = sha2::Sha256::new();
                {
                    let mut out =
                        fs::File::create(&tmp).map_err(|e| cache_io("writing", &tmp, e))?;
                    let mut buf = [0u8; 65536];
                    loop {
                        let n = std::io::Read::read(&mut reader, &mut buf)
                            .map_err(|e| cache_io("streaming the seed bytes into", &tmp, e))?;
                        if n == 0 {
                            break;
                        }
                        sha2::Digest::update(&mut hasher, &buf[..n]);
                        std::io::Write::write_all(&mut out, &buf[..n])
                            .map_err(|e| cache_io("writing", &tmp, e))?;
                    }
                }
                let actual = crate::fetch::hex_digest(&sha2::Digest::finalize(hasher));
                if actual != expected {
                    return Err(ResolveError::Sha256Mismatch {
                        origin: origin.clone(),
                        expected,
                        actual,
                    });
                }
                self.finish_place(&tmp, &file, &file_name, &expected, &origin)
            })();
            if result.is_err() {
                let _ = fs::remove_file(&tmp);
            }
            result.map(|_| SeedOutcome::Seeded)
        })
    }

    /// tmp path + the entry's file name (the place/seed prelude). The
    /// tmp name carries the NAME TOO — `payloads/<name>/<version>.tfs`
    /// keys the entry, so two entries sharing a version string (parallel
    /// installs, spec 05 §6) must never collide on one tmp file.
    fn tmp_path(&self, file: &Path) -> Result<(PathBuf, String), ResolveError> {
        let tmp_dir = self.root.join(TMP_DIR);
        fs::create_dir_all(&tmp_dir).map_err(|e| cache_io("creating", &tmp_dir, e))?;
        let file_name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "payload".to_string());
        let entry_name = file
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok((
            tmp_dir.join(format!(
                "{entry_name}-{file_name}.{}.{}.part",
                std::process::id(),
                TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            )),
            file_name,
        ))
    }

    /// tmp + rename (a partial install is invisible), then the markers —
    /// the same order as tebako-cli's `place`.
    fn place(&self, file: &Path, fetched: &FetchedPayload) -> Result<(), ResolveError> {
        let (tmp, file_name) = self.tmp_path(file)?;
        let result = (|| {
            let pool = pool_file(&self.root, &fetched.sha256);
            // A verified pool entry serves the bytes without touching the
            // wire twice: link it into the tmp path and let finish_place
            // rename it into the name's slot (one inode, two names).
            let reused = if pool.is_file() {
                file_sha256(&pool)
                    .map(|actual| actual.eq_ignore_ascii_case(&fetched.sha256))
                    .unwrap_or(false)
                    && fs::hard_link(&pool, &tmp).is_ok()
            } else {
                false
            };
            if !reused {
                fs::write(&tmp, &fetched.bytes).map_err(|e| cache_io("writing", &tmp, e))?;
                publish_to_pool(&self.root, &tmp, &fetched.sha256);
            }
            self.finish_place(&tmp, file, &file_name, &fetched.sha256, &fetched.origin)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    /// Readonly → rename → markers: the shared tail of place/seed.
    fn finish_place(
        &self,
        tmp: &Path,
        file: &Path,
        file_name: &str,
        sha256: &str,
        origin: &str,
    ) -> Result<(), ResolveError> {
        make_readonly(tmp).map_err(|e| cache_io("chmod", tmp, e))?;
        fs::rename(tmp, file).map_err(|e| cache_io("installing", file, e))?;
        fs::write(sha_marker(file), format!("{sha256}  {file_name}\n"))
            .map_err(|e| cache_io("marking", &sha_marker(file), e))?;
        fs::write(origin_marker(file), format!("{origin}\n"))
            .map_err(|e| cache_io("marking", &origin_marker(file), e))?;
        Ok(())
    }

    /// The per-entry flock (spec 05 §4): LOCK_EX|LOCK_NB retried for
    /// `lock_timeout`, then the named stale-lock-hint error.
    fn with_entry_lock<T>(
        &self,
        lock_path: &Path,
        f: impl FnOnce() -> Result<T, ResolveError>,
    ) -> Result<T, ResolveError> {
        let dir = lock_path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(dir).map_err(|e| cache_io("creating", dir, e))?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)
            .map_err(|e| cache_io("opening", lock_path, e))?;
        let deadline = std::time::Instant::now() + self.lock_timeout;
        loop {
            if flock_exclusive_nb(&lock) {
                break;
            }
            if std::time::Instant::now() >= deadline {
                return Err(ResolveError::LockTimeout {
                    lockfile: lock_path.to_path_buf(),
                    waited_secs: self.lock_timeout.as_secs(),
                });
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let result = f();
        flock_unlock(&lock);
        result
    }
}

impl Default for PayloadCache {
    fn default() -> Self {
        Self::new()
    }
}

/// The content pool's path for a verified digest: one copy per digest,
/// independent of the payload name. A pool entry is never a trust anchor on
/// its own — the name's `.sha256` marker stays the anchor, and an install
/// that reuses a pool entry re-verifies it first.
fn pool_dir(root: &Path) -> PathBuf {
    root.join("pool").join("sha256")
}

fn pool_file(root: &Path, sha256: &str) -> PathBuf {
    pool_dir(root).join(sha256.to_ascii_lowercase())
}

/// The streaming sha256 of a file — the pool entry's own verification
/// (hashing the bytes we are about to link is what keeps a pool entry from
/// ever becoming a second, weaker trust source).
fn file_sha256(path: &Path) -> Option<String> {
    use std::io::Read as _;
    let mut file = fs::File::open(path).ok()?;
    let mut hasher = sha2::Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// Link `file` into the pool under its digest (best effort: an install must
/// not fail because the pool is unwritable). The link shares the inode, so
/// the caller's later chmod applies to both — intended, both are immutable.
fn publish_to_pool(root: &Path, file: &Path, sha256: &str) {
    let dir = pool_dir(root);
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let target = pool_file(root, sha256);
    if target.exists() {
        // A pool entry that does not hash to its own name is corruption, not
        // data: repair it from the bytes we just verified rather than leaving
        // every later install to fall back.
        let healthy = file_sha256(&target)
            .map(|actual| actual.eq_ignore_ascii_case(sha256))
            .unwrap_or(false);
        if healthy {
            return;
        }
        let _ = fs::remove_file(&target);
    }
    let _ = fs::hard_link(file, &target);
}

fn sha_marker(file: &Path) -> PathBuf {
    file.with_file_name(format!(
        "{}.sha256",
        file.file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default()
    ))
}

fn origin_marker(file: &Path) -> PathBuf {
    file.with_file_name(format!(
        "{}.origin",
        file.file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default()
    ))
}

fn registry_marker(file: &Path) -> PathBuf {
    file.with_file_name(format!(
        "{}.registry",
        file.file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default()
    ))
}

fn cache_io(op: &'static str, path: &Path, e: std::io::Error) -> ResolveError {
    ResolveError::CacheIo {
        op,
        path: path.to_path_buf(),
        reason: e.to_string(),
    }
}

/// The cached image is an immutable artifact (item 30b): 0444 on unix;
/// on Windows the FILE_ATTRIBUTE_READONLY bit with every other attribute
/// preserved (tebako-bootstrap's platform.rs shape). Best-effort errors
/// surface through the caller, never silently.
#[cfg(unix)]
fn make_readonly(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let mut perms = std::fs::metadata(path)?.permissions();
    perms.set_mode(0o444);
    std::fs::set_permissions(path, perms)
}

#[cfg(windows)]
fn make_readonly(path: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_READONLY, INVALID_FILE_ATTRIBUTES,
    };
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let attrs = GetFileAttributesW(wide.as_ptr());
        if attrs == INVALID_FILE_ATTRIBUTES {
            return Err(std::io::Error::last_os_error());
        }
        if SetFileAttributesW(wide.as_ptr(), attrs | FILE_ATTRIBUTE_READONLY) == 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// The inverse of [`make_readonly`], for prune: 0644 on unix; on Windows
/// the readonly attribute cleared (DeleteFile refuses a readonly file).
#[cfg(unix)]
fn make_writable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let mut perms = std::fs::metadata(path)?.permissions();
    perms.set_mode(0o644);
    std::fs::set_permissions(path, perms)
}

#[cfg(windows)]
fn make_writable(path: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_READONLY, INVALID_FILE_ATTRIBUTES,
    };
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let attrs = GetFileAttributesW(wide.as_ptr());
        if attrs == INVALID_FILE_ATTRIBUTES {
            return Err(std::io::Error::last_os_error());
        }
        if SetFileAttributesW(wide.as_ptr(), attrs & !FILE_ATTRIBUTE_READONLY) == 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// The per-entry lock pair, one shape on each platform (no op-value
/// passing — named operations only):
///
/// Unix: flock(2) LOCK_EX|LOCK_NB / LOCK_UN on a live fd (the same libc
/// call tebako-cli's resolver uses). Windows: LockFileEx on one byte at
/// offset 0 — exclusive, non-blocking, released by the kernel when the
/// handle dies, exactly like flock (the shape tebako-bootstrap's
/// platform.rs uses).
#[cfg(unix)]
fn flock_exclusive_nb(file: &fs::File) -> bool {
    use std::os::unix::io::AsRawFd;
    // SAFETY: flock(2) on a live fd; identical to tebako-cli/src/resolve.rs.
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

#[cfg(unix)]
fn flock_unlock(file: &fs::File) -> bool {
    use std::os::unix::io::AsRawFd;
    // SAFETY: flock(2) on a live fd.
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) == 0 }
}

#[cfg(windows)]
fn flock_exclusive_nb(file: &fs::File) -> bool {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;
    let mut ov = OVERLAPPED::default();
    unsafe {
        LockFileEx(
            file.as_raw_handle(),
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            1,
            0,
            &mut ov,
        ) != 0
    }
}

#[cfg(windows)]
fn flock_unlock(file: &fs::File) -> bool {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::UnlockFileEx;
    use windows_sys::Win32::System::IO::OVERLAPPED;
    let mut ov = OVERLAPPED::default();
    unsafe { UnlockFileEx(file.as_raw_handle(), 0, 1, 0, &mut ov) != 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every test in this module touches the machine-cache env knobs
    /// (TEBAKO_OFFLINE is read on each install), so they serialize on the
    /// crate-wide test-env mutex — the default parallel test runner would
    /// otherwise race them.
    use crate::TEST_ENV_LOCK as ENV_LOCK;

    fn scratch() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tebako-resolve-cache-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn fetched(bytes: &[u8]) -> FetchedPayload {
        FetchedPayload {
            bytes: bytes.to_vec(),
            origin: "https://cdn.example.com/tool.tfs".to_string(),
            sha256: crate::fetch::sha256_hex(bytes),
        }
    }

    /// Backdate a file's mtime (prune-age fixtures). The same libc/Win32
    /// pair this module's flock uses — no new dependency.
    #[cfg(unix)]
    fn set_age_days(path: &Path, days: u64) {
        use std::os::unix::ffi::OsStrExt as _;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let at = libc::timespec {
            tv_sec: now - (days * 86_400) as i64,
            tv_nsec: 0,
        };
        let times = [at, at];
        let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: a valid NUL-terminated path and a two-element times array.
        let rc = unsafe { libc::utimensat(libc::AT_FDCWD, c_path.as_ptr(), times.as_ptr(), 0) };
        assert_eq!(rc, 0, "utimensat failed for {}", path.display());
    }

    /// Backdate a file's mtime (prune-age fixtures) — the Win32 arm.
    #[cfg(windows)]
    fn set_age_days(path: &Path, days: u64) {
        use std::os::windows::ffi::OsStrExt as _;
        use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, SetFileTime, FILE_ATTRIBUTE_NORMAL, FILE_WRITE_ATTRIBUTES, OPEN_EXISTING,
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let then = now - days * 86_400 + 11_644_473_600;
        let ticks = (then as u128 * 10_000_000) as u64;
        let ft = FILETIME {
            dwLowDateTime: ticks as u32,
            dwHighDateTime: (ticks >> 32) as u32,
        };
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: a valid wide path; the handle is checked and closed.
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_WRITE_ATTRIBUTES,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        assert_ne!(handle, INVALID_HANDLE_VALUE);
        // SAFETY: a live handle and a valid FILETIME.
        let rc = unsafe { SetFileTime(handle, std::ptr::null(), std::ptr::null(), &ft) };
        // SAFETY: a live handle.
        unsafe { CloseHandle(handle) };
        assert_ne!(rc, 0, "SetFileTime failed for {}", path.display());
    }

    /// Two names, one inode: the pool is the observable proof (stat, not a
    /// log line), and a reinstall of the SAME name still hits.
    #[cfg(unix)]
    #[test]
    fn identical_bytes_under_two_names_share_one_inode() {
        use std::os::unix::fs::MetadataExt as _;
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Its OWN subdirectory: the module's shared scratch dir is fine for
        // serialized tests, but this one removes files to stage the corrupt
        // pool case and must not touch another test's tree.
        let dir = scratch().join("pool-sharing");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cache = PayloadCache::with_root(&dir);
        let bytes = b"the same bytes, two names";

        let (a, status_a) = cache
            .install("alpha", "1.0.0", None, || Ok(fetched(bytes)))
            .unwrap();
        assert_eq!(status_a, InstallStatus::Installed);
        let (b, _) = cache
            .install("beta", "2.0.0", None, || Ok(fetched(bytes)))
            .unwrap();

        let ino_a = fs::metadata(&a.path).unwrap().ino();
        let ino_b = fs::metadata(&b.path).unwrap().ino();
        assert_eq!(ino_a, ino_b, "the pool must serve the second name");

        let pool = pool_file(&dir, &crate::fetch::sha256_hex(bytes));
        assert!(pool.is_file(), "the verified bytes must land in the pool");
        assert_eq!(fs::metadata(&pool).unwrap().ino(), ino_a);

        // A different payload gets its own inode and its own pool entry.
        let other = cache
            .install("gamma", "3.0.0", None, || Ok(fetched(b"other bytes")))
            .unwrap()
            .0;
        assert_ne!(fs::metadata(&other.path).unwrap().ino(), ino_a);

        // A fresh name whose pool entry exists but whose bytes are corrupted
        // must NOT link the corrupt entry: the pin decides.
        let _ = fs::remove_file(&pool);
        fs::write(&pool, b"corrupted pool entry").unwrap();
        let delta = cache
            .install("delta", "4.0.0", None, || Ok(fetched(bytes)))
            .unwrap()
            .0;
        assert_eq!(fs::read(&delta.path).unwrap(), bytes);
        // ...and the corrupt entry is repaired, so the NEXT install dedups
        // again instead of falling back forever.
        assert_eq!(fs::read(&pool).unwrap(), bytes);
        assert_eq!(
            fs::metadata(&pool).unwrap().ino(),
            fs::metadata(&delta.path).unwrap().ino()
        );

        let _ = fs::remove_dir_all(&dir);
    }

    /// Pruning reclaims a pool entry only when no surviving name references
    /// the digest — the pool is a second link, not a leak.
    #[cfg(unix)]
    #[test]
    fn prune_collects_pool_entries_no_name_references() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = scratch().join("pool-gc");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cache = PayloadCache::with_root(&dir);
        let bytes = b"shared bytes across two names";
        cache
            .install("alpha", "1.0.0", None, || Ok(fetched(bytes)))
            .unwrap();
        cache
            .install("beta", "2.0.0", None, || Ok(fetched(bytes)))
            .unwrap();
        let pool = pool_file(&dir, &crate::fetch::sha256_hex(bytes));
        assert!(pool.is_file());

        // Protect beta: alpha is pruned, beta still references the digest, so
        // the pool entry must survive.
        let mut keep: ProtectedSet = std::collections::BTreeSet::new();
        keep.insert(("beta".to_string(), "2.0.0".to_string()));
        let removed = cache.prune(true, None, &keep).unwrap();
        assert_eq!(removed, vec![("alpha".to_string(), "1.0.0".to_string())]);
        assert!(pool.is_file(), "beta still references the digest");

        // Nothing is protected now: both names go, and the pool entry with
        // them — no reference remains.
        cache.prune(true, None, &ProtectedSet::new()).unwrap();
        assert!(
            !pool.exists(),
            "an unreferenced pool entry must be collected"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    fn install_aged(
        cache: &PayloadCache,
        root: &Path,
        name: &str,
        version: &str,
        bytes: &[u8],
        days: u64,
    ) {
        cache
            .install(name, version, None, || Ok(fetched(bytes)))
            .unwrap();
        set_age_days(
            &root
                .join("payloads")
                .join(name)
                .join(format!("{version}.tfs")),
            days,
        );
    }

    #[test]
    fn install_then_hit_with_markers() {
        let _guard = ENV_LOCK.lock().unwrap();
        let root = scratch();
        let cache = PayloadCache::with_root(&root);
        let (entry, status) = cache
            .install("tool", "1.0", None, || Ok(fetched(b"payload")))
            .unwrap();
        assert_eq!(status, InstallStatus::Installed);
        assert_eq!(entry.path, root.join("payloads/tool/1.0.tfs"));
        assert_eq!(entry.sha256, crate::fetch::sha256_hex(b"payload"));

        // artifact is 0444, markers mirror the runtime-cache formats
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&entry.path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o444);
        }
        let sha = fs::read_to_string(root.join("payloads/tool/1.0.tfs.sha256")).unwrap();
        assert_eq!(sha, format!("{}  1.0.tfs\n", entry.sha256));
        let origin = fs::read_to_string(root.join("payloads/tool/1.0.tfs.origin")).unwrap();
        assert_eq!(origin, "https://cdn.example.com/tool.tfs\n");

        // second install: hit, fetch closure never runs
        let (entry2, status2) = cache
            .install("tool", "1.0", None, || panic!("must not fetch on a hit"))
            .unwrap();
        assert_eq!(status2, InstallStatus::Hit);
        assert_eq!(entry2.sha256, entry.sha256);
        assert_eq!(
            entry2.origin.as_deref(),
            Some("https://cdn.example.com/tool.tfs")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn digest_mismatch_caches_nothing() {
        let _guard = ENV_LOCK.lock().unwrap();
        let root = scratch();
        let cache = PayloadCache::with_root(&root);
        let err = cache
            .install("tool", "1.0", Some(&"f".repeat(64)), || {
                Ok(fetched(b"payload"))
            })
            .unwrap_err();
        assert!(matches!(err, ResolveError::Sha256Mismatch { .. }));
        assert!(!root.join("payloads/tool/1.0.tfs").exists());
        assert!(!root.join("payloads/tool/1.0.tfs.sha256").exists());
        // tmp is cleaned up too
        assert_eq!(
            fs::read_dir(root.join("tmp"))
                .map(|d| d.count())
                .unwrap_or(0),
            0
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn offline_is_cache_hit_or_hard_error() {
        let _guard = ENV_LOCK.lock().unwrap();
        let root = scratch();
        let cache = PayloadCache::with_root(&root);
        std::env::set_var("TEBAKO_OFFLINE", "1");
        let err = cache
            .install("tool", "1.0", None, || Ok(fetched(b"payload")))
            .unwrap_err();
        assert!(matches!(err, ResolveError::Offline { .. }));
        assert!(err.to_string().contains("tool@1.0"));

        cache
            .install("tool", "2.0", None, || Ok(fetched(b"payload")))
            .unwrap_err();
        // install with offline unset, then re-hit with offline set
        std::env::remove_var("TEBAKO_OFFLINE");
        cache
            .install("tool", "2.0", None, || Ok(fetched(b"payload")))
            .unwrap();
        std::env::set_var("TEBAKO_OFFLINE", "yes");
        let (_, status) = cache
            .install("tool", "2.0", None, || panic!("offline hit must not fetch"))
            .unwrap();
        assert_eq!(status, InstallStatus::Hit);
        std::env::remove_var("TEBAKO_OFFLINE");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_keys_are_path_safe() {
        let _guard = ENV_LOCK.lock().unwrap();
        let root = scratch();
        let cache = PayloadCache::with_root(&root);
        for (name, version) in [("", "1.0"), ("..", "1.0"), ("a/b", "1.0"), ("tool", "1/0")] {
            assert!(matches!(
                cache.install(name, version, None, || Ok(fetched(b"x"))),
                Err(ResolveError::InvalidCacheKey { .. })
            ));
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn list_returns_entries_with_trust_anchors() {
        let _guard = ENV_LOCK.lock().unwrap();
        let root = scratch();
        let cache = PayloadCache::with_root(&root);
        cache
            .install("tool", "1.0", None, || Ok(fetched(b"one")))
            .unwrap();
        cache
            .install("tool", "2.0", None, || Ok(fetched(b"two")))
            .unwrap();
        cache
            .install("other", "0.1", None, || Ok(fetched(b"three")))
            .unwrap();
        // An anchor-less artifact is not a cache entry (never listed).
        fs::create_dir_all(root.join("payloads/stray")).unwrap();
        fs::write(root.join("payloads/stray/9.9.tfs"), b"stray").unwrap();

        let entries = cache.list();
        let keys: Vec<(&str, &str)> = entries
            .iter()
            .map(|e| (e.name.as_str(), e.version.as_str()))
            .collect();
        assert_eq!(
            keys,
            vec![("other", "0.1"), ("tool", "1.0"), ("tool", "2.0")]
        );
        assert_eq!(entries[1].sha256, crate::fetch::sha256_hex(b"one"));
        assert_eq!(
            entries[1].origin.as_deref(),
            Some("https://cdn.example.com/tool.tfs")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn lock_timeout_is_a_named_error_with_stale_hint() {
        let _guard = ENV_LOCK.lock().unwrap();
        let root = scratch();
        let mut cache = PayloadCache::with_root(&root);
        cache.set_lock_timeout(std::time::Duration::from_millis(300));
        // Hold the entry lock from this process on a second fd.
        let lock_path = root.join("payloads/tool/.install-1.0.lock");
        fs::create_dir_all(lock_path.parent().unwrap()).unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .unwrap();
        assert!(flock_exclusive_nb(&held));
        let err = cache
            .install("tool", "1.0", None, || Ok(fetched(b"x")))
            .unwrap_err();
        flock_unlock(&held);
        assert!(matches!(err, ResolveError::LockTimeout { .. }));
        let msg = err.to_string();
        assert!(msg.contains("lockfile") && msg.contains("remove it if the holder crashed"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn seed_places_verified_bytes_and_reseeds_idempotently() {
        let _guard = ENV_LOCK.lock().unwrap();
        let root = scratch();
        let cache = PayloadCache::with_root(&root);
        let pin = crate::fetch::sha256_hex(b"carried-slice");
        let origin = "seeded-from:/tmp/pkg.tpkg#slot2";
        let outcome = cache
            .seed("tool", "1.0", &pin, origin, b"carried-slice".as_slice())
            .unwrap();
        assert_eq!(outcome, SeedOutcome::Seeded);
        // the seeded entry is a full cache citizen: 0444 + both markers
        let entry = cache.get("tool", "1.0").unwrap().unwrap();
        assert_eq!(entry.sha256, pin);
        assert_eq!(entry.origin.as_deref(), Some(origin));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&entry.path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o444);
        }
        // re-seed with the same pin: idempotent
        let outcome = cache
            .seed("tool", "1.0", &pin, origin, b"carried-slice".as_slice())
            .unwrap();
        assert_eq!(outcome, SeedOutcome::AlreadySame);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn seed_conflict_never_overwrites() {
        let _guard = ENV_LOCK.lock().unwrap();
        let root = scratch();
        let cache = PayloadCache::with_root(&root);
        cache
            .install("tool", "1.0", None, || Ok(fetched(b"registry-bytes")))
            .unwrap();
        let other = crate::fetch::sha256_hex(b"carried-slice");
        let outcome = cache
            .seed("tool", "1.0", &other, "seeded", b"carried-slice".as_slice())
            .unwrap();
        let SeedOutcome::Conflict { existing_sha256 } = outcome else {
            panic!("expected Conflict, got {outcome:?}")
        };
        assert_eq!(existing_sha256, crate::fetch::sha256_hex(b"registry-bytes"));
        // the cached bytes are the registry's, untouched
        assert_eq!(
            fs::read(root.join("payloads/tool/1.0.tfs")).unwrap(),
            b"registry-bytes"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn seed_verifies_before_place_and_caches_nothing_on_mismatch() {
        let _guard = ENV_LOCK.lock().unwrap();
        let root = scratch();
        let cache = PayloadCache::with_root(&root);
        let err = cache
            .seed(
                "tool",
                "1.0",
                &"f".repeat(64),
                "seeded",
                b"carried-slice".as_slice(),
            )
            .unwrap_err();
        assert!(matches!(err, ResolveError::Sha256Mismatch { .. }));
        assert!(!root.join("payloads/tool/1.0.tfs").exists());
        assert!(!root.join("payloads/tool/1.0.tfs.sha256").exists());
        // tmp is cleaned up too
        assert_eq!(
            fs::read_dir(root.join("tmp"))
                .map(|d| d.count())
                .unwrap_or(0),
            0
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn seed_has_no_offline_gate() {
        let _guard = ENV_LOCK.lock().unwrap();
        let root = scratch();
        let cache = PayloadCache::with_root(&root);
        std::env::set_var("TEBAKO_OFFLINE", "1");
        let pin = crate::fetch::sha256_hex(b"carried-slice");
        let outcome = cache
            .seed("tool", "1.0", &pin, "seeded", b"carried-slice".as_slice())
            .unwrap();
        std::env::remove_var("TEBAKO_OFFLINE");
        assert_eq!(outcome, SeedOutcome::Seeded);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn install_staged_places_streamed_bytes_and_rechecks_the_hit() {
        let _guard = ENV_LOCK.lock().unwrap();
        let root = scratch();
        let cache = PayloadCache::with_root(&root);
        let bytes = b"streamed-payload";
        let sha = crate::fetch::sha256_hex(bytes);
        let tmp = root.join("tmp/staged.part");
        fs::create_dir_all(root.join("tmp")).unwrap();
        fs::write(&tmp, bytes).unwrap();
        let (entry, status) = cache
            .install_staged("tool", "1.0", Some(&sha), &tmp, &sha, "https://cdn/t.tfs")
            .unwrap();
        assert_eq!(status, InstallStatus::Installed);
        assert_eq!(entry.sha256, sha);
        assert_eq!(fs::read(&entry.path).unwrap(), bytes);
        assert!(!tmp.exists(), "the staged tmp was consumed");
        // 0444 + both markers, install's discipline
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&entry.path).unwrap().permissions().mode() & 0o777,
                0o444
            );
        }
        assert!(root.join("payloads/tool/1.0.tfs.sha256").is_file());
        assert!(root.join("payloads/tool/1.0.tfs.origin").is_file());

        // a second staged install of the same entry is a hit — and the
        // stray tmp is cleaned up
        fs::write(&tmp, b"other-bytes").unwrap();
        let other_sha = crate::fetch::sha256_hex(b"other-bytes");
        let (entry2, status2) = cache
            .install_staged("tool", "1.0", None, &tmp, &other_sha, "https://cdn/t2.tfs")
            .unwrap();
        assert_eq!(status2, InstallStatus::Hit);
        assert_eq!(entry2.sha256, sha);
        assert!(!tmp.exists());

        // a pin mismatch deletes the staged file and caches nothing new
        let tmp3 = root.join("tmp/staged3.part");
        fs::write(&tmp3, b"third").unwrap();
        let sha3 = crate::fetch::sha256_hex(b"third");
        let err = cache
            .install_staged("tool", "3.0", Some(&"f".repeat(64)), &tmp3, &sha3, "o")
            .unwrap_err();
        assert!(matches!(err, ResolveError::Sha256Mismatch { .. }));
        assert!(!tmp3.exists());
        assert!(!root.join("payloads/tool/3.0.tfs").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parallel_installs_of_disjoint_entries_are_safe() {
        let _guard = ENV_LOCK.lock().unwrap();
        let root = scratch();
        let mut joins = Vec::new();
        for i in 0..4 {
            let cache_root = root.clone();
            joins.push(std::thread::spawn(move || {
                let cache = PayloadCache::with_root(cache_root);
                let name = format!("tool{i}");
                let bytes = format!("bytes-{i}").into_bytes();
                cache
                    .install(&name, "1.0", None, || Ok(fetched(&bytes)))
                    .unwrap()
            }));
        }
        for (i, j) in joins.into_iter().enumerate() {
            let (entry, status) = j.join().unwrap();
            assert_eq!(status, InstallStatus::Installed);
            assert_eq!(
                entry.sha256,
                crate::fetch::sha256_hex(format!("bytes-{i}").as_bytes())
            );
        }
        // every entry landed with its trust anchor
        for i in 0..4 {
            assert!(root
                .join(format!("payloads/tool{i}/1.0.tfs.sha256"))
                .is_file());
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn prune_requires_a_selector() {
        let _guard = ENV_LOCK.lock().unwrap();
        let root = scratch();
        let cache = PayloadCache::with_root(&root);
        let protected = std::collections::BTreeSet::new();
        let err = cache.prune(false, None, &protected).unwrap_err();
        assert!(matches!(err, ResolveError::PruneNeedsSelector));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn prune_older_than_removes_only_old_unprotected_versions() {
        let _guard = ENV_LOCK.lock().unwrap();
        let root = scratch();
        let cache = PayloadCache::with_root(&root);
        install_aged(&cache, &root, "tool", "1.0", b"one", 40);
        install_aged(&cache, &root, "tool", "2.0", b"two", 40);
        install_aged(&cache, &root, "tool", "3.0", b"three", 1);
        install_aged(&cache, &root, "other", "0.1", b"other", 40);
        let protected: std::collections::BTreeSet<(String, String)> =
            [("tool".to_string(), "2.0".to_string())]
                .into_iter()
                .collect();
        let removed = cache.prune(false, Some(30), &protected).unwrap();
        assert_eq!(
            removed,
            vec![
                ("other".to_string(), "0.1".to_string()),
                ("tool".to_string(), "1.0".to_string())
            ]
        );
        // the protected and the fresh versions keep their full records
        for v in ["2.0", "3.0"] {
            assert!(root.join(format!("payloads/tool/{v}.tfs")).is_file());
            assert!(root.join(format!("payloads/tool/{v}.tfs.sha256")).is_file());
        }
        assert!(!root.join("payloads/tool/1.0.tfs").exists());
        assert!(!root.join("payloads/tool/1.0.tfs.sha256").exists());
        assert!(!root.join("payloads/tool/1.0.tfs.origin").exists());
        // a fully pruned name loses its directory
        assert!(!root.join("payloads/other").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn prune_all_respects_protected_and_removes_the_whole_record() {
        let _guard = ENV_LOCK.lock().unwrap();
        let root = scratch();
        let cache = PayloadCache::with_root(&root);
        install_aged(&cache, &root, "tool", "1.0", b"one", 0);
        install_aged(&cache, &root, "tool", "2.0", b"two", 0);
        // the record is more than the artifact: manifest mirror,
        // materialized zero-runtime tree, install lock
        fs::create_dir_all(root.join("payloads/tool/1.0.tree/local")).unwrap();
        fs::write(root.join("payloads/tool/1.0.tree/local/x.rb"), b"x").unwrap();
        fs::write(root.join("payloads/tool/1.0.manifest.yaml"), b"manifest").unwrap();
        fs::write(root.join("payloads/tool/2.0.manifest.yaml"), b"manifest").unwrap();
        let protected: std::collections::BTreeSet<(String, String)> =
            [("tool".to_string(), "2.0".to_string())]
                .into_iter()
                .collect();
        let removed = cache.prune(true, None, &protected).unwrap();
        assert_eq!(removed, vec![("tool".to_string(), "1.0".to_string())]);
        assert!(!root.join("payloads/tool/1.0.tfs").exists());
        assert!(!root.join("payloads/tool/1.0.tree").exists());
        assert!(!root.join("payloads/tool/1.0.manifest.yaml").exists());
        assert!(!root.join("payloads/tool/.install-1.0.lock").exists());
        assert!(root.join("payloads/tool/2.0.tfs").is_file());
        assert!(root.join("payloads/tool/2.0.manifest.yaml").is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn origin_binding_marks_round_trips_and_rebinds() {
        let _guard = ENV_LOCK.lock().unwrap();
        let root = scratch();
        let cache = PayloadCache::with_root(&root);
        cache
            .install("tool", "1.0", None, || Ok(fetched(b"payload")))
            .unwrap();
        // a fresh install is unbound (spec 37 §7: the binding records the
        // RESOLVING registry, which the bytes-only verbs never know)
        let entry = cache.get("tool", "1.0").unwrap().unwrap();
        assert_eq!(entry.registry, None);
        assert_eq!(cache.bound_registries("tool"), Vec::<String>::new());

        // first bind: no previous
        let prev = cache
            .mark_registry("tool", "1.0", "tfs:github:one/registry")
            .unwrap();
        assert_eq!(prev, None);
        assert_eq!(
            fs::read_to_string(root.join("payloads/tool/1.0.tfs.registry")).unwrap(),
            "tfs:github:one/registry\n"
        );
        let entry = cache.get("tool", "1.0").unwrap().unwrap();
        assert_eq!(entry.registry.as_deref(), Some("tfs:github:one/registry"));
        assert_eq!(
            cache.bound_registries("tool"),
            vec!["tfs:github:one/registry".to_string()]
        );

        // an idempotent re-mark reports nothing; a DIFFERENT registry is
        // the rebind and reports the previous binding
        let prev = cache
            .mark_registry("tool", "1.0", "tfs:github:one/registry")
            .unwrap();
        assert_eq!(prev, None);
        let prev = cache
            .mark_registry("tool", "1.0", "tfs:github:two/registry")
            .unwrap();
        assert_eq!(prev.as_deref(), Some("tfs:github:one/registry"));
        assert_eq!(
            cache
                .get("tool", "1.0")
                .unwrap()
                .unwrap()
                .registry
                .as_deref(),
            Some("tfs:github:two/registry")
        );

        // marking an entry that is not installed binds nothing
        let err = cache
            .mark_registry("ghost", "9.9", "tfs:github:one/registry")
            .unwrap_err();
        assert!(matches!(err, ResolveError::CacheIo { .. }));
        assert!(!root.join("payloads/ghost/9.9.tfs.registry").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn bound_registries_unions_across_versions_and_prune_drops_the_marker() {
        let _guard = ENV_LOCK.lock().unwrap();
        let root = scratch();
        let cache = PayloadCache::with_root(&root);
        cache
            .install("tool", "1.0", None, || Ok(fetched(b"one")))
            .unwrap();
        cache
            .install("tool", "2.0", None, || Ok(fetched(b"two")))
            .unwrap();
        cache
            .install("tool", "3.0", None, || Ok(fetched(b"three")))
            .unwrap();
        cache
            .mark_registry("tool", "2.0", "tfs:github:two/registry")
            .unwrap();
        cache
            .mark_registry("tool", "1.0", "tfs:github:one/registry")
            .unwrap();
        // 3.0 stays unbound (a ref-form install): the union carries the
        // bound registries only, sorted + deduped
        cache
            .mark_registry("tool", "3.0", "tfs:github:two/registry")
            .unwrap();
        assert_eq!(
            cache.bound_registries("tool"),
            vec![
                "tfs:github:one/registry".to_string(),
                "tfs:github:two/registry".to_string()
            ]
        );
        assert_eq!(
            cache.bound_registries("never-installed"),
            Vec::<String>::new()
        );

        // pruning a bound version drops its registry marker with the
        // rest of the record — the confinement set shrinks accordingly
        let protected = std::collections::BTreeSet::new();
        let removed = cache.prune(true, None, &protected).unwrap();
        assert_eq!(removed.len(), 3);
        assert!(!root.join("payloads/tool/1.0.tfs.registry").exists());
        assert_eq!(cache.bound_registries("tool"), Vec::<String>::new());
        let _ = fs::remove_dir_all(&root);
    }
}
