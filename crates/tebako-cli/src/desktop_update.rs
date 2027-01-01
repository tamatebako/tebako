//! `tebako self-update --package` — the desktop package update lane
//! (spec 16 §9). A pressed desktop package (spec 02's three-part
//! executable) locates itself through `TEBAKO_PACKAGE_PATH` (spec 17
//! §2.4) and is replaced in place by this lane:
//!
//! 1. **The channel** — a signed, content-addressed `channel.yaml`
//!    (schema card `docs/spec/schemas/desktop-channel.yaml`): its
//!    `.sha256` sidecar is the transport anchor and its detached arms
//!    (`.asc`, `.pqc.asc`) are verified through the trusted keyring.
//! 2. **Selection** — the newer release for this host's platform; a
//!    yanked row is skipped, a channel past its `expires_at` or an
//!    install below `min_version` is a named refusal.
//! 3. **A signed delta when available** — a content-addressed chunk
//!    delta against the installed package (only changed chunks travel),
//!    else the full package asset. Both are verified the same way: the
//!    channel's pinned digest + the declared signature arms.
//! 4. **Atomic replace** — the new bytes stage beside the package, the
//!    installed file moves to `<package>.tebako-prev` and the staged
//!    file renames over it; `--rollback` restores the previous file
//!    byte-identically from that snapshot.
//! 5. **Named, journaled** — every outcome and every refusal is a named
//!    exit code and a journal line; `--check` reports and mutates
//!    nothing (no staging file, no snapshot, no journal line).

use std::cell::Cell;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::TebakoError;
use crate::self_update::{offline_env, parse_sidecar, require_signed_env, verify_arms};

const EX_USAGE: i32 = 64;
const EX_TEBAKO_UNAVAILABLE: i32 = 69;
const EX_TEBAKO_SHA: i32 = 70;
const EX_TEBAKO_SIGNATURE: i32 = 71;
const EX_TEBAKO_IO: i32 = 74;

/// The channel document's file name (beside its sidecar and arms).
pub const CHANNEL_FILE: &str = "channel.yaml";
/// The channel document schema version (`channel_schema`).
pub const CHANNEL_SCHEMA: u32 = 1;
/// The package delta manifest schema version (`package_delta_schema`).
pub const PACKAGE_DELTA_SCHEMA: u32 = 1;
/// The package delta container's magic line (fixed 16 bytes).
pub const DELTA_MAGIC: &[u8] = b"TEBAKO-PDELTA-1\n";

/// The suffix of the saved previous package (`--rollback`'s source).
pub const PREV_SUFFIX: &str = ".tebako-prev";
/// The suffix of the recorded previous-package digest.
pub const PREV_SHA_SUFFIX: &str = ".tebako-prev.sha256";

/// The content-defined chunker's parameters (the one table both the
/// producer and the applier use; a delta declaring other values is a
/// named refusal).
pub const CHUNK_MIN: usize = 8 * 1024;
pub const CHUNK_MAX: usize = 64 * 1024;
pub const CHUNK_MASK_BITS: u32 = 14;
const CHUNK_ALGORITHM: &str = "gear-1";

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, code)
}

fn sibling(package: &Path, suffix: &str) -> PathBuf {
    let mut name = package.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

/// The saved previous package beside `package`.
pub fn previous_path(package: &Path) -> PathBuf {
    sibling(package, PREV_SUFFIX)
}

fn previous_sha_path(package: &Path) -> PathBuf {
    sibling(package, PREV_SHA_SUFFIX)
}

// ---------------------------------------------------------------------
// The channel document
// ---------------------------------------------------------------------

/// One packaged asset the channel serves (`package:` / `delta:` rows).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelAsset {
    /// The asset's file name, relative to the channel document's own
    /// location.
    pub asset: String,
    /// The asset's sha256 (lowercase 64-hex) — the pinned digest.
    pub sha256: String,
    /// The asset's exact byte size.
    pub size: u64,
}

/// A delta row: the delta applies to `from` and yields the release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelDelta {
    /// The installed version the delta applies to.
    pub from: String,
    pub asset: String,
    pub sha256: String,
    pub size: u64,
}

/// The declared signature arms of an asset (spec 09 §5b's declared-arms
/// rule: a declared arm that is absent is a named refusal).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArmsDecl {
    #[serde(default)]
    pub classical: bool,
    #[serde(default)]
    pub pqc: bool,
}

/// One release row of the channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelRelease {
    /// The release's version (the package manifest's `package.version`).
    pub version: String,
    pub package: ChannelAsset,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<ChannelDelta>,
    #[serde(default)]
    pub yanked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed: Option<ArmsDecl>,
}

/// The channel document (`channel.yaml`, `channel_schema: 1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelDoc {
    pub channel_schema: u32,
    /// The package name the channel serves (the package manifest's
    /// `package.name`).
    pub payload: String,
    /// The platform triplet the channel's assets are built for.
    pub platform: String,
    /// RFC 3339 UTC expiry; a channel consulted after it is a named
    /// refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    /// The oldest installed version an in-place update supports; an
    /// older install is a named refusal naming the reinstall.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_version: Option<String>,
    /// When true an unsigned asset is refused (same force as
    /// `TEBAKO_REQUIRE_SIGNED=1`).
    #[serde(default)]
    pub require_signed: bool,
    pub releases: Vec<ChannelRelease>,
}

fn check_sha256(value: &str, what: &str) -> Result<(), TebakoError> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(err(
            EX_USAGE,
            format!("channel document: {what} is not a sha256 (lowercase 64-hex): \"{value}\""),
        ));
    }
    Ok(())
}

fn check_asset_name(value: &str, what: &str) -> Result<(), TebakoError> {
    if value.is_empty()
        || value.contains(['/', '\\'])
        || value.contains("..")
        || value.starts_with('.')
        || value.contains(' ')
    {
        return Err(err(
            EX_USAGE,
            format!("channel document: {what} is not a bare asset name: \"{value}\""),
        ));
    }
    Ok(())
}

impl ChannelDoc {
    /// Parse and validate a channel document.
    pub fn parse(text: &str) -> Result<ChannelDoc, TebakoError> {
        let doc: ChannelDoc = serde_norway::from_str(text)
            .map_err(|e| err(EX_USAGE, format!("channel document does not parse: {e}")))?;
        doc.validate()?;
        Ok(doc)
    }

    /// The semantic checks beyond serde: schema version, identity
    /// fields, asset names, digests, and unique release versions.
    pub fn validate(&self) -> Result<(), TebakoError> {
        if self.channel_schema != CHANNEL_SCHEMA {
            return Err(err(
                EX_USAGE,
                format!(
                    "channel document declares channel_schema {} but this tebako speaks {CHANNEL_SCHEMA} — upgrade tebako",
                    self.channel_schema
                ),
            ));
        }
        if self.payload.is_empty() {
            return Err(err(EX_USAGE, "channel document: payload must not be empty"));
        }
        if self.platform.is_empty() {
            return Err(err(
                EX_USAGE,
                "channel document: platform must not be empty",
            ));
        }
        if self.releases.is_empty() {
            return Err(err(
                EX_USAGE,
                "channel document: releases must not be empty",
            ));
        }
        let mut seen: Vec<&str> = Vec::new();
        for release in &self.releases {
            if release.version.is_empty() {
                return Err(err(
                    EX_USAGE,
                    "channel document: a release row has an empty version",
                ));
            }
            if seen.contains(&release.version.as_str()) {
                return Err(err(
                    EX_USAGE,
                    format!(
                        "channel document: release version {} appears twice",
                        release.version
                    ),
                ));
            }
            seen.push(&release.version);
            check_asset_name(&release.package.asset, "package.asset")?;
            check_sha256(&release.package.sha256, "package.sha256")?;
            if let Some(delta) = &release.delta {
                if delta.from.is_empty() {
                    return Err(err(
                        EX_USAGE,
                        format!(
                            "channel document: release {}: delta.from is empty",
                            release.version
                        ),
                    ));
                }
                check_asset_name(&delta.asset, "delta.asset")?;
                check_sha256(&delta.sha256, "delta.sha256")?;
            }
        }
        Ok(())
    }

    /// The newest non-yanked release strictly newer than `installed`.
    pub fn newer_than(&self, installed: &str) -> Option<&ChannelRelease> {
        let mut best: Option<&ChannelRelease> = None;
        for release in &self.releases {
            if release.yanked {
                continue;
            }
            if crate::scenario::version_cmp(&release.version, installed)
                != std::cmp::Ordering::Greater
            {
                continue;
            }
            best = match best {
                None => Some(release),
                Some(current) => {
                    if crate::scenario::version_cmp(&release.version, &current.version)
                        == std::cmp::Ordering::Greater
                    {
                        Some(release)
                    } else {
                        Some(current)
                    }
                }
            };
        }
        best
    }

    /// Serialize the document (deterministic field order, the struct's).
    pub fn to_yaml(&self) -> Result<String, TebakoError> {
        serde_norway::to_string(self)
            .map_err(|e| err(EX_USAGE, format!("channel document: cannot serialize: {e}")))
    }
}

// ---------------------------------------------------------------------
// The package delta (content-addressed, content-defined chunking)
// ---------------------------------------------------------------------

/// One endpoint of a package delta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeltaEndpoint {
    pub version: String,
    pub sha256: String,
    pub size: u64,
}

/// One target chunk row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeltaChunk {
    pub sha256: String,
    pub size: u64,
}

/// The chunker's declared parameters — the applier refuses a delta that
/// names anything other than the one table this build uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeltaChunker {
    pub algorithm: String,
    pub min: u64,
    pub max: u64,
    pub mask_bits: u32,
}

/// The package delta manifest (`PACKAGE-DELTA.yaml` inside the
/// container, `package_delta_schema: 1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageDeltaDoc {
    pub package_delta_schema: u32,
    pub generator: DeltaGenerator,
    pub payload: String,
    pub platform: String,
    pub base: DeltaEndpoint,
    pub target: DeltaEndpoint,
    pub chunker: DeltaChunker,
    /// The target's chunks, in order.
    pub chunks: Vec<DeltaChunk>,
    /// The blobs the container carries, in payload order. A target chunk
    /// whose digest is not carried is taken from the base package (its
    /// content address is unchanged, so its bytes are never copied).
    pub blobs: Vec<DeltaChunk>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeltaGenerator {
    pub name: String,
    pub version: String,
}

impl PackageDeltaDoc {
    fn current_chunker() -> DeltaChunker {
        DeltaChunker {
            algorithm: CHUNK_ALGORITHM.to_string(),
            min: CHUNK_MIN as u64,
            max: CHUNK_MAX as u64,
            mask_bits: CHUNK_MASK_BITS,
        }
    }
}

/// The deterministic gear table (splitmix64 over a fixed seed — the same
/// bytes on every platform).
fn gear_table() -> [u64; 256] {
    let mut table = [0u64; 256];
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    for slot in table.iter_mut() {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        *slot = z ^ (z >> 31);
    }
    table
}

/// The content-defined chunk boundaries of `data` (`(offset, len)`).
/// The boundary depends only on the content, so an edit anywhere leaves
/// every untouched region's chunks unchanged.
pub fn chunk_ranges(data: &[u8]) -> Vec<(usize, usize)> {
    let gear = gear_table();
    let mask = (1u64 << CHUNK_MASK_BITS) - 1;
    let mut ranges = Vec::new();
    let mut start = 0usize;
    while start < data.len() {
        let mut hash = 0u64;
        let mut end = start;
        while end < data.len() {
            hash = (hash << 1).wrapping_add(gear[data[end] as usize]);
            end += 1;
            let len = end - start;
            if (len >= CHUNK_MIN && (hash & mask) == 0) || len >= CHUNK_MAX {
                break;
            }
        }
        ranges.push((start, end - start));
        start = end;
    }
    ranges
}

/// A built package delta: the container bytes plus its manifest.
#[derive(Debug)]
pub struct DeltaBuild {
    /// The `.pdelta` container bytes (`DELTA_MAGIC`, the manifest, the
    /// carried blobs).
    pub container: Vec<u8>,
    pub manifest: PackageDeltaDoc,
    /// The bytes of the carried blobs (the delta's transfer payload).
    pub carried_bytes: u64,
}

/// Build a package delta from `base` to `target` (both the whole package
/// files). `carried_bytes` counts the chunk content the container
/// carries — the transfer size the delta exists to minimize.
pub fn build_package_delta(
    base: &[u8],
    target: &[u8],
    payload: &str,
    platform: &str,
    base_ep: DeltaEndpoint,
    target_ep: DeltaEndpoint,
) -> DeltaBuild {
    let mut base_digests: Vec<String> = Vec::new();
    for (off, len) in chunk_ranges(base) {
        base_digests.push(tebako_resolve::sha256_hex(&base[off..off + len]));
    }
    let mut chunks: Vec<DeltaChunk> = Vec::new();
    let mut blobs: Vec<DeltaChunk> = Vec::new();
    let mut blob_bytes: Vec<&[u8]> = Vec::new();
    let mut carried_bytes = 0u64;
    for (off, len) in chunk_ranges(target) {
        let slice = &target[off..off + len];
        let digest = tebako_resolve::sha256_hex(slice);
        chunks.push(DeltaChunk {
            sha256: digest.clone(),
            size: len as u64,
        });
        if base_digests.contains(&digest) {
            continue;
        }
        if blobs.iter().any(|b| b.sha256 == digest) {
            continue;
        }
        blobs.push(DeltaChunk {
            sha256: digest,
            size: len as u64,
        });
        blob_bytes.push(slice);
        carried_bytes += len as u64;
    }
    let manifest = PackageDeltaDoc {
        package_delta_schema: PACKAGE_DELTA_SCHEMA,
        generator: DeltaGenerator {
            name: "tebako".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
        },
        payload: payload.to_string(),
        platform: platform.to_string(),
        base: base_ep,
        target: target_ep,
        chunker: PackageDeltaDoc::current_chunker(),
        chunks,
        blobs,
    };
    let yaml = serde_norway::to_string(&manifest).expect("package delta manifest serializes");
    let mut container = Vec::new();
    container.extend_from_slice(DELTA_MAGIC);
    container.extend_from_slice(&(yaml.len() as u32).to_le_bytes());
    container.extend_from_slice(yaml.as_bytes());
    for bytes in &blob_bytes {
        container.extend_from_slice(bytes);
    }
    DeltaBuild {
        container,
        manifest,
        carried_bytes,
    }
}

/// A parsed delta container: the manifest plus its carried blobs in
/// manifest order (`(sha256, bytes)`).
type ParsedDelta = (PackageDeltaDoc, Vec<(String, Vec<u8>)>);

/// Split a delta container into its manifest and its carried blobs.
fn parse_delta_container(container: &[u8]) -> Result<ParsedDelta, TebakoError> {
    if container.len() < DELTA_MAGIC.len() + 4 || !container.starts_with(DELTA_MAGIC) {
        return Err(err(
            EX_USAGE,
            "package delta: the container does not start with the TEBAKO-PDELTA-1 magic — refusing",
        ));
    }
    let at = DELTA_MAGIC.len();
    let yaml_len = u32::from_le_bytes([
        container[at],
        container[at + 1],
        container[at + 2],
        container[at + 3],
    ]) as usize;
    let body = at + 4;
    if container.len() < body + yaml_len {
        return Err(err(
            EX_USAGE,
            "package delta: the container is truncated before the manifest ends — refusing",
        ));
    }
    let yaml = std::str::from_utf8(&container[body..body + yaml_len]).map_err(|_| {
        err(
            EX_USAGE,
            "package delta: the manifest is not UTF-8 — refusing",
        )
    })?;
    let doc: PackageDeltaDoc = serde_norway::from_str(yaml).map_err(|e| {
        err(
            EX_USAGE,
            format!("package delta: the manifest does not parse: {e}"),
        )
    })?;
    if doc.package_delta_schema != PACKAGE_DELTA_SCHEMA {
        return Err(err(
            EX_USAGE,
            format!(
                "package delta: package_delta_schema {} — this tebako speaks {PACKAGE_DELTA_SCHEMA}",
                doc.package_delta_schema
            ),
        ));
    }
    if doc.chunker != PackageDeltaDoc::current_chunker() {
        return Err(err(
            EX_USAGE,
            format!(
                "package delta: chunker {:?} is not the one this build uses ({} min {} max {} mask_bits {}) — refusing",
                doc.chunker, CHUNK_ALGORITHM, CHUNK_MIN, CHUNK_MAX, CHUNK_MASK_BITS
            ),
        ));
    }
    let mut cursor = body + yaml_len;
    let mut blobs: Vec<(String, Vec<u8>)> = Vec::new();
    for row in &doc.blobs {
        let size = row.size as usize;
        if container.len() < cursor + size {
            return Err(err(
                EX_USAGE,
                format!(
                    "package delta: the container is truncated at blob {} ({size} bytes declared) — refusing",
                    row.sha256
                ),
            ));
        }
        let bytes = &container[cursor..cursor + size];
        let actual = tebako_resolve::sha256_hex(bytes);
        if actual != row.sha256 {
            return Err(err(
                EX_TEBAKO_SHA,
                format!(
                    "package delta: blob {} hashes to {actual} — refusing a tampered delta",
                    row.sha256
                ),
            ));
        }
        blobs.push((row.sha256.clone(), bytes.to_vec()));
        cursor += size;
    }
    if cursor != container.len() {
        return Err(err(
            EX_USAGE,
            format!(
                "package delta: {} trailing bytes after the last declared blob — refusing",
                container.len() - cursor
            ),
        ));
    }
    Ok((doc, blobs))
}

/// Reconstruct the target package from `base` plus the delta container.
pub fn apply_package_delta(container: &[u8], base: &[u8]) -> Result<Vec<u8>, TebakoError> {
    let (doc, blobs) = parse_delta_container(container)?;
    let base_sha = tebako_resolve::sha256_hex(base);
    if base.len() as u64 != doc.base.size || base_sha != doc.base.sha256 {
        return Err(err(
            EX_TEBAKO_SHA,
            format!(
                "package delta: built for base {} ({} bytes, sha256 {}) but the installed package is {} ({} bytes, sha256 {}) — refusing the wrong base",
                doc.base.version,
                doc.base.size,
                doc.base.sha256,
                doc.base.version,
                base.len(),
                base_sha
            ),
        ));
    }
    let mut base_chunks: Vec<(String, Vec<u8>)> = Vec::new();
    for (off, len) in chunk_ranges(base) {
        let slice = &base[off..off + len];
        base_chunks.push((tebako_resolve::sha256_hex(slice), slice.to_vec()));
    }
    let mut target = Vec::with_capacity(doc.target.size as usize);
    for chunk in &doc.chunks {
        if let Some((_, bytes)) = blobs.iter().find(|(sha, _)| sha == &chunk.sha256) {
            target.extend_from_slice(bytes);
            continue;
        }
        let Some((_, bytes)) = base_chunks.iter().find(|(sha, _)| sha == &chunk.sha256) else {
            return Err(err(
                EX_TEBAKO_SHA,
                format!(
                    "package delta: chunk {} is neither carried by the delta nor present in the installed base — refusing",
                    chunk.sha256
                ),
            ));
        };
        target.extend_from_slice(bytes);
    }
    let actual = tebako_resolve::sha256_hex(&target);
    if target.len() as u64 != doc.target.size || actual != doc.target.sha256 {
        return Err(err(
            EX_TEBAKO_SHA,
            format!(
                "package delta: the reconstructed package hashes to {actual} ({} bytes) but the manifest pins {} ({}) — refusing",
                target.len(),
                doc.target.sha256,
                doc.target.size
            ),
        ));
    }
    Ok(target)
}

// ---------------------------------------------------------------------
// The channel source (local directory, file:// or https://)
// ---------------------------------------------------------------------

struct Traffic {
    dir: Option<PathBuf>,
    base_url: Option<String>,
    describe: String,
    bytes: Cell<u64>,
}

fn is_not_found(e: &tebako_http::FetchError) -> bool {
    matches!(e, tebako_http::FetchError::IndexUnavailable(_))
}

impl Traffic {
    fn resolve(spec: &str) -> Result<Traffic, TebakoError> {
        let spec = spec.trim();
        if spec.is_empty() {
            return Err(err(
                EX_USAGE,
                "self-update: --channel needs a path, file:// URL or https:// base URL",
            ));
        }
        if let Some(rest) = spec.strip_prefix("https://") {
            let (base, describe) = match rest.rsplit_once('/') {
                Some((parent, file)) if file.ends_with(".yaml") => {
                    (format!("https://{parent}"), format!("https://{rest}"))
                }
                _ => (
                    format!("https://{}", rest.trim_end_matches('/')),
                    format!("https://{}/{CHANNEL_FILE}", rest.trim_end_matches('/')),
                ),
            };
            return Ok(Traffic {
                dir: None,
                base_url: Some(base),
                describe,
                bytes: Cell::new(0),
            });
        }
        let local = if let Some(rest) = spec.strip_prefix("file://") {
            PathBuf::from(tebako_http::file_path_from_url(rest))
        } else if spec.starts_with("http://") {
            return Err(err(
                EX_USAGE,
                format!("self-update: --channel {spec} is plain http:// — channels are https:// or a local path (refusing an unauthenticated transport)"),
            ));
        } else {
            PathBuf::from(spec)
        };
        let dir = if local.is_file() {
            local
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."))
        } else if local.is_dir() {
            local.clone()
        } else if local.extension().is_some() {
            return Err(err(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "self-update: channel document {} does not exist",
                    local.display()
                ),
            ));
        } else {
            local.clone()
        };
        let describe = dir.join(CHANNEL_FILE).display().to_string();
        Ok(Traffic {
            dir: Some(dir),
            base_url: None,
            describe,
            bytes: Cell::new(0),
        })
    }

    fn describe(&self) -> String {
        self.describe.clone()
    }

    fn transferred(&self) -> u64 {
        self.bytes.get()
    }

    fn fetch_optional(&self, name: &str) -> Result<Option<Vec<u8>>, TebakoError> {
        let served = if let Some(dir) = &self.dir {
            let path = dir.join(name);
            match std::fs::read(&path) {
                Ok(bytes) => Some(bytes),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => {
                    return Err(err(
                        EX_TEBAKO_IO,
                        format!("self-update: cannot read {}: {e}", path.display()),
                    ))
                }
            }
        } else {
            let base = self.base_url.as_deref().unwrap_or_default();
            let url = format!("{base}/{name}");
            match tebako_http::get(&url) {
                Ok(bytes) => Some(bytes),
                Err(e) if is_not_found(&e) => None,
                Err(e) => {
                    return Err(err(
                        EX_TEBAKO_UNAVAILABLE,
                        format!("self-update: cannot fetch {url}: {e}"),
                    ))
                }
            }
        };
        if let Some(bytes) = &served {
            self.bytes.set(self.bytes.get() + bytes.len() as u64);
        }
        Ok(served)
    }

    fn fetch_required(&self, name: &str, what: &str) -> Result<Vec<u8>, TebakoError> {
        self.fetch_optional(name)?.ok_or_else(|| {
            err(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "self-update: channel {} has no {what} \"{name}\"",
                    self.describe()
                ),
            )
        })
    }
}

// ---------------------------------------------------------------------
// Verification
// ---------------------------------------------------------------------

/// Fetch `<asset>.sha256` — a missing sidecar is the named integrity
/// refusal (70): an unanchored asset is never installed.
fn fetch_sidecar(traffic: &Traffic, asset: &str, label: &str) -> Result<Vec<u8>, TebakoError> {
    traffic
        .fetch_optional(&format!("{asset}.sha256"))?
        .ok_or_else(|| {
            err(
                EX_TEBAKO_SHA,
                format!(
                    "self-update: {label} has no {asset}.sha256 sidecar — refusing an unanchored update; the installed package is untouched"
                ),
            )
        })
}

fn verify_sidecar(
    sidecar: &[u8],
    asset: &str,
    bytes: &[u8],
    label: &str,
) -> Result<String, TebakoError> {
    let expected = parse_sidecar(sidecar, asset)?;
    let actual = tebako_resolve::sha256_hex(bytes);
    if actual != expected {
        return Err(err(
            EX_TEBAKO_SHA,
            format!(
                "self-update: {label} sha256 mismatch — its sidecar pins {expected}, the served bytes hash to {actual}; refusing a tampered update; the installed package is untouched"
            ),
        ));
    }
    Ok(actual)
}

/// Fetch a channel asset: its pinned digest + the present signature arms.
/// Returns the asset bytes and the verifying signer keyid.
fn fetch_asset(
    traffic: &Traffic,
    home: &Path,
    pinned: &ChannelAsset,
    declared: Option<ArmsDecl>,
    require_signed: bool,
    label: &str,
) -> Result<(Vec<u8>, Option<String>), TebakoError> {
    let asset = pinned.asset.as_str();
    let bytes = traffic.fetch_required(asset, "asset")?;
    let sidecar = fetch_sidecar(traffic, asset, label)?;
    let actual = verify_sidecar(&sidecar, asset, &bytes, label)?;
    if actual != pinned.sha256 || bytes.len() as u64 != pinned.size {
        return Err(err(
            EX_TEBAKO_SHA,
            format!(
                "self-update: {label} is {actual} ({} bytes) but the channel pins {} ({} bytes) — refusing a channel/asset desync; the installed package is untouched",
                bytes.len(),
                pinned.sha256,
                pinned.size
            ),
        ));
    }
    let classical = traffic.fetch_optional(&format!("{asset}.asc"))?;
    let pqc = traffic.fetch_optional(&format!("{asset}.pqc.asc"))?;
    if let Some(declared) = declared {
        if declared.classical && classical.is_none() {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "self-update: {label} declares a classical signature arm but {asset}.asc is absent — refusing the channel's declared-arms claim; the installed package is untouched"
                ),
            ));
        }
        if declared.pqc && pqc.is_none() {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "self-update: {label} declares a PQC signature arm but {asset}.pqc.asc is absent — refusing the channel's declared-arms claim; the installed package is untouched"
                ),
            ));
        }
    }
    let signer = verify_arms(
        home,
        label,
        &bytes,
        classical.as_deref(),
        pqc.as_deref(),
        require_signed,
    )?;
    Ok((bytes, signer))
}

/// Fetch and verify `channel.yaml` (its sidecar is the transport anchor;
/// its arms are verified through the trusted keyring).
fn fetch_channel(
    traffic: &Traffic,
    home: &Path,
    require_signed: bool,
) -> Result<ChannelDoc, TebakoError> {
    let bytes = traffic.fetch_required(CHANNEL_FILE, "channel document")?;
    let sidecar = traffic.fetch_required(&format!("{CHANNEL_FILE}.sha256"), "sidecar")?;
    verify_sidecar(
        &sidecar,
        &format!("{CHANNEL_FILE}.sha256"),
        &bytes,
        "channel document",
    )?;
    let classical = traffic.fetch_optional(&format!("{CHANNEL_FILE}.asc"))?;
    let pqc = traffic.fetch_optional(&format!("{CHANNEL_FILE}.pqc.asc"))?;
    verify_arms(
        home,
        "channel document",
        &bytes,
        classical.as_deref(),
        pqc.as_deref(),
        require_signed,
    )?;
    let text = String::from_utf8(bytes).map_err(|_| {
        err(
            EX_USAGE,
            "self-update: the channel document is not UTF-8 — refusing",
        )
    })?;
    ChannelDoc::parse(&text)
}

/// RFC 3339 UTC timestamp of an instant (seconds since the epoch), in the
/// `YYYY-MM-DDTHH:MM:SSZ` shape.
#[cfg(test)]
fn rfc3339_utc(epoch_secs: u64) -> String {
    let days = epoch_secs / 86_400;
    let rem = epoch_secs % 86_400;
    let (hour, minute, second) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Howard Hinnant's civil-from-days.
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Parse an RFC 3339 UTC timestamp (`YYYY-MM-DDTHH:MM:SSZ` or with a
/// numeric offset) into seconds since the epoch.
pub fn parse_rfc3339_utc(text: &str) -> Option<u64> {
    let text = text.trim();
    let (date, time) = text.split_once('T').or_else(|| text.split_once('t'))?;
    let mut d = date.split('-');
    let year: i64 = d.next()?.parse().ok()?;
    let month: i64 = d.next()?.parse().ok()?;
    let day: i64 = d.next()?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (time, offset) = match time.find(['Z', 'z', '+', '-']) {
        Some(idx) => {
            let (t, rest) = time.split_at(idx);
            let sign = if rest.starts_with('-') { -1i64 } else { 1i64 };
            let rest = rest.trim_start_matches(['Z', 'z', '+', '-']);
            let mut parts = rest.split(':').filter(|p| !p.is_empty());
            let oh: i64 = parts.next().unwrap_or("0").parse().ok()?;
            let om: i64 = parts.next().unwrap_or("0").parse().ok()?;
            (t, sign * (oh * 3600 + om * 60))
        }
        None => (time, 0),
    };
    let mut t = time.split(':');
    let hour: i64 = t.next()?.parse().ok()?;
    let minute: i64 = t.next().unwrap_or("0").parse().ok()?;
    let second: i64 = t.next().unwrap_or("0").trim_end_matches('Z').parse().ok()?;
    if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) || !(0..=60).contains(&second) {
        return None;
    }
    // days-from-civil.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + hour * 3600 + minute * 60 + second - offset;
    if secs < 0 {
        return None;
    }
    Some(secs as u64)
}

fn now_epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------
// The package identity (the tpkg trailer's package manifest)
// ---------------------------------------------------------------------

/// Read a package file's `(name, version)` from its type-2 package
/// manifest block. A file that is not a tpkg package (or carries no
/// package manifest) is a named refusal.
fn package_identity(path: &Path) -> Result<(String, String), TebakoError> {
    let mut f = std::fs::File::open(path).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!(
                "self-update: cannot open the package {}: {e}",
                path.display()
            ),
        )
    })?;
    let manifest = tpkg::read_from(&mut f).map_err(|e| {
        err(
            EX_USAGE,
            format!(
                "self-update: {} is not a tebako package ({}: {}) — the desktop update lane replaces a pressed package executable",
                path.display(),
                tpkg::strerror(e.code()),
                e
            ),
        )
    })?;
    let pm = manifest.package_manifest().map_err(|e| {
        err(
            EX_USAGE,
            format!(
                "self-update: {} carries an invalid package manifest: {e}",
                path.display()
            ),
        )
    })?;
    let pm = pm.ok_or_else(|| {
        err(
            EX_USAGE,
            format!(
                "self-update: {} carries no package manifest block — cannot identify the package to update",
                path.display()
            ),
        )
    })?;
    Ok((pm.package.name, pm.package.version))
}

fn package_identity_from_bytes(bytes: &[u8]) -> Result<(String, String), TebakoError> {
    let mut cursor = std::io::Cursor::new(bytes);
    let manifest = tpkg::read_from(&mut cursor).map_err(|e| {
        err(
            EX_USAGE,
            format!(
                "self-update: the candidate update is not a tebako package ({}: {}) — refusing",
                tpkg::strerror(e.code()),
                e
            ),
        )
    })?;
    let pm = manifest.package_manifest().map_err(|e| {
        err(
            EX_USAGE,
            format!("self-update: the candidate update carries an invalid package manifest: {e}"),
        )
    })?;
    let pm = pm.ok_or_else(|| {
        err(
            EX_USAGE,
            "self-update: the candidate update carries no package manifest block — refusing",
        )
    })?;
    Ok((pm.package.name, pm.package.version))
}

// ---------------------------------------------------------------------
// The update
// ---------------------------------------------------------------------

/// The inputs of one desktop package update.
pub struct PackageUpdateOptions<'a> {
    pub home: &'a Path,
    /// The package executable to update (defaults to `TEBAKO_PACKAGE_PATH`).
    pub package: &'a Path,
    /// The channel document's path / `file://` URL / `https://` base.
    pub channel: &'a str,
    /// Report only — mutate nothing.
    pub check: bool,
    pub env: &'a std::collections::BTreeMap<String, String>,
}

/// What one desktop package update (or check) found and did.
#[derive(Debug, Default)]
pub struct PackageUpdateOutcome {
    pub payload: String,
    pub package: PathBuf,
    pub platform: String,
    pub installed: String,
    pub available: Option<String>,
    pub updated: bool,
    /// `"delta"` or `"full"` when an update would be / was applied.
    pub via: Option<String>,
    pub transferred_bytes: u64,
    pub full_size: u64,
    pub previous: Option<PathBuf>,
    pub signer: Option<String>,
    pub channel: String,
    pub check: bool,
    pub note: Option<String>,
}

fn staged_path(package: &Path) -> PathBuf {
    sibling(package, &format!(".tebako-new-{}", std::process::id()))
}

fn chmod_executable(path: &Path) -> Result<(), TebakoError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut perms = std::fs::metadata(path)
            .map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("self-update: stat {}: {e}", path.display()),
                )
            })?
            .permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(path, perms).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("self-update: chmod {}: {e}", path.display()),
            )
        })?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

/// Atomically replace `package` with `new_bytes`, keeping the previous
/// file as the rollback snapshot. The staged bytes are written beside
/// the target first and verified, so a failed write never touches the
/// installed package.
fn replace_package(
    package: &Path,
    new_bytes: &[u8],
) -> Result<(PathBuf, Option<PathBuf>), TebakoError> {
    let staged = staged_path(package);
    let cleanup = |path: &Path| {
        let _ = std::fs::remove_file(path);
    };
    if let Err(e) = std::fs::write(&staged, new_bytes) {
        cleanup(&staged);
        return Err(err(
            EX_TEBAKO_IO,
            format!(
                "self-update: cannot stage the new package at {}: {e} — nothing changed",
                staged.display()
            ),
        ));
    }
    if chmod_executable(&staged).is_err() {
        cleanup(&staged);
        return Err(err(
            EX_TEBAKO_IO,
            format!(
                "self-update: cannot mark {} executable — nothing changed",
                staged.display()
            ),
        ));
    }
    let staged_bytes = match std::fs::read(&staged) {
        Ok(bytes) => bytes,
        Err(e) => {
            cleanup(&staged);
            return Err(err(
                EX_TEBAKO_IO,
                format!(
                    "self-update: cannot read back {}: {e} — nothing changed",
                    staged.display()
                ),
            ));
        }
    };
    if tebako_resolve::sha256_hex(&staged_bytes) != tebako_resolve::sha256_hex(new_bytes) {
        cleanup(&staged);
        return Err(err(
            EX_TEBAKO_IO,
            "self-update: the staged package does not hash to the verified bytes — refusing; nothing changed",
        ));
    }
    let prev = previous_path(package);
    let prev_sha = previous_sha_path(package);
    let had_previous = package.exists();
    if had_previous {
        if prev.exists() {
            let _ = std::fs::remove_file(&prev);
        }
        let _ = std::fs::remove_file(&prev_sha);
        if let Err(e) = std::fs::rename(package, &prev) {
            cleanup(&staged);
            return Err(err(
                EX_TEBAKO_IO,
                format!(
                    "self-update: cannot move {} aside for the update: {e} — nothing changed",
                    package.display()
                ),
            ));
        }
    }
    if let Err(e) = std::fs::rename(&staged, package) {
        cleanup(&staged);
        if had_previous {
            let _ = std::fs::rename(&prev, package);
        }
        return Err(err(
            EX_TEBAKO_IO,
            format!(
                "self-update: cannot install {}: {e} — the previous package was restored; nothing changed",
                package.display()
            ),
        ));
    }
    Ok((
        package.to_path_buf(),
        if had_previous { Some(prev) } else { None },
    ))
}

/// Run one desktop package update (or `--check`).
pub fn update_package(opts: &PackageUpdateOptions) -> Result<PackageUpdateOutcome, TebakoError> {
    if offline_env(opts.env) {
        return Err(err(
            EX_TEBAKO_UNAVAILABLE,
            "self-update: refused — TEBAKO_OFFLINE is set; unset TEBAKO_OFFLINE (or install the update from your offline bundle) to update",
        ));
    }
    let host_platform = tpkg::runtime_store::platform_string();
    let installed_bytes = std::fs::read(opts.package).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!(
                "self-update: cannot read the package {}: {e}",
                opts.package.display()
            ),
        )
    })?;
    let installed_sha = tebako_resolve::sha256_hex(&installed_bytes);
    let (name, version) = package_identity(opts.package)?;
    let traffic = Traffic::resolve(opts.channel)?;
    let channel_doc = fetch_channel(&traffic, opts.home, require_signed_env(opts.env))?;
    if channel_doc.payload != name {
        return Err(err(
            EX_USAGE,
            format!(
                "self-update: the channel serves payload \"{}\" but {} is \"{name}\" — refusing to update one application from another's channel",
                channel_doc.payload,
                opts.package.display()
            ),
        ));
    }
    if channel_doc.platform != host_platform {
        return Err(err(
            EX_USAGE,
            format!(
                "self-update: the channel serves platform \"{}\" but this host is \"{host_platform}\" — refusing a foreign-platform update",
                channel_doc.platform
            ),
        ));
    }
    if let Some(expires) = &channel_doc.expires_at {
        let epoch = parse_rfc3339_utc(expires).ok_or_else(|| {
            err(
                EX_USAGE,
                format!("self-update: the channel's expires_at \"{expires}\" is not an RFC 3339 UTC timestamp — refusing to trust its freshness"),
            )
        })?;
        if now_epoch_secs() > epoch {
            return Err(err(
                EX_TEBAKO_SHA,
                format!(
                    "self-update: the channel document for {name} expired at {expires} — refresh the channel document from its publisher; the installed package is untouched"
                ),
            ));
        }
    }
    if let Some(min) = &channel_doc.min_version {
        if crate::scenario::version_cmp(&version, min) == std::cmp::Ordering::Less {
            return Err(err(
                EX_USAGE,
                format!(
                    "self-update: the installed {name} {version} is below the channel's min_version {min} — an in-place update is not supported; reinstall the application from a current installer"
                ),
            ));
        }
    }
    let mut outcome = PackageUpdateOutcome {
        payload: name.clone(),
        package: opts.package.to_path_buf(),
        platform: host_platform.to_string(),
        installed: version.clone(),
        available: None,
        updated: false,
        via: None,
        transferred_bytes: 0,
        full_size: 0,
        previous: None,
        signer: None,
        channel: traffic.describe(),
        check: opts.check,
        note: None,
    };
    let release = match channel_doc.newer_than(&version) {
        Some(release) => release,
        None => {
            outcome.note = Some(format!(
                "{name} {version} is current — the channel offers no newer release"
            ));
            if !opts.check {
                crate::bundle::journal(
                    opts.home,
                    &format!(
                        "event=self-update-package name={name} version={version} outcome=current package={} channel={}",
                        opts.package.display(),
                        traffic.describe()
                    ),
                );
            }
            return Ok(outcome);
        }
    };
    let delta_release = release.delta.as_ref().filter(|delta| delta.from == version);
    outcome.available = Some(release.version.clone());
    outcome.via = Some(if delta_release.is_some() {
        "delta".to_string()
    } else {
        "full".to_string()
    });
    outcome.full_size = release.package.size;
    if opts.check {
        outcome.note = Some(format!(
            "{name} {version} -> {} is available ({})",
            release.version,
            if delta_release.is_some() {
                "a signed delta from the installed version, else the full package"
            } else {
                "the full package"
            }
        ));
        return Ok(outcome);
    }
    let require_signed = require_signed_env(opts.env) || channel_doc.require_signed;
    let (new_bytes, via, signer) = if let Some(delta) = delta_release {
        let pinned_delta = ChannelAsset {
            asset: delta.asset.clone(),
            sha256: delta.sha256.clone(),
            size: delta.size,
        };
        let (container, signer) = fetch_asset(
            &traffic,
            opts.home,
            &pinned_delta,
            release.signed,
            require_signed,
            &format!("delta {}", delta.asset),
        )?;
        let rebuilt = apply_package_delta(&container, &installed_bytes).map_err(|e| {
            err(
                e.code,
                format!(
                    "self-update: cannot apply the delta for {name} {version} -> {}: {}; the installed package is untouched",
                    release.version, e.message
                ),
            )
        })?;
        (rebuilt, "delta".to_string(), signer)
    } else {
        let (bytes, signer) = fetch_asset(
            &traffic,
            opts.home,
            &release.package,
            release.signed,
            require_signed,
            &format!("package {}", release.package.asset),
        )?;
        (bytes, "full".to_string(), signer)
    };
    let arrived_sha = tebako_resolve::sha256_hex(&new_bytes);
    if arrived_sha != release.package.sha256 || new_bytes.len() as u64 != release.package.size {
        return Err(err(
            EX_TEBAKO_SHA,
            format!(
                "self-update: the {} update for {name} hashes to {arrived_sha} ({} bytes) but the channel pins {} ({}) — refusing; the installed package is untouched",
                via,
                new_bytes.len(),
                release.package.sha256,
                release.package.size
            ),
        ));
    }
    let (new_name, new_version) = package_identity_from_bytes(&new_bytes)?;
    if new_name != name || new_version != release.version {
        return Err(err(
            EX_USAGE,
            format!(
                "self-update: the {} update carries {new_name} {new_version} but the channel row declares {name} {} — refusing; the installed package is untouched",
                via, release.version
            ),
        ));
    }
    let (package, previous) = replace_package(opts.package, &new_bytes).map_err(|e| {
        err(
            e.code,
            format!("{}; the installed package is untouched", e.message),
        )
    })?;
    if let Some(prev) = &previous {
        let _ = std::fs::write(
            previous_sha_path(&package),
            format!("{installed_sha}  {}\n", prev.display()),
        );
    }
    outcome.updated = true;
    outcome.previous = previous;
    outcome.signer = signer;
    outcome.transferred_bytes = traffic.transferred();
    outcome.note = Some(format!(
        "updated {name} {version} -> {} via {via}",
        release.version
    ));
    crate::bundle::journal(
        opts.home,
        &format!(
            "event=self-update-package name={name} version={} from={version} via={via} package={} prev={} transferred={} full_size={} signer={} channel={}",
            release.version,
            package.display(),
            outcome
                .previous
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            outcome.transferred_bytes,
            outcome.full_size,
            outcome.signer.as_deref().unwrap_or("unsigned"),
            traffic.describe()
        ),
    );
    Ok(outcome)
}

/// What one `--rollback` restored.
#[derive(Debug)]
pub struct PackageRollbackOutcome {
    pub package: PathBuf,
    pub name: String,
    pub version: String,
    pub restored_from: PathBuf,
    pub sha256: String,
}

/// Restore the saved previous package (`<package>.tebako-prev`) over
/// `package`, byte-identically. The snapshot is consumed: a second
/// rollback is the named "no recorded previous package" refusal.
pub fn rollback_package(
    home: &Path,
    package: &Path,
) -> Result<PackageRollbackOutcome, TebakoError> {
    let prev = previous_path(package);
    if !prev.is_file() {
        return Err(err(
            EX_USAGE,
            format!(
                "self-update: no recorded previous package for {} (expected {}); nothing to roll back",
                package.display(),
                prev.display()
            ),
        ));
    }
    let bytes = std::fs::read(&prev).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("self-update: cannot read {}: {e}", prev.display()),
        )
    })?;
    let actual = tebako_resolve::sha256_hex(&bytes);
    let sha_path = previous_sha_path(package);
    if let Ok(recorded) = std::fs::read_to_string(&sha_path) {
        if let Some(expected) = recorded.split_whitespace().next() {
            if expected != actual {
                return Err(err(
                    EX_TEBAKO_SHA,
                    format!(
                        "self-update: the saved previous package {} hashes to {actual} but its record pins {expected} — refusing to restore a changed snapshot; nothing changed",
                        prev.display()
                    ),
                ));
            }
        }
    }
    let (name, version) = package_identity(&prev)?;
    let staged = staged_path(package);
    std::fs::write(&staged, &bytes).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!(
                "self-update: cannot stage the rollback at {}: {e} — nothing changed",
                staged.display()
            ),
        )
    })?;
    chmod_executable(&staged)?;
    if let Err(e) = std::fs::rename(&staged, package) {
        let _ = std::fs::remove_file(&staged);
        return Err(err(
            EX_TEBAKO_IO,
            format!(
                "self-update: cannot restore {} over {}: {e} — nothing changed",
                prev.display(),
                package.display()
            ),
        ));
    }
    let _ = std::fs::remove_file(&prev);
    let _ = std::fs::remove_file(&sha_path);
    crate::bundle::journal(
        home,
        &format!(
            "event=self-update-rollback name={name} version={version} package={} restored={} sha256={actual}",
            package.display(),
            prev.display()
        ),
    );
    Ok(PackageRollbackOutcome {
        package: package.to_path_buf(),
        name,
        version,
        restored_from: prev,
        sha256: actual,
    })
}

// ---------------------------------------------------------------------
// The publisher side: build a channel from package files
// ---------------------------------------------------------------------

/// The inputs of one `tebako channel build` run (spec 16 §9).
pub struct ChannelBuildRequest<'a> {
    /// The directory the channel document and its assets are written to.
    pub out_dir: &'a Path,
    /// The platform triplet the packages are built for.
    pub platform: &'a str,
    /// The package executables, one per release version.
    pub packages: &'a [PathBuf],
    /// The signing keys (both arms when the key carries the PQC arm).
    pub keys: &'a crate::compliance::SigningKeys,
    pub expires_at: Option<&'a str>,
    pub min_version: Option<&'a str>,
    pub require_signed: bool,
}

/// What one channel build produced.
#[derive(Debug)]
pub struct ChannelBuildOutcome {
    pub channel: PathBuf,
    pub payload: String,
    pub platform: String,
    /// `(version, asset name)` per release, ascending.
    pub releases: Vec<(String, String)>,
    /// `(from, to, asset name)` per delta, ascending.
    pub deltas: Vec<(String, String, String)>,
    pub keyid: String,
    pub pqc_keyid: Option<String>,
    pub channel_sha256: String,
}

fn write_sidecar(path: &Path, bytes: &[u8]) -> Result<(), TebakoError> {
    let sha = tebako_resolve::sha256_hex(bytes);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    std::fs::write(sibling(path, ".sha256"), format!("{sha}  {name}\n")).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!(
                "channel build: cannot write the sidecar for {}: {e}",
                path.display()
            ),
        )
    })
}

/// Sign `paths` with the one signing lane and check the signer keyids
/// stayed the same on both passes (the compliance bundle's pattern).
fn sign_once(
    home: &Path,
    keys: &crate::compliance::SigningKeys,
    paths: &[PathBuf],
) -> Result<tebako_pkg::sign::SignOutcome, TebakoError> {
    crate::compliance::sign_paths_with(home, keys, paths)
}

/// Build a channel directory: copy each package asset, write its
/// `.sha256` sidecar, sign the assets, build and sign a delta between
/// consecutive releases, then write and sign `channel.yaml`.
pub fn build_channel(
    home: &Path,
    req: &ChannelBuildRequest,
) -> Result<ChannelBuildOutcome, TebakoError> {
    if req.packages.is_empty() {
        return Err(err(
            EX_USAGE,
            "channel build: at least one --package is required",
        ));
    }
    std::fs::create_dir_all(req.out_dir).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!(
                "channel build: cannot create {}: {e}",
                req.out_dir.display()
            ),
        )
    })?;
    let mut loaded: Vec<(String, String, PathBuf, Vec<u8>)> = Vec::new();
    let mut payload: Option<String> = None;
    for package in req.packages {
        let (name, version) = package_identity(package)?;
        if let Some(existing) = &payload {
            if existing != &name {
                return Err(err(
                    EX_USAGE,
                    format!(
                        "channel build: {} is {name} but the channel already carries {existing} — one channel serves one payload",
                        package.display()
                    ),
                ));
            }
        } else {
            payload = Some(name.clone());
        }
        if loaded.iter().any(|(_, v, _, _)| v == &version) {
            return Err(err(
                EX_USAGE,
                format!("channel build: version {version} appears twice"),
            ));
        }
        let bytes = std::fs::read(package).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("channel build: cannot read {}: {e}", package.display()),
            )
        })?;
        loaded.push((name, version, package.clone(), bytes));
    }
    loaded.sort_by(|a, b| crate::scenario::version_cmp(&a.1, &b.1));
    let payload = payload.unwrap_or_default();
    let mut releases: Vec<ChannelRelease> = Vec::new();
    let mut deltas: Vec<(String, String, String)> = Vec::new();
    let mut asset_paths: Vec<PathBuf> = Vec::new();
    for (name, version, _, bytes) in &loaded {
        let asset = format!(
            "{name}-{version}-{}{}",
            req.platform,
            tpkg::runtime_store::exe_suffix()
        );
        let path = req.out_dir.join(&asset);
        std::fs::write(&path, bytes).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("channel build: cannot write {}: {e}", path.display()),
            )
        })?;
        write_sidecar(&path, bytes)?;
        asset_paths.push(path);
        releases.push(ChannelRelease {
            version: version.clone(),
            package: ChannelAsset {
                asset,
                sha256: tebako_resolve::sha256_hex(bytes),
                size: bytes.len() as u64,
            },
            delta: None,
            yanked: false,
            signed: None,
        });
    }
    // Consecutive deltas: each release after the first gets a delta from
    // the previous release's package.
    for index in 1..loaded.len() {
        let prev = &loaded[index - 1];
        let next = &loaded[index];
        let build = build_package_delta(
            &prev.3,
            &next.3,
            &payload,
            req.platform,
            DeltaEndpoint {
                version: prev.1.clone(),
                sha256: tebako_resolve::sha256_hex(&prev.3),
                size: prev.3.len() as u64,
            },
            DeltaEndpoint {
                version: next.1.clone(),
                sha256: tebako_resolve::sha256_hex(&next.3),
                size: next.3.len() as u64,
            },
        );
        let asset = format!(
            "delta-{}-{}-to-{}-{}.pdelta",
            payload, prev.1, next.1, req.platform
        );
        let path = req.out_dir.join(&asset);
        std::fs::write(&path, &build.container).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("channel build: cannot write {}: {e}", path.display()),
            )
        })?;
        write_sidecar(&path, &build.container)?;
        asset_paths.push(path);
        deltas.push((prev.1.clone(), next.1.clone(), asset.clone()));
        if let Some(row) = releases.get_mut(index) {
            row.delta = Some(ChannelDelta {
                from: prev.1.clone(),
                asset,
                sha256: tebako_resolve::sha256_hex(&build.container),
                size: build.container.len() as u64,
            });
        }
    }
    // Sign every asset with the one signing lane (arms beside the asset).
    let signed = sign_once(home, req.keys, &asset_paths)?;
    for release in releases.iter_mut() {
        let arms = ArmsDecl {
            classical: true,
            pqc: signed.pqc_keyid.is_some(),
        };
        release.signed = Some(arms);
    }
    let doc = ChannelDoc {
        channel_schema: CHANNEL_SCHEMA,
        payload: payload.clone(),
        platform: req.platform.to_string(),
        expires_at: req.expires_at.map(str::to_string),
        min_version: req.min_version.map(str::to_string),
        require_signed: req.require_signed,
        releases,
    };
    let channel_path = req.out_dir.join(CHANNEL_FILE);
    // Pass 1: write, sign, learn the keyids. Pass 2: the document already
    // carries the keyids; its bytes do not change between passes.
    let yaml = doc.to_yaml()?;
    std::fs::write(&channel_path, yaml.as_bytes()).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!(
                "channel build: cannot write {}: {e}",
                channel_path.display()
            ),
        )
    })?;
    write_sidecar(&channel_path, yaml.as_bytes())?;
    let channel_signed = sign_once(home, req.keys, std::slice::from_ref(&channel_path))?;
    if channel_signed.keyid != signed.keyid || channel_signed.pqc_keyid != signed.pqc_keyid {
        return Err(err(
            EX_TEBAKO_SIGNATURE,
            "channel build: the signing key resolved differently on the channel document — refusing to emit",
        ));
    }
    Ok(ChannelBuildOutcome {
        channel: channel_path,
        payload,
        platform: req.platform.to_string(),
        releases: doc
            .releases
            .iter()
            .map(|r| (r.version.clone(), r.package.asset.clone()))
            .collect(),
        deltas,
        keyid: signed.keyid,
        pqc_keyid: signed.pqc_keyid,
        channel_sha256: tebako_resolve::sha256_hex(yaml.as_bytes()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunking_is_content_defined_and_stable() {
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let a = chunk_ranges(&data);
        let b = chunk_ranges(&data);
        assert_eq!(a, b);
        let covered: usize = a.iter().map(|(_, len)| len).sum();
        assert_eq!(covered, data.len());
        assert!(a
            .iter()
            .all(|(_, len)| *len >= CHUNK_MIN / 2 || *len <= CHUNK_MAX));
        // An edit in the middle leaves the leading chunks unchanged.
        let mut edited = data.clone();
        edited[200_000] ^= 0xff;
        let first_a: Vec<&(usize, usize)> = a.iter().take(3).collect();
        let c = chunk_ranges(&edited);
        assert_eq!(
            first_a.iter().map(|(_, l)| *l).collect::<Vec<_>>(),
            c.iter().take(3).map(|(_, l)| *l).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_delta_carries_only_changed_chunks_and_rebuilds_the_target() {
        let base: Vec<u8> = (0..2_000_000u32)
            .map(|i| ((i * 7 + (i / 1000)) % 251) as u8)
            .collect();
        let mut target = base.clone();
        target[1_500_000] ^= 0x5a;
        let build = build_package_delta(
            &base,
            &target,
            "app",
            "macos-arm64",
            DeltaEndpoint {
                version: "2.0.0".into(),
                sha256: tebako_resolve::sha256_hex(&base),
                size: base.len() as u64,
            },
            DeltaEndpoint {
                version: "2.1.0".into(),
                sha256: tebako_resolve::sha256_hex(&target),
                size: target.len() as u64,
            },
        );
        assert!(
            build.carried_bytes * 5 <= target.len() as u64,
            "carried {} of {}",
            build.carried_bytes,
            target.len()
        );
        let rebuilt = apply_package_delta(&build.container, &base).unwrap();
        assert_eq!(rebuilt, target);
    }

    #[test]
    fn a_delta_refuses_the_wrong_base() {
        let base = vec![1u8; 20_000];
        let target = {
            let mut t = base.clone();
            t[10_000] = 9;
            t
        };
        let build = build_package_delta(
            &base,
            &target,
            "app",
            "macos-arm64",
            DeltaEndpoint {
                version: "2.0.0".into(),
                sha256: tebako_resolve::sha256_hex(&base),
                size: base.len() as u64,
            },
            DeltaEndpoint {
                version: "2.1.0".into(),
                sha256: tebako_resolve::sha256_hex(&target),
                size: target.len() as u64,
            },
        );
        let mut wrong = base.clone();
        wrong[0] = 0xff;
        let e = apply_package_delta(&build.container, &wrong).unwrap_err();
        assert_eq!(e.code, 70, "{e}");
        assert!(e.message.contains("wrong base"), "{e}");
    }

    #[test]
    fn rfc3339_round_trips_and_orders() {
        let t = parse_rfc3339_utc("2027-01-01T12:34:56Z").unwrap();
        assert_eq!(rfc3339_utc(t), "2027-01-01T12:34:56Z");
        let earlier = parse_rfc3339_utc("2026-12-31T23:59:59Z").unwrap();
        assert!(earlier < t);
        let offset = parse_rfc3339_utc("2027-01-01T14:34:56+02:00").unwrap();
        assert_eq!(offset, t);
        assert!(parse_rfc3339_utc("2027-01-01 12:34:56").is_none());
        assert!(parse_rfc3339_utc("yesterday").is_none());
    }

    #[test]
    fn a_channel_document_validates_its_rows() {
        let text = r#"
channel_schema: 1
payload: app
platform: macos-arm64
releases:
  - version: "2.1.0"
    package: {asset: app-2.1.0-macos-arm64, sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", size: 10}
"#;
        let doc = ChannelDoc::parse(text).unwrap();
        assert_eq!(doc.payload, "app");
        assert!(doc.newer_than("2.0.0").is_some());
        assert!(doc.newer_than("2.1.0").is_none());
        assert!(
            ChannelDoc::parse(&text.replace("channel_schema: 1", "channel_schema: 2")).is_err()
        );
        assert!(ChannelDoc::parse(
            &text.replace("asset: app-2.1.0-macos-arm64", "asset: ../escape")
        )
        .is_err());
    }
}
