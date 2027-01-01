//! The OpenVEX 0.2.0 derivation from the advisory ledger + a component
//! inventory (spec 45 §5, spec 53 §4). One owner: the compliance bundle's
//! `vex.json`, the `tebako advisory bundle` snapshot's VEX and the
//! standalone `tebako-advisory export` all render through this module —
//! one ledger, one status mapping, two standard serializations (the CSAF
//! 2.0 VEX profile document lives in `csaf.rs` and reads the same
//! status mapping).
//!
//! Every statement is mechanical: the status comes from the ledger
//! entry's `status`, the justification from the structured evidence text
//! (`derive_justification`, spec 45 §5.1), the product id from the
//! inventory's purl for the entry's `(component, pin)` — an entry that
//! names a component/version the inventory does not describe is a named
//! error, never a silent skip.

use std::collections::{BTreeMap, BTreeSet};

use sha2::Digest as _;
use tebako_json::Value as J;

use crate::error::{invalid, AdvisoryError};
use crate::ledger::Ledger;
use crate::model::{AdvisoryEntry, AdvisoryStatus};
use crate::vex::{derive_justification, OPENVEX_CONTEXT};

/// The component inventory the VEX product ids resolve against: every
/// `(name, version) -> purl` an SBOM describes.
#[derive(Debug, Default)]
pub struct Inventory {
    pub purls: BTreeSet<String>,
    pub by_name_version: BTreeMap<(String, String), String>,
    pub versions_by_name: BTreeMap<String, BTreeSet<String>>,
    pub component_count: usize,
}

impl Inventory {
    /// Register one inventory component. Two different purls for the same
    /// `name@version` are ambiguous VEX product identity — named refusal.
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

    /// The product id (purl) of an advisory entry's `(component, pin)`.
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

/// The vulnerability's canonical URL for a known id namespace.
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

fn s(value: &str) -> J {
    J::String(value.to_string())
}

fn jnum(value: u64) -> J {
    J::Number(value.to_string())
}

fn obj(pairs: Vec<(&str, J)>) -> J {
    J::Object(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// The OpenVEX `vulnerability` object of one advisory entry.
pub fn vulnerability_json(entry: &AdvisoryEntry) -> J {
    let mut members = vec![("name", s(&entry.id))];
    if let Some(url) = vulnerability_url(&entry.id) {
        members.push(("@id", s(&url)));
    }
    if !entry.aliases.is_empty() {
        members.push((
            "aliases",
            J::Array(entry.aliases.iter().map(|a| s(a)).collect()),
        ));
    }
    if let Some(summary) = &entry.summary {
        members.push(("description", s(summary)));
    }
    obj(members)
}

/// The mechanical ledger → OpenVEX statement derivation (spec 45 §5).
pub fn derive_vex_statements(
    ledger: &Ledger,
    inventory: &Inventory,
) -> Result<Vec<J>, AdvisoryError> {
    let mut entries: Vec<&AdvisoryEntry> = ledger.entries.iter().collect();
    entries.sort_by(|a, b| a.id.cmp(&b.id).then(a.component.cmp(&b.component)));
    let mut statements = Vec::with_capacity(entries.len());
    for entry in entries {
        let purl = inventory
            .resolve(entry)
            .map_err(|m| invalid("advisory ledger VEX derivation", m))?;
        let mut members: Vec<(&str, J)> = vec![
            ("vulnerability", vulnerability_json(entry)),
            ("products", J::Array(vec![obj(vec![("@id", s(&purl))])])),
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

/// The deterministic ordering key of one statement: (vulnerability id,
/// product id).
pub fn vex_statement_key(statement: &J) -> (String, String) {
    let vuln = statement
        .find("vulnerability")
        .and_then(|v| v.find("name"))
        .and_then(J::as_string)
        .unwrap_or_default();
    let product = statement
        .find("products")
        .and_then(|p| match p {
            J::Array(items) => items.first(),
            _ => None,
        })
        .and_then(|p| p.find("@id"))
        .and_then(J::as_string)
        .unwrap_or_default();
    (vuln, product)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = sha2::Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// The OpenVEX 0.2.0 document over one statement set. Deterministic: the
/// `@id` derives from the statements' own bytes.
pub fn vex_document(statements: Vec<J>, timestamp: &str) -> J {
    let digest = sha256_hex(tebako_json::to_line(&J::Array(statements.clone())).as_bytes());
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
        ("statements", J::Array(statements)),
    ])
}

/// Render the OpenVEX 0.2.0 document text (trailing newline) for a
/// statement set.
pub fn vex_document_text(statements: Vec<J>, timestamp: &str) -> String {
    let mut out = tebako_json::to_string(&vex_document(statements, timestamp));
    out.push('\n');
    out
}
