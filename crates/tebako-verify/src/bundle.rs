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
    /// The applied configuration profile's manifest block (spec 48 §1,
    /// tebako#1392), when the bundle carries one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<ProfileManifestEntry>,
    pub files: Vec<IntegrityEntry>,
}

/// The applied profile identity recorded in `BUNDLE.yaml` / `config.yaml`
/// (mirrors `tebako_shim::config::ProfileIdentity`, store-config schema
/// minor 8 — the descriptor's copy is parsed here without linking the
/// shim/config stack).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProfileIdentity {
    pub id: String,
    pub sha256: String,
}

/// The integrity manifest's profile block (spec 48 §1, tebako#1392):
/// the applied configuration profile's identity plus the staged
/// profile-staged surfaces (declared files with their modes/owners, the
/// operator CA store files, the pinned trust anchors). `sha256` pins the
/// verbatim `home/profile/profile.yaml` bytes; every staged path is also
/// listed in `files`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProfileManifestEntry {
    pub id: String,
    pub sha256: String,
    pub path: String,
    #[serde(default)]
    pub files: Vec<ProfileFileEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ca: Vec<ProfileCaEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub anchors: Vec<ProfileAnchorEntry>,
}

/// One staged profile-declared file.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProfileFileEntry {
    pub path: String,
    pub staged: String,
    pub sha256: String,
    pub size: u64,
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

/// One staged operator CA PEM.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProfileCaEntry {
    pub name: String,
    pub staged: String,
    pub sha256: String,
}

/// One staged pinned trust anchor.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProfileAnchorEntry {
    pub fingerprint: String,
    pub staged: String,
    pub sha256: String,
}

/// The canonical staged bundle-relative path of the verbatim profile
/// document (spec 48 §1).
pub const PROFILE_STAGED_PATH: &str = "home/profile/profile.yaml";
/// The staged bundle-relative prefix of the profile's declared files.
pub const PROFILE_FILES_PREFIX: &str = "home/profile/files";

/// The profile's staged bundle-relative file path for a declared target.
pub fn staged_file_path(target: &str) -> String {
    format!("{PROFILE_FILES_PREFIX}/{target}")
}

/// The staged bundle-relative CA store path for a CA name.
pub fn staged_ca_path(name: &str) -> String {
    format!("home/trust/ca/{name}.pem")
}

/// The staged bundle-relative trust-anchor pin path.
pub fn staged_anchor_path(fingerprint: &str) -> String {
    format!("home/trust/{}.pub", fingerprint.to_uppercase())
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
pub fn write_integrity_manifest(
    root: &Path,
    profile: Option<ProfileManifestEntry>,
) -> Result<usize, VerifyError> {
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
        profile,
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

/// Parse + validate an integrity manifest from its text; `label` names
/// the manifest in errors (a file path, or a delta's blob reference) and
/// `self_name` is the manifest's own root-relative path.
pub fn parse_integrity_manifest_text(
    text: &str,
    label: &str,
    self_name: &str,
) -> Result<IntegrityManifest, VerifyError> {
    let manifest: IntegrityManifest = serde_norway::from_str(text).map_err(|e| {
        usage_error(format!(
            "bundle integrity manifest {label} does not parse: {e}"
        ))
    })?;
    if manifest.schema_version != MANIFEST_SCHEMA_VERSION {
        return Err(usage_error(format!(
            "bundle integrity manifest {label} carries schema_version {} — this tebako reads {MANIFEST_SCHEMA_VERSION}",
            manifest.schema_version
        )));
    }
    let mut seen = BTreeSet::new();
    for entry in &manifest.files {
        validate_rel_path("integrity manifest path", &entry.path, EX_TEBAKO_USAGE)?;
        if entry.path == self_name {
            return Err(usage_error(format!(
                "integrity manifest {label} lists itself ({self_name})"
            )));
        }
        if !seen.insert(entry.path.clone()) {
            return Err(usage_error(format!(
                "integrity manifest {label} lists {} twice",
                entry.path
            )));
        }
        match (&entry.sha256, &entry.symlink) {
            (Some(sha), None) => {
                if !(sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit())) {
                    return Err(usage_error(format!(
                        "integrity manifest {label} entry {} carries no 64-hex sha256",
                        entry.path
                    )));
                }
                if entry.size.is_none() {
                    return Err(usage_error(format!(
                        "integrity manifest {label} entry {} carries no size",
                        entry.path
                    )));
                }
            }
            (None, Some(target)) => {
                if target.is_empty() {
                    return Err(usage_error(format!(
                        "integrity manifest {label} entry {} carries an empty symlink target",
                        entry.path
                    )));
                }
                if entry.size.is_some() {
                    return Err(usage_error(format!(
                        "integrity manifest {label} symlink entry {} must not carry a size",
                        entry.path
                    )));
                }
            }
            _ => {
                return Err(usage_error(format!(
                    "integrity manifest {label} entry {} must carry exactly one of sha256 or symlink",
                    entry.path
                )));
            }
        }
    }
    Ok(manifest)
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
    parse_integrity_manifest_text(&text, &path.display().to_string(), rel)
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
    #[serde(default)]
    pub profile: Option<ProfileIdentity>,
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
    /// The verified configuration profile, when the bundle carries one
    /// (spec 48 §1, tebako#1392).
    pub profile: Option<ProfileReport>,
}

/// What `bundle verify` validated about the applied configuration profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileReport {
    pub id: String,
    pub sha256: String,
    pub files: Vec<String>,
    pub ca: Vec<String>,
    pub anchors: Vec<String>,
    pub environment: Vec<String>,
    pub jail: bool,
}

impl VerifyReport {
    pub fn summary(&self) -> String {
        let profile = match &self.profile {
            Some(p) => format!(
                ", profile {} (sha256 {})",
                p.id,
                &p.sha256[..p.sha256.len().min(12)]
            ),
            None => String::new(),
        };
        format!(
            "tebako bundle verify: OK — {} files, payload {} {}, runtimes {}{profile}",
            self.files, self.payload, self.version, self.runtimes
        )
    }

    /// The profile-report lines (`--profile-report`): what the profile
    /// applied — env defaults, jail policy, staged files, CAs, anchors.
    pub fn profile_lines(&self) -> Vec<String> {
        let Some(p) = &self.profile else {
            return vec!["profile: none applied".to_string()];
        };
        vec![
            format!("profile: {} (sha256 {})", p.id, p.sha256),
            format!(
                "  environment: {} default(s) [{}]",
                p.environment.len(),
                p.environment.join(", ")
            ),
            format!(
                "  jail default: {}",
                if p.jail { "declared" } else { "absent" }
            ),
            format!("  files: {} [{}]", p.files.len(), p.files.join(", ")),
            format!("  ca: {} [{}]", p.ca.len(), p.ca.join(", ")),
            format!("  anchors: {} [{}]", p.anchors.len(), p.anchors.join(", ")),
        ]
    }

    /// The `bundle_verify_schema: 1` JSON document (`verify --json`).
    pub fn to_json(&self) -> tebako_json::Value {
        use tebako_json::Value;
        let s = |v: &str| Value::String(v.to_string());
        let profile = match &self.profile {
            Some(p) => Value::Object(vec![
                ("id".into(), s(&p.id)),
                ("sha256".into(), s(&p.sha256)),
                (
                    "environment".into(),
                    Value::Array(p.environment.iter().map(|e| s(e)).collect()),
                ),
                ("jail".into(), Value::Bool(p.jail)),
                (
                    "files".into(),
                    Value::Array(p.files.iter().map(|f| s(f)).collect()),
                ),
                (
                    "ca".into(),
                    Value::Array(p.ca.iter().map(|c| s(c)).collect()),
                ),
                (
                    "anchors".into(),
                    Value::Array(p.anchors.iter().map(|a| s(a)).collect()),
                ),
            ]),
            None => Value::Null,
        };
        Value::Object(vec![
            ("bundle_verify_schema".into(), Value::Number("1".into())),
            ("ok".into(), Value::Bool(true)),
            ("files".into(), Value::Number(self.files.to_string())),
            ("payload".into(), s(&self.payload)),
            ("version".into(), s(&self.version)),
            ("platform".into(), s(&self.platform)),
            ("tebako".into(), s(&self.tebako)),
            ("runtimes".into(), Value::Number(self.runtimes.to_string())),
            (
                "commands".into(),
                Value::Array(self.commands.iter().map(|c| s(c)).collect()),
            ),
            ("profile".into(), profile),
        ])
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

/// Locate the source root inside an extraction directory: either the dir
/// itself or its single top-level directory, located by one of the
/// `markers` (`BUNDLE.yaml` for a bundle, `DELTA.yaml` for a delta,
/// `advisory-bundle.yaml` for an advisory bundle).
fn locate_extracted_root(
    temp: &Path,
    markers: &[&str],
    what: &str,
) -> Result<PathBuf, VerifyError> {
    let has_marker = |dir: &Path| markers.iter().any(|m| dir.join(m).is_file());
    if has_marker(temp) {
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
    if dirs.len() == 1 && others == 0 && has_marker(&dirs[0].1) {
        return Ok(dirs[0].1.clone());
    }
    Err(usage_error(format!(
        "{what} archive does not hold a single {what} directory ({} not found)",
        markers.join(" / ")
    )))
}

/// Materialize a bundle source (directory or `.tar.gz` archive), located
/// by its `BUNDLE.yaml` descriptor.
pub fn stage_source(source: &Path) -> Result<StagedSource, VerifyError> {
    stage_source_marked(source, DESCRIPTOR_FILE, "bundle")
}

/// Materialize a directory-or-archive source whose root carries `marker`
/// (`BUNDLE.yaml` for a bundle, `DELTA.yaml` for a delta).
pub fn stage_source_marked(
    source: &Path,
    marker: &str,
    what: &str,
) -> Result<StagedSource, VerifyError> {
    stage_source_marked_any(source, &[marker], what)
}

/// Materialize a directory-or-archive source whose root carries any of
/// `markers` (the upgrade lane accepts a bundle or a delta).
pub fn stage_source_marked_any(
    source: &Path,
    markers: &[&str],
    what: &str,
) -> Result<StagedSource, VerifyError> {
    let meta = std::fs::symlink_metadata(source).map_err(|e| {
        usage_error(format!(
            "{what} source {} is not accessible: {e}",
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
            "{what} source {} is neither a {what} directory nor a .tar.gz archive",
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
            "unsupported {what} archive {} — expected a {what} directory or a .tar.gz archive",
            source.display()
        )));
    }
    let temp = tempfile::Builder::new()
        .prefix("tebako-bundle-")
        .tempdir()
        .map_err(|e| io_error(format!("cannot create a temp dir for the {what}: {e}")))?;
    crate::archive::extract_tar_gz_safely(source, temp.path(), crate::archive::Symlinks::Allow)?;
    let root = locate_extracted_root(temp.path(), markers, what)?;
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

/// Verify the bundle's applied configuration profile (spec 48 §1,
/// tebako#1392): the manifest's `profile:` block must agree with the
/// staged `home/profile/profile.yaml` bytes (sha256), its parsed id, the
/// staged file/CA/anchor bytes, the descriptor's profile identity, and
/// the `config.yaml` the profile defaults were rendered into. Any
/// disagreement is a named integrity error (70).
fn verify_profile_block(
    root: &Path,
    manifest: &IntegrityManifest,
    descriptor: &DescriptorDoc,
    profiles: &dyn ProfileChecker,
) -> Result<Option<ProfileReport>, VerifyError> {
    let cfg = profiles.staged_config(&root.join("home")).map_err(|e| {
        integrity_error(format!(
            "bundle integrity: cannot parse the staged config.yaml: {e}"
        ))
    })?;
    let Some(p) = &manifest.profile else {
        if cfg.profile.is_some() {
            return Err(integrity_error(
                "bundle integrity: staged config.yaml records a profile identity but BUNDLE.files.yaml carries no `profile:` block",
            ));
        }
        if descriptor.profile.is_some() {
            return Err(integrity_error(
                "bundle integrity: BUNDLE.yaml records a profile identity but BUNDLE.files.yaml carries no `profile:` block",
            ));
        }
        return Ok(None);
    };
    validate_rel_path("profile manifest path", &p.path, EX_TEBAKO_USAGE)?;
    if p.path != PROFILE_STAGED_PATH {
        return Err(integrity_error(format!(
            "bundle profile: staged profile path {} is not {PROFILE_STAGED_PATH}",
            p.path
        )));
    }
    if !(p.sha256.len() == 64 && p.sha256.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err(integrity_error(format!(
            "bundle profile: sha256 \"{}\" is not 64 hex characters",
            p.sha256
        )));
    }
    let staged_path = root.join(&p.path);
    let raw = std::fs::read(&staged_path).map_err(|e| {
        integrity_error(format!(
            "bundle profile: cannot read the staged profile {}: {e}",
            staged_path.display()
        ))
    })?;
    let actual = sha256_hex(&raw);
    if !actual.eq_ignore_ascii_case(&p.sha256) {
        return Err(integrity_error(format!(
            "bundle profile: sha256 mismatch for {} — manifest {}, actual {actual} (the staged profile was tampered with)",
            p.path, p.sha256
        )));
    }
    let doc = profiles
        .parse_profile_document(&raw, Path::new(&p.path))
        .map_err(|e| integrity_error(format!("bundle profile: {e}")))?;
    if doc.id != p.id {
        return Err(integrity_error(format!(
            "bundle profile: manifest id \"{}\" disagrees with the staged profile's id \"{}\"",
            p.id, doc.id
        )));
    }
    // The staged profile surfaces: each declared file/CA/anchor must
    // exist at its canonical staged path with the recorded digest.
    let check = |staged: &str, want_sha: &str, what: &str| -> Result<(), VerifyError> {
        validate_rel_path(what, staged, EX_TEBAKO_USAGE)?;
        let path = root.join(staged);
        let bytes = std::fs::read(&path).map_err(|e| {
            integrity_error(format!("bundle profile: missing {what} {staged}: {e}"))
        })?;
        let actual = sha256_hex(&bytes);
        if !actual.eq_ignore_ascii_case(want_sha) {
            return Err(integrity_error(format!(
                "bundle profile: sha256 mismatch for {what} {staged} — manifest {want_sha}, actual {actual}"
            )));
        }
        Ok(())
    };
    for f in &p.files {
        let expected = staged_file_path(&f.path);
        if f.staged != expected {
            return Err(integrity_error(format!(
                "bundle profile: file {} is staged at {} — expected {expected}",
                f.path, f.staged
            )));
        }
        check(&f.staged, &f.sha256, "profile file")?;
        let meta = std::fs::metadata(root.join(&f.staged)).map_err(|e| {
            integrity_error(format!("bundle profile: cannot stat {}: {e}", f.staged))
        })?;
        if meta.len() != f.size {
            return Err(integrity_error(format!(
                "bundle profile: size mismatch for profile file {} — manifest {}, actual {}",
                f.staged,
                f.size,
                meta.len()
            )));
        }
        let in_doc = doc.files.contains(&f.path);
        if !in_doc {
            return Err(integrity_error(format!(
                "bundle profile: manifest lists file \"{}\" the staged profile does not declare",
                f.path
            )));
        }
    }
    for d in &doc.files {
        if !p.files.iter().any(|f| f.path == *d) {
            return Err(integrity_error(format!(
                "bundle profile: staged profile declares file \"{d}\" the manifest does not list"
            )));
        }
    }
    for c in &p.ca {
        let expected = staged_ca_path(&c.name);
        if c.staged != expected {
            return Err(integrity_error(format!(
                "bundle profile: CA {} is staged at {} — expected {expected}",
                c.name, c.staged
            )));
        }
        check(&c.staged, &c.sha256, "profile CA")?;
    }
    for a in &p.anchors {
        let expected = staged_anchor_path(&a.fingerprint);
        if a.staged != expected {
            return Err(integrity_error(format!(
                "bundle profile: anchor {} is staged at {} — expected {expected}",
                a.fingerprint, a.staged
            )));
        }
        check(&a.staged, &a.sha256, "profile anchor")?;
    }
    // The profile identity must be rendered into config.yaml and, when
    // the descriptor carries one, into BUNDLE.yaml — one identity, every
    // surface.
    let cfg_profile = cfg.profile.as_ref().ok_or_else(|| {
        integrity_error(format!(
            "bundle profile: staged config.yaml carries no profile identity — the profile {} was not applied",
            p.id
        ))
    })?;
    if cfg_profile.id != p.id || !cfg_profile.sha256.eq_ignore_ascii_case(&p.sha256) {
        return Err(integrity_error(format!(
            "bundle profile: staged config.yaml records profile {} ({}), but the manifest pins {} ({})",
            cfg_profile.id, cfg_profile.sha256, p.id, p.sha256
        )));
    }
    if let Some(dp) = &descriptor.profile {
        if dp.id != p.id || !dp.sha256.eq_ignore_ascii_case(&p.sha256) {
            return Err(integrity_error(format!(
                "bundle profile: BUNDLE.yaml records profile {} ({}), but the manifest pins {} ({})",
                dp.id, dp.sha256, p.id, p.sha256
            )));
        }
    }
    if cfg.environment != doc.environment {
        return Err(integrity_error(
            "bundle profile: staged config.yaml environment: defaults disagree with the staged profile's environment: block",
        ));
    }
    if cfg.jail != doc.jail {
        return Err(integrity_error(
            "bundle profile: staged config.yaml jail: default disagrees with the staged profile's jail: block",
        ));
    }
    Ok(Some(ProfileReport {
        id: p.id.clone(),
        sha256: p.sha256.clone(),
        files: p.files.iter().map(|f| f.path.clone()).collect(),
        ca: p.ca.iter().map(|c| c.name.clone()).collect(),
        anchors: p.anchors.iter().map(|a| a.fingerprint.clone()).collect(),
        environment: doc.environment.keys().cloned().collect(),
        jail: doc.jail.is_some(),
    }))
}

// ---------------------------------------------------------------------
// The profile verification seam (spec 48 §1, tebako#1392)
// ---------------------------------------------------------------------

/// The facts the shared bundle verifier needs from the staged profile
/// document (`home/profile/profile.yaml`).
#[derive(Debug, Clone)]
pub struct ProfileFacts {
    pub id: String,
    /// The declared file target paths (in document order).
    pub files: Vec<String>,
    pub environment: BTreeMap<String, String>,
    pub jail: Option<tpkg::jail::HostJail>,
}

/// The profile-applied sections of the staged `home/config.yaml`.
#[derive(Debug, Clone)]
pub struct ConfigFacts {
    pub profile: Option<ProfileIdentity>,
    pub environment: BTreeMap<String, String>,
    pub jail: Option<tpkg::jail::HostJail>,
}

/// How the shared bundle verifier parses the staged profile document and
/// the staged config.yaml. The full CLI supplies its complete fail-closed
/// profile validator (`tebako_cli::profile`); the standalone verifier
/// supplies [`DefaultProfileChecker`] (a pure-Rust subset parser — the
/// staged bytes are already pinned by the manifest sha256, so the
/// standalone checks are the cross-surface integrity rules).
pub trait ProfileChecker {
    fn parse_profile_document(&self, raw: &[u8], path: &Path) -> Result<ProfileFacts, String>;
    fn staged_config(&self, home: &Path) -> Result<ConfigFacts, String>;
}

/// The pure-Rust profile checker of the standalone verifier.
#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultProfileChecker;

#[derive(serde::Deserialize)]
struct StagedProfileDoc {
    #[serde(default)]
    schema_version: Option<u32>,
    id: String,
    #[serde(default)]
    environment: BTreeMap<String, String>,
    #[serde(default)]
    jail: Option<tpkg::jail::HostJail>,
    #[serde(default)]
    files: Vec<StagedProfileFileDoc>,
}

#[derive(serde::Deserialize)]
struct StagedProfileFileDoc {
    path: String,
}

#[derive(serde::Deserialize)]
struct StagedConfigDoc {
    #[serde(default)]
    profile: Option<ProfileIdentity>,
    #[serde(default)]
    environment: BTreeMap<String, String>,
    #[serde(default)]
    jail: Option<tpkg::jail::HostJail>,
}

impl ProfileChecker for DefaultProfileChecker {
    fn parse_profile_document(&self, raw: &[u8], path: &Path) -> Result<ProfileFacts, String> {
        let text = std::str::from_utf8(raw)
            .map_err(|e| format!("profile {}: not UTF-8: {e}", path.display()))?;
        let doc: StagedProfileDoc = serde_norway::from_str(text)
            .map_err(|e| format!("profile {} does not parse: {e}", path.display()))?;
        let Some(version) = doc.schema_version else {
            return Err(format!(
                "profile {} carries no schema_version — this verifier reads profile schema_version 1",
                path.display()
            ));
        };
        if version != 1 {
            return Err(format!(
                "profile {} carries schema_version {version} — this verifier speaks 1; upgrade",
                path.display()
            ));
        }
        if doc.id.is_empty()
            || !doc
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        {
            return Err(format!(
                "profile {}: id \"{}\" is malformed — the grammar is [A-Za-z0-9._-]+",
                path.display(),
                doc.id
            ));
        }
        if let Some(jail) = &doc.jail {
            jail.validate()
                .map_err(|e| format!("profile {}: jail: {e}", path.display()))?;
        }
        for entry in &doc.files {
            let valid = !entry.path.is_empty()
                && !entry.path.starts_with('/')
                && !entry.path.contains('\\')
                && entry
                    .path
                    .split('/')
                    .all(|seg| !seg.is_empty() && seg != "." && seg != "..");
            if !valid {
                return Err(format!(
                    "profile {}: files[].path \"{}\" is not a bare relative path",
                    path.display(),
                    entry.path
                ));
            }
        }
        Ok(ProfileFacts {
            id: doc.id,
            files: doc.files.into_iter().map(|f| f.path).collect(),
            environment: doc.environment,
            jail: doc.jail,
        })
    }

    fn staged_config(&self, home: &Path) -> Result<ConfigFacts, String> {
        let path = home.join("config.yaml");
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(ConfigFacts {
                    profile: None,
                    environment: BTreeMap::new(),
                    jail: None,
                })
            }
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        let cfg: StagedConfigDoc = serde_norway::from_str(&text)
            .map_err(|e| format!("cannot parse {}: {e}", path.display()))?;
        Ok(ConfigFacts {
            profile: cfg.profile,
            environment: cfg.environment,
            jail: cfg.jail,
        })
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let mut h = sha2::Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Verify an already-materialized bundle tree.
pub fn verify_root(root: &Path, profiles: &dyn ProfileChecker) -> Result<Verified, VerifyError> {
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
    let profile = verify_profile_block(root, &manifest, &descriptor, profiles)?;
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
        profile,
    };
    Ok(Verified {
        descriptor,
        manifest,
        report,
    })
}

/// `tebako bundle verify <dir-or-archive.tar.gz>` — fully offline: no
/// transport, no fetch call, no network configuration lookup.
pub fn verify(source: &Path, profiles: &dyn ProfileChecker) -> Result<VerifyReport, VerifyError> {
    let staged = stage_source(source)?;
    let verified = verify_root(&staged.root, profiles)?;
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
pub fn diff(
    old: &Path,
    new: &Path,
    profiles: &dyn ProfileChecker,
) -> Result<BundleDiff, VerifyError> {
    let old_staged = stage_source(old)?;
    let old_verified = verify_root(&old_staged.root, profiles)?;
    let new_staged = stage_source(new)?;
    let new_verified = verify_root(&new_staged.root, profiles)?;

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
