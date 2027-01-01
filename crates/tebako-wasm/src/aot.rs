//! The wasmtime AOT module cache (spec 17 §1a, spec 05 §3).
//!
//! A wasm host compiles the portable runtime module once and keeps the
//! compiled form so steady-state startup is a load, not a compile. The
//! cache entry is a wasmtime-produced `.cwasm` artifact keyed by three
//! values, all derived — never guessed:
//!
//! - the **module digest**: the sha256 of the module file's bytes (the
//!   content address — a different module can never load another's
//!   compiled code);
//! - the **engine version**: the resolved wasmtime version
//!   ([`ENGINE_VERSION`], flowed from cargo's lockfile by `build.rs` —
//!   wasmtime only deserializes an artifact from the release that
//!   produced it);
//! - the **host**: the release-asset spelling of the host platform
//!   (`tpkg::Platform::host().release_asset_name()`, spec 03 §3's single
//!   owner of the platform spelling).
//!
//! Layout under the machine store (`$TEBAKO_HOME`, spec 05 §3):
//!
//! ```text
//! wasm-aot/<host>/<engine-version>/<module-digest>.cwasm          # 0444
//! wasm-aot/<host>/<engine-version>/<module-digest>.cwasm.sha256   # trust anchor ("<sha>  <file>\n")
//! wasm-aot/<host>/<engine-version>/<module-digest>.cwasm.origin   # provenance marker
//! ```
//!
//! The store rules are the native store's (§3): entries are written to a
//! writer-unique tmp file in the entry's own directory and renamed into
//! place, then made read-only; the `.sha256` anchor is the trust anchor
//! and follows the store's coreutils shape. A cache entry that exists
//! without its anchor, an anchor that does not parse, and an entry whose
//! bytes hash differently from its anchor are **named refusals** — never
//! a silent recompile over a tampered entry. A missing entry is a plain
//! miss (the AOT cache is an optional install-time product, never a
//! second required runtime artifact).
//!
//! This module is engine-independent: [`AotKey`] derivation, [`lookup`],
//! [`read_verified`], [`store`] and [`remove`] compile and run without
//! the `wasmtime` cargo feature (the `tebako-wasm-aot` CLI's `path` /
//! `check` verbs use them); the engine-backed precompile/load path lives
//! in `wasmtime_host` behind the feature.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use tpkg::Platform;

/// The store subdirectory holding cached AOT modules (spec 05 §3).
pub const AOT_DIR: &str = "wasm-aot";
/// The compiled module's extension (wasmtime's serialized artifact).
pub const CACHED_EXTENSION: &str = "cwasm";
/// The trust-anchor sidecar's extension (the store's `.sha256` shape).
pub const ANCHOR_EXTENSION: &str = "sha256";
/// The provenance marker's extension.
pub const ORIGIN_EXTENSION: &str = "origin";
/// The engine name recorded in the origin marker.
pub const ENGINE_NAME: &str = "wasmtime";

/// The resolved wasmtime version the cache key is built from.
///
/// Flowed from cargo's lockfile by `build.rs` — the one owner of the
/// resolved engine version; the AOT artifact is only loadable by the
/// exact wasmtime release that produced it (spec 17 §1a).
pub const ENGINE_VERSION: &str = env!("TEBAKO_WASMTIME_VERSION");

/// A refused cache operation — every variant names the path and reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AotError {
    /// A key segment is not a usable single path component.
    InvalidKeyPart { field: &'static str, value: String },
    /// The module file could not be read (digest derivation).
    ModuleIo { path: PathBuf, detail: String },
    /// A cache directory/file operation failed.
    CacheIo { path: PathBuf, detail: String },
    /// The entry exists but its trust anchor (`.sha256`) does not — an
    /// unanchored entry is refused, never trusted.
    MissingAnchor { entry: PathBuf, anchor: PathBuf },
    /// The anchor exists but is not the coreutils shape.
    MalformedAnchor { anchor: PathBuf, detail: String },
    /// The entry's bytes do not hash to the anchor's digest.
    Tampered {
        entry: PathBuf,
        expected: String,
        actual: String,
    },
}

impl fmt::Display for AotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AotError::InvalidKeyPart { field, value } => write!(
                f,
                "wasm AOT cache: the key segment {field} '{value}' is not a usable path component"
            ),
            AotError::ModuleIo { path, detail } => write!(
                f,
                "wasm AOT cache: reading the module '{}' failed: {detail}",
                path.display()
            ),
            AotError::CacheIo { path, detail } => write!(
                f,
                "wasm AOT cache: '{}' failed: {detail}",
                path.display()
            ),
            AotError::MissingAnchor { entry, anchor } => write!(
                f,
                "wasm AOT cache: the entry '{}' has no trust anchor '{}' — an unanchored cache entry is refused",
                entry.display(),
                anchor.display()
            ),
            AotError::MalformedAnchor { anchor, detail } => write!(
                f,
                "wasm AOT cache: the trust anchor '{}' is malformed: {detail}",
                anchor.display()
            ),
            AotError::Tampered {
                entry,
                expected,
                actual,
            } => write!(
                f,
                "wasm AOT cache: the entry '{}' hashes {actual} but its trust anchor pins {expected} — the cache entry is refused (remove it to recompile)",
                entry.display()
            ),
        }
    }
}

impl std::error::Error for AotError {}

/// The cache key: `(host, engine version, module digest)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AotKey {
    host: String,
    engine_version: String,
    module_digest: String,
}

fn valid_segment(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl AotKey {
    /// A key from its explicit segments (every segment validated; an
    /// unusable path component is a named refusal, never sanitized).
    pub fn new(host: &str, engine_version: &str, module_digest: &str) -> Result<Self, AotError> {
        if !valid_segment(host) {
            return Err(AotError::InvalidKeyPart {
                field: "host",
                value: host.to_string(),
            });
        }
        if !valid_segment(engine_version) {
            return Err(AotError::InvalidKeyPart {
                field: "engine_version",
                value: engine_version.to_string(),
            });
        }
        if !valid_digest(module_digest) {
            return Err(AotError::InvalidKeyPart {
                field: "module_digest",
                value: module_digest.to_string(),
            });
        }
        Ok(AotKey {
            host: host.to_string(),
            engine_version: engine_version.to_string(),
            module_digest: module_digest.to_string(),
        })
    }

    /// The key for a module's bytes: the digest is their sha256.
    pub fn for_module_bytes(
        bytes: &[u8],
        engine_version: &str,
        host: &str,
    ) -> Result<Self, AotError> {
        Self::new(host, engine_version, &tpkg::lazy::sha256_hex(bytes))
    }

    /// The key for a module file, keyed to the host this binary runs on
    /// (`tpkg::Platform::host()`, spec 03 §3).
    pub fn for_module_file(path: &Path, engine_version: &str) -> Result<Self, AotError> {
        let bytes = std::fs::read(path).map_err(|e| AotError::ModuleIo {
            path: path.to_path_buf(),
            detail: e.to_string(),
        })?;
        Self::for_host_platform(&bytes, engine_version)
    }

    /// The key for a module's bytes, keyed to the host this binary runs on.
    pub fn for_host_platform(bytes: &[u8], engine_version: &str) -> Result<Self, AotError> {
        Self::for_module_bytes(bytes, engine_version, Platform::host().release_asset_name())
    }

    /// The host segment (the release-asset spelling, e.g. `macos-arm64`).
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The engine-version segment (the resolved wasmtime version).
    pub fn engine_version(&self) -> &str {
        &self.engine_version
    }

    /// The module-digest segment (the sha256 of the module bytes).
    pub fn module_digest(&self) -> &str {
        &self.module_digest
    }

    /// The entry's cache directory: `<home>/wasm-aot/<host>/<engine-version>`.
    pub fn cache_dir(&self, home: &Path) -> PathBuf {
        home.join(AOT_DIR)
            .join(&self.host)
            .join(&self.engine_version)
    }

    /// The compiled module's file name: `<module-digest>.cwasm`.
    pub fn entry_name(&self) -> String {
        format!("{}.{CACHED_EXTENSION}", self.module_digest)
    }

    /// The compiled module's path under `home`.
    pub fn entry_path(&self, home: &Path) -> PathBuf {
        self.cache_dir(home).join(self.entry_name())
    }

    /// The trust anchor's path under `home`.
    pub fn anchor_path(&self, home: &Path) -> PathBuf {
        let mut name = self.entry_name();
        name.push('.');
        name.push_str(ANCHOR_EXTENSION);
        self.cache_dir(home).join(name)
    }

    /// The provenance marker's path under `home`.
    pub fn origin_path(&self, home: &Path) -> PathBuf {
        let mut name = self.entry_name();
        name.push('.');
        name.push_str(ORIGIN_EXTENSION);
        self.cache_dir(home).join(name)
    }

    /// The entry's store-relative spelling (forward slashes):
    /// `wasm-aot/<host>/<engine-version>/<module-digest>.cwasm`.
    pub fn relative_entry(&self) -> String {
        format!(
            "{AOT_DIR}/{}/{}/{}",
            self.host,
            self.engine_version,
            self.entry_name()
        )
    }
}

/// A validated cache entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AotEntry {
    /// The key the entry was derived from.
    pub key: AotKey,
    /// The `.cwasm` file on disk (anchor-verified).
    pub path: PathBuf,
    /// The sha256 of the `.cwasm` bytes (the anchor's digest).
    pub digest: String,
    /// The `.cwasm` byte length.
    pub size: u64,
    /// The provenance marker's text, when present.
    pub origin: Option<String>,
}

/// The result of a cache probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AotLookup {
    /// A present, anchor-verified entry.
    Hit(AotEntry),
    /// No entry at the key's path (the plain miss — compile and store).
    Miss,
}

/// Parse a coreutils-shaped anchor: `<64-hex>  <file-name>` (the digest is
/// the first whitespace-delimited token; when a file name follows it must
/// name the anchor's entry).
fn parse_anchor(anchor: &Path, text: &str, entry_name: &str) -> Result<String, AotError> {
    let line =
        text.lines()
            .find(|l| !l.trim().is_empty())
            .ok_or_else(|| AotError::MalformedAnchor {
                anchor: anchor.to_path_buf(),
                detail: "the anchor is empty".to_string(),
            })?;
    let mut parts = line.split_whitespace();
    let digest = parts.next().unwrap_or_default();
    if !valid_digest(digest) {
        return Err(AotError::MalformedAnchor {
            anchor: anchor.to_path_buf(),
            detail: format!("'{digest}' is not a lowercase sha256 hex digest"),
        });
    }
    if let Some(name) = parts.next() {
        if name != entry_name {
            return Err(AotError::MalformedAnchor {
                anchor: anchor.to_path_buf(),
                detail: format!("the anchor names '{name}', not '{entry_name}'"),
            });
        }
    }
    Ok(digest.to_string())
}

/// Probe the cache for `key` under `home`: `Hit` only when the entry is
/// present and its bytes match the `.sha256` trust anchor. A missing
/// entry is `Miss`; an unanchored, malformed-anchor or mismatching entry
/// is a named refusal (never a silent recompile over tampered bytes).
pub fn lookup(home: &Path, key: &AotKey) -> Result<AotLookup, AotError> {
    Ok(match read_verified(home, key)? {
        Some((entry, _)) => AotLookup::Hit(entry),
        None => AotLookup::Miss,
    })
}

/// Read and verify the cache entry for `key` under `home`, returning the
/// entry plus its `.cwasm` bytes (`None` on a plain miss). The bytes are
/// the anchor-verified artifact the engine deserializes.
pub fn read_verified(home: &Path, key: &AotKey) -> Result<Option<(AotEntry, Vec<u8>)>, AotError> {
    let path = key.entry_path(home);
    let meta = match std::fs::metadata(&path) {
        Ok(meta) => meta,
        // A missing cache directory (or a non-directory in its place) is
        // a plain miss — the probe is a startup-cost lookup, not a store
        // integrity check; the store fails by name if it cannot write.
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None)
        }
        Err(e) => {
            return Err(AotError::CacheIo {
                path,
                detail: e.to_string(),
            })
        }
    };
    if !meta.is_file() {
        return Err(AotError::CacheIo {
            path,
            detail: "not a regular file".to_string(),
        });
    }
    let anchor = key.anchor_path(home);
    let text = match std::fs::read_to_string(&anchor) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(AotError::MissingAnchor {
                entry: path,
                anchor,
            })
        }
        Err(e) => {
            return Err(AotError::CacheIo {
                path: anchor,
                detail: e.to_string(),
            })
        }
    };
    let expected = parse_anchor(&anchor, &text, &key.entry_name())?;
    let bytes = std::fs::read(&path).map_err(|e| AotError::CacheIo {
        path: path.clone(),
        detail: e.to_string(),
    })?;
    let actual = tpkg::lazy::sha256_hex(&bytes);
    if actual != expected {
        return Err(AotError::Tampered {
            entry: path,
            expected,
            actual,
        });
    }
    let origin = std::fs::read_to_string(key.origin_path(home)).ok();
    let entry = AotEntry {
        key: key.clone(),
        path,
        digest: actual,
        size: bytes.len() as u64,
        origin,
    };
    Ok(Some((entry, bytes)))
}

/// A writer-unique staging suffix (pid + process-local sequence — two
/// writers in one process never share a staging path, spec 05 §3).
fn next_seq() -> u64 {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    SEQ.fetch_add(1, Ordering::Relaxed)
}

fn staging_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!(".{name}.tmp-{}-{}", std::process::id(), next_seq()))
}

/// The provenance marker's text for a compiled entry.
fn origin_text(key: &AotKey, module: Option<&Path>) -> String {
    use std::fmt::Write as _;
    let mut text = String::new();
    let _ = writeln!(text, "kind={ENGINE_NAME}-aot");
    let _ = writeln!(text, "engine={ENGINE_NAME}");
    let _ = writeln!(text, "engine_version={}", key.engine_version());
    let _ = writeln!(text, "host={}", key.host());
    let _ = writeln!(text, "module_sha256={}", key.module_digest());
    if let Some(module) = module {
        let _ = writeln!(text, "module={}", module.display());
    }
    text
}

/// Store `cwasm` as the cache entry for `key` under `home`: tmp + rename
/// into place, then read-only, then the `.sha256` anchor, then the
/// `.origin` marker — the store's §3 discipline.
///
/// Idempotent: a present, anchor-verified entry is returned unchanged (the
/// compiled bytes are a function of the key, so there is nothing to
/// rewrite); a tampered one is refused by name rather than healed over.
pub fn store(
    home: &Path,
    key: &AotKey,
    cwasm: &[u8],
    module: Option<&Path>,
) -> Result<AotEntry, AotError> {
    if let AotLookup::Hit(entry) = lookup(home, key)? {
        return Ok(entry);
    }
    let dir = key.cache_dir(home);
    std::fs::create_dir_all(&dir).map_err(|e| AotError::CacheIo {
        path: dir.clone(),
        detail: e.to_string(),
    })?;
    let entry_path = key.entry_path(home);
    let digest = tpkg::lazy::sha256_hex(cwasm);
    let entry_name = key.entry_name();

    let tmp = staging_path(&dir, &entry_name);
    let written = (|| -> Result<(), AotError> {
        std::fs::write(&tmp, cwasm).map_err(|e| AotError::CacheIo {
            path: tmp.clone(),
            detail: e.to_string(),
        })?;
        match std::fs::rename(&tmp, &entry_path) {
            Ok(()) => Ok(()),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                // A concurrent writer committed first: its entry is the
                // same content-addressed artifact.
                if matches!(lookup(home, key), Ok(AotLookup::Hit(_))) {
                    Ok(())
                } else {
                    Err(AotError::CacheIo {
                        path: entry_path.clone(),
                        detail: e.to_string(),
                    })
                }
            }
        }
    })();
    written?;
    // The anchor's rename is the commit point (the store's §3 law): the
    // entry is published read-only before the anchor lands.
    let mut perms = std::fs::metadata(&entry_path)
        .map_err(|e| AotError::CacheIo {
            path: entry_path.clone(),
            detail: e.to_string(),
        })?
        .permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&entry_path, perms).map_err(|e| AotError::CacheIo {
        path: entry_path.clone(),
        detail: e.to_string(),
    })?;

    let anchor = key.anchor_path(home);
    let anchor_tmp = staging_path(&dir, &format!("{entry_name}.{ANCHOR_EXTENSION}"));
    std::fs::write(&anchor_tmp, format!("{digest}  {entry_name}\n")).map_err(|e| {
        AotError::CacheIo {
            path: anchor_tmp.clone(),
            detail: e.to_string(),
        }
    })?;
    std::fs::rename(&anchor_tmp, &anchor).map_err(|e| AotError::CacheIo {
        path: anchor.clone(),
        detail: e.to_string(),
    })?;

    let origin = origin_text(key, module);
    let origin_path = key.origin_path(home);
    let origin_tmp = staging_path(&dir, &format!("{entry_name}.{ORIGIN_EXTENSION}"));
    std::fs::write(&origin_tmp, &origin).map_err(|e| AotError::CacheIo {
        path: origin_tmp.clone(),
        detail: e.to_string(),
    })?;
    std::fs::rename(&origin_tmp, &origin_path).map_err(|e| AotError::CacheIo {
        path: origin_path,
        detail: e.to_string(),
    })?;

    Ok(AotEntry {
        key: key.clone(),
        path: entry_path,
        digest,
        size: cwasm.len() as u64,
        origin: Some(origin),
    })
}

/// Make a previously published (read-only) entry writable so it can be
/// removed or replaced — the store's 0444 rule makes entries read-only,
/// and Windows refuses to delete a read-only file.
fn make_writable(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644))
    }
    #[cfg(not(unix))]
    {
        let mut perms = std::fs::metadata(path)?.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(path, perms)
    }
}

/// Remove the cache entry for `key` under `home` (the `.cwasm`, its
/// anchor and its origin marker). Absent files are not an error; returns
/// whether an entry was present.
pub fn remove(home: &Path, key: &AotKey) -> Result<bool, AotError> {
    let mut removed = false;
    for path in [
        key.entry_path(home),
        key.anchor_path(home),
        key.origin_path(home),
    ] {
        // A read-only entry (the store's 0444 rule) is made writable
        // before removal on the platforms that refuse to delete one.
        if let Ok(meta) = std::fs::metadata(&path) {
            if meta.permissions().readonly() {
                let _ = make_writable(&path);
            }
        }
        match std::fs::remove_file(&path) {
            Ok(()) => removed = true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(AotError::CacheIo {
                    path,
                    detail: e.to_string(),
                })
            }
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENGINE: &str = "48.0.12";
    const HOST: &str = "macos-arm64";

    fn key_for(bytes: &[u8]) -> AotKey {
        AotKey::for_module_bytes(bytes, ENGINE, HOST).unwrap()
    }

    fn writable(path: &Path) {
        make_writable(path).unwrap();
    }

    #[test]
    fn key_derivation_is_deterministic_over_digest_version_and_host() {
        let bytes = b"\0asm-module-bytes";
        let a = key_for(bytes);
        let b = key_for(bytes);
        assert_eq!(a, b);
        assert_eq!(a.module_digest(), tpkg::lazy::sha256_hex(bytes));
        assert_eq!(a.engine_version(), ENGINE);
        assert_eq!(a.host(), HOST);

        // Each segment moves the key (and its path).
        let other_digest = AotKey::for_module_bytes(b"another", ENGINE, HOST).unwrap();
        let other_engine = AotKey::for_module_bytes(bytes, "48.0.13", HOST).unwrap();
        let other_host = AotKey::for_module_bytes(bytes, ENGINE, "linux-gnu-x86_64").unwrap();
        assert_ne!(a.module_digest(), other_digest.module_digest());
        assert_ne!(a.engine_version(), other_engine.engine_version());
        assert_ne!(a.host(), other_host.host());
        let home = Path::new("/home/t");
        let mut paths = vec![
            a.entry_path(home),
            other_digest.entry_path(home),
            other_engine.entry_path(home),
            other_host.entry_path(home),
        ];
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), 4, "every key segment changes the entry path");
    }

    #[test]
    fn the_key_spells_the_store_layout_under_tebako_home() {
        let tmp = tempfile::tempdir().unwrap();
        let key = key_for(b"module");
        let home = tmp.path();
        assert_eq!(
            key.relative_entry(),
            format!(
                "wasm-aot/{HOST}/{ENGINE}/{}.cwasm",
                tpkg::lazy::sha256_hex(b"module")
            )
        );
        assert_eq!(
            key.entry_path(home),
            home.join("wasm-aot")
                .join(HOST)
                .join(ENGINE)
                .join(format!("{}.cwasm", tpkg::lazy::sha256_hex(b"module")))
        );
        assert_eq!(
            key.anchor_path(home),
            key.entry_path(home).with_file_name(format!(
                "{}.cwasm.sha256",
                tpkg::lazy::sha256_hex(b"module")
            ))
        );
        assert_eq!(
            key.origin_path(home),
            key.entry_path(home).with_file_name(format!(
                "{}.cwasm.origin",
                tpkg::lazy::sha256_hex(b"module")
            ))
        );
        let entry = store(
            home,
            &key,
            b"compiled-artifact",
            Some(Path::new("/m/ruby.wasm")),
        )
        .unwrap();
        assert!(entry.path.starts_with(home.join("wasm-aot")));
        assert!(entry.path.is_file());
        assert!(key.anchor_path(home).is_file());
        assert!(key.origin_path(home).is_file());
    }

    #[test]
    fn host_platform_key_uses_the_single_owner_spelling() {
        let bytes = b"\0asm";
        let key = AotKey::for_host_platform(bytes, ENGINE).unwrap();
        assert_eq!(
            key.host(),
            Platform::host().release_asset_name(),
            "host segment flows from tpkg::Platform::host()"
        );
        assert_eq!(key.module_digest(), tpkg::lazy::sha256_hex(bytes));
    }

    #[test]
    fn invalid_key_segments_are_refused_by_name() {
        for bad_host in ["", ".", "..", "a/b", "a\\b", "mac os", "a\nb"] {
            let err = AotKey::new(bad_host, ENGINE, &tpkg::lazy::sha256_hex(b"x")).unwrap_err();
            assert_eq!(
                err,
                AotError::InvalidKeyPart {
                    field: "host",
                    value: bad_host.to_string()
                }
            );
        }
        let err = AotKey::new(HOST, "", &tpkg::lazy::sha256_hex(b"x")).unwrap_err();
        assert_eq!(
            err,
            AotError::InvalidKeyPart {
                field: "engine_version",
                value: String::new()
            }
        );
        for bad_digest in [
            String::new(),
            "deadbeef".to_string(),
            "Z".repeat(64),
            "A".repeat(64),
            format!("{} ", "a".repeat(63)),
        ] {
            let err = AotKey::new(HOST, ENGINE, &bad_digest).unwrap_err();
            assert_eq!(
                err,
                AotError::InvalidKeyPart {
                    field: "module_digest",
                    value: bad_digest
                }
            );
        }
    }

    #[test]
    fn a_missing_entry_is_a_plain_miss() {
        let tmp = tempfile::tempdir().unwrap();
        let key = key_for(b"module");
        assert_eq!(lookup(tmp.path(), &key).unwrap(), AotLookup::Miss);
        assert!(read_verified(tmp.path(), &key).unwrap().is_none());
    }

    #[test]
    fn a_stored_entry_round_trips_as_a_verified_hit() {
        let tmp = tempfile::tempdir().unwrap();
        let key = key_for(b"module");
        let cwasm = b"compiled-artifact-bytes";
        let stored = store(tmp.path(), &key, cwasm, Some(Path::new("/m/ruby.wasm"))).unwrap();
        assert_eq!(stored.digest, tpkg::lazy::sha256_hex(cwasm));
        assert_eq!(stored.size, cwasm.len() as u64);
        assert_eq!(
            stored.path,
            tmp.path()
                .join("wasm-aot")
                .join(HOST)
                .join(ENGINE)
                .join(format!("{}.cwasm", key.module_digest()))
        );
        assert_eq!(
            std::fs::read(&stored.path).unwrap(),
            cwasm,
            "the entry holds the compiled bytes verbatim"
        );
        assert!(
            std::fs::metadata(&stored.path)
                .unwrap()
                .permissions()
                .readonly(),
            "the entry is read-only (the store's 0444 rule)"
        );
        let anchor = std::fs::read_to_string(key.anchor_path(tmp.path())).unwrap();
        assert_eq!(
            anchor,
            format!(
                "{}  {}.cwasm\n",
                tpkg::lazy::sha256_hex(cwasm),
                key.module_digest()
            ),
            "the anchor is the store's coreutils shape"
        );
        let origin = std::fs::read_to_string(key.origin_path(tmp.path())).unwrap();
        for needle in [
            "kind=wasmtime-aot",
            "engine=wasmtime",
            &format!("engine_version={ENGINE}"),
            &format!("host={HOST}"),
            &format!("module_sha256={}", key.module_digest()),
            "module=/m/ruby.wasm",
        ] {
            assert!(origin.contains(needle), "{needle} in:\n{origin}");
        }

        match lookup(tmp.path(), &key).unwrap() {
            AotLookup::Hit(entry) => {
                assert_eq!(entry.digest, stored.digest);
                assert_eq!(entry.origin.as_deref(), Some(origin.as_str()));
            }
            other => panic!("expected Hit, got {other:?}"),
        }
        let (entry, bytes) = read_verified(tmp.path(), &key).unwrap().unwrap();
        assert_eq!(bytes, cwasm);
        assert_eq!(entry.path, stored.path);
    }

    #[test]
    fn storing_again_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let key = key_for(b"module");
        let first = store(tmp.path(), &key, b"compiled", None).unwrap();
        let second = store(tmp.path(), &key, b"compiled", None).unwrap();
        assert_eq!(first.path, second.path);
        assert_eq!(first.digest, second.digest);
    }

    #[test]
    fn a_tampered_entry_is_refused_by_name() {
        let tmp = tempfile::tempdir().unwrap();
        let key = key_for(b"module");
        let stored = store(tmp.path(), &key, b"compiled-artifact", None).unwrap();
        writable(&stored.path);
        std::fs::write(&stored.path, b"TAMPERED-artifact").unwrap();
        let expected = tpkg::lazy::sha256_hex(b"compiled-artifact");
        let actual = tpkg::lazy::sha256_hex(b"TAMPERED-artifact");
        assert_eq!(
            lookup(tmp.path(), &key).unwrap_err(),
            AotError::Tampered {
                entry: stored.path.clone(),
                expected: expected.clone(),
                actual: actual.clone(),
            }
        );
        let err = read_verified(tmp.path(), &key).unwrap_err();
        assert!(err.to_string().contains("trust anchor pins"), "{err}");
        // Storing over the tampered entry refuses too — never healed silently.
        assert_eq!(
            store(tmp.path(), &key, b"compiled-artifact", None).unwrap_err(),
            AotError::Tampered {
                entry: stored.path.clone(),
                expected,
                actual,
            }
        );
    }

    #[test]
    fn an_unanchored_entry_is_refused_by_name() {
        let tmp = tempfile::tempdir().unwrap();
        let key = key_for(b"module");
        let stored = store(tmp.path(), &key, b"compiled", None).unwrap();
        std::fs::remove_file(key.anchor_path(tmp.path())).unwrap();
        assert_eq!(
            lookup(tmp.path(), &key).unwrap_err(),
            AotError::MissingAnchor {
                entry: stored.path,
                anchor: key.anchor_path(tmp.path()),
            }
        );
    }

    #[test]
    fn a_malformed_anchor_is_refused_by_name() {
        let tmp = tempfile::tempdir().unwrap();
        let key = key_for(b"module");
        let stored = store(tmp.path(), &key, b"compiled", None).unwrap();
        let anchor = key.anchor_path(tmp.path());
        for bad in [
            "".to_string(),
            "not-a-digest  file.cwasm\n".to_string(),
            format!("{}  other.cwasm\n", tpkg::lazy::sha256_hex(b"compiled")),
        ] {
            std::fs::write(&anchor, &bad).unwrap();
            let err = lookup(tmp.path(), &key).unwrap_err();
            assert!(
                matches!(err, AotError::MalformedAnchor { .. }),
                "anchor {bad:?} must be a named refusal, got {err:?}"
            );
            assert!(err.to_string().contains("malformed"), "{err}");
        }
        // Restoring the anchor heals nothing about the entry: it verifies.
        writable(&stored.path);
        std::fs::write(
            &anchor,
            format!(
                "{}  {}.cwasm\n",
                tpkg::lazy::sha256_hex(b"compiled"),
                key.module_digest()
            ),
        )
        .unwrap();
        assert!(matches!(
            lookup(tmp.path(), &key).unwrap(),
            AotLookup::Hit(_)
        ));
    }

    #[test]
    fn a_different_module_never_hits_another_modules_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let first = key_for(b"module-one");
        let second = key_for(b"module-two");
        store(tmp.path(), &first, b"compiled-one", None).unwrap();
        assert_eq!(lookup(tmp.path(), &second).unwrap(), AotLookup::Miss);
    }

    #[test]
    fn remove_drops_the_entry_and_its_sidecars() {
        let tmp = tempfile::tempdir().unwrap();
        let key = key_for(b"module");
        store(tmp.path(), &key, b"compiled", None).unwrap();
        assert!(remove(tmp.path(), &key).unwrap());
        assert!(!key.entry_path(tmp.path()).exists());
        assert!(!key.anchor_path(tmp.path()).exists());
        assert!(!key.origin_path(tmp.path()).exists());
        assert!(!remove(tmp.path(), &key).unwrap());
        assert_eq!(lookup(tmp.path(), &key).unwrap(), AotLookup::Miss);
    }
}
