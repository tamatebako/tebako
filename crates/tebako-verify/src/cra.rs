//! `compliance verify` over a CRA technical-documentation pack (spec 45
//! §12): `cra-pack.json` + the six Annex VII sections + the machine
//! readable requirement → evidence map + the EU declaration of conformity
//! template + the CE-readiness checklist + the Article 14 timeline
//! artifacts (spec 45 §13) + the embedded compliance bundle + the
//! `signatures/` classical/PQC arms.
//!
//! Strictly offline: every claim is re-derived from the pack's own bytes.
//! The embedded compliance bundle is extracted and re-verified through
//! the ONE bundle verifier (`crate::compliance::verify_dir`), and every
//! requirement evidence row is re-hashed from the pack (a pack-relative
//! file) or from the extracted bundle (a bundle-relative file). Any
//! missing, tampered or inconsistent item fails by name.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use tebako_json::Value;

use crate::compliance::{
    collect_bundle_files, err, extract_archive, get_array, get_string, get_u64, is_sha256_hex,
    locate_bundle_root, obj, parse_arm_list, safe_rel_path, verify_dir, verify_signature_arms,
    ArmRef, VerifyReport, OPENVEX_CONTEXT,
};
use crate::error::{
    VerifyError, EX_EVIDENCE as EX_TEBAKO_COMPLIANCE, EX_IO as EX_TEBAKO_IO,
    EX_MANIFEST as EX_TEBAKO_MANIFEST, EX_SIGNATURE as EX_TEBAKO_SIGNATURE,
};
use crate::sig::{KeyringSource, SignatureVerifier};

/// The CRA technical-documentation pack schema version this verifier
/// speaks (`cra-pack.json`'s `cra_pack_schema`).
pub const CRA_PACK_SCHEMA_VERSION: u64 = 1;

/// The pack manifest file name.
pub const CRA_PACK_MANIFEST: &str = "cra-pack.json";

/// The regulation the requirement map is written against.
pub const CRA_REGULATION: &str = "Regulation (EU) 2024/2847 (Cyber Resilience Act), Annex I";

/// The six Annex VII technical-documentation sections every pack carries
/// (id, title). The writer and this verifier share the list.
pub const ANNEX_VII_SECTIONS: [(&str, &str); 6] = [
    (
        "product-description",
        "General description of the product and its intended purpose",
    ),
    (
        "design-and-development",
        "Design, development and production rationale, including security-by-design choices",
    ),
    (
        "vulnerability-handling",
        "Vulnerability-handling policy and procedures",
    ),
    ("sbom", "Software bill of materials"),
    ("support-period", "Support period statement"),
    ("conformity-assessment", "Conformity assessment record"),
];

/// The Annex I essential-requirement catalog: Part I point 1, Part I
/// point 2(a)–(m) and Part II points 1–8 of Regulation (EU) 2024/2847,
/// with tebako's stable ids and short labels. The authoritative text is
/// the Regulation; the ids are the machine-mapping vocabulary.
pub const ANNEX_I_REQUIREMENTS: [(&str, &str); 22] = [
    (
        "I.1",
        "Appropriate level of cybersecurity based on the risks",
    ),
    (
        "I.2.a",
        "Made available without known exploitable vulnerabilities",
    ),
    (
        "I.2.b",
        "Secure by default configuration, including the possibility to reset to the original state",
    ),
    (
        "I.2.c",
        "Vulnerabilities addressed through security updates (automatic where applicable, notification, opt-out)",
    ),
    (
        "I.2.d",
        "Protection from unauthorised access (authentication, identity and access management)",
    ),
    (
        "I.2.e",
        "Confidentiality of stored, transmitted or processed data (encryption)",
    ),
    (
        "I.2.f",
        "Integrity of stored, transmitted or processed data, commands, programs and configuration",
    ),
    ("I.2.g", "Data minimisation"),
    (
        "I.2.h",
        "Availability of essential and basic functions, including after an incident",
    ),
    (
        "I.2.i",
        "Minimise the negative impact on the availability of services provided by other devices or networks",
    ),
    (
        "I.2.j",
        "Limit attack surfaces, including external interfaces",
    ),
    (
        "I.2.k",
        "Reduce the impact of an incident (exploitation mitigation mechanisms and techniques)",
    ),
    (
        "I.2.l",
        "Security-related information by recording and monitoring relevant internal activity (with opt-out)",
    ),
    (
        "I.2.m",
        "Secure and easy permanent removal of data and settings",
    ),
    (
        "II.1",
        "Identify and document vulnerabilities and components; SBOM in a commonly used, machine-readable format",
    ),
    (
        "II.2",
        "Address and remediate vulnerabilities without delay, through security updates",
    ),
    ("II.3", "Effective and regular tests and reviews of product security"),
    (
        "II.4",
        "Share and publicly disclose information about fixed vulnerabilities",
    ),
    ("II.5", "Coordinated vulnerability disclosure policy"),
    (
        "II.6",
        "Facilitate the sharing of information about potential vulnerabilities; security contact address",
    ),
    ("II.7", "Secure distribution of updates"),
    (
        "II.8",
        "Disseminate security updates without delay, free of charge, with advisory messages",
    ),
];

/// The CE-readiness checklist item ids every pack carries.
pub const CE_READINESS_ITEMS: [(&str, &str); 10] = [
    (
        "annex-vii-sections",
        "Annex VII technical documentation sections present",
    ),
    (
        "requirement-evidence-map",
        "Every Annex I essential requirement mapped to verified evidence",
    ),
    (
        "sbom",
        "Machine-readable SBOM attached (Annex I Part II point 1)",
    ),
    (
        "vulnerability-handling-policy",
        "Vulnerability-handling policy pointer present",
    ),
    (
        "support-period-statement",
        "Support period statement present",
    ),
    (
        "conformity-assessment-route",
        "Conformity assessment route declared",
    ),
    (
        "eu-declaration-of-conformity",
        "EU declaration of conformity template filled from the product manifest",
    ),
    (
        "article-14-timeline",
        "No missed Article 14 reporting deadline",
    ),
    (
        "pack-signature",
        "Pack signed; every signature arm verified",
    ),
    (
        "ce-marking",
        "CE marking affixed and the EU declaration of conformity signed by the manufacturer",
    ),
];

/// The one checklist item the manufacturer completes outside the pack.
pub const CE_MANUFACTURER_ITEM: &str = "ce-marking";

/// The evidence roles a pack file may carry.
pub const CRA_EVIDENCE_ROLES: [&str; 8] = [
    "annex-vii",
    "requirement-map",
    "declaration",
    "ce-checklist",
    "article14",
    "bundle",
    "profile",
    "readme",
];

// ---------------------------------------------------------------------
// Shared document models (written by tebako-cli, read here)
// ---------------------------------------------------------------------

/// The product block of the requirement map / CE checklist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapProduct {
    pub name: String,
    pub version: String,
}

/// One evidence row of a requirement: a pack-relative `path` or a
/// bundle-relative `bundle_path`, with the sha256 of the bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_path: Option<String>,
    pub sha256: String,
    pub proves: String,
}

/// One Annex I requirement row of the map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequirementRow {
    pub id: String,
    pub annex: String,
    pub title: String,
    /// `satisfied` | `attested` | `not-applicable`
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default)]
    pub evidence: Vec<EvidenceRow>,
}

/// The requirement → evidence counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapSummary {
    pub requirements: u64,
    pub satisfied: u64,
    pub attested: u64,
    pub not_applicable: u64,
}

/// `requirement-map.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequirementMap {
    pub schema_version: u32,
    pub regulation: String,
    pub product: MapProduct,
    pub generated_at: String,
    pub summary: MapSummary,
    pub requirements: Vec<RequirementRow>,
}

/// One CE-readiness checklist row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CeItem {
    pub id: String,
    pub title: String,
    /// `pass` | `open` | `not-applicable`
    pub status: String,
    pub detail: String,
}

/// The CE-readiness counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CeSummary {
    pub total: u64,
    pub pass: u64,
    pub open: u64,
}

/// `ce-readiness.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CeReadiness {
    pub schema_version: u32,
    pub product: MapProduct,
    pub items: Vec<CeItem>,
    pub summary: CeSummary,
}

/// The CRA pack verify summary carried by [`VerifyReport`].
#[derive(Debug, Clone)]
pub struct CraPackSummary {
    pub sections: usize,
    pub requirements: usize,
    pub satisfied: usize,
    pub attested: usize,
    pub not_applicable: usize,
    pub ce_items: usize,
    pub ce_open: usize,
    pub incidents: usize,
    /// The Article 14 deadline rows across every incident's timeline
    /// (3 per incident) and how many of them are not `met` (still
    /// `pending`, `late` or `missed`) — the open-timeline count the
    /// policy gate's timeline requirements read (spec 53 §5).
    pub timeline_deadlines: usize,
    pub timeline_open: usize,
    pub bundle_subjects: usize,
    pub bundle_components: usize,
    pub bundle_signed: bool,
    pub bundle_signatures_verified: usize,
}

/// Is `root` the root of a CRA technical-documentation pack?
pub fn is_cra_pack(root: &Path) -> bool {
    root.join(CRA_PACK_MANIFEST).is_file()
}

// ---------------------------------------------------------------------
// Verification
// ---------------------------------------------------------------------

struct PackManifest {
    signed: bool,
    signer_keyid: Option<String>,
    signer_pqc_keyid: Option<String>,
    sections: Vec<(String, String, String, String)>,
    requirement_map_path: String,
    requirement_map_sha: String,
    requirement_map_counts: (u64, u64, u64, u64),
    declaration_path: String,
    declaration_sha: String,
    ce_path: String,
    ce_sha: String,
    ce_counts: (u64, u64, u64),
    timeline_path: String,
    csaf_path: String,
    vex_path: String,
    incidents: u64,
    bundle_path: String,
    bundle_sha: String,
    bundle_size: u64,
    product_name: String,
    product_version: String,
    manufacturer: String,
    evidence: Vec<EvidenceRef>,
    arms: Vec<ArmRef>,
}

struct EvidenceRef {
    path: String,
    role: String,
    sha256: String,
    size: u64,
}

fn parse_pack_manifest(doc: &Value) -> Result<PackManifest, VerifyError> {
    let ctx = CRA_PACK_MANIFEST;
    let code = EX_TEBAKO_MANIFEST;
    let schema = get_u64(doc, "cra_pack_schema", code, ctx)?;
    if schema != CRA_PACK_SCHEMA_VERSION {
        return Err(err(
            code,
            format!(
                "{ctx}: cra_pack_schema is {schema}; this tool speaks {CRA_PACK_SCHEMA_VERSION} — upgrade the tooling"
            ),
        ));
    }
    let signed = match doc.find("signed") {
        Some(Value::Bool(value)) => *value,
        _ => return Err(err(code, format!("{ctx}: signed must be a boolean"))),
    };
    let (signer_keyid, signer_pqc_keyid) = match doc.find("signer") {
        Some(Value::Null) | None => (None, None),
        Some(signer) => {
            let keyid = get_string(signer, "keyid", code, &format!("{ctx} signer"))?;
            let pqc = match signer.find("pqc_keyid") {
                Some(Value::Null) | None => None,
                Some(v) => Some(v.as_string().ok_or_else(|| {
                    err(
                        code,
                        format!("{ctx} signer: pqc_keyid must be a string or null"),
                    )
                })?),
            };
            (Some(keyid), pqc)
        }
    };
    let product = doc
        .find("product")
        .ok_or_else(|| err(code, format!("{ctx}: missing product object")))?;
    let product_name = get_string(product, "name", code, &format!("{ctx} product"))?;
    let product_version = get_string(product, "version", code, &format!("{ctx} product"))?;
    let manufacturer = get_string(product, "manufacturer", code, &format!("{ctx} product"))?;

    let mut sections = Vec::new();
    for (i, item) in get_array(doc, "sections", code, ctx)?.iter().enumerate() {
        let ictx = format!("{ctx} sections[{i}]");
        let id = get_string(item, "id", code, &ictx)?;
        let title = get_string(item, "title", code, &ictx)?;
        let path = get_string(item, "path", code, &ictx)?;
        let sha256 = get_string(item, "sha256", code, &ictx)?;
        if !safe_rel_path(&path) {
            return Err(err(
                code,
                format!("{ictx}: path '{path}' is not a safe relative path"),
            ));
        }
        if !is_sha256_hex(&sha256) {
            return Err(err(
                code,
                format!("{ictx}: sha256 '{sha256}' is not 64 hex characters"),
            ));
        }
        sections.push((id, title, path, sha256));
    }

    let rmap = doc
        .find("requirement_map")
        .ok_or_else(|| err(code, format!("{ctx}: missing requirement_map object")))?;
    let requirement_map_path = get_string(rmap, "path", code, &format!("{ctx} requirement_map"))?;
    let requirement_map_sha = get_string(rmap, "sha256", code, &format!("{ctx} requirement_map"))?;
    let requirement_map_counts = (
        get_u64(
            rmap,
            "requirements",
            code,
            &format!("{ctx} requirement_map"),
        )?,
        get_u64(rmap, "satisfied", code, &format!("{ctx} requirement_map"))?,
        get_u64(rmap, "attested", code, &format!("{ctx} requirement_map"))?,
        get_u64(
            rmap,
            "not_applicable",
            code,
            &format!("{ctx} requirement_map"),
        )?,
    );

    let declaration = doc
        .find("declaration")
        .ok_or_else(|| err(code, format!("{ctx}: missing declaration object")))?;
    let declaration_path = get_string(declaration, "path", code, &format!("{ctx} declaration"))?;
    let declaration_sha = get_string(declaration, "sha256", code, &format!("{ctx} declaration"))?;
    if !is_sha256_hex(&declaration_sha) {
        return Err(err(
            code,
            format!("{ctx} declaration: sha256 '{declaration_sha}' is not 64 hex characters"),
        ));
    }

    let ce = doc
        .find("ce_readiness")
        .ok_or_else(|| err(code, format!("{ctx}: missing ce_readiness object")))?;
    let ce_path = get_string(ce, "path", code, &format!("{ctx} ce_readiness"))?;
    let ce_sha = get_string(ce, "sha256", code, &format!("{ctx} ce_readiness"))?;
    if !is_sha256_hex(&ce_sha) {
        return Err(err(
            code,
            format!("{ctx} ce_readiness: sha256 '{ce_sha}' is not 64 hex characters"),
        ));
    }
    let ce_counts = (
        get_u64(ce, "items", code, &format!("{ctx} ce_readiness"))?,
        get_u64(ce, "pass", code, &format!("{ctx} ce_readiness"))?,
        get_u64(ce, "open", code, &format!("{ctx} ce_readiness"))?,
    );

    let article14 = doc
        .find("article14")
        .ok_or_else(|| err(code, format!("{ctx}: missing article14 object")))?;
    let a14ctx = format!("{ctx} article14");
    let timeline_path = get_string(article14, "timeline", code, &a14ctx)?;
    let csaf_path = get_string(article14, "csaf", code, &a14ctx)?;
    let vex_path = get_string(article14, "vex", code, &a14ctx)?;
    let incidents = get_u64(article14, "incidents", code, &a14ctx)?;

    let bundle = doc
        .find("bundle")
        .ok_or_else(|| err(code, format!("{ctx}: missing bundle object")))?;
    let bctx = format!("{ctx} bundle");
    let bundle_path = get_string(bundle, "path", code, &bctx)?;
    let bundle_sha = get_string(bundle, "sha256", code, &bctx)?;
    let bundle_size = get_u64(bundle, "size", code, &bctx)?;

    let mut evidence = Vec::new();
    for (i, item) in get_array(doc, "evidence", code, ctx)?.iter().enumerate() {
        let ictx = format!("{ctx} evidence[{i}]");
        let path = get_string(item, "path", code, &ictx)?;
        if !safe_rel_path(&path) || path == CRA_PACK_MANIFEST || path.starts_with("signatures/") {
            return Err(err(
                code,
                format!("{ictx}: path '{path}' is not a valid evidence path"),
            ));
        }
        let role = get_string(item, "role", code, &ictx)?;
        if !CRA_EVIDENCE_ROLES.contains(&role.as_str()) {
            return Err(err(code, format!("{ictx}: unknown evidence role '{role}'")));
        }
        let sha256 = get_string(item, "sha256", code, &ictx)?;
        if !is_sha256_hex(&sha256) {
            return Err(err(
                code,
                format!("{ictx}: sha256 '{sha256}' is not 64 hex characters"),
            ));
        }
        evidence.push(EvidenceRef {
            path,
            role,
            sha256,
            size: get_u64(item, "size", code, &ictx)?,
        });
    }
    if evidence.is_empty() {
        return Err(err(code, format!("{ctx}: evidence[] is empty")));
    }
    let signatures = doc
        .find("signatures")
        .ok_or_else(|| err(code, format!("{ctx}: missing signatures object")))?;
    let arms = parse_arm_list(
        signatures.find("arms").unwrap_or(&Value::Array(Vec::new())),
        code,
        &format!("{ctx} signatures.arms"),
    )?;
    Ok(PackManifest {
        signed,
        signer_keyid,
        signer_pqc_keyid,
        sections,
        requirement_map_path,
        requirement_map_sha,
        requirement_map_counts,
        declaration_path,
        declaration_sha,
        ce_path,
        ce_sha,
        ce_counts,
        timeline_path,
        csaf_path,
        vex_path,
        incidents,
        bundle_path,
        bundle_sha,
        bundle_size,
        product_name,
        product_version,
        manufacturer,
        evidence,
        arms,
    })
}

fn sha256_file(path: &Path) -> Result<String, VerifyError> {
    let bytes = std::fs::read(path).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot read '{}': {e}", path.display()),
        )
    })?;
    Ok(crate::evidence::sha256_hex(&bytes))
}

/// Verify a CRA technical-documentation pack directory (the shared
/// `compliance verify` rules, spec 45 §12.4).
pub fn verify_pack_root(
    root: &Path,
    keyring: &dyn KeyringSource,
    verifier: &dyn SignatureVerifier,
) -> Result<VerifyReport, VerifyError> {
    let manifest_path = root.join(CRA_PACK_MANIFEST);
    let manifest_text = std::fs::read_to_string(&manifest_path).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("{}: {e}", manifest_path.display()),
        )
    })?;
    let manifest_doc = tebako_json::parse(&manifest_text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("{CRA_PACK_MANIFEST}: cannot parse: {e}"),
        )
    })?;
    let manifest = parse_pack_manifest(&manifest_doc)?;

    if !manifest.signed {
        return Err(err(
            EX_TEBAKO_SIGNATURE,
            "cra-pack.json claims signed: false — a CRA technical-documentation pack is always signed",
        ));
    }

    let files = collect_bundle_files(root, EX_TEBAKO_COMPLIANCE)?;
    let file_set: BTreeSet<&str> = files.iter().map(String::as_str).collect();

    // -- evidence digests + required roles
    let mut evidence_by_path: BTreeMap<&str, &EvidenceRef> = BTreeMap::new();
    let mut roles: BTreeMap<&str, usize> = BTreeMap::new();
    for evidence in &manifest.evidence {
        if evidence_by_path.insert(&evidence.path, evidence).is_some() {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{CRA_PACK_MANIFEST}: duplicate evidence path '{}'",
                    evidence.path
                ),
            ));
        }
        *roles.entry(evidence.role.as_str()).or_insert(0) += 1;
        let path = root.join(&evidence.path);
        let bytes = std::fs::read(&path).map_err(|_| {
            err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "pack evidence file '{}' is missing from the pack",
                    evidence.path
                ),
            )
        })?;
        let actual = crate::evidence::sha256_hex(&bytes);
        if actual != evidence.sha256 {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "pack evidence file '{}' digest mismatch: cra-pack.json records {}, actual bytes are {actual}",
                    evidence.path, evidence.sha256
                ),
            ));
        }
        if bytes.len() as u64 != evidence.size {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "pack evidence file '{}' size mismatch: cra-pack.json records {}, actual size is {}",
                    evidence.path,
                    evidence.size,
                    bytes.len()
                ),
            ));
        }
    }
    let count_role = |role: &str| -> usize { *roles.get(role).unwrap_or(&0) };
    if count_role("article14") != 3 {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "pack carries {} 'article14' evidence file(s); the Article 14 record is timeline.yaml + csaf.json + vex.json",
                count_role("article14")
            ),
        ));
    }
    for (role, exactly_one) in [
        ("requirement-map", true),
        ("declaration", true),
        ("ce-checklist", true),
        ("bundle", true),
        ("readme", true),
        ("profile", false),
    ] {
        let count = count_role(role);
        if (exactly_one && count != 1) || (!exactly_one && count > 1) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!("pack carries {count} '{role}' evidence file(s)"),
            ));
        }
    }

    // -- Annex VII sections: the complete catalog, each digest bound to its evidence entry
    let mut recorded_sections: BTreeSet<&str> = BTreeSet::new();
    for (sid, _, _, _) in &manifest.sections {
        if !ANNEX_VII_SECTIONS.iter().any(|(id, _)| id == sid) {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!("{CRA_PACK_MANIFEST}: unknown annex-vii section id '{sid}'"),
            ));
        }
        if !recorded_sections.insert(sid.as_str()) {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!("{CRA_PACK_MANIFEST}: annex-vii section '{sid}' appears more than once"),
            ));
        }
    }
    for (id, title) in ANNEX_VII_SECTIONS {
        let Some((_, recorded_title, path, recorded_sha)) =
            manifest.sections.iter().find(|(sid, _, _, _)| sid == id)
        else {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!("annex-vii section '{id}' ({title}) is missing from the pack"),
            ));
        };
        if recorded_title.trim().is_empty() {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!("{CRA_PACK_MANIFEST}: annex-vii section '{id}' carries no title"),
            ));
        }
        let Some(evidence) = evidence_by_path.get(path.as_str()) else {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "annex-vii section '{id}' names '{}' which is not a pack evidence file",
                    path
                ),
            ));
        };
        if evidence.role != "annex-vii" {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "annex-vii section '{id}' names '{}' whose evidence role is '{}', not annex-vii",
                    path, evidence.role
                ),
            ));
        }
        if evidence.sha256 != *recorded_sha {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "annex-vii section '{id}': cra-pack.json records digest {recorded_sha} but the evidence entry for '{path}' records {}",
                    evidence.sha256
                ),
            ));
        }
        if !root.join(path).is_file() {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!("annex-vii section '{id}' file '{path}' is missing from the pack"),
            ));
        }
    }
    let section_paths: BTreeSet<&str> = manifest
        .sections
        .iter()
        .map(|(_, _, path, _)| path.as_str())
        .collect();
    for evidence in manifest.evidence.iter().filter(|e| e.role == "annex-vii") {
        if !section_paths.contains(evidence.path.as_str()) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "annex-vii evidence file '{}' is not covered by any section entry in cra-pack.json",
                    evidence.path
                ),
            ));
        }
    }

    // -- the embedded compliance bundle: extract + verify through the ONE bundle verifier
    let bundle_evidence = manifest
        .evidence
        .iter()
        .find(|e| e.role == "bundle")
        .ok_or_else(|| {
            err(
                EX_TEBAKO_COMPLIANCE,
                "pack carries no embedded compliance bundle",
            )
        })?;
    if bundle_evidence.path != manifest.bundle_path {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{CRA_PACK_MANIFEST}: bundle.path '{}' disagrees with the bundle evidence entry '{}'",
                manifest.bundle_path, bundle_evidence.path
            ),
        ));
    }
    if bundle_evidence.size != manifest.bundle_size {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{CRA_PACK_MANIFEST}: bundle.size {} disagrees with the bundle evidence entry size {}",
                manifest.bundle_size, bundle_evidence.size
            ),
        ));
    }
    if manifest.bundle_sha != bundle_evidence.sha256 {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{CRA_PACK_MANIFEST}: bundle.sha256 {} disagrees with the bundle evidence entry {}",
                manifest.bundle_sha, bundle_evidence.sha256
            ),
        ));
    }
    let temp = tempfile::Builder::new()
        .prefix("tebako-cra-verify-")
        .tempdir()
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot create a temp dir: {e}")))?;
    extract_archive(&root.join(&manifest.bundle_path), temp.path()).map_err(|e| {
        err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "embedded compliance bundle '{}' cannot be extracted: {}",
                manifest.bundle_path, e.message
            ),
        )
    })?;
    let bundle_root = locate_bundle_root(temp.path()).map_err(|e| {
        err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "embedded compliance bundle '{}' is malformed: {}",
                manifest.bundle_path, e.message
            ),
        )
    })?;
    if is_cra_pack(&bundle_root) {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "embedded artifact '{}' is itself a CRA pack; the embedded bundle must be a compliance bundle",
                manifest.bundle_path
            ),
        ));
    }
    let bundle_report = verify_dir(&bundle_root, keyring, verifier).map_err(|e| {
        err(
            e.code,
            format!(
                "embedded compliance bundle '{}': {}",
                manifest.bundle_path, e.message
            ),
        )
    })?;

    // -- the requirement → evidence map
    if !safe_rel_path(&manifest.requirement_map_path)
        || manifest.requirement_map_path != "requirement-map.yaml"
    {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{CRA_PACK_MANIFEST}: requirement_map.path '{}' must be requirement-map.yaml",
                manifest.requirement_map_path
            ),
        ));
    }
    let map_evidence = evidence_by_path
        .get(manifest.requirement_map_path.as_str())
        .ok_or_else(|| {
            err(
                EX_TEBAKO_COMPLIANCE,
                "requirement-map.yaml is not a pack evidence file",
            )
        })?;
    if map_evidence.sha256 != manifest.requirement_map_sha {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{CRA_PACK_MANIFEST}: requirement_map.sha256 disagrees with the requirement-map evidence entry"
            ),
        ));
    }
    let map_text = std::fs::read_to_string(root.join(&manifest.requirement_map_path))
        .map_err(|e| err(EX_TEBAKO_COMPLIANCE, format!("requirement-map.yaml: {e}")))?;
    let requirement_map: RequirementMap = serde_norway::from_str(&map_text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("requirement-map.yaml: cannot parse: {e}"),
        )
    })?;
    if requirement_map.schema_version != 1 {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "requirement-map.yaml: schema_version is {}; this tool speaks 1",
                requirement_map.schema_version
            ),
        ));
    }
    if requirement_map.product.name != manifest.product_name
        || requirement_map.product.version != manifest.product_version
    {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "requirement-map.yaml names product {} {} but cra-pack.json names {} {}",
                requirement_map.product.name,
                requirement_map.product.version,
                manifest.product_name,
                manifest.product_version
            ),
        ));
    }
    let catalog: BTreeMap<&str, &str> = ANNEX_I_REQUIREMENTS.iter().copied().collect();
    let mut seen_ids: BTreeSet<&str> = BTreeSet::new();
    let mut satisfied = 0u64;
    let mut attested = 0u64;
    let mut not_applicable = 0u64;
    for row in &requirement_map.requirements {
        let Some(expected_title) = catalog.get(row.id.as_str()) else {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "requirement-map.yaml: unknown Annex I requirement id '{}'",
                    row.id
                ),
            ));
        };
        if !seen_ids.insert(row.id.as_str()) {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "requirement-map.yaml: requirement '{}' is mapped more than once",
                    row.id
                ),
            ));
        }
        if row.title != *expected_title {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "requirement-map.yaml: requirement '{}' title differs from the Annex I catalog ('{}')",
                    row.id, expected_title
                ),
            ));
        }
        let expected_annex = if row.id.starts_with("II.") { "II" } else { "I" };
        if row.annex != expected_annex {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "requirement-map.yaml: requirement '{}' declares annex '{}' but belongs to Part {}",
                    row.id, row.annex, expected_annex
                ),
            ));
        }
        match row.status.as_str() {
            "satisfied" | "attested" => {
                if row.evidence.is_empty() {
                    return Err(err(
                        EX_TEBAKO_COMPLIANCE,
                        format!(
                            "requirement {} is {} but names no evidence — every mapped requirement resolves to an existing verified artifact",
                            row.id, row.status
                        ),
                    ));
                }
                if row.status == "satisfied" {
                    satisfied += 1;
                } else {
                    attested += 1;
                }
            }
            "not-applicable" => {
                if !row.evidence.is_empty() {
                    return Err(err(
                        EX_TEBAKO_COMPLIANCE,
                        format!(
                            "requirement {} is not-applicable but names evidence",
                            row.id
                        ),
                    ));
                }
                if row.note.as_deref().map(str::trim).unwrap_or("").is_empty() {
                    return Err(err(
                        EX_TEBAKO_COMPLIANCE,
                        format!(
                            "requirement {} is not-applicable without a note explaining why",
                            row.id
                        ),
                    ));
                }
                not_applicable += 1;
            }
            other => {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "requirement-map.yaml: requirement '{}' has unknown status '{}' (expected satisfied, attested or not-applicable)",
                        row.id, other
                    ),
                ));
            }
        }
        for (i, ev) in row.evidence.iter().enumerate() {
            if ev.proves.trim().is_empty() {
                return Err(err(
                    EX_TEBAKO_COMPLIANCE,
                    format!(
                        "requirement {} evidence[{i}] carries no 'proves' statement",
                        row.id
                    ),
                ));
            }
            if !is_sha256_hex(&ev.sha256) {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "requirement {} evidence[{i}]: sha256 '{}' is not 64 hex characters",
                        row.id, ev.sha256
                    ),
                ));
            }
            match (&ev.path, &ev.bundle_path) {
                (Some(path), None) => {
                    if !safe_rel_path(path) {
                        return Err(err(
                            EX_TEBAKO_MANIFEST,
                            format!(
                                "requirement {} evidence[{i}]: path '{}' is not a safe relative path",
                                row.id, path
                            ),
                        ));
                    }
                    let Some(entry) = evidence_by_path.get(path.as_str()) else {
                        return Err(err(
                            EX_TEBAKO_COMPLIANCE,
                            format!(
                                "requirement {} evidence '{}' is not a pack evidence file — the map names an artifact the pack does not carry",
                                row.id, path
                            ),
                        ));
                    };
                    if entry.sha256 != ev.sha256 {
                        return Err(err(
                            EX_TEBAKO_COMPLIANCE,
                            format!(
                                "requirement {} evidence '{}' digest {} disagrees with the pack evidence digest {}",
                                row.id, path, ev.sha256, entry.sha256
                            ),
                        ));
                    }
                }
                (None, Some(bundle_path)) => {
                    if !safe_rel_path(bundle_path) {
                        return Err(err(
                            EX_TEBAKO_MANIFEST,
                            format!(
                                "requirement {} evidence[{i}]: bundle_path '{}' is not a safe relative path",
                                row.id, bundle_path
                            ),
                        ));
                    }
                    let path = bundle_root.join(bundle_path);
                    if !path.is_file() {
                        return Err(err(
                            EX_TEBAKO_COMPLIANCE,
                            format!(
                                "requirement {} evidence '{}' is missing from the embedded compliance bundle",
                                row.id, bundle_path
                            ),
                        ));
                    }
                    let actual = sha256_file(&path)?;
                    if actual != ev.sha256 {
                        return Err(err(
                            EX_TEBAKO_COMPLIANCE,
                            format!(
                                "requirement {} evidence '{}' digest mismatch: requirement-map.yaml records {}, the embedded bundle file is {actual}",
                                row.id, bundle_path, ev.sha256
                            ),
                        ));
                    }
                }
                _ => {
                    return Err(err(
                        EX_TEBAKO_MANIFEST,
                        format!(
                            "requirement {} evidence[{i}] must carry exactly one of path (pack file) or bundle_path (embedded bundle file)",
                            row.id
                        ),
                    ));
                }
            }
        }
    }
    for (id, title) in ANNEX_I_REQUIREMENTS {
        if !seen_ids.contains(id) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "requirement-map.yaml: Annex I requirement '{id}' ({title}) is not mapped to any evidence"
                ),
            ));
        }
    }
    let summary = &requirement_map.summary;
    if summary.requirements != requirement_map.requirements.len() as u64
        || summary.satisfied != satisfied
        || summary.attested != attested
        || summary.not_applicable != not_applicable
    {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "requirement-map.yaml summary ({} requirements: {} satisfied / {} attested / {} not_applicable) disagrees with the requirement rows ({} / {satisfied} / {attested} / {not_applicable})",
                summary.requirements,
                summary.satisfied,
                summary.attested,
                summary.not_applicable,
                requirement_map.requirements.len()
            ),
        ));
    }
    if manifest.requirement_map_counts
        != (
            summary.requirements,
            summary.satisfied,
            summary.attested,
            summary.not_applicable,
        )
    {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "{CRA_PACK_MANIFEST}: requirement_map counts ({}/{}/{}/{}) disagree with requirement-map.yaml ({} requirements: {}/{}/{})",
                manifest.requirement_map_counts.0,
                manifest.requirement_map_counts.1,
                manifest.requirement_map_counts.2,
                manifest.requirement_map_counts.3,
                summary.requirements,
                summary.satisfied,
                summary.attested,
                summary.not_applicable
            ),
        ));
    }

    // -- the EU declaration of conformity template (identity agreement)
    let declaration_evidence = evidence_by_path
        .get(manifest.declaration_path.as_str())
        .ok_or_else(|| {
            err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "EU declaration of conformity '{}' is not a pack evidence file",
                    manifest.declaration_path
                ),
            )
        })?;
    if declaration_evidence.role != "declaration" {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "declaration '{}' evidence role is '{}', not declaration",
                manifest.declaration_path, declaration_evidence.role
            ),
        ));
    }
    if declaration_evidence.sha256 != manifest.declaration_sha {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{CRA_PACK_MANIFEST}: declaration.sha256 disagrees with the declaration evidence entry"
            ),
        ));
    }
    let declaration_text =
        std::fs::read_to_string(root.join(&manifest.declaration_path)).map_err(|e| {
            err(
                EX_TEBAKO_COMPLIANCE,
                format!("{}: {e}", manifest.declaration_path),
            )
        })?;
    for (what, needle) in [
        ("product name", manifest.product_name.as_str()),
        ("product version", manifest.product_version.as_str()),
        ("manufacturer", manifest.manufacturer.as_str()),
    ] {
        if !declaration_text.contains(needle) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "{} does not name the {what} '{needle}' recorded in cra-pack.json",
                    manifest.declaration_path
                ),
            ));
        }
    }

    // -- the CE-readiness checklist
    let ce_evidence = evidence_by_path
        .get(manifest.ce_path.as_str())
        .ok_or_else(|| {
            err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "CE-readiness checklist '{}' is not a pack evidence file",
                    manifest.ce_path
                ),
            )
        })?;
    if ce_evidence.role != "ce-checklist" {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "CE-readiness checklist '{}' evidence role is '{}', not ce-checklist",
                manifest.ce_path, ce_evidence.role
            ),
        ));
    }
    if ce_evidence.sha256 != manifest.ce_sha {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!("{CRA_PACK_MANIFEST}: ce_readiness.sha256 disagrees with the ce-checklist evidence entry"),
        ));
    }
    let ce_text = std::fs::read_to_string(root.join(&manifest.ce_path))
        .map_err(|e| err(EX_TEBAKO_COMPLIANCE, format!("{}: {e}", manifest.ce_path)))?;
    let ce: CeReadiness = serde_norway::from_str(&ce_text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("{}: cannot parse: {e}", manifest.ce_path),
        )
    })?;
    if ce.schema_version != 1 {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{}: schema_version is {}; this tool speaks 1",
                manifest.ce_path, ce.schema_version
            ),
        ));
    }
    if ce.product.name != manifest.product_name || ce.product.version != manifest.product_version {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "{} names product {} {} but cra-pack.json names {} {}",
                manifest.ce_path,
                ce.product.name,
                ce.product.version,
                manifest.product_name,
                manifest.product_version
            ),
        ));
    }
    let ce_catalog: BTreeMap<&str, &str> = CE_READINESS_ITEMS
        .iter()
        .map(|(id, title)| (*id, *title))
        .chain(std::iter::once((CE_MANUFACTURER_ITEM, "")))
        .collect();
    let mut ce_ids: BTreeSet<&str> = BTreeSet::new();
    let mut ce_pass = 0u64;
    let mut ce_open = 0u64;
    for item in &ce.items {
        if !ce_catalog.contains_key(item.id.as_str()) {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!("{}: unknown checklist item '{}'", manifest.ce_path, item.id),
            ));
        }
        if !ce_ids.insert(item.id.as_str()) {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{}: checklist item '{}' appears twice",
                    manifest.ce_path, item.id
                ),
            ));
        }
        if item.detail.trim().is_empty() {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "{}: checklist item '{}' carries no detail",
                    manifest.ce_path, item.id
                ),
            ));
        }
        match item.status.as_str() {
            "pass" => ce_pass += 1,
            "open" => {
                if item.id != CE_MANUFACTURER_ITEM {
                    return Err(err(
                        EX_TEBAKO_COMPLIANCE,
                        format!(
                            "CE-readiness item '{}' is open — the mechanical preconditions are not met: {}",
                            item.id, item.detail
                        ),
                    ));
                }
                ce_open += 1;
            }
            other => {
                return Err(err(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "{}: checklist item '{}' has unknown status '{}' (expected pass or open)",
                        manifest.ce_path, item.id, other
                    ),
                ));
            }
        }
    }
    for (id, title) in CE_READINESS_ITEMS
        .iter()
        .copied()
        .chain(std::iter::once((CE_MANUFACTURER_ITEM, "")))
    {
        if !ce_ids.contains(id) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "{}: checklist item '{id}' ({title}) is missing",
                    manifest.ce_path
                ),
            ));
        }
    }
    if ce.summary.total != ce.items.len() as u64
        || ce.summary.pass != ce_pass
        || ce.summary.open != ce_open
    {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "{} summary ({} total, {} pass, {} open) disagrees with the checklist rows ({} / {ce_pass} / {ce_open})",
                manifest.ce_path,
                ce.summary.total,
                ce.summary.pass,
                ce.summary.open,
                ce.items.len()
            ),
        ));
    }
    if manifest.ce_counts != (ce.summary.total, ce.summary.pass, ce.summary.open) {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "{CRA_PACK_MANIFEST}: ce_readiness counts ({}/{}/{}) disagree with {}",
                manifest.ce_counts.0, manifest.ce_counts.1, manifest.ce_counts.2, manifest.ce_path
            ),
        ));
    }

    // -- the Article 14 timeline artifacts
    let timeline_evidence = evidence_by_path
        .get(manifest.timeline_path.as_str())
        .ok_or_else(|| {
            err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "Article 14 timeline '{}' is not a pack evidence file",
                    manifest.timeline_path
                ),
            )
        })?;
    if timeline_evidence.role != "article14" {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "Article 14 artifact '{}' evidence role is '{}', not article14",
                manifest.timeline_path, timeline_evidence.role
            ),
        ));
    }
    for path in [&manifest.csaf_path, &manifest.vex_path] {
        let Some(entry) = evidence_by_path.get(path.as_str()) else {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!("Article 14 artifact '{path}' is not a pack evidence file"),
            ));
        };
        if entry.role != "article14" {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "Article 14 artifact '{path}' evidence role is '{}', not article14",
                    entry.role
                ),
            ));
        }
    }
    let timeline_text =
        std::fs::read_to_string(root.join(&manifest.timeline_path)).map_err(|e| {
            err(
                EX_TEBAKO_COMPLIANCE,
                format!("{}: {e}", manifest.timeline_path),
            )
        })?;
    let timeline: tebako_advisory::TimelineDocument = serde_norway::from_str(&timeline_text)
        .map_err(|e| {
            err(
                EX_TEBAKO_MANIFEST,
                format!("{}: cannot parse: {e}", manifest.timeline_path),
            )
        })?;
    tebako_advisory::recheck_timeline(&timeline).map_err(|e| {
        err(
            EX_TEBAKO_COMPLIANCE,
            format!("{}: {e}", manifest.timeline_path),
        )
    })?;
    let findings = tebako_advisory::timeline_findings(&timeline);
    if let Some(finding) = findings.first() {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!("{}: {finding}", manifest.timeline_path),
        ));
    }
    if timeline.incidents.len() as u64 != manifest.incidents {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "{CRA_PACK_MANIFEST}: article14.incidents is {} but {} records {} incident(s)",
                manifest.incidents,
                manifest.timeline_path,
                timeline.incidents.len()
            ),
        ));
    }
    // CSAF 2.0 document
    let csaf_text = std::fs::read_to_string(root.join(&manifest.csaf_path))
        .map_err(|e| err(EX_TEBAKO_COMPLIANCE, format!("{}: {e}", manifest.csaf_path)))?;
    let csaf = tebako_json::parse(&csaf_text)
        .map_err(|e| err(EX_TEBAKO_COMPLIANCE, format!("{}: {e}", manifest.csaf_path)))?;
    let csaf_doc = csaf.find("document").ok_or_else(|| {
        err(
            EX_TEBAKO_COMPLIANCE,
            format!("{}: missing document object", manifest.csaf_path),
        )
    })?;
    let csaf_version = get_string(
        csaf_doc,
        "csaf_version",
        EX_TEBAKO_COMPLIANCE,
        &manifest.csaf_path,
    )?;
    if csaf_version != "2.0" {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "{}: document.csaf_version is '{csaf_version}', expected '2.0'",
                manifest.csaf_path
            ),
        ));
    }
    let category = get_string(
        csaf_doc,
        "category",
        EX_TEBAKO_COMPLIANCE,
        &manifest.csaf_path,
    )?;
    if !matches!(
        category.as_str(),
        "csaf_security_advisory" | "csaf_security_incident_response" | "csaf_vex"
    ) {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "{}: document.category '{category}' is not a CSAF 2.0 advisory category",
                manifest.csaf_path
            ),
        ));
    }
    for field in ["title", "publisher"] {
        csaf_doc.find(field).ok_or_else(|| {
            err(
                EX_TEBAKO_COMPLIANCE,
                format!("{}: document.{field} is missing", manifest.csaf_path),
            )
        })?;
    }
    let tracking = csaf_doc.find("tracking").ok_or_else(|| {
        err(
            EX_TEBAKO_COMPLIANCE,
            format!("{}: document.tracking is missing", manifest.csaf_path),
        )
    })?;
    for field in ["id", "current_release_date", "status", "version"] {
        get_string(tracking, field, EX_TEBAKO_COMPLIANCE, &manifest.csaf_path)?;
    }
    if csaf.find("product_tree").is_none() {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!("{}: product_tree is missing", manifest.csaf_path),
        ));
    }
    let csaf_vulns = match csaf.find("vulnerabilities") {
        None => 0,
        Some(Value::Array(items)) => items.len(),
        Some(_) => {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!("{}: vulnerabilities must be an array", manifest.csaf_path),
            ))
        }
    };
    if csaf_vulns != timeline.incidents.len() {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "{}: {} vulnerability record(s) but {} carries {} incident(s)",
                manifest.csaf_path,
                csaf_vulns,
                manifest.timeline_path,
                timeline.incidents.len()
            ),
        ));
    }
    // OpenVEX document
    let vex_text = std::fs::read_to_string(root.join(&manifest.vex_path))
        .map_err(|e| err(EX_TEBAKO_COMPLIANCE, format!("{}: {e}", manifest.vex_path)))?;
    let vex = tebako_json::parse(&vex_text)
        .map_err(|e| err(EX_TEBAKO_COMPLIANCE, format!("{}: {e}", manifest.vex_path)))?;
    let context = get_string(&vex, "@context", EX_TEBAKO_COMPLIANCE, &manifest.vex_path)?;
    if context != OPENVEX_CONTEXT {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "{}: @context is '{context}', expected '{OPENVEX_CONTEXT}'",
                manifest.vex_path
            ),
        ));
    }
    let vex_version = get_u64(&vex, "version", EX_TEBAKO_COMPLIANCE, &manifest.vex_path)?;
    if vex_version != 1 {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "{}: version is {vex_version}, this verifier speaks 1",
                manifest.vex_path
            ),
        ));
    }
    for field in ["@id", "author", "timestamp", "tooling"] {
        get_string(&vex, field, EX_TEBAKO_COMPLIANCE, &manifest.vex_path)?;
    }
    let statements = match vex.find("statements") {
        Some(Value::Array(items)) => items,
        _ => {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!("{}: statements must be an array", manifest.vex_path),
            ))
        }
    };
    let mut expected_vex: BTreeSet<(String, String)> = BTreeSet::new();
    for incident in &timeline.incidents {
        let Some(cve) = &incident.cve else { continue };
        for product in &incident.affected_products {
            expected_vex.insert((cve.clone(), tebako_advisory::incident::product_id(product)));
        }
    }
    let mut seen_vex: BTreeSet<(String, String)> = BTreeSet::new();
    for (i, statement) in statements.iter().enumerate() {
        let ictx = format!("{} statements[{i}]", manifest.vex_path);
        let vulnerability = statement.find("vulnerability").ok_or_else(|| {
            err(
                EX_TEBAKO_COMPLIANCE,
                format!("{ictx}: missing vulnerability"),
            )
        })?;
        let name = get_string(vulnerability, "name", EX_TEBAKO_COMPLIANCE, &ictx)?;
        let products = match statement.find("products") {
            Some(Value::Array(items)) if !items.is_empty() => items,
            _ => {
                return Err(err(
                    EX_TEBAKO_COMPLIANCE,
                    format!("{ictx}: products[] must be a non-empty array"),
                ))
            }
        };
        for product in products {
            let id = get_string(product, "@id", EX_TEBAKO_COMPLIANCE, &ictx)?;
            let key = (name.clone(), id);
            if !expected_vex.contains(&key) {
                return Err(err(
                    EX_TEBAKO_COMPLIANCE,
                    format!(
                        "{ictx}: VEX statement {name} / {key_id} is not derived from an Article 14 incident record",
                        key_id = key.1
                    ),
                ));
            }
            if !seen_vex.insert(key) {
                return Err(err(
                    EX_TEBAKO_COMPLIANCE,
                    format!("{ictx}: duplicate VEX statement for '{name}'"),
                ));
            }
        }
        let status = get_string(statement, "status", EX_TEBAKO_COMPLIANCE, &ictx)?;
        if status != "affected" {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!("{ictx}: status '{status}' is not 'affected' (an Article 14 incident is a known-affected record)"),
            ));
        }
        get_string(statement, "action_statement", EX_TEBAKO_COMPLIANCE, &ictx)?;
    }
    if seen_vex != expected_vex {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "{} carries {} statement(s) but the Article 14 records derive {} — the VEX is not the mechanical derivation",
                manifest.vex_path,
                seen_vex.len(),
                expected_vex.len()
            ),
        ));
    }

    // -- signatures: allowed files, the signed claim, both arms
    let mut allowed: BTreeSet<&str> = BTreeSet::new();
    allowed.insert(CRA_PACK_MANIFEST);
    for evidence in &manifest.evidence {
        allowed.insert(evidence.path.as_str());
    }
    for arm in &manifest.arms {
        allowed.insert(arm.path.as_str());
    }
    let mut required: Vec<String> = vec![CRA_PACK_MANIFEST.to_string()];
    required.extend(manifest.evidence.iter().map(|e| e.path.clone()));
    let signatures_verified = verify_signature_arms(
        root,
        &file_set,
        manifest.signed,
        manifest.signer_keyid.as_deref(),
        manifest.signer_pqc_keyid.as_deref(),
        &manifest.arms,
        &required,
        CRA_PACK_MANIFEST,
        keyring,
        verifier,
    )?;
    for file in &files {
        if !allowed.contains(file.as_str()) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!("unexpected file '{file}' in the CRA pack"),
            ));
        }
    }

    Ok(VerifyReport {
        root: root.to_path_buf(),
        evidence_files: manifest.evidence.len(),
        subjects: bundle_report.subjects,
        components: bundle_report.components,
        sidecars: bundle_report.sidecars,
        signatures_verified,
        signed: manifest.signed,
        vex_statements: bundle_report.vex_statements,
        affected: bundle_report.affected,
        not_affected: bundle_report.not_affected,
        under_investigation: bundle_report.under_investigation,
        provenance_source: bundle_report.provenance_source,
        advisories: bundle_report.advisories,
        cbom: bundle_report.cbom,
        sbom: bundle_report.sbom,
        sbom_aggregate: bundle_report.sbom_aggregate.clone(),
        sbom_layers: bundle_report.sbom_layers.clone(),
        csaf: bundle_report.csaf,
        reproducibility: bundle_report.reproducibility,
        generated_at: bundle_report.generated_at.clone(),
        manifest_sha256: bundle_report.manifest_sha256.clone(),
        subject_identities: bundle_report.subject_identities.clone(),
        cra_pack: Some(CraPackSummary {
            sections: manifest.sections.len(),
            requirements: requirement_map.requirements.len(),
            satisfied: satisfied as usize,
            attested: attested as usize,
            not_applicable: not_applicable as usize,
            ce_items: ce.items.len(),
            ce_open: ce_open as usize,
            incidents: timeline.incidents.len(),
            timeline_deadlines: timeline
                .incidents
                .iter()
                .map(|incident| incident.deadlines.len())
                .sum(),
            timeline_open: timeline
                .incidents
                .iter()
                .flat_map(|incident| incident.deadlines.iter())
                .filter(|row| row.status != "met")
                .count(),
            bundle_subjects: bundle_report.subjects,
            bundle_components: bundle_report.components,
            bundle_signed: bundle_report.signed,
            bundle_signatures_verified: bundle_report.signatures_verified,
        }),
    })
}

/// The JSON object a verify report adds for a CRA pack (the
/// `tebako-verify compliance --json` / `--json` machine contract).
pub fn summary_json(summary: &CraPackSummary) -> Value {
    obj(vec![
        ("sections", crate::compliance::jnum(summary.sections as u64)),
        (
            "requirements",
            crate::compliance::jnum(summary.requirements as u64),
        ),
        (
            "satisfied",
            crate::compliance::jnum(summary.satisfied as u64),
        ),
        ("attested", crate::compliance::jnum(summary.attested as u64)),
        (
            "not_applicable",
            crate::compliance::jnum(summary.not_applicable as u64),
        ),
        ("ce_items", crate::compliance::jnum(summary.ce_items as u64)),
        ("ce_open", crate::compliance::jnum(summary.ce_open as u64)),
        (
            "incidents",
            crate::compliance::jnum(summary.incidents as u64),
        ),
        (
            "timeline_deadlines",
            crate::compliance::jnum(summary.timeline_deadlines as u64),
        ),
        (
            "timeline_open",
            crate::compliance::jnum(summary.timeline_open as u64),
        ),
        (
            "bundle_subjects",
            crate::compliance::jnum(summary.bundle_subjects as u64),
        ),
        (
            "bundle_components",
            crate::compliance::jnum(summary.bundle_components as u64),
        ),
        ("bundle_signed", Value::Bool(summary.bundle_signed)),
        (
            "bundle_signatures_verified",
            crate::compliance::jnum(summary.bundle_signatures_verified as u64),
        ),
    ])
}
