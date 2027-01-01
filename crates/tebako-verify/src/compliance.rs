//! `compliance verify` — the offline verifier of the spec 45 compliance
//! bundle (`compliance.json` + CycloneDX 1.6 SBOMs + in-toto/SLSA
//! provenance + advisory snapshot + OpenVEX + optional reproducibility
//! verdict + `signatures/` classical/PQC arms).
//!
//! Shared by `tebako compliance verify` (tebako-cli, librnp engine) and
//! the standalone size-gated `tebako-verify compliance` (pure-Rust
//! engine): the manifest shape, digest/sidecar/provenance/VEX rules and
//! the signature-arm requirements live HERE once (spec 14: no duplicated
//! verification rules).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use tebako_advisory::{AdvisoryEntry, AdvisoryStatus, Ledger};
use tebako_json::Value;

use crate::error::{
    VerifyError, EX_EVIDENCE as EX_TEBAKO_COMPLIANCE, EX_IO as EX_TEBAKO_IO,
    EX_MANIFEST as EX_TEBAKO_MANIFEST, EX_SIGNATURE as EX_TEBAKO_SIGNATURE,
};
use crate::sig::{KeyringSource, SigVerdict, SignatureVerifier};

/// The compliance bundle schema version this verifier speaks.
pub const SCHEMA_VERSION: u64 = 1;

/// The in-toto Statement v1 `_type` of a provenance attestation (the
/// statement grammar's one owner is [`crate::provenance`]).
pub use crate::provenance::PREDICATE_TYPE as PROVENANCE_PREDICATE_TYPE;
pub use crate::provenance::STATEMENT_TYPE as PROVENANCE_STATEMENT_TYPE;

pub const OPENVEX_CONTEXT: &str = "https://openvex.dev/ns/v0.2.0";

pub const JUSTIFICATIONS: [&str; 5] = [
    "component_not_present",
    "vulnerable_code_not_present",
    "vulnerable_code_not_in_execute_path",
    "vulnerable_code_cannot_be_controlled_by_adversary",
    "inline_mitigations_already_exist",
];

pub fn err(code: i32, message: impl Into<String>) -> VerifyError {
    VerifyError::new(message.into(), code)
}

// ---------------------------------------------------------------------
// JSON helpers (tebako-json, the house document owner)
// ---------------------------------------------------------------------

pub fn s(value: &str) -> Value {
    Value::String(value.to_string())
}

pub fn jnum(n: u64) -> Value {
    Value::Number(n.to_string())
}

pub fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(
        pairs
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

pub fn get_string(v: &Value, key: &str, code: i32, ctx: &str) -> Result<String, VerifyError> {
    v.find(key)
        .and_then(Value::as_string)
        .ok_or_else(|| err(code, format!("{ctx}: missing string field '{key}'")))
}

pub fn get_array<'a>(
    v: &'a Value,
    key: &str,
    code: i32,
    ctx: &str,
) -> Result<&'a Vec<Value>, VerifyError> {
    match v.find(key) {
        Some(Value::Array(items)) => Ok(items),
        _ => Err(err(code, format!("{ctx}: missing array field '{key}'"))),
    }
}

pub fn get_bool(v: &Value, key: &str, code: i32, ctx: &str) -> Result<bool, VerifyError> {
    match v.find(key) {
        Some(Value::Bool(b)) => Ok(*b),
        _ => Err(err(code, format!("{ctx}: missing boolean field '{key}'"))),
    }
}

pub fn get_u64(v: &Value, key: &str, code: i32, ctx: &str) -> Result<u64, VerifyError> {
    v.find(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| err(code, format!("{ctx}: missing integer field '{key}'")))
}

pub fn write_json(path: &Path, value: &Value) -> Result<(), VerifyError> {
    let mut text = tebako_json::to_string(value);
    text.push('\n');
    write_bytes(path, text.as_bytes())
}

pub fn write_bytes(path: &Path, bytes: &[u8]) -> Result<(), VerifyError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot create {}: {e}", parent.display()),
            )
        })?;
    }
    std::fs::write(path, bytes).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot write {}: {e}", path.display()),
        )
    })
}

pub fn read_text(path: &Path) -> Result<String, VerifyError> {
    std::fs::read_to_string(path)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot read {}: {e}", path.display())))
}

pub fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn safe_rel_path(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('/')
        && !value.contains('\\')
        && value
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

/// A bare file name (no directory component): the release-asset lane's
/// subject file names come from SBOM `metadata.component.name` and must
/// name the released asset file alone.
pub fn safe_basename(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && !value.contains('/')
        && !value.contains('\\')
}

// ---------------------------------------------------------------------
// SBOM parsing + the component inventory
// ---------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct SbomSubject {
    pub name: String,
    pub version: String,
    pub purl: String,
    pub sha256: String,
    pub kind: Option<String>,
    pub triplet: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SbomComponent {
    pub name: String,
    pub version: String,
    pub purl: String,
}

/// Parse an emitted CycloneDX 1.6 document: its metadata subject and the
/// full component list. The inventory is the VEX derivation's ground
/// truth — a VEX statement may only name a component that appears here.
pub fn parse_sbom_doc(
    doc: &Value,
    code: i32,
    ctx: &str,
) -> Result<(SbomSubject, Vec<SbomComponent>), VerifyError> {
    parse_sbom_doc_impl(doc, code, ctx, false)
}

/// Parse an emitted CycloneDX 1.6 document admitting an empty component
/// list — the advisory bundle's installed-set inventory shares the
/// compliance bundle's parser (spec 50 §4).
pub fn parse_sbom_doc_inventory(
    doc: &Value,
    code: i32,
    ctx: &str,
) -> Result<(SbomSubject, Vec<SbomComponent>), VerifyError> {
    parse_sbom_doc_impl(doc, code, ctx, true)
}

fn parse_sbom_doc_impl(
    doc: &Value,
    code: i32,
    ctx: &str,
    allow_empty_components: bool,
) -> Result<(SbomSubject, Vec<SbomComponent>), VerifyError> {
    let bom_format = get_string(doc, "bomFormat", code, ctx)?;
    if bom_format != "CycloneDX" {
        return Err(err(
            code,
            format!("{ctx}: bomFormat is '{bom_format}', expected 'CycloneDX'"),
        ));
    }
    let spec_version = get_string(doc, "specVersion", code, ctx)?;
    if spec_version != "1.6" {
        return Err(err(
            code,
            format!("{ctx}: specVersion is '{spec_version}', expected '1.6'"),
        ));
    }
    let metadata = doc
        .find("metadata")
        .ok_or_else(|| err(code, format!("{ctx}: missing metadata object")))?;
    let subject_component = metadata
        .find("component")
        .ok_or_else(|| err(code, format!("{ctx}: missing metadata.component")))?;
    let name = get_string(subject_component, "name", code, ctx)?;
    let version = get_string(subject_component, "version", code, ctx)?;
    let purl = get_string(subject_component, "purl", code, ctx)?;
    let hashes = get_array(subject_component, "hashes", code, ctx)?;
    let sha256 = hashes
        .iter()
        .find(|h| h.find("alg").and_then(Value::as_string).as_deref() == Some("SHA-256"))
        .and_then(|h| h.find("content").and_then(Value::as_string))
        .ok_or_else(|| {
            err(
                code,
                format!("{ctx}: metadata.component carries no SHA-256 hash"),
            )
        })?;
    let mut kind = None;
    let mut triplet = None;
    if let Some(Value::Array(properties)) = subject_component.find("properties") {
        for property in properties {
            let Some(prop_name) = property.find("name").and_then(Value::as_string) else {
                continue;
            };
            let Some(prop_value) = property.find("value").and_then(Value::as_string) else {
                continue;
            };
            match prop_name.as_str() {
                "tebako:payload:kind" => kind = Some(prop_value),
                "tebako:triplet" => triplet = Some(prop_value),
                _ => {}
            }
        }
    }
    let components = get_array(doc, "components", code, ctx)?;
    if components.is_empty() && !allow_empty_components {
        return Err(err(code, format!("{ctx}: components[] is empty")));
    }
    let mut parsed = Vec::with_capacity(components.len());
    for component in components {
        let cname = get_string(component, "name", code, ctx)?;
        let cversion = get_string(component, "version", code, ctx)?;
        let cpurl = get_string(component, "purl", code, ctx)?;
        parsed.push(SbomComponent {
            name: cname,
            version: cversion,
            purl: cpurl,
        });
    }
    Ok((
        SbomSubject {
            name,
            version,
            purl,
            sha256,
            kind,
            triplet,
        },
        parsed,
    ))
}

#[derive(Debug, Default)]
pub struct Inventory {
    pub purls: BTreeSet<String>,
    pub by_name_version: BTreeMap<(String, String), String>,
    pub versions_by_name: BTreeMap<String, BTreeSet<String>>,
    pub component_count: usize,
}

impl Inventory {
    pub fn add(&mut self, name: &str, version: &str, purl: &str) -> Result<(), String> {
        if let Some(existing) = self
            .by_name_version
            .get(&(name.to_string(), version.to_string()))
        {
            if existing != purl {
                return Err(format!(
                    "the SBOMs describe '{name}@{version}' by two different purls ('{existing}' and '{purl}') — ambiguous VEX product identity"
                ));
            }
        } else {
            self.by_name_version
                .insert((name.to_string(), version.to_string()), purl.to_string());
        }
        self.versions_by_name
            .entry(name.to_string())
            .or_default()
            .insert(version.to_string());
        if self.purls.insert(purl.to_string()) {
            self.component_count += 1;
        }
        Ok(())
    }

    pub fn resolve(&self, entry: &AdvisoryEntry) -> Result<String, String> {
        if let Some(purl) = self
            .by_name_version
            .get(&(entry.component.clone(), entry.pin.clone()))
        {
            return Ok(purl.clone());
        }
        match self.versions_by_name.get(&entry.component) {
            Some(versions) => Err(format!(
                "advisory entry '{}' pins component '{}' at '{}' but the SBOM carries version(s): {}",
                entry.id,
                entry.component,
                entry.pin,
                versions.iter().cloned().collect::<Vec<_>>().join(", ")
            )),
            None => Err(format!(
                "advisory entry '{}' names component '{}' which is not present in the SBOM",
                entry.id, entry.component
            )),
        }
    }
}

// ---------------------------------------------------------------------
// VEX derivation (spec 45 §5) — mechanical, never free-text-only
// ---------------------------------------------------------------------

pub fn vulnerability_url(id: &str) -> Option<String> {
    if id.starts_with("CVE-") {
        Some(format!("https://nvd.nist.gov/vuln/detail/{id}"))
    } else if id.starts_with("GHSA-") {
        Some(format!("https://github.com/advisories/{id}"))
    } else if id.starts_with("OSV-") {
        Some(format!("https://osv.dev/vulnerability/{id}"))
    } else {
        None
    }
}

pub fn vulnerability_json(entry: &AdvisoryEntry) -> Value {
    let mut members = vec![("name", s(&entry.id))];
    if let Some(url) = vulnerability_url(&entry.id) {
        members.push(("@id", s(&url)));
    }
    if !entry.aliases.is_empty() {
        members.push((
            "aliases",
            Value::Array(entry.aliases.iter().map(|a| s(a)).collect()),
        ));
    }
    if let Some(summary) = &entry.summary {
        members.push(("description", s(summary)));
    }
    obj(members)
}

/// Map the advisory's structured evidence text to the OpenVEX
/// justification vocabulary — the one owner of the rule is the advisory
/// crate (`tebako_advisory::derive_justification`, spec 45 §5.1), which
/// the CSAF 2.0 VEX profile document's flags read too.
pub use tebako_advisory::derive_justification;

pub fn derive_vex_statements(
    ledger: &Ledger,
    inventory: &Inventory,
    code: i32,
) -> Result<Vec<Value>, VerifyError> {
    let mut entries: Vec<&AdvisoryEntry> = ledger.entries.iter().collect();
    entries.sort_by(|a, b| a.id.cmp(&b.id).then(a.component.cmp(&b.component)));
    let mut statements = Vec::with_capacity(entries.len());
    for entry in entries {
        let purl = inventory.resolve(entry).map_err(|m| err(code, m))?;
        let mut members: Vec<(&str, Value)> = vec![
            ("vulnerability", vulnerability_json(entry)),
            ("products", Value::Array(vec![obj(vec![("@id", s(&purl))])])),
        ];
        match entry.status {
            AdvisoryStatus::Open | AdvisoryStatus::Quarantined | AdvisoryStatus::Yanked => {
                members.push(("status", s("affected")));
                members.push(("action_statement", s(&entry.remediation)));
            }
            AdvisoryStatus::FixedInPin => {
                members.push(("status", s("not_affected")));
                members.push(("justification", s("vulnerable_code_not_present")));
                let fixed_in = entry.fixed_in.clone().unwrap_or_default();
                let impact = format!(
                    "component {} at pin {} is at or past the fix boundary {}; the advisory's affected range does not include the shipped version (advisory ledger status fixed-in-pin; rule fixed-in-pin)",
                    entry.component, entry.pin, fixed_in
                );
                members.push(("impact_statement", s(&impact)));
            }
            AdvisoryStatus::NotApplicable => {
                let evidence = entry.evidence.clone().unwrap_or_default();
                let justification = derive_justification(&evidence);
                let impact = format!(
                    "{evidence} (component {} at pin {}; advisory ledger status not-applicable; rule {justification})",
                    entry.component, entry.pin
                );
                members.push(("status", s("not_affected")));
                members.push(("justification", s(justification)));
                members.push(("impact_statement", s(&impact)));
            }
            AdvisoryStatus::UnderInvestigation => {
                let impact = format!(
                    "under investigation: component {} at pin {} — {}",
                    entry.component, entry.pin, entry.remediation
                );
                members.push(("status", s("under_investigation")));
                members.push(("impact_statement", s(&impact)));
            }
        }
        statements.push(obj(members));
    }
    statements.sort_by_key(vex_statement_key);
    Ok(statements)
}

/// The advisory counts re-derived from a SUPPLIED advisory ledger
/// against a compliance bundle's own SBOM inventory — the offline
/// air-gap refresh (spec 50 §9, tebako#1458). `tebako-verify policy
/// --advisories` reads the air-gap host's applied snapshot
/// (`$TEBAKO_HOME/advisories/advisory-ledger.yaml`) so the policy gate
/// reflects the refreshed advisories without rebuilding the bundle: the
/// bundle stays verified against its own embedded snapshot, and the
/// policy's advisory gates evaluate the refreshed derivation.
#[derive(Debug, Clone)]
pub struct RefreshedAdvisories {
    pub ledger_entries: usize,
    pub statements: usize,
    pub affected: usize,
    pub not_affected: usize,
    pub under_investigation: usize,
    pub ledger_sha256: String,
    pub ledger_path: String,
}

/// Re-derive the mechanical VEX for a compliance bundle's inventory
/// against `ledger_path` (the one derivation, `derive_vex_statements`).
pub fn refreshed_advisories(
    root: &Path,
    ledger_path: &Path,
) -> Result<RefreshedAdvisories, VerifyError> {
    let manifest_text = read_text(&root.join("compliance.json"))?;
    let manifest_doc = tebako_json::parse(&manifest_text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("compliance.json: cannot parse: {e}"),
        )
    })?;
    let manifest = parse_manifest(&manifest_doc, EX_TEBAKO_MANIFEST)?;
    let mut inventory = Inventory::default();
    let mut sboms = 0usize;
    for evidence in manifest.evidence.iter().filter(|e| e.role == "sbom") {
        let text = read_text(&root.join(&evidence.path))?;
        let doc = tebako_json::parse(&text)
            .map_err(|e| err(EX_TEBAKO_MANIFEST, format!("SBOM '{}': {e}", evidence.path)))?;
        let (subject, components) = parse_sbom_doc(&doc, EX_TEBAKO_MANIFEST, &evidence.path)?;
        inventory
            .add(&subject.name, &subject.version, &subject.purl)
            .map_err(|m| err(EX_TEBAKO_MANIFEST, m))?;
        for component in &components {
            inventory
                .add(&component.name, &component.version, &component.purl)
                .map_err(|m| err(EX_TEBAKO_MANIFEST, m))?;
        }
        sboms += 1;
    }
    if sboms == 0 {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            "bundle carries no sbom evidence file",
        ));
    }
    let ledger_text = read_text(ledger_path)?;
    let ledger = Ledger::from_yaml(&ledger_text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("advisory ledger {}: {e}", ledger_path.display()),
        )
    })?;
    let statements = derive_vex_statements(&ledger, &inventory, EX_TEBAKO_MANIFEST)?;
    let count = |status: &str| -> usize {
        statements
            .iter()
            .filter(|statement| {
                statement
                    .find("status")
                    .and_then(Value::as_string)
                    .map(|s| s == status)
                    .unwrap_or(false)
            })
            .count()
    };
    Ok(RefreshedAdvisories {
        ledger_entries: ledger.entries.len(),
        statements: statements.len(),
        affected: count("affected"),
        not_affected: count("not_affected"),
        under_investigation: count("under_investigation"),
        ledger_sha256: crate::evidence::sha256_hex(ledger_text.as_bytes()),
        ledger_path: ledger_path.display().to_string(),
    })
}

pub fn vex_statement_key(statement: &Value) -> (String, String) {
    let vuln = statement
        .find("vulnerability")
        .and_then(|v| v.find("name"))
        .and_then(Value::as_string)
        .unwrap_or_default();
    let product = statement
        .find("products")
        .and_then(|p| match p {
            Value::Array(items) => items.first(),
            _ => None,
        })
        .and_then(|p| p.find("@id"))
        .and_then(Value::as_string)
        .unwrap_or_default();
    (vuln, product)
}

pub fn vex_document(statements: Vec<Value>, timestamp: &str) -> Value {
    let digest = crate::evidence::sha256_hex(
        tebako_json::to_line(&Value::Array(statements.clone())).as_bytes(),
    );
    obj(vec![
        ("@context", s(OPENVEX_CONTEXT)),
        (
            "@id",
            s(&format!("https://tebako.org/compliance/vex/{digest}")),
        ),
        (
            "author",
            s(&format!(
                "tebako compliance bundle {}",
                env!("CARGO_PKG_VERSION")
            )),
        ),
        ("timestamp", s(timestamp)),
        ("version", jnum(1)),
        (
            "tooling",
            s(&format!("tebako {}", env!("CARGO_PKG_VERSION"))),
        ),
        ("statements", Value::Array(statements)),
    ])
}

/// Render an OpenVEX 0.2.0 document for one SBOM's component inventory
/// against an optional advisory ledger — the publish attachment mirror's
/// VEX owner (spec 38 §3/§13, spec 45 §5). An absent ledger is a valid
/// empty VEX (`statements: []`), never an error.
pub fn render_vex_attachment(
    sbom_text: &str,
    advisories: Option<&Path>,
    timestamp: &str,
) -> Result<Vec<u8>, VerifyError> {
    let doc = tebako_json::parse(sbom_text)
        .map_err(|e| err(EX_TEBAKO_MANIFEST, format!("SBOM document: {e}")))?;
    let (subject, components) =
        parse_sbom_doc_impl(&doc, EX_TEBAKO_MANIFEST, "SBOM document", true)?;
    let mut inventory = Inventory::default();
    inventory
        .add(&subject.name, &subject.version, &subject.purl)
        .map_err(|m| err(EX_TEBAKO_MANIFEST, m))?;
    for component in &components {
        inventory
            .add(&component.name, &component.version, &component.purl)
            .map_err(|m| err(EX_TEBAKO_MANIFEST, m))?;
    }
    let ledger = match advisories {
        Some(path) => {
            let text = read_text(path)?;
            Ledger::from_yaml(&text).map_err(|e| {
                err(
                    EX_TEBAKO_MANIFEST,
                    format!("advisory ledger {}: {e}", path.display()),
                )
            })?
        }
        None => Ledger::empty(),
    };
    let statements = derive_vex_statements(&ledger, &inventory, EX_TEBAKO_MANIFEST)?;
    let vex = vex_document(statements, timestamp);
    let mut out = tebako_json::to_string(&vex);
    out.push('\n');
    Ok(out.into_bytes())
}

/// The CSAF 2.0 advisory document's default identity (the compliance
/// bundle's `csaf.json` evidence, spec 53 §4).
pub const CSAF_TITLE: &str = "tebako compliance advisory (CSAF 2.0 VEX export)";
/// The CSAF publisher name.
pub const CSAF_PUBLISHER: &str = "tebako";
/// The CSAF publisher namespace (an absolute URI, required by CSAF).
pub const CSAF_NAMESPACE: &str = "https://tebako.org";

/// Render the CSAF 2.0 VEX profile document for an inventory + advisory
/// ledger — the compliance bundle's `csaf.json` evidence (spec 53 §4).
/// Deterministic: a pure function of the inventory, the ledger and the
/// as-of stamp.
pub fn csaf_document_for_inventory(
    ledger: &Ledger,
    inventory: &Inventory,
    timestamp: &str,
    title: &str,
    publisher: &str,
    namespace: &str,
) -> Result<Value, VerifyError> {
    let mut products: Vec<tebako_advisory::CsafProduct> = inventory
        .by_name_version
        .iter()
        .map(|((name, version), purl)| tebako_advisory::CsafProduct {
            name: name.clone(),
            version: version.clone(),
            purl: purl.clone(),
        })
        .collect();
    products.sort_by(|a, b| a.purl.cmp(&b.purl));
    let text = tebako_advisory::csaf_advisory_document(
        ledger, &products, timestamp, title, publisher, namespace,
    )
    .map_err(|e| err(EX_TEBAKO_MANIFEST, format!("CSAF document: {e}")))?;
    tebako_json::parse(&text).map_err(|e| err(EX_TEBAKO_MANIFEST, format!("CSAF document: {e}")))
}

/// Render a CSAF 2.0 VEX profile document for one SBOM's component
/// inventory against an optional advisory ledger — the CSAF twin of
/// [`render_vex_attachment`] (spec 53 §4). An absent ledger is a valid
/// empty CSAF document (no `vulnerabilities`), never an error.
pub fn render_csaf_attachment(
    sbom_text: &str,
    advisories: Option<&Path>,
    timestamp: &str,
    title: &str,
    publisher: &str,
    namespace: &str,
) -> Result<Vec<u8>, VerifyError> {
    let doc = tebako_json::parse(sbom_text)
        .map_err(|e| err(EX_TEBAKO_MANIFEST, format!("SBOM document: {e}")))?;
    let (subject, components) =
        parse_sbom_doc_impl(&doc, EX_TEBAKO_MANIFEST, "SBOM document", true)?;
    let mut inventory = Inventory::default();
    inventory
        .add(&subject.name, &subject.version, &subject.purl)
        .map_err(|m| err(EX_TEBAKO_MANIFEST, m))?;
    for component in &components {
        inventory
            .add(&component.name, &component.version, &component.purl)
            .map_err(|m| err(EX_TEBAKO_MANIFEST, m))?;
    }
    let ledger = match advisories {
        Some(path) => {
            let text = read_text(path)?;
            Ledger::from_yaml(&text).map_err(|e| {
                err(
                    EX_TEBAKO_MANIFEST,
                    format!("advisory ledger {}: {e}", path.display()),
                )
            })?
        }
        None => Ledger::empty(),
    };
    let csaf =
        csaf_document_for_inventory(&ledger, &inventory, timestamp, title, publisher, namespace)?;
    let mut out = tebako_json::to_string(&csaf);
    out.push('\n');
    Ok(out.into_bytes())
}

// ---------------------------------------------------------------------
// Provenance validation
// ---------------------------------------------------------------------

/// Validate a provenance statement through the ONE statement grammar
/// (`crate::provenance`: in-toto Statement v1 + SLSA Provenance v1.1, or
/// the legacy v1 line) and return every subject's sha256 digest.
pub fn validate_provenance(doc: &Value, code: i32, ctx: &str) -> Result<Vec<String>, VerifyError> {
    let summary = crate::provenance::validate(doc, code, ctx)?;
    Ok(summary
        .subject_sha256()
        .into_iter()
        .map(str::to_string)
        .collect())
}

// ---------------------------------------------------------------------
// Verification (strictly offline, spec 45 §6)
// ---------------------------------------------------------------------

/// The verify success summary.
#[derive(Debug, Clone)]
pub struct VerifyReport {
    pub root: PathBuf,
    pub evidence_files: usize,
    pub subjects: usize,
    pub components: usize,
    pub sidecars: usize,
    pub signatures_verified: usize,
    pub signed: bool,
    pub vex_statements: usize,
    pub affected: usize,
    pub not_affected: usize,
    pub under_investigation: usize,
    pub provenance_source: String,
    pub advisories: usize,
    /// Present when the target is a CRA technical-documentation pack
    /// (spec 45 §12): the pack counts + the embedded bundle's summary.
    pub cra_pack: Option<crate::cra::CraPackSummary>,
    /// Whether the bundle carries a CBOM evidence file (spec 15 §8b).
    pub cbom: bool,
    /// Whether the bundle carries an SBOM evidence file (spec 15 §8;
    /// the `--require-sbom` policy gate reads this).
    pub sbom: bool,
    /// The bundle SBOM's `compositions[].aggregate` (spec 15 §8c), when
    /// the document declares one.
    pub sbom_aggregate: Option<String>,
    /// The `tebako:sbom:layer` values the bundle SBOM's components carry
    /// (`payload`, `runtime`, `stack`), sorted.
    pub sbom_layers: Vec<String>,
    /// Whether the bundle carries a CSAF 2.0 advisory document (spec 53
    /// §4, evidence role `csaf`).
    pub csaf: bool,
    /// Whether the bundle carries a reproducibility verdict (spec 52).
    pub reproducibility: bool,
    /// `compliance.json`'s `generated_at` stamp.
    pub generated_at: String,
    /// sha256 of the `compliance.json` bytes (the manifest anchor).
    pub manifest_sha256: String,
    /// `(role, name, version, purl, sha256)` per subject, manifest order.
    pub subject_identities: Vec<(String, String, String, String, String)>,
}

#[derive(Debug, Clone)]
pub struct EvidenceRef {
    pub path: String,
    pub role: String,
    pub sha256: String,
    pub size: u64,
    pub source: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SubjectRef {
    pub role: String,
    pub name: String,
    pub version: String,
    pub purl: String,
    pub sha256: String,
    pub file: String,
    pub sbom: String,
    pub sidecar: String,
}

#[derive(Debug, Clone)]
pub struct SidecarRef {
    pub path: String,
    pub artifact: String,
    pub sha256: String,
}

#[derive(Debug, Clone)]
pub struct ArmRef {
    pub path: String,
    pub arm: String,
    pub keyid: String,
    pub covers: String,
}

#[derive(Debug)]
pub struct ParsedManifest {
    pub signed: bool,
    pub signer_keyid: Option<String>,
    pub signer_pqc_keyid: Option<String>,
    pub provenance_source: String,
    pub reproducibility_included: bool,
    pub reproducibility_path: Option<String>,
    pub reproducibility_sha256: Option<String>,
    pub vex_summary: BTreeMap<String, u64>,
    pub subjects: Vec<SubjectRef>,
    pub evidence: Vec<EvidenceRef>,
    pub sidecars: Vec<SidecarRef>,
    pub arms: Vec<ArmRef>,
}

pub fn parse_manifest(doc: &Value, code: i32) -> Result<ParsedManifest, VerifyError> {
    let ctx = "compliance.json";
    let schema = get_u64(doc, "compliance_bundle_schema", code, ctx)?;
    if schema != SCHEMA_VERSION {
        return Err(err(
            code,
            format!(
                "compliance.json: compliance_bundle_schema is {schema}; this tool speaks {SCHEMA_VERSION} — upgrade the tooling"
            ),
        ));
    }
    let signed = get_bool(doc, "signed", code, ctx)?;
    let (signer_keyid, signer_pqc_keyid) = match doc.find("signer") {
        Some(Value::Null) | None => (None, None),
        Some(signer) => {
            let keyid = get_string(signer, "keyid", code, "compliance.json signer")?;
            let pqc = match signer.find("pqc_keyid") {
                Some(Value::Null) | None => None,
                Some(v) => Some(v.as_string().ok_or_else(|| {
                    err(
                        code,
                        "compliance.json signer: pqc_keyid must be a string or null",
                    )
                })?),
            };
            (Some(keyid), pqc)
        }
    };
    let provenance_source = get_string(doc, "provenance_source", code, ctx)?;
    let reproducibility = doc
        .find("reproducibility")
        .ok_or_else(|| err(code, "compliance.json: missing reproducibility object"))?;
    let reproducibility_included = get_bool(
        reproducibility,
        "included",
        code,
        "compliance.json reproducibility",
    )?;
    let (reproducibility_path, reproducibility_sha256) = if reproducibility_included {
        (
            Some(get_string(
                reproducibility,
                "path",
                code,
                "compliance.json reproducibility",
            )?),
            Some(get_string(
                reproducibility,
                "sha256",
                code,
                "compliance.json reproducibility",
            )?),
        )
    } else {
        (None, None)
    };
    let vex_summary_value = doc
        .find("vex_summary")
        .ok_or_else(|| err(code, "compliance.json: missing vex_summary object"))?;
    let mut vex_summary = BTreeMap::new();
    for key in [
        "statements",
        "affected",
        "not_affected",
        "under_investigation",
    ] {
        vex_summary.insert(
            key.to_string(),
            get_u64(vex_summary_value, key, code, "compliance.json vex_summary")?,
        );
    }
    let mut subjects = Vec::new();
    for (i, item) in get_array(doc, "subjects", code, ctx)?.iter().enumerate() {
        let ictx = format!("compliance.json subjects[{i}]");
        let role = get_string(item, "role", code, &ictx)?;
        if !matches!(
            role.as_str(),
            "payload" | "runtime-image" | "runtime-exe" | "release-asset"
        ) {
            return Err(err(code, format!("{ictx}: unknown subject role '{role}'")));
        }
        let sha256 = get_string(item, "sha256", code, &ictx)?;
        if !is_sha256_hex(&sha256) {
            return Err(err(
                code,
                format!("{ictx}: sha256 '{sha256}' is not 64 hex characters"),
            ));
        }
        let file = get_string(item, "file", code, &ictx)?;
        let sbom = get_string(item, "sbom", code, &ictx)?;
        let sidecar = get_string(item, "sidecar", code, &ictx)?;
        for (field, value) in [("file", &file), ("sbom", &sbom), ("sidecar", &sidecar)] {
            if field != "file" && !safe_rel_path(value) {
                return Err(err(
                    code,
                    format!("{ictx}: {field} '{value}' is not a safe relative path in the bundle"),
                ));
            }
        }
        subjects.push(SubjectRef {
            role,
            name: get_string(item, "name", code, &ictx)?,
            version: get_string(item, "version", code, &ictx)?,
            purl: get_string(item, "purl", code, &ictx)?,
            sha256,
            file,
            sbom,
            sidecar,
        });
    }
    if subjects.is_empty() {
        return Err(err(
            code,
            "compliance.json: subjects[] is empty — a compliance bundle describes at least one subject",
        ));
    }
    let mut evidence = Vec::new();
    for (i, item) in get_array(doc, "evidence", code, ctx)?.iter().enumerate() {
        let ictx = format!("compliance.json evidence[{i}]");
        let path = get_string(item, "path", code, &ictx)?;
        if !safe_rel_path(&path) || path == "compliance.json" || path.starts_with("signatures/") {
            return Err(err(
                code,
                format!("{ictx}: path '{path}' is not a valid evidence path"),
            ));
        }
        let sha256 = get_string(item, "sha256", code, &ictx)?;
        if !is_sha256_hex(&sha256) {
            return Err(err(
                code,
                format!("{ictx}: sha256 '{sha256}' is not 64 hex characters"),
            ));
        }
        let source = match item.find("source") {
            Some(Value::Null) | None => None,
            Some(v) => Some(
                v.as_string()
                    .ok_or_else(|| err(code, format!("{ictx}: source must be a string")))?,
            ),
        };
        let role = get_string(item, "role", code, &ictx)?;
        if !matches!(
            role.as_str(),
            "sbom"
                | "cbom"
                | "provenance"
                | "vex"
                | "csaf"
                | "advisories"
                | "readme"
                | "reproducibility"
        ) {
            return Err(err(code, format!("{ictx}: unknown evidence role '{role}'")));
        }
        evidence.push(EvidenceRef {
            path,
            role,
            sha256,
            size: get_u64(item, "size", code, &ictx)?,
            source,
        });
    }
    let signatures = doc
        .find("signatures")
        .ok_or_else(|| err(code, "compliance.json: missing signatures object"))?;
    let mut sidecars = Vec::new();
    for (i, item) in get_array(signatures, "sidecars", code, "compliance.json signatures")?
        .iter()
        .enumerate()
    {
        let ictx = format!("compliance.json signatures.sidecars[{i}]");
        let path = get_string(item, "path", code, &ictx)?;
        if !safe_rel_path(&path) || !path.starts_with("signatures/") {
            return Err(err(
                code,
                format!("{ictx}: path '{path}' must be under signatures/"),
            ));
        }
        let sha256 = get_string(item, "sha256", code, &ictx)?;
        if !is_sha256_hex(&sha256) {
            return Err(err(
                code,
                format!("{ictx}: sha256 '{sha256}' is not 64 hex characters"),
            ));
        }
        sidecars.push(SidecarRef {
            path,
            artifact: get_string(item, "artifact", code, &ictx)?,
            sha256,
        });
    }
    let mut arms = Vec::new();
    for (i, item) in get_array(signatures, "arms", code, "compliance.json signatures")?
        .iter()
        .enumerate()
    {
        let ictx = format!("compliance.json signatures.arms[{i}]");
        let path = get_string(item, "path", code, &ictx)?;
        if !safe_rel_path(&path) || !path.starts_with("signatures/") {
            return Err(err(
                code,
                format!("{ictx}: path '{path}' must be under signatures/"),
            ));
        }
        let arm = get_string(item, "arm", code, &ictx)?;
        if arm != "classical" && arm != "pqc" {
            return Err(err(
                code,
                format!("{ictx}: arm '{arm}' is not classical or pqc"),
            ));
        }
        let covers = get_string(item, "covers", code, &ictx)?;
        if !safe_rel_path(&covers) {
            return Err(err(
                code,
                format!("{ictx}: covers '{covers}' is not a safe relative path"),
            ));
        }
        arms.push(ArmRef {
            path,
            arm,
            keyid: get_string(item, "keyid", code, &ictx)?,
            covers,
        });
    }
    Ok(ParsedManifest {
        signed,
        signer_keyid,
        signer_pqc_keyid,
        provenance_source,
        reproducibility_included,
        reproducibility_path,
        reproducibility_sha256,
        vex_summary,
        subjects,
        evidence,
        sidecars,
        arms,
    })
}

/// Parse a `signatures.arms` array (the compliance bundle and the CRA
/// pack share the arm record shape).
pub fn parse_arm_list(value: &Value, code: i32, ctx: &str) -> Result<Vec<ArmRef>, VerifyError> {
    let items = match value {
        Value::Array(items) => items,
        _ => return Err(err(code, format!("{ctx} must be an array"))),
    };
    let mut arms = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let ictx = format!("{ctx}[{i}]");
        let path = get_string(item, "path", code, &ictx)?;
        if !safe_rel_path(&path) || !path.starts_with("signatures/") {
            return Err(err(
                code,
                format!("{ictx}: path '{path}' must be under signatures/"),
            ));
        }
        let arm = get_string(item, "arm", code, &ictx)?;
        if arm != "classical" && arm != "pqc" {
            return Err(err(
                code,
                format!("{ictx}: arm '{arm}' is not classical or pqc"),
            ));
        }
        let covers = get_string(item, "covers", code, &ictx)?;
        if !safe_rel_path(&covers) {
            return Err(err(
                code,
                format!("{ictx}: covers '{covers}' is not a safe relative path"),
            ));
        }
        arms.push(ArmRef {
            path,
            arm,
            keyid: get_string(item, "keyid", code, &ictx)?,
            covers,
        });
    }
    Ok(arms)
}

pub fn collect_bundle_files(root: &Path, code: i32) -> Result<Vec<String>, VerifyError> {
    fn recurse(
        root: &Path,
        dir: &Path,
        code: i32,
        out: &mut Vec<String>,
    ) -> Result<(), VerifyError> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| err(EX_TEBAKO_IO, format!("cannot list {}: {e}", dir.display())))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| err(EX_TEBAKO_IO, format!("cannot list {}: {e}", dir.display())))?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let rel = path
                .strip_prefix(root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| path.to_string_lossy().into_owned());
            let file_type = entry
                .file_type()
                .map_err(|e| err(code, format!("cannot stat '{rel}': {e}")))?;
            if file_type.is_symlink() {
                return Err(err(
                    code,
                    format!("bundle contains a symlink '{rel}' — every bundle file must be a regular file"),
                ));
            }
            if file_type.is_dir() {
                recurse(root, &path, code, out)?;
            } else if file_type.is_file() {
                out.push(rel);
            } else {
                return Err(err(
                    code,
                    format!("bundle contains a non-regular file '{rel}'"),
                ));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    recurse(root, root, code, &mut out)?;
    out.sort();
    Ok(out)
}

pub fn extract_archive(archive: &Path, dest: &Path) -> Result<(), VerifyError> {
    crate::archive::extract_tar_gz_safely(archive, dest, crate::archive::Symlinks::Refuse).map_err(
        |e| {
            err(
                EX_TEBAKO_MANIFEST,
                format!("{}: {}", archive.display(), e.message),
            )
        },
    )
}

pub fn locate_bundle_root(dir: &Path) -> Result<PathBuf, VerifyError> {
    let is_manifest_root =
        |path: &Path| path.join("compliance.json").is_file() || crate::cra::is_cra_pack(path);
    if is_manifest_root(dir) {
        return Ok(dir.to_path_buf());
    }
    let entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot list {}: {e}", dir.display())))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot list {}: {e}", dir.display())))?;
    let mut candidates = Vec::new();
    for entry in entries {
        let path = entry.path();
        if path.is_dir() && is_manifest_root(&path) {
            candidates.push(path);
        }
    }
    match candidates.len() {
        1 => Ok(candidates.remove(0)),
        _ => Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{} does not contain a compliance bundle or CRA pack (no compliance.json / cra-pack.json at the root or inside a single top-level directory)",
                dir.display()
            ),
        )),
    }
}

/// `tebako compliance verify` — strictly offline verification of a bundle
/// directory or packed archive.
/// The structural gate of a CBOM evidence file (`cbom.cdx.json`, spec 15
/// §8b): a CycloneDX 1.6 BOM whose components are cryptographic assets
/// carrying `cryptoProperties`. The one document-shape law for both the
/// CLI's `tebako sbom --crypto` and its compliance-bundle verify.
pub fn validate_cbom(doc: &Value, code: i32, label: &str) -> Result<(), VerifyError> {
    let ctx = label;
    let got = get_string(doc, "bomFormat", code, ctx)?;
    if got != "CycloneDX" {
        return Err(err(
            code,
            format!("{label}: bomFormat is '{got}' — a CBOM is a CycloneDX BOM"),
        ));
    }
    let spec = get_string(doc, "specVersion", code, ctx)?;
    if spec != "1.6" {
        return Err(err(
            code,
            format!("{label}: specVersion is '{spec}' — this tool reads CycloneDX 1.6 CBOMs"),
        ));
    }
    let components = get_array(doc, "components", code, label)?;
    if components.is_empty() {
        return Err(err(
            code,
            format!("{label}: carries no cryptographic-asset components"),
        ));
    }
    let mut has_algorithm = false;
    for (i, component) in components.iter().enumerate() {
        let ictx = format!("{label}: components[{i}]");
        let ty = get_string(component, "type", code, &ictx)?;
        if ty != "cryptographic-asset" {
            return Err(err(
                code,
                format!("{ictx}: type '{ty}' is not cryptographic-asset"),
            ));
        }
        let _ = get_string(component, "name", code, &ictx)?;
        let props = component
            .find("cryptoProperties")
            .ok_or_else(|| err(code, format!("{ictx}: missing cryptoProperties")))?;
        let asset_type = get_string(props, "assetType", code, &ictx)?;
        match asset_type.as_str() {
            "algorithm" => {
                if props.find("algorithmProperties").is_none() {
                    return Err(err(
                        code,
                        format!("{ictx}: an algorithm asset needs algorithmProperties"),
                    ));
                }
                has_algorithm = true;
            }
            "protocol" => {
                if props.find("protocolProperties").is_none() {
                    return Err(err(
                        code,
                        format!("{ictx}: a protocol asset needs protocolProperties"),
                    ));
                }
            }
            other => {
                return Err(err(
                    code,
                    format!("{ictx}: assetType '{other}' is not algorithm or protocol"),
                ))
            }
        }
    }
    if !has_algorithm {
        return Err(err(
            code,
            format!("{label}: enumerates no cryptographic algorithm"),
        ));
    }
    Ok(())
}

pub fn verify(
    target: &Path,
    keyring: &dyn KeyringSource,
    verifier: &dyn SignatureVerifier,
) -> Result<VerifyReport, VerifyError> {
    if !target.exists() {
        return Err(err(
            EX_TEBAKO_IO,
            format!("{} does not exist", target.display()),
        ));
    }
    let (_guard, root) = if target.is_dir() {
        (None, target.to_path_buf())
    } else {
        let temp = tempfile::Builder::new()
            .prefix("tebako-compliance-verify-")
            .tempdir()
            .map_err(|e| err(EX_TEBAKO_IO, format!("cannot create a temp dir: {e}")))?;
        extract_archive(target, temp.path())?;
        let root = locate_bundle_root(temp.path())?;
        (Some(temp), root)
    };
    if crate::cra::is_cra_pack(&root) {
        return crate::cra::verify_pack_root(&root, keyring, verifier);
    }
    verify_dir(&root, keyring, verifier)
}

pub fn verify_dir(
    root: &Path,
    keyring: &dyn KeyringSource,
    verifier: &dyn SignatureVerifier,
) -> Result<VerifyReport, VerifyError> {
    if crate::cra::is_cra_pack(root) {
        return crate::cra::verify_pack_root(root, keyring, verifier);
    }
    let manifest_path = root.join("compliance.json");
    if !manifest_path.is_file() {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{}: compliance.json is missing — not a compliance bundle",
                root.display()
            ),
        ));
    }
    let manifest_text = read_text(&manifest_path)?;
    let manifest_doc = tebako_json::parse(&manifest_text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("compliance.json: cannot parse: {e}"),
        )
    })?;
    let manifest = parse_manifest(&manifest_doc, EX_TEBAKO_MANIFEST)?;
    let files = collect_bundle_files(root, EX_TEBAKO_COMPLIANCE)?;
    let file_set: BTreeSet<&str> = files.iter().map(String::as_str).collect();

    // -- evidence digests and required roles
    let mut evidence_by_path: BTreeMap<&str, &EvidenceRef> = BTreeMap::new();
    let mut roles: BTreeMap<&str, usize> = BTreeMap::new();
    for evidence in &manifest.evidence {
        if evidence_by_path.insert(&evidence.path, evidence).is_some() {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "compliance.json: duplicate evidence path '{}'",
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
                    "evidence file '{}' is missing from the bundle",
                    evidence.path
                ),
            )
        })?;
        let actual = crate::evidence::sha256_hex(&bytes);
        if actual != evidence.sha256 {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "evidence file '{}' digest mismatch: compliance.json records {}, actual bytes are {actual}",
                    evidence.path, evidence.sha256
                ),
            ));
        }
        if bytes.len() as u64 != evidence.size {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "evidence file '{}' size mismatch: compliance.json records {}, actual size is {}",
                    evidence.path,
                    evidence.size,
                    bytes.len()
                ),
            ));
        }
    }
    let count_role = |role: &str| -> usize { *roles.get(role).unwrap_or(&0) };
    if count_role("sbom") == 0 {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            "bundle carries no sbom evidence file",
        ));
    }
    for (role, exactly_one) in [
        ("provenance", true),
        ("vex", true),
        ("advisories", true),
        ("readme", true),
        ("reproducibility", false),
        ("cbom", false),
        ("csaf", false),
    ] {
        let count = count_role(role);
        if (exactly_one && count != 1) || (!exactly_one && count > 1) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!("bundle carries {count} '{role}' evidence file(s)"),
            ));
        }
    }
    let sbom_paths: Vec<&str> = manifest
        .evidence
        .iter()
        .filter(|e| e.role == "sbom")
        .map(|e| e.path.as_str())
        .collect();
    if !sbom_paths.contains(&"sbom.cdx.json") {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            "bundle carries no sbom.cdx.json — the primary SBOM evidence file is required",
        ));
    }

    // -- the CBOM (spec 15 §8b): when the bundle carries one (every
    //    bundle built by a current tool does), its structure must hold —
    //    a CycloneDX 1.6 BOM of cryptographic assets.
    if let Some(cbom) = manifest.evidence.iter().find(|e| e.role == "cbom") {
        let text = read_text(&root.join(&cbom.path))?;
        let doc = tebako_json::parse(&text)
            .map_err(|e| err(EX_TEBAKO_COMPLIANCE, format!("CBOM '{}': {e}", cbom.path)))?;
        validate_cbom(&doc, EX_TEBAKO_COMPLIANCE, &cbom.path)?;
    }

    // -- parse every SBOM: the subject identity and the component inventory
    let mut inventory = Inventory::default();
    let mut sbom_summary: BTreeMap<&str, (String, String, String, String)> = BTreeMap::new();
    let mut sbom_aggregate: Option<String> = None;
    let mut sbom_layers: BTreeSet<String> = BTreeSet::new();
    for path in &sbom_paths {
        let text = read_text(&root.join(path))?;
        let doc = tebako_json::parse(&text)
            .map_err(|e| err(EX_TEBAKO_COMPLIANCE, format!("SBOM '{path}': {e}")))?;
        // spec 15 §8c: the composition aggregate and the layer inventory the
        // `--require-sbom-complete` / `--require-sbom-layer` gates read
        if sbom_aggregate.is_none() {
            if let Some(Value::Array(rows)) = doc.find("compositions") {
                if let Some(first) = rows.first() {
                    sbom_aggregate = first.find("aggregate").and_then(Value::as_string);
                }
            }
        }
        if let Some(Value::Array(components)) = doc.find("components") {
            for component in components {
                if let Some(Value::Array(properties)) = component.find("properties") {
                    for property in properties {
                        if property.find("name").and_then(Value::as_string).as_deref()
                            == Some(tebako_sbom::compose::LAYER_PROPERTY)
                        {
                            if let Some(layer) = property.find("value").and_then(Value::as_string) {
                                sbom_layers.insert(layer);
                            }
                        }
                    }
                }
            }
        }
        let (subject, components) = parse_sbom_doc(&doc, EX_TEBAKO_COMPLIANCE, path)?;
        inventory
            .add(&subject.name, &subject.version, &subject.purl)
            .map_err(|m| err(EX_TEBAKO_COMPLIANCE, m))?;
        for component in &components {
            inventory
                .add(&component.name, &component.version, &component.purl)
                .map_err(|m| err(EX_TEBAKO_COMPLIANCE, m))?;
        }
        sbom_summary.insert(
            path,
            (subject.name, subject.version, subject.purl, subject.sha256),
        );
    }

    // -- subjects: identity matches the SBOM subject; sidecars are linked
    let mut subject_files: BTreeSet<&str> = BTreeSet::new();
    let mut subject_roles: BTreeSet<&str> = BTreeSet::new();
    let mut referenced_sboms: BTreeSet<&str> = BTreeSet::new();
    for subject in &manifest.subjects {
        // The release-asset lane carries one subject per released part,
        // so its role repeats by construction; the single-artifact roles
        // stay unique (spec 45 §3).
        if subject.role != "release-asset" && !subject_roles.insert(&subject.role) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "compliance.json declares more than one subject with role '{}'",
                    subject.role
                ),
            ));
        }
        if !subject_files.insert(&subject.file) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "two subjects carry the file name '{}' — sidecars cannot be disambiguated",
                    subject.file
                ),
            ));
        }
        let Some((sbom_name, sbom_version, sbom_purl, sbom_sha)) =
            sbom_summary.get(subject.sbom.as_str())
        else {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "subject '{}' names SBOM '{}' which is not a bundle SBOM evidence file",
                    subject.file, subject.sbom
                ),
            ));
        };
        if !referenced_sboms.insert(subject.sbom.as_str()) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "SBOM '{}' is claimed by more than one subject entry",
                    subject.sbom
                ),
            ));
        }
        if subject.name != *sbom_name
            || subject.version != *sbom_version
            || subject.purl != *sbom_purl
            || subject.sha256 != *sbom_sha
        {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "subject '{}' identity ({}/{} {} sha256 {}) disagrees with its SBOM '{}' metadata.component ({}/{} {} sha256 {})",
                    subject.file,
                    subject.name,
                    subject.version,
                    subject.purl,
                    subject.sha256,
                    subject.sbom,
                    sbom_name,
                    sbom_version,
                    sbom_purl,
                    sbom_sha
                ),
            ));
        }
        let Some(sidecar) = manifest
            .sidecars
            .iter()
            .find(|sidecar| sidecar.path == subject.sidecar)
        else {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "subject '{}' names sidecar '{}' which is not listed under signatures.sidecars",
                    subject.file, subject.sidecar
                ),
            ));
        };
        if sidecar.artifact != subject.file || sidecar.sha256 != subject.sha256 {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "sidecar '{}' disagrees with subject '{}' (artifact '{}', sha256 {})",
                    sidecar.path, subject.file, sidecar.artifact, sidecar.sha256
                ),
            ));
        }
    }
    for path in &sbom_paths {
        if !referenced_sboms.contains(path) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!("SBOM evidence file '{path}' is not covered by any subject entry"),
            ));
        }
    }

    // -- sidecar files: content must name the artifact and its exact digest
    for sidecar in &manifest.sidecars {
        if !file_set.contains(sidecar.path.as_str()) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!("sidecar '{}' is missing from the bundle", sidecar.path),
            ));
        }
        let text = read_text(&root.join(&sidecar.path))?;
        let mut tokens = text.split_whitespace();
        let sha = tokens.next().unwrap_or("");
        let artifact = tokens.next().unwrap_or("");
        if !is_sha256_hex(sha) || artifact != sidecar.artifact || sha != sidecar.sha256 {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "sidecar '{}' is malformed: expected '<{}>  {}' but the file says '{}'",
                    sidecar.path,
                    sidecar.sha256,
                    sidecar.artifact,
                    text.trim()
                ),
            ));
        }
        if !manifest
            .subjects
            .iter()
            .any(|subject| subject.file == sidecar.artifact && subject.sha256 == sidecar.sha256)
        {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "sidecar '{}' names artifact '{}' which is not a bundle subject",
                    sidecar.path, sidecar.artifact
                ),
            ));
        }
    }
    if manifest.sidecars.len() != manifest.subjects.len() {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "compliance.json records {} subject(s) but {} sidecar(s) — every subject needs exactly one .sha256 sidecar",
                manifest.subjects.len(),
                manifest.sidecars.len()
            ),
        ));
    }

    // -- provenance: attestation shape + coverage of every subject
    let provenance = manifest
        .evidence
        .iter()
        .find(|e| e.role == "provenance")
        .ok_or_else(|| {
            err(
                EX_TEBAKO_COMPLIANCE,
                "bundle carries no provenance evidence",
            )
        })?;
    if provenance.source.as_deref() != Some(manifest.provenance_source.as_str())
        || !matches!(
            manifest.provenance_source.as_str(),
            "synthesized" | "supplied"
        )
    {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "compliance.json provenance_source '{}' disagrees with the provenance evidence entry (source {:?})",
                manifest.provenance_source, provenance.source
            ),
        ));
    }
    let provenance_text = read_text(&root.join(&provenance.path))?;
    let provenance_doc = tebako_json::parse(&provenance_text).map_err(|e| {
        err(
            EX_TEBAKO_COMPLIANCE,
            format!("provenance '{}': {e}", provenance.path),
        )
    })?;
    let digests = validate_provenance(&provenance_doc, EX_TEBAKO_COMPLIANCE, "provenance")?;
    for subject in &manifest.subjects {
        if !digests.contains(&subject.sha256) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "provenance statement '{}' does not cover subject '{}' (sha256 {})",
                    provenance.path, subject.file, subject.sha256
                ),
            ));
        }
    }

    // -- the advisory snapshot + VEX derivation consistency
    let advisories = manifest
        .evidence
        .iter()
        .find(|e| e.role == "advisories")
        .ok_or_else(|| {
            err(
                EX_TEBAKO_COMPLIANCE,
                "bundle carries no advisories evidence",
            )
        })?;
    let advisories_text = read_text(&root.join(&advisories.path))?;
    let ledger = Ledger::from_yaml(&advisories_text).map_err(|e| {
        err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "advisory snapshot '{}' does not parse: {e}",
                advisories.path
            ),
        )
    })?;
    match advisories.source.as_deref() {
        Some("supplied") => {}
        Some("empty") => {
            if !ledger.entries.is_empty() {
                return Err(err(
                    EX_TEBAKO_COMPLIANCE,
                    format!(
                        "advisory snapshot '{}' is marked source=empty but carries {} entries",
                        advisories.path,
                        ledger.entries.len()
                    ),
                ));
            }
        }
        other => {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "advisory snapshot '{}' has source {other:?}; expected supplied or empty",
                    advisories.path
                ),
            ));
        }
    }
    let vex_ev = manifest
        .evidence
        .iter()
        .find(|e| e.role == "vex")
        .ok_or_else(|| err(EX_TEBAKO_COMPLIANCE, "bundle carries no vex evidence"))?;
    let vex_text = read_text(&root.join(&vex_ev.path))?;
    let vex_doc = tebako_json::parse(&vex_text)
        .map_err(|e| err(EX_TEBAKO_COMPLIANCE, format!("VEX '{}': {e}", vex_ev.path)))?;
    let context = get_string(&vex_doc, "@context", EX_TEBAKO_COMPLIANCE, "vex.json")?;
    if context != OPENVEX_CONTEXT {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!("vex.json: @context is '{context}', expected '{OPENVEX_CONTEXT}'"),
        ));
    }
    let vex_version = get_u64(&vex_doc, "version", EX_TEBAKO_COMPLIANCE, "vex.json")?;
    if vex_version != 1 {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!("vex.json: version is {vex_version}, this verifier speaks 1"),
        ));
    }
    for field in ["@id", "author", "timestamp", "tooling"] {
        get_string(&vex_doc, field, EX_TEBAKO_COMPLIANCE, "vex.json")?;
    }
    let statements = get_array(&vex_doc, "statements", EX_TEBAKO_COMPLIANCE, "vex.json")?;
    let mut status_counts: BTreeMap<String, u64> = BTreeMap::new();
    for (i, statement) in statements.iter().enumerate() {
        let ctx = format!("vex.json statements[{i}]");
        let vulnerability = statement.find("vulnerability").ok_or_else(|| {
            err(
                EX_TEBAKO_COMPLIANCE,
                format!("{ctx}: missing vulnerability"),
            )
        })?;
        let vuln_name = get_string(vulnerability, "name", EX_TEBAKO_COMPLIANCE, &ctx)?;
        let products = get_array(statement, "products", EX_TEBAKO_COMPLIANCE, &ctx)?;
        if products.is_empty() {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!("{ctx}: products[] is empty"),
            ));
        }
        for product in products {
            let purl = get_string(product, "@id", EX_TEBAKO_COMPLIANCE, &ctx)?;
            if !inventory.purls.contains(&purl) {
                return Err(err(
                    EX_TEBAKO_COMPLIANCE,
                    format!(
                        "VEX statement '{vuln_name}' references component '{purl}' not present in the SBOM"
                    ),
                ));
            }
        }
        let status = get_string(statement, "status", EX_TEBAKO_COMPLIANCE, &ctx)?;
        *status_counts.entry(status.clone()).or_insert(0) += 1;
        match status.as_str() {
            "affected" => {
                get_string(statement, "action_statement", EX_TEBAKO_COMPLIANCE, &ctx)?;
                if statement.find("justification").is_some() {
                    return Err(err(
                        EX_TEBAKO_COMPLIANCE,
                        format!("{ctx}: status affected must not carry a justification"),
                    ));
                }
            }
            "not_affected" => {
                let justification =
                    get_string(statement, "justification", EX_TEBAKO_COMPLIANCE, &ctx)?;
                if !JUSTIFICATIONS.contains(&justification.as_str()) {
                    return Err(err(
                        EX_TEBAKO_COMPLIANCE,
                        format!(
                            "{ctx}: justification '{justification}' is not an OpenVEX justification"
                        ),
                    ));
                }
                get_string(statement, "impact_statement", EX_TEBAKO_COMPLIANCE, &ctx)?;
            }
            "under_investigation" => {
                get_string(statement, "impact_statement", EX_TEBAKO_COMPLIANCE, &ctx)?;
                if statement.find("justification").is_some() {
                    return Err(err(
                        EX_TEBAKO_COMPLIANCE,
                        format!("{ctx}: status under_investigation must not carry a justification"),
                    ));
                }
            }
            other => {
                return Err(err(
                    EX_TEBAKO_COMPLIANCE,
                    format!(
                        "{ctx}: unknown VEX status '{other}' (expected affected, not_affected, or under_investigation)"
                    ),
                ));
            }
        }
    }
    let count_status = |name: &str| -> u64 { status_counts.get(name).copied().unwrap_or(0) };
    let summary_statements = manifest
        .vex_summary
        .get("statements")
        .copied()
        .unwrap_or_default();
    let summary_affected = manifest
        .vex_summary
        .get("affected")
        .copied()
        .unwrap_or_default();
    let summary_not_affected = manifest
        .vex_summary
        .get("not_affected")
        .copied()
        .unwrap_or_default();
    let summary_under = manifest
        .vex_summary
        .get("under_investigation")
        .copied()
        .unwrap_or_default();
    if statements.len() as u64 != summary_statements
        || count_status("affected") != summary_affected
        || count_status("not_affected") != summary_not_affected
        || count_status("under_investigation") != summary_under
    {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "compliance.json vex_summary ({} statements: {} affected / {} not_affected / {} under_investigation) disagrees with vex.json ({} statements: {} affected / {} not_affected / {} under_investigation)",
                summary_statements,
                summary_affected,
                summary_not_affected,
                summary_under,
                statements.len(),
                count_status("affected"),
                count_status("not_affected"),
                count_status("under_investigation")
            ),
        ));
    }
    let expected = derive_vex_statements(&ledger, &inventory, EX_TEBAKO_COMPLIANCE)?;
    if *statements != expected {
        let detail = statements
            .iter()
            .find(|statement| !expected.contains(statement))
            .map(|statement| vex_statement_key(statement).0)
            .filter(|name| !name.is_empty())
            .map(|name| format!(" (statement for '{name}' differs)"))
            .unwrap_or_default();
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            format!(
                "VEX statements do not match the mechanical derivation from the advisory ledger and SBOM{detail}"
            ),
        ));
    }

    // -- the optional CSAF 2.0 advisory document (spec 53 §4): when the
    //    bundle carries `csaf` evidence, it must pass the CSAF structural
    //    gate and every product it names must be an SBOM component — the
    //    same coverage law the VEX statements obey.
    if let Some(csaf) = manifest.evidence.iter().find(|e| e.role == "csaf") {
        let text = read_text(&root.join(&csaf.path))?;
        let doc = tebako_json::parse(&text)
            .map_err(|e| err(EX_TEBAKO_COMPLIANCE, format!("CSAF '{}': {e}", csaf.path)))?;
        let summary = tebako_advisory::validate_csaf(&doc)
            .map_err(|e| err(EX_TEBAKO_COMPLIANCE, format!("CSAF '{}': {e}", csaf.path)))?;
        for product in &summary.product_ids {
            if !inventory.purls.contains(product) {
                return Err(err(
                    EX_TEBAKO_COMPLIANCE,
                    format!(
                        "CSAF document '{}' names product '{product}' which is not present in the SBOM inventory",
                        csaf.path
                    ),
                ));
            }
        }
    }

    // -- the optional reproducibility verdict
    let repro_evidence: Vec<&EvidenceRef> = manifest
        .evidence
        .iter()
        .filter(|e| e.role == "reproducibility")
        .collect();
    if manifest.reproducibility_included {
        if repro_evidence.len() != 1 {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                "compliance.json records a reproducibility verdict but the bundle carries no reproducibility.json evidence",
            ));
        }
        let repro = repro_evidence[0];
        if manifest.reproducibility_path.as_deref() != Some(repro.path.as_str())
            || manifest.reproducibility_sha256.as_deref() != Some(repro.sha256.as_str())
        {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                "compliance.json reproducibility reference disagrees with the reproducibility evidence entry",
            ));
        }
        let text = read_text(&root.join(&repro.path))?;
        tebako_json::parse(&text).map_err(|e| {
            err(
                EX_TEBAKO_COMPLIANCE,
                format!("reproducibility verdict '{}': {e}", repro.path),
            )
        })?;
    } else if !repro_evidence.is_empty() {
        return Err(err(
            EX_TEBAKO_COMPLIANCE,
            "compliance.json says no reproducibility verdict was included but the bundle carries one",
        ));
    }

    // -- signatures: allowed files, the signed/unsigned claim, both arms
    let mut allowed: BTreeSet<&str> = BTreeSet::new();
    allowed.insert("compliance.json");
    for evidence in &manifest.evidence {
        allowed.insert(evidence.path.as_str());
    }
    for sidecar in &manifest.sidecars {
        allowed.insert(sidecar.path.as_str());
    }
    for arm in &manifest.arms {
        allowed.insert(arm.path.as_str());
    }
    let mut required: Vec<String> = vec!["compliance.json".to_string()];
    required.extend(manifest.evidence.iter().map(|e| e.path.clone()));
    required.extend(manifest.sidecars.iter().map(|s| s.path.clone()));
    let signatures_verified = verify_signature_arms(
        root,
        &file_set,
        manifest.signed,
        manifest.signer_keyid.as_deref(),
        manifest.signer_pqc_keyid.as_deref(),
        &manifest.arms,
        &required,
        "compliance.json",
        keyring,
        verifier,
    )?;
    for file in &files {
        if !allowed.contains(file.as_str()) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!("unexpected file '{file}' in the bundle"),
            ));
        }
    }

    Ok(VerifyReport {
        root: root.to_path_buf(),
        evidence_files: manifest.evidence.len(),
        subjects: manifest.subjects.len(),
        components: inventory.component_count,
        sidecars: manifest.sidecars.len(),
        signatures_verified,
        signed: manifest.signed,
        vex_statements: statements.len(),
        affected: count_status("affected") as usize,
        not_affected: count_status("not_affected") as usize,
        under_investigation: count_status("under_investigation") as usize,
        provenance_source: manifest.provenance_source,
        advisories: ledger.entries.len(),
        cra_pack: None,
        cbom: count_role("cbom") == 1,
        sbom: !sbom_paths.is_empty(),
        sbom_aggregate,
        sbom_layers: sbom_layers.into_iter().collect(),
        csaf: count_role("csaf") == 1,
        reproducibility: manifest.reproducibility_included,
        generated_at: manifest_doc
            .find("generated_at")
            .and_then(Value::as_string)
            .unwrap_or_default(),
        manifest_sha256: crate::evidence::sha256_hex(manifest_text.as_bytes()),
        subject_identities: manifest
            .subjects
            .iter()
            .map(|subject| {
                (
                    subject.role.clone(),
                    subject.name.clone(),
                    subject.version.clone(),
                    subject.purl.clone(),
                    subject.sha256.clone(),
                )
            })
            .collect(),
    })
}

/// Verify a signed/unsigned claim and its detached classical/PQC arms
/// over `required` targets (spec 45 §6 step 9) — shared by the compliance
/// bundle verifier and the CRA technical-documentation pack verifier
/// (`crate::cra`). `manifest` is the manifest file name named in the
/// findings (`compliance.json`, `cra-pack.json`).
#[allow(clippy::too_many_arguments)]
pub fn verify_signature_arms(
    root: &Path,
    files: &BTreeSet<&str>,
    signed: bool,
    signer_keyid: Option<&str>,
    signer_pqc_keyid: Option<&str>,
    arms: &[ArmRef],
    required: &[String],
    manifest: &str,
    keyring: &dyn KeyringSource,
    verifier: &dyn SignatureVerifier,
) -> Result<usize, VerifyError> {
    if !signed {
        for file in files {
            if file.ends_with(".asc") {
                return Err(err(
                    EX_TEBAKO_SIGNATURE,
                    format!(
                        "bundle claims signed: false but carries signature file '{file}' — refusing to call an unsigned bundle signed or ignore a signature"
                    ),
                ));
            }
        }
        if signer_keyid.is_some() || signer_pqc_keyid.is_some() {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                format!("{manifest} claims signed: false but records a signer"),
            ));
        }
        if !arms.is_empty() {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "{manifest} claims signed: false but declares {} signature arm(s)",
                    arms.len()
                ),
            ));
        }
        return Ok(0);
    }
    let Some(signer_keyid) = signer_keyid else {
        return Err(err(
            EX_TEBAKO_SIGNATURE,
            format!("{manifest} claims signed: true but records no signer"),
        ));
    };
    if signer_keyid.trim().is_empty() {
        return Err(err(
            EX_TEBAKO_SIGNATURE,
            format!("{manifest} claims signed: true but the signer keyid is empty"),
        ));
    }
    if arms.is_empty() {
        return Err(err(
            EX_TEBAKO_SIGNATURE,
            format!("{manifest} claims signed: true but declares no signature arms"),
        ));
    }
    // duplicate (arm, covers) pairs are a manifest error
    let mut seen_arms: BTreeSet<(&str, &str)> = BTreeSet::new();
    for arm in arms {
        if !seen_arms.insert((arm.arm.as_str(), arm.covers.as_str())) {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "{manifest}: duplicate {} signature arm for '{}'",
                    arm.arm, arm.covers
                ),
            ));
        }
    }
    for target in required {
        let has = |kind: &str| {
            arms.iter()
                .any(|entry| entry.arm == kind && entry.covers == *target)
        };
        if !has("classical") {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "{manifest} claims signed: true but '{target}' has no classical signature arm"
                ),
            ));
        }
        if signer_pqc_keyid.is_some() && !has("pqc") {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                format!("{manifest} records a PQC signer but '{target}' has no PQC signature arm"),
            ));
        }
    }
    for arm in arms {
        let expected_keyid = if arm.arm == "classical" {
            Some(signer_keyid)
        } else {
            signer_pqc_keyid
        };
        match expected_keyid {
            Some(keyid) if arm.keyid.eq_ignore_ascii_case(keyid) => {}
            Some(keyid) => {
                return Err(err(
                    EX_TEBAKO_COMPLIANCE,
                    format!(
                        "signature arm '{}' declares keyid {} but the {} signer is {keyid}",
                        arm.path, arm.keyid, arm.arm
                    ),
                ))
            }
            None => {
                return Err(err(
                    EX_TEBAKO_COMPLIANCE,
                    format!(
                        "signature arm '{}' is a PQC arm but {manifest} records no PQC signer",
                        arm.path
                    ),
                ))
            }
        }
        if !required.contains(&arm.covers) {
            return Err(err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "signature arm '{}' covers '{}' which is not a manifest, evidence, or sidecar file",
                    arm.path, arm.covers
                ),
            ));
        }
        if !files.contains(arm.path.as_str()) {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "{manifest} claims signed: true but signature file '{}' is missing",
                    arm.path
                ),
            ));
        }
    }
    let keyring = keyring.keyring().map_err(|e| {
        err(
            EX_TEBAKO_SIGNATURE,
            format!("cannot load the trusted keyring: {e}"),
        )
    })?;
    let mut signatures_verified = 0usize;
    for arm in arms {
        let target = std::fs::read(root.join(&arm.covers)).map_err(|e| {
            err(
                EX_TEBAKO_COMPLIANCE,
                format!(
                    "cannot read '{}' for signature verification: {e}",
                    arm.covers
                ),
            )
        })?;
        let signature = std::fs::read(root.join(&arm.path)).map_err(|e| {
            err(
                EX_TEBAKO_SIGNATURE,
                format!("cannot read signature '{}': {e}", arm.path),
            )
        })?;
        match verifier.verify_detached(&keyring, &target, &signature) {
            Ok(SigVerdict::Trusted { .. }) => signatures_verified += 1,
            Ok(SigVerdict::Untrusted(keyid)) => {
                return Err(err(
                    EX_TEBAKO_SIGNATURE,
                    format!(
                        "signature '{}' over '{}' is signed by an untrusted key (keyid {keyid}) — add the signer's public key as a trusted anchor (`--anchors`, or `tebako keys import` into the store keyring)",
                        arm.path, arm.covers
                    ),
                ))
            }
            Ok(SigVerdict::Invalid(_)) => {
                return Err(err(
                    EX_TEBAKO_SIGNATURE,
                    format!(
                        "signature '{}' over '{}' is invalid (forged or the covered bytes changed)",
                        arm.path, arm.covers
                    ),
                ))
            }
            Err(e) => {
                return Err(err(
                    EX_TEBAKO_SIGNATURE,
                    format!(
                        "signature '{}' over '{}' cannot be checked: {e}",
                        arm.path, arm.covers
                    ),
                ))
            }
        }
    }
    Ok(signatures_verified)
}
