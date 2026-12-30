//! `tebako bundle verify` / `tebako bundle diff` — the offline bundle
//! integrity verifier (spec 16 §6).
//!
//! A bundle is a pre-seeded store tree: `BUNDLE.yaml` (descriptor),
//! `BUNDLE.files.yaml` (the per-file sha256/size/symlink integrity
//! manifest), the CLI tools under `bin/`, and the staged `home/`
//! (`payloads/`, `runtimes/`, `registries/`, `shims/`, `config.yaml`).
//! Verification is strictly offline: no transport, no fetch call, no
//! network configuration lookup. It validates the descriptor, hashes
//! every file against the manifest, refuses missing/extra files, and
//! re-checks the staged store's own trust anchors (every payload image
//! and runtime artifact against its `.sha256` marker).
//!
//! The code lives here (not in tebako-cli) so the size-gated
//! `tebako-verify` binary and the full CLI share ONE implementation
//! (spec 14: no duplicated verification rules).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::error::{
    VerifyError, EX_IO as EX_TEBAKO_IO, EX_MANIFEST as EX_TEBAKO_USAGE,
    EX_SHA as EX_TEBAKO_INTEGRITY,
};

/// The bundle descriptor's file name.
pub const DESCRIPTOR_FILE: &str = "BUNDLE.yaml";
/// The per-file integrity manifest's file name (YAML, schema 1).
pub const MANIFEST_FILE: &str = "BUNDLE.files.yaml";
/// The integrity manifest's schema version.
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;

// ---------------------------------------------------------------------
// The integrity manifest (BUNDLE.files.yaml)
// ---------------------------------------------------------------------

/// The per-file integrity manifest: every regular file and symlink under
/// the bundle root (relative path + sha256 + size, or the symlink's
/// target), excluding the manifest itself.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IntegrityManifest {
    pub schema_version: u32,
    pub files: Vec<IntegrityEntry>,
}

/// One manifest row: a file's digest + size, or a symlink's link target.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IntegrityEntry {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symlink: Option<String>,
}

/// One walked tree node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeKind {
    Dir,
    File { sha256: String, size: u64 },
    Symlink { target: String },
}

pub fn usage_error(message: impl Into<String>) -> VerifyError {
    VerifyError::new(message, EX_TEBAKO_USAGE)
}

pub fn integrity_error(message: impl Into<String>) -> VerifyError {
    VerifyError::new(message, EX_TEBAKO_INTEGRITY)
}

pub fn io_error(message: impl Into<String>) -> VerifyError {
    VerifyError::new(message, EX_TEBAKO_IO)
}

pub fn sha256_file(path: &Path) -> Result<String, VerifyError> {
    use sha2::Digest as _;
    let mut f = std::fs::File::open(path)
        .map_err(|e| io_error(format!("cannot open {}: {e}", path.display())))?;
    let mut h = sha2::Sha256::new();
    std::io::copy(&mut f, &mut h)
        .map_err(|e| io_error(format!("cannot hash {}: {e}", path.display())))?;
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Normalize the staged journal's build-time stamps so two bundles built
/// from identical inputs hash (and pack) byte-identically.
/// Normalize the wall-clock `created:` stamp of SYNTHESIZED manifest
/// mirrors (producer `tebako-cli`) so two bundles from identical inputs
/// pack byte-identically; canonical (embedded) manifests are untouched.
/// Walk a tree without following symlinks, entries sorted by relative
/// path (forward-slash spelling). `skip` excludes one root-relative path
/// (the integrity manifest itself during manifest construction).
pub fn walk_tree(root: &Path, skip: Option<&str>) -> Result<Vec<(String, TreeKind)>, VerifyError> {
    let mut out = Vec::new();
    walk_dir(root, "", skip, &mut out)?;
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn walk_dir(
    root: &Path,
    prefix: &str,
    skip: Option<&str>,
    out: &mut Vec<(String, TreeKind)>,
) -> Result<(), VerifyError> {
    let dir = if prefix.is_empty() {
        root.to_path_buf()
    } else {
        root.join(prefix)
    };
    let mut children: Vec<_> = std::fs::read_dir(&dir)
        .map_err(|e| io_error(format!("cannot read {}: {e}", dir.display())))?
        .flatten()
        .collect();
    children.sort_by_key(|e| e.file_name());
    for child in children {
        let name = child
            .file_name()
            .into_string()
            .map_err(|n| usage_error(format!("bundle path {:?} is not UTF-8", n)))?;
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if skip == Some(rel.as_str()) {
            continue;
        }
        let path = child.path();
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|e| io_error(format!("cannot stat {}: {e}", path.display())))?;
        if meta.file_type().is_symlink() {
            let target = std::fs::read_link(&path)
                .map_err(|e| io_error(format!("cannot read link {}: {e}", path.display())))?;
            let target = target
                .into_os_string()
                .into_string()
                .map_err(|t| usage_error(format!("symlink target {:?} is not UTF-8", t)))?;
            out.push((rel, TreeKind::Symlink { target }));
        } else if meta.is_dir() {
            out.push((rel.clone(), TreeKind::Dir));
            walk_dir(root, &rel, skip, out)?;
        } else if meta.is_file() {
            let sha256 = sha256_file(&path)?;
            out.push((
                rel,
                TreeKind::File {
                    sha256,
                    size: meta.len(),
                },
            ));
        } else {
            return Err(usage_error(format!(
                "bundle path {} is not a regular file, directory, or symlink",
                path.display()
            )));
        }
    }
    Ok(())
}

/// Compute + write the integrity manifest over the FINAL tree bytes.
pub fn write_integrity_manifest(root: &Path) -> Result<usize, VerifyError> {
    let walked = walk_tree(root, Some(MANIFEST_FILE))?;
    let mut files = Vec::new();
    for (path, kind) in walked {
        match kind {
            TreeKind::Dir => {}
            TreeKind::File { sha256, size } => files.push(IntegrityEntry {
                path,
                sha256: Some(sha256),
                size: Some(size),
                symlink: None,
            }),
            TreeKind::Symlink { target } => files.push(IntegrityEntry {
                path,
                sha256: None,
                size: None,
                symlink: Some(target),
            }),
        }
    }
    let manifest = IntegrityManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        files,
    };
    let text = serde_norway::to_string(&manifest)
        .map_err(|e| usage_error(format!("cannot render {MANIFEST_FILE}: {e}")))?;
    std::fs::write(root.join(MANIFEST_FILE), text).map_err(|e| {
        io_error(format!(
            "cannot write {}: {e}",
            root.join(MANIFEST_FILE).display()
        ))
    })?;
    Ok(manifest.files.len())
}

/// Reject a path that could escape the bundle root.
pub fn validate_rel_path(what: &str, path: &str, code: i32) -> Result<(), VerifyError> {
    let unsafe_path = path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == ".." || c.contains(':') || c.contains('\0'));
    if unsafe_path {
        return Err(VerifyError::new(
            format!("{what} \"{path}\" is not a safe bundle-relative path"),
            code,
        ));
    }
    Ok(())
}

/// Parse + validate a manifest file under `root`.
pub fn read_integrity_manifest(root: &Path, rel: &str) -> Result<IntegrityManifest, VerifyError> {
    let path = root.join(rel);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        integrity_error(format!(
            "bundle integrity manifest {} is unreadable: {e}",
            path.display()
        ))
    })?;
    let manifest: IntegrityManifest = serde_norway::from_str(&text).map_err(|e| {
        usage_error(format!(
            "bundle integrity manifest {} does not parse: {e}",
            path.display()
        ))
    })?;
    if manifest.schema_version != MANIFEST_SCHEMA_VERSION {
        return Err(usage_error(format!(
            "bundle integrity manifest {} carries schema_version {} — this tebako reads {MANIFEST_SCHEMA_VERSION}",
            path.display(),
            manifest.schema_version
        )));
    }
    let mut seen = BTreeSet::new();
    for entry in &manifest.files {
        validate_rel_path("integrity manifest path", &entry.path, EX_TEBAKO_USAGE)?;
        if entry.path == rel {
            return Err(usage_error(format!(
                "integrity manifest {} lists itself ({rel})",
                path.display()
            )));
        }
        if !seen.insert(entry.path.clone()) {
            return Err(usage_error(format!(
                "integrity manifest {} lists {} twice",
                path.display(),
                entry.path
            )));
        }
        match (&entry.sha256, &entry.symlink) {
            (Some(sha), None) => {
                if !(sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit())) {
                    return Err(usage_error(format!(
                        "integrity manifest {} entry {} carries no 64-hex sha256",
                        path.display(),
                        entry.path
                    )));
                }
                if entry.size.is_none() {
                    return Err(usage_error(format!(
                        "integrity manifest {} entry {} carries no size",
                        path.display(),
                        entry.path
                    )));
                }
            }
            (None, Some(target)) => {
                if target.is_empty() {
                    return Err(usage_error(format!(
                        "integrity manifest {} entry {} carries an empty symlink target",
                        path.display(),
                        entry.path
                    )));
                }
                if entry.size.is_some() {
                    return Err(usage_error(format!(
                        "integrity manifest {} symlink entry {} must not carry a size",
                        path.display(),
                        entry.path
                    )));
                }
            }
            _ => {
                return Err(usage_error(format!(
                    "integrity manifest {} entry {} must carry exactly one of sha256 or symlink",
                    path.display(),
                    entry.path
                )));
            }
        }
    }
    Ok(manifest)
}

// ---------------------------------------------------------------------
// The descriptor + identity model
// ---------------------------------------------------------------------

/// One runtime identity triple (engine, language version, tebako line).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RuntimeIdentity {
    pub engine: String,
    pub version: String,
    pub tebako: String,
}

/// The installed bundle's identity (descriptor fields).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleIdentity {
    pub payload: String,
    pub version: String,
    pub platform: String,
    pub tebako: String,
    pub runtimes: Vec<(String, String, String)>,
    pub commands: Vec<String>,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct DescriptorDoc {
    pub schema_version: u32,
    pub payload: String,
    pub version: String,
    pub platform: String,
    pub tebako: String,
    #[serde(default)]
    pub manifest: Option<String>,
    #[serde(default)]
    pub runtimes: Vec<RuntimeIdentity>,
    #[serde(default)]
    pub commands: Vec<String>,
}

pub fn identity_of(doc: &DescriptorDoc) -> BundleIdentity {
    BundleIdentity {
        payload: doc.payload.clone(),
        version: doc.version.clone(),
        platform: doc.platform.clone(),
        tebako: doc.tebako.clone(),
        runtimes: doc
            .runtimes
            .iter()
            .map(|r| (r.engine.clone(), r.version.clone(), r.tebako.clone()))
            .collect(),
        commands: doc.commands.clone(),
    }
}

pub fn read_descriptor(root: &Path) -> Result<DescriptorDoc, VerifyError> {
    let path = root.join(DESCRIPTOR_FILE);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        usage_error(format!(
            "bundle descriptor {} is unreadable: {e}",
            path.display()
        ))
    })?;
    let doc: DescriptorDoc = serde_norway::from_str(&text).map_err(|e| {
        usage_error(format!(
            "bundle descriptor {} does not parse: {e}",
            path.display()
        ))
    })?;
    if doc.schema_version != 1 {
        return Err(usage_error(format!(
            "bundle descriptor {} carries schema_version {} — this tebako reads 1",
            path.display(),
            doc.schema_version
        )));
    }
    if doc.payload.is_empty() || doc.version.is_empty() {
        return Err(usage_error(format!(
            "bundle descriptor {} carries an empty payload name or version",
            path.display()
        )));
    }
    Ok(doc)
}

// ---------------------------------------------------------------------
// Bundle verify (offline, no fetch path at all)
// ---------------------------------------------------------------------

/// The success report of `tebako bundle verify`.
#[derive(Debug, Clone)]
pub struct VerifyReport {
    pub files: usize,
    pub payload: String,
    pub version: String,
    pub platform: String,
    pub tebako: String,
    pub runtimes: usize,
    pub commands: Vec<String>,
    pub runtime_ids: Vec<(String, String, String)>,
}

impl VerifyReport {
    pub fn summary(&self) -> String {
        format!(
            "tebako bundle verify: OK — {} files, payload {} {}, runtimes {}",
            self.files, self.payload, self.version, self.runtimes
        )
    }
}

/// A verified bundle tree: the parsed descriptor, manifest, and report.
pub struct Verified {
    pub descriptor: DescriptorDoc,
    pub manifest: IntegrityManifest,
    pub report: VerifyReport,
}

/// A bundle source materialized in a directory: the directory itself, or
/// an archive extracted to a temp dir that lives as long as this guard.
pub struct StagedSource {
    pub root: PathBuf,
    _temp: Option<tempfile::TempDir>,
}

fn sidecar_hex(text: &str) -> Option<&str> {
    let first = text.lines().next()?.trim();
    let hex = first.split_whitespace().next()?;
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hex)
}

pub fn sorted_entries(dir: &Path) -> Result<Vec<(String, PathBuf)>, VerifyError> {
    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    let rd = std::fs::read_dir(dir).map_err(|e| {
        integrity_error(format!(
            "cannot read bundle directory {}: {e}",
            dir.display()
        ))
    })?;
    for child in rd.flatten() {
        let name = child
            .file_name()
            .into_string()
            .map_err(|n| usage_error(format!("bundle path {:?} is not UTF-8", n)))?;
        entries.push((name, child.path()));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(entries)
}

pub fn sorted_dirs(dir: &Path) -> Result<Vec<(String, PathBuf)>, VerifyError> {
    let mut out = Vec::new();
    for (name, path) in sorted_entries(dir)? {
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|e| io_error(format!("cannot stat {}: {e}", path.display())))?;
        if meta.is_dir() && !meta.file_type().is_symlink() {
            out.push((name, path));
        }
    }
    Ok(out)
}

/// Locate the bundle root inside an extraction directory: either the dir
/// itself or its single top-level directory.
fn locate_extracted_root(temp: &Path) -> Result<PathBuf, VerifyError> {
    if temp.join(DESCRIPTOR_FILE).is_file() {
        return Ok(temp.to_path_buf());
    }
    let mut dirs = Vec::new();
    let mut others = 0usize;
    for (name, path) in sorted_entries(temp)? {
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|e| io_error(format!("cannot stat {}: {e}", path.display())))?;
        if meta.is_dir() && !meta.file_type().is_symlink() {
            dirs.push((name, path));
        } else {
            others += 1;
        }
    }
    if dirs.len() == 1 && others == 0 && dirs[0].1.join(DESCRIPTOR_FILE).is_file() {
        return Ok(dirs[0].1.clone());
    }
    Err(usage_error(format!(
        "bundle archive does not hold a single bundle directory ({DESCRIPTOR_FILE} not found)"
    )))
}

/// Materialize a bundle source (directory or `.tar.gz` archive).
pub fn stage_source(source: &Path) -> Result<StagedSource, VerifyError> {
    let meta = std::fs::symlink_metadata(source).map_err(|e| {
        usage_error(format!(
            "bundle source {} is not accessible: {e}",
            source.display()
        ))
    })?;
    if meta.is_dir() && !meta.file_type().is_symlink() {
        return Ok(StagedSource {
            root: source.to_path_buf(),
            _temp: None,
        });
    }
    if !meta.is_file() {
        return Err(usage_error(format!(
            "bundle source {} is neither a bundle directory nor a .tar.gz archive",
            source.display()
        )));
    }
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let archive_ok = name.ends_with(".tar.gz") || name.ends_with(".tgz");
    if !archive_ok {
        return Err(usage_error(format!(
            "unsupported bundle archive {} — expected a bundle directory or a .tar.gz archive",
            source.display()
        )));
    }
    let temp = tempfile::Builder::new()
        .prefix("tebako-bundle-")
        .tempdir()
        .map_err(|e| io_error(format!("cannot create a temp dir for the bundle: {e}")))?;
    crate::archive::extract_tar_gz_safely(source, temp.path(), crate::archive::Symlinks::Allow)?;
    let root = locate_extracted_root(temp.path())?;
    Ok(StagedSource {
        root,
        _temp: Some(temp),
    })
}

fn has_artifact_ext(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".tfs", ".dwarfs", ".dll", ".msi", ".pkg"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn verify_sidecar_anchor(artifact: &Path, sidecar: &Path, label: &str) -> Result<(), VerifyError> {
    let text = std::fs::read_to_string(sidecar).map_err(|e| {
        integrity_error(format!(
            "bundle trust anchor missing for {label}: {} is unreadable ({e}) — the bundle is incomplete",
            sidecar.display()
        ))
    })?;
    let expected = sidecar_hex(&text)
        .ok_or_else(|| {
            integrity_error(format!(
                "bundle trust anchor {} for {label} is not a sha256 sidecar",
                sidecar.display()
            ))
        })?
        .to_string();
    let actual = sha256_file(artifact)?;
    if !actual.eq_ignore_ascii_case(&expected) {
        return Err(integrity_error(format!(
            "bundle trust anchor mismatch for {label}: {} is pinned to {expected}, actual {actual}",
            artifact.display()
        )));
    }
    Ok(())
}

/// Verify the staged store's own trust anchors: every payload image
/// against its `<image>.sha256` sidecar and every runtime artifact (exe,
/// env image, and any `.dll`/`.msi`/`.pkg` facet present) against the
/// `.sha256` marker beside it. Returns the number of runtime entries.
fn verify_trust_anchors(root: &Path) -> Result<usize, VerifyError> {
    let home = root.join("home");
    let payloads = home.join("payloads");
    if payloads.is_dir() {
        for (name, dir) in sorted_dirs(&payloads)? {
            for (file_name, path) in sorted_entries(&dir)? {
                if !file_name.ends_with(".tfs") {
                    continue;
                }
                let meta = std::fs::symlink_metadata(&path)
                    .map_err(|e| io_error(format!("cannot stat {}: {e}", path.display())))?;
                if !meta.is_file() || meta.file_type().is_symlink() {
                    continue;
                }
                let sidecar = dir.join(format!("{file_name}.sha256"));
                verify_sidecar_anchor(&path, &sidecar, &format!("payload {name} ({file_name})"))?;
            }
        }
    }
    let mut runtimes = 0usize;
    let runtimes_dir = home.join("runtimes");
    if runtimes_dir.is_dir() {
        for (entry, dir) in sorted_dirs(&runtimes_dir)? {
            runtimes += 1;
            let mut exe_found = false;
            for (file_name, path) in sorted_entries(&dir)? {
                let meta = std::fs::symlink_metadata(&path)
                    .map_err(|e| io_error(format!("cannot stat {}: {e}", path.display())))?;
                if !meta.is_file() || meta.file_type().is_symlink() {
                    continue;
                }
                if has_artifact_ext(&file_name) {
                    let sidecar = dir.join(format!("{file_name}.sha256"));
                    verify_sidecar_anchor(
                        &path,
                        &sidecar,
                        &format!("runtime {entry} artifact ({file_name})"),
                    )?;
                } else if file_name.starts_with("tebako-runtime-")
                    && !file_name.ends_with(".json")
                    && !file_name.ends_with(".asc")
                    && !file_name.ends_with(".origin")
                    && !file_name.ends_with(".sha256")
                    && !file_name.ends_with(".lock")
                {
                    exe_found = true;
                    let marker = dir.join("sha256");
                    let sidecar = if marker.is_file() {
                        marker
                    } else {
                        dir.join(format!("{file_name}.sha256"))
                    };
                    verify_sidecar_anchor(
                        &path,
                        &sidecar,
                        &format!("runtime {entry} executable ({file_name})"),
                    )?;
                }
            }
            if !exe_found {
                return Err(integrity_error(format!(
                    "bundle runtime {entry} carries no runtime executable — the staged runtime entry is incomplete"
                )));
            }
        }
    }
    Ok(runtimes)
}

/// Verify an already-materialized bundle tree.
pub fn verify_root(root: &Path) -> Result<Verified, VerifyError> {
    let descriptor = read_descriptor(root)?;
    let manifest_rel = descriptor.manifest.clone().ok_or_else(|| {
        usage_error(format!(
            "bundle descriptor {} carries no `manifest:` pointer — the integrity manifest is required; rebuild the bundle",
            root.join(DESCRIPTOR_FILE).display()
        ))
    })?;
    validate_rel_path("bundle manifest pointer", &manifest_rel, EX_TEBAKO_USAGE)?;
    let manifest = read_integrity_manifest(root, &manifest_rel)?;

    let walked = walk_tree(root, Some(&manifest_rel))?;
    let mut disk: BTreeMap<String, TreeKind> = BTreeMap::new();
    for (path, kind) in walked {
        if !matches!(kind, TreeKind::Dir) {
            disk.insert(path, kind);
        }
    }
    let manifest_paths: BTreeSet<&str> = manifest.files.iter().map(|e| e.path.as_str()).collect();
    for entry in &manifest.files {
        let Some(actual) = disk.get(&entry.path) else {
            return Err(integrity_error(format!(
                "bundle integrity: missing file {} — listed in {manifest_rel}, absent from the bundle",
                entry.path
            )));
        };
        match (&entry.sha256, &entry.symlink) {
            (Some(expected_sha), None) => match actual {
                TreeKind::File { sha256, size } => {
                    let expected_size = entry.size.unwrap_or(0);
                    if *size != expected_size {
                        return Err(integrity_error(format!(
                            "bundle integrity: size mismatch for {} — manifest {expected_size}, actual {size}",
                            entry.path
                        )));
                    }
                    if !sha256.eq_ignore_ascii_case(expected_sha) {
                        return Err(integrity_error(format!(
                            "bundle integrity: sha256 mismatch for {} — manifest {expected_sha}, actual {sha256}",
                            entry.path
                        )));
                    }
                }
                TreeKind::Symlink { .. } | TreeKind::Dir => {
                    return Err(integrity_error(format!(
                        "bundle integrity: {} is listed as a file but is not a regular file",
                        entry.path
                    )));
                }
            },
            (None, Some(expected_target)) => match actual {
                TreeKind::Symlink { target } if target == expected_target => {}
                TreeKind::Symlink { target } => {
                    return Err(integrity_error(format!(
                        "bundle integrity: symlink target mismatch for {} — manifest {expected_target}, actual {target}",
                        entry.path
                    )));
                }
                _ => {
                    return Err(integrity_error(format!(
                        "bundle integrity: {} is listed as a symlink but is not a symlink",
                        entry.path
                    )));
                }
            },
            _ => {}
        }
    }
    for path in disk.keys() {
        if !manifest_paths.contains(path.as_str()) {
            return Err(integrity_error(format!(
                "bundle integrity: unexpected file {path} — not listed in {manifest_rel}"
            )));
        }
    }
    let runtimes = verify_trust_anchors(root)?;
    let report = VerifyReport {
        files: manifest.files.len(),
        payload: descriptor.payload.clone(),
        version: descriptor.version.clone(),
        platform: descriptor.platform.clone(),
        tebako: descriptor.tebako.clone(),
        runtimes,
        commands: descriptor.commands.clone(),
        runtime_ids: descriptor
            .runtimes
            .iter()
            .map(|r| (r.engine.clone(), r.version.clone(), r.tebako.clone()))
            .collect(),
    };
    Ok(Verified {
        descriptor,
        manifest,
        report,
    })
}

/// `tebako bundle verify <dir-or-archive.tar.gz>` — fully offline: no
/// transport, no fetch call, no network configuration lookup.
pub fn verify(source: &Path) -> Result<VerifyReport, VerifyError> {
    let staged = stage_source(source)?;
    let verified = verify_root(&staged.root)?;
    Ok(verified.report)
}

// ---------------------------------------------------------------------
// Bundle diff
// ---------------------------------------------------------------------

/// One runtime identity that changed between two bundles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeChange {
    pub engine: String,
    pub old: (String, String, String),
    pub new: (String, String, String),
}

/// The comparison of two verified bundles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleDiff {
    pub old: BundleIdentity,
    pub new: BundleIdentity,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<String>,
    pub payload_changed: bool,
    pub platform_changed: bool,
    pub tebako_changed: bool,
    pub runtimes_added: Vec<(String, String, String)>,
    pub runtimes_removed: Vec<(String, String, String)>,
    pub runtimes_changed: Vec<RuntimeChange>,
}

impl BundleDiff {
    /// True when nothing about the two bundles differs.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.removed.is_empty()
            && self.changed.is_empty()
            && !self.payload_changed
            && !self.platform_changed
            && !self.tebako_changed
            && self.runtimes_added.is_empty()
            && self.runtimes_removed.is_empty()
            && self.runtimes_changed.is_empty()
    }

    /// The stable machine-readable JSON document (`--json`).
    pub fn to_json(&self) -> String {
        use tebako_json::Value;
        let strings =
            |items: &[String]| Value::Array(items.iter().cloned().map(Value::String).collect());
        let triples = |items: &[(String, String, String)]| {
            Value::Array(
                items
                    .iter()
                    .map(|(engine, version, tebako)| {
                        Value::Object(vec![
                            ("engine".to_string(), Value::String(engine.clone())),
                            ("version".to_string(), Value::String(version.clone())),
                            ("tebako".to_string(), Value::String(tebako.clone())),
                        ])
                    })
                    .collect(),
            )
        };
        let identity = |i: &BundleIdentity| {
            Value::Object(vec![
                ("payload".to_string(), Value::String(i.payload.clone())),
                ("version".to_string(), Value::String(i.version.clone())),
                ("platform".to_string(), Value::String(i.platform.clone())),
                ("tebako".to_string(), Value::String(i.tebako.clone())),
                ("runtimes".to_string(), triples(&i.runtimes)),
                ("commands".to_string(), strings(&i.commands)),
            ])
        };
        let runtime_changes = Value::Array(
            self.runtimes_changed
                .iter()
                .map(|c| {
                    Value::Object(vec![
                        ("engine".to_string(), Value::String(c.engine.clone())),
                        (
                            "old".to_string(),
                            Value::Object(vec![
                                ("version".to_string(), Value::String(c.old.1.clone())),
                                ("tebako".to_string(), Value::String(c.old.2.clone())),
                            ]),
                        ),
                        (
                            "new".to_string(),
                            Value::Object(vec![
                                ("version".to_string(), Value::String(c.new.1.clone())),
                                ("tebako".to_string(), Value::String(c.new.2.clone())),
                            ]),
                        ),
                    ])
                })
                .collect(),
        );
        let doc = Value::Object(vec![
            ("schema_version".to_string(), Value::Number("1".to_string())),
            ("old".to_string(), identity(&self.old)),
            ("new".to_string(), identity(&self.new)),
            ("added".to_string(), strings(&self.added)),
            ("removed".to_string(), strings(&self.removed)),
            ("changed".to_string(), strings(&self.changed)),
            (
                "identity".to_string(),
                Value::Object(vec![
                    (
                        "payload_changed".to_string(),
                        Value::Bool(self.payload_changed),
                    ),
                    (
                        "platform_changed".to_string(),
                        Value::Bool(self.platform_changed),
                    ),
                    (
                        "tebako_changed".to_string(),
                        Value::Bool(self.tebako_changed),
                    ),
                    ("runtimes_added".to_string(), triples(&self.runtimes_added)),
                    (
                        "runtimes_removed".to_string(),
                        triples(&self.runtimes_removed),
                    ),
                    ("runtimes_changed".to_string(), runtime_changes),
                ]),
            ),
        ]);
        format!("{}\n", tebako_json::to_string(&doc))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryFingerprint {
    File { sha256: String, size: u64 },
    Symlink { target: String },
}

pub fn fingerprint(entry: &IntegrityEntry) -> EntryFingerprint {
    if let Some(target) = &entry.symlink {
        EntryFingerprint::Symlink {
            target: target.clone(),
        }
    } else {
        EntryFingerprint::File {
            sha256: entry.sha256.clone().unwrap_or_default(),
            size: entry.size.unwrap_or(0),
        }
    }
}

/// `tebako bundle diff <old> <new> [--json]` — compares two verified
/// bundles by their integrity manifests and descriptor identities.
pub fn diff(old: &Path, new: &Path) -> Result<BundleDiff, VerifyError> {
    let old_staged = stage_source(old)?;
    let old_verified = verify_root(&old_staged.root)?;
    let new_staged = stage_source(new)?;
    let new_verified = verify_root(&new_staged.root)?;

    let old_map: BTreeMap<&str, EntryFingerprint> = old_verified
        .manifest
        .files
        .iter()
        .map(|e| (e.path.as_str(), fingerprint(e)))
        .collect();
    let new_map: BTreeMap<&str, EntryFingerprint> = new_verified
        .manifest
        .files
        .iter()
        .map(|e| (e.path.as_str(), fingerprint(e)))
        .collect();
    let mut paths: BTreeSet<&str> = BTreeSet::new();
    paths.extend(old_map.keys().copied());
    paths.extend(new_map.keys().copied());
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut changed = Vec::new();
    for path in paths {
        match (old_map.get(path), new_map.get(path)) {
            (None, Some(_)) => added.push(path.to_string()),
            (Some(_), None) => removed.push(path.to_string()),
            (Some(a), Some(b)) if a != b => changed.push(path.to_string()),
            _ => {}
        }
    }

    let old_id = identity_of(&old_verified.descriptor);
    let new_id = identity_of(&new_verified.descriptor);
    let old_rts: BTreeMap<String, (String, String, String)> = old_id
        .runtimes
        .iter()
        .map(|r| (r.0.clone(), r.clone()))
        .collect();
    let new_rts: BTreeMap<String, (String, String, String)> = new_id
        .runtimes
        .iter()
        .map(|r| (r.0.clone(), r.clone()))
        .collect();
    let mut engines: BTreeSet<&str> = BTreeSet::new();
    engines.extend(old_rts.keys().map(String::as_str));
    engines.extend(new_rts.keys().map(String::as_str));
    let mut runtimes_added = Vec::new();
    let mut runtimes_removed = Vec::new();
    let mut runtimes_changed = Vec::new();
    for engine in engines {
        match (old_rts.get(engine), new_rts.get(engine)) {
            (None, Some(new_rt)) => runtimes_added.push(new_rt.clone()),
            (Some(old_rt), None) => runtimes_removed.push(old_rt.clone()),
            (Some(old_rt), Some(new_rt)) if old_rt != new_rt => {
                runtimes_changed.push(RuntimeChange {
                    engine: engine.to_string(),
                    old: old_rt.clone(),
                    new: new_rt.clone(),
                })
            }
            _ => {}
        }
    }

    Ok(BundleDiff {
        payload_changed: old_id.payload != new_id.payload || old_id.version != new_id.version,
        platform_changed: old_id.platform != new_id.platform,
        tebako_changed: old_id.tebako != new_id.tebako,
        old: old_id,
        new: new_id,
        added,
        removed,
        changed,
        runtimes_added,
        runtimes_removed,
        runtimes_changed,
    })
}
