//! The OCI image layout form (spec 38 §14, tebako#1395): the air-gap
//! carrier. A standards-conformant OCI Image Layout directory —
//! `oci-layout`, `index.json`, `blobs/sha256/<digest>` — carrying the
//! spec 38 §3 artifacts verbatim (payload images, runtime bundles,
//! registry indexes, signature siblings, blksum sidecars, additive
//! attachments). Every entry is an OCI image manifest the §3 shape law
//! already owns; the layout adds NO artifact class of its own.
//!
//! What this module owns:
//!
//! - the writer ([`LayoutWriter`]): deterministic `oci-layout` +
//!   `index.json` (entries sorted by ref name, fixed field order) and
//!   the content-addressed blob store (config `{}`, layer, manifest);
//! - the reader/verifier ([`verify`]): every descriptor's blob exists,
//!   hashes to its named digest and matches its declared size, every
//!   manifest parses under the §3 shape law, and every attachment
//!   `subject` names a manifest the layout carries;
//! - the named failure classes ([`LayoutError`]) — a missing blob, a
//!   digest mismatch, an unknown media type and a malformed layout are
//!   distinct names, never a best-effort read.
//!
//! Deliberate strictness over the OCI image-layout spec's leniency: the
//! layout spec lets readers ignore unknown index media types and tolerate
//! missing blobs (an external blob store fulfils them). The air-gap
//! contract is self-containment — `tebako oci verify`/`import`/`export`
//! must serve every entry from the layout alone, so both are the named
//! refusals `OciLayoutUnknownMediaType` and `OciLayoutBlobMissing`
//! (spec 38 §14.4).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::model::{
    Annotations, ArtifactClass, Descriptor, Manifest, ShapeExpectation, EMPTY_CONFIG_DIGEST,
    EMPTY_CONFIG_MT, MANIFEST_MT,
};
use tebako_json::Value as JsonValue;

/// The layout marker file (OCI image-layout spec).
pub const LAYOUT_FILE: &str = "oci-layout";
/// The layout entry point (an OCI image index).
pub const INDEX_FILE: &str = "index.json";
/// The content-addressed blob directory.
pub const BLOBS_DIR: &str = "blobs";
/// The one `imageLayoutVersion` this implementation speaks.
pub const LAYOUT_VERSION: &str = "1.0.0";
/// The OCI image index media type (`index.json`'s own).
pub const INDEX_MT: &str = "application/vnd.oci.image.index.v1+json";
/// The `index.json` ref-name annotation (the tag a layout entry rides).
pub const REF_NAME_ANNOTATION: &str = "org.opencontainers.image.ref.name";

/// The layout failure classes (spec 38 §14.4) — each maps to one CLI
/// exit class and one named error; none is a fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutError {
    /// The directory is not an OCI layout: a missing/invalid `oci-layout`
    /// marker or version, an unreadable `index.json`, a duplicate ref
    /// name, or a descriptor with an unusable digest.
    Malformed { where_: String, reason: String },
    /// An index entry or manifest descriptor names a media type this
    /// toolchain cannot serve (not an OCI image manifest, not a spec 38
    /// §3 artifact class).
    UnknownMediaType { media_type: String, where_: String },
    /// A descriptor names a blob absent from `blobs/sha256/`.
    BlobMissing { digest: String, where_: String },
    /// A blob's bytes disagree with the digest or size that named them.
    DigestMismatch {
        digest: String,
        actual: String,
        where_: String,
    },
    /// A manifest blob violates the §3 shape law (parse or shape).
    ArtifactMalformed { origin: String, reason: String },
}

impl LayoutError {
    /// The named error class (the stable spelling every message and
    /// test asserts).
    pub fn class(&self) -> &'static str {
        match self {
            LayoutError::Malformed { .. } => "OciLayoutMalformed",
            LayoutError::UnknownMediaType { .. } => "OciLayoutUnknownMediaType",
            LayoutError::BlobMissing { .. } => "OciLayoutBlobMissing",
            LayoutError::DigestMismatch { .. } => "Sha256Mismatch",
            LayoutError::ArtifactMalformed { .. } => "OciArtifactMalformed",
        }
    }
}

impl std::fmt::Display for LayoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LayoutError::Malformed { where_, reason } => {
                write!(f, "{}: {where_}: {reason}", self.class())
            }
            LayoutError::UnknownMediaType { media_type, where_ } => write!(
                f,
                "{}: {where_}: unsupported media type '{media_type}' — not an OCI image manifest or a tebako artifact class this toolchain serves",
                self.class()
            ),
            LayoutError::BlobMissing { digest, where_ } => {
                write!(f, "{}: {where_}: blob {digest} is absent from the layout", self.class())
            }
            LayoutError::DigestMismatch {
                digest,
                actual,
                where_,
            } => write!(
                f,
                "{}: {where_}: expected {digest}, the bytes are {actual}",
                self.class()
            ),
            LayoutError::ArtifactMalformed { origin, reason } => {
                write!(f, "{}: {origin}: {reason}", self.class())
            }
        }
    }
}

impl std::error::Error for LayoutError {}

/// One verified layout entry (an index descriptor + its manifest).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutEntry {
    /// The `org.opencontainers.image.ref.name` tag.
    pub tag: String,
    /// The spec 38 §3 artifact class.
    pub class: ArtifactClass,
    /// The manifest's parsed annotations.
    pub annotations: Annotations,
    /// The manifest blob bytes as stored.
    pub manifest: Vec<u8>,
    /// The 64-hex sha256 of [`LayoutEntry::manifest`].
    pub manifest_digest: String,
    /// The manifest blob's size.
    pub manifest_size: u64,
    /// The one layer descriptor (the artifact's sha256 anchor).
    pub layer: Descriptor,
    /// The OCI v1.1 `subject` descriptor (attachment mirrors only).
    pub subject: Option<Descriptor>,
}

/// The 64-hex sha256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The path of a blob under a layout root. `digest` is the full
/// `sha256:<hex>` spelling.
pub fn blob_path(root: &Path, digest: &str) -> Result<PathBuf, LayoutError> {
    let hex = digest
        .strip_prefix("sha256:")
        .filter(|hex| hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| LayoutError::Malformed {
            where_: format!("descriptor digest '{digest}'"),
            reason: "the digest is not a sha256:<64 hex> digest".to_string(),
        })?;
    Ok(root.join(BLOBS_DIR).join("sha256").join(hex))
}

/// Stream a file through sha256; returns (64-hex digest, byte count).
fn hash_file(path: &Path) -> std::io::Result<(String, u64)> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((format!("{:x}", hasher.finalize()), total))
}

/// Write one blob into the layout's content-addressed store (mode 0444
/// — the store's read-only artifact discipline). An existing file whose
/// bytes disagree with its address is the named digest mismatch, never
/// silently overwritten.
pub fn put_blob(root: &Path, bytes: &[u8]) -> Result<String, LayoutError> {
    let hex = sha256_hex(bytes);
    let digest = format!("sha256:{hex}");
    let path = blob_path(root, &digest)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| LayoutError::Malformed {
            where_: path.display().to_string(),
            reason: format!("cannot create the blob directory: {e}"),
        })?;
    }
    if path.is_file() {
        let (existing_hex, size) = hash_file(&path).map_err(|e| LayoutError::Malformed {
            where_: path.display().to_string(),
            reason: format!("cannot read the existing blob: {e}"),
        })?;
        if existing_hex != hex || size != bytes.len() as u64 {
            return Err(LayoutError::DigestMismatch {
                digest,
                actual: format!("sha256:{existing_hex}"),
                where_: path.display().to_string(),
            });
        }
        return Ok(digest);
    }
    std::fs::write(&path, bytes).map_err(|e| LayoutError::Malformed {
        where_: path.display().to_string(),
        reason: format!("cannot write the blob: {e}"),
    })?;
    let _ = set_readonly(&path);
    Ok(digest)
}

#[cfg(unix)]
fn set_readonly(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o444))
}

#[cfg(not(unix))]
fn set_readonly(path: &Path) -> std::io::Result<()> {
    let mut perms = std::fs::metadata(path)?.permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(path, perms)
}

/// Read a blob verified against its descriptor digest and size: missing
/// is [`LayoutError::BlobMissing`], any content disagreement is
/// [`LayoutError::DigestMismatch`].
pub fn read_blob(
    root: &Path,
    digest: &str,
    size: u64,
    where_: &str,
) -> Result<Vec<u8>, LayoutError> {
    let path = blob_path(root, digest)?;
    if !path.is_file() {
        return Err(LayoutError::BlobMissing {
            digest: digest.to_string(),
            where_: where_.to_string(),
        });
    }
    let bytes = std::fs::read(&path).map_err(|e| LayoutError::Malformed {
        where_: path.display().to_string(),
        reason: format!("cannot read the blob: {e}"),
    })?;
    verify_blob_bytes(digest, size, &bytes, where_)?;
    Ok(bytes)
}

/// Check `bytes` against a descriptor's digest and size.
pub fn verify_blob_bytes(
    digest: &str,
    size: u64,
    bytes: &[u8],
    where_: &str,
) -> Result<(), LayoutError> {
    let actual = format!("sha256:{}", sha256_hex(bytes));
    let expected_hex = digest.strip_prefix("sha256:").unwrap_or(digest);
    let actual_hex = actual.strip_prefix("sha256:").unwrap_or(&actual);
    if !expected_hex.eq_ignore_ascii_case(actual_hex) {
        return Err(LayoutError::DigestMismatch {
            digest: digest.to_string(),
            actual,
            where_: where_.to_string(),
        });
    }
    if bytes.len() as u64 != size {
        return Err(LayoutError::Malformed {
            where_: where_.to_string(),
            reason: format!(
                "the descriptor's size {size} disagrees with the blob's {} bytes",
                bytes.len()
            ),
        });
    }
    Ok(())
}

/// One `index.json` descriptor row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexDescriptor {
    pub media_type: String,
    /// The full `sha256:<64 hex>` digest.
    pub digest: String,
    pub size: u64,
    /// `org.opencontainers.image.ref.name` — the tag the entry rides.
    pub ref_name: String,
}

/// Render the deterministic `oci-layout` marker bytes.
pub fn render_layout_marker() -> Vec<u8> {
    format!("{{\"imageLayoutVersion\":\"{LAYOUT_VERSION}\"}}\n").into_bytes()
}

/// Render the deterministic `index.json` bytes: entries sorted by ref
/// name, fixed field order, canonical spacing — the same entries render
/// the same bytes on every machine.
pub fn render_index(entries: &[IndexDescriptor]) -> Vec<u8> {
    let mut sorted: Vec<&IndexDescriptor> = entries.iter().collect();
    sorted.sort_by(|a, b| a.ref_name.cmp(&b.ref_name));
    let mut out = format!("{{\"schemaVersion\":2,\"mediaType\":\"{INDEX_MT}\",\"manifests\":[");
    for (i, entry) in sorted.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!(
            "{{\"mediaType\":\"{}\",\"digest\":\"{}\",\"size\":{},\"annotations\":{{\"{REF_NAME_ANNOTATION}\":\"{}\"}}}}",
            tebako_json::escape(&entry.media_type),
            tebako_json::escape(&entry.digest),
            entry.size,
            tebako_json::escape(&entry.ref_name),
        ));
    }
    out.push_str("]}");
    out.into_bytes()
}

/// The layout writer: creates the marker, adds artifacts (verbatim
/// manifest bytes or rendered from the §3 model), writes the
/// deterministic `index.json` last.
pub struct LayoutWriter {
    root: PathBuf,
    entries: Vec<IndexDescriptor>,
    tags: BTreeMap<String, String>,
}

impl LayoutWriter {
    /// Start (or reopen) a layout at `root`: writes `oci-layout`, the
    /// blob directory, and — when the layout already carries an
    /// `index.json` — loads its entries so an incremental export keeps
    /// them.
    pub fn create(root: &Path) -> Result<Self, LayoutError> {
        std::fs::create_dir_all(root.join(BLOBS_DIR).join("sha256")).map_err(|e| {
            LayoutError::Malformed {
                where_: root.display().to_string(),
                reason: format!("cannot create the layout directory: {e}"),
            }
        })?;
        let marker = root.join(LAYOUT_FILE);
        let marker_bytes = render_layout_marker();
        if marker.is_file() {
            let existing = std::fs::read(&marker).map_err(|e| LayoutError::Malformed {
                where_: marker.display().to_string(),
                reason: format!("cannot read the layout marker: {e}"),
            })?;
            if existing != marker_bytes {
                return Err(LayoutError::Malformed {
                    where_: marker.display().to_string(),
                    reason: format!(
                        "the existing oci-layout marker is not imageLayoutVersion {LAYOUT_VERSION}"
                    ),
                });
            }
        } else {
            std::fs::write(&marker, &marker_bytes).map_err(|e| LayoutError::Malformed {
                where_: marker.display().to_string(),
                reason: format!("cannot write the layout marker: {e}"),
            })?;
        }
        let mut writer = LayoutWriter {
            root: root.to_path_buf(),
            entries: Vec::new(),
            tags: BTreeMap::new(),
        };
        let index_path = root.join(INDEX_FILE);
        if index_path.is_file() {
            let existing = read_index(root)?;
            for descriptor in existing {
                writer.remember(&descriptor)?;
            }
        }
        Ok(writer)
    }

    fn remember(&mut self, descriptor: &IndexDescriptor) -> Result<(), LayoutError> {
        if let Some(existing) = self.tags.get(&descriptor.ref_name) {
            if existing != &descriptor.digest {
                return Err(LayoutError::Malformed {
                    where_: format!("index entry '{}'", descriptor.ref_name),
                    reason: format!(
                        "the ref name already names manifest {existing}, not {}",
                        descriptor.digest
                    ),
                });
            }
        }
        self.tags
            .insert(descriptor.ref_name.clone(), descriptor.digest.clone());
        self.entries.push(descriptor.clone());
        Ok(())
    }

    /// Add one artifact from the §3 model: the manifest renders
    /// deterministically from `class` + the layer descriptor + the
    /// annotations (+ the optional `subject`).
    pub fn add_artifact(
        &mut self,
        tag: &str,
        class: ArtifactClass,
        annotations: &Annotations,
        layer_bytes: &[u8],
        subject: Option<&Descriptor>,
    ) -> Result<LayoutEntry, LayoutError> {
        let layer = Descriptor {
            media_type: class.layer_media_type().to_string(),
            digest: format!("sha256:{}", sha256_hex(layer_bytes)),
            size: layer_bytes.len() as u64,
        };
        let manifest = Manifest::render_with_subject(class, &layer, annotations, subject).map_err(
            |reason| LayoutError::ArtifactMalformed {
                origin: format!("layout entry '{tag}'"),
                reason,
            },
        )?;
        self.add_manifest(tag, &manifest, layer_bytes)
    }

    /// Add one artifact from ALREADY-RENDERED manifest bytes (an export
    /// from a registry or another layout keeps the served bytes
    /// verbatim — the manifest digest is the write-once comparison key).
    /// The manifest is validated under the §3 shape law and its layer
    /// must match `layer_bytes`; the canonical empty config blob and the
    /// layer blob are placed into the store.
    pub fn add_manifest(
        &mut self,
        tag: &str,
        manifest_bytes: &[u8],
        layer_bytes: &[u8],
    ) -> Result<LayoutEntry, LayoutError> {
        let where_ = format!("layout entry '{tag}'");
        let manifest =
            Manifest::parse(manifest_bytes).map_err(|reason| LayoutError::ArtifactMalformed {
                origin: where_.clone(),
                reason,
            })?;
        let layer = manifest
            .validate_shape(ShapeExpectation::AnyTebako)
            .map_err(|reason| LayoutError::ArtifactMalformed {
                origin: where_.clone(),
                reason,
            })?
            .clone();
        let actual = format!("sha256:{}", sha256_hex(layer_bytes));
        if !actual.eq_ignore_ascii_case(&layer.digest) {
            return Err(LayoutError::DigestMismatch {
                digest: layer.digest.clone(),
                actual,
                where_: where_.clone(),
            });
        }
        if layer_bytes.len() as u64 != layer.size {
            return Err(LayoutError::Malformed {
                where_: where_.clone(),
                reason: format!(
                    "the layer descriptor's size {} disagrees with the {} layer bytes",
                    layer.size,
                    layer_bytes.len()
                ),
            });
        }
        let class = manifest
            .artifact_type
            .as_deref()
            .and_then(ArtifactClass::from_artifact_type)
            .ok_or_else(|| LayoutError::ArtifactMalformed {
                origin: where_.clone(),
                reason: "the manifest carries no tebako artifactType".to_string(),
            })?;
        put_blob(&self.root, b"{}")?;
        put_blob(&self.root, layer_bytes)?;
        let manifest_digest = put_blob(&self.root, manifest_bytes)?;
        let descriptor = IndexDescriptor {
            media_type: MANIFEST_MT.to_string(),
            digest: manifest_digest.clone(),
            size: manifest_bytes.len() as u64,
            ref_name: tag.to_string(),
        };
        self.remember(&descriptor)?;
        Ok(LayoutEntry {
            tag: tag.to_string(),
            class,
            annotations: manifest.annotations,
            manifest: manifest_bytes.to_vec(),
            manifest_digest: manifest_digest
                .strip_prefix("sha256:")
                .unwrap_or(&manifest_digest)
                .to_string(),
            manifest_size: manifest_bytes.len() as u64,
            layer,
            subject: manifest.subject,
        })
    }

    /// Write the deterministic `index.json`. The entries stay sorted by
    /// ref name; duplicate identical entries collapse.
    pub fn finish(mut self) -> Result<Vec<IndexDescriptor>, LayoutError> {
        let mut unique: BTreeMap<String, IndexDescriptor> = BTreeMap::new();
        for entry in self.entries.drain(..) {
            unique.insert(entry.ref_name.clone(), entry);
        }
        let entries: Vec<IndexDescriptor> = unique.into_values().collect();
        let index_path = self.root.join(INDEX_FILE);
        std::fs::write(&index_path, render_index(&entries)).map_err(|e| {
            LayoutError::Malformed {
                where_: index_path.display().to_string(),
                reason: format!("cannot write index.json: {e}"),
            }
        })?;
        Ok(entries)
    }
}

/// Read the layout's `oci-layout` marker and validate its version.
pub fn read_layout_marker(root: &Path) -> Result<(), LayoutError> {
    let path = root.join(LAYOUT_FILE);
    let text = std::fs::read_to_string(&path).map_err(|e| LayoutError::Malformed {
        where_: root.display().to_string(),
        reason: format!(
            "not an OCI image layout: cannot read {LAYOUT_FILE}: {e} (expected an OCI image layout directory — oci-layout, index.json, blobs/)"
        ),
    })?;
    let doc = tebako_json::parse(&text).map_err(|e| LayoutError::Malformed {
        where_: path.display().to_string(),
        reason: format!("the oci-layout marker is not valid JSON: {e}"),
    })?;
    match doc.find("imageLayoutVersion").and_then(|v| v.as_string()) {
        Some(version) if version == LAYOUT_VERSION => Ok(()),
        Some(version) => Err(LayoutError::Malformed {
            where_: path.display().to_string(),
            reason: format!(
                "imageLayoutVersion '{version}' is not the {LAYOUT_VERSION} this toolchain speaks"
            ),
        }),
        None => Err(LayoutError::Malformed {
            where_: path.display().to_string(),
            reason: "the oci-layout marker carries no imageLayoutVersion".to_string(),
        }),
    }
}

/// Parse `index.json` into its descriptor rows (structure only — blob
/// and manifest verification is [`verify`]).
pub fn read_index(root: &Path) -> Result<Vec<IndexDescriptor>, LayoutError> {
    let path = root.join(INDEX_FILE);
    let text = std::fs::read_to_string(&path).map_err(|e| LayoutError::Malformed {
        where_: root.display().to_string(),
        reason: format!("cannot read {INDEX_FILE}: {e}"),
    })?;
    let doc = tebako_json::parse(&text).map_err(|e| LayoutError::Malformed {
        where_: path.display().to_string(),
        reason: format!("index.json is not valid JSON: {e}"),
    })?;
    if doc.find("schemaVersion").and_then(|v| v.as_u64()) != Some(2) {
        return Err(LayoutError::Malformed {
            where_: path.display().to_string(),
            reason: "index.json is not an OCI image index (schemaVersion is not 2)".to_string(),
        });
    }
    if let Some(mt) = doc.find("mediaType").and_then(|v| v.as_string()) {
        if mt != INDEX_MT {
            return Err(LayoutError::UnknownMediaType {
                media_type: mt,
                where_: path.display().to_string(),
            });
        }
    }
    let manifests = match doc.find("manifests") {
        Some(JsonValue::Array(items)) => items,
        _ => {
            return Err(LayoutError::Malformed {
                where_: path.display().to_string(),
                reason: "index.json carries no manifests array".to_string(),
            })
        }
    };
    let mut out = Vec::with_capacity(manifests.len());
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    for (i, item) in manifests.iter().enumerate() {
        let where_ = format!("index.json manifests[{i}]");
        let media_type = item
            .find("mediaType")
            .and_then(|v| v.as_string())
            .ok_or_else(|| LayoutError::Malformed {
                where_: where_.clone(),
                reason: "the descriptor carries no mediaType".to_string(),
            })?;
        if media_type != MANIFEST_MT {
            return Err(LayoutError::UnknownMediaType { media_type, where_ });
        }
        let digest = item
            .find("digest")
            .and_then(|v| v.as_string())
            .ok_or_else(|| LayoutError::Malformed {
                where_: where_.clone(),
                reason: "the descriptor carries no digest".to_string(),
            })?;
        blob_path(root, &digest).map_err(|_| LayoutError::Malformed {
            where_: where_.clone(),
            reason: format!("the descriptor digest '{digest}' is not a sha256:<64 hex> digest"),
        })?;
        let size =
            item.find("size")
                .and_then(|v| v.as_u64())
                .ok_or_else(|| LayoutError::Malformed {
                    where_: where_.clone(),
                    reason: "the descriptor carries no size".to_string(),
                })?;
        let ref_name = item
            .find("annotations")
            .and_then(|a| a.find(REF_NAME_ANNOTATION))
            .and_then(|v| v.as_string())
            .ok_or_else(|| LayoutError::Malformed {
                where_: where_.clone(),
                reason: format!(
                    "the descriptor carries no {REF_NAME_ANNOTATION} annotation — the tag the entry rides"
                ),
            })?;
        if let Some(existing) = seen.insert(ref_name.clone(), digest.clone()) {
            return Err(LayoutError::Malformed {
                where_,
                reason: format!(
                    "the ref name '{ref_name}' names two different manifests ({existing} and {digest})"
                ),
            });
        }
        out.push(IndexDescriptor {
            media_type,
            digest,
            size,
            ref_name,
        });
    }
    Ok(out)
}

/// Verify a layout directory: the marker, `index.json`, every manifest
/// blob (exists, hashes to its digest, matches its size), every
/// manifest's §3 shape, the canonical empty config blob, every layer
/// blob, and the attachment `subject` links (every subject names a
/// manifest the layout carries). Returns the entries sorted by tag.
/// Offline by construction — no transport is ever constructed here.
pub fn verify(root: &Path) -> Result<Vec<LayoutEntry>, LayoutError> {
    read_layout_marker(root)?;
    let descriptors = read_index(root)?;
    let mut manifest_digests: BTreeMap<String, u64> = BTreeMap::new();
    for descriptor in &descriptors {
        let hex = descriptor
            .digest
            .strip_prefix("sha256:")
            .unwrap_or(&descriptor.digest);
        manifest_digests.insert(hex.to_string(), descriptor.size);
    }
    // The canonical empty config blob: present and hashing to the
    // constant every manifest's config descriptor names.
    let empty_hex = EMPTY_CONFIG_DIGEST
        .strip_prefix("sha256:")
        .unwrap_or(EMPTY_CONFIG_DIGEST);
    let empty_path = blob_path(root, EMPTY_CONFIG_DIGEST)?;
    if !empty_path.is_file() {
        return Err(LayoutError::BlobMissing {
            digest: EMPTY_CONFIG_DIGEST.to_string(),
            where_: "the canonical empty config blob".to_string(),
        });
    }
    let (got_hex, _) = hash_file(&empty_path).map_err(|e| LayoutError::Malformed {
        where_: empty_path.display().to_string(),
        reason: format!("cannot read the empty config blob: {e}"),
    })?;
    if got_hex != empty_hex {
        return Err(LayoutError::DigestMismatch {
            digest: EMPTY_CONFIG_DIGEST.to_string(),
            actual: format!("sha256:{got_hex}"),
            where_: empty_path.display().to_string(),
        });
    }
    let mut entries: Vec<LayoutEntry> = Vec::with_capacity(descriptors.len());
    for descriptor in &descriptors {
        let where_ = format!("layout entry '{}'", descriptor.ref_name);
        let manifest_bytes = read_blob(root, &descriptor.digest, descriptor.size, &where_)?;
        let manifest =
            Manifest::parse(&manifest_bytes).map_err(|reason| LayoutError::ArtifactMalformed {
                origin: where_.clone(),
                reason,
            })?;
        let layer = manifest
            .validate_shape(ShapeExpectation::AnyTebako)
            .map_err(|reason| LayoutError::ArtifactMalformed {
                origin: where_.clone(),
                reason,
            })?
            .clone();
        if manifest.config.media_type != EMPTY_CONFIG_MT
            || manifest.config.digest != EMPTY_CONFIG_DIGEST
        {
            return Err(LayoutError::ArtifactMalformed {
                origin: where_.clone(),
                reason: "the config descriptor is not the canonical empty config".to_string(),
            });
        }
        // The layer blob: present, hashing to the layer digest, matching
        // its declared size.
        let layer_where = format!("{where_} layer");
        let layer_path = blob_path(root, &layer.digest)?;
        let layer_hex = layer.digest.strip_prefix("sha256:").unwrap_or("");
        if layer_hex.len() != 64 || !layer_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(LayoutError::ArtifactMalformed {
                origin: where_.clone(),
                reason: format!("the layer digest '{}' is not sha256:<hex>", layer.digest),
            });
        }
        if !layer_path.is_file() {
            return Err(LayoutError::BlobMissing {
                digest: layer.digest.clone(),
                where_: layer_where,
            });
        }
        let (got_hex, size) = hash_file(&layer_path).map_err(|e| LayoutError::Malformed {
            where_: layer_path.display().to_string(),
            reason: format!("cannot read the layer blob: {e}"),
        })?;
        if !got_hex.eq_ignore_ascii_case(layer_hex) {
            return Err(LayoutError::DigestMismatch {
                digest: layer.digest.clone(),
                actual: format!("sha256:{got_hex}"),
                where_: layer_where,
            });
        }
        if size != layer.size {
            return Err(LayoutError::Malformed {
                where_: layer_where,
                reason: format!(
                    "the layer descriptor's size {} disagrees with the blob's {size} bytes",
                    layer.size
                ),
            });
        }
        if let Some(subject) = &manifest.subject {
            let subject_hex = subject.digest.strip_prefix("sha256:").unwrap_or("");
            match manifest_digests.get(subject_hex) {
                Some(size) if *size == subject.size => {}
                Some(size) => {
                    return Err(LayoutError::Malformed {
                        where_: where_.clone(),
                        reason: format!(
                            "the subject descriptor size {} disagrees with the manifest's {size} bytes",
                            subject.size
                        ),
                    })
                }
                None => {
                    return Err(LayoutError::ArtifactMalformed {
                        origin: where_.clone(),
                        reason: format!(
                            "the subject descriptor names manifest {} the layout does not carry — an attachment without its subject is not self-contained",
                            subject.digest
                        ),
                    })
                }
            }
        }
        let class = manifest
            .artifact_type
            .as_deref()
            .and_then(ArtifactClass::from_artifact_type)
            .ok_or_else(|| LayoutError::ArtifactMalformed {
                origin: where_.clone(),
                reason: "the manifest carries no tebako artifactType".to_string(),
            })?;
        let manifest_hex = descriptor
            .digest
            .strip_prefix("sha256:")
            .unwrap_or(&descriptor.digest)
            .to_string();
        entries.push(LayoutEntry {
            tag: descriptor.ref_name.clone(),
            class,
            annotations: manifest.annotations,
            manifest: manifest_bytes,
            manifest_digest: manifest_hex,
            manifest_size: descriptor.size,
            layer,
            subject: manifest.subject,
        });
    }
    entries.sort_by(|a, b| a.tag.cmp(&b.tag));
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tebako-oci-layout-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_writable(path: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        #[cfg(not(unix))]
        {
            let mut perms = std::fs::metadata(path).unwrap().permissions();
            perms.set_readonly(false);
            std::fs::set_permissions(path, perms).unwrap();
        }
    }

    fn payload_annotations(title: &str, name: &str, version: &str) -> Annotations {
        Annotations {
            title: Some(title.to_string()),
            name: Some(name.to_string()),
            version: Some(version.to_string()),
            kind: Some("app".to_string()),
            triplet: Some("universal".to_string()),
            ..Annotations::default()
        }
    }

    #[test]
    fn a_written_layout_is_conformant_and_verifies() {
        let root = tempdir("conformant");
        let mut writer = LayoutWriter::create(&root).unwrap();
        let payload = b"the payload image bytes";
        let entry = writer
            .add_artifact(
                "1.0",
                ArtifactClass::Payload,
                &payload_annotations("tool-1.0.tfs", "tool", "1.0"),
                payload,
                None,
            )
            .unwrap();
        assert_eq!(entry.tag, "1.0");
        assert_eq!(
            entry.layer.digest,
            format!("sha256:{}", sha256_hex(payload))
        );
        writer.finish().unwrap();

        // the layout marker is the canonical JSON object
        assert_eq!(
            std::fs::read_to_string(root.join(LAYOUT_FILE)).unwrap(),
            "{\"imageLayoutVersion\":\"1.0.0\"}\n"
        );
        // the blobs are the empty config `{}`, the layer and the manifest
        let empty = root
            .join(BLOBS_DIR)
            .join("sha256")
            .join(EMPTY_CONFIG_DIGEST.strip_prefix("sha256:").unwrap());
        assert_eq!(std::fs::read(&empty).unwrap(), b"{}");
        let layer_blob = root
            .join(BLOBS_DIR)
            .join("sha256")
            .join(sha256_hex(payload));
        assert_eq!(std::fs::read(&layer_blob).unwrap(), payload);
        // index.json is the image index with the ref-name annotation
        let index = std::fs::read_to_string(root.join(INDEX_FILE)).unwrap();
        assert!(index.contains(INDEX_MT));
        assert!(index.contains("\"org.opencontainers.image.ref.name\":\"1.0\""));

        let entries = verify(&root).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].class, ArtifactClass::Payload);
        assert_eq!(entries[0].tag, "1.0");
        assert_eq!(entries[0].annotations.name.as_deref(), Some("tool"));
        assert_eq!(entries[0].manifest_digest, sha256_hex(&entries[0].manifest));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_index_and_manifest_render_deterministically() {
        let root_a = tempdir("det-a");
        let root_b = tempdir("det-b");
        for root in [&root_a, &root_b] {
            let mut writer = LayoutWriter::create(root).unwrap();
            // added in one order on A, the reverse on B — same bytes
            if root == &root_a {
                writer
                    .add_artifact(
                        "1.0",
                        ArtifactClass::Payload,
                        &payload_annotations("tool-1.0.tfs", "tool", "1.0"),
                        b"payload",
                        None,
                    )
                    .unwrap();
                writer
                    .add_artifact(
                        "sha256-beef.asc",
                        ArtifactClass::Signature,
                        &Annotations {
                            title: Some("tool-1.0.tfs.asc".to_string()),
                            signature_keyid: Some("abc".to_string()),
                            signature_subject: Some(format!("sha256:{}", "b".repeat(64))),
                            ..Annotations::default()
                        },
                        b"the asc bytes",
                        None,
                    )
                    .unwrap();
            } else {
                writer
                    .add_artifact(
                        "sha256-beef.asc",
                        ArtifactClass::Signature,
                        &Annotations {
                            title: Some("tool-1.0.tfs.asc".to_string()),
                            signature_keyid: Some("abc".to_string()),
                            signature_subject: Some(format!("sha256:{}", "b".repeat(64))),
                            ..Annotations::default()
                        },
                        b"the asc bytes",
                        None,
                    )
                    .unwrap();
                writer
                    .add_artifact(
                        "1.0",
                        ArtifactClass::Payload,
                        &payload_annotations("tool-1.0.tfs", "tool", "1.0"),
                        b"payload",
                        None,
                    )
                    .unwrap();
            }
            writer.finish().unwrap();
        }
        assert_eq!(
            std::fs::read(root_a.join(INDEX_FILE)).unwrap(),
            std::fs::read(root_b.join(INDEX_FILE)).unwrap()
        );
        let _ = std::fs::remove_dir_all(&root_a);
        let _ = std::fs::remove_dir_all(&root_b);
    }

    #[test]
    fn a_tampered_blob_is_the_named_digest_mismatch() {
        let root = tempdir("tampered");
        let mut writer = LayoutWriter::create(&root).unwrap();
        writer
            .add_artifact(
                "1.0",
                ArtifactClass::Payload,
                &payload_annotations("tool-1.0.tfs", "tool", "1.0"),
                b"the payload image bytes",
                None,
            )
            .unwrap();
        writer.finish().unwrap();
        // flip a byte in the layer blob under its content address
        let blob = root
            .join(BLOBS_DIR)
            .join("sha256")
            .join(sha256_hex(b"the payload image bytes"));
        make_writable(&blob);
        std::fs::write(&blob, b"the payload image bytez").unwrap();
        let err = verify(&root).unwrap_err();
        assert_eq!(err.class(), "Sha256Mismatch");
        assert!(err.to_string().contains("Sha256Mismatch"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_tampered_manifest_is_the_named_digest_mismatch() {
        let root = tempdir("tampered-manifest");
        let mut writer = LayoutWriter::create(&root).unwrap();
        let entry = writer
            .add_artifact(
                "1.0",
                ArtifactClass::Payload,
                &payload_annotations("tool-1.0.tfs", "tool", "1.0"),
                b"payload",
                None,
            )
            .unwrap();
        writer.finish().unwrap();
        let manifest_blob = root
            .join(BLOBS_DIR)
            .join("sha256")
            .join(&entry.manifest_digest);
        make_writable(&manifest_blob);
        let mut bytes = std::fs::read(&manifest_blob).unwrap();
        let pos = bytes.windows(4).position(|w| w == b"tool").unwrap();
        bytes[pos..pos + 4].copy_from_slice(b"t00l");
        std::fs::write(&manifest_blob, &bytes).unwrap();
        let err = verify(&root).unwrap_err();
        assert_eq!(err.class(), "Sha256Mismatch");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_missing_blob_is_the_named_blob_missing() {
        let root = tempdir("missing");
        let mut writer = LayoutWriter::create(&root).unwrap();
        writer
            .add_artifact(
                "1.0",
                ArtifactClass::Payload,
                &payload_annotations("tool-1.0.tfs", "tool", "1.0"),
                b"payload",
                None,
            )
            .unwrap();
        writer.finish().unwrap();
        let blob = root
            .join(BLOBS_DIR)
            .join("sha256")
            .join(sha256_hex(b"payload"));
        make_writable(&blob);
        std::fs::remove_file(&blob).unwrap();
        let err = verify(&root).unwrap_err();
        assert_eq!(err.class(), "OciLayoutBlobMissing");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_unknown_media_type_is_named() {
        let root = tempdir("unknown-mt");
        let mut writer = LayoutWriter::create(&root).unwrap();
        let entry = writer
            .add_artifact(
                "1.0",
                ArtifactClass::Payload,
                &payload_annotations("tool-1.0.tfs", "tool", "1.0"),
                b"payload",
                None,
            )
            .unwrap();
        writer.finish().unwrap();
        // rewrite index.json with a foreign media type
        let index = std::fs::read_to_string(root.join(INDEX_FILE)).unwrap();
        let replaced = index.replace(MANIFEST_MT, "application/vnd.example.other+json");
        assert_ne!(index, replaced);
        std::fs::write(root.join(INDEX_FILE), replaced).unwrap();
        let err = verify(&root).unwrap_err();
        assert_eq!(err.class(), "OciLayoutUnknownMediaType");
        assert!(err
            .to_string()
            .contains("application/vnd.example.other+json"));
        // restore so the manifest blob cleanup is not needed
        std::fs::write(root.join(INDEX_FILE), &index).unwrap();
        assert_eq!(
            verify(&root).unwrap()[0].manifest_digest,
            entry.manifest_digest
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_directory_that_is_not_a_layout_is_malformed() {
        let root = tempdir("not-a-layout");
        let err = verify(&root).unwrap_err();
        assert_eq!(err.class(), "OciLayoutMalformed");
        assert!(err.to_string().contains("not an OCI image layout"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_attachment_requires_its_subject_manifest_in_the_layout() {
        let root = tempdir("attachment");
        let mut writer = LayoutWriter::create(&root).unwrap();
        let subject = Descriptor {
            media_type: MANIFEST_MT.to_string(),
            digest: format!("sha256:{}", "c".repeat(64)),
            size: 10,
        };
        let annotations = Annotations {
            title: Some("tool.cdx.json".to_string()),
            sbom_subject: Some(subject.digest.clone()),
            ..Annotations::default()
        };
        writer
            .add_artifact(
                "sha256-cc.sbom.cdx.json",
                ArtifactClass::Sbom,
                &annotations,
                b"{}",
                Some(&subject),
            )
            .unwrap();
        writer.finish().unwrap();
        let err = verify(&root).unwrap_err();
        assert_eq!(err.class(), "OciArtifactMalformed");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_signature_artifact_round_trips_verbatim_through_add_manifest() {
        let root = tempdir("verbatim");
        let mut writer = LayoutWriter::create(&root).unwrap();
        let payload = b"payload bytes";
        let payload_entry = writer
            .add_artifact(
                "1.0",
                ArtifactClass::Payload,
                &payload_annotations("tool-1.0.tfs", "tool", "1.0"),
                payload,
                None,
            )
            .unwrap();
        // an asc rendered by the §3 model, then added from its bytes
        let asc = b"-----BEGIN PGP SIGNATURE-----\n";
        let asc_layer = Descriptor {
            media_type: ArtifactClass::Signature.layer_media_type().to_string(),
            digest: format!("sha256:{}", sha256_hex(asc)),
            size: asc.len() as u64,
        };
        let asc_annotations = Annotations {
            title: Some("tool-1.0.tfs.asc".to_string()),
            signature_keyid: Some("0123456789abcdef".to_string()),
            signature_subject: Some(format!("sha256:{}", sha256_hex(payload))),
            ..Annotations::default()
        };
        let manifest =
            Manifest::render(ArtifactClass::Signature, &asc_layer, &asc_annotations).unwrap();
        let tag = crate::signature_tag(&sha256_hex(payload));
        let added = writer.add_manifest(&tag, &manifest, asc).unwrap();
        writer.finish().unwrap();
        let entries = verify(&root).unwrap();
        assert_eq!(entries.len(), 2);
        let by_tag: BTreeMap<&str, &LayoutEntry> =
            entries.iter().map(|e| (e.tag.as_str(), e)).collect();
        assert_eq!(by_tag["1.0"].class, ArtifactClass::Payload);
        assert_eq!(by_tag[tag.as_str()].class, ArtifactClass::Signature);
        assert_eq!(by_tag[tag.as_str()].manifest, manifest);
        assert_eq!(added.manifest_digest, sha256_hex(&manifest));
        assert_ne!(added.manifest_digest, payload_entry.manifest_digest);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn duplicate_ref_names_with_different_manifests_are_malformed() {
        let root = tempdir("dup");
        let mut writer = LayoutWriter::create(&root).unwrap();
        writer
            .add_artifact(
                "1.0",
                ArtifactClass::Payload,
                &payload_annotations("a.tfs", "a", "1.0"),
                b"payload one",
                None,
            )
            .unwrap();
        let err = writer
            .add_artifact(
                "1.0",
                ArtifactClass::Payload,
                &payload_annotations("b.tfs", "b", "1.0"),
                b"payload two",
                None,
            )
            .unwrap_err();
        assert_eq!(err.class(), "OciLayoutMalformed");
        let _ = std::fs::remove_dir_all(&root);
    }
}
