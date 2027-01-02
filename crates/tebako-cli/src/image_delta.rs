//! Image deltas (spec 55): content-defined chunking + a signed,
//! content-addressed delta that reconstructs one single-file artifact (a
//! payload image, a pressed package) from a previous one.
//!
//! The lane is the update half of content addressing: a re-press of a
//! changed tree produces an image that shares most of its bytes with the
//! previous image, [`tpkg::cdc`] cuts both by content-defined boundaries,
//! and a chunk the target shares with the base is named by its base offset
//! instead of being copied. Only the chunks the target has and the base
//! lacks travel as blobs under `chunks/sha256/<sha256>`.
//!
//! ```text
//! <delta>/
//!   IMAGE-DELTA.yaml                   the schema-1 manifest (below)
//!   chunks/sha256/<sha256>             one blob per ADDED chunk
//!   signatures/IMAGE-DELTA.yaml.asc    classical detached arm
//!   signatures/IMAGE-DELTA.yaml.pqc.asc PQC (composite) detached arm
//! ```
//!
//! **Relationship to the bundle delta (spec 50).** The bundle delta is
//! file-scoped: it diffs two verified bundle TREES and carries changed
//! files whole. This delta is chunk-scoped over ONE FILE — a payload image
//! or a pressed package changes a compression stream, not a tree, so a
//! file-level diff would carry the whole artifact. It reuses the bundle
//! delta's rules and its code: both signature arms mandatory (classical +
//! PQC) through the one signing lane, blobs at content addresses, the base
//! identity pinned and refused by name when wrong, the delta root closed
//! against unexpected files, and the arms verified by the one verifier
//! (`bundle::verify_manifest_arms`).
//!
//! **What applies, and when.** Everything is checked before the first byte
//! is written: the manifest parses, its schema is 1, every blob hashes to
//! its pinned digest and length, the base artifact hashes to the pinned
//! base digest, and the assembled target hashes to the pinned target
//! digest. The output is then written to a temporary sibling and renamed
//! into place — a refused delta leaves any existing file at the output
//! path byte-identical, and a failed write leaves no partial artifact.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::bundle::{
    fresh_staging_dir, verify_manifest_arms, verify_manifest_layout, ArmDoc, DeltaGenerator,
    DeltaSignatures, SignerDoc,
};
use crate::compliance::SigningKeys;
use crate::error::TebakoError;

/// The image delta manifest's file name (YAML, schema 1).
pub const IMAGE_DELTA_FILE: &str = "IMAGE-DELTA.yaml";
/// The image delta manifest's schema version.
pub const IMAGE_DELTA_SCHEMA_VERSION: u32 = 1;
/// The chunking algorithm the manifest names (the one owner is
/// [`tpkg::cdc`]; any other spelling is a named refusal).
pub const CDC_ALGORITHM: &str = "gear-cdc-1";
/// The content-addressed chunk directory, relative to the delta root.
const CHUNK_DIR: &str = "chunks/sha256";
/// Usage/authoring failures (spec 06 §4).
const EX_TEBAKO_USAGE: i32 = 65;
/// Integrity failures (a wrong base, a tampered delta).
const EX_TEBAKO_INTEGRITY: i32 = 70;
/// The signature-failure class (spec 06 §4).
const EX_TEBAKO_SIGNATURE: i32 = 71;

fn usage_error(message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, EX_TEBAKO_USAGE)
}
fn io_error(message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, EX_TEBAKO_USAGE)
}
fn integrity_error(message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, EX_TEBAKO_INTEGRITY)
}

/// One artifact identity the delta binds (the base or the target file).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Endpoint {
    image_sha256: String,
    size: u64,
}

/// The `chunking:` block: the algorithm name plus the parameters the delta
/// was cut with, so applying never re-chunks and a later default change
/// cannot orphan an existing delta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ChunkingDoc {
    algorithm: String,
    min: u32,
    avg: u32,
    max: u32,
}

impl ChunkingDoc {
    fn of(params: tpkg::CdcParams) -> Self {
        ChunkingDoc {
            algorithm: CDC_ALGORITHM.to_string(),
            min: params.min,
            avg: params.avg,
            max: params.max,
        }
    }

    fn params(&self) -> tpkg::CdcParams {
        tpkg::CdcParams {
            min: self.min,
            avg: self.avg,
            max: self.max,
        }
    }
}

/// One row of the target recipe: a chunk reused from the base (its bytes
/// live at `base_offset` in the base artifact) or added as a blob.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ChunkRow {
    /// `reuse` or `add`.
    op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base_offset: Option<u64>,
    length: u64,
    sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    blob: Option<String>,
}

/// The image delta manifest (`IMAGE-DELTA.yaml`, schema 1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ImageDeltaDoc {
    image_delta_schema: u32,
    generated_at: String,
    generator: DeltaGenerator,
    chunking: ChunkingDoc,
    base: Endpoint,
    target: Endpoint,
    chunks: Vec<ChunkRow>,
    reused_chunks: u64,
    added_chunks: u64,
    reused_bytes: u64,
    added_bytes: u64,
    signed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    signer: Option<SignerDoc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    signatures: Option<DeltaSignatures>,
}

/// The inputs of one `tebako delta create` run.
pub struct ImageDeltaRequest<'a> {
    /// The base artifact (the previous image / pressed package).
    pub old: &'a Path,
    /// The target artifact (the new image / pressed package).
    pub new: &'a Path,
    /// The output directory (must not exist — a delta never overwrites).
    pub output: &'a Path,
    /// The signing keys (both arms are required for a delta).
    pub keys: &'a SigningKeys,
}

/// What a delta run produced, and how much of the target it carries.
#[derive(Debug, Clone)]
pub struct ImageDeltaOutcome {
    pub dir: PathBuf,
    pub base_sha256: String,
    pub target_sha256: String,
    pub base_size: u64,
    pub target_size: u64,
    pub reused_chunks: u64,
    pub added_chunks: u64,
    pub reused_bytes: u64,
    pub added_bytes: u64,
    /// The bytes of the delta directory itself (manifest, added chunk
    /// blobs and the two signature arms) — what an update transfers.
    pub delta_bytes: u64,
    pub keyid: String,
    pub pqc_keyid: String,
}

impl ImageDeltaOutcome {
    /// The transfer ratio: the delta directory's bytes over the target
    /// artifact's bytes (≤ 1.0 means the delta is smaller than the image;
    /// a small edit lands far below the acceptance's 20 %).
    pub fn transfer_ratio(&self) -> f64 {
        if self.target_size == 0 {
            return 0.0;
        }
        self.delta_bytes as f64 / self.target_size as f64
    }

    /// The one-line report the CLI prints.
    pub fn summary_line(&self) -> String {
        format!(
            "delta {} ({} of {} added chunks, {} of {} bytes transferred — {:.1} % of the target)",
            self.dir.display(),
            self.added_chunks,
            self.added_chunks + self.reused_chunks,
            self.delta_bytes,
            self.target_size,
            self.transfer_ratio() * 100.0
        )
    }
}

/// What a verified delta says about itself.
#[derive(Debug, Clone)]
pub struct ImageDeltaReport {
    pub dir: PathBuf,
    pub base_sha256: String,
    pub target_sha256: String,
    pub base_size: u64,
    pub target_size: u64,
    pub chunks: u64,
    pub reused_chunks: u64,
    pub added_chunks: u64,
    pub reused_bytes: u64,
    pub added_bytes: u64,
    pub keyid: String,
    pub pqc_keyid: String,
}

impl ImageDeltaReport {
    pub fn summary(&self) -> String {
        format!(
            "image delta {} verified: {} → {} ({} chunks: {} reused, {} added; {} bytes carried of {} — {:.1} %)",
            self.dir.display(),
            self.base_sha256,
            self.target_sha256,
            self.chunks,
            self.reused_chunks,
            self.added_chunks,
            self.added_bytes,
            self.target_size,
            self.transfer_ratio() * 100.0
        )
    }

    pub fn transfer_ratio(&self) -> f64 {
        if self.target_size == 0 {
            return 0.0;
        }
        self.added_bytes as f64 / self.target_size as f64
    }
}

/// What an applied delta produced.
#[derive(Debug, Clone)]
pub struct ImageApplyOutcome {
    pub output: PathBuf,
    pub sha256: String,
    pub size: u64,
    pub chunks: u64,
    pub reused_chunks: u64,
    pub added_chunks: u64,
    pub reused_bytes: u64,
    pub added_bytes: u64,
}

impl ImageApplyOutcome {
    pub fn summary(&self) -> String {
        format!(
            "reconstructed {} ({} bytes, sha256 {}) from {} chunks: {} reused, {} added",
            self.output.display(),
            self.size,
            self.sha256,
            self.chunks,
            self.reused_chunks,
            self.added_chunks
        )
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    tebako_resolve::sha256_hex(bytes)
}

fn read_artifact(path: &Path, what: &str) -> Result<Vec<u8>, TebakoError> {
    let meta = std::fs::metadata(path)
        .map_err(|e| io_error(format!("cannot read the {what} {}: {e}", path.display())))?;
    if !meta.is_file() {
        return Err(io_error(format!(
            "the {what} {} is not a regular file",
            path.display()
        )));
    }
    std::fs::read(path)
        .map_err(|e| io_error(format!("cannot read the {what} {}: {e}", path.display())))
}

fn write_doc(path: &Path, doc: &ImageDeltaDoc) -> Result<(), TebakoError> {
    let text = serde_norway::to_string(doc)
        .map_err(|e| usage_error(format!("cannot render {}: {e}", path.display())))?;
    std::fs::write(path, text)
        .map_err(|e| io_error(format!("cannot write {}: {e}", path.display())))
}

/// The directory's own byte count (what a transfer carries).
fn dir_bytes(root: &Path) -> Result<u64, TebakoError> {
    let mut total = 0u64;
    for (path, kind) in tebako_verify::bundle::walk_tree(root, None)? {
        if let tebako_verify::bundle::TreeKind::File { size, .. } = kind {
            let _ = path;
            total += size;
        }
    }
    Ok(total)
}

/// `tebako delta create <old> <new> --output <dir>` (spec 55 §3): a
/// signed, content-addressed delta carrying only the chunks the new
/// artifact has and the old one lacks.
pub fn create(req: &ImageDeltaRequest, home: &Path) -> Result<ImageDeltaOutcome, TebakoError> {
    if !req.keys.classical_requested() {
        return Err(usage_error(
            "image delta must be signed with both arms (classical + PQC): pass --key <keyid> or --key-file <path> with a dual-mode (PQC-capable) key, or --pqc-key/--pqc-key-file",
        ));
    }
    let output = req.output;
    if output.exists() {
        return Err(usage_error(format!(
            "delta output {} already exists — choose an empty path (a delta never overwrites)",
            output.display()
        )));
    }
    let base = read_artifact(req.old, "base artifact")?;
    let target = read_artifact(req.new, "target artifact")?;
    let base_sha = sha256_hex(&base);
    let target_sha = sha256_hex(&target);
    let params = tpkg::CdcParams::IMAGE;
    let base_chunks = tpkg::cdc::chunk_ranges(&base, &params);
    let target_chunks = tpkg::cdc::chunk_ranges(&target, &params);
    // The base index: content digest → the chunk's range. First occurrence
    // wins so the emitted offsets are deterministic.
    let mut base_index: BTreeMap<String, tpkg::ChunkRange> = BTreeMap::new();
    for range in &base_chunks {
        let bytes = slice(&base, *range);
        base_index.entry(sha256_hex(bytes)).or_insert(*range);
    }
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .map_err(|e| io_error(format!("cannot create {}: {e}", parent.display())))?;
    let staging = fresh_staging_dir(parent, "image-delta")?;
    let result = (|| -> Result<ImageDeltaOutcome, TebakoError> {
        let mut rows: Vec<ChunkRow> = Vec::with_capacity(target_chunks.len());
        let mut reused_chunks = 0u64;
        let mut added_chunks = 0u64;
        let mut reused_bytes = 0u64;
        let mut added_bytes = 0u64;
        for range in &target_chunks {
            let bytes = slice(&target, *range);
            let sha = sha256_hex(bytes);
            match base_index.get(&sha) {
                Some(base_range) => {
                    rows.push(ChunkRow {
                        op: "reuse".to_string(),
                        base_offset: Some(base_range.offset),
                        length: base_range.length,
                        sha256: sha,
                        blob: None,
                    });
                    reused_chunks += 1;
                    reused_bytes += base_range.length;
                }
                None => {
                    let rel = format!("{CHUNK_DIR}/{sha}");
                    let blob = staging.join(&rel);
                    if let Some(dir) = blob.parent() {
                        std::fs::create_dir_all(dir).map_err(|e| {
                            io_error(format!("cannot create {}: {e}", dir.display()))
                        })?;
                    }
                    if !blob.is_file() {
                        std::fs::write(&blob, bytes).map_err(|e| {
                            io_error(format!("cannot write {}: {e}", blob.display()))
                        })?;
                    }
                    rows.push(ChunkRow {
                        op: "add".to_string(),
                        base_offset: None,
                        length: range.length,
                        sha256: sha,
                        blob: Some(rel),
                    });
                    added_chunks += 1;
                    added_bytes += range.length;
                }
            }
        }
        let mut doc = ImageDeltaDoc {
            image_delta_schema: IMAGE_DELTA_SCHEMA_VERSION,
            generated_at: crate::reproducible_stamp(),
            generator: DeltaGenerator {
                name: "tebako".to_string(),
                version: env!("CARGO_PKG_VERSION").to_string(),
            },
            chunking: ChunkingDoc::of(params),
            base: Endpoint {
                image_sha256: base_sha.clone(),
                size: base.len() as u64,
            },
            target: Endpoint {
                image_sha256: target_sha.clone(),
                size: target.len() as u64,
            },
            chunks: rows,
            reused_chunks,
            added_chunks,
            reused_bytes,
            added_bytes,
            signed: true,
            signer: None,
            signatures: None,
        };
        let manifest_path = staging.join(IMAGE_DELTA_FILE);
        write_doc(&manifest_path, &doc)?;
        // Pass 1 learns the signer keyids; pass 2 signs the final bytes
        // (the manifest records its own arms — the compliance bundle's and
        // the bundle delta's pattern).
        let first = crate::compliance::sign_paths_with(
            home,
            req.keys,
            std::slice::from_ref(&manifest_path),
        )?;
        let Some(pqc_keyid) = first.pqc_keyid.clone() else {
            let _ = std::fs::remove_file(
                manifest_path.with_file_name(format!("{IMAGE_DELTA_FILE}.asc")),
            );
            return Err(TebakoError::new(
                format!(
                    "image delta must be signed with both arms (classical + PQC): the signing key {} carries no PQC arm — use a dual-mode key or pass --pqc-key/--pqc-key-file",
                    first.keyid
                ),
                EX_TEBAKO_SIGNATURE,
            ));
        };
        let arms = vec![
            ArmDoc {
                path: crate::compliance::signature_path_for(IMAGE_DELTA_FILE, false),
                arm: "classical".to_string(),
                keyid: first.keyid.clone(),
                covers: IMAGE_DELTA_FILE.to_string(),
            },
            ArmDoc {
                path: crate::compliance::signature_path_for(IMAGE_DELTA_FILE, true),
                arm: "pqc".to_string(),
                keyid: pqc_keyid.clone(),
                covers: IMAGE_DELTA_FILE.to_string(),
            },
        ];
        doc.signer = Some(SignerDoc {
            keyid: first.keyid.clone(),
            pqc_keyid: Some(pqc_keyid.clone()),
        });
        doc.signatures = Some(DeltaSignatures { arms });
        write_doc(&manifest_path, &doc)?;
        let second = crate::compliance::sign_paths_with(
            home,
            req.keys,
            std::slice::from_ref(&manifest_path),
        )?;
        if second.keyid != first.keyid || second.pqc_keyid.as_deref() != Some(pqc_keyid.as_str()) {
            return Err(TebakoError::new(
                "image delta: the signing key resolved differently on the second signing pass — refusing to emit",
                EX_TEBAKO_SIGNATURE,
            ));
        }
        crate::compliance::move_signature_pair(&staging, IMAGE_DELTA_FILE, true)?;
        Ok(ImageDeltaOutcome {
            dir: output.to_path_buf(),
            base_sha256: base_sha.clone(),
            target_sha256: target_sha.clone(),
            base_size: base.len() as u64,
            target_size: target.len() as u64,
            reused_chunks,
            added_chunks,
            reused_bytes,
            added_bytes,
            delta_bytes: 0,
            keyid: first.keyid,
            pqc_keyid,
        })
    })();
    let mut outcome = match result {
        Ok(outcome) => outcome,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e);
        }
    };
    outcome.delta_bytes = dir_bytes(&staging)?;
    std::fs::rename(&staging, output).map_err(|e| {
        let _ = std::fs::remove_dir_all(&staging);
        io_error(format!(
            "cannot place the delta at {}: {e}",
            output.display()
        ))
    })?;
    Ok(outcome)
}

fn slice(bytes: &[u8], range: tpkg::ChunkRange) -> &[u8] {
    let start = range.offset as usize;
    let end = start + range.length as usize;
    &bytes[start..end]
}

fn read_doc(delta_root: &Path) -> Result<ImageDeltaDoc, TebakoError> {
    let path = delta_root.join(IMAGE_DELTA_FILE);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        usage_error(format!(
            "image delta manifest {} is unreadable: {e}",
            path.display()
        ))
    })?;
    let doc: ImageDeltaDoc = serde_norway::from_str(&text).map_err(|e| {
        usage_error(format!(
            "image delta manifest {} does not parse: {e}",
            path.display()
        ))
    })?;
    if doc.image_delta_schema != IMAGE_DELTA_SCHEMA_VERSION {
        return Err(usage_error(format!(
            "image delta manifest {} carries image_delta_schema {} — this tebako reads {IMAGE_DELTA_SCHEMA_VERSION}",
            path.display(),
            doc.image_delta_schema
        )));
    }
    Ok(doc)
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The manifest's internal rules, checked before any digest work: the
/// chunking block names the one algorithm with valid parameters, every row
/// is a well-formed `reuse` or `add`, blobs are content-addressed at
/// `chunks/sha256/<sha256>`, and the recorded counts are the chunk list's.
fn validate_doc(doc: &ImageDeltaDoc) -> Result<(), TebakoError> {
    if doc.chunking.algorithm != CDC_ALGORITHM {
        return Err(usage_error(format!(
            "image delta manifest names chunking algorithm '{}' — this tebako cuts and reads '{CDC_ALGORITHM}'",
            doc.chunking.algorithm
        )));
    }
    doc.chunking
        .params()
        .validate()
        .map_err(|e| usage_error(format!("image delta manifest: {e}")))?;
    if !is_sha256_hex(&doc.base.image_sha256) || !is_sha256_hex(&doc.target.image_sha256) {
        return Err(usage_error(
            "image delta manifest carries a malformed base or target sha256",
        ));
    }
    let mut reused_chunks = 0u64;
    let mut added_chunks = 0u64;
    let mut reused_bytes = 0u64;
    let mut added_bytes = 0u64;
    let mut total = 0u64;
    for (index, row) in doc.chunks.iter().enumerate() {
        if !is_sha256_hex(&row.sha256) {
            return Err(usage_error(format!(
                "image delta chunk {index} carries a malformed sha256 '{}'",
                row.sha256
            )));
        }
        if row.length == 0 {
            return Err(usage_error(format!(
                "image delta chunk {index} is empty — a chunk carries at least one byte"
            )));
        }
        match row.op.as_str() {
            "reuse" => {
                if row.base_offset.is_none() || row.blob.is_some() {
                    return Err(usage_error(format!(
                        "image delta chunk {index} (op reuse) must carry a base_offset and no blob"
                    )));
                }
                reused_chunks += 1;
                reused_bytes += row.length;
            }
            "add" => {
                let expected = format!("{CHUNK_DIR}/{}", row.sha256);
                if row.base_offset.is_some() || row.blob.as_deref() != Some(expected.as_str()) {
                    return Err(usage_error(format!(
                        "image delta chunk {index} (op add) must carry its blob at '{expected}' and no base_offset"
                    )));
                }
                added_chunks += 1;
                added_bytes += row.length;
            }
            other => {
                return Err(usage_error(format!(
                    "image delta chunk {index} carries unknown op '{other}' (expected reuse or add)"
                )))
            }
        }
        total = total.saturating_add(row.length);
    }
    if total != doc.target.size {
        return Err(integrity_error(format!(
            "image delta manifest's chunk list sums to {total} bytes but it pins a target of {} bytes — the manifest is inconsistent",
            doc.target.size
        )));
    }
    if reused_chunks != doc.reused_chunks
        || added_chunks != doc.added_chunks
        || reused_bytes != doc.reused_bytes
        || added_bytes != doc.added_bytes
    {
        return Err(integrity_error(format!(
            "image delta manifest records {}/{} reused and {}/{} added chunks/bytes but its chunk list holds {reused_chunks}/{reused_bytes} reused and {added_chunks}/{added_bytes} added — the manifest is inconsistent",
            doc.reused_chunks, doc.reused_bytes, doc.added_chunks, doc.added_bytes
        )));
    }
    Ok(())
}

/// Every referenced chunk is checked against its content address: an
/// added chunk's blob must exist, hash to its pinned digest and match its
/// pinned length; a reused chunk's base range must lie inside the pinned
/// base.
fn verify_chunks(delta_root: &Path, doc: &ImageDeltaDoc) -> Result<(), TebakoError> {
    for (index, row) in doc.chunks.iter().enumerate() {
        match row.op.as_str() {
            "add" => {
                let rel = row.blob.as_deref().unwrap_or_default();
                let path = delta_root.join(rel);
                let bytes = std::fs::read(&path).map_err(|e| {
                    integrity_error(format!(
                        "image delta chunk {rel} is missing or unreadable: {e}"
                    ))
                })?;
                let actual = sha256_hex(&bytes);
                if !actual.eq_ignore_ascii_case(&row.sha256) {
                    return Err(integrity_error(format!(
                        "image delta chunk {rel} hashes to {actual} but the manifest pins {} — the delta is tampered or incomplete",
                        row.sha256
                    )));
                }
                if bytes.len() as u64 != row.length {
                    return Err(integrity_error(format!(
                        "image delta chunk {rel} is {} bytes but the manifest pins {}",
                        bytes.len(),
                        row.length
                    )));
                }
            }
            "reuse" => {
                let offset = row.base_offset.unwrap_or_default();
                let end = offset.checked_add(row.length).ok_or_else(|| {
                    integrity_error(format!(
                        "image delta chunk {index} (op reuse) overflows its base range (offset {offset}, length {})",
                        row.length
                    ))
                })?;
                if end > doc.base.size {
                    return Err(integrity_error(format!(
                        "image delta chunk {index} (op reuse) reads base bytes {offset}..{end} but the pinned base is {} bytes — the manifest does not describe this base",
                        doc.base.size
                    )));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// The delta root holds only the manifest, the declared arms and the
/// blobs the manifest references — a stray file or a symlink fails closed.
fn verify_completeness(delta_root: &Path, doc: &ImageDeltaDoc) -> Result<(), TebakoError> {
    let mut allowed: BTreeSet<String> = BTreeSet::new();
    allowed.insert(IMAGE_DELTA_FILE.to_string());
    for row in &doc.chunks {
        if let Some(blob) = &row.blob {
            allowed.insert(blob.clone());
        }
    }
    if let Some(signatures) = &doc.signatures {
        for arm in &signatures.arms {
            allowed.insert(arm.path.clone());
        }
    }
    verify_manifest_layout(delta_root, &allowed, "image delta")
}

/// Parse, validate, and verify a delta directory: the manifest, both
/// signature arms against the trusted keyring, the layout, and every
/// chunk digest. Nothing about the base file is read here.
///
/// The arms are verified BEFORE the manifest's own rules are interpreted:
/// a tampered manifest must fail as a bad signature (71), never as a
/// coincidentally-invalid row (65).
fn load_verified(
    delta_root: &Path,
    home: &Path,
) -> Result<(ImageDeltaDoc, ImageDeltaReport), TebakoError> {
    let doc = read_doc(delta_root)?;
    verify_manifest_arms(
        delta_root,
        &crate::bundle::ManifestArms {
            what: "image delta",
            family: "image delta",
            manifest_file: IMAGE_DELTA_FILE,
            signed: doc.signed,
            signer: doc.signer.as_ref(),
            signatures: doc.signatures.as_ref(),
        },
        home,
    )?;
    validate_doc(&doc)?;
    verify_completeness(delta_root, &doc)?;
    verify_chunks(delta_root, &doc)?;
    let signer = doc.signer.clone().unwrap_or(SignerDoc {
        keyid: String::new(),
        pqc_keyid: None,
    });
    let report = ImageDeltaReport {
        dir: delta_root.to_path_buf(),
        base_sha256: doc.base.image_sha256.clone(),
        target_sha256: doc.target.image_sha256.clone(),
        base_size: doc.base.size,
        target_size: doc.target.size,
        chunks: doc.chunks.len() as u64,
        reused_chunks: doc.reused_chunks,
        added_chunks: doc.added_chunks,
        reused_bytes: doc.reused_bytes,
        added_bytes: doc.added_bytes,
        keyid: signer.keyid,
        pqc_keyid: signer.pqc_keyid.unwrap_or_default(),
    };
    Ok((doc, report))
}

/// `tebako delta verify <delta-dir>` (spec 55 §4): verify the delta
/// offline against the trusted keyring — schema, both arms, layout, and
/// every added chunk's digest. The base artifact is not needed (and not
/// hashed); the returned report pins the base digest the delta expects.
pub fn verify(delta: &Path, home: &Path) -> Result<ImageDeltaReport, TebakoError> {
    let (_, report) = load_verified(delta, home)?;
    Ok(report)
}

/// `tebako delta apply <old> <delta-dir> --output <new>` (spec 55 §4):
/// reconstruct the target artifact from the base and the delta, checking
/// the base digest, every chunk digest and the assembled target digest
/// BEFORE the output path is touched; the write is a temporary sibling
/// renamed into place.
pub fn apply(
    base: &Path,
    delta: &Path,
    output: &Path,
    home: &Path,
) -> Result<ImageApplyOutcome, TebakoError> {
    let (doc, report) = load_verified(delta, home)?;
    let base_bytes = read_artifact(base, "base artifact")?;
    let base_sha = sha256_hex(&base_bytes);
    if base_bytes.len() as u64 != doc.base.size
        || !base_sha.eq_ignore_ascii_case(&doc.base.image_sha256)
    {
        return Err(integrity_error(format!(
            "image delta base digest mismatch: {} is {base_sha} ({} bytes) but the delta was built for {} ({} bytes) — refusing to apply a delta to a different base",
            base.display(),
            base_bytes.len(),
            doc.base.image_sha256,
            doc.base.size
        )));
    }
    let mut out: Vec<u8> = Vec::with_capacity(doc.target.size as usize);
    for (index, row) in doc.chunks.iter().enumerate() {
        match row.op.as_str() {
            "reuse" => {
                let offset = row.base_offset.unwrap_or_default() as usize;
                let end = offset
                    .checked_add(row.length as usize)
                    .filter(|end| *end <= base_bytes.len())
                    .ok_or_else(|| {
                        integrity_error(format!(
                            "image delta chunk {index} (op reuse) reads outside the base artifact — the registry of chunks does not describe this base"
                        ))
                    })?;
                let bytes = &base_bytes[offset..end];
                let actual = sha256_hex(bytes);
                if !actual.eq_ignore_ascii_case(&row.sha256) {
                    return Err(integrity_error(format!(
                        "image delta chunk {index} (op reuse) names base bytes {offset}..{end} hashing to {actual} but the manifest pins {} — the delta does not describe this base",
                        row.sha256
                    )));
                }
                out.extend_from_slice(bytes);
            }
            "add" => {
                let rel = row.blob.as_deref().unwrap_or_default();
                let bytes = std::fs::read(delta.join(rel)).map_err(|e| {
                    integrity_error(format!(
                        "image delta chunk {rel} is missing or unreadable: {e}"
                    ))
                })?;
                let actual = sha256_hex(&bytes);
                if !actual.eq_ignore_ascii_case(&row.sha256) || bytes.len() as u64 != row.length {
                    return Err(integrity_error(format!(
                        "image delta chunk {rel} hashes to {actual} ({} bytes) but the manifest pins {} ({} bytes) — the delta is tampered or incomplete",
                        bytes.len(),
                        row.sha256,
                        row.length
                    )));
                }
                out.extend_from_slice(&bytes);
            }
            other => {
                return Err(usage_error(format!(
                    "image delta chunk {index} carries unknown op '{other}' (expected reuse or add)"
                )))
            }
        }
    }
    let sha = sha256_hex(&out);
    if out.len() as u64 != doc.target.size || !sha.eq_ignore_ascii_case(&doc.target.image_sha256) {
        return Err(integrity_error(format!(
            "image delta target digest mismatch: the reconstructed artifact is {sha} ({} bytes) but the manifest pins {} ({} bytes) — the base or the delta is not what it claims",
            out.len(),
            doc.target.image_sha256,
            doc.target.size
        )));
    }
    write_atomic(output, &out)?;
    Ok(ImageApplyOutcome {
        output: output.to_path_buf(),
        sha256: sha,
        size: out.len() as u64,
        chunks: report.chunks,
        reused_chunks: report.reused_chunks,
        added_chunks: report.added_chunks,
        reused_bytes: report.reused_bytes,
        added_bytes: report.added_bytes,
    })
}

/// Write `bytes` to a temporary sibling of `output` and rename it into
/// place, so a failed write never leaves a partial artifact at `output`
/// and an existing file there is replaced atomically.
fn write_atomic(output: &Path, bytes: &[u8]) -> Result<(), TebakoError> {
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .map_err(|e| io_error(format!("cannot create {}: {e}", parent.display())))?;
    let name = output
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "image".to_string());
    let tmp = parent.join(format!(".{name}.delta-tmp-{}", std::process::id()));
    std::fs::write(&tmp, bytes)
        .map_err(|e| io_error(format!("cannot write {}: {e}", tmp.display())))?;
    std::fs::rename(&tmp, output).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io_error(format!("cannot place {}: {e}", output.display()))
    })
}
