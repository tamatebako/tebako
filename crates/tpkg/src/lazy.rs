//! The lazy-mount models and the LAZY_SEEDING store record (spec 39
//! §3/§4): the per-block-group digest sidecar (`<image>.blksum.json`),
//! the seed descriptor (`<image>.lazy.json`), and the block-directory
//! grammar (`<image>.blocks/<NNNNNN>.blk`) inside a runtime store entry.
//!
//! Both documents are MACHINE JSON (the workspace's own `tebako-json`,
//! no serde — the runtime_store.rs convention); both are versioned by
//! `schema_version` and cross-checked against
//! `schema/tpkg-blksum-v1.schema.json` and
//! `schema/tpkg-lazy-seed-v1.schema.json` (tests/lazy.rs keeps the
//! models and the schemas MECE).
//!
//! The trust chain (spec 39 §3) in one paragraph: the publisher authors
//! the blksum sidecar in the same invocation that stages the image; the
//! release row pins the sidecar's sha256; the loader verifies the
//! sidecar against that pin BEFORE the first range read, writes the
//! seed descriptor (tmp+rename under the entry's flock — the flock is
//! the CALLER's, spec 05 §4) instead of the image download, and every
//! fetched group verifies against `groups[i]` before it enters the
//! block cache. The seal pass (spec 39 §5, the driver's) re-verifies
//! the whole-image sha256 over the assembled groups.
//!
//! This module is pure fs + tebako-json: no network, no unsafe. The
//! byte source that consumes these models lives in `tfs`
//! (`source_remote.rs`, the `backend-remote` feature).

use std::path::{Path, PathBuf};

/// The locked fetch unit: 4 MiB of IMAGE bytes (spec 39 §11.3). The
/// final group is short. Tunable only by a measured follow-up — never
/// by config.
pub const LAZY_GROUP_SIZE: u64 = 4 * 1024 * 1024;

/// `schema_version` of both v1 documents.
pub const LAZY_SCHEMA_VERSION: u64 = 1;

/// Whether THIS host's boot tier can mount a LAZY_SEEDING env image.
///
/// The POSIX tiers read the image through the lazy byte source, so a
/// seeded entry boots with no image file. The windows tier materializes
/// a host tree from the image FILE (spec 17 §7) — a seeded entry has
/// none until a seal commits — so a lazy fetch there breaks the first
/// run (tebako#853). Every fetch planner consults this before choosing
/// the lazy wire; the store policy (`runtime_lazy`) stays the user's
/// opt-in, and an opt-in on a host that cannot read the seeded layout
/// takes the LOUD eager fallback (`windows-materialize-tier`).
pub const fn host_boot_reads_lazy() -> bool {
    !cfg!(windows)
}

// ---------------------------------------------------------------------
// errors (spec 39 §6's exit classes — named, never silent)
// ---------------------------------------------------------------------

/// The lazy path's named errors. `exit_code()` is the spec 39 §6
/// class; `Display` leads with the error's NAME (spec 00 invariant 9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LazyError {
    /// The seed descriptor failed validation at open (spec 39 §4) —
    /// exit 65.
    LazyDescriptorInvalid(String),
    /// The blksum sidecar failed validation (spec 39 §6's
    /// "lazy config malformed" row) — exit 65.
    BlksumInvalid(String),
    /// A digest mismatch: the sidecar against its pin, a group against
    /// its sidecar digest (2nd fetch), the whole image at seal
    /// (spec 39 §3/§6) — exit 70.
    Sha256Mismatch(String),
    /// A fetch/mount-open failure or offline miss (spec 39 §6) —
    /// exit 69.
    LazyUnavailable(String),
    /// Store IO (lock, block write, assemble, rename) — exit 74.
    LazyStoreIo(String),
}

impl LazyError {
    /// The spec 39 §6 exit class (65 usage / 69 unavailable /
    /// 70 integrity / 74 IO — the 65–79 space stands, never extended).
    pub fn exit_code(&self) -> i32 {
        match self {
            LazyError::LazyDescriptorInvalid(_) | LazyError::BlksumInvalid(_) => 65,
            LazyError::LazyUnavailable(_) => 69,
            LazyError::Sha256Mismatch(_) => 70,
            LazyError::LazyStoreIo(_) => 74,
        }
    }
}

impl std::fmt::Display for LazyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LazyError::LazyDescriptorInvalid(why) => write!(f, "LazyDescriptorInvalid: {why}"),
            LazyError::BlksumInvalid(why) => write!(f, "BlksumInvalid: {why}"),
            LazyError::Sha256Mismatch(why) => write!(f, "Sha256Mismatch: {why}"),
            LazyError::LazyUnavailable(why) => write!(f, "LazyUnavailable: {why}"),
            LazyError::LazyStoreIo(why) => write!(f, "LazyStoreIo: {why}"),
        }
    }
}

impl std::error::Error for LazyError {}

// ---------------------------------------------------------------------
// shared validation helpers
// ---------------------------------------------------------------------

/// A sha256 hex spelling: exactly 64 lowercase hex characters.
fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Lowercase hex of raw bytes.
fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// The sha256 hex of `bytes` (the one anchor vocabulary — spec 39
/// §11.9: sha256 everywhere; BLAKE3 stays image-internal).
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    hex_lower(&sha2::Sha256::digest(bytes))
}

/// What one blksum-sidecar derivation produced (spec 39 §3): where the
/// sidecar landed, the asset name a shard declares, the sidecar's own
/// sha256 (the value a registry row pins), and the geometry that proves
/// the derivation covered the image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sidecar {
    pub path: std::path::PathBuf,
    pub filename: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub group_count: u64,
}

/// The sidecar's conventional name: `<image>.blksum.json`, beside the
/// image it describes (spec 39 §3).
pub fn sidecar_name(image_name: &str) -> String {
    format!("{image_name}.blksum.json")
}

/// Derive the sidecar from `image`'s OWN bytes and write it (to `out`
/// when given, else beside the image). A 0-byte file has no blksum and is
/// refused by name — the same refusal `tebako publish` applies to a
/// 0-byte payload.
///
/// This is the ONE emitter: `tebako blksum`, `tfs blksum` and
/// `tebako publish` all reach `Blksum::from_image_bytes` through here, so
/// a factory cannot produce a sidecar the loader would read differently.
pub fn write_sidecar(
    image: &std::path::Path,
    out: Option<&std::path::Path>,
) -> Result<Sidecar, LazyError> {
    let bytes = std::fs::read(image)
        .map_err(|e| LazyError::LazyStoreIo(format!("cannot read {}: {e}", image.display())))?;
    if bytes.is_empty() {
        return Err(LazyError::BlksumInvalid(format!(
            "{} is empty — a 0-byte image has no blksum and is not a publishable .tfs",
            image.display()
        )));
    }
    let blksum = Blksum::from_image_bytes(&bytes);
    let rendered = blksum.render();
    let path = out.map(std::path::Path::to_path_buf).unwrap_or_else(|| {
        let name = image.file_name().unwrap_or_default().to_string_lossy();
        image.with_file_name(sidecar_name(&name))
    });
    let filename = path
        .file_name()
        .ok_or_else(|| {
            LazyError::LazyStoreIo(format!("the sidecar path {} names no file", path.display()))
        })?
        .to_string_lossy()
        .into_owned();
    std::fs::write(&path, rendered.as_bytes()).map_err(|e| {
        LazyError::LazyStoreIo(format!("cannot write the sidecar {}: {e}", path.display()))
    })?;
    Ok(Sidecar {
        path,
        filename,
        sha256: sha256_hex(rendered.as_bytes()),
        size_bytes: bytes.len() as u64,
        group_count: blksum.group_count(),
    })
}

/// The group count of a `size_bytes` image: ceil(size / group size).
pub fn group_count_for(size_bytes: u64) -> u64 {
    size_bytes.div_ceil(LAZY_GROUP_SIZE)
}

/// The `[offset, len)` image span of group `index` in a `size_bytes`
/// image; `None` out of range. The final group is short; a
/// `size_bytes` that is an exact multiple still ends ON a full group.
pub fn group_span(size_bytes: u64, index: u64) -> Option<(u64, u64)> {
    if size_bytes == 0 || index >= group_count_for(size_bytes) {
        return None;
    }
    let offset = index.checked_mul(LAZY_GROUP_SIZE)?;
    let len = LAZY_GROUP_SIZE.min(size_bytes - offset);
    Some((offset, len))
}

fn required_u64(
    obj: &tebako_json::Value,
    key: &str,
    bad: &impl Fn(String) -> LazyError,
) -> Result<u64, LazyError> {
    obj.find(key)
        .and_then(|v| v.as_u64())
        .ok_or_else(|| bad(format!("{key} is required (a non-negative integer)")))
}

fn required_sha256(
    obj: &tebako_json::Value,
    key: &str,
    bad: &impl Fn(String) -> LazyError,
) -> Result<String, LazyError> {
    let value = obj
        .find(key)
        .and_then(|v| v.as_string())
        .ok_or_else(|| bad(format!("{key} is required")))?;
    if !is_sha256_hex(&value) {
        return Err(bad(format!(
            "{key} must be 64 lowercase hex characters (a sha256)"
        )));
    }
    Ok(value)
}

/// The common head of both documents: schema_version == 1, the locked
/// 4 MiB group_size, size_bytes >= 1. Unknown keys are tolerated at
/// every level (the schemas' forward-compat rule — consumers ignore
/// keys they predate).
fn parse_common_head(
    text: &str,
    what: &str,
    bad: &impl Fn(String) -> LazyError,
) -> Result<(tebako_json::Value, u64), LazyError> {
    let parsed = tebako_json::parse(text).map_err(|e| bad(format!("{what} is not JSON: {e}")))?;
    if !matches!(parsed, tebako_json::Value::Object(_)) {
        return Err(bad(format!("{what} must be a JSON object")));
    }
    let version = required_u64(&parsed, "schema_version", bad)?;
    if version != LAZY_SCHEMA_VERSION {
        return Err(bad(format!(
            "schema_version {version} is not {LAZY_SCHEMA_VERSION} — a newer document is not a guess"
        )));
    }
    let group_size = required_u64(&parsed, "group_size", bad)?;
    if group_size != LAZY_GROUP_SIZE {
        return Err(bad(format!(
            "group_size {group_size} is not the locked {LAZY_GROUP_SIZE}"
        )));
    }
    let size_bytes = required_u64(&parsed, "size_bytes", bad)?;
    if size_bytes == 0 {
        return Err(bad("size_bytes must be at least 1".to_string()));
    }
    Ok((parsed, size_bytes))
}

// ---------------------------------------------------------------------
// the blksum sidecar (spec 39 §3) — one sha256 per 4 MiB group
// ---------------------------------------------------------------------

/// The parsed `<image>.blksum.json` sidecar: the whole-image sha256
/// (identical to the `.sha256` anchor's value — the seal pass's
/// mandatory second anchor) and one sha256 per 4 MiB group, in index
/// order. The fetch unit's trust at read: a range GET's bytes verify
/// against `groups[i]` BEFORE they enter the block cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blksum {
    /// The whole image's byte length (`group_count` derives —
    /// [`Blksum::group_count`] — and MUST equal `groups.len()`).
    pub size_bytes: u64,
    /// The whole-image sha256 (hex).
    pub sha256: String,
    /// One sha256 (hex) per group, in index order.
    pub groups: Vec<String>,
}

impl Blksum {
    /// The group count — always `groups.len()` on a validated sidecar.
    pub fn group_count(&self) -> u64 {
        self.groups.len() as u64
    }

    /// The `[offset, len)` image span of group `index`; `None` out of
    /// range (the final group is short).
    pub fn group_span(&self, index: u64) -> Option<(u64, u64)> {
        group_span(self.size_bytes, index)
    }

    /// Parse and validate a sidecar (schema/tpkg-blksum-v1.schema.json):
    /// every malformed class is the named [`LazyError::BlksumInvalid`],
    /// never a guess. Verification against the row's `image.blksum`
    /// sha256 pin is the CALLER's step, before the first range read
    /// (a mismatch is [`LazyError::Sha256Mismatch`]).
    pub fn parse(text: &str) -> Result<Blksum, LazyError> {
        let bad = |why: String| LazyError::BlksumInvalid(format!("the blksum sidecar: {why}"));
        let (parsed, size_bytes) = parse_common_head(text, "the blksum sidecar", &bad)?;
        let sha256 = required_sha256(&parsed, "sha256", &bad)?;
        let groups = match parsed.find("groups") {
            Some(tebako_json::Value::Array(items)) => {
                let mut groups = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    let digest = item
                        .as_string()
                        .ok_or_else(|| bad(format!("groups[{i}] must be a string")))?;
                    if !is_sha256_hex(&digest) {
                        return Err(bad(format!(
                            "groups[{i}] must be 64 lowercase hex characters (a sha256)"
                        )));
                    }
                    groups.push(digest);
                }
                groups
            }
            _ => return Err(bad("groups is required (an array of digests)".to_string())),
        };
        if groups.is_empty() {
            return Err(bad("groups must carry at least one digest".to_string()));
        }
        let want = group_count_for(size_bytes);
        if groups.len() as u64 != want {
            return Err(bad(format!(
                "size_bytes {size_bytes} implies {want} groups but {} digests are declared",
                groups.len()
            )));
        }
        Ok(Blksum {
            size_bytes,
            sha256,
            groups,
        })
    }

    /// The machine JSON form (keys in schema order).
    pub fn render(&self) -> String {
        let mut out = format!(
            "{{\"schema_version\":{LAZY_SCHEMA_VERSION},\"group_size\":{LAZY_GROUP_SIZE},\"size_bytes\":{},\"sha256\":\"{}\",\"groups\":[",
            self.size_bytes,
            tebako_json::escape(&self.sha256),
        );
        for (i, digest) in self.groups.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push('"');
            out.push_str(&tebako_json::escape(digest));
            out.push('"');
        }
        out.push_str("]}");
        out
    }

    /// Compute the sidecar of image bytes held in memory — the
    /// PUBLISHER side (spec 39 §3: `tebako publish` generates the
    /// sidecar in-process in the same invocation that stages the
    /// release bytes; a resolver NEVER derives one).
    pub fn from_image_bytes(bytes: &[u8]) -> Blksum {
        assert!(
            !bytes.is_empty(),
            "an empty image has no blksum (size_bytes >= 1)"
        );
        let size_bytes = bytes.len() as u64;
        let groups = (0..group_count_for(size_bytes))
            .map(|i| {
                let (offset, len) =
                    group_span(size_bytes, i).expect("an index below the group count spans");
                sha256_hex(&bytes[offset as usize..(offset + len) as usize])
            })
            .collect();
        Blksum {
            size_bytes,
            sha256: sha256_hex(bytes),
            groups,
        }
    }
}

/// Verify fetched blksum sidecar BYTES against a seed's pins (spec 39
/// §3): the sidecar's sha256 against `blksum_sha256` BEFORE any range
/// read (a mismatch is [`LazyError::Sha256Mismatch`]), the strict parse
/// (malformed is [`LazyError::BlksumInvalid`]), then the cross-check —
/// the sidecar's whole-image sha and geometry against the descriptor
/// (a disagreement between the two publisher-anchored documents is a
/// release-side fault: reported, never healed). The fetch itself is the
/// caller's transport (tebako-http in every consumer — the driver's
/// mount-open, the toolchain's `tebako cache seal`); the install-time
/// paths (shim, bootstrap) validate against the release row directly —
/// their descriptor is not written yet, the size pin does not exist.
pub fn verify_blksum(seed: &LazySeed, body: &[u8]) -> Result<Blksum, LazyError> {
    let actual = sha256_hex(body);
    if actual != seed.blksum_sha256 {
        return Err(LazyError::Sha256Mismatch(format!(
            "the blksum sidecar hashes {actual} but the seed descriptor pins {}",
            seed.blksum_sha256
        )));
    }
    let text = std::str::from_utf8(body)
        .map_err(|_| LazyError::BlksumInvalid("the blksum sidecar is not UTF-8".to_string()))?;
    let blksum = Blksum::parse(text)?;
    if blksum.sha256 != seed.sha256 || blksum.size_bytes != seed.size_bytes {
        return Err(LazyError::Sha256Mismatch(format!(
            "the blksum sidecar declares sha256 {} / {} bytes but the seed descriptor pins {} / {} bytes — the two publisher-anchored documents disagree",
            blksum.sha256, blksum.size_bytes, seed.sha256, seed.size_bytes
        )));
    }
    Ok(blksum)
}

// ---------------------------------------------------------------------
// the boot set (spec 39 §4) — the startup: list
// ---------------------------------------------------------------------

/// One entry of a runtime's **boot set** (the `startup:` list, spec 39
/// §4, runtime-manifest MINOR 5): a path the runtime opens during
/// start-up, that file's content digest, and the byte EXTENT of the
/// image carrying it.
///
/// The boot set is a PREFETCH HINT, never a correctness surface. The
/// integrity law of the lazy mount (per-group digests at read,
/// whole-file sha256 at seal) is unchanged and knows nothing about it:
/// a stale entry whose extent no longer covers the file simply wastes
/// the fetch, and the touching read demand-pages the missing groups as
/// always — the mount never fails on a boot-set entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupEntry {
    /// The in-image path the runtime opens at start-up (e.g.
    /// `/lib/ruby/3.4/rubygems.rb`). Recorded verbatim; advisory — the
    /// prefetch fetches the EXTENT, never a path lookup.
    pub path: String,
    /// The file's content digest (64 lowercase hex sha256 — the store's
    /// one anchor vocabulary). Binds the entry to the file it was
    /// derived for; the prefetch itself never re-verifies it (the
    /// per-group digests already do).
    pub digest: String,
    /// The extent's byte offset within the image file.
    pub offset: u64,
    /// The extent's byte length.
    pub length: u64,
}

impl StartupEntry {
    /// The image span `[offset, offset + length)` this entry covers.
    pub fn span(&self) -> Option<(u64, u64)> {
        let end = self.offset.checked_add(self.length)?;
        (self.length > 0).then_some((self.offset, end))
    }

    /// Parse one `startup:` list element: every malformed element is
    /// `None` — the list parser DROPS it (a torn entry is no entry: the
    /// boot set is a hint, so a malformed element falls back to demand
    /// paging, never fails the install or the mount).
    pub fn parse(value: &tebako_json::Value) -> Option<StartupEntry> {
        let path = value.find("path")?.as_string().filter(|s| !s.is_empty())?;
        let digest = value.find("digest")?.as_string()?;
        if !is_sha256_hex(&digest) {
            return None;
        }
        let offset = value.find("offset")?.as_u64()?;
        let length = value.find("length")?.as_u64()?;
        if length == 0 || offset.checked_add(length).is_none() {
            return None;
        }
        Some(StartupEntry {
            path,
            digest,
            offset,
            length,
        })
    }

    /// The machine JSON form (keys in schema order).
    pub fn render(&self) -> String {
        format!(
            "{{\"path\":\"{}\",\"digest\":\"{}\",\"offset\":{},\"length\":{}}}",
            tebako_json::escape(&self.path),
            tebako_json::escape(&self.digest),
            self.offset,
            self.length
        )
    }
}

/// Parse a whole `startup:` list: a non-array value (or an absent key)
/// is the empty list, and every malformed element is dropped — the boot
/// set never fails a parse (spec 39 §4's fallback law).
pub fn parse_startup_list(value: Option<&tebako_json::Value>) -> Vec<StartupEntry> {
    let Some(tebako_json::Value::Array(items)) = value else {
        return Vec::new();
    };
    items.iter().filter_map(StartupEntry::parse).collect()
}

/// Parse a `startup:` list from the JSON ARRAY TEXT (`[{…},{…}]`) — the
/// hand-rolled reader's entry point (the size-gated bootstrap scans the
/// release card's array out of the index and hands the text here). A
/// text that does not parse, or is not an array, is the empty list: the
/// boot set never fails a parse (spec 39 §4's fallback law).
pub fn parse_startup_text(text: &str) -> Vec<StartupEntry> {
    match tebako_json::parse(text) {
        Ok(value) => parse_startup_list(Some(&value)),
        Err(_) => Vec::new(),
    }
}

/// Render a `startup:` list as the JSON array value body (no enclosing
/// brackets' caller plumbing): the empty list renders `[]`'s body.
pub fn render_startup_list(entries: &[StartupEntry]) -> String {
    let rendered: Vec<String> = entries.iter().map(StartupEntry::render).collect();
    rendered.join(",")
}

// ---------------------------------------------------------------------
// the seed descriptor (spec 39 §4) — present ⇔ LAZY_SEEDING
// ---------------------------------------------------------------------

/// The parsed `<image>.lazy.json` seed descriptor: the concrete origin
/// URL, the whole-image sha256 pin, the blksum sidecar's sha256 (the
/// sidecar is verified against THIS before the first range read), and
/// the image geometry. Its rename is the lazy install's commit point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LazySeed {
    /// The concrete origin the groups fetch from (https, or file /
    /// loopback-http per spec 39 §6's carve-outs). Recorded verbatim.
    pub source: String,
    /// The whole-image sha256 pin — the seal pass re-verifies against
    /// exactly this value.
    pub sha256: String,
    /// The digest of the blksum sidecar this seed was opened against.
    pub blksum_sha256: String,
    /// The whole image's byte length.
    pub size_bytes: u64,
    /// `ceil(size_bytes / group_size)` — the block directory's
    /// completeness bound.
    pub group_count: u64,
    /// The runtime's boot set (spec 39 §4 — the release card's
    /// `image.startup` list, carried here so the mount open reads it
    /// from the store entry instead of the network). Empty = no boot
    /// set: the mount behaves exactly as before (the additive rule).
    pub startup: Vec<StartupEntry>,
}

impl LazySeed {
    /// The `[offset, len)` image span of group `index`; `None` out of
    /// range.
    pub fn group_span(&self, index: u64) -> Option<(u64, u64)> {
        group_span(self.size_bytes, index)
    }

    /// Parse and validate a descriptor
    /// (schema/tpkg-lazy-seed-v1.schema.json): every malformed class is
    /// the named [`LazyError::LazyDescriptorInvalid`] — never a guess
    /// (spec 39 §4).
    pub fn parse(text: &str) -> Result<LazySeed, LazyError> {
        let bad =
            |why: String| LazyError::LazyDescriptorInvalid(format!("the seed descriptor: {why}"));
        let (parsed, size_bytes) = parse_common_head(text, "the seed descriptor", &bad)?;
        let source = parsed
            .find("source")
            .and_then(|v| v.as_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| bad("source is required (the concrete origin URL)".to_string()))?;
        let sha256 = required_sha256(&parsed, "sha256", &bad)?;
        let blksum_sha256 = required_sha256(&parsed, "blksum_sha256", &bad)?;
        let group_count = required_u64(&parsed, "group_count", &bad)?;
        let want = group_count_for(size_bytes);
        if group_count != want {
            return Err(bad(format!(
                "size_bytes {size_bytes} implies {want} groups but group_count is {group_count}"
            )));
        }
        Ok(LazySeed {
            source,
            sha256,
            blksum_sha256,
            size_bytes,
            group_count,
            startup: parse_startup_list(parsed.find("startup")),
        })
    }

    /// The machine JSON form (keys in schema order). An EMPTY boot set
    /// renders nothing at all — the descriptor stays byte-identical
    /// with the pre-`startup` document (the additive rule).
    pub fn render(&self) -> String {
        let startup = if self.startup.is_empty() {
            String::new()
        } else {
            format!(",\"startup\":[{}]", render_startup_list(&self.startup))
        };
        format!(
            "{{\"schema_version\":{LAZY_SCHEMA_VERSION},\"source\":\"{}\",\"sha256\":\"{}\",\"blksum_sha256\":\"{}\",\"group_size\":{LAZY_GROUP_SIZE},\"size_bytes\":{},\"group_count\":{}{startup}}}",
            tebako_json::escape(&self.source),
            tebako_json::escape(&self.sha256),
            tebako_json::escape(&self.blksum_sha256),
            self.size_bytes,
            self.group_count,
        )
    }

    /// The group indices the boot set touches, in ascending order
    /// (deduplicated): each entry's extent mapped through the locked
    /// group geometry. An entry whose extent lies outside the image is
    /// a stale entry and contributes nothing — the fallback law (spec
    /// 39 §4): never an error, demand paging covers the file.
    pub fn startup_groups(&self) -> Vec<u64> {
        let mut out: Vec<u64> = Vec::new();
        let count = group_count_for(self.size_bytes);
        for entry in &self.startup {
            let Some((start, end)) = entry.span() else {
                continue;
            };
            if start >= self.size_bytes {
                continue;
            }
            let first = start / LAZY_GROUP_SIZE;
            let last = ((end - 1).min(self.size_bytes - 1)) / LAZY_GROUP_SIZE;
            for index in first..=last.min(count.saturating_sub(1)) {
                out.push(index);
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }
}

// ---------------------------------------------------------------------
// the store record (spec 39 §4) — descriptor + block directory grammar
// ---------------------------------------------------------------------

/// The descriptor's file name inside a runtime store entry:
/// `<image>.lazy.json` — present if and only if the entry is
/// LAZY_SEEDING.
pub fn descriptor_name(image_base: &str) -> String {
    format!("{image_base}.lazy.json")
}

/// The block directory's name inside the entry: `<image>.blocks/`.
pub fn blocks_dir_name(image_base: &str) -> String {
    format!("{image_base}.blocks")
}

/// One group file's name: the zero-padded six-digit index
/// (`<NNNNNN>.blk`). Six digits cover a 4 TiB image at the locked
/// group size; wider indices still parse (the grammar is "digits +
/// `.blk`").
pub fn block_name(index: u64) -> String {
    format!("{index:06}.blk")
}

/// Same-process disambiguator for in-progress names (two installers of
/// one process can stage the same group concurrently; cross-process
/// rides the pid — the `tebako-resolve::cache` TMP_SEQ precedent).
static PART_SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The in-progress spelling of a group file, unique per writer:
/// `<NNNNNN>.blk.<pid>.<seq>.part`. fetch → verify → write tmp →
/// rename is the per-group crash law, and the writer-unique tmp is
/// what makes concurrent installers of the SAME group safe: neither
/// ever writes the other's tmp path, and the rename publishes
/// identical digest-verified bytes atomically (tebako#1153 — the
/// fixed `<NNNNNN>.blk.part` spelling let two installers share one
/// tmp path, and let a bystander's scan delete it under its writer).
/// A `.part` is never a seeded group, and the block-map scan NEVER
/// removes one; crash debris is inert next to the unique spelling and
/// retires at the seal's block-directory removal (or the store
/// prune).
pub fn block_part_staged(index: u64) -> String {
    format!(
        "{}.{}.{}.part",
        block_name(index),
        std::process::id(),
        PART_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

/// A writer-unique in-progress spelling for an entry-level document
/// (the descriptor, the blksum cache): `<name>.<pid>.<seq>.part` —
/// the `block_part_staged` law applied to the documents whose fixed
/// `<name>.part` tmp was the same shared-path hazard.
fn document_part_name(name: &str) -> String {
    format!(
        "{name}.{}.{}.part",
        std::process::id(),
        PART_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

/// The seal's writer-unique staging spelling for one role
/// (`seal`/`sha256`/`origin`): `<image>.<pid>.<seq>.<role>.part`. The
/// sequence matters, not just the pid: two sealers in ONE process
/// (the driver's seal thread racing a same-process seal — the
/// regression test's shape) share a pid, and a shared staging path
/// corrupts both assemblies or ENOENTs the loser's rename
/// (tebako#1153's shared-tmp class at thread granularity). The
/// `.seal.part` SUFFIX is load-bearing: the doctor recognizes a
/// crashed seal's leftover staging by it.
fn seal_part_name(image_base: &str, role: &str) -> String {
    format!(
        "{image_base}.{}.{}.{role}.part",
        std::process::id(),
        PART_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

/// Parse a block file name back to its group index; `None` for
/// anything off the grammar (`*.part`, non-digits, the descriptor,
/// …).
pub fn parse_block_name(name: &str) -> Option<u64> {
    let digits = name.strip_suffix(".blk")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Write the seed descriptor — tmp+rename (writer-unique tmp →
/// `<name>`), the store's crash law. The entry's flock is the CALLER's
/// (spec 05 §4): this is the commit point of the lazy install, and it
/// must land under the same lock the exe install ran under.
pub fn write_descriptor(
    entry_dir: &Path,
    image_base: &str,
    seed: &LazySeed,
) -> Result<(), LazyError> {
    let final_path = entry_dir.join(descriptor_name(image_base));
    let part_path = entry_dir.join(document_part_name(&descriptor_name(image_base)));
    let io = |what: &str, e: std::io::Error| {
        LazyError::LazyStoreIo(format!("{what} {}: {e}", final_path.display()))
    };
    std::fs::write(&part_path, seed.render()).map_err(|e| io("write", e))?;
    std::fs::rename(&part_path, &final_path).map_err(|e| io("rename", e))?;
    Ok(())
}

/// Read and validate the entry's seed descriptor: `Ok(None)` when
/// absent (the entry is not LAZY_SEEDING), the named
/// [`LazyError::LazyDescriptorInvalid`] when present but invalid
/// (spec 39 §4 — never a guess).
pub fn read_descriptor(entry_dir: &Path, image_base: &str) -> Result<Option<LazySeed>, LazyError> {
    let path = entry_dir.join(descriptor_name(image_base));
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(LazyError::LazyStoreIo(format!(
                "read {}: {e}",
                path.display()
            )))
        }
    };
    LazySeed::parse(&text).map(Some)
}

/// The block map IS the directory (spec 39 §4): scan `blocks_dir`,
/// returning the sorted indices of the seeded set. A group file
/// present = verified, by construction. A grammar-owned `*.blk` that
/// fails validity (an index at or past the group count, a size
/// mismatch) is corruption — a block lands atomically full-size by
/// rename — and is dropped so the next fetch reinstalls it. Every
/// OFF-grammar name is left alone: a `.part` is a live writer's
/// in-progress file (writer-unique since tebako#1153 — deleting it
/// under its writer was the lazy-seal race's [74] signature), and a
/// foreign name is never this scan's to remove. Crash debris is inert
/// next to the unique spellings and retires at the seal's
/// block-directory removal (or the store prune). A missing directory
/// is the empty set.
pub fn scan_blocks(blocks_dir: &Path, size_bytes: u64) -> Result<Vec<u64>, LazyError> {
    let io = |what: &str, e: std::io::Error| {
        LazyError::LazyStoreIo(format!("{what} {}: {e}", blocks_dir.display()))
    };
    let rd = match std::fs::read_dir(blocks_dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io("scan", e)),
    };
    let mut present = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(index) = parse_block_name(&name) else {
            // `.part` (a live writer may own it) and every other
            // off-grammar name: never this scan's to remove — the
            // #1153 killer was deleting an in-flight `.part` here.
            continue;
        };
        let valid = match group_span(size_bytes, index) {
            Some((_, want_len)) => entry
                .metadata()
                .map(|m| m.is_file() && m.len() == want_len)
                .unwrap_or(false),
            // An index at or past the group count is not a group of
            // THIS image.
            None => false,
        };
        if valid {
            present.push(index);
        } else {
            // A grammar-owned `.blk` that fails validity is corruption
            // (a block lands atomically full-size): drop it so the
            // next fetch reinstalls it.
            let _ = std::fs::remove_file(entry.path());
        }
    }
    present.sort_unstable();
    Ok(present)
}

/// The entry's block directory path (`<entry>/<image>.blocks`).
pub fn blocks_dir(entry_dir: &Path, image_base: &str) -> PathBuf {
    entry_dir.join(blocks_dir_name(image_base))
}

/// The sealed image path for a block directory (`<image>.blocks` →
/// `<image>`) — the inverse of `blocks_dir_name`'s naming, owned here
/// so the `.blocks` suffix has exactly one author. A live byte source
/// consults it when the seal commit retires its block files mid-run.
pub fn sealed_image_for_blocks(blocks: &Path) -> Option<PathBuf> {
    let name = blocks.file_name()?.to_str()?;
    let image = name.strip_suffix(".blocks")?;
    if image.is_empty() {
        return None;
    }
    Some(blocks.parent()?.join(image))
}

/// The entry's descriptor path (`<entry>/<image>.lazy.json`).
pub fn descriptor_path(entry_dir: &Path, image_base: &str) -> PathBuf {
    entry_dir.join(descriptor_name(image_base))
}

/// The blksum cache's file name inside the entry: `<image>.blksum.json`
/// — the install-time prefetch of the sidecar the mount-open would
/// otherwise GET inside the exec (spec 39 §3's cached-blksum arm).
pub fn blksum_cache_name(image_base: &str) -> String {
    format!("{image_base}.blksum.json")
}

/// The entry's blksum cache path (`<entry>/<image>.blksum.json`).
pub fn blksum_cache_path(entry_dir: &Path, image_base: &str) -> PathBuf {
    entry_dir.join(blksum_cache_name(image_base))
}

/// Write the blksum cache — tmp+rename with a writer-unique tmp, the
/// store's crash law (the `write_descriptor` precedent). The entry's
/// flock is the caller's at install time; the driver's mount-open
/// write-through is NOT under the flock and races concurrent opens of
/// the same entry (same bytes from the same pinned sidecar — the
/// unique tmp keeps a racer's rename from ever publishing another
/// writer's half-written file, tebako#1153's shared-tmp class).
pub fn write_blksum_cache(
    entry_dir: &Path,
    image_base: &str,
    body: &[u8],
) -> Result<(), LazyError> {
    let final_path = blksum_cache_path(entry_dir, image_base);
    let part_path = entry_dir.join(document_part_name(&blksum_cache_name(image_base)));
    let io = |what: &str, e: std::io::Error| {
        LazyError::LazyStoreIo(format!("{what} {}: {e}", final_path.display()))
    };
    std::fs::write(&part_path, body).map_err(|e| io("write", e))?;
    std::fs::rename(&part_path, &final_path).map_err(|e| io("rename", e))?;
    Ok(())
}

/// Read the cached blksum: `Ok(None)` when absent (the mount-open
/// fetches then), the verified [`Blksum`] when present. A cached file
/// that fails the seed's pins is the named
/// [`LazyError::Sha256Mismatch`]/[`LazyError::BlksumInvalid`] — the
/// cache is a publisher-anchored document's copy, never silently
/// dropped and refetched (invariant 9).
pub fn read_blksum_cache(
    entry_dir: &Path,
    image_base: &str,
    seed: &LazySeed,
) -> Result<Option<Blksum>, LazyError> {
    let path = blksum_cache_path(entry_dir, image_base);
    let body = match std::fs::read(&path) {
        Ok(body) => body,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(LazyError::LazyStoreIo(format!(
                "read {}: {e}",
                path.display()
            )))
        }
    };
    verify_blksum(seed, &body).map(Some)
}

// ---------------------------------------------------------------------
// the seed state and the seal pass (spec 39 §5)
// ---------------------------------------------------------------------

/// One LAZY_SEEDING entry's live state: the validated descriptor plus
/// the seeded set (the directory scan's answer — the block map IS the
/// directory).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeedState {
    /// The seed descriptor.
    pub seed: LazySeed,
    /// The seeded group indices (sorted).
    pub present: Vec<u64>,
}

impl SeedState {
    /// Every group seeded — the seal may commit.
    pub fn is_complete(&self) -> bool {
        self.present.len() as u64 == self.seed.group_count
            && self.present.iter().enumerate().all(|(i, &g)| g == i as u64)
    }

    /// Seeded percentage, integer (the listing surfaces' `(seeding
    /// 17%)`).
    pub fn percent(&self) -> u64 {
        if self.seed.group_count == 0 {
            return 100;
        }
        self.present.len() as u64 * 100 / self.seed.group_count
    }

    /// The missing group indices, in index order (the seal thread's
    /// work list — it fills gaps around demand).
    pub fn missing(&self) -> Vec<u64> {
        let mut cursor = 0u64;
        let mut out = Vec::new();
        for &g in &self.present {
            while cursor < g {
                out.push(cursor);
                cursor += 1;
            }
            cursor = g + 1;
        }
        while cursor < self.seed.group_count {
            out.push(cursor);
            cursor += 1;
        }
        out
    }
}

/// Read the entry's seed state: `Ok(None)` when no descriptor names
/// `image_base` (the entry is not LAZY_SEEDING — sealed or
/// embedded-era), the named [`LazyError::LazyDescriptorInvalid`] when
/// the descriptor is torn (never a guess, never a silent heal).
pub fn seed_state(entry_dir: &Path, image_base: &str) -> Result<Option<SeedState>, LazyError> {
    let Some(seed) = read_descriptor(entry_dir, image_base)? else {
        return Ok(None);
    };
    let present = scan_blocks(&blocks_dir(entry_dir, image_base), seed.size_bytes)?;
    Ok(Some(SeedState { seed, present }))
}

/// What [`seal_entry`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SealOutcome {
    /// The entry flipped to SEALED: the image assembled, the anchors
    /// written, the blocks and descriptor removed.
    Sealed {
        /// The sealed image's byte count.
        bytes: u64,
        /// The group count the seal assembled.
        groups: u64,
    },
    /// The descriptor was already gone — a concurrent sealer committed
    /// first (seal is idempotent; a run never fails because of it).
    AlreadySealed,
}

/// The image publish's outcome (see [`rename_image_publish`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImagePublish {
    /// Our rename landed (POSIX's atomic replace of a racer's
    /// identical verified bytes included — the pre-Windows law,
    /// unchanged).
    Published,
    /// The rename was refused AND a committed image is present: the
    /// destination IS the commit this seal lost the race to.
    AlreadySealed,
}

/// The seal's image-publish law, one site (tebako#1153 follow-up).
/// POSIX replaces atomically; a racer's identical verified bytes are
/// harmless. Windows REFUSES the replace of the winner's committed
/// image — it is read-only (the store's read-only-artifacts rule) and
/// the rename answers Access is denied (the tebako#1156 windows-latest
/// leg: `LazyStoreIo: rename …/img.tfs: Access is denied. (os error
/// 5)`). A rename failure with a PRESENT destination is therefore
/// never a raw OS error: the present image IS the commit this seal
/// lost the race to — the same destination-exists law as the assembly
/// arm, errno-agnostic — so the (writable) staging drops and the
/// answer is [`ImagePublish::AlreadySealed`]. A failure with NO
/// committed image is genuine (a real EACCES on the directory) and
/// stays the named 74.
fn rename_image_publish(part: &Path, final_image: &Path) -> Result<ImagePublish, LazyError> {
    match std::fs::rename(part, final_image) {
        Ok(()) => Ok(ImagePublish::Published),
        Err(e) => {
            if final_image.is_file() {
                // The staging holds the winner's identical bytes; it is
                // still writable (the chmod follows the publish), so
                // the drop works on every platform — Windows' DeleteFile
                // refuses a read-only file.
                let _ = std::fs::remove_file(part);
                return Ok(ImagePublish::AlreadySealed);
            }
            Err(LazyError::LazyStoreIo(format!(
                "rename {}: {e}",
                final_image.display()
            )))
        }
    }
}

/// The seal commit (spec 39 §5): with every group present, assemble
/// `<image>` from the verified blocks (concatenation in index order —
/// NO second network pass), stream the whole-file sha256 over the
/// assembly in one constant-memory pass, compare the descriptor's pin
/// (a mismatch is the named [`LazyError::Sha256Mismatch`] — the tmp
/// drops, the groups KEEP: a publisher-anchored group cannot silently
/// disagree with the pin; the disagreement is reported, never healed),
/// rename `<image>` read-only, then the `<image>.sha256` anchor (its
/// rename is the commit point — byte-identical in shape and meaning to
/// the eager install's) and `<image>.origin` (the eager shape: the
/// `runtime_ref` line flows from the exe's entry-level `origin` marker
/// when it carries one), then remove the blocks and the descriptor.
///
/// Every staging file is writer-unique (pid + process-local
/// sequence — two sealers in ONE process never share a staging path
/// either) and renamed into place; a crash anywhere before the
/// anchor's rename leaves LAZY_SEEDING, fully resumable. Concurrent sealers race harmless renames of identical,
/// verified bytes (POSIX's atomic replace; where the platform refuses
/// the replace, the loser answers [`SealOutcome::AlreadySealed`] by the
/// destination-exists law); the loser's descriptor read answers
/// [`SealOutcome::AlreadySealed`] — and so does a loser whose state
/// scan, block assembly, or image rename straddled the winner's commit
/// (the image's rename PRECEDES the block retirement, so a present
/// image is the commit this seal lost the race to — tebako#1153; the
/// rename-refusal arm is the tebako#1156 windows-latest follow-up).
/// The entry's flock is the CALLER's when it holds one (the seal is
/// also correct lock-free: every step is atomic or idempotent).
pub fn seal_entry(entry_dir: &Path, image_base: &str) -> Result<SealOutcome, LazyError> {
    let Some(state) = seed_state(entry_dir, image_base)? else {
        // No descriptor: sealed already (the image's presence is the
        // caller's listing concern), or never lazy — the named 69 for
        // the latter keeps `tebako cache seal` honest about a
        // non-entry.
        if entry_dir.join(image_base).is_file() {
            return Ok(SealOutcome::AlreadySealed);
        }
        return Err(LazyError::LazyUnavailable(format!(
            "{} is not a LAZY_SEEDING entry (no {} and no sealed image)",
            entry_dir.display(),
            descriptor_name(image_base)
        )));
    };
    if !state.is_complete() {
        // A concurrent sealer committed between this scan's descriptor
        // read and now: the winner retired blocks under our scan, but
        // its image rename preceded the retirement — a present image
        // IS the commit this seal lost the race to (tebako#1153 —
        // never report a committed entry as "N/M seeded").
        if entry_dir.join(image_base).is_file() {
            return Ok(SealOutcome::AlreadySealed);
        }
        return Err(LazyError::LazyUnavailable(format!(
            "{}: seal needs every group — {}/{} seeded",
            descriptor_path(entry_dir, image_base).display(),
            state.present.len(),
            state.seed.group_count
        )));
    }
    let blocks = blocks_dir(entry_dir, image_base);
    let final_image = entry_dir.join(image_base);
    let part = entry_dir.join(seal_part_name(image_base, "seal"));
    let io = |what: &str, path: &Path, e: std::io::Error| {
        LazyError::LazyStoreIo(format!("{what} {}: {e}", path.display()))
    };
    // Assemble + hash in one pass (the spec 05 §6 discipline).
    let assembled = (|| -> Result<String, LazyError> {
        use sha2::Digest as _;
        use std::io::{Read as _, Write as _};
        let mut out = std::fs::File::create(&part).map_err(|e| io("create", &part, e))?;
        let mut hasher = sha2::Sha256::new();
        let mut buf = [0u8; 256 * 1024];
        for index in 0..state.seed.group_count {
            let block = blocks.join(block_name(index));
            let mut input = std::fs::File::open(&block).map_err(|e| io("open", &block, e))?;
            loop {
                let n = input.read(&mut buf).map_err(|e| io("read", &block, e))?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n])
                    .map_err(|e| io("write", &part, e))?;
                hasher.update(&buf[..n]);
            }
        }
        Ok(hex_lower(&hasher.finalize()))
    })();
    let whole = match assembled {
        Ok(whole) => whole,
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            // A concurrent sealer retired the blocks mid-assembly: its
            // image rename preceded the retirement, so a present image
            // is the commit this seal lost the race to (tebako#1153).
            if final_image.is_file() {
                return Ok(SealOutcome::AlreadySealed);
            }
            return Err(e);
        }
    };
    if whole != state.seed.sha256 {
        let _ = std::fs::remove_file(&part);
        return Err(LazyError::Sha256Mismatch(format!(
            "the assembled {image_base} hashes {whole} but the descriptor pins {} — a publisher- or anchor-side fault; the verified groups were kept, nothing was sealed",
            state.seed.sha256
        )));
    }
    // The image: published, THEN read-only (0444 — the store's
    // read-only-artifacts rule). The chmod FOLLOWS the publish so the
    // staging stays writable until it lands — a loser whose rename is
    // refused drops its writable tmp on every platform (Windows'
    // DeleteFile refuses a read-only file), and the publish itself
    // carries the destination-exists law (POSIX replaces atomically;
    // Windows refuses the replace of the winner's read-only image —
    // [`rename_image_publish`] maps that refusal to AlreadySealed).
    if rename_image_publish(&part, &final_image)? == ImagePublish::AlreadySealed {
        return Ok(SealOutcome::AlreadySealed);
    }
    let mut perms = std::fs::metadata(&final_image)
        .map_err(|e| io("stat", &final_image, e))?
        .permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&final_image, perms).map_err(|e| io("chmod", &final_image, e))?;
    // The anchor — its rename is the commit point (the eager install's
    // coreutils shape, byte-identical in meaning).
    let anchor = entry_dir.join(format!("{image_base}.sha256"));
    let anchor_part = entry_dir.join(seal_part_name(image_base, "sha256"));
    std::fs::write(
        &anchor_part,
        format!("{}  {image_base}\n", state.seed.sha256),
    )
    .map_err(|e| io("write", &anchor_part, e))?;
    std::fs::rename(&anchor_part, &anchor).map_err(|e| io("rename", &anchor, e))?;
    // The origin marker (the eager shape): the runtime_ref line flows
    // from the exe's entry-level marker when one declares it.
    let runtime_ref = std::fs::read_to_string(entry_dir.join("origin"))
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|l| l.strip_prefix("runtime_ref="))
                .map(str::to_string)
        });
    let mut origin = String::new();
    if let Some(runtime_ref) = runtime_ref {
        origin.push_str(&format!("runtime_ref={runtime_ref}\n"));
    }
    origin.push_str(&format!(
        "url={}\nsha256={}\n",
        state.seed.source, state.seed.sha256
    ));
    let origin_path = entry_dir.join(format!("{image_base}.origin"));
    let origin_part = entry_dir.join(seal_part_name(image_base, "origin"));
    std::fs::write(&origin_part, origin).map_err(|e| io("write", &origin_part, e))?;
    std::fs::rename(&origin_part, &origin_path).map_err(|e| io("rename", &origin_path, e))?;
    // Committed: the blocks, the descriptor, and the blksum cache
    // retire (a concurrent sealer's already-gone answers are fine) —
    // the sealed entry is byte-identical in layout with an eagerly
    // installed one (§5), no LAZY_SEEDING-state debris.
    match std::fs::remove_dir_all(&blocks) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io("remove", &blocks, e)),
    }
    let descriptor = descriptor_path(entry_dir, image_base);
    match std::fs::remove_file(&descriptor) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io("remove", &descriptor, e)),
    }
    let blksum_cache = blksum_cache_path(entry_dir, image_base);
    match std::fs::remove_file(&blksum_cache) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io("remove", &blksum_cache, e)),
    }
    Ok(SealOutcome::Sealed {
        bytes: state.seed.size_bytes,
        groups: state.seed.group_count,
    })
}

// ---------------------------------------------------------------------
// tests
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const HEX2: &str = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tpkg-lazy-{tag}-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The names of any `*.part` tmp debris in `dir` (the tests' sweep
    /// — tmp spellings are writer-unique, so an assertion never names
    /// one).
    fn part_debris(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".part"))
            .collect();
        names.sort_unstable();
        names
    }

    // -------------------------------------------------------------
    // group math
    // -------------------------------------------------------------

    #[test]
    fn group_math_covers_the_edges() {
        // One full group exactly.
        assert_eq!(group_count_for(LAZY_GROUP_SIZE), 1);
        assert_eq!(group_span(LAZY_GROUP_SIZE, 0), Some((0, LAZY_GROUP_SIZE)));
        assert_eq!(group_span(LAZY_GROUP_SIZE, 1), None);
        // The short final group.
        let size = 2 * LAZY_GROUP_SIZE + 7;
        assert_eq!(group_count_for(size), 3);
        assert_eq!(group_span(size, 2), Some((2 * LAZY_GROUP_SIZE, 7)));
        // A single short group (an image smaller than one group).
        assert_eq!(group_count_for(100), 1);
        assert_eq!(group_span(100, 0), Some((0, 100)));
        // An exact multiple ends ON a full group — no phantom tail.
        assert_eq!(group_count_for(2 * LAZY_GROUP_SIZE), 2);
        assert_eq!(group_span(2 * LAZY_GROUP_SIZE, 2), None);
        // The empty image has no groups (and no valid blksum).
        assert_eq!(group_count_for(0), 0);
        assert_eq!(group_span(0, 0), None);
    }

    // -------------------------------------------------------------
    // the blksum model
    // -------------------------------------------------------------

    fn blksum_doc(size: u64, groups: &[&str]) -> String {
        format!(
            "{{\"schema_version\":1,\"group_size\":4194304,\"size_bytes\":{size},\"sha256\":\"{HEX}\",\"groups\":[{}]}}",
            groups
                .iter()
                .map(|g| format!("\"{g}\""))
                .collect::<Vec<_>>()
                .join(",")
        )
    }

    #[test]
    fn blksum_round_trips() {
        let sum = Blksum {
            size_bytes: LAZY_GROUP_SIZE + 1,
            sha256: HEX.to_string(),
            groups: vec![HEX.to_string(), HEX2.to_string()],
        };
        let parsed = Blksum::parse(&sum.render()).unwrap();
        assert_eq!(parsed, sum);
        assert_eq!(parsed.group_count(), 2);
        assert_eq!(parsed.group_span(1), Some((LAZY_GROUP_SIZE, 1)));
    }

    #[test]
    fn blksum_computes_over_image_bytes() {
        // 2.5 groups of deterministic bytes: per-group digests land on
        // the group spans, the whole digest on the whole.
        let bytes: Vec<u8> = (0..(2 * LAZY_GROUP_SIZE + LAZY_GROUP_SIZE / 2) as usize)
            .map(|i| (i % 251) as u8)
            .collect();
        let sum = Blksum::from_image_bytes(&bytes);
        assert_eq!(sum.size_bytes, bytes.len() as u64);
        assert_eq!(sum.group_count(), 3);
        assert_eq!(sum.sha256, sha256_hex(&bytes));
        assert_eq!(
            sum.groups[2],
            sha256_hex(&bytes[(2 * LAZY_GROUP_SIZE) as usize..])
        );
        // Round-trips through the wire form.
        assert_eq!(Blksum::parse(&sum.render()).unwrap(), sum);
    }

    #[test]
    fn blksum_rejects_every_malformed_class_by_name() {
        let good = blksum_doc(LAZY_GROUP_SIZE + 1, &[HEX, HEX2]);
        assert!(Blksum::parse(&good).is_ok());
        let cases = [
            "not json",
            "[1,2]",
            &blksum_doc(0, &[HEX]), // size < 1
            &good.replace("\"schema_version\":1", "\"schema_version\":2"),
            &good.replace("\"group_size\":4194304", "\"group_size\":1048576"),
            &good.replace(HEX2, "\"unterminated"),
            &good.replace(HEX2, "zz23"),              // groups[1] not hex
            &blksum_doc(LAZY_GROUP_SIZE + 1, &[HEX]), // count short
            &blksum_doc(LAZY_GROUP_SIZE + 1, &[HEX, HEX2, HEX]), // count long
            &good.replace("\"groups\":", "\"groupz\":"), // missing groups
            &good.replace("\"size_bytes\":", "\"size_bytez\":"), // missing size
        ];
        for case in cases {
            let err = Blksum::parse(case).unwrap_err();
            assert!(
                matches!(err, LazyError::BlksumInvalid(_)),
                "{case:?} -> {err:?}"
            );
            assert_eq!(err.exit_code(), 65);
            assert!(err.to_string().starts_with("BlksumInvalid: "), "{err}");
        }
        // Unknown keys ride forward (the schemas' forward-compat rule).
        let forward = good.replace("\"groups\":", "\"future_key\":{\"x\":1},\"groups\":");
        assert!(Blksum::parse(&forward).is_ok());
    }

    // -------------------------------------------------------------
    // the seed descriptor model
    // -------------------------------------------------------------

    fn seed() -> LazySeed {
        LazySeed {
            source: "https://example.test/img.tfs".to_string(),
            sha256: HEX.to_string(),
            blksum_sha256: HEX2.to_string(),
            size_bytes: LAZY_GROUP_SIZE + 1,
            group_count: 2,
            startup: Vec::new(),
        }
    }

    #[test]
    fn seed_round_trips() {
        let seed = seed();
        assert_eq!(LazySeed::parse(&seed.render()).unwrap(), seed);
        assert_eq!(seed.group_span(1), Some((LAZY_GROUP_SIZE, 1)));
        assert_eq!(seed.group_span(2), None);
    }

    #[test]
    fn seed_rejects_every_malformed_class_by_name() {
        let good = seed().render();
        let cases = [
            "not json".to_string(),
            good.replace("\"schema_version\":1", "\"schema_version\":9"),
            good.replace("\"group_size\":4194304", "\"group_size\":42"),
            good.replace(
                &format!("\"source\":\"{}\"", seed().source),
                "\"source\":\"\"",
            ),
            good.replace(HEX2, "xyz"),
            good.replace("\"group_count\":2", "\"group_count\":3"),
            good.replace("\"blksum_sha256\":", "\"blksum\":"),
        ];
        for case in cases {
            let err = LazySeed::parse(&case).unwrap_err();
            assert!(
                matches!(err, LazyError::LazyDescriptorInvalid(_)),
                "{case} -> {err:?}"
            );
            assert_eq!(err.exit_code(), 65);
            assert!(
                err.to_string().starts_with("LazyDescriptorInvalid: "),
                "{err}"
            );
        }
        // Unknown keys ride forward.
        let forward = good.replace("\"source\":", "\"tomorrow\":true,\"source\":");
        assert!(LazySeed::parse(&forward).is_ok());
    }

    #[test]
    fn verify_blksum_enforces_the_three_anchors() {
        let seed = seed();
        let repin = |mut s: LazySeed, body: &[u8]| {
            s.blksum_sha256 = sha256_hex(body);
            s
        };
        // The happy path: the pin, the parse, the cross-check all pass.
        let good = blksum_doc(seed.size_bytes, &[HEX, HEX2]);
        let verified = verify_blksum(&repin(seed.clone(), good.as_bytes()), good.as_bytes())
            .expect("a pinned, well-formed, agreeing sidecar verifies");
        assert_eq!(verified.group_count(), 2);
        // The sidecar pin mismatch → 70, before any parse.
        let err = verify_blksum(&seed, good.as_bytes()).unwrap_err();
        assert!(matches!(err, LazyError::Sha256Mismatch(_)), "{err:?}");
        assert_eq!(err.exit_code(), 70);
        // A pin-correct but malformed sidecar → 65.
        let err = verify_blksum(&repin(seed.clone(), b"garbage"), b"garbage").unwrap_err();
        assert!(matches!(err, LazyError::BlksumInvalid(_)), "{err:?}");
        assert_eq!(err.exit_code(), 65);
        // Non-UTF-8 is the same 65 class.
        let bad_utf8 = [0xff, 0xfe, 0x00];
        let err = verify_blksum(&repin(seed.clone(), &bad_utf8), &bad_utf8).unwrap_err();
        assert!(matches!(err, LazyError::BlksumInvalid(_)), "{err:?}");
        // A pin-correct sidecar that disagrees with the descriptor's
        // whole-image geometry → 70 (reported, never healed).
        let other = blksum_doc(seed.size_bytes * 2, &[HEX, HEX2, HEX]);
        let err =
            verify_blksum(&repin(seed.clone(), other.as_bytes()), other.as_bytes()).unwrap_err();
        assert!(matches!(err, LazyError::Sha256Mismatch(_)), "{err:?}");
        assert_eq!(err.exit_code(), 70);
    }

    // -------------------------------------------------------------
    // the store record
    // -------------------------------------------------------------

    #[test]
    fn block_name_grammar_round_trips() {
        assert_eq!(block_name(0), "000000.blk");
        assert_eq!(block_name(831), "000831.blk");
        assert_eq!(parse_block_name("000831.blk"), Some(831));
        assert_eq!(parse_block_name("000831.blk.part"), None);
        assert_eq!(parse_block_name("x.blk"), None);
        assert_eq!(parse_block_name(".blk"), None);
        assert_eq!(parse_block_name("img.tfs.lazy.json"), None);
        // Wider-than-six indices still parse (the grammar is digits).
        assert_eq!(parse_block_name("1000000.blk"), Some(1_000_000));
    }

    #[test]
    fn block_part_staged_is_writer_unique_and_off_grammar() {
        let a = block_part_staged(1);
        let b = block_part_staged(1);
        assert_ne!(
            a, b,
            "two stagings of one group never share a tmp path (tebako#1153)"
        );
        assert!(a.starts_with("000001.blk."), "{a}");
        assert!(a.ends_with(".part"), "{a}");
        assert!(
            a.contains(&format!(".{}.", std::process::id())),
            "{a} carries the writer's pid"
        );
        // The staged spelling is never a seeded group (off the .blk
        // grammar), so the block map never counts an in-flight write.
        assert_eq!(parse_block_name(&a), None);
        // The OLD fixed spelling is off the grammar too — and a scan
        // must leave it alone like any other `.part` (below).
        assert_eq!(parse_block_name("000001.blk.part"), None);
    }

    #[test]
    fn descriptor_write_read_and_absent() {
        let dir = scratch("descriptor");
        let image = "tebako-runtime-0.16.6-4.0.6-aarch64-macos.tfs";
        // Absent: Ok(None) — the entry is not LAZY_SEEDING.
        assert_eq!(read_descriptor(&dir, image).unwrap(), None);
        let seed = seed();
        write_descriptor(&dir, image, &seed).unwrap();
        // The commit landed; no tmp debris of any spelling (the tmp is
        // writer-unique — sweep for it, never name it).
        assert!(descriptor_path(&dir, image).is_file());
        assert_eq!(part_debris(&dir), Vec::<String>::new());
        assert_eq!(read_descriptor(&dir, image).unwrap(), Some(seed));
        // Present but invalid: the named error, never a guess.
        std::fs::write(descriptor_path(&dir, image), "{{").unwrap();
        let err = read_descriptor(&dir, image).unwrap_err();
        assert!(
            matches!(err, LazyError::LazyDescriptorInvalid(_)),
            "{err:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn blksum_cache_write_read_absent_and_torn() {
        let dir = scratch("blksum-cache");
        let image = "tebako-runtime-0.16.6-4.0.6-aarch64-macos.tfs";
        // Absent: Ok(None) — the mount-open fetches then.
        assert_eq!(read_blksum_cache(&dir, image, &seed()).unwrap(), None);
        // A valid sidecar, pinned into the seed.
        let body = blksum_doc(LAZY_GROUP_SIZE + 1, &[HEX, HEX2]);
        let mut pinned = seed();
        pinned.blksum_sha256 = sha256_hex(body.as_bytes());
        write_blksum_cache(&dir, image, body.as_bytes()).unwrap();
        // The commit landed; no tmp debris of any spelling.
        assert!(blksum_cache_path(&dir, image).is_file());
        assert_eq!(part_debris(&dir), Vec::<String>::new());
        let cached = read_blksum_cache(&dir, image, &pinned).unwrap();
        assert_eq!(cached, Some(Blksum::parse(&body).unwrap()));
        // A cached file that fails the seed's pins is the named 70,
        // never a silent drop-and-refetch.
        let err = read_blksum_cache(&dir, image, &seed()).unwrap_err();
        assert!(matches!(err, LazyError::Sha256Mismatch(_)), "{err:?}");
        assert_eq!(err.exit_code(), 70);
        // Torn bytes pinned in (the publisher-side fault): the named
        // 65 class, not a silent refetch.
        let torn = b"\xff\xfe";
        let mut torn_pinned = seed();
        torn_pinned.blksum_sha256 = sha256_hex(torn);
        std::fs::write(blksum_cache_path(&dir, image), torn).unwrap();
        let err = read_blksum_cache(&dir, image, &torn_pinned).unwrap_err();
        assert!(matches!(err, LazyError::BlksumInvalid(_)), "{err:?}");
        assert_eq!(err.exit_code(), 65);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_blocks_is_the_block_map() {
        let dir = scratch("blocks");
        let blocks = dir.join("img.tfs.blocks");
        std::fs::create_dir_all(&blocks).unwrap();
        // A 2-group-plus-tail image: groups 0 and 2 seeded.
        let size = 2 * LAZY_GROUP_SIZE + 7;
        std::fs::write(
            blocks.join(block_name(0)),
            vec![0u8; LAZY_GROUP_SIZE as usize],
        )
        .unwrap();
        std::fs::write(blocks.join(block_name(2)), vec![0u8; 7]).unwrap();
        // Debris and bystanders: a live writer's staged `.part`, the
        // OLD fixed `.part` spelling, a foreign name, a
        // size-mismatched (corrupt) group, an index past the count.
        let staged = block_part_staged(1);
        std::fs::write(blocks.join(&staged), b"half").unwrap();
        std::fs::write(blocks.join("000001.blk.part"), b"older-half").unwrap();
        std::fs::write(blocks.join(block_name(1)), b"short").unwrap();
        std::fs::write(blocks.join("notes.txt"), b"x").unwrap();
        std::fs::write(blocks.join(block_name(3)), vec![0u8; 7]).unwrap();

        let present = scan_blocks(&blocks, size).unwrap();
        assert_eq!(present, vec![0, 2]);
        // Off-grammar names are NEVER this scan's to remove (a live
        // writer may own a `.part` — tebako#1153's [74] signature was
        // the scan deleting one under its writer). Inert debris
        // retires at the seal's block-directory removal, not here.
        assert!(blocks.join(&staged).is_file(), "a `.part` survives");
        assert!(
            blocks.join("000001.blk.part").is_file(),
            "even the old fixed spelling survives"
        );
        assert!(blocks.join("notes.txt").is_file(), "a foreign name stays");
        // …but a `.part` is never a seeded group (never counted).
        assert!(!present.contains(&1));
        // Grammar-owned `.blk` files that fail validity ARE dropped so
        // the next fetch reinstalls them (a block lands atomically
        // full-size — a bad one can only be corruption).
        assert!(!blocks.join(block_name(1)).exists());
        assert!(!blocks.join(block_name(3)).exists());
        // The seeded groups survive.
        assert!(blocks.join(block_name(0)).is_file());
        assert!(blocks.join(block_name(2)).is_file());
        // A missing directory is the empty set (a fresh LAZY_SEEDING).
        assert_eq!(
            scan_blocks(&dir.join("nope"), size).unwrap(),
            Vec::<u64>::new()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // -------------------------------------------------------------
    // the seed state and the seal pass
    // -------------------------------------------------------------

    /// Deterministic image bytes of `full` whole groups plus `tail`
    /// bytes.
    fn fixture_image(full: u64, tail: u64) -> Vec<u8> {
        let n = (full * LAZY_GROUP_SIZE + tail) as usize;
        (0..n).map(|i| (i % 251) as u8).collect()
    }

    /// The seed every image fixture pairs with (its digests derived
    /// from the bytes — a publisher's answers).
    fn seed_for(bytes: &[u8]) -> (LazySeed, Blksum) {
        let sum = Blksum::from_image_bytes(bytes);
        let seed = LazySeed {
            source: "https://example.test/img.tfs".to_string(),
            sha256: sum.sha256.clone(),
            blksum_sha256: sha256_hex(sum.render().as_bytes()),
            size_bytes: sum.size_bytes,
            group_count: sum.group_count(),
            startup: Vec::new(),
        };
        (seed, sum)
    }

    /// Write group `index`'s bytes as its block file.
    fn write_block(dir: &Path, image: &str, bytes: &[u8], index: u64) {
        let blocks = blocks_dir(dir, image);
        std::fs::create_dir_all(&blocks).unwrap();
        let (offset, len) = group_span(bytes.len() as u64, index).unwrap();
        std::fs::write(
            blocks.join(block_name(index)),
            &bytes[offset as usize..(offset + len) as usize],
        )
        .unwrap();
    }

    #[test]
    fn seed_state_tracks_present_missing_and_percent() {
        let dir = scratch("seedstate");
        let image = "img.tfs";
        let bytes = fixture_image(3, 7); // 4 groups
        let (seed, _sum) = seed_for(&bytes);
        write_descriptor(&dir, image, &seed).unwrap();
        write_block(&dir, image, &bytes, 0);
        write_block(&dir, image, &bytes, 2);
        let state = seed_state(&dir, image).unwrap().unwrap();
        assert_eq!(state.present, vec![0, 2]);
        assert_eq!(state.missing(), vec![1, 3]);
        assert_eq!(state.percent(), 50);
        assert!(!state.is_complete());
        write_block(&dir, image, &bytes, 1);
        write_block(&dir, image, &bytes, 3);
        let state = seed_state(&dir, image).unwrap().unwrap();
        assert!(state.is_complete());
        assert_eq!(state.percent(), 100);
        assert_eq!(state.missing(), Vec::<u64>::new());
        // No descriptor → not LAZY_SEEDING at all.
        assert_eq!(seed_state(&dir, "other.tfs").unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn seal_entry_commits_a_complete_seed_and_is_idempotent() {
        let dir = scratch("seal");
        let image = "img.tfs";
        let bytes = fixture_image(2, 7); // 3 groups
        let (seed, sum) = seed_for(&bytes);
        // The exe's entry-level origin marker carries the runtime_ref
        // the image's marker flows.
        std::fs::write(
            dir.join("origin"),
            "runtime_ref=ruby@4.0.6;tebako=0.16.6;image\nurl=https://example.test/exe\n",
        )
        .unwrap();
        write_descriptor(&dir, image, &seed).unwrap();
        // The install-time sidecar cache rides the LAZY_SEEDING state…
        write_blksum_cache(&dir, image, sum.render().as_bytes()).unwrap();
        for index in 0..seed.group_count {
            write_block(&dir, image, &bytes, index);
        }
        let outcome = seal_entry(&dir, image).unwrap();
        assert_eq!(
            outcome,
            SealOutcome::Sealed {
                bytes: bytes.len() as u64,
                groups: 3
            }
        );
        // The image is the byte-identical assembly, read-only.
        assert_eq!(std::fs::read(dir.join(image)).unwrap(), bytes);
        assert!(std::fs::metadata(dir.join(image))
            .unwrap()
            .permissions()
            .readonly());
        // The anchor: the eager install's coreutils shape.
        assert_eq!(
            std::fs::read_to_string(dir.join(format!("{image}.sha256"))).unwrap(),
            format!("{}  {image}\n", seed.sha256)
        );
        // The origin marker flows the runtime_ref and records the seed.
        assert_eq!(
            std::fs::read_to_string(dir.join(format!("{image}.origin"))).unwrap(),
            format!(
                "runtime_ref=ruby@4.0.6;tebako=0.16.6;image\nurl={}\nsha256={}\n",
                seed.source, seed.sha256
            )
        );
        // The blocks, the descriptor, and the blksum cache retired; no
        // tmp debris (the sealed layout is the eager one's exactly).
        assert!(!blocks_dir(&dir, image).exists());
        assert!(!descriptor_path(&dir, image).exists());
        assert!(!blksum_cache_path(&dir, image).exists());
        assert_eq!(part_debris(&dir), Vec::<String>::new());
        // A second seal answers AlreadySealed — idempotent against
        // concurrent sealers.
        assert_eq!(seal_entry(&dir, image).unwrap(), SealOutcome::AlreadySealed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn seal_entry_origin_without_a_runtime_ref_line() {
        let dir = scratch("seal-no-ref");
        let image = "img.tfs";
        let bytes = fixture_image(0, 100);
        let (seed, _sum) = seed_for(&bytes);
        write_descriptor(&dir, image, &seed).unwrap();
        write_block(&dir, image, &bytes, 0);
        seal_entry(&dir, image).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join(format!("{image}.origin"))).unwrap(),
            format!("url={}\nsha256={}\n", seed.source, seed.sha256)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn seal_entry_refuses_an_incomplete_seed_by_name() {
        let dir = scratch("seal-incomplete");
        let image = "img.tfs";
        let bytes = fixture_image(1, 7); // 2 groups
        let (seed, _sum) = seed_for(&bytes);
        write_descriptor(&dir, image, &seed).unwrap();
        write_block(&dir, image, &bytes, 0);
        let err = seal_entry(&dir, image).unwrap_err();
        assert!(matches!(err, LazyError::LazyUnavailable(_)), "{err:?}");
        assert_eq!(err.exit_code(), 69);
        assert!(err.to_string().contains("1/2 seeded"), "{err}");
        // Nothing was consumed: the groups and the descriptor stay.
        assert!(blocks_dir(&dir, image).join(block_name(0)).is_file());
        assert!(descriptor_path(&dir, image).is_file());
        assert!(!dir.join(image).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn seal_entry_answers_already_sealed_when_a_concurrent_commit_landed() {
        // The losing sealer's state scan predates the winner's
        // retirement: the descriptor is still here and the blocks are
        // partial, but the IMAGE is present — the winner's image rename
        // precedes its block retirement, so the present image IS the
        // commit this seal lost the race to (tebako#1153 — never report
        // a committed entry as "N/M seeded").
        let dir = scratch("seal-lost");
        let image = "img.tfs";
        let bytes = fixture_image(1, 7); // 2 groups
        let (seed, _sum) = seed_for(&bytes);
        write_descriptor(&dir, image, &seed).unwrap();
        write_block(&dir, image, &bytes, 0); // state incomplete…
        std::fs::write(dir.join(image), &bytes).unwrap(); // …but the image landed
        let outcome = seal_entry(&dir, image).unwrap();
        assert_eq!(outcome, SealOutcome::AlreadySealed);
        // The loser mutates NOTHING — the winner's retirement owns the
        // descriptor and the blocks.
        assert!(descriptor_path(&dir, image).is_file());
        assert!(blocks_dir(&dir, image).join(block_name(0)).is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_image_publish_answers_already_sealed_when_the_destination_is_committed() {
        // The rename arm's Windows shape, forced cross-platform: a
        // rename whose SOURCE is absent fails on every platform; with
        // the winner's image present, the refusal maps to AlreadySealed
        // — never the raw OS error the windows-latest leg surfaced
        // (tebako#1156). The gate is destination-exists, errno-
        // agnostic: the windows EACCES is one instance of it.
        let dir = scratch("seal-rename-lost");
        let part = dir.join("img.tfs.424242.0.seal.part"); // absent staging
        let final_image = dir.join("img.tfs");
        std::fs::write(&final_image, b"winner").unwrap();
        assert_eq!(
            rename_image_publish(&part, &final_image).unwrap(),
            ImagePublish::AlreadySealed
        );
        // The winner's bytes are untouched.
        assert_eq!(std::fs::read(&final_image).unwrap(), b"winner");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_image_publish_keeps_genuine_failures_named() {
        // NO committed image: a rename failure is genuine (a real
        // EACCES on the directory, a vanished store) and stays the
        // named 74 — the destination-exists gate never swallows a store
        // fault.
        let dir = scratch("seal-rename-err");
        let part = dir.join("img.tfs.424242.0.seal.part"); // absent staging
        let final_image = dir.join("img.tfs"); // …and no committed image
        let err = rename_image_publish(&part, &final_image).unwrap_err();
        assert!(matches!(err, LazyError::LazyStoreIo(_)), "{err:?}");
        assert_eq!(err.exit_code(), 74);
        assert!(err.to_string().contains("rename"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_image_publish_replaces_identical_bytes_where_the_platform_allows() {
        // The POSIX law (and any platform whose replace is allowed):
        // the racer's identical verified bytes are replaced atomically
        // — the pre-Windows behavior, unchanged.
        let dir = scratch("seal-replace");
        let part = dir.join("img.tfs.424242.0.seal.part");
        let final_image = dir.join("img.tfs");
        std::fs::write(&part, b"loser-identical").unwrap();
        std::fs::write(&final_image, b"winner-identical").unwrap();
        assert_eq!(
            rename_image_publish(&part, &final_image).unwrap(),
            ImagePublish::Published
        );
        assert_eq!(std::fs::read(&final_image).unwrap(), b"loser-identical");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The windows-latest instance itself, compiled only on Windows:
    /// the winner's committed image is READ-ONLY (the seal sets it
    /// after publishing — the store's read-only-artifacts rule), and a
    /// MoveFile replace of a read-only target answers Access is denied
    /// (the tebako#1156 red leg's `os error 5`). The helper must map
    /// THAT refusal to AlreadySealed. The three arms above are the
    /// portable proof of the gate; this pins the real errno flavor.
    #[cfg(windows)]
    #[test]
    fn rename_image_publish_maps_the_read_only_destination_refusal_on_windows() {
        let dir = scratch("seal-rename-windows");
        let part = dir.join("img.tfs.424242.0.seal.part");
        let final_image = dir.join("img.tfs");
        std::fs::write(&part, b"loser-identical").unwrap();
        std::fs::write(&final_image, b"winner-identical").unwrap();
        let mut perms = std::fs::metadata(&final_image).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&final_image, perms).unwrap();
        // The refusal is the observed windows-latest signature…
        assert!(std::fs::rename(&part, &final_image).is_err());
        // …and the helper answers it AlreadySealed, leaving the
        // winner's bytes untouched and no staging debris (the loser's
        // tmp is still writable — the chmod follows the publish).
        assert_eq!(
            rename_image_publish(&part, &final_image).unwrap(),
            ImagePublish::AlreadySealed
        );
        assert_eq!(std::fs::read(&final_image).unwrap(), b"winner-identical");
        assert!(!part.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_sealers_commit_once_and_the_image_is_golden() {
        // Two sealers on one complete entry (the driver's seal thread
        // racing a `tebako cache seal`): every step is atomic or
        // idempotent, so both return Ok — at least one Sealed, the
        // other Sealed (assembled before the retirement) or
        // AlreadySealed (state scan, block assembly, or image rename
        // straddled the winner's commit — the destination-exists law,
        // which Windows' rename-refusal reaches too, tebako#1156) —
        // and the committed image is the golden
        // assembly either way (tebako#1153's cross-process shape,
        // in-process).
        let dir = scratch("seal-race");
        let image = "img.tfs";
        let bytes = fixture_image(2, 7); // 3 groups
        let (seed, sum) = seed_for(&bytes);
        write_descriptor(&dir, image, &seed).unwrap();
        write_blksum_cache(&dir, image, sum.render().as_bytes()).unwrap();
        for index in 0..seed.group_count {
            write_block(&dir, image, &bytes, index);
        }
        let mut handles = Vec::new();
        for _ in 0..2 {
            let d = dir.clone();
            handles.push(std::thread::spawn(move || seal_entry(&d, image)));
        }
        let outcomes: Vec<SealOutcome> = handles
            .into_iter()
            .map(|h| h.join().unwrap().expect("a racing sealer never errs"))
            .collect();
        assert!(
            outcomes.contains(&SealOutcome::Sealed {
                bytes: bytes.len() as u64,
                groups: 3
            }),
            "one sealer commits: {outcomes:?}"
        );
        assert!(
            outcomes
                .iter()
                .all(|o| matches!(o, SealOutcome::Sealed { .. } | SealOutcome::AlreadySealed)),
            "{outcomes:?}"
        );
        assert_eq!(std::fs::read(dir.join(image)).unwrap(), bytes);
        // The retirement ran: the LAZY_SEEDING state is gone.
        assert!(!blocks_dir(&dir, image).exists());
        assert!(!descriptor_path(&dir, image).exists());
        assert!(!blksum_cache_path(&dir, image).exists());
        assert_eq!(part_debris(&dir), Vec::<String>::new());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn seal_entry_reports_a_whole_pin_mismatch_and_keeps_the_groups() {
        let dir = scratch("seal-mismatch");
        let image = "img.tfs";
        let bytes = fixture_image(1, 7);
        let (seed, _sum) = seed_for(&bytes);
        write_descriptor(&dir, image, &seed).unwrap();
        for index in 0..seed.group_count {
            write_block(&dir, image, &bytes, index);
        }
        // Tamper with a seeded block AFTER its fetch-time verification
        // (the seal's whole-pin re-check is the second anchor).
        let block = blocks_dir(&dir, image).join(block_name(0));
        let mut tampered = std::fs::read(&block).unwrap();
        tampered[0] ^= 0xff;
        std::fs::write(&block, tampered).unwrap();
        let err = seal_entry(&dir, image).unwrap_err();
        assert!(matches!(err, LazyError::Sha256Mismatch(_)), "{err:?}");
        assert_eq!(err.exit_code(), 70);
        assert!(
            err.to_string().contains("the verified groups were kept"),
            "{err}"
        );
        // The tmp dropped; the groups and the descriptor KEEP.
        assert!(blocks_dir(&dir, image).join(block_name(0)).is_file());
        assert!(descriptor_path(&dir, image).is_file());
        assert!(!dir.join(image).exists());
        assert_eq!(part_debris(&dir), Vec::<String>::new());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn seal_entry_names_a_non_entry() {
        let dir = scratch("seal-nonentry");
        let err = seal_entry(&dir, "img.tfs").unwrap_err();
        assert!(matches!(err, LazyError::LazyUnavailable(_)), "{err:?}");
        assert_eq!(err.exit_code(), 69);
        assert!(
            err.to_string().contains("is not a LAZY_SEEDING entry"),
            "{err}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // -------------------------------------------------------------
    // property: garbage never panics, never parses silently
    // -------------------------------------------------------------

    #[test]
    fn proptest_garbage_never_panics() {
        use proptest::prelude::*;
        proptest!(|(text in ".*")| {
            // Either a clean named error or — vanishingly — a valid
            // document; never a panic, never a half-parse.
            let _ = Blksum::parse(&text);
            let _ = LazySeed::parse(&text);
            let _ = parse_block_name(&text);
        });
    }
}
