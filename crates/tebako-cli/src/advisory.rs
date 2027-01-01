//! `tebako advisory` — the offline advisory/VEX refresh lane (spec 50):
//! a portable, signed advisory ledger snapshot + OpenVEX document for the
//! installed set, carried into air-gapped hosts and applied without a
//! network.
//!
//! ```text
//! tebako advisory bundle [--sbom <sbom.cdx.json>] [--ledger <ledger.yaml>]
//                        [--max-age <days>] --out <dir|archive>
//                        [--key <keyid> | --key-file <path>]
//                        [--pqc-key <keyid> | --pqc-key-file <path>] [--json]
//! tebako advisory apply <bundle> --offline [--json]
//! tebako advisory verify [<bundle>] [--max-age <days>] [--json]
//! ```
//!
//! The bundle carries the advisory ledger snapshot
//! (`advisories/advisory-ledger.yaml`), the mechanically derived OpenVEX
//! (`vex.json`, the compliance bundle's one derivation — spec 45 §5), the
//! installed-set inventory it was derived against, and the detached
//! signature arms (`signatures/`, opt-in and loud when unsigned, exactly
//! like the compliance bundle). `apply` verifies the bundle strictly
//! offline and replaces `$TEBAKO_HOME/advisories/` atomically;
//! `verify` re-checks the applied snapshot (or a bundle path) and enforces
//! the `--max-age` freshness gate by name — stale is `EX_TEBAKO_ADVISORY`,
//! never a silent pass.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use tebako_advisory::Ledger;
use tebako_json::Value;

use crate::bundle as bundle_mod;
use crate::compliance::{
    self, derive_vex_statements, get_array, jnum, obj, s, sign_paths_with, signature_path_for,
    vex_document, write_bytes, write_json, Inventory, SigningKeys,
};
use crate::error::TebakoError;

/// The advisory bundle manifest's schema version (1 forever,
/// additive-only — the compliance bundle's law).
pub const SCHEMA_VERSION: u32 = 1;
/// The local snapshot record's schema version.
pub const SNAPSHOT_SCHEMA_VERSION: u32 = 1;
/// The advisory bundle manifest's file name.
pub const ADVISORY_FILE: &str = "advisory-bundle.yaml";
/// The `--json` document's version key and value.
pub const DOCUMENT_KEY: &str = "advisory_schema";
pub const DOCUMENT_VERSION: u64 = 1;

/// The store-grammar directory the applied snapshot lives in.
const LOCAL_DIR: &str = "advisories";
const LOCAL_LEDGER: &str = "advisory-ledger.yaml";
const LOCAL_VEX: &str = "vex.json";
const LOCAL_SNAPSHOT: &str = "snapshot.yaml";

const EX_USAGE: i32 = 64;
const EX_MANIFEST: i32 = 65;
const EX_SIGNATURE: i32 = 71;
const EX_IO: i32 = 74;
/// The advisory-snapshot finding class (spec 50 §6): a stale snapshot,
/// an absent snapshot, a digest or VEX-derivation mismatch.
pub const EX_ADVISORY: i32 = tpkg::EX_TEBAKO_ADVISORY;
/// The rollback class (spec 50 §6/§9): a bundle revision older than the
/// applied snapshot's.
pub const EX_ROLLBACK: i32 = tpkg::EX_TEBAKO_ROLLBACK;

const USAGE: &str = "usage: tebako advisory bundle [--sbom <sbom.cdx.json>] [--ledger <ledger.yaml>] [--max-age <days>] [--revision <n>] --out <dir|archive> [--key <keyid> | --key-file <path>] [--pqc-key <keyid> | --pqc-key-file <path>] [--json]\n       tebako advisory apply <bundle-dir-or-archive> --offline [--json]\n       tebako advisory verify [<bundle-dir-or-archive>] [--max-age <days>] [--json]";

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message.into(), code)
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn age_seconds(generated_at: &str, now: u64) -> Result<u64, TebakoError> {
    let produced = crate::audit::parse_time(generated_at).map_err(|_| {
        err(
            EX_MANIFEST,
            format!(
                "advisory timestamp '{generated_at}' is not RFC 3339 UTC (YYYY-MM-DDTHH:MM:SSZ)"
            ),
        )
    })?;
    Ok(now.saturating_sub(produced))
}

fn expires_after(generated_at: &str, max_age_days: u64) -> Result<String, TebakoError> {
    let produced = crate::audit::parse_time(generated_at).map_err(|_| {
        err(
            EX_MANIFEST,
            format!("advisory timestamp '{generated_at}' is not RFC 3339 UTC"),
        )
    })?;
    Ok(crate::audit_event::rfc3339_utc(
        produced.saturating_add(max_age_days.saturating_mul(86_400)),
    ))
}

// ---------------------------------------------------------------------
// The document shapes
// ---------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AdvisoryComponent {
    pub name: String,
    pub version: String,
    pub purl: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct GeneratorDoc {
    name: String,
    version: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct EvidenceDoc {
    path: String,
    role: String,
    sha256: String,
    size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct ArmDoc {
    path: String,
    arm: String,
    keyid: String,
    covers: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SignerDoc {
    pub keyid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pqc_keyid: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct SignaturesDoc {
    arms: Vec<ArmDoc>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct VexSummary {
    statements: u64,
    affected: u64,
    not_affected: u64,
    under_investigation: u64,
}

/// `advisory-bundle.yaml` (schema 1).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct AdvisoryBundleDoc {
    advisory_bundle_schema: u32,
    generated_at: String,
    generator: GeneratorDoc,
    /// The snapshot's monotonic revision (spec 50 §9): a bundle carrying
    /// one is refused by `apply` when it is older than the applied
    /// snapshot's revision — the same rollback rule the media manifest
    /// obeys.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_age_days: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at: Option<String>,
    inventory_source: String,
    ledger_source: String,
    components: Vec<AdvisoryComponent>,
    advisory_entries: u64,
    vex_summary: VexSummary,
    signed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    signer: Option<SignerDoc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    unsigned_note: Option<String>,
    evidence: Vec<EvidenceDoc>,
    signatures: SignaturesDoc,
}

/// `$TEBAKO_HOME/advisories/snapshot.yaml` (schema 1).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SnapshotDoc {
    pub snapshot_schema: u32,
    pub bundle_digest: String,
    pub generated_at: String,
    /// The applied snapshot's revision (absent for a bundle that carried
    /// none — additive, older bundles stay applicable).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age_days: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
    pub applied_at: String,
    pub ledger_source: String,
    pub inventory_source: String,
    pub ledger_sha256: String,
    pub vex_sha256: String,
    pub components: Vec<AdvisoryComponent>,
    pub advisory_entries: u64,
    pub vex_statements: u64,
    pub signed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer: Option<SignerDoc>,
}

// ---------------------------------------------------------------------
// The request + outcomes
// ---------------------------------------------------------------------

/// The inputs of one `tebako advisory bundle` run.
#[derive(Debug, Clone, Default)]
pub struct BundleRequest {
    /// `--sbom <sbom.cdx.json>`: the installed set's CycloneDX inventory
    /// (default: the home store's installed payloads).
    pub sbom: Option<PathBuf>,
    /// `--ledger <ledger.yaml>`: the advisory ledger snapshot (default:
    /// the locally applied snapshot, else an empty ledger).
    pub ledger: Option<PathBuf>,
    /// `--max-age <days>`: the snapshot's validity window; recorded as
    /// `expires_at` and enforced by `verify`/`apply`.
    pub max_age_days: Option<u64>,
    /// `--revision <n>`: the snapshot's monotonic revision; `apply`
    /// refuses a bundle whose revision is older than the applied
    /// snapshot's (spec 50 §9).
    pub revision: Option<u64>,
    /// The signing-key flags (opt-in, unsigned loudly — like the
    /// compliance bundle).
    pub keys: SigningKeys,
    /// `--out <dir|archive>`: a directory, or a `.tar.gz` / `.tgz` file.
    pub out: PathBuf,
}

/// What a `advisory bundle` run produced.
#[derive(Debug, Clone)]
pub struct BundleOutcome {
    pub dir: Option<PathBuf>,
    pub archive: Option<PathBuf>,
    pub revision: Option<u64>,
    pub signed: bool,
    pub keyid: Option<String>,
    pub pqc_keyid: Option<String>,
    pub ledger_source: String,
    pub inventory_source: String,
    pub advisory_entries: usize,
    pub vex_statements: usize,
    pub components: usize,
    pub generated_at: String,
    pub expires_at: Option<String>,
}

/// What an `advisory apply` run installed.
#[derive(Debug, Clone)]
pub struct ApplyOutcome {
    pub snapshot_dir: PathBuf,
    pub revision: Option<u64>,
    pub signed: bool,
    pub advisory_entries: usize,
    pub vex_statements: usize,
    pub components: usize,
    pub generated_at: String,
    pub expires_at: Option<String>,
    pub applied_at: String,
}

/// What an `advisory verify` run confirmed.
#[derive(Debug, Clone)]
pub struct VerifyOutcome {
    /// `local` (the applied snapshot) or `bundle` (a bundle path).
    pub source: &'static str,
    pub signed: bool,
    pub advisory_entries: usize,
    pub vex_statements: usize,
    pub components: usize,
    pub generated_at: String,
    pub expires_at: Option<String>,
    pub age_seconds: u64,
}

// ---------------------------------------------------------------------
// Inventory + ledger helpers
// ---------------------------------------------------------------------

fn installed_store_components(home: &Path) -> Result<Vec<AdvisoryComponent>, TebakoError> {
    let payloads = home.join("payloads");
    if !payloads.is_dir() {
        return Ok(Vec::new());
    }
    let mut components = Vec::new();
    let mut names: Vec<_> = std::fs::read_dir(&payloads)
        .map_err(|e| err(EX_IO, format!("cannot list {}: {e}", payloads.display())))?
        .flatten()
        .collect();
    names.sort_by_key(|entry| entry.file_name());
    for payload in names {
        let dir = payload.path();
        if !dir.is_dir() {
            continue;
        }
        let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let mut versions: Vec<String> = std::fs::read_dir(&dir)
            .map_err(|e| err(EX_IO, format!("cannot list {}: {e}", dir.display())))?
            .flatten()
            .filter_map(|entry| {
                let file_name = entry.file_name().to_string_lossy().into_owned();
                file_name
                    .strip_suffix(".tfs")
                    .map(|version| version.to_string())
            })
            .collect();
        versions.sort();
        for version in versions {
            components.push(AdvisoryComponent {
                purl: format!("pkg:generic/{}@{}", name, version),
                name: name.to_string(),
                version,
            });
        }
    }
    components.sort_by(|a, b| a.purl.cmp(&b.purl));
    Ok(components)
}

fn inventory_of(components: &[AdvisoryComponent]) -> Result<Inventory, TebakoError> {
    let mut inventory = Inventory::default();
    for component in components {
        inventory
            .add(&component.name, &component.version, &component.purl)
            .map_err(|m| err(EX_MANIFEST, m))?;
    }
    Ok(inventory)
}

/// The ledger `--ledger` / local snapshot / empty lane, as (ledger, yaml
/// text, source).
fn resolve_ledger(
    req: &BundleRequest,
    home: &Path,
) -> Result<(Ledger, String, &'static str), TebakoError> {
    if let Some(path) = &req.ledger {
        let text = std::fs::read_to_string(path)
            .map_err(|e| err(EX_IO, format!("cannot read {}: {e}", path.display())))?;
        let ledger = Ledger::from_yaml(&text).map_err(|e| {
            err(
                EX_MANIFEST,
                format!("advisory ledger {}: {e}", path.display()),
            )
        })?;
        return Ok((ledger, text, "supplied"));
    }
    let local = home.join(LOCAL_DIR).join(LOCAL_LEDGER);
    if local.is_file() {
        let text = std::fs::read_to_string(&local)
            .map_err(|e| err(EX_IO, format!("cannot read {}: {e}", local.display())))?;
        let ledger = Ledger::from_yaml(&text).map_err(|e| {
            err(
                EX_MANIFEST,
                format!("advisory ledger {}: {e}", local.display()),
            )
        })?;
        return Ok((ledger, text, "local-snapshot"));
    }
    let ledger = Ledger::empty();
    let yaml = ledger.to_yaml().map_err(|e| {
        err(
            EX_MANIFEST,
            format!("cannot render the empty advisory ledger: {e}"),
        )
    })?;
    Ok((ledger, yaml, "empty"))
}

fn status_counts(statements: &[Value]) -> VexSummary {
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    for statement in statements {
        if let Some(status) = statement.find("status").and_then(Value::as_string) {
            *counts.entry(status).or_insert(0) += 1;
        }
    }
    let of = |name: &str| counts.get(name).copied().unwrap_or(0);
    VexSummary {
        statements: statements.len() as u64,
        affected: of("affected"),
        not_affected: of("not_affected"),
        under_investigation: of("under_investigation"),
    }
}

// ---------------------------------------------------------------------
// `tebako advisory bundle`
// ---------------------------------------------------------------------

/// The evidence file table of one advisory bundle: path, role, source.
const EVIDENCE_TABLE: [(&str, &str); 3] = [
    ("README.txt", "readme"),
    ("advisories/advisory-ledger.yaml", "advisories"),
    ("vex.json", "vex"),
];

fn evidence_entry(
    root: &Path,
    rel: &str,
    role: &str,
    source: Option<&str>,
) -> Result<EvidenceDoc, TebakoError> {
    let bytes = std::fs::read(root.join(rel)).map_err(|e| {
        err(
            EX_IO,
            format!("cannot read {}: {e}", root.join(rel).display()),
        )
    })?;
    Ok(EvidenceDoc {
        path: rel.to_string(),
        role: role.to_string(),
        sha256: tebako_resolve::sha256_hex(&bytes),
        size: bytes.len() as u64,
        source: source.map(str::to_string),
    })
}

fn render_readme(
    req: &BundleRequest,
    signed: bool,
    ledger_source: &str,
    entries: usize,
    components: usize,
    expires_at: Option<&str>,
) -> String {
    let mut out = String::new();
    out.push_str("Tebako advisory bundle (offline advisory/VEX snapshot)\n");
    out.push_str(&format!("advisory_bundle_schema: {SCHEMA_VERSION}\n"));
    out.push_str(&format!(
        "generator: tebako {}\n",
        env!("CARGO_PKG_VERSION")
    ));
    out.push('\n');
    if signed {
        out.push_str("SIGNED: yes — detached classical .asc and (when the key carries the\n");
        out.push_str("composite arm or --pqc-key/--pqc-key-file was given) .pqc.asc arms are\n");
        out.push_str("under signatures/. The signer's public key must be in the verifier's\n");
        out.push_str("$TEBAKO_HOME trusted keyring (tebako keys import <public-key>).\n");
    } else {
        out.push_str("SIGNED: NO — THIS BUNDLE IS UNSIGNED.\n");
        out.push_str("No signing key was supplied (--key/--key-file).\n");
    }
    out.push('\n');
    out.push_str(&format!(
        "Advisory snapshot: {entries} entr{} (source: {ledger_source})\n",
        if entries == 1 { "y" } else { "ies" }
    ));
    out.push_str(&format!("Installed set: {components} component(s)\n"));
    match expires_at {
        Some(stamp) => out.push_str(&format!(
            "Freshness window: {} day(s) — expires {stamp}\n",
            req.max_age_days.unwrap_or(0)
        )),
        None => {
            out.push_str("Freshness window: none recorded (enforce with --max-age at verify)\n")
        }
    }
    out.push('\n');
    out.push_str("Offline application and verification (no network access is used):\n");
    out.push_str("  tebako advisory apply <this-directory> --offline\n");
    out.push_str("  tebako advisory verify <this-directory> [--max-age <days>]\n");
    out.push_str("  tebako advisory verify [--max-age <days>]   # the applied local snapshot\n");
    out
}

fn sign_arms(
    home: &Path,
    keys: &SigningKeys,
    staging: &Path,
    covered: &[String],
) -> Result<(Option<SignerDoc>, Vec<ArmDoc>), TebakoError> {
    if !keys.classical_requested() {
        return Ok((None, Vec::new()));
    }
    let artifacts: Vec<PathBuf> = covered.iter().map(|rel| staging.join(rel)).collect();
    let outcome = sign_paths_with(home, keys, &artifacts)?;
    if keys.pqc_requested() && outcome.pqc_keyid.is_none() {
        return Err(err(
            EX_SIGNATURE,
            format!(
                "a PQC signing key was supplied but this build cannot serve the PQC arm ({}) — refusing to emit a classical-only advisory bundle",
                tebako_signer::pqc::compiled_out_reason()
            ),
        ));
    }
    let pqc_used = outcome.pqc_keyid.is_some();
    let mut arms = Vec::new();
    let mut sorted: Vec<String> = covered.to_vec();
    sorted.sort();
    for rel in &sorted {
        compliance::move_signature_pair(staging, rel, pqc_used)?;
        arms.push(ArmDoc {
            path: signature_path_for(rel, false),
            arm: "classical".to_string(),
            keyid: outcome.keyid.clone(),
            covers: rel.clone(),
        });
        if let Some(pqc_keyid) = &outcome.pqc_keyid {
            arms.push(ArmDoc {
                path: signature_path_for(rel, true),
                arm: "pqc".to_string(),
                keyid: pqc_keyid.clone(),
                covers: rel.clone(),
            });
        }
    }
    let signer = SignerDoc {
        keyid: outcome.keyid.clone(),
        pqc_keyid: outcome.pqc_keyid.clone(),
    };
    Ok((Some(signer), arms))
}

/// `tebako advisory bundle ... --out <dir|archive>` — compose the
/// portable advisory snapshot bundle for the installed set.
pub fn bundle(req: &BundleRequest, home: &Path) -> Result<BundleOutcome, TebakoError> {
    let out = &req.out;
    let archive_mode = bundle_mod::is_archive_path(out);
    if out.exists() {
        return Err(err(
            EX_USAGE,
            format!(
                "advisory bundle output {} already exists — choose an empty path (a bundle never overwrites)",
                out.display()
            ),
        ));
    }
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .map_err(|e| err(EX_USAGE, format!("cannot create {}: {e}", parent.display())))?;
    let staging = parent.join(format!(".advisory-bundle-staging-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| {
        err(
            EX_USAGE,
            format!("cannot create {}: {e}", staging.display()),
        )
    })?;
    let result = stage_bundle(req, home, &staging);
    let mut outcome = match result {
        Ok(outcome) => outcome,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e);
        }
    };
    if archive_mode {
        let base = bundle_mod::archive_base(out);
        let packed = bundle_mod::pack_dir_deterministic(&staging, out, &base, &[]);
        let _ = std::fs::remove_dir_all(&staging);
        packed?;
        outcome.archive = Some(out.clone());
    } else {
        if let Err(e) = std::fs::rename(&staging, out) {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(err(
                EX_USAGE,
                format!(
                    "cannot move the staged advisory bundle into {}: {e}",
                    out.display()
                ),
            ));
        }
        outcome.dir = Some(out.clone());
    }
    Ok(outcome)
}

fn stage_bundle(
    req: &BundleRequest,
    home: &Path,
    staging: &Path,
) -> Result<BundleOutcome, TebakoError> {
    let generated_at = crate::reproducible_stamp();
    let (ledger, ledger_yaml, ledger_source) = resolve_ledger(req, home)?;

    let (components, inventory_source) = match &req.sbom {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .map_err(|e| err(EX_IO, format!("cannot read {}: {e}", path.display())))?;
            let doc = tebako_json::parse(&text)
                .map_err(|e| err(EX_MANIFEST, format!("SBOM {}: {e}", path.display())))?;
            let (subject, parsed) = compliance::parse_sbom_doc_inventory(
                &doc,
                EX_MANIFEST,
                &format!("SBOM {}", path.display()),
            )?;
            let mut components = vec![AdvisoryComponent {
                name: subject.name,
                version: subject.version,
                purl: subject.purl,
            }];
            for component in parsed {
                components.push(AdvisoryComponent {
                    name: component.name,
                    version: component.version,
                    purl: component.purl,
                });
            }
            components.sort_by(|a, b| a.purl.cmp(&b.purl));
            write_bytes(&staging.join("sbom.cdx.json"), text.as_bytes())?;
            (components, "sbom")
        }
        None => {
            let components = installed_store_components(home)?;
            let source = if components.is_empty() {
                "empty"
            } else {
                "installed-store"
            };
            (components, source)
        }
    };
    let inventory = inventory_of(&components)?;
    let statements = derive_vex_statements(&ledger, &inventory, EX_MANIFEST)?;
    let summary = status_counts(&statements);
    let vex = vex_document(statements, &generated_at);
    write_bytes(
        &staging.join("advisories").join("advisory-ledger.yaml"),
        ledger_yaml.as_bytes(),
    )?;
    write_json(&staging.join("vex.json"), &vex)?;

    let expires_at = match req.max_age_days {
        Some(days) => Some(expires_after(&generated_at, days)?),
        None => None,
    };
    let signed_requested = req.keys.classical_requested();
    let readme = render_readme(
        req,
        signed_requested,
        ledger_source,
        ledger.entries.len(),
        components.len(),
        expires_at.as_deref(),
    );
    write_bytes(&staging.join("README.txt"), readme.as_bytes())?;

    let mut evidence_paths: Vec<(String, &str, Option<&str>)> = EVIDENCE_TABLE
        .iter()
        .map(|(rel, role)| {
            let source = match *rel {
                "advisories/advisory-ledger.yaml" => Some(ledger_source),
                _ => None,
            };
            (rel.to_string(), *role, source)
        })
        .collect();
    if req.sbom.is_some() {
        evidence_paths.push(("sbom.cdx.json".to_string(), "sbom", None));
    }
    evidence_paths.sort_by(|a, b| a.0.cmp(&b.0));
    let mut evidence: Vec<EvidenceDoc> = Vec::with_capacity(evidence_paths.len());
    for (rel, role, source) in &evidence_paths {
        evidence.push(evidence_entry(staging, rel, role, *source)?);
    }

    // The evidence files are signed (and their arms recorded); the
    // manifest itself is signed after it records the full arm list.
    let covered: Vec<String> = evidence_paths
        .iter()
        .map(|(rel, _, _)| rel.clone())
        .collect();
    let (signer, mut arms) = sign_arms(home, &req.keys, staging, &covered)?;
    if let Some(signer) = &signer {
        arms.push(ArmDoc {
            path: signature_path_for(ADVISORY_FILE, false),
            arm: "classical".to_string(),
            keyid: signer.keyid.clone(),
            covers: ADVISORY_FILE.to_string(),
        });
        if let Some(pqc_keyid) = &signer.pqc_keyid {
            arms.push(ArmDoc {
                path: signature_path_for(ADVISORY_FILE, true),
                arm: "pqc".to_string(),
                keyid: pqc_keyid.clone(),
                covers: ADVISORY_FILE.to_string(),
            });
        }
    }

    let doc = AdvisoryBundleDoc {
        advisory_bundle_schema: SCHEMA_VERSION,
        generated_at: generated_at.clone(),
        generator: GeneratorDoc {
            name: "tebako".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
        },
        revision: req.revision,
        max_age_days: req.max_age_days,
        expires_at: expires_at.clone(),
        inventory_source: inventory_source.to_string(),
        ledger_source: ledger_source.to_string(),
        components: components.clone(),
        advisory_entries: ledger.entries.len() as u64,
        vex_summary: summary.clone(),
        signed: signed_requested,
        signer: signer.clone(),
        unsigned_note: if signed_requested {
            None
        } else {
            Some(
                "UNSIGNED — no signing key supplied (--key/--key-file); no signature arms were emitted"
                    .to_string(),
            )
        },
        evidence,
        signatures: SignaturesDoc { arms },
    };
    let manifest_path = staging.join(ADVISORY_FILE);
    let manifest_text = serde_norway::to_string(&doc)
        .map_err(|e| err(EX_MANIFEST, format!("cannot render {ADVISORY_FILE}: {e}")))?;
    write_bytes(&manifest_path, manifest_text.as_bytes())?;

    if let Some(signer) = &signer {
        let outcome = sign_paths_with(home, &req.keys, std::slice::from_ref(&manifest_path))?;
        if outcome.keyid != signer.keyid || outcome.pqc_keyid != signer.pqc_keyid {
            return Err(err(
                EX_SIGNATURE,
                "advisory bundle: the signing key resolved differently on the manifest pass — refusing to emit",
            ));
        }
        compliance::move_signature_pair(staging, ADVISORY_FILE, signer.pqc_keyid.is_some())?;
    }

    Ok(BundleOutcome {
        dir: None,
        archive: None,
        revision: req.revision,
        signed: signed_requested,
        keyid: signer.as_ref().map(|s| s.keyid.clone()),
        pqc_keyid: signer.as_ref().and_then(|s| s.pqc_keyid.clone()),
        ledger_source: ledger_source.to_string(),
        inventory_source: inventory_source.to_string(),
        advisory_entries: ledger.entries.len(),
        vex_statements: summary.statements as usize,
        components: components.len(),
        generated_at,
        expires_at,
    })
}

// ---------------------------------------------------------------------
// Verification (shared by apply + verify)
// ---------------------------------------------------------------------

struct VerifiedBundle {
    doc: AdvisoryBundleDoc,
    ledger_entries: usize,
    vex_statements: usize,
    components: usize,
    bundle_digest: String,
}

/// The files a bundle directory may hold: the manifest, the evidence
/// table, and the declared signature arms.
fn verify_bundle_root(root: &Path, home: &Path) -> Result<VerifiedBundle, TebakoError> {
    let manifest_path = root.join(ADVISORY_FILE);
    let manifest_bytes = std::fs::read(&manifest_path).map_err(|e| {
        err(
            EX_MANIFEST,
            format!("cannot read {}: {e}", manifest_path.display()),
        )
    })?;
    let manifest_text = std::str::from_utf8(&manifest_bytes).map_err(|_| {
        err(
            EX_MANIFEST,
            format!("{} is not UTF-8", manifest_path.display()),
        )
    })?;
    let doc: AdvisoryBundleDoc = serde_norway::from_str(manifest_text).map_err(|e| {
        err(
            EX_MANIFEST,
            format!(
                "advisory manifest {} does not parse: {e}",
                manifest_path.display()
            ),
        )
    })?;
    if doc.advisory_bundle_schema != SCHEMA_VERSION {
        return Err(err(
            EX_MANIFEST,
            format!(
                "advisory manifest {} carries advisory_bundle_schema {} — this tebako reads {SCHEMA_VERSION}",
                manifest_path.display(),
                doc.advisory_bundle_schema
            ),
        ));
    }
    if !doc.generated_at.ends_with('Z') {
        return Err(err(
            EX_MANIFEST,
            format!(
                "advisory manifest generated_at '{}' is not RFC 3339 UTC (YYYY-MM-DDTHH:MM:SSZ)",
                doc.generated_at
            ),
        ));
    }
    let mut allowed: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    allowed.insert(ADVISORY_FILE.to_string());
    for evidence in &doc.evidence {
        if !compliance::safe_rel_path(&evidence.path) || evidence.path == ADVISORY_FILE {
            return Err(err(
                EX_MANIFEST,
                format!(
                    "advisory manifest evidence path '{}' is not a safe bundle path",
                    evidence.path
                ),
            ));
        }
        if !allowed.insert(evidence.path.clone()) {
            return Err(err(
                EX_MANIFEST,
                format!("advisory manifest lists evidence '{}' twice", evidence.path),
            ));
        }
    }
    for arm in &doc.signatures.arms {
        if !compliance::safe_rel_path(&arm.path) || !allowed.insert(arm.path.clone()) {
            return Err(err(
                EX_MANIFEST,
                format!(
                    "advisory manifest signature arm path '{}' is unsafe or duplicated",
                    arm.path
                ),
            ));
        }
    }
    // -- bundle completeness: no unexpected file, no symlink
    let mut files: Vec<String> = Vec::new();
    fn walk(root: &Path, prefix: &str, out: &mut Vec<String>) -> Result<(), TebakoError> {
        let dir = if prefix.is_empty() {
            root.to_path_buf()
        } else {
            root.join(prefix)
        };
        let mut children: Vec<_> = std::fs::read_dir(&dir)
            .map_err(|e| err(EX_IO, format!("cannot list {}: {e}", dir.display())))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| err(EX_IO, format!("cannot list {}: {e}", dir.display())))?;
        children.sort_by_key(|entry| entry.file_name());
        for child in children {
            let name = child.file_name().to_string_lossy().into_owned();
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let meta = std::fs::symlink_metadata(child.path()).map_err(|e| {
                err(
                    EX_IO,
                    format!("cannot stat {}: {e}", child.path().display()),
                )
            })?;
            if meta.file_type().is_symlink() {
                return Err(err(
                    EX_MANIFEST,
                    format!(
                        "advisory bundle carries symlink '{rel}' — only regular files are allowed"
                    ),
                ));
            }
            if meta.is_dir() {
                walk(root, &rel, out)?;
            } else {
                out.push(rel);
            }
        }
        Ok(())
    }
    walk(root, "", &mut files)?;
    for file in &files {
        if !allowed.contains(file.as_str()) {
            return Err(err(
                EX_MANIFEST,
                format!("unexpected file '{file}' in the advisory bundle"),
            ));
        }
    }
    // -- evidence digests
    for evidence in &doc.evidence {
        let path = root.join(&evidence.path);
        let bytes = std::fs::read(&path).map_err(|e| {
            err(
                EX_MANIFEST,
                format!("advisory evidence {} is missing: {e}", evidence.path),
            )
        })?;
        let actual = tebako_resolve::sha256_hex(&bytes);
        if !actual.eq_ignore_ascii_case(&evidence.sha256) || bytes.len() as u64 != evidence.size {
            return Err(err(
                EX_MANIFEST,
                format!(
                    "advisory evidence {} does not match its manifest digest (recorded {} / {} bytes, actual {actual} / {} bytes) — the bundle is tampered or incomplete",
                    evidence.path,
                    evidence.sha256,
                    evidence.size,
                    bytes.len()
                ),
            ));
        }
    }
    for required in ["advisories/advisory-ledger.yaml", "vex.json", "README.txt"] {
        if !doc.evidence.iter().any(|e| e.path == required) {
            return Err(err(
                EX_MANIFEST,
                format!("advisory bundle carries no '{required}' evidence"),
            ));
        }
    }
    // -- the ledger parses and the VEX is its mechanical derivation
    let ledger_text = std::fs::read_to_string(root.join("advisories/advisory-ledger.yaml"))
        .map_err(|e| {
            err(
                EX_MANIFEST,
                format!("cannot read advisories/advisory-ledger.yaml: {e}"),
            )
        })?;
    let ledger = Ledger::from_yaml(&ledger_text).map_err(|e| {
        err(
            EX_MANIFEST,
            format!("advisory ledger advisories/advisory-ledger.yaml: {e}"),
        )
    })?;
    if ledger.entries.len() as u64 != doc.advisory_entries {
        return Err(err(
            EX_MANIFEST,
            format!(
                "advisory manifest records {} ledger entries but the snapshot carries {}",
                doc.advisory_entries,
                ledger.entries.len()
            ),
        ));
    }
    let inventory = inventory_of(&doc.components)?;
    let statements = derive_vex_statements(&ledger, &inventory, EX_MANIFEST)?;
    let summary = status_counts(&statements);
    if summary != doc.vex_summary {
        return Err(err(
            EX_MANIFEST,
            format!(
                "advisory manifest vex_summary ({} statements: {} affected / {} not_affected / {} under_investigation) disagrees with the derivation from the ledger ({} / {} / {} / {})",
                doc.vex_summary.statements,
                doc.vex_summary.affected,
                doc.vex_summary.not_affected,
                doc.vex_summary.under_investigation,
                summary.statements,
                summary.affected,
                summary.not_affected,
                summary.under_investigation
            ),
        ));
    }
    let vex_text = std::fs::read_to_string(root.join("vex.json"))
        .map_err(|e| err(EX_MANIFEST, format!("cannot read vex.json: {e}")))?;
    let vex_doc =
        tebako_json::parse(&vex_text).map_err(|e| err(EX_MANIFEST, format!("vex.json: {e}")))?;
    let statements_in_file = get_array(&vex_doc, "statements", EX_MANIFEST, "vex.json")?;
    if *statements_in_file != statements {
        return Err(err(
            EX_ADVISORY,
            "vex.json does not match the mechanical derivation from the advisory ledger and the recorded inventory — the snapshot is inconsistent",
        ));
    }
    // -- signatures (opt-in, loud; TEBAKO_REQUIRE_SIGNED refuses unsigned)
    let require_signed = std::env::var("TEBAKO_REQUIRE_SIGNED").ok().as_deref() == Some("1");
    if !doc.signed {
        if files.iter().any(|f| f.ends_with(".asc")) {
            return Err(err(
                EX_SIGNATURE,
                "advisory bundle claims signed: false but carries signature files — refusing to ignore a signature",
            ));
        }
        if doc.signer.is_some() || !doc.signatures.arms.is_empty() {
            return Err(err(
                EX_SIGNATURE,
                "advisory bundle claims signed: false but records a signer or arms",
            ));
        }
        if require_signed {
            return Err(err(
                EX_SIGNATURE,
                "TEBAKO_REQUIRE_SIGNED=1 but the advisory bundle is UNSIGNED — refusing to apply an unsigned advisory snapshot",
            ));
        }
        eprintln!("tebako: WARNING: advisory bundle is UNSIGNED (no signature arms)");
    } else {
        let Some(signer) = &doc.signer else {
            return Err(err(
                EX_SIGNATURE,
                "advisory manifest claims signed: true but records no signer",
            ));
        };
        if doc.signatures.arms.is_empty() {
            return Err(err(
                EX_SIGNATURE,
                "advisory manifest claims signed: true but declares no signature arms",
            ));
        }
        let mut required: Vec<String> = doc.evidence.iter().map(|e| e.path.clone()).collect();
        required.push(ADVISORY_FILE.to_string());
        for target in &required {
            let has = |arm: &str| {
                doc.signatures
                    .arms
                    .iter()
                    .any(|entry| entry.arm == arm && entry.covers == *target)
            };
            if !has("classical") {
                return Err(err(
                    EX_SIGNATURE,
                    format!(
                        "advisory manifest claims signed: true but '{target}' has no classical signature arm"
                    ),
                ));
            }
            if signer.pqc_keyid.is_some() && !has("pqc") {
                return Err(err(
                    EX_SIGNATURE,
                    format!(
                        "advisory manifest records a PQC signer but '{target}' has no PQC signature arm"
                    ),
                ));
            }
        }
        let mut seen: std::collections::BTreeSet<(&str, &str)> = std::collections::BTreeSet::new();
        for arm in &doc.signatures.arms {
            if !seen.insert((arm.arm.as_str(), arm.covers.as_str())) {
                return Err(err(
                    EX_MANIFEST,
                    format!("duplicate {} signature arm for '{}'", arm.arm, arm.covers),
                ));
            }
            let expected_keyid = if arm.arm == "classical" {
                Some(signer.keyid.as_str())
            } else if arm.arm == "pqc" {
                signer.pqc_keyid.as_deref()
            } else {
                return Err(err(
                    EX_MANIFEST,
                    format!(
                        "signature arm '{}' declares unknown arm '{}' (expected classical or pqc)",
                        arm.path, arm.arm
                    ),
                ));
            };
            match expected_keyid {
                Some(keyid) if arm.keyid.eq_ignore_ascii_case(keyid) => {}
                Some(keyid) => {
                    return Err(err(
                        EX_SIGNATURE,
                        format!(
                            "signature arm '{}' declares keyid {} but the {} signer is {keyid}",
                            arm.path, arm.keyid, arm.arm
                        ),
                    ))
                }
                None => {
                    return Err(err(
                        EX_SIGNATURE,
                        format!(
                        "signature arm '{}' is a {} arm but the manifest records no such signer",
                        arm.path, arm.arm
                    ),
                    ))
                }
            }
            if !required.contains(&arm.covers) {
                return Err(err(
                    EX_MANIFEST,
                    format!(
                        "signature arm '{}' covers '{}' which is not an evidence or manifest file",
                        arm.path, arm.covers
                    ),
                ));
            }
            if !root.join(&arm.path).is_file() {
                return Err(err(
                    EX_SIGNATURE,
                    format!(
                        "advisory manifest declares signature arm '{}' but the file is missing",
                        arm.path
                    ),
                ));
            }
        }
        let keyring = compliance::load_keyring(home)?;
        for arm in &doc.signatures.arms {
            compliance::verify_arm_file(&keyring, root, &arm.covers, &arm.path)?;
        }
    }
    Ok(VerifiedBundle {
        ledger_entries: ledger.entries.len(),
        vex_statements: statements.len(),
        components: doc.components.len(),
        bundle_digest: format!("sha256:{}", tebako_resolve::sha256_hex(&manifest_bytes)),
        doc,
    })
}

/// The freshness gate: a snapshot/bundle older than its window is a named
/// `EX_ADVISORY` error — never a silent pass.
fn enforce_age(
    what: &str,
    generated_at: &str,
    expires_at: Option<&str>,
    max_age_days: Option<u64>,
    now: u64,
) -> Result<u64, TebakoError> {
    let age = age_seconds(generated_at, now)?;
    if let (Some(limit), Some(expires)) = (max_age_days, expires_at) {
        if let Ok(expires_unix) = crate::audit::parse_time(expires) {
            if now > expires_unix {
                return Err(err(
                    EX_ADVISORY,
                    format!(
                        "{what} is stale: it expired at {expires} (generated {generated_at}, limit {limit} day(s), age {age}s) — refresh it with `tebako advisory bundle`/`tebako advisory apply`"
                    ),
                ));
            }
        }
    }
    if let Some(limit) = max_age_days {
        let limit_secs = limit.saturating_mul(86_400);
        if age > limit_secs {
            return Err(err(
                EX_ADVISORY,
                format!(
                    "{what} is stale: generated {generated_at} is {age}s old, older than the --max-age {limit} day(s) limit ({limit_secs}s) — refresh it with `tebako advisory bundle`/`tebako advisory apply`"
                ),
            ));
        }
    }
    Ok(age)
}

/// The bundle-side age window: the manifest's recorded `expires_at` (and
/// `max_age_days`) is enforced even when `--max-age` is not passed.
fn bundle_window(doc: &AdvisoryBundleDoc) -> (Option<String>, Option<u64>) {
    (doc.expires_at.clone(), doc.max_age_days)
}

// ---------------------------------------------------------------------
// `tebako advisory apply`
// ---------------------------------------------------------------------

fn local_snapshot_dir(home: &Path) -> PathBuf {
    home.join(LOCAL_DIR)
}

/// The revision of the applied advisory snapshot, when a snapshot is
/// applied and records one — the rollback rule's local state.
fn applied_revision(home: &Path) -> Result<Option<u64>, TebakoError> {
    let path = local_snapshot_dir(home).join(LOCAL_SNAPSHOT);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(err(
                EX_ADVISORY,
                format!("advisory snapshot {} is unreadable: {e}", path.display()),
            ))
        }
    };
    let snapshot: SnapshotDoc = serde_norway::from_str(&text).map_err(|e| {
        err(
            EX_ADVISORY,
            format!("advisory snapshot {} does not parse: {e}", path.display()),
        )
    })?;
    Ok(snapshot.revision)
}

fn render_snapshot(snapshot: &SnapshotDoc) -> Result<String, TebakoError> {
    serde_norway::to_string(snapshot)
        .map_err(|e| err(EX_IO, format!("cannot render {LOCAL_SNAPSHOT}: {e}")))
}

/// `tebako advisory apply <bundle> --offline` — verify the bundle and
/// replace the local snapshot atomically (no network).
pub fn apply(source: &Path, home: &Path) -> Result<ApplyOutcome, TebakoError> {
    let staged = bundle_mod::stage_source_marked(source, ADVISORY_FILE, "advisory bundle")?;
    let verified = verify_bundle_root(&staged.root, home)?;
    let now = now_unix();
    let (expires_at, max_age_days) = bundle_window(&verified.doc);
    enforce_age(
        &format!("advisory bundle {}", source.display()),
        &verified.doc.generated_at,
        expires_at.as_deref(),
        max_age_days,
        now,
    )?;
    // The revision rule (spec 50 §9): a bundle that declares a revision
    // older than the applied snapshot's is a rollback — refused by name
    // before anything is touched.
    if let Some(revision) = verified.doc.revision {
        if let Some(applied) = applied_revision(home)? {
            if revision < applied {
                return Err(err(
                    EX_ROLLBACK,
                    format!(
                        "advisory rollback refused: bundle {} carries revision {revision} but the applied snapshot is revision {applied} — an advisory revision only moves forward",
                        source.display()
                    ),
                ));
            }
        }
    }
    let ledger_bytes = std::fs::read(staged.root.join("advisories/advisory-ledger.yaml"))
        .map_err(|e| err(EX_IO, format!("cannot read the advisory ledger: {e}")))?;
    let vex_bytes = std::fs::read(staged.root.join("vex.json"))
        .map_err(|e| err(EX_IO, format!("cannot read vex.json: {e}")))?;
    let applied_at = crate::audit_event::rfc3339_utc(now);
    let snapshot = SnapshotDoc {
        snapshot_schema: SNAPSHOT_SCHEMA_VERSION,
        bundle_digest: verified.bundle_digest.clone(),
        generated_at: verified.doc.generated_at.clone(),
        revision: verified.doc.revision,
        max_age_days,
        expires_at: expires_at.clone(),
        applied_at: applied_at.clone(),
        ledger_source: verified.doc.ledger_source.clone(),
        inventory_source: verified.doc.inventory_source.clone(),
        ledger_sha256: tebako_resolve::sha256_hex(&ledger_bytes),
        vex_sha256: tebako_resolve::sha256_hex(&vex_bytes),
        components: verified.doc.components.clone(),
        advisory_entries: verified.ledger_entries as u64,
        vex_statements: verified.vex_statements as u64,
        signed: verified.doc.signed,
        signer: verified.doc.signer.clone(),
    };
    let scratch = home.join(format!(".advisories-staging-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let write = (|| -> Result<(), TebakoError> {
        std::fs::create_dir_all(&scratch)
            .map_err(|e| err(EX_IO, format!("cannot create {}: {e}", scratch.display())))?;
        write_bytes(&scratch.join(LOCAL_LEDGER), &ledger_bytes)?;
        write_bytes(&scratch.join(LOCAL_VEX), &vex_bytes)?;
        write_bytes(
            &scratch.join(LOCAL_SNAPSHOT),
            render_snapshot(&snapshot)?.as_bytes(),
        )?;
        Ok(())
    })();
    if let Err(e) = write {
        let _ = std::fs::remove_dir_all(&scratch);
        return Err(e);
    }
    let target = local_snapshot_dir(home);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| err(EX_IO, format!("cannot create {}: {e}", parent.display())))?;
    }
    let backup = home.join(format!(".advisories-backup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&backup);
    let existed = std::fs::symlink_metadata(&target).is_ok();
    if existed {
        std::fs::rename(&target, &backup).map_err(|e| {
            err(
                EX_IO,
                format!("cannot move {} aside: {e}", target.display()),
            )
        })?;
    }
    if let Err(e) = std::fs::rename(&scratch, &target) {
        let _ = std::fs::remove_dir_all(&scratch);
        if existed {
            let _ = std::fs::rename(&backup, &target);
        }
        return Err(err(
            EX_IO,
            format!(
                "cannot install the advisory snapshot into {}: {e}",
                target.display()
            ),
        ));
    }
    let _ = std::fs::remove_dir_all(&backup);
    let mut journal_line = format!(
        "event=advisory-applied ledger_entries={} vex_statements={} components={} signed={} expires={} source={}",
        verified.ledger_entries,
        verified.vex_statements,
        verified.components,
        verified.doc.signed,
        expires_at.as_deref().unwrap_or("-"),
        source.display()
    );
    if let Some(revision) = verified.doc.revision {
        journal_line.push_str(&format!(" revision={revision}"));
    }
    bundle_mod::journal(home, &journal_line);
    Ok(ApplyOutcome {
        snapshot_dir: target,
        revision: verified.doc.revision,
        signed: verified.doc.signed,
        advisory_entries: verified.ledger_entries,
        vex_statements: verified.vex_statements,
        components: verified.components,
        generated_at: verified.doc.generated_at,
        expires_at,
        applied_at,
    })
}

// ---------------------------------------------------------------------
// `tebako advisory verify` + the freshness gate
// ---------------------------------------------------------------------

fn load_local_snapshot(home: &Path) -> Result<(SnapshotDoc, String, String), TebakoError> {
    let dir = local_snapshot_dir(home);
    let path = dir.join(LOCAL_SNAPSHOT);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        err(
            EX_ADVISORY,
            format!(
                "no advisory snapshot is applied ({} is unreadable: {e}) — apply one with `tebako advisory apply <bundle> --offline`",
                path.display()
            ),
        )
    })?;
    let snapshot: SnapshotDoc = serde_norway::from_str(&text).map_err(|e| {
        err(
            EX_ADVISORY,
            format!("advisory snapshot {} does not parse: {e}", path.display()),
        )
    })?;
    if snapshot.snapshot_schema != SNAPSHOT_SCHEMA_VERSION {
        return Err(err(
            EX_ADVISORY,
            format!(
                "advisory snapshot {} carries snapshot_schema {} — this tebako reads {SNAPSHOT_SCHEMA_VERSION}",
                path.display(),
                snapshot.snapshot_schema
            ),
        ));
    }
    Ok((
        snapshot,
        dir.join(LOCAL_LEDGER).display().to_string(),
        dir.join(LOCAL_VEX).display().to_string(),
    ))
}

/// `tebako advisory verify [<bundle>] [--max-age <days>]` — verify the
/// applied local snapshot (or a bundle path) and enforce freshness.
pub fn verify(
    target: Option<&Path>,
    home: &Path,
    max_age_days: Option<u64>,
) -> Result<VerifyOutcome, TebakoError> {
    let now = now_unix();
    if let Some(path) = target {
        let staged = bundle_mod::stage_source_marked(path, ADVISORY_FILE, "advisory bundle")?;
        let verified = verify_bundle_root(&staged.root, home)?;
        let (expires_at, bundle_max_age) = bundle_window(&verified.doc);
        let age = enforce_age(
            &format!("advisory bundle {}", path.display()),
            &verified.doc.generated_at,
            expires_at.as_deref(),
            max_age_days.or(bundle_max_age),
            now,
        )?;
        return Ok(VerifyOutcome {
            source: "bundle",
            signed: verified.doc.signed,
            advisory_entries: verified.ledger_entries,
            vex_statements: verified.vex_statements,
            components: verified.components,
            generated_at: verified.doc.generated_at.clone(),
            expires_at,
            age_seconds: age,
        });
    }
    let (snapshot, ledger_path, vex_path) = load_local_snapshot(home)?;
    let ledger_text = std::fs::read_to_string(&ledger_path)
        .map_err(|e| err(EX_ADVISORY, format!("cannot read {ledger_path}: {e}")))?;
    let ledger = Ledger::from_yaml(&ledger_text).map_err(|e| {
        err(
            EX_ADVISORY,
            format!("advisory snapshot ledger {ledger_path}: {e}"),
        )
    })?;
    let ledger_sha = tebako_resolve::sha256_hex(ledger_text.as_bytes());
    if ledger_sha != snapshot.ledger_sha256 {
        return Err(err(
            EX_ADVISORY,
            format!(
                "the applied advisory ledger {ledger_path} does not match the snapshot's recorded digest (recorded {}, actual {ledger_sha}) — re-apply the advisory bundle",
                snapshot.ledger_sha256
            ),
        ));
    }
    let vex_text = std::fs::read_to_string(&vex_path)
        .map_err(|e| err(EX_ADVISORY, format!("cannot read {vex_path}: {e}")))?;
    let vex_sha = tebako_resolve::sha256_hex(vex_text.as_bytes());
    if vex_sha != snapshot.vex_sha256 {
        return Err(err(
            EX_ADVISORY,
            format!(
                "the applied VEX {vex_path} does not match the snapshot's recorded digest (recorded {}, actual {vex_sha}) — re-apply the advisory bundle",
                snapshot.vex_sha256
            ),
        ));
    }
    let inventory = inventory_of(&snapshot.components)?;
    let statements = derive_vex_statements(&ledger, &inventory, EX_ADVISORY)?;
    let vex_doc =
        tebako_json::parse(&vex_text).map_err(|e| err(EX_ADVISORY, format!("vex.json: {e}")))?;
    let statements_in_file = get_array(&vex_doc, "statements", EX_ADVISORY, "vex.json")?;
    if *statements_in_file != statements {
        return Err(err(
            EX_ADVISORY,
            "the applied vex.json does not match the mechanical derivation from the applied ledger and inventory — re-apply the advisory bundle",
        ));
    }
    if ledger.entries.len() as u64 != snapshot.advisory_entries
        || statements.len() as u64 != snapshot.vex_statements
    {
        return Err(err(
            EX_ADVISORY,
            format!(
                "the applied snapshot record ({}, {} statements) disagrees with the applied ledger/vex ({} entries, {} statements)",
                snapshot.advisory_entries,
                snapshot.vex_statements,
                ledger.entries.len(),
                statements.len()
            ),
        ));
    }
    let age = enforce_age(
        "the applied advisory snapshot",
        &snapshot.generated_at,
        snapshot.expires_at.as_deref(),
        max_age_days.or(snapshot.max_age_days),
        now,
    )?;
    Ok(VerifyOutcome {
        source: "local",
        signed: snapshot.signed,
        advisory_entries: ledger.entries.len(),
        vex_statements: statements.len(),
        components: snapshot.components.len(),
        generated_at: snapshot.generated_at.clone(),
        expires_at: snapshot.expires_at.clone(),
        age_seconds: age,
    })
}

/// The `tebako audit --max-age <days>` freshness gate: the applied
/// advisory snapshot must exist and be within the window, else a named
/// `EX_ADVISORY` error (never silent).
pub fn enforce_freshness(home: &Path, max_age_days: u64) -> Result<(), TebakoError> {
    let (snapshot, _, _) = load_local_snapshot(home)?;
    let now = now_unix();
    enforce_age(
        "the applied advisory snapshot",
        &snapshot.generated_at,
        snapshot.expires_at.as_deref(),
        Some(max_age_days),
        now,
    )?;
    Ok(())
}

// ---------------------------------------------------------------------
// The CLI surface
// ---------------------------------------------------------------------

fn value_of<'a>(args: &'a [String], i: &mut usize, flag: &str) -> Result<&'a str, TebakoError> {
    let value = args
        .get(*i + 1)
        .map(String::as_str)
        .ok_or_else(|| err(EX_USAGE, format!("{flag} needs a value\n{USAGE}")))?;
    *i += 2;
    Ok(value)
}

fn parse_days(raw: &str) -> Result<u64, TebakoError> {
    raw.parse::<u64>().map_err(|_| {
        err(
            EX_USAGE,
            format!("--max-age expects a whole number of days, got '{raw}'"),
        )
    })
}

fn resolve_home() -> Result<PathBuf, TebakoError> {
    let env: BTreeMap<String, String> = std::env::vars().collect();
    tebako_shim::tebako_home(&env)
        .map_err(|e| err(EX_IO, format!("cannot resolve $TEBAKO_HOME: {}", e.message)))
}

fn with_json_flag(args: &[String]) -> (bool, Vec<String>) {
    let mut json = false;
    let mut rest = Vec::new();
    for arg in args {
        if arg == "--json" {
            json = true;
        } else {
            rest.push(arg.clone());
        }
    }
    (json, rest)
}

fn run_bundle(args: &[String]) -> Result<(), TebakoError> {
    let (json, args) = with_json_flag(args);
    let mut req = BundleRequest::default();
    let mut out: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        match flag {
            "--sbom" => req.sbom = Some(PathBuf::from(value_of(&args, &mut i, flag)?)),
            "--ledger" => req.ledger = Some(PathBuf::from(value_of(&args, &mut i, flag)?)),
            "--max-age" => {
                req.max_age_days = Some(parse_days(value_of(&args, &mut i, flag)?)?);
            }
            "--revision" => {
                let raw = value_of(&args, &mut i, flag)?;
                req.revision = Some(raw.parse::<u64>().map_err(|_| {
                    err(
                        EX_USAGE,
                        format!("--revision '{raw}' is not a positive integer\n{USAGE}"),
                    )
                })?);
            }
            "--key" => req.keys.keyid = Some(value_of(&args, &mut i, flag)?.to_string()),
            "--key-file" => req.keys.key_file = Some(PathBuf::from(value_of(&args, &mut i, flag)?)),
            "--pqc-key" => req.keys.pqc_keyid = Some(value_of(&args, &mut i, flag)?.to_string()),
            "--pqc-key-file" => {
                req.keys.pqc_key_file = Some(PathBuf::from(value_of(&args, &mut i, flag)?));
            }
            "--out" => out = Some(PathBuf::from(value_of(&args, &mut i, flag)?)),
            other => {
                return Err(err(
                    EX_USAGE,
                    format!("unknown advisory bundle option '{other}'\n{USAGE}"),
                ))
            }
        }
    }
    let Some(out) = out else {
        return Err(err(
            EX_USAGE,
            format!("--out <dir|archive> is required\n{USAGE}"),
        ));
    };
    req.out = out;
    let home = resolve_home()?;
    let outcome = bundle(&req, &home)?;
    if json {
        let doc = obj(vec![
            (DOCUMENT_KEY, jnum(DOCUMENT_VERSION)),
            (
                "output",
                s(&outcome
                    .dir
                    .as_ref()
                    .or(outcome.archive.as_ref())
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()),
            ),
            ("signed", Value::Bool(outcome.signed)),
            (
                "signer",
                match (&outcome.keyid, &outcome.pqc_keyid) {
                    (Some(keyid), pqc) => obj(vec![
                        ("keyid", s(keyid)),
                        ("pqc_keyid", pqc.as_deref().map(s).unwrap_or(Value::Null)),
                    ]),
                    _ => Value::Null,
                },
            ),
            ("ledger_source", s(&outcome.ledger_source)),
            ("inventory_source", s(&outcome.inventory_source)),
            ("advisory_entries", jnum(outcome.advisory_entries as u64)),
            ("vex_statements", jnum(outcome.vex_statements as u64)),
            ("components", jnum(outcome.components as u64)),
            (
                "revision",
                outcome.revision.map(jnum).unwrap_or(Value::Null),
            ),
            ("generated_at", s(&outcome.generated_at)),
            (
                "expires_at",
                outcome.expires_at.as_deref().map(s).unwrap_or(Value::Null),
            ),
        ]);
        println!("{}", tebako_json::to_line(&doc));
        return Ok(());
    }
    println!(
        "advisory bundle: {} ({})",
        outcome
            .dir
            .as_ref()
            .or(outcome.archive.as_ref())
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        if outcome.signed { "signed" } else { "UNSIGNED" }
    );
    println!(
        "  {} advisory entr{}, {} VEX statement(s), {} component(s)",
        outcome.advisory_entries,
        if outcome.advisory_entries == 1 {
            "y"
        } else {
            "ies"
        },
        outcome.vex_statements,
        outcome.components
    );
    println!(
        "  ledger {}; inventory {}; generated {}; expires {}",
        outcome.ledger_source,
        outcome.inventory_source,
        outcome.generated_at,
        outcome.expires_at.as_deref().unwrap_or("never")
    );
    if outcome.signed {
        println!(
            "  signed: yes — classical keyid {}{}",
            outcome.keyid.as_deref().unwrap_or("-"),
            outcome
                .pqc_keyid
                .as_deref()
                .map(|pqc| format!(", pqc keyid {pqc}"))
                .unwrap_or_default()
        );
    } else {
        println!("advisory bundle: WARNING: UNSIGNED — no signing key supplied (--key/--key-file)");
        eprintln!("tebako: WARNING: advisory bundle is UNSIGNED (no --key/--key-file supplied)");
    }
    Ok(())
}

fn run_apply(args: &[String]) -> Result<(), TebakoError> {
    let (json, args) = with_json_flag(args);
    let mut offline = false;
    let mut target: Option<PathBuf> = None;
    for arg in &args {
        match arg.as_str() {
            "--offline" => offline = true,
            other if other.starts_with('-') => {
                return Err(err(
                    EX_USAGE,
                    format!("unknown advisory apply option '{other}'\n{USAGE}"),
                ))
            }
            other => {
                if target.is_some() {
                    return Err(err(
                        EX_USAGE,
                        format!("advisory apply takes exactly one bundle path\n{USAGE}"),
                    ));
                }
                target = Some(PathBuf::from(other));
            }
        }
    }
    let Some(target) = target else {
        return Err(err(
            EX_USAGE,
            format!("advisory apply needs <bundle>\n{USAGE}"),
        ));
    };
    // The apply path is offline by construction; --offline is the
    // explicit, documented spelling (and the only mode — there is no
    // online apply, so a stray flag is a usage error, never a fallback).
    let _ = offline;
    let home = resolve_home()?;
    let outcome = apply(&target, &home)?;
    if json {
        let doc = obj(vec![
            (DOCUMENT_KEY, jnum(DOCUMENT_VERSION)),
            ("target", s(&target.display().to_string())),
            ("directive", s("apply")),
            ("snapshot", s(&outcome.snapshot_dir.display().to_string())),
            ("signed", Value::Bool(outcome.signed)),
            ("advisory_entries", jnum(outcome.advisory_entries as u64)),
            ("vex_statements", jnum(outcome.vex_statements as u64)),
            ("components", jnum(outcome.components as u64)),
            ("generated_at", s(&outcome.generated_at)),
            (
                "expires_at",
                outcome.expires_at.as_deref().map(s).unwrap_or(Value::Null),
            ),
            ("applied_at", s(&outcome.applied_at)),
            (
                "revision",
                outcome.revision.map(jnum).unwrap_or(Value::Null),
            ),
        ]);
        println!("{}", tebako_json::to_line(&doc));
        return Ok(());
    }
    println!("advisory apply: OK — {}", target.display());
    println!("  snapshot {}", outcome.snapshot_dir.display());
    println!(
        "  {} advisory entr{}, {} VEX statement(s), {} component(s), {}",
        outcome.advisory_entries,
        if outcome.advisory_entries == 1 {
            "y"
        } else {
            "ies"
        },
        outcome.vex_statements,
        outcome.components,
        if outcome.signed { "signed" } else { "UNSIGNED" }
    );
    println!(
        "  generated {}; applied {}; expires {}",
        outcome.generated_at,
        outcome.applied_at,
        outcome.expires_at.as_deref().unwrap_or("never")
    );
    Ok(())
}

fn run_verify(args: &[String]) -> Result<(), TebakoError> {
    let (json, args) = with_json_flag(args);
    let mut max_age: Option<u64> = None;
    let mut target: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        match flag {
            "--max-age" => max_age = Some(parse_days(value_of(&args, &mut i, flag)?)?),
            other if other.starts_with('-') => {
                return Err(err(
                    EX_USAGE,
                    format!("unknown advisory verify option '{other}'\n{USAGE}"),
                ))
            }
            other => {
                if target.is_some() {
                    return Err(err(
                        EX_USAGE,
                        format!("advisory verify takes at most one bundle path\n{USAGE}"),
                    ));
                }
                target = Some(PathBuf::from(other));
                i += 1;
            }
        }
    }
    let home = resolve_home()?;
    let outcome = verify(target.as_deref(), &home, max_age)?;
    if json {
        let doc = obj(vec![
            (DOCUMENT_KEY, jnum(DOCUMENT_VERSION)),
            (
                "target",
                match &target {
                    Some(path) => s(&path.display().to_string()),
                    None => Value::Null,
                },
            ),
            ("source", s(outcome.source)),
            ("signed", Value::Bool(outcome.signed)),
            ("advisory_entries", jnum(outcome.advisory_entries as u64)),
            ("vex_statements", jnum(outcome.vex_statements as u64)),
            ("components", jnum(outcome.components as u64)),
            ("generated_at", s(&outcome.generated_at)),
            (
                "expires_at",
                outcome.expires_at.as_deref().map(s).unwrap_or(Value::Null),
            ),
            ("age_seconds", jnum(outcome.age_seconds)),
            ("max_age_days", max_age.map(jnum).unwrap_or(Value::Null)),
            ("fresh", Value::Bool(true)),
        ]);
        println!("{}", tebako_json::to_line(&doc));
        return Ok(());
    }
    let what = match &target {
        Some(path) => format!("advisory bundle {}", path.display()),
        None => "the applied advisory snapshot".to_string(),
    };
    println!("advisory verify: OK — {what} (fresh)");
    println!(
        "  {} advisory entr{}, {} VEX statement(s), {} component(s), {}",
        outcome.advisory_entries,
        if outcome.advisory_entries == 1 {
            "y"
        } else {
            "ies"
        },
        outcome.vex_statements,
        outcome.components,
        if outcome.signed { "signed" } else { "UNSIGNED" }
    );
    println!(
        "  generated {} ({}s old); expires {}",
        outcome.generated_at,
        outcome.age_seconds,
        outcome.expires_at.as_deref().unwrap_or("never")
    );
    Ok(())
}

fn run_timeline(args: &[String]) -> Result<(), TebakoError> {
    const USAGE_TIMELINE: &str = "usage: tebako advisory timeline --incidents <incidents.yaml> --out <dir> [--as-of <rfc3339>] [--title <title>] [--publisher <name>] [--namespace <iri>] [--json]";
    let (json, rest) = with_json_flag(args);
    let mut incidents: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut as_of: Option<String> = None;
    let mut title = "Article 14 incident record".to_string();
    let mut publisher = "tebako".to_string();
    let mut namespace = "https://tebako.org".to_string();
    let mut i = 0;
    while i < rest.len() {
        let flag = rest[i].as_str();
        match flag {
            "--incidents" => {
                incidents = Some(PathBuf::from(value_of(&rest, &mut i, flag)?));
            }
            "--out" => out = Some(PathBuf::from(value_of(&rest, &mut i, flag)?)),
            "--as-of" => as_of = Some(value_of(&rest, &mut i, flag)?.to_string()),
            "--title" => title = value_of(&rest, &mut i, flag)?.to_string(),
            "--publisher" => publisher = value_of(&rest, &mut i, flag)?.to_string(),
            "--namespace" => namespace = value_of(&rest, &mut i, flag)?.to_string(),
            other => {
                return Err(err(
                    EX_USAGE,
                    format!("unknown advisory timeline option '{other}'\n{USAGE_TIMELINE}"),
                ))
            }
        }
    }
    let incidents = incidents.ok_or_else(|| {
        err(
            EX_USAGE,
            format!("--incidents <incidents.yaml> is required\n{USAGE_TIMELINE}"),
        )
    })?;
    let out = out.ok_or_else(|| {
        err(
            EX_USAGE,
            format!("--out <dir> is required\n{USAGE_TIMELINE}"),
        )
    })?;
    let as_of = match as_of {
        Some(stamp) => stamp,
        None => crate::reproducible_stamp(),
    };
    let text = std::fs::read_to_string(&incidents).map_err(|e| {
        err(
            EX_IO,
            format!("cannot read incident document {}: {e}", incidents.display()),
        )
    })?;
    let doc = tebako_advisory::IncidentDocument::from_yaml(&text).map_err(|e| {
        err(
            e.exit_code(),
            format!("incident document {}: {e}", incidents.display()),
        )
    })?;
    let timeline = tebako_advisory::timeline_document(&doc, &as_of, "declared")
        .map_err(|e| err(e.exit_code(), e.to_string()))?;
    let yaml = tebako_advisory::timeline_yaml(&doc, &as_of, "declared")
        .map_err(|e| err(e.exit_code(), e.to_string()))?;
    let csaf = tebako_advisory::csaf_document(&doc, &as_of, &title, &publisher, &namespace)
        .map_err(|e| err(e.exit_code(), e.to_string()))?;
    let vex = tebako_advisory::vex_document_json(&doc, &as_of)
        .map_err(|e| err(e.exit_code(), e.to_string()))?;
    std::fs::create_dir_all(&out)
        .map_err(|e| err(EX_IO, format!("cannot create {}: {e}", out.display())))?;
    let write = |name: &str, content: &str| -> Result<(), TebakoError> {
        let path = out.join(name);
        std::fs::write(&path, content)
            .map_err(|e| err(EX_IO, format!("cannot write {}: {e}", path.display())))
    };
    write("timeline.yaml", &yaml)?;
    write("csaf.json", &csaf)?;
    write("vex.json", &vex)?;
    let findings = tebako_advisory::timeline_findings(&timeline);
    if json {
        let finding_values: Vec<tebako_json::Value> = findings
            .iter()
            .map(|f| {
                crate::compliance::obj(vec![
                    ("code", crate::compliance::s(f.code)),
                    ("incident", crate::compliance::s(&f.incident)),
                    ("kind", crate::compliance::s(f.kind)),
                    ("deadline", crate::compliance::s(&f.deadline)),
                    ("detail", crate::compliance::s(&f.detail)),
                ])
            })
            .collect();
        let document = crate::compliance::obj(vec![
            ("advisory_timeline_schema", crate::compliance::jnum(1)),
            ("as_of", crate::compliance::s(&as_of)),
            ("out", crate::compliance::s(&out.to_string_lossy())),
            (
                "incidents",
                crate::compliance::jnum(timeline.incidents.len() as u64),
            ),
            ("findings", tebako_json::Value::Array(finding_values)),
        ]);
        println!("{}", tebako_json::to_string(&document));
    } else {
        println!(
            "advisory timeline: {} incident(s) — timeline.yaml, csaf.json, vex.json in {}",
            timeline.incidents.len(),
            out.display()
        );
    }
    if !findings.is_empty() {
        let listed: Vec<String> = findings.iter().map(|f| f.to_string()).collect();
        return Err(err(
            EX_ADVISORY,
            format!(
                "Article 14 reporting deadline missed: {}",
                listed.join("; ")
            ),
        ));
    }
    Ok(())
}

/// `tebako advisory <bundle|apply|verify|timeline> ...` — the argv surface.
pub fn run(args: &[String]) -> Result<(), TebakoError> {
    let Some(subcommand) = args.first() else {
        return Err(err(EX_USAGE, USAGE));
    };
    match subcommand.as_str() {
        "bundle" => run_bundle(&args[1..]),
        "apply" => run_apply(&args[1..]),
        "verify" => run_verify(&args[1..]),
        "timeline" => run_timeline(&args[1..]),
        other => Err(err(
            EX_USAGE,
            format!(
                "unknown advisory subcommand '{other}' (expected bundle, apply, verify or timeline)\n{USAGE}"
            ),
        )),
    }
}
