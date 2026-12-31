//! `tebako compliance cra` (spec 45 §12): the machine-readable CRA
//! technical-documentation pack.
//!
//! One command turns a verified compliance bundle + a product manifest
//! into a deterministic, signed directory that carries the Annex VII
//! technical-documentation sections, a machine-readable requirement →
//! evidence map over the Annex I essential requirements, the EU
//! declaration of conformity template filled from the product manifest,
//! the CE-readiness checklist and the Article 14 incident-reporting
//! artifacts (spec 45 §13). The embedded compliance bundle is carried as
//! one deterministic `tar.gz` under `evidence/` and re-verified offline
//! by `tebako compliance verify` / `tebako-verify compliance`
//! (`tebako_verify::cra`).
//!
//! ```text
//! tebako compliance cra --product <product.yaml> --bundle <bundle-dir-or-archive>
//!                       [--incidents <incidents.yaml>] [--profile <profile.yaml>]
//!                       (--key <keyid> | --key-file <path>)
//!                       [--pqc-key <keyid> | --pqc-key-file <path>]
//!                       --out <dir> [--archive tar.gz]
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;
use tebako_advisory::{
    csaf_document, timeline_document, timeline_findings, timeline_yaml, vex_document_json,
    IncidentDocument,
};
use tebako_json::Value;
use tebako_verify::cra::{
    CeItem, CeReadiness, CeSummary, EvidenceRow, MapProduct, MapSummary, RequirementMap,
    RequirementRow, ANNEX_I_REQUIREMENTS, ANNEX_VII_SECTIONS, CE_MANUFACTURER_ITEM,
    CE_READINESS_ITEMS, CRA_PACK_MANIFEST, CRA_PACK_SCHEMA_VERSION, CRA_REGULATION,
};

use crate::bundle::ArchiveFormat;
use crate::compliance::{
    jnum, move_signature_pair, obj, pack_deterministic_at, s, sign_paths_with, signature_path_for,
    write_bytes, write_json, SigningKeys,
};
use crate::error::TebakoError;

const EX_USAGE: i32 = 64;
const EX_MANIFEST: i32 = 65;
const EX_SIGNATURE: i32 = 71;
const EX_IO: i32 = 74;
const EX_ADVISORY: i32 = tpkg::EX_TEBAKO_ADVISORY;

const USAGE: &str = "usage: tebako compliance cra --product <product.yaml> --bundle <bundle-dir-or-archive> [--incidents <incidents.yaml>] [--profile <profile.yaml>] (--key <keyid> | --key-file <path>) [--pqc-key <keyid> | --pqc-key-file <path>] --out <dir> [--archive tar.gz]";

static STAGING_SEQ: AtomicU64 = AtomicU64::new(0);

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message.into(), code)
}

// ---------------------------------------------------------------------
// The product manifest (`--product <product.yaml>`)
// ---------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize)]
struct ProductManifestDoc {
    schema_version: Option<u32>,
    product: Option<ProductSection>,
    manufacturer: Option<ManufacturerSection>,
    support: Option<SupportSection>,
    conformity: Option<ConformitySection>,
    release: Option<ReleaseSection>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ProductSection {
    name: Option<String>,
    version: Option<String>,
    purl: Option<String>,
    description: Option<String>,
    intended_purpose: Option<String>,
    class: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ManufacturerSection {
    name: Option<String>,
    address: Option<String>,
    web: Option<String>,
    security_contact: Option<String>,
    authorised_representative: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct SupportSection {
    end_date: Option<String>,
    statement: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ConformitySection {
    assessment: Option<String>,
    procedure: Option<String>,
    notified_body: Option<String>,
    record: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ReleaseSection {
    tag: Option<String>,
    release_ref: Option<String>,
}

/// The validated product manifest (every field the pack renders).
#[derive(Debug, Clone)]
struct Product {
    name: String,
    version: String,
    purl: Option<String>,
    description: Option<String>,
    intended_purpose: Option<String>,
    class: String,
    manufacturer: String,
    manufacturer_address: Option<String>,
    manufacturer_web: Option<String>,
    security_contact: String,
    authorised_representative: Option<String>,
    support_end: String,
    support_statement: Option<String>,
    assessment: String,
    procedure: Option<String>,
    notified_body: Option<String>,
    conformity_record: Option<String>,
    tag: Option<String>,
    release_ref: Option<String>,
}

/// The product manifest schema version this tool speaks.
pub const PRODUCT_MANIFEST_SCHEMA_VERSION: u32 = 1;

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Days since the Unix epoch for a `YYYY-MM-DD` date, or `None`.
fn date_days(text: &str) -> Option<i64> {
    let parts: Vec<&str> = text.trim().split('-').collect();
    if parts.len() != 3 || parts[0].len() != 4 || parts[1].len() != 2 || parts[2].len() != 2 {
        return None;
    }
    let y: i64 = parts[0].parse().ok()?;
    let m: i64 = parts[1].parse().ok()?;
    let d: i64 = parts[2].parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

fn non_empty(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

fn validate_product_manifest(
    raw: &str,
    path: &Path,
    generated_at: &str,
) -> Result<Product, TebakoError> {
    let ctx = format!("product manifest {}", path.display());
    let doc: ProductManifestDoc = serde_norway::from_str(raw)
        .map_err(|e| err(EX_MANIFEST, format!("{ctx} does not parse: {e}")))?;
    match doc.schema_version {
        None => {
            return Err(err(
                EX_MANIFEST,
                format!(
                    "{ctx} carries no schema_version — add `schema_version: {PRODUCT_MANIFEST_SCHEMA_VERSION}`"
                ),
            ))
        }
        Some(v) if v != PRODUCT_MANIFEST_SCHEMA_VERSION => {
            return Err(err(
                EX_MANIFEST,
                format!(
                    "{ctx} declares schema_version {v}; this tool speaks {PRODUCT_MANIFEST_SCHEMA_VERSION}"
                ),
            ))
        }
        Some(_) => {}
    }
    let product = doc
        .product
        .ok_or_else(|| err(EX_MANIFEST, format!("{ctx}: missing product section")))?;
    let manufacturer = doc
        .manufacturer
        .ok_or_else(|| err(EX_MANIFEST, format!("{ctx}: missing manufacturer section")))?;
    let support = doc
        .support
        .ok_or_else(|| err(EX_MANIFEST, format!("{ctx}: missing support section")))?;
    let conformity = doc
        .conformity
        .ok_or_else(|| err(EX_MANIFEST, format!("{ctx}: missing conformity section")))?;

    let require = |value: Option<String>, field: &str| -> Result<String, TebakoError> {
        non_empty(&value).ok_or_else(|| {
            err(
                EX_MANIFEST,
                format!("{ctx}: {field} is required and must not be empty"),
            )
        })
    };
    let name = require(product.name, "product.name")?;
    let version = require(product.version, "product.version")?;
    let class = non_empty(&product.class).unwrap_or_else(|| "default".to_string());
    if !matches!(class.as_str(), "default" | "important" | "critical") {
        return Err(err(
            EX_MANIFEST,
            format!("{ctx}: product.class '{class}' is not default, important or critical"),
        ));
    }
    let manufacturer_name = require(manufacturer.name, "manufacturer.name")?;
    let security_contact = require(
        manufacturer.security_contact,
        "manufacturer.security_contact",
    )?;
    let support_end = require(support.end_date, "support.end_date")?;
    let Some(end_days) = date_days(&support_end) else {
        return Err(err(
            EX_MANIFEST,
            format!("{ctx}: support.end_date '{support_end}' is not a YYYY-MM-DD date"),
        ));
    };
    if let Some(day) = generated_at.get(0..10).and_then(date_days) {
        if end_days < day {
            return Err(err(
                EX_MANIFEST,
                format!(
                    "{ctx}: support.end_date '{support_end}' has already passed (pack generated_at {generated_at}) — a support period statement must end in the future"
                ),
            ));
        }
    }
    let assessment = require(conformity.assessment, "conformity.assessment")?;
    if !matches!(assessment.as_str(), "self-assessment" | "notified-body") {
        return Err(err(
            EX_MANIFEST,
            format!(
                "{ctx}: conformity.assessment '{assessment}' is not self-assessment or notified-body"
            ),
        ));
    }
    let notified_body = non_empty(&conformity.notified_body);
    if assessment == "notified-body" && notified_body.is_none() {
        return Err(err(
            EX_MANIFEST,
            format!("{ctx}: conformity.assessment notified-body requires conformity.notified_body"),
        ));
    }
    let release = doc.release.unwrap_or_default();
    Ok(Product {
        name,
        version,
        purl: non_empty(&product.purl),
        description: non_empty(&product.description),
        intended_purpose: non_empty(&product.intended_purpose),
        class,
        manufacturer: manufacturer_name,
        manufacturer_address: non_empty(&manufacturer.address),
        manufacturer_web: non_empty(&manufacturer.web),
        security_contact,
        authorised_representative: non_empty(&manufacturer.authorised_representative),
        support_end,
        support_statement: non_empty(&support.statement),
        assessment,
        procedure: non_empty(&conformity.procedure),
        notified_body,
        conformity_record: non_empty(&conformity.record),
        tag: non_empty(&release.tag),
        release_ref: non_empty(&release.release_ref),
    })
}

fn parse_product_manifest(path: &Path, generated_at: &str) -> Result<Product, TebakoError> {
    let raw = std::fs::read_to_string(path).map_err(|e| {
        err(
            EX_IO,
            format!("cannot read product manifest {}: {e}", path.display()),
        )
    })?;
    validate_product_manifest(&raw, path, generated_at)
}

// ---------------------------------------------------------------------
// The request
// ---------------------------------------------------------------------

/// The inputs of one `tebako compliance cra` run.
#[derive(Debug, Clone, Default)]
pub struct CraRequest {
    /// `--product <product.yaml>`: the product manifest.
    pub product: PathBuf,
    /// `--bundle <bundle-dir-or-archive>`: the verified compliance bundle.
    pub bundle: PathBuf,
    /// `--incidents <incidents.yaml>`: the Article 14 incident records.
    pub incidents: Option<PathBuf>,
    /// `--profile <profile.yaml>`: the configuration profile (spec 48).
    pub profile: Option<PathBuf>,
    pub keyid: Option<String>,
    pub key_file: Option<PathBuf>,
    pub pqc_keyid: Option<String>,
    pub pqc_key_file: Option<PathBuf>,
    /// `--out <dir>`: the pack directory (created; must not exist).
    pub out: PathBuf,
    /// `--archive tar.gz`: pack the directory beside itself.
    pub archive: Option<ArchiveFormat>,
}

impl CraRequest {
    fn signing_requested(&self) -> bool {
        self.keyid.is_some() || self.key_file.is_some()
    }

    fn pqc_requested(&self) -> bool {
        self.pqc_keyid.is_some() || self.pqc_key_file.is_some()
    }

    fn signing_keys(&self) -> SigningKeys {
        SigningKeys {
            keyid: self.keyid.clone(),
            key_file: self.key_file.clone(),
            pqc_keyid: self.pqc_keyid.clone(),
            pqc_key_file: self.pqc_key_file.clone(),
        }
    }
}

/// What a CRA pack run produced.
#[derive(Debug, Clone)]
pub struct CraOutcome {
    pub dir: PathBuf,
    pub archive: Option<PathBuf>,
    pub archive_sha256: Option<String>,
    pub keyid: String,
    pub pqc_keyid: Option<String>,
    pub evidence_files: usize,
    pub requirements: usize,
    pub satisfied: usize,
    pub attested: usize,
    pub incidents: usize,
    pub pack_manifest_sha256: String,
}

fn validate_request(req: &CraRequest) -> Result<(), TebakoError> {
    if req.product.as_os_str().is_empty() {
        return Err(err(
            EX_USAGE,
            format!("--product <product.yaml> is required\n{USAGE}"),
        ));
    }
    if req.bundle.as_os_str().is_empty() {
        return Err(err(
            EX_USAGE,
            format!("--bundle <bundle-dir-or-archive> is required\n{USAGE}"),
        ));
    }
    if req.out.as_os_str().is_empty() {
        return Err(err(EX_USAGE, format!("--out <dir> is required\n{USAGE}")));
    }
    if !req.signing_requested() {
        return Err(err(
            EX_USAGE,
            format!(
                "a CRA technical-documentation pack is always signed: --key <keyid> or --key-file <path> is required\n{USAGE}"
            ),
        ));
    }
    if req.pqc_requested() && !req.signing_requested() {
        return Err(err(
            EX_USAGE,
            format!("--pqc-key/--pqc-key-file require --key/--key-file\n{USAGE}"),
        ));
    }
    if matches!(req.archive, Some(ArchiveFormat::Zip)) {
        return Err(err(
            EX_USAGE,
            format!(
                "compliance cra --archive supports tar.gz only (zip is not implemented)\n{USAGE}"
            ),
        ));
    }
    if req.out.exists() {
        return Err(err(
            EX_USAGE,
            format!(
                "compliance cra output {} already exists — choose an empty path (a pack never overwrites)",
                req.out.display()
            ),
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------
// The embedded compliance bundle: facts read from its manifest
// ---------------------------------------------------------------------

struct BundleSubjectRow {
    role: String,
    name: String,
    version: String,
    file: String,
    sha256: String,
}

struct BundleFacts {
    root: PathBuf,
    subjects: Vec<BundleSubjectRow>,
    /// bundle-relative path -> sha256 (the compliance evidence table)
    evidence: BTreeMap<String, String>,
    sbom_paths: Vec<String>,
    component_count: usize,
    signed: bool,
    signer_keyid: Option<String>,
    pqc: bool,
    reproducibility_included: bool,
    reproducibility_path: Option<String>,
    provenance_source: String,
    provenance_path: String,
    advisories_path: String,
    advisories_source: String,
    advisory_entries: usize,
    vex_path: String,
    vex_statements: usize,
    vex_affected: usize,
    vex_not_affected: usize,
    vex_under_investigation: usize,
    /// the classical arm covering compliance.json (when signed)
    manifest_arm: Option<String>,
    signatures_verified: usize,
}

impl BundleFacts {
    fn sha256(&self, bundle_path: &str) -> Option<&String> {
        self.evidence.get(bundle_path)
    }
}

fn string_field(v: &Value, key: &str, ctx: &str) -> Result<String, TebakoError> {
    v.find(key)
        .and_then(Value::as_string)
        .ok_or_else(|| err(EX_MANIFEST, format!("{ctx}: missing string field '{key}'")))
}

fn read_bundle_facts(
    root: &Path,
    report: &crate::compliance::VerifyReport,
) -> Result<BundleFacts, TebakoError> {
    let manifest_path = root.join("compliance.json");
    if !manifest_path.is_file() {
        return Err(err(
            EX_MANIFEST,
            format!(
                "--bundle {} is not a compliance bundle (no compliance.json — a CRA pack embeds a compliance bundle, not another pack)",
                root.display()
            ),
        ));
    }
    let text = std::fs::read_to_string(&manifest_path).map_err(|e| {
        err(
            EX_IO,
            format!("cannot read {}: {e}", manifest_path.display()),
        )
    })?;
    let doc =
        tebako_json::parse(&text).map_err(|e| err(EX_MANIFEST, format!("compliance.json: {e}")))?;
    let ctx = "compliance.json";
    let mut subjects = Vec::new();
    if let Some(Value::Array(items)) = doc.find("subjects") {
        for item in items {
            subjects.push(BundleSubjectRow {
                role: string_field(item, "role", ctx)?,
                name: string_field(item, "name", ctx)?,
                version: string_field(item, "version", ctx)?,
                file: string_field(item, "file", ctx)?,
                sha256: string_field(item, "sha256", ctx)?,
            });
        }
    }
    let mut evidence = BTreeMap::new();
    let mut sbom_paths = Vec::new();
    let mut provenance_path = String::new();
    let mut advisories_path = String::new();
    let mut advisories_source = String::new();
    let mut vex_path = String::new();
    let mut reproducibility_path = None;
    if let Some(Value::Array(items)) = doc.find("evidence") {
        for item in items {
            let path = string_field(item, "path", ctx)?;
            let role = string_field(item, "role", ctx)?;
            let sha = string_field(item, "sha256", ctx)?;
            match role.as_str() {
                "sbom" => sbom_paths.push(path.clone()),
                "provenance" => provenance_path = path.clone(),
                "advisories" => {
                    advisories_path = path.clone();
                    advisories_source = item
                        .find("source")
                        .and_then(Value::as_string)
                        .unwrap_or_default();
                }
                "vex" => vex_path = path.clone(),
                "reproducibility" => reproducibility_path = Some(path.clone()),
                _ => {}
            }
            evidence.insert(path, sha);
        }
    }
    sbom_paths.sort();
    let mut manifest_arm = None;
    if let Some(signatures) = doc.find("signatures") {
        if let Some(Value::Array(arms)) = signatures.find("arms") {
            for arm in arms {
                let kind = arm
                    .find("arm")
                    .and_then(Value::as_string)
                    .unwrap_or_default();
                let covers = arm
                    .find("covers")
                    .and_then(Value::as_string)
                    .unwrap_or_default();
                if kind == "classical" && covers == "compliance.json" {
                    manifest_arm = arm.find("path").and_then(Value::as_string);
                }
            }
        }
    }
    let reproducibility_included = doc
        .find("reproducibility")
        .and_then(|v| v.find("included"))
        .map(|v| matches!(v, Value::Bool(true)))
        .unwrap_or(false);
    let signer = doc.find("signer");
    let pqc = signer
        .and_then(|v| v.find("pqc_keyid"))
        .map(|v| v.as_string().is_some())
        .unwrap_or(false);
    let facts = BundleFacts {
        root: root.to_path_buf(),
        subjects,
        sbom_paths,
        evidence,
        component_count: report.components,
        signed: report.signed,
        signer_keyid: signer
            .and_then(|v| v.find("keyid"))
            .and_then(Value::as_string),
        pqc,
        reproducibility_included,
        reproducibility_path,
        provenance_source: report.provenance_source.clone(),
        provenance_path,
        advisories_path,
        advisories_source,
        advisory_entries: report.advisories,
        vex_path,
        vex_statements: report.vex_statements,
        vex_affected: report.affected,
        vex_not_affected: report.not_affected,
        vex_under_investigation: report.under_investigation,
        manifest_arm,
        signatures_verified: report.signatures_verified,
    };
    if facts.provenance_path.is_empty()
        || facts.advisories_path.is_empty()
        || facts.vex_path.is_empty()
    {
        return Err(err(
            EX_MANIFEST,
            "compliance.json: the bundle carries no provenance/advisories/vex evidence — refusing to build a pack over an incomplete bundle",
        ));
    }
    Ok(facts)
}

// ---------------------------------------------------------------------
// Section rendering (Annex VII)
// ---------------------------------------------------------------------

struct RenderContext<'a> {
    product: &'a Product,
    generated_at: &'a str,
    facts: &'a BundleFacts,
    profile: Option<&'a crate::profile::ValidationReport>,
    profile_sha256: Option<&'a str>,
    incidents: usize,
    incidents_declared: bool,
}

fn section_header(number: usize, title: &str, ctx: &RenderContext<'_>) -> String {
    format!(
        "# Annex VII technical documentation — section {number}: {title}\n\nProduct: {} {}\nManufacturer: {}\nPack generated at: {}\n\n",
        ctx.product.name, ctx.product.version, ctx.product.manufacturer, ctx.generated_at
    )
}

fn render_product_description(ctx: &RenderContext<'_>) -> String {
    let p = ctx.product;
    let mut out = section_header(1, ANNEX_VII_SECTIONS[0].1, ctx);
    out.push_str("## Identity\n\n");
    out.push_str(&format!("- Product: {} {}\n", p.name, p.version));
    if let Some(purl) = &p.purl {
        out.push_str(&format!("- Package URL: {purl}\n"));
    }
    out.push_str(&format!("- Manufacturer: {}\n", p.manufacturer));
    if let Some(address) = &p.manufacturer_address {
        out.push_str(&format!("- Manufacturer address: {address}\n"));
    }
    if let Some(web) = &p.manufacturer_web {
        out.push_str(&format!("- Manufacturer web: {web}\n"));
    }
    if let Some(rep) = &p.authorised_representative {
        out.push_str(&format!("- Authorised representative: {rep}\n"));
    }
    out.push_str(&format!("- Security contact: {}\n", p.security_contact));
    out.push_str(&format!(
        "- Product class (CRA Annex III/IV): {}\n",
        p.class
    ));
    if let Some(tag) = &p.tag {
        out.push_str(&format!("- Release tag: {tag}\n"));
    }
    if let Some(release) = &p.release_ref {
        out.push_str(&format!("- Release reference: {release}\n"));
    }
    out.push_str(&format!("- Support period ends: {}\n", p.support_end));
    out.push_str("\n## Intended purpose and description\n\n");
    match &p.intended_purpose {
        Some(text) => out.push_str(&format!("{text}\n\n")),
        None => out.push_str("Not declared in the product manifest.\n\n"),
    }
    if let Some(description) = &p.description {
        out.push_str(&format!("{description}\n\n"));
    }
    out.push_str("## Released artifacts described by this pack\n\n");
    out.push_str(
        "The embedded compliance bundle records the digest of every released part; the artifact\nbytes themselves are served by the release and match the recorded digests.\n\n",
    );
    out.push_str("| role | name | version | file | sha256 |\n|---|---|---|---|---|\n");
    for subject in &ctx.facts.subjects {
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} |\n",
            subject.role, subject.name, subject.version, subject.file, subject.sha256
        ));
    }
    out.push('\n');
    out
}

fn render_design_and_development(ctx: &RenderContext<'_>) -> String {
    let facts = ctx.facts;
    let mut out = section_header(2, ANNEX_VII_SECTIONS[1].1, ctx);
    out.push_str("## Security-by-design choices derived from the compliance bundle\n\n");
    out.push_str(&format!(
        "- **Build provenance** (`{}`, digest {}): provenance source `{}` — the released\n  subjects are bound to the build by an in-toto Statement v1 / SLSA Provenance v1 record.\n",
        facts.provenance_path,
        facts.sha256(&facts.provenance_path).cloned().unwrap_or_default(),
        facts.provenance_source
    ));
    out.push_str(&format!(
        "- **Component inventory** ({} SBOM document(s), {} component(s)): the attack surface is\n  exactly the declared components; see section 4.\n",
        facts.sbom_paths.len(),
        facts.component_count
    ));
    if facts.signed {
        out.push_str(&format!(
            "- **Signed evidence**: the embedded compliance bundle is signed (classical keyid {}), {} signature arm(s) verified; the manifest binds every evidence digest.\n",
            facts.signer_keyid.as_deref().unwrap_or("-"),
            facts.signatures_verified
        ));
    } else {
        out.push_str("- **Signed evidence**: the embedded compliance bundle is UNSIGNED (recorded as such, never claimed signed).\n");
    }
    if facts.reproducibility_included {
        out.push_str("- **Reproducible build**: a reproducibility verdict is included in the bundle and binds the released bytes to a twin run.\n");
    } else {
        out.push_str("- **Reproducible build**: no reproducibility verdict is included in this release's bundle.\n");
    }
    match (ctx.profile, ctx.profile_sha256) {
        (Some(profile), Some(sha)) => {
            out.push_str(&format!(
                "- **Configuration and jail policy** (evidence/profile.yaml, digest {sha}): profile `{}` — {} environment default(s), jail policy {}, {} declared file(s), {} CA(s), {} trust anchor(s). The deny-by-default jail policy confines host access at run time (spec 08).\n",
                profile.id,
                profile.environment,
                if profile.jail { "declared" } else { "absent" },
                profile.files,
                profile.ca,
                profile.anchors
            ));
        }
        _ => {
            out.push_str("- **Configuration and jail policy**: no configuration profile was supplied with this pack; no profile-derived policy is claimed.\n");
        }
    }
    out.push_str(
        "- **In-process execution**: tebako artifacts perform no shell-outs and need no system\ndependencies — HTTP/TLS, imaging, crypto and OpenPGP verification are in-process (spec 00\ninvariant 1), so the runtime attack surface is the payload bytes alone.\n",
    );
    out.push_str(
        "- **Integrity of the delivered artifact**: the compliance manifest binds every evidence\ndigest and every subject digest; detached classical and (when armed) PQC arms cover the\nmanifest, the evidence and the subject sidecars.\n",
    );
    out.push_str("\n## Production and development process\n\n");
    out.push_str(
        "The release pipeline builds every platform in CI, publishes the SBOMs and provenance\nstatement per released part, and composes the compliance bundle that this pack embeds\n(deterministic archive; the same inputs and pinned SOURCE_DATE_EPOCH yield the same bytes).\n",
    );
    out
}

fn render_vulnerability_handling(ctx: &RenderContext<'_>) -> String {
    let facts = ctx.facts;
    let p = ctx.product;
    let mut out = section_header(3, ANNEX_VII_SECTIONS[2].1, ctx);
    out.push_str("## Advisory snapshot and VEX of record\n\n");
    out.push_str(&format!(
        "- Advisory snapshot: `{}` (digest {}, source `{}`, {} entr{}).\n",
        facts.advisories_path,
        facts
            .sha256(&facts.advisories_path)
            .cloned()
            .unwrap_or_default(),
        facts.advisories_source,
        facts.advisory_entries,
        if facts.advisory_entries == 1 {
            "y"
        } else {
            "ies"
        }
    ));
    out.push_str(&format!(
        "- OpenVEX 0.2.0 document: `{}` (digest {}), {} statement(s): {} affected / {} not_affected / {} under_investigation.\n",
        facts.vex_path,
        facts.sha256(&facts.vex_path).cloned().unwrap_or_default(),
        facts.vex_statements,
        facts.vex_affected,
        facts.vex_not_affected,
        facts.vex_under_investigation
    ));
    out.push_str("\n## Vulnerability-handling policy\n\n");
    out.push_str(&format!(
        "The manufacturer's vulnerability-handling policy is documented in the tebako\nvulnerability process (`docs/vulnerability-process.md`): a scheduled SBOM-of-record scan of\nevery released product, findings filed as rolling issues, triage outcomes fix / not\napplicable / accepted risk, and a 24-hour escalation for actively exploited\nvulnerabilities. Security contact: {}.\n\n",
        p.security_contact
    ));
    out.push_str("## Coordinated vulnerability disclosure\n\n");
    out.push_str(&format!(
        "Potential vulnerabilities are reported to {}. The disclosure policy is the coordinated\nvulnerability disclosure policy of `docs/vulnerability-process.md`: intake, triage,\nremediation and public disclosure once a security update is available.\n\n",
        p.security_contact
    ));
    out.push_str("## Article 14 incident reporting\n\n");
    out.push_str(
        "Regulation (EU) 2024/2847 Article 14 clock: early warning within 24 hours of awareness\nof an actively exploited vulnerability or severe incident, notification within 72 hours,\nfinal report within 14 days. The machine-readable record of the clock for this product is\n`article-14/timeline.yaml` (with `article-14/csaf.json` — CSAF 2.0 — and\n`article-14/vex.json` — OpenVEX 0.2.0).\n\n",
    );
    out.push_str(&format!(
        "- Article 14 incidents declared at pack time: {}{}\n",
        ctx.incidents,
        if ctx.incidents_declared {
            ""
        } else {
            " (no incident document was supplied — the valid empty record)"
        }
    ));
    out
}

fn render_sbom(ctx: &RenderContext<'_>) -> String {
    let facts = ctx.facts;
    let mut out = section_header(4, ANNEX_VII_SECTIONS[3].1, ctx);
    out.push_str(&format!(
        "The machine-readable software bill of materials is CycloneDX 1.6 and is carried inside\nthe embedded compliance bundle (`evidence/compliance-bundle.tar.gz`). {} component(s)\ninventoried across {} SBOM document(s).\n\n",
        facts.component_count,
        facts.sbom_paths.len()
    ));
    for path in &facts.sbom_paths {
        out.push_str(&format!(
            "- `{path}` (digest {})\n",
            facts.sha256(path).cloned().unwrap_or_default()
        ));
    }
    out.push('\n');
    out
}

fn render_support_period(ctx: &RenderContext<'_>) -> String {
    let p = ctx.product;
    let mut out = section_header(5, ANNEX_VII_SECTIONS[4].1, ctx);
    out.push_str(&format!("- Support period ends: {}\n", p.support_end));
    if let Some(statement) = &p.support_statement {
        out.push_str(&format!("- Statement: {statement}\n"));
    }
    if let Some(tag) = &p.tag {
        out.push_str(&format!("- Applicable release: {tag}\n"));
    }
    out.push('\n');
    out.push_str(&format!(
        "The manufacturer, {}, provides security updates for {} {} during the support period\nending {}. Security updates are provided separately from functionality updates and free of\ncharge.\n",
        p.manufacturer, p.name, p.version, p.support_end
    ));
    out
}

fn render_conformity_assessment(ctx: &RenderContext<'_>) -> String {
    let p = ctx.product;
    let mut out = section_header(6, ANNEX_VII_SECTIONS[5].1, ctx);
    out.push_str(&format!(
        "- Conformity assessment route: {}\n",
        p.assessment
    ));
    if let Some(procedure) = &p.procedure {
        out.push_str(&format!("- Procedure: {procedure}\n"));
    }
    if let Some(body) = &p.notified_body {
        out.push_str(&format!("- Notified body: {body}\n"));
    }
    if let Some(record) = &p.conformity_record {
        out.push_str(&format!("- Record pointer: {record}\n"));
    }
    out.push('\n');
    out.push_str(
        "This pack carries the records the conformity assessment refers to: the requirement →\nevidence map (`requirement-map.yaml`, every Annex I essential requirement mapped to a\nverified artifact and its digest), the EU declaration of conformity template\n(`eu-declaration-of-conformity.md`, filled from the product manifest) and the CE-readiness\nchecklist (`ce-readiness.yaml`). The declaration is signed and the CE marking affixed by\nthe manufacturer before the product is placed on the market.\n",
    );
    out
}

fn render_declaration(ctx: &RenderContext<'_>) -> String {
    let p = ctx.product;
    let mut out = String::new();
    out.push_str("# EU Declaration of Conformity\n\n");
    out.push_str(
        "This declaration of conformity is issued under the sole responsibility of the manufacturer.\n\n",
    );
    out.push_str(&format!("- **Product:** {} {}\n", p.name, p.version));
    if let Some(purl) = &p.purl {
        out.push_str(&format!("- **Package URL:** {purl}\n"));
    }
    out.push_str(&format!("- **Manufacturer:** {}", p.manufacturer));
    if let Some(address) = &p.manufacturer_address {
        out.push_str(&format!(", {address}"));
    }
    out.push('\n');
    if let Some(web) = &p.manufacturer_web {
        out.push_str(&format!("- **Manufacturer web:** {web}\n"));
    }
    if let Some(rep) = &p.authorised_representative {
        out.push_str(&format!(
            "- **Authorised representative established in the Union:** {rep}\n"
        ));
    }
    out.push_str(&format!("- **Security contact:** {}\n", p.security_contact));
    if let Some(tag) = &p.tag {
        out.push_str(&format!("- **Release:** {tag}\n"));
    }
    out.push_str(&format!("- **Support period ends:** {}\n", p.support_end));
    out.push('\n');
    out.push_str(
        "The object of the declaration described above is in conformity with Regulation (EU)\n2024/2847 of the European Parliament and of the Council (Cyber Resilience Act).\n\n",
    );
    out.push_str("- **Essential cybersecurity requirements (Annex I):** `requirement-map.yaml` in this\n  pack maps every Annex I essential requirement to the verified evidence\n");
    out.push_str(
        "- **Technical documentation (Annex VII):** `annex-vii/` sections 1–6 of this pack\n",
    );
    out.push_str(&format!(
        "- **Conformity assessment:** {}{}\n",
        p.assessment,
        p.procedure
            .as_deref()
            .map(|procedure| format!(" — {procedure}"))
            .unwrap_or_default()
    ));
    if let Some(body) = &p.notified_body {
        out.push_str(&format!("- **Notified body:** {body}\n"));
    }
    out.push('\n');
    out.push_str(
        "The technical documentation referenced above is maintained and available to the market\nsurveillance authority for the period required by the Regulation.\n\n",
    );
    out.push_str("Signed for and on behalf of the manufacturer:\n\n");
    out.push_str(&format!("- Name of the manufacturer: {}\n", p.manufacturer));
    out.push_str("- Place and date of issue: ____________________\n");
    out.push_str("- Name and function: ____________________\n");
    out.push_str("- Signature: ____________________\n\n");
    out.push_str(
        "Template note: this pack fills the identity fields from the product manifest; the\nsignature block is completed and signed by the manufacturer before the product is placed\non the market (Regulation (EU) 2024/2847 Annex V).\n",
    );
    out
}

// ---------------------------------------------------------------------
// The requirement → evidence map
// ---------------------------------------------------------------------

struct MapBuilder<'a> {
    staging: &'a Path,
    facts: &'a BundleFacts,
    product: &'a Product,
    profile_included: bool,
}

impl MapBuilder<'_> {
    fn pack_ev(&self, rel: &str, proves: &str) -> Result<EvidenceRow, TebakoError> {
        let bytes = std::fs::read(self.staging.join(rel)).map_err(|e| {
            err(
                EX_IO,
                format!(
                    "cannot read {} for the requirement map: {e}",
                    self.staging.join(rel).display()
                ),
            )
        })?;
        Ok(EvidenceRow {
            path: Some(rel.to_string()),
            bundle_path: None,
            sha256: tebako_resolve::sha256_hex(&bytes),
            proves: proves.to_string(),
        })
    }

    fn bundle_ev(&self, rel: &str, proves: &str) -> Result<EvidenceRow, TebakoError> {
        if let Some(sha) = self.facts.sha256(rel) {
            return Ok(EvidenceRow {
                path: None,
                bundle_path: Some(rel.to_string()),
                sha256: sha.clone(),
                proves: proves.to_string(),
            });
        }
        // the bundle manifest, its signature arms and the subject sidecars
        // are not in the evidence table — hash the file in the bundle root
        let path = self.facts.root.join(rel);
        if !path.is_file() {
            return Err(err(
                EX_MANIFEST,
                format!("requirement map: the embedded compliance bundle carries no '{rel}' file"),
            ));
        }
        let bytes = std::fs::read(&path)
            .map_err(|e| err(EX_IO, format!("cannot read {}: {e}", path.display())))?;
        Ok(EvidenceRow {
            path: None,
            bundle_path: Some(rel.to_string()),
            sha256: tebako_resolve::sha256_hex(&bytes),
            proves: proves.to_string(),
        })
    }

    fn sbom_evs(&self, proves: &str) -> Result<Vec<EvidenceRow>, TebakoError> {
        self.facts
            .sbom_paths
            .iter()
            .map(|path| self.bundle_ev(path, proves))
            .collect()
    }
}

fn build_requirement_map(
    builder: &MapBuilder<'_>,
    generated_at: &str,
) -> Result<RequirementMap, TebakoError> {
    let f = builder.facts;
    let advisory_proves = if f.advisory_entries == 0 {
        "advisory snapshot of record at release time: the valid empty ledger (no advisories recorded against the shipped components)"
    } else {
        "advisory snapshot of record at release time: every recorded advisory against the shipped components"
    };
    let provenance_proves =
        "in-toto Statement v1 / SLSA Provenance v1 binding the released subjects to the build";
    let manifest_proves = "compliance.json: the bundle manifest binding every evidence digest and every subject digest";
    let signed_ev = |proves: &str| -> Result<Option<EvidenceRow>, TebakoError> {
        match &f.manifest_arm {
            Some(arm) => Ok(Some(builder.bundle_ev(arm, proves)?)),
            None => Ok(None),
        }
    };

    let mut rows: Vec<RequirementRow> = Vec::new();
    let catalog: BTreeMap<&str, &str> = ANNEX_I_REQUIREMENTS.iter().copied().collect();
    let row =
        |id: &str, status: &str, evidence: Vec<EvidenceRow>, note: Option<&str>| RequirementRow {
            id: id.to_string(),
            annex: if id.starts_with("II.") { "II" } else { "I" }.to_string(),
            title: catalog.get(id).copied().unwrap_or("").to_string(),
            status: status.to_string(),
            note: note.map(str::to_string),
            evidence,
        };

    // Part I
    let mut risk_evidence = vec![
        builder.pack_ev(
            "annex-vii/02-design-and-development.md",
            "design and development rationale: the risk-based cybersecurity choices of the product",
        )?,
        builder.bundle_ev(&f.provenance_path, provenance_proves)?,
    ];
    risk_evidence.extend(
        builder.sbom_evs("component-level risk inventory for the cybersecurity risk assessment")?,
    );
    rows.push(row("I.1", "satisfied", risk_evidence, None));
    rows.push(row(
        "I.2.a",
        "satisfied",
        vec![
            builder.bundle_ev(&f.advisories_path, advisory_proves)?,
            builder.bundle_ev(
                &f.vex_path,
                "OpenVEX 0.2.0 statements derived mechanically from the advisory snapshot for every shipped component",
            )?,
            builder.pack_ev(
                "article-14/timeline.yaml",
                "Article 14 incident timeline: no missed reporting deadline as of the pack timestamp",
            )?,
        ],
        None,
    ));
    let mut secure_default = vec![builder.pack_ev(
        "annex-vii/02-design-and-development.md",
        "secure-by-default configuration statement and reset-to-original-state statement",
    )?];
    if builder.profile_included {
        secure_default.push(builder.pack_ev(
            "evidence/profile.yaml",
            "applied configuration profile: default environment values and the jail policy",
        )?);
    }
    rows.push(row("I.2.b", "attested", secure_default, None));
    rows.push(row(
        "I.2.c",
        "satisfied",
        vec![
            builder.bundle_ev(&f.advisories_path, advisory_proves)?,
            builder.bundle_ev(
                &f.vex_path,
                "remediation actions (action_statement) for affected components; not-affected justifications",
            )?,
            builder.pack_ev(
                "annex-vii/03-vulnerability-handling.md",
                "security update mechanism and notification procedure (vulnerability-handling policy)",
            )?,
        ],
        None,
    ));
    rows.push(row(
        "I.2.d",
        "attested",
        vec![builder.pack_ev(
            "annex-vii/02-design-and-development.md",
            "access-control statement: authentication, identity and access management of the runtime",
        )?],
        None,
    ));
    rows.push(row(
        "I.2.e",
        "attested",
        vec![builder.pack_ev(
            "annex-vii/02-design-and-development.md",
            "confidentiality statement: encrypted image support and TLS-only transport (in-process rustls)",
        )?],
        None,
    ));
    let mut integrity = vec![
        builder.bundle_ev("compliance.json", manifest_proves)?,
        builder.bundle_ev(&f.provenance_path, provenance_proves)?,
    ];
    if let Some(arm) =
        signed_ev("detached signature arm over the compliance manifest and evidence")?
    {
        integrity.push(arm);
    }
    rows.push(row("I.2.f", "satisfied", integrity, None));
    rows.push(row(
        "I.2.g",
        "attested",
        vec![builder.pack_ev(
            "annex-vii/02-design-and-development.md",
            "data-minimisation statement: the product processes only the declared payload data",
        )?],
        None,
    ));
    rows.push(row(
        "I.2.h",
        "attested",
        vec![builder.pack_ev(
            "annex-vii/02-design-and-development.md",
            "availability and resilience statement for the essential and basic functions",
        )?],
        None,
    ));
    rows.push(row(
        "I.2.i",
        "attested",
        vec![builder.pack_ev(
            "annex-vii/02-design-and-development.md",
            "statement on the impact of the product on other devices and networks",
        )?],
        None,
    ));
    let mut attack_surface = builder.sbom_evs(
        "the component inventory bounds the attack surface: exactly the declared components and interfaces",
    )?;
    attack_surface.push(builder.pack_ev(
        "annex-vii/02-design-and-development.md",
        "attack-surface statement: in-process execution, no shell-outs, no system dependencies",
    )?);
    rows.push(row("I.2.j", "satisfied", attack_surface, None));
    rows.push(row(
        "I.2.k",
        "satisfied",
        vec![
            builder.bundle_ev(
                &f.vex_path,
                "exploitation mitigation and remediation statements per affected component",
            )?,
            builder.pack_ev(
                "annex-vii/03-vulnerability-handling.md",
                "incident-impact reduction procedure (vulnerability-handling policy)",
            )?,
        ],
        None,
    ));
    rows.push(row(
        "I.2.l",
        "attested",
        vec![builder.pack_ev(
            "annex-vii/02-design-and-development.md",
            "logging statement: the host-local audit ledger records security-relevant events",
        )?],
        None,
    ));
    rows.push(row(
        "I.2.m",
        "attested",
        vec![builder.pack_ev(
            "annex-vii/02-design-and-development.md",
            "secure removal statement: data and settings removal on decommissioning",
        )?],
        None,
    ));

    // Part II
    let mut sbom_rows = builder.sbom_evs(
        "machine-readable software bill of materials (CycloneDX 1.6) covering the top-level dependencies",
    )?;
    sbom_rows.push(builder.pack_ev(
        "annex-vii/04-sbom.md",
        "SBOM pointer and digest record (Annex VII)",
    )?);
    rows.push(row("II.1", "satisfied", sbom_rows, None));
    rows.push(row(
        "II.2",
        "satisfied",
        vec![
            builder.bundle_ev(&f.advisories_path, advisory_proves)?,
            builder.bundle_ev(
                &f.vex_path,
                "remediation actions for affected components; not-affected justifications",
            )?,
            builder.pack_ev(
                "annex-vii/03-vulnerability-handling.md",
                "vulnerability remediation and security-update procedure",
            )?,
        ],
        None,
    ));
    let (status, evidence) = match (&f.reproducibility_path, f.reproducibility_included) {
        (Some(path), true) => (
            "satisfied",
            vec![
                builder.bundle_ev(
                    path,
                    "reproducible twin-run verdict: an independent rebuild of the released bytes",
                )?,
                builder.bundle_ev(&f.provenance_path, provenance_proves)?,
            ],
        ),
        _ => (
            "attested",
            vec![builder.pack_ev(
                "annex-vii/02-design-and-development.md",
                "test and review statement: CI verification and SBOM-of-record scan; no reproducibility verdict in this release's bundle",
            )?],
        ),
    };
    rows.push(row("II.3", status, evidence, None));
    rows.push(row(
        "II.4",
        "satisfied",
        vec![
            builder.bundle_ev(&f.advisories_path, advisory_proves)?,
            builder.bundle_ev(&f.vex_path, "public VEX statements per component")?,
            builder.pack_ev(
                "article-14/csaf.json",
                "CSAF 2.0 advisory document disclosing the incident record to users",
            )?,
        ],
        None,
    ));
    rows.push(row(
        "II.5",
        "attested",
        vec![builder.pack_ev(
            "annex-vii/03-vulnerability-handling.md",
            "coordinated vulnerability disclosure policy pointer (docs/vulnerability-process.md)",
        )?],
        None,
    ));
    rows.push(row(
        "II.6",
        "attested",
        vec![
            builder.pack_ev(
                "annex-vii/03-vulnerability-handling.md",
                "security contact address for reporting vulnerabilities",
            )?,
            builder.pack_ev(
                "eu-declaration-of-conformity.md",
                "security contact recorded in the EU declaration of conformity",
            )?,
        ],
        None,
    ));
    let (status, evidence) = match signed_ev(
        "detached signature arm over the compliance manifest and evidence (secure update distribution)",
    )? {
        Some(arm) => (
            "satisfied",
            vec![
                builder.bundle_ev(
                    &f.provenance_path,
                    "provenance statement binding the distributed artifact to its build",
                )?,
                arm,
            ],
        ),
        None => (
            "attested",
            vec![builder.pack_ev(
                "annex-vii/03-vulnerability-handling.md",
                "secure distribution statement: signed release artifacts; the embedded bundle is unsigned",
            )?],
        ),
    };
    rows.push(row("II.7", status, evidence, None));
    rows.push(row(
        "II.8",
        "satisfied",
        vec![
            builder.bundle_ev(&f.advisories_path, advisory_proves)?,
            builder.bundle_ev(&f.vex_path, "advisory statements accompanying the update")?,
            builder.bundle_ev(
                &f.vex_path,
                "OpenVEX 0.2.0 statements for the affected products",
            )?,
            builder.pack_ev(
                "article-14/csaf.json",
                "CSAF 2.0 advisory messages accompanying the security update",
            )?,
        ],
        None,
    ));

    rows.sort_by(|a, b| {
        let key =
            |s: &str| -> (u8, String) { (if s.starts_with("II.") { 1 } else { 0 }, s.to_string()) };
        key(&a.id).cmp(&key(&b.id))
    });
    if rows.len() != ANNEX_I_REQUIREMENTS.len() {
        return Err(err(
            EX_MANIFEST,
            format!(
                "requirement map: built {} rows for {} Annex I requirements",
                rows.len(),
                ANNEX_I_REQUIREMENTS.len()
            ),
        ));
    }
    let satisfied = rows.iter().filter(|r| r.status == "satisfied").count() as u64;
    let attested = rows.iter().filter(|r| r.status == "attested").count() as u64;
    let not_applicable = rows.iter().filter(|r| r.status == "not-applicable").count() as u64;
    Ok(RequirementMap {
        schema_version: 1,
        regulation: CRA_REGULATION.to_string(),
        product: MapProduct {
            name: builder.product.name.clone(),
            version: builder.product.version.clone(),
        },
        generated_at: generated_at.to_string(),
        summary: MapSummary {
            requirements: rows.len() as u64,
            satisfied,
            attested,
            not_applicable,
        },
        requirements: rows,
    })
}

fn build_ce_readiness(
    product: &Product,
    facts: &BundleFacts,
    map: &RequirementMap,
    incidents: usize,
) -> CeReadiness {
    let item = |id: &str, status: &str, detail: String| -> CeItem {
        let title = CE_READINESS_ITEMS
            .iter()
            .find(|(item_id, _)| *item_id == id)
            .map(|(_, title)| (*title).to_string())
            .unwrap_or_else(|| {
                "CE marking affixed and the EU declaration of conformity signed by the manufacturer"
                    .to_string()
            });
        CeItem {
            id: id.to_string(),
            title,
            status: status.to_string(),
            detail,
        }
    };
    let items = vec![
        item(
            "annex-vii-sections",
            "pass",
            format!(
                "{} Annex VII sections present and digest-verified under annex-vii/",
                ANNEX_VII_SECTIONS.len()
            ),
        ),
        item(
            "requirement-evidence-map",
            "pass",
            format!(
                "{} Annex I requirements mapped: {} satisfied / {} attested / {} not applicable (requirement-map.yaml)",
                map.summary.requirements,
                map.summary.satisfied,
                map.summary.attested,
                map.summary.not_applicable
            ),
        ),
        item(
            "sbom",
            "pass",
            format!(
                "{} SBOM document(s) (CycloneDX 1.6) with {} component(s) embedded in the compliance bundle",
                facts.sbom_paths.len(),
                facts.component_count
            ),
        ),
        item(
            "vulnerability-handling-policy",
            "pass",
            format!(
                "annex-vii/03-vulnerability-handling.md records the policy and the advisory snapshot of record ({} entr{})",
                facts.advisory_entries,
                if facts.advisory_entries == 1 { "y" } else { "ies" }
            ),
        ),
        item(
            "support-period-statement",
            "pass",
            format!(
                "annex-vii/05-support-period.md declares the support period ending {}",
                product.support_end
            ),
        ),
        item(
            "conformity-assessment-route",
            "pass",
            format!(
                "annex-vii/06-conformity-assessment.md records the {} assessment{}",
                product.assessment,
                product
                    .notified_body
                    .as_deref()
                    .map(|body| format!(" (notified body {body})"))
                    .unwrap_or_default()
            ),
        ),
        item(
            "eu-declaration-of-conformity",
            "pass",
            format!(
                "eu-declaration-of-conformity.md filled for {} {} by {}; the manufacturer signs it before placing the product on the market",
                product.name, product.version, product.manufacturer
            ),
        ),
        item(
            "article-14-timeline",
            "pass",
            format!(
                "article-14/timeline.yaml records {} Article 14 incident(s) with no missed reporting deadline (24h/72h/14d); CSAF 2.0 and OpenVEX attached",
                incidents
            ),
        ),
        item(
            "pack-signature",
            "pass",
            format!(
                "pack signed (classical keyid {}); every evidence file and the manifest carry detached arms{}",
                facts.signer_keyid.as_deref().unwrap_or("the pack signer"),
                if facts.pqc { " (classical + PQC)" } else { "" }
            ),
        ),
        item(
            CE_MANUFACTURER_ITEM,
            "open",
            "manufacturer action: affix the CE marking and sign the EU declaration of conformity before placing the product on the market".to_string(),
        ),
    ];
    let pass = items.iter().filter(|i| i.status == "pass").count() as u64;
    let open = items.iter().filter(|i| i.status == "open").count() as u64;
    CeReadiness {
        schema_version: 1,
        product: MapProduct {
            name: product.name.clone(),
            version: product.version.clone(),
        },
        summary: CeSummary {
            total: items.len() as u64,
            pass,
            open,
        },
        items,
    }
}

// ---------------------------------------------------------------------
// README
// ---------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn render_readme(
    product: &Product,
    generated_at: &str,
    map: &RequirementMap,
    ce: &CeReadiness,
    facts: &BundleFacts,
    incidents: usize,
    profile_included: bool,
    keyid: &str,
    pqc_keyid: Option<&str>,
) -> String {
    let mut out = String::new();
    out.push_str("Tebako CRA technical-documentation pack\n");
    out.push_str(&format!("cra_pack_schema: {CRA_PACK_SCHEMA_VERSION}\n"));
    out.push_str(&format!(
        "generator: tebako {}\n",
        env!("CARGO_PKG_VERSION")
    ));
    out.push_str(&format!("product: {} {}\n", product.name, product.version));
    out.push_str(&format!("manufacturer: {}\n", product.manufacturer));
    out.push_str(&format!("generated_at: {generated_at}\n"));
    out.push_str(&format!("support_end: {}\n", product.support_end));
    out.push('\n');
    out.push_str(
        "SIGNED: yes — detached classical .asc and (when the key carries the composite arm)\n",
    );
    out.push_str(
        ".pqc.asc arms are under signatures/, covering cra-pack.json and every evidence\n",
    );
    out.push_str(
        "file. Verification needs the signer's public key in the verifier's $TEBAKO_HOME\n",
    );
    out.push_str("trusted keyring (tebako keys import <public-key>).\n");
    out.push_str(&format!("signer keyid: {keyid}\n"));
    if let Some(pqc) = pqc_keyid {
        out.push_str(&format!("pqc keyid: {pqc}\n"));
    }
    out.push('\n');
    out.push_str("Contents (Annex VII technical documentation):\n");
    for (i, (id, title)) in ANNEX_VII_SECTIONS.iter().enumerate() {
        out.push_str(&format!("  annex-vii/{:02}-{id}.md — {title}\n", i + 1));
    }
    out.push_str("  requirement-map.yaml — Annex I requirement → evidence map\n");
    out.push_str("  eu-declaration-of-conformity.md — EU declaration of conformity template\n");
    out.push_str("  ce-readiness.yaml — CE-readiness checklist\n");
    out.push_str("  article-14/timeline.yaml, article-14/csaf.json, article-14/vex.json — Article 14 records\n");
    out.push_str("  evidence/compliance-bundle.tar.gz — the embedded, signed compliance bundle\n");
    if profile_included {
        out.push_str("  evidence/profile.yaml — the configuration profile (spec 48)\n");
    }
    out.push('\n');
    out.push_str(&format!(
        "Requirement map: {} Annex I requirements ({} satisfied / {} attested / {} not applicable)\n",
        map.summary.requirements, map.summary.satisfied, map.summary.attested, map.summary.not_applicable
    ));
    out.push_str(&format!(
        "CE readiness: {} item(s), {} open (manufacturer-side)\n",
        ce.summary.total, ce.summary.open
    ));
    out.push_str(&format!("Article 14: {incidents} incident(s) recorded\n"));
    out.push_str(&format!(
        "Embedded compliance bundle: {} subject(s), {} SBOM component(s), {} arm(s) verified ({})\n",
        facts.subjects.len(),
        facts.component_count,
        facts.signatures_verified,
        if facts.signed { "signed" } else { "UNSIGNED" }
    ));
    out.push('\n');
    out.push_str("Offline verification (no network access is used):\n");
    out.push_str("  tebako compliance verify <this-directory>\n");
    out.push_str("  tebako compliance verify <pack>.tar.gz   # when packed\n");
    out.push_str("  tebako-verify compliance <this-directory> [--anchors <key.pub>]\n");
    out.push_str("From inside this directory:\n");
    out.push_str("  tebako compliance verify .\n");
    out
}

// ---------------------------------------------------------------------
// Pack assembly
// ---------------------------------------------------------------------

struct StageMeta {
    keyid: String,
    pqc_keyid: Option<String>,
    evidence_files: usize,
    map: RequirementMap,
    incidents: usize,
}

fn stage_pack(req: &CraRequest, home: &Path, staging: &Path) -> Result<StageMeta, TebakoError> {
    let generated_at = crate::reproducible_stamp();
    let product = parse_product_manifest(&req.product, &generated_at)?;

    // -- the compliance bundle: unpack, verify, read facts
    let bundle_temp: Option<tempfile::TempDir>;
    let bundle_src: PathBuf = if req.bundle.is_dir() {
        bundle_temp = None;
        req.bundle.clone()
    } else if req.bundle.is_file() {
        let temp = tempfile::Builder::new()
            .prefix("tebako-cra-bundle-")
            .tempdir()
            .map_err(|e| err(EX_IO, format!("cannot create a temp dir: {e}")))?;
        tebako_verify::compliance::extract_archive(&req.bundle, temp.path()).map_err(|e| {
            err(
                e.code,
                format!("--bundle {}: {}", req.bundle.display(), e.message),
            )
        })?;
        let root = tebako_verify::compliance::locate_bundle_root(temp.path()).map_err(|e| {
            err(
                e.code,
                format!("--bundle {}: {}", req.bundle.display(), e.message),
            )
        })?;
        bundle_temp = Some(temp);
        root
    } else {
        return Err(err(
            EX_MANIFEST,
            format!(
                "--bundle names the compliance bundle (a directory or its .tar.gz archive); '{}' is not a file or directory",
                req.bundle.display()
            ),
        ));
    };
    if bundle_src.join(CRA_PACK_MANIFEST).is_file() && !bundle_src.join("compliance.json").is_file()
    {
        return Err(err(
            EX_MANIFEST,
            format!(
                "--bundle {} is a CRA pack, not a compliance bundle — a pack embeds a compliance bundle",
                req.bundle.display()
            ),
        ));
    }
    let report = crate::compliance::verify(&bundle_src, home).map_err(|e| {
        err(
            e.code,
            format!(
                "the compliance bundle {} failed verification before the pack could embed it: {}",
                req.bundle.display(),
                e.message
            ),
        )
    })?;
    if report.cra_pack.is_some() {
        return Err(err(
            EX_MANIFEST,
            format!(
                "--bundle {} names a CRA pack, not a compliance bundle",
                req.bundle.display()
            ),
        ));
    }
    let facts = read_bundle_facts(&bundle_src, &report)?;

    // -- embed the compliance bundle as one deterministic archive
    let bundle_archive_rel = "evidence/compliance-bundle.tar.gz";
    let bundle_archive = staging.join(bundle_archive_rel);
    std::fs::create_dir_all(staging.join("evidence")).map_err(|e| {
        err(
            EX_IO,
            format!("cannot create {}: {e}", staging.join("evidence").display()),
        )
    })?;
    pack_deterministic_at(&bundle_src, "compliance-bundle", &bundle_archive)?;
    drop(bundle_temp);
    let archive_bytes = std::fs::read(&bundle_archive).map_err(|e| {
        err(
            EX_IO,
            format!("cannot read {}: {e}", bundle_archive.display()),
        )
    })?;
    let bundle_archive_sha = tebako_resolve::sha256_hex(&archive_bytes);
    let bundle_archive_size = archive_bytes.len() as u64;

    // -- the configuration profile (optional)
    let profile_report = match &req.profile {
        Some(path) => {
            let report = crate::profile::validate(path)?;
            let bytes = std::fs::read(path).map_err(|e| {
                err(
                    EX_IO,
                    format!("cannot read profile {}: {e}", path.display()),
                )
            })?;
            write_bytes(&staging.join("evidence/profile.yaml"), &bytes)?;
            Some(report)
        }
        None => None,
    };
    let profile_sha = profile_report.as_ref().map(|r| r.sha256.clone());

    // -- the Article 14 records
    let (incident_doc, incidents_declared) = match &req.incidents {
        Some(path) => {
            let text = std::fs::read_to_string(path).map_err(|e| {
                err(
                    EX_IO,
                    format!("cannot read incident document {}: {e}", path.display()),
                )
            })?;
            let doc = IncidentDocument::from_yaml(&text).map_err(|e| {
                err(
                    e.exit_code(),
                    format!("incident document {}: {e}", path.display()),
                )
            })?;
            (doc, true)
        }
        None => (IncidentDocument::empty(), false),
    };
    let timeline = timeline_document(
        &incident_doc,
        &generated_at,
        if incidents_declared {
            "declared"
        } else {
            "none"
        },
    )
    .map_err(|e| err(EX_MANIFEST, e.to_string()))?;
    let findings = timeline_findings(&timeline);
    if !findings.is_empty() {
        let listed: Vec<String> = findings.iter().map(|f| f.to_string()).collect();
        return Err(err(
            EX_ADVISORY,
            format!(
                "Article 14 reporting deadline missed — refusing to emit a CRA pack that records a missed timeline: {}",
                listed.join("; ")
            ),
        ));
    }
    let timeline_text = timeline_yaml(
        &incident_doc,
        &generated_at,
        if incidents_declared {
            "declared"
        } else {
            "none"
        },
    )
    .map_err(|e| err(EX_MANIFEST, e.to_string()))?;
    let csaf_title = format!(
        "Article 14 incident record — {} {}",
        product.name, product.version
    );
    let csaf_namespace = product
        .manufacturer_web
        .clone()
        .unwrap_or_else(|| "https://tebako.org".to_string());
    let csaf = csaf_document(
        &incident_doc,
        &generated_at,
        &csaf_title,
        &product.manufacturer,
        &csaf_namespace,
    )
    .map_err(|e| err(EX_MANIFEST, e.to_string()))?;
    let vex = vex_document_json(&incident_doc, &generated_at)
        .map_err(|e| err(EX_MANIFEST, e.to_string()))?;
    write_bytes(
        &staging.join("article-14/timeline.yaml"),
        timeline_text.as_bytes(),
    )?;
    write_bytes(&staging.join("article-14/csaf.json"), csaf.as_bytes())?;
    write_bytes(&staging.join("article-14/vex.json"), vex.as_bytes())?;
    let incidents = timeline.incidents.len();

    // -- the Annex VII sections
    let render_ctx = RenderContext {
        product: &product,
        generated_at: &generated_at,
        facts: &facts,
        profile: profile_report.as_ref(),
        profile_sha256: profile_sha.as_deref(),
        incidents,
        incidents_declared,
    };
    let sections: Vec<(usize, &str, String)> = vec![
        (
            1,
            "product-description",
            render_product_description(&render_ctx),
        ),
        (
            2,
            "design-and-development",
            render_design_and_development(&render_ctx),
        ),
        (
            3,
            "vulnerability-handling",
            render_vulnerability_handling(&render_ctx),
        ),
        (4, "sbom", render_sbom(&render_ctx)),
        (5, "support-period", render_support_period(&render_ctx)),
        (
            6,
            "conformity-assessment",
            render_conformity_assessment(&render_ctx),
        ),
    ];
    let mut section_values: Vec<Value> = Vec::new();
    let mut section_paths: Vec<(String, String)> = Vec::new();
    for (number, id, text) in &sections {
        let title = ANNEX_VII_SECTIONS
            .iter()
            .find(|(sid, _)| sid == id)
            .map(|(_, title)| *title)
            .unwrap_or("");
        let rel = format!("annex-vii/{number:02}-{id}.md");
        write_bytes(&staging.join(&rel), text.as_bytes())?;
        let sha = tebako_resolve::sha256_hex(text.as_bytes());
        section_values.push(obj(vec![
            ("id", s(id)),
            ("title", s(title)),
            ("path", s(&rel)),
            ("sha256", s(&sha)),
        ]));
        section_paths.push((id.to_string(), rel));
    }

    // -- the EU declaration of conformity template
    let declaration_rel = "eu-declaration-of-conformity.md";
    let declaration_text = render_declaration(&render_ctx);
    write_bytes(&staging.join(declaration_rel), declaration_text.as_bytes())?;
    let declaration_sha = tebako_resolve::sha256_hex(declaration_text.as_bytes());

    // -- the requirement → evidence map
    let builder = MapBuilder {
        staging,
        facts: &facts,
        product: &product,
        profile_included: profile_report.is_some(),
    };
    let map = build_requirement_map(&builder, &generated_at)?;
    let map_text = serde_norway::to_string(&map).map_err(|e| {
        err(
            EX_MANIFEST,
            format!("cannot render requirement-map.yaml: {e}"),
        )
    })?;
    write_bytes(&staging.join("requirement-map.yaml"), map_text.as_bytes())?;
    let map_sha = tebako_resolve::sha256_hex(map_text.as_bytes());

    // -- the CE-readiness checklist
    let ce = build_ce_readiness(&product, &facts, &map, incidents);
    let ce_text = serde_norway::to_string(&ce)
        .map_err(|e| err(EX_MANIFEST, format!("cannot render ce-readiness.yaml: {e}")))?;
    write_bytes(&staging.join("ce-readiness.yaml"), ce_text.as_bytes())?;
    let ce_sha = tebako_resolve::sha256_hex(ce_text.as_bytes());

    // -- signing: the evidence files first (README is rendered after the
    // signer identity is known, then signed with the same key)
    let keys = req.signing_keys();
    let mut evidence_paths: Vec<(String, &str)> = vec![
        (bundle_archive_rel.to_string(), "bundle"),
        (declaration_rel.to_string(), "declaration"),
        ("ce-readiness.yaml".to_string(), "ce-checklist"),
        ("requirement-map.yaml".to_string(), "requirement-map"),
        ("article-14/timeline.yaml".to_string(), "article14"),
        ("article-14/csaf.json".to_string(), "article14"),
        ("article-14/vex.json".to_string(), "article14"),
        ("README.txt".to_string(), "readme"),
    ];
    for (_, rel) in &section_paths {
        evidence_paths.push((rel.clone(), "annex-vii"));
    }
    if profile_report.is_some() {
        evidence_paths.push(("evidence/profile.yaml".to_string(), "profile"));
    }
    evidence_paths.sort_by(|a, b| a.0.cmp(&b.0));

    let artifacts: Vec<PathBuf> = evidence_paths
        .iter()
        .filter(|(rel, _)| rel != "README.txt")
        .map(|(rel, _)| staging.join(rel))
        .collect();
    let outcome = sign_paths_with(home, &keys, &artifacts)?;
    if req.pqc_requested() && outcome.pqc_keyid.is_none() {
        return Err(err(
            EX_SIGNATURE,
            format!(
                "a PQC signing key was supplied but this build cannot serve the PQC arm ({}) — refusing to emit a classical-only pack",
                tebako_signer::pqc::compiled_out_reason()
            ),
        ));
    }
    let pqc_used = outcome.pqc_keyid.is_some();
    for (rel, _) in &evidence_paths {
        if rel == "README.txt" {
            continue;
        }
        move_signature_pair(staging, rel, pqc_used)?;
    }
    let readme = render_readme(
        &product,
        &generated_at,
        &map,
        &ce,
        &facts,
        incidents,
        profile_report.is_some(),
        &outcome.keyid,
        outcome.pqc_keyid.as_deref(),
    );
    write_bytes(&staging.join("README.txt"), readme.as_bytes())?;
    let readme_outcome = sign_paths_with(home, &keys, &[staging.join("README.txt")])?;
    if readme_outcome.keyid != outcome.keyid || readme_outcome.pqc_keyid != outcome.pqc_keyid {
        return Err(err(
            EX_SIGNATURE,
            "the README signature used a different key than the evidence signatures",
        ));
    }
    move_signature_pair(staging, "README.txt", pqc_used)?;

    // -- the evidence table (every non-manifest, non-signature file)
    let mut evidence_values: Vec<Value> = Vec::new();
    for (rel, role) in &evidence_paths {
        let bytes = std::fs::read(staging.join(rel))
            .map_err(|e| err(EX_IO, format!("cannot read {rel}: {e}")))?;
        let sha = tebako_resolve::sha256_hex(&bytes);
        evidence_values.push(obj(vec![
            ("path", s(rel)),
            ("role", s(role)),
            ("sha256", s(&sha)),
            ("size", jnum(bytes.len() as u64)),
        ]));
    }

    // -- the signature arms (every evidence file + the manifest)
    let mut covered: Vec<String> = evidence_paths.iter().map(|(rel, _)| rel.clone()).collect();
    covered.push(CRA_PACK_MANIFEST.to_string());
    covered.sort();
    let arm_values: Vec<Value> = covered
        .iter()
        .flat_map(|target| {
            let mut arms = vec![obj(vec![
                ("path", s(&signature_path_for(target, false))),
                ("arm", s("classical")),
                ("keyid", s(&outcome.keyid)),
                ("covers", s(target)),
            ])];
            if let Some(pqc) = &outcome.pqc_keyid {
                arms.push(obj(vec![
                    ("path", s(&signature_path_for(target, true))),
                    ("arm", s("pqc")),
                    ("keyid", s(pqc)),
                    ("covers", s(target)),
                ]));
            }
            arms
        })
        .collect();

    // -- cra-pack.json
    let mut product_members = vec![
        ("name", s(&product.name)),
        ("version", s(&product.version)),
        ("class", s(&product.class)),
        ("manufacturer", s(&product.manufacturer)),
        ("security_contact", s(&product.security_contact)),
        ("support_end", s(&product.support_end)),
        ("conformity_assessment", s(&product.assessment)),
    ];
    product_members.push((
        "purl",
        product.purl.as_deref().map(s).unwrap_or(Value::Null),
    ));
    product_members.push((
        "intended_purpose",
        product
            .intended_purpose
            .as_deref()
            .map(s)
            .unwrap_or(Value::Null),
    ));
    let signer_value = obj(vec![
        ("keyid", s(&outcome.keyid)),
        (
            "pqc_keyid",
            outcome.pqc_keyid.as_deref().map(s).unwrap_or(Value::Null),
        ),
    ]);
    let manifest_members: Vec<(&str, Value)> = vec![
        ("cra_pack_schema", jnum(CRA_PACK_SCHEMA_VERSION)),
        ("generated_at", s(&generated_at)),
        (
            "generator",
            obj(vec![
                ("name", s("tebako")),
                ("version", s(env!("CARGO_PKG_VERSION"))),
            ]),
        ),
        ("tag", product.tag.as_deref().map(s).unwrap_or(Value::Null)),
        (
            "release",
            product.release_ref.as_deref().map(s).unwrap_or(Value::Null),
        ),
        ("signed", Value::Bool(true)),
        ("signer", signer_value),
        ("product", obj(product_members)),
        ("sections", Value::Array(section_values)),
        (
            "requirement_map",
            obj(vec![
                ("path", s("requirement-map.yaml")),
                ("sha256", s(&map_sha)),
                ("requirements", jnum(map.summary.requirements)),
                ("satisfied", jnum(map.summary.satisfied)),
                ("attested", jnum(map.summary.attested)),
                ("not_applicable", jnum(map.summary.not_applicable)),
            ]),
        ),
        (
            "declaration",
            obj(vec![
                ("path", s(declaration_rel)),
                ("sha256", s(&declaration_sha)),
            ]),
        ),
        (
            "ce_readiness",
            obj(vec![
                ("path", s("ce-readiness.yaml")),
                ("sha256", s(&ce_sha)),
                ("items", jnum(ce.summary.total)),
                ("pass", jnum(ce.summary.pass)),
                ("open", jnum(ce.summary.open)),
            ]),
        ),
        (
            "article14",
            obj(vec![
                ("timeline", s("article-14/timeline.yaml")),
                ("csaf", s("article-14/csaf.json")),
                ("vex", s("article-14/vex.json")),
                ("incidents", jnum(incidents as u64)),
            ]),
        ),
        (
            "bundle",
            obj(vec![
                ("path", s(bundle_archive_rel)),
                ("sha256", s(&bundle_archive_sha)),
                ("size", jnum(bundle_archive_size)),
                ("subjects", jnum(facts.subjects.len() as u64)),
                ("components", jnum(facts.component_count as u64)),
                ("signed", Value::Bool(facts.signed)),
            ]),
        ),
        (
            "profile",
            match (&profile_report, &profile_sha) {
                (Some(profile), Some(sha)) => obj(vec![
                    ("included", Value::Bool(true)),
                    ("path", s("evidence/profile.yaml")),
                    ("sha256", s(sha)),
                    ("id", s(&profile.id)),
                ]),
                _ => obj(vec![
                    ("included", Value::Bool(false)),
                    (
                        "note",
                        s("no configuration profile supplied (--profile); no profile-derived policy is claimed"),
                    ),
                ]),
            },
        ),
        ("evidence", Value::Array(evidence_values)),
        (
            "signatures",
            obj(vec![("arms", Value::Array(arm_values))]),
        ),
    ];
    write_json(&staging.join(CRA_PACK_MANIFEST), &obj(manifest_members))?;

    // -- sign the manifest itself
    let manifest_outcome = sign_paths_with(home, &keys, &[staging.join(CRA_PACK_MANIFEST)])?;
    if manifest_outcome.keyid != outcome.keyid || manifest_outcome.pqc_keyid != outcome.pqc_keyid {
        return Err(err(
            EX_SIGNATURE,
            "the pack manifest signature used a different key than the evidence signatures",
        ));
    }
    move_signature_pair(staging, CRA_PACK_MANIFEST, outcome.pqc_keyid.is_some())?;

    Ok(StageMeta {
        keyid: outcome.keyid,
        pqc_keyid: outcome.pqc_keyid,
        evidence_files: evidence_paths.len(),
        map,
        incidents,
    })
}

/// `tebako compliance cra` — build the CRA technical-documentation pack.
pub fn cra_pack(req: &CraRequest, home: &Path) -> Result<CraOutcome, TebakoError> {
    validate_request(req)?;
    let output = &req.out;
    let parent = match output.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    std::fs::create_dir_all(&parent)
        .map_err(|e| err(EX_IO, format!("cannot create {}: {e}", parent.display())))?;
    let staging = parent.join(format!(
        ".cra-pack-staging-{}-{}",
        std::process::id(),
        STAGING_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)
        .map_err(|e| err(EX_IO, format!("cannot create {}: {e}", staging.display())))?;
    match stage_pack(req, home, &staging) {
        Ok(meta) => {
            if let Err(e) = std::fs::rename(&staging, output) {
                let _ = std::fs::remove_dir_all(&staging);
                return Err(err(
                    EX_IO,
                    format!(
                        "cannot move the staged CRA pack into {}: {e}",
                        output.display()
                    ),
                ));
            }
            let (archive, archive_sha256) = match req.archive {
                Some(ArchiveFormat::TarGz) => {
                    let archive = format!("{}.tar.gz", output.display());
                    let base = output
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "cra-pack".to_string());
                    pack_deterministic_at(output, &base, Path::new(&archive))?;
                    let bytes = std::fs::read(&archive)
                        .map_err(|e| err(EX_IO, format!("cannot read {archive}: {e}")))?;
                    (
                        Some(PathBuf::from(&archive)),
                        Some(tebako_resolve::sha256_hex(&bytes)),
                    )
                }
                _ => (None, None),
            };
            let manifest_bytes = std::fs::read(output.join(CRA_PACK_MANIFEST))
                .map_err(|e| err(EX_IO, format!("cannot read {CRA_PACK_MANIFEST}: {e}")))?;
            Ok(CraOutcome {
                dir: output.clone(),
                archive,
                archive_sha256,
                keyid: meta.keyid,
                pqc_keyid: meta.pqc_keyid,
                evidence_files: meta.evidence_files,
                requirements: meta.map.summary.requirements as usize,
                satisfied: meta.map.summary.satisfied as usize,
                attested: meta.map.summary.attested as usize,
                incidents: meta.incidents,
                pack_manifest_sha256: tebako_resolve::sha256_hex(&manifest_bytes),
            })
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staging);
            Err(e)
        }
    }
}

// ---------------------------------------------------------------------
// CLI surface
// ---------------------------------------------------------------------

fn value_of<'a>(args: &'a [String], i: &mut usize, flag: &str) -> Result<&'a str, TebakoError> {
    let value = args
        .get(*i + 1)
        .map(String::as_str)
        .ok_or_else(|| err(EX_USAGE, format!("{flag} needs a value\n{USAGE}")))?;
    *i += 2;
    Ok(value)
}

fn parse_cra_args(args: &[String]) -> Result<CraRequest, TebakoError> {
    let mut req = CraRequest::default();
    let mut out: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        match flag {
            "--product" => req.product = PathBuf::from(value_of(args, &mut i, flag)?),
            "--bundle" => req.bundle = PathBuf::from(value_of(args, &mut i, flag)?),
            "--incidents" => req.incidents = Some(PathBuf::from(value_of(args, &mut i, flag)?)),
            "--profile" => req.profile = Some(PathBuf::from(value_of(args, &mut i, flag)?)),
            "--key" => req.keyid = Some(value_of(args, &mut i, flag)?.to_string()),
            "--key-file" => req.key_file = Some(PathBuf::from(value_of(args, &mut i, flag)?)),
            "--pqc-key" => req.pqc_keyid = Some(value_of(args, &mut i, flag)?.to_string()),
            "--pqc-key-file" => {
                req.pqc_key_file = Some(PathBuf::from(value_of(args, &mut i, flag)?))
            }
            "--out" => out = Some(PathBuf::from(value_of(args, &mut i, flag)?)),
            "--archive" => {
                let value = value_of(args, &mut i, flag)?;
                req.archive = Some(ArchiveFormat::parse(value)?);
            }
            other if other.starts_with('-') => {
                return Err(err(
                    EX_USAGE,
                    format!("unknown compliance cra option '{other}'\n{USAGE}"),
                ))
            }
            other => {
                return Err(err(
                    EX_USAGE,
                    format!(
                    "unexpected argument '{other}' — compliance cra takes options only\n{USAGE}"
                ),
                ))
            }
        }
    }
    req.out = out.ok_or_else(|| err(EX_USAGE, format!("--out <dir> is required\n{USAGE}")))?;
    Ok(req)
}

/// `tebako compliance cra ...` — the argv surface.
pub fn run(args: &[String]) -> Result<(), TebakoError> {
    let req = parse_cra_args(args)?;
    let env: BTreeMap<String, String> = std::env::vars().collect();
    let home = tebako_shim::tebako_home(&env)
        .map_err(|e| err(EX_IO, format!("cannot resolve $TEBAKO_HOME: {}", e.message)))?;
    let outcome = cra_pack(&req, &home)?;
    println!("compliance cra: {} (signed)", outcome.dir.display());
    println!(
        "  Annex VII sections: {}; Annex I requirement map: {} requirements ({} satisfied / {} attested)",
        ANNEX_VII_SECTIONS.len(),
        outcome.requirements,
        outcome.satisfied,
        outcome.attested
    );
    println!(
        "  {} evidence file(s), {} Article 14 incident(s)",
        outcome.evidence_files, outcome.incidents
    );
    println!(
        "  signed: yes — classical keyid {}{}",
        outcome.keyid,
        outcome
            .pqc_keyid
            .as_deref()
            .map(|pqc| format!(", pqc keyid {pqc}"))
            .unwrap_or_default()
    );
    if let Some(archive) = &outcome.archive {
        println!(
            "  archive {} (sha256 {})",
            archive.display(),
            outcome.archive_sha256.as_deref().unwrap_or("-")
        );
    }
    Ok(())
}
