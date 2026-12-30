//! `tebako profile validate` and the declarative configuration profile
//! model (spec 48 §1, tebako#1392): the authoring grammar an air-gapped
//! operator pre-packages — `environment` defaults, `trust` CA PEMs and
//! signing-key anchor pins, the `jail` default policy, staged `files`
//! (modes/owners; bare relative paths, no traversal), offline
//! `registries` mirrors, and per-engine `runtime` preferences.
//!
//! The profile is validated strictly and fail-closed: every malformed
//! section is a named error (exit 65) naming the field and the remedy,
//! and an unreadable input file is the I/O class (74). The schema SSOT
//! is `docs/spec/schemas/profile.yaml`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::TebakoError;

/// The manifest/authoring class (malformed profile or schema version).
pub const EX_MANIFEST: i32 = 65;
/// The I/O class (unreadable profile input, missing referenced file).
pub const EX_IO: i32 = 74;

/// The profile schema version this tool speaks.
pub const PROFILE_SCHEMA_VERSION: u32 = 1;

fn err(message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, EX_MANIFEST)
}

fn io_err(path: &Path, e: &std::io::Error) -> TebakoError {
    TebakoError::new(format!("{}: {e}", path.display()), EX_IO)
}

/// The profile document (schema `profile.yaml`, version 1). Unknown keys
/// are ignored within the MAJOR (spec 18 §3.2); every known key is
/// validated fail-closed.
#[derive(Debug, Clone, Deserialize)]
pub struct ProfileDoc {
    #[serde(default)]
    pub schema_version: Option<u32>,
    pub id: String,
    #[serde(default)]
    pub environment: BTreeMap<String, String>,
    #[serde(default)]
    pub trust: TrustSection,
    #[serde(default)]
    pub jail: Option<tpkg::jail::HostJail>,
    #[serde(default)]
    pub files: Vec<ProfileFileDoc>,
    #[serde(default)]
    pub registries: Vec<tebako_shim::config::RegistryBookEntry>,
    #[serde(default)]
    pub runtime: BTreeMap<String, tebako_shim::config::RuntimePref>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TrustSection {
    #[serde(default)]
    pub extra_ca: Vec<CaEntry>,
    #[serde(default)]
    pub anchors: Vec<AnchorEntry>,
}

/// One `trust.extra_ca` entry: a bare profile-relative PEM path or a
/// `{file, name}` map naming the store file.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum CaEntry {
    Path(String),
    Map {
        file: String,
        #[serde(default)]
        name: Option<String>,
    },
}

impl CaEntry {
    fn file(&self) -> &str {
        match self {
            CaEntry::Path(p) => p,
            CaEntry::Map { file, .. } => file,
        }
    }
    fn name(&self) -> Option<&str> {
        match self {
            CaEntry::Path(_) => None,
            CaEntry::Map { name, .. } => name.as_deref(),
        }
    }
}

/// One `trust.anchors` entry: a public key export pinned by fingerprint
/// (and optionally keyid) — the profile's trust-anchor binding.
#[derive(Debug, Clone, Deserialize)]
pub struct AnchorEntry {
    pub key: String,
    #[serde(default)]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub keyid: Option<String>,
}

/// One declarative `files` entry: inline `content` or a `source` path
/// relative to the profile file's directory, staged at `path` inside the
/// profile tree with the declared `mode` (default `0644`) and optional
/// `owner` metadata.
#[derive(Debug, Clone, Deserialize)]
pub struct ProfileFileDoc {
    pub path: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub owner: Option<String>,
}

/// A validated, resolved profile: the exact bytes (the digest anchor),
/// the parsed sections, and the referenced file bytes ready to stage.
#[derive(Debug, Clone)]
pub struct ResolvedProfile {
    pub id: String,
    /// sha256 of the profile document's verbatim bytes.
    pub sha256: String,
    /// The verbatim profile bytes (staged as `home/profile/profile.yaml`).
    pub raw: Vec<u8>,
    pub environment: BTreeMap<String, String>,
    pub jail: Option<tpkg::jail::HostJail>,
    pub files: Vec<ResolvedFile>,
    pub cas: Vec<ResolvedCa>,
    pub anchors: Vec<ResolvedAnchor>,
    pub registries: Vec<tebako_shim::config::RegistryBookEntry>,
    pub runtime: BTreeMap<String, tebako_shim::config::RuntimePref>,
}

#[derive(Debug, Clone)]
pub struct ResolvedFile {
    pub path: String,
    pub bytes: Vec<u8>,
    pub sha256: String,
    pub size: u64,
    pub mode: u32,
    pub mode_text: String,
    pub owner: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ResolvedCa {
    pub name: String,
    pub bytes: Vec<u8>,
    pub sha256: String,
}

#[derive(Debug, Clone)]
pub struct ResolvedAnchor {
    pub fingerprint: String,
    pub keyid: String,
    pub bytes: Vec<u8>,
    pub sha256: String,
}

/// The staged location of the profile document inside a bundle tree.
pub const PROFILE_STAGED_PATH: &str = "home/profile/profile.yaml";
/// The staged profile-files root (target paths join under it).
pub const PROFILE_FILES_PREFIX: &str = "home/profile/files";

/// Validate a bare relative path: non-empty, no root, no backslash, no
/// colon, no NUL, no `.`/`..`/empty segments — a traversal is a named
/// refusal (spec 16 §6.2).
fn validate_bare_relative(what: &str, path: &str) -> Result<(), TebakoError> {
    let bad = path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.contains(':')
        || path.contains('\0')
        || path
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == "..");
    if bad {
        return Err(err(format!(
            "{what} \"{path}\" is not a bare relative path — no leading slash, no `..`, no backslash, no colon"
        )));
    }
    Ok(())
}

fn parse_mode(text: Option<&str>) -> Result<(u32, String), TebakoError> {
    let Some(raw) = text else {
        return Ok((0o644, "0644".to_string()));
    };
    let digits = raw.strip_prefix("0o").unwrap_or(raw);
    if !(digits.len() == 3 || digits.len() == 4)
        || !digits.bytes().all(|b| (b'0'..=b'7').contains(&b))
    {
        return Err(err(format!(
            "file mode \"{raw}\" is not an octal mode (0644 / 600 / 0755)"
        )));
    }
    let value = u32::from_str_radix(digits, 8)
        .map_err(|_| err(format!("file mode \"{raw}\" is not octal")))?;
    if value > 0o777 {
        return Err(err(format!(
            "file mode \"{raw}\" sets setuid/setgid/sticky bits — only permission bits (up to 0777) are accepted"
        )));
    }
    Ok((value, format!("{value:04o}")))
}

fn valid_owner(owner: &str) -> bool {
    let (user, group) = match owner.split_once(':') {
        Some((u, g)) => (u, Some(g)),
        None => (owner, None),
    };
    let ok_part = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            && !part.starts_with('-')
    };
    ok_part(user) && group.map(ok_part).unwrap_or(true)
}

/// Read a file referenced by the profile, resolved relative to the
/// profile document's directory (a bare relative path, never traversal).
fn read_relative(
    profile_path: &Path,
    base: &Path,
    what: &str,
    rel: &str,
) -> Result<Vec<u8>, TebakoError> {
    validate_bare_relative(what, rel)
        .map_err(|e| err(format!("profile {}: {}", profile_path.display(), e.message)))?;
    let full = base.join(rel);
    std::fs::read(&full).map_err(|e| {
        TebakoError::new(
            format!(
                "profile {}: cannot read {what} \"{rel}\" ({}): {e}",
                profile_path.display(),
                full.display()
            ),
            EX_IO,
        )
    })
}

impl ResolvedProfile {
    /// Parse, validate and resolve the profile at `path` (referenced
    /// files resolve relative to its parent directory).
    pub fn load(path: &Path) -> Result<Self, TebakoError> {
        let raw = std::fs::read(path).map_err(|e| io_err(path, &e))?;
        let base = path.parent().unwrap_or_else(|| Path::new("."));
        Self::from_bytes(&raw, base, path)
    }

    /// Validate profile bytes with referenced files resolved against `base`.
    pub fn from_bytes(raw: &[u8], base: &Path, path: &Path) -> Result<Self, TebakoError> {
        let doc = parse_profile_document(raw, path)?;

        // files
        let mut files = Vec::new();
        let mut seen_files = BTreeSet::new();
        for entry in &doc.files {
            validate_bare_relative("files[].path", &entry.path)
                .map_err(|e| err(format!("profile {}: {}", path.display(), e.message)))?;
            if !seen_files.insert(entry.path.clone()) {
                return Err(err(format!(
                    "profile {}: files lists \"{}\" twice",
                    path.display(),
                    entry.path
                )));
            }
            let bytes = match (&entry.source, &entry.content) {
                (Some(src), None) => read_relative(path, base, "files[].source", src)?,
                (None, Some(content)) => content.as_bytes().to_vec(),
                (Some(_), Some(_)) => {
                    return Err(err(format!(
                        "profile {}: files \"{}\" declares both source and content — choose one",
                        path.display(),
                        entry.path
                    )))
                }
                (None, None) => {
                    return Err(err(format!(
                        "profile {}: files \"{}\" declares neither source nor content",
                        path.display(),
                        entry.path
                    )))
                }
            };
            let (mode, mode_text) = parse_mode(entry.mode.as_deref())
                .map_err(|e| err(format!("profile {}: {}", path.display(), e.message)))?;
            if let Some(owner) = &entry.owner {
                if !valid_owner(owner) {
                    return Err(err(format!(
                        "profile {}: files \"{}\" owner \"{owner}\" is malformed — expected <user> or <user>:<group>",
                        path.display(),
                        entry.path
                    )));
                }
            }
            files.push(ResolvedFile {
                path: entry.path.clone(),
                size: bytes.len() as u64,
                sha256: tebako_resolve::sha256_hex(&bytes),
                bytes,
                mode,
                mode_text,
                owner: entry.owner.clone(),
            });
        }

        // trust.extra_ca
        let mut cas = Vec::new();
        let mut seen_ca = BTreeSet::new();
        for entry in &doc.trust.extra_ca {
            let rel = entry.file();
            validate_bare_relative("trust.extra_ca[]", rel)
                .map_err(|e| err(format!("profile {}: {}", path.display(), e.message)))?;
            let bytes = read_relative(path, base, "trust.extra_ca", rel)?;
            crate::trust::validate_pem(&base.join(rel), &bytes)
                .map_err(|e| err(format!("profile {}: {}", path.display(), e.message)))?;
            let name = match entry.name() {
                Some(name) => name.to_string(),
                None => Path::new(rel)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_string(),
            };
            if !crate::trust::valid_name(&name) {
                return Err(err(format!(
                    "profile {}: CA name \"{name}\" is malformed — the CA store name grammar is [A-Za-z0-9._-]+",
                    path.display()
                )));
            }
            if !seen_ca.insert(name.clone()) {
                return Err(err(format!(
                    "profile {}: trust.extra_ca declares CA \"{name}\" twice",
                    path.display()
                )));
            }
            cas.push(ResolvedCa {
                name,
                sha256: tebako_resolve::sha256_hex(&bytes),
                bytes,
            });
        }

        // trust.anchors
        let mut anchors = Vec::new();
        let mut seen_anchor = BTreeSet::new();
        for entry in &doc.trust.anchors {
            validate_bare_relative("trust.anchors[].key", &entry.key)
                .map_err(|e| err(format!("profile {}: {}", path.display(), e.message)))?;
            let bytes = read_relative(path, base, "trust.anchors", &entry.key)?;
            let fingerprint = tebako_signer::public_key_fingerprint(&bytes)
                .map(|fp| fp.to_uppercase())
                .map_err(|e| {
                    err(format!(
                        "profile {}: trust.anchors key \"{}\" is not a usable public key: {e}",
                        path.display(),
                        entry.key
                    ))
                })?;
            if let Some(declared) = &entry.fingerprint {
                let want = declared.trim().to_ascii_uppercase();
                let len_ok = want.len() == 40 || want.len() == 64;
                if !len_ok || !want.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(err(format!(
                        "profile {}: trust.anchors fingerprint \"{declared}\" is not 40 or 64 hex characters",
                        path.display()
                    )));
                }
                if want != fingerprint {
                    return Err(err(format!(
                        "profile {}: trust.anchors key \"{}\" fingerprints to {fingerprint}, not the declared {want} — the pin does not match the key",
                        path.display(),
                        entry.key
                    )));
                }
            }
            let keyid = tebako_signer::hex_lower(
                &tebako_signer::keyid_bytes_from_fingerprint(&fingerprint).map_err(|e| {
                    err(format!(
                        "profile {}: trust.anchors key \"{}\": {e}",
                        path.display(),
                        entry.key
                    ))
                })?,
            );
            if let Some(declared_keyid) = &entry.keyid {
                if !declared_keyid.trim().eq_ignore_ascii_case(&keyid) {
                    return Err(err(format!(
                        "profile {}: trust.anchors key \"{}\" keyid is {keyid}, not the declared {}",
                        path.display(),
                        entry.key,
                        declared_keyid.trim()
                    )));
                }
            }
            if !seen_anchor.insert(fingerprint.clone()) {
                return Err(err(format!(
                    "profile {}: trust.anchors pins {fingerprint} twice",
                    path.display()
                )));
            }
            anchors.push(ResolvedAnchor {
                fingerprint,
                keyid,
                sha256: tebako_resolve::sha256_hex(&bytes),
                bytes,
            });
        }

        Ok(ResolvedProfile {
            id: doc.id,
            sha256: tebako_resolve::sha256_hex(raw),
            raw: raw.to_vec(),
            environment: doc.environment,
            jail: doc.jail,
            files,
            cas,
            anchors,
            registries: doc.registries,
            runtime: doc.runtime,
        })
    }
}

/// One validated profile report row (for `tebako profile validate`).
#[derive(Debug, Clone)]
pub struct ValidationReport {
    pub id: String,
    pub sha256: String,
    pub environment: usize,
    pub jail: bool,
    pub files: usize,
    pub ca: usize,
    pub anchors: usize,
    pub registries: usize,
    pub runtime: usize,
}

impl ValidationReport {
    pub fn of(p: &ResolvedProfile) -> Self {
        ValidationReport {
            id: p.id.clone(),
            sha256: p.sha256.clone(),
            environment: p.environment.len(),
            jail: p.jail.is_some(),
            files: p.files.len(),
            ca: p.cas.len(),
            anchors: p.anchors.len(),
            registries: p.registries.len(),
            runtime: p.runtime.len(),
        }
    }

    pub fn summary(&self) -> String {
        format!(
            "tebako profile validate: OK — profile {} (sha256 {}), {} environment default(s), jail {}, {} file(s), {} CA(s), {} anchor(s), {} registry(ies), {} runtime line(s)",
            self.id,
            &self.sha256[..self.sha256.len().min(12)],
            self.environment,
            if self.jail { "declared" } else { "absent" },
            self.files,
            self.ca,
            self.anchors,
            self.registries,
            self.runtime
        )
    }
}

/// Parse and validate a profile document (schema version, id, environment,
/// jail, registries, runtime) WITHOUT resolving the files/CA/anchor inputs
/// — the staged copy's verification path uses this (the bundle carries
/// resolved bytes, never the authoring-time source paths).
pub fn parse_profile_document(raw: &[u8], path: &Path) -> Result<ProfileDoc, TebakoError> {
    let text = std::str::from_utf8(raw)
        .map_err(|e| err(format!("profile {}: not UTF-8: {e}", path.display())))?;
    let doc: ProfileDoc = serde_norway::from_str(text)
        .map_err(|e| err(format!("profile {} does not parse: {e}", path.display())))?;
    let Some(version) = doc.schema_version else {
        return Err(err(format!(
            "profile {} carries no schema_version — this tebako reads profile schema_version {PROFILE_SCHEMA_VERSION}",
            path.display()
        )));
    };
    if version != PROFILE_SCHEMA_VERSION {
        return Err(err(format!(
            "profile {} carries schema_version {version} — this tebako speaks {PROFILE_SCHEMA_VERSION}; upgrade",
            path.display()
        )));
    }
    if !tebako_shim::config::valid_profile_id(&doc.id) {
        return Err(err(format!(
            "profile {}: id \"{}\" is malformed — the grammar is [A-Za-z0-9._-]+",
            path.display(),
            doc.id
        )));
    }
    tebako_shim::config::validate_environment_defaults(&doc.environment)
        .map_err(|e| err(format!("profile {}: {}", path.display(), e.message)))?;
    if let Some(spec) = doc.environment.get("TEBAKO_JAIL") {
        tpkg::jail::HostJail::parse_env_spec(spec).map_err(|e| {
            err(format!(
                "profile {}: environment.TEBAKO_JAIL does not parse: {e}",
                path.display()
            ))
        })?;
        if doc.jail.is_some() {
            return Err(err(format!(
                "profile {} declares both a structured `jail:` block and environment.TEBAKO_JAIL — declare one jail policy",
                path.display()
            )));
        }
    }
    if let Some(jail) = &doc.jail {
        jail.validate()
            .map_err(|e| err(format!("profile {}: jail: {e}", path.display())))?;
    }
    // registries: the same book validation `config.yaml` runs at load.
    let book = tebako_shim::config::UserConfig {
        registries: doc.registries.clone(),
        ..Default::default()
    };
    book.registry_book().map_err(|e| {
        err(format!(
            "profile {}: registries: {}",
            path.display(),
            e.message
        ))
    })?;
    for (engine, pref) in &doc.runtime {
        if pref.version.trim().is_empty() {
            return Err(err(format!(
                "profile {}: runtime.{engine} carries an empty version",
                path.display()
            )));
        }
    }
    for entry in &doc.files {
        validate_bare_relative("files[].path", &entry.path)
            .map_err(|e| err(format!("profile {}: {}", path.display(), e.message)))?;
    }
    Ok(doc)
}

/// `tebako profile validate <file>` — parse + validate fail-closed.
pub fn validate(path: &Path) -> Result<ValidationReport, TebakoError> {
    let resolved = ResolvedProfile::load(path)?;
    Ok(ValidationReport::of(&resolved))
}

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

/// A profile document path resolved relative to a base directory (the
/// CLI's convenience for `--profile` relative referenced files).
pub fn resolve_relative(base: &Path, rel: &str) -> PathBuf {
    base.join(rel)
}

/// The applied-configuration report `tebako config show` prints: the
/// store's profile identity and profile-applied defaults (environment,
/// jail, defaults pins, registries, runtime prefs, network, staged
/// profile files).
#[derive(Debug, Clone)]
pub struct ConfigShow {
    pub home: PathBuf,
    pub profile: Option<(String, String)>,
    pub environment: BTreeMap<String, String>,
    pub jail: Option<tpkg::jail::HostJail>,
    pub defaults: Vec<String>,
    pub registries: Vec<String>,
    pub runtimes: Vec<(String, String, String)>,
    pub network_proxy: Option<String>,
    pub network_extra_ca: Vec<String>,
    pub profile_files: Vec<String>,
}

impl ConfigShow {
    /// The `config_show_schema: 1` JSON document.
    pub fn to_json(&self) -> tebako_json::Value {
        use tebako_json::Value;
        let s = |v: &str| Value::String(v.to_string());
        let map = |m: &BTreeMap<String, String>| {
            Value::Object(
                m.iter()
                    .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                    .collect(),
            )
        };
        let profile = match &self.profile {
            Some((id, sha)) => Value::Object(vec![("id".into(), s(id)), ("sha256".into(), s(sha))]),
            None => Value::Null,
        };
        let jail = match &self.jail {
            Some(j) => Value::String(j.to_env_spec(&[])),
            None => Value::Null,
        };
        Value::Object(vec![
            ("config_show_schema".into(), Value::Number("1".into())),
            ("home".into(), s(&self.home.to_string_lossy())),
            ("profile".into(), profile),
            ("environment".into(), map(&self.environment)),
            ("jail".into(), jail),
            (
                "defaults".into(),
                Value::Array(self.defaults.iter().map(|d| s(d)).collect()),
            ),
            (
                "registries".into(),
                Value::Array(self.registries.iter().map(|r| s(r)).collect()),
            ),
            (
                "runtimes".into(),
                Value::Array(
                    self.runtimes
                        .iter()
                        .map(|(e, lv, tv)| {
                            Value::Object(vec![
                                ("engine".into(), s(e)),
                                ("version".into(), s(lv)),
                                ("tebako".into(), s(tv)),
                            ])
                        })
                        .collect(),
                ),
            ),
            (
                "network".into(),
                Value::Object(vec![
                    (
                        "proxy".into(),
                        self.network_proxy.as_deref().map(s).unwrap_or(Value::Null),
                    ),
                    (
                        "extra_ca".into(),
                        Value::Array(self.network_extra_ca.iter().map(|c| s(c)).collect()),
                    ),
                ]),
            ),
            (
                "profile_files".into(),
                Value::Array(self.profile_files.iter().map(|f| s(f)).collect()),
            ),
        ])
    }

    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![format!("home: {}", self.home.display())];
        match &self.profile {
            Some((id, sha)) => {
                out.push(format!("profile: {id} (sha256 {sha})"));
            }
            None => out.push("profile: none applied".to_string()),
        }
        out.push(format!(
            "environment: {} default(s)",
            self.environment.len()
        ));
        for (k, v) in &self.environment {
            out.push(format!("  {k}={v}"));
        }
        match &self.jail {
            Some(j) => out.push(format!("jail: {}", j.to_env_spec(&[]))),
            None => out.push("jail: none".to_string()),
        }
        if !self.defaults.is_empty() {
            out.push("defaults:".to_string());
            for d in &self.defaults {
                out.push(format!("  {d}"));
            }
        }
        if !self.registries.is_empty() {
            out.push("registries:".to_string());
            for r in &self.registries {
                out.push(format!("  {r}"));
            }
        }
        if !self.runtimes.is_empty() {
            out.push("runtimes:".to_string());
            for (e, lv, tv) in &self.runtimes {
                out.push(format!("  {e}: {lv} (tebako {tv})"));
            }
        }
        if let Some(proxy) = &self.network_proxy {
            out.push(format!("network.proxy: {proxy}"));
        }
        if !self.network_extra_ca.is_empty() {
            out.push(format!(
                "network.extra_ca: {}",
                self.network_extra_ca.join(", ")
            ));
        }
        if !self.profile_files.is_empty() {
            out.push("profile files:".to_string());
            for f in &self.profile_files {
                out.push(format!("  {f}"));
            }
        }
        out
    }
}

/// `tebako config show [--home <dir>]` — read the store's config.yaml and
/// report the applied profile/defaults (read-only, offline).
pub fn config_show(home: &Path) -> Result<ConfigShow, TebakoError> {
    let cfg = tebako_shim::config::load_config(home).map_err(|e| {
        TebakoError::new(
            format!(
                "cannot read the store config in {}: {}",
                home.display(),
                e.message
            ),
            e.code.into(),
        )
    })?;
    let mut defaults: Vec<String> = Vec::new();
    for (tool, pin) in &cfg.defaults {
        match pin {
            tebako_shim::config::DefaultPin::Version(v) => {
                defaults.push(format!("{tool}: {v}"));
            }
            tebako_shim::config::DefaultPin::Full {
                version,
                slices,
                registry,
            } => {
                let mut row = format!("{tool}:");
                if let Some(v) = version {
                    row.push_str(&format!(" version {v}"));
                }
                if let Some(r) = registry {
                    row.push_str(&format!(" registry {r}"));
                }
                if !slices.is_empty() {
                    row.push_str(&format!(" slices [{}]", slices.join(", ")));
                }
                defaults.push(row);
            }
        }
    }
    let mut profile_files = Vec::new();
    let files_dir = home.join("profile/files");
    if files_dir.is_dir() {
        collect_rel_files(&files_dir, &files_dir, &mut profile_files)?;
        profile_files.sort();
    }
    Ok(ConfigShow {
        home: home.to_path_buf(),
        profile: cfg
            .profile
            .as_ref()
            .map(|p| (p.id.clone(), p.sha256.clone())),
        environment: cfg.environment,
        jail: cfg.jail,
        defaults,
        registries: cfg
            .registries
            .iter()
            .map(|r| r.reference().to_string())
            .collect(),
        runtimes: cfg
            .runtimes
            .iter()
            .map(|(e, p)| (e.clone(), p.version.clone(), p.tebako.clone()))
            .collect(),
        network_proxy: cfg.network.proxy,
        network_extra_ca: cfg
            .network
            .extra_ca
            .iter()
            .map(|p| p.display().to_string())
            .collect(),
        profile_files,
    })
}

fn collect_rel_files(base: &Path, dir: &Path, out: &mut Vec<String>) -> Result<(), TebakoError> {
    let read = std::fs::read_dir(dir).map_err(|e| io_err(dir, &e))?;
    for entry in read.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rel_files(base, &path, out)?;
        } else if path.is_file() {
            if let Ok(rel) = path.strip_prefix(base) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    Ok(())
}
