//! CSAF 2.0 advisory export alongside OpenVEX (spec 53 §4): the seen-CVE
//! ledger rendered as a machine-readable CSAF 2.0 VEX profile document
//! (`document.category: csaf_vex`) over a component inventory.
//!
//! One owner of the advisory grammar: this module renders the ledger
//! (the same `AdvisoryEntry` set the OpenVEX derivation reads) into a
//! CSAF 2.0 document, and validates any CSAF 2.0 document's structural
//! gate (the compliance bundle's `csaf.json` evidence is checked through
//! [`validate`]). The Article 14 incident CSAF document lives beside it
//! in `incident.rs` — same format, different subject (the reporting
//! clock, not the ledger).
//!
//! The status mapping is the OpenVEX mapping's mirror (spec 45 §5, spec
//! 53 §4): `open` / `quarantined` / `yanked` → `known_affected`;
//! `fixed-in-pin` → `fixed`; `not-applicable` → `known_not_affected`
//! with a CSAF `flags` entry carrying the same justification keyword
//! rule the OpenVEX document uses; `under-investigation` →
//! `under_investigation`. Fail-closed: an entry whose `(component, pin)`
//! does not resolve to an inventory product is a named error — the CSAF
//! document never names a product the inventory does not describe.

use tebako_json::Value;

use crate::error::{invalid, AdvisoryError};
use crate::model::{AdvisoryEntry, AdvisoryStatus};
use crate::vex::derive_justification;

/// The CSAF document category for a VEX profile document.
pub const CSAF_CATEGORY_VEX: &str = "csaf_vex";
/// The CSAF document category for a security advisory (the Article 14
/// incident document).
pub const CSAF_CATEGORY_ADVISORY: &str = "csaf_security_advisory";
/// The CSAF specification version this module writes and reads.
pub const CSAF_VERSION: &str = "2.0";

/// One product of the inventory the CSAF product tree describes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsafProduct {
    pub name: String,
    pub version: String,
    pub purl: String,
}

impl CsafProduct {
    /// The product id used in the product tree and the product status:
    /// the purl (always a `pkg:` URL for an SBOM component).
    pub fn product_id(&self) -> &str {
        &self.purl
    }
}

fn jstr(value: &str) -> Value {
    Value::String(value.to_string())
}

fn jobj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(
        pairs
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
    )
}

fn jarr(items: Vec<Value>) -> Value {
    Value::Array(items)
}

/// Extract the product inventory from an emitted CycloneDX 1.6 SBOM (the
/// `metadata.component` subject plus every `components[]` entry): the
/// product set a CSAF document describes. A component without a purl
/// has no product id and is skipped loudly by the caller's count; the
/// subject must carry one.
pub fn products_from_cyclonedx(doc: &Value) -> Result<Vec<CsafProduct>, AdvisoryError> {
    let ctx = "CycloneDX SBOM";
    let bom_format = doc
        .find("bomFormat")
        .and_then(Value::as_string)
        .ok_or_else(|| invalid(ctx, "missing bomFormat — not a CycloneDX document"))?;
    if bom_format != "CycloneDX" {
        return Err(invalid(
            ctx,
            format!("bomFormat '{bom_format}' is not CycloneDX"),
        ));
    }
    let mut products: Vec<CsafProduct> = Vec::new();
    let mut push = |component: &Value, what: &str| -> Result<(), AdvisoryError> {
        let name = need_string(component, "name", what)?;
        let version = need_string(component, "version", what)?;
        let purl = need_string(component, "purl", what)?;
        if !products.iter().any(|existing| existing.purl == purl) {
            products.push(CsafProduct {
                name,
                version,
                purl,
            });
        }
        Ok(())
    };
    let metadata = need_object(doc, "metadata", ctx)?;
    let subject = need_object(metadata, "component", "CycloneDX SBOM metadata")?;
    push(subject, "CycloneDX SBOM metadata.component")?;
    if let Some(value) = doc.find("components") {
        let Value::Array(components) = value else {
            return Err(invalid(ctx, "components must be an array"));
        };
        for (i, component) in components.iter().enumerate() {
            push(component, &format!("CycloneDX SBOM components[{i}]"))?;
        }
    }
    Ok(products)
}

/// The CSAF id system name for an advisory id.
fn id_system(id: &str) -> &'static str {
    if id.starts_with("CVE-") {
        "CVE"
    } else if id.starts_with("GHSA-") {
        "GHSA"
    } else if id.starts_with("OSV-") {
        "OSV"
    } else {
        "tebako"
    }
}

fn slug(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_string()
}

fn date_compact(as_of: &str) -> String {
    as_of
        .chars()
        .filter(|c| c.is_ascii_digit())
        .take(8)
        .collect()
}

/// Render the CSAF 2.0 advisory document for the ledger over an
/// inventory. Deterministic: a pure function of the ledger, the
/// inventory and the as-of stamp.
pub fn csaf_advisory_document(
    ledger: &crate::ledger::Ledger,
    products: &[CsafProduct],
    as_of: &str,
    title: &str,
    publisher: &str,
    namespace: &str,
) -> Result<String, AdvisoryError> {
    if crate::incident::parse_rfc3339(as_of).is_none() {
        return Err(invalid(
            "CSAF document",
            format!("as-of timestamp '{as_of}' is not an RFC 3339 UTC timestamp"),
        ));
    }
    if !namespace.contains(':') {
        return Err(invalid(
            "CSAF document",
            format!("publisher namespace '{namespace}' is not an absolute URI (CSAF requires one)"),
        ));
    }
    let mut docs: Vec<&AdvisoryEntry> = ledger.entries.iter().collect();
    docs.sort_by(|a, b| {
        a.id.cmp(&b.id)
            .then(a.component.cmp(&b.component))
            .then(a.pin.cmp(&b.pin))
    });

    // -- the product tree: one branch per distinct inventory product
    let mut tree_products: Vec<&CsafProduct> = Vec::new();
    for product in products {
        if !tree_products
            .iter()
            .any(|existing| existing.purl == product.purl)
        {
            tree_products.push(product);
        }
    }
    tree_products.sort_by(|a, b| a.purl.cmp(&b.purl));
    let branches: Vec<Value> = tree_products
        .iter()
        .map(|product| {
            jobj(vec![
                ("category", jstr("product_name")),
                (
                    "name",
                    jstr(&format!("{} {}", product.name, product.version)),
                ),
                (
                    "product",
                    jobj(vec![
                        ("name", jstr(&product.name)),
                        ("product_id", jstr(&product.purl)),
                        (
                            "product_identification_helper",
                            jobj(vec![("purl", jstr(&product.purl))]),
                        ),
                    ]),
                ),
            ])
        })
        .collect();

    // -- one CSAF vulnerability per advisory id (the OpenVEX derivation
    //    emits one statement per ledger entry; CSAF groups by advisory)
    let mut groups: Vec<(String, Vec<&AdvisoryEntry>)> = Vec::new();
    for entry in &docs {
        match groups.iter_mut().find(|(id, _)| id == &entry.id) {
            Some((_, entries)) => entries.push(entry),
            None => groups.push((entry.id.clone(), vec![entry])),
        }
    }
    let mut vulnerabilities = Vec::new();
    for (id, entries) in &groups {
        let first = entries[0];
        let mut vuln: Vec<(&str, Value)> = Vec::new();
        if id.starts_with("CVE-") {
            vuln.push(("cve", jstr(id)));
        }
        let mut ids: Vec<Value> = Vec::new();
        if !id.starts_with("CVE-") {
            ids.push(jobj(vec![
                ("system_name", jstr(id_system(id))),
                ("text", jstr(id)),
            ]));
        }
        for alias in &first.aliases {
            ids.push(jobj(vec![
                ("system_name", jstr(id_system(alias))),
                ("text", jstr(alias)),
            ]));
        }
        if !ids.is_empty() {
            vuln.push(("ids", jarr(ids)));
        }
        let title_text = first
            .summary
            .clone()
            .unwrap_or_else(|| format!("{} in {}", id, first.component));
        vuln.push(("title", jstr(&title_text)));
        let description = first
            .summary
            .clone()
            .unwrap_or_else(|| format!("{} affects {}", id, first.component));
        vuln.push((
            "notes",
            jarr(vec![jobj(vec![
                ("category", jstr("description")),
                ("text", jstr(&description)),
                ("title", jstr("Summary")),
            ])]),
        ));

        let mut known_affected: Vec<Value> = Vec::new();
        let mut known_not_affected: Vec<Value> = Vec::new();
        let mut fixed: Vec<Value> = Vec::new();
        let mut under_investigation: Vec<Value> = Vec::new();
        let mut flags: Vec<Value> = Vec::new();
        let mut remediations: Vec<Value> = Vec::new();
        let mut threats: Vec<Value> = Vec::new();
        for entry in entries {
            let product = products
                .iter()
                .find(|p| p.name == entry.component && p.version == entry.pin)
                .ok_or_else(|| {
                    invalid(
                        "CSAF document",
                        format!(
                            "advisory entry '{}' pins component '{}' at '{}' which is not present in the inventory",
                            entry.id, entry.component, entry.pin
                        ),
                    )
                })?;
            let purl = jstr(product.product_id());
            match entry.status {
                AdvisoryStatus::Open | AdvisoryStatus::Quarantined | AdvisoryStatus::Yanked => {
                    known_affected.push(purl.clone());
                    remediations.push(jobj(vec![
                        ("category", jstr("vendor_fix")),
                        ("details", jstr(&entry.remediation)),
                        ("product_ids", jarr(vec![purl.clone()])),
                    ]));
                    threats.push(jobj(vec![
                        ("category", jstr("impact")),
                        (
                            "details",
                            jstr(&format!(
                                "severity: {}; status: {}",
                                entry.severity,
                                entry.status.as_str()
                            )),
                        ),
                        ("product_ids", jarr(vec![purl])),
                    ]));
                }
                AdvisoryStatus::FixedInPin => {
                    fixed.push(purl.clone());
                    let fixed_in = entry.fixed_in.clone().unwrap_or_default();
                    remediations.push(jobj(vec![
                        ("category", jstr("vendor_fix")),
                        (
                            "details",
                            jstr(&format!(
                                "{} (fixed in {}; advisory ledger status fixed-in-pin)",
                                entry.remediation, fixed_in
                            )),
                        ),
                        ("product_ids", jarr(vec![purl])),
                    ]));
                }
                AdvisoryStatus::NotApplicable => {
                    known_not_affected.push(purl.clone());
                    let evidence = entry.evidence.clone().unwrap_or_default();
                    let justification = derive_justification(&evidence);
                    flags.push(jobj(vec![
                        ("label", jstr(justification)),
                        ("name", jstr(justification)),
                        ("product_ids", jarr(vec![purl.clone()])),
                        (
                            "text",
                            jstr(&format!(
                                "{evidence} (component {} at pin {}; advisory ledger status not-applicable; rule {justification})",
                                entry.component, entry.pin
                            )),
                        ),
                    ]));
                }
                AdvisoryStatus::UnderInvestigation => {
                    under_investigation.push(purl.clone());
                    threats.push(jobj(vec![
                        ("category", jstr("impact")),
                        (
                            "details",
                            jstr(&format!(
                                "under investigation: component {} at pin {} — {}",
                                entry.component, entry.pin, entry.remediation
                            )),
                        ),
                        ("product_ids", jarr(vec![purl])),
                    ]));
                }
            }
        }
        let mut status: Vec<(&str, Value)> = Vec::new();
        if !known_affected.is_empty() {
            status.push(("known_affected", jarr(known_affected)));
        }
        if !known_not_affected.is_empty() {
            status.push(("known_not_affected", jarr(known_not_affected)));
        }
        if !fixed.is_empty() {
            status.push(("fixed", jarr(fixed)));
        }
        if !under_investigation.is_empty() {
            status.push(("under_investigation", jarr(under_investigation)));
        }
        vuln.push(("product_status", jobj(status)));
        if !flags.is_empty() {
            vuln.push(("flags", jarr(flags)));
        }
        if !remediations.is_empty() {
            vuln.push(("remediations", jarr(remediations)));
        }
        if !threats.is_empty() {
            vuln.push(("threats", jarr(threats)));
        }
        if !first.references.is_empty() {
            let urls: Vec<Value> = first
                .references
                .iter()
                .map(|url| {
                    jobj(vec![
                        ("category", jstr("external")),
                        ("summary", jstr("Advisory reference")),
                        ("url", jstr(url)),
                    ])
                })
                .collect();
            vuln.push(("references", jarr(urls)));
        }
        vulnerabilities.push(jobj(vuln));
    }

    let doc_id = format!(
        "{}-vex-{}",
        slug(publisher).if_empty("tebako"),
        date_compact(as_of)
    );
    let document = jobj(vec![
        ("category", jstr(CSAF_CATEGORY_VEX)),
        ("csaf_version", jstr(CSAF_VERSION)),
        ("title", jstr(title)),
        (
            "publisher",
            jobj(vec![
                ("category", jstr("vendor")),
                ("name", jstr(publisher)),
                ("namespace", jstr(namespace)),
            ]),
        ),
        (
            "tracking",
            jobj(vec![
                ("current_release_date", jstr(as_of)),
                ("id", jstr(&doc_id)),
                ("initial_release_date", jstr(as_of)),
                (
                    "revision_history",
                    jarr(vec![jobj(vec![
                        ("date", jstr(as_of)),
                        ("number", jstr("1")),
                        ("summary", jstr("Advisory ledger VEX export as issued")),
                    ])]),
                ),
                ("status", jstr("final")),
                ("version", jstr("1")),
            ]),
        ),
        (
            "distribution",
            jobj(vec![("tlp", jobj(vec![("label", jstr("WHITE"))]))]),
        ),
        (
            "notes",
            jarr(vec![jobj(vec![
                ("category", jstr("description")),
                (
                    "text",
                    jstr(
                        "CSAF 2.0 VEX profile document derived mechanically from the tebako advisory ledger over the inventory's products; the OpenVEX 0.2.0 twin is the same ledger rendered as statements.",
                    ),
                ),
                ("title", jstr("Advisory ledger VEX export")),
            ])]),
        ),
    ]);
    let mut top: Vec<(&str, Value)> = vec![
        ("document", document),
        ("product_tree", jobj(vec![("branches", jarr(branches))])),
    ];
    if !vulnerabilities.is_empty() {
        top.push(("vulnerabilities", jarr(vulnerabilities)));
    }
    let mut out = tebako_json::to_string(&jobj(top));
    out.push('\n');
    Ok(out)
}

trait IfEmpty {
    fn if_empty(self, fallback: &str) -> String;
}

impl IfEmpty for String {
    fn if_empty(self, fallback: &str) -> String {
        if self.is_empty() {
            fallback.to_string()
        } else {
            self
        }
    }
}

// ---------------------------------------------------------------------
// Structural validation (the CSAF 2.0 gate)
// ---------------------------------------------------------------------

/// The verified CSAF document summary: what a consumer reads off a
/// validated CSAF 2.0 document.
#[derive(Debug, Clone, Default)]
pub struct CsafSummary {
    pub category: String,
    pub csaf_version: String,
    pub tracking_id: String,
    pub product_ids: Vec<String>,
    pub vulnerabilities: Vec<CsafVulnerability>,
}

/// One CSAF vulnerability's id and per-status product ids.
#[derive(Debug, Clone, Default)]
pub struct CsafVulnerability {
    pub id: String,
    pub known_affected: Vec<String>,
    pub known_not_affected: Vec<String>,
    pub fixed: Vec<String>,
    pub under_investigation: Vec<String>,
}

impl CsafSummary {
    /// Every product status row, by CSAF status name.
    pub fn count(&self, status: &str) -> usize {
        self.vulnerabilities
            .iter()
            .map(|v| match status {
                "known_affected" => v.known_affected.len(),
                "known_not_affected" => v.known_not_affected.len(),
                "fixed" => v.fixed.len(),
                "under_investigation" => v.under_investigation.len(),
                _ => 0,
            })
            .sum()
    }
}

fn need_string(v: &Value, key: &str, ctx: &str) -> Result<String, AdvisoryError> {
    let value = v
        .find(key)
        .and_then(Value::as_string)
        .ok_or_else(|| invalid(ctx, format!("missing string field '{key}'")))?;
    if value.trim().is_empty() {
        return Err(invalid(ctx, format!("field '{key}' is empty")));
    }
    Ok(value)
}

fn need_object<'a>(v: &'a Value, key: &str, ctx: &str) -> Result<&'a Value, AdvisoryError> {
    match v.find(key) {
        Some(value @ Value::Object(_)) => Ok(value),
        _ => Err(invalid(ctx, format!("missing object field '{key}'"))),
    }
}

fn need_array<'a>(v: &'a Value, key: &str, ctx: &str) -> Result<&'a Vec<Value>, AdvisoryError> {
    match v.find(key) {
        Some(Value::Array(items)) => Ok(items),
        _ => Err(invalid(ctx, format!("missing array field '{key}'"))),
    }
}

fn string_array(v: &Value, key: &str, ctx: &str) -> Result<Vec<String>, AdvisoryError> {
    let items = need_array(v, key, ctx)?;
    let mut out = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let text = item
            .as_string()
            .ok_or_else(|| invalid(ctx, format!("{key}[{i}] must be a string")))?;
        if text.trim().is_empty() {
            return Err(invalid(ctx, format!("{key}[{i}] is empty")));
        }
        out.push(text);
    }
    Ok(out)
}

fn collect_branch(branch: &Value, ids: &mut Vec<String>) -> Result<(), AdvisoryError> {
    if let Some(product) = branch.find("product") {
        let id = need_string(product, "product_id", "CSAF product_tree product")?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if let Some(Value::Array(children)) = branch.find("branches") {
        for child in children {
            collect_branch(child, ids)?;
        }
    }
    Ok(())
}

/// The structural CSAF 2.0 gate: document metadata, tracking, product
/// tree and the product-status → product-tree cross references. Fail
/// closed with a named error string.
pub fn validate(doc: &Value) -> Result<CsafSummary, AdvisoryError> {
    let ctx = "CSAF document";
    let document = need_object(doc, "document", ctx)?;
    let category = need_string(document, "category", "CSAF document")?;
    if category != CSAF_CATEGORY_VEX
        && category != CSAF_CATEGORY_ADVISORY
        && category != "csaf_base"
        && category != "csaf_security_incident_response"
        && category != "csaf_withdrawn"
        && category != "csaf_superseded"
    {
        return Err(invalid(
            ctx,
            format!("document.category '{category}' is not a CSAF 2.0 category"),
        ));
    }
    let csaf_version = need_string(document, "csaf_version", "CSAF document")?;
    if csaf_version != CSAF_VERSION {
        return Err(invalid(
            ctx,
            format!("document.csaf_version is '{csaf_version}', expected '{CSAF_VERSION}'"),
        ));
    }
    need_string(document, "title", "CSAF document")?;
    let publisher = need_object(document, "publisher", "CSAF document")?;
    need_string(publisher, "name", "CSAF document publisher")?;
    let namespace = need_string(publisher, "namespace", "CSAF document publisher")?;
    if !namespace.contains(':') {
        return Err(invalid(
            ctx,
            format!("publisher.namespace '{namespace}' is not an absolute URI"),
        ));
    }
    let tracking = need_object(document, "tracking", "CSAF document")?;
    let tracking_id = need_string(tracking, "id", "CSAF document tracking")?;
    need_string(tracking, "current_release_date", "CSAF document tracking")?;
    need_string(tracking, "initial_release_date", "CSAF document tracking")?;
    let status = need_string(tracking, "status", "CSAF document tracking")?;
    if !matches!(status.as_str(), "draft" | "interim" | "final" | "review") {
        return Err(invalid(
            ctx,
            format!("tracking.status '{status}' is not a CSAF 2.0 tracking status"),
        ));
    }
    let version = need_string(tracking, "version", "CSAF document tracking")?;
    let history = need_array(tracking, "revision_history", "CSAF document tracking")?;
    if history.is_empty() {
        return Err(invalid(ctx, "tracking.revision_history is empty"));
    }
    let mut numbers = Vec::new();
    for (i, entry) in history.iter().enumerate() {
        let ictx = format!("{ctx}: tracking.revision_history[{i}]");
        need_string(entry, "date", &ictx)?;
        numbers.push(need_string(entry, "number", &ictx)?);
        need_string(entry, "summary", &ictx)?;
    }
    // CSAF rule 6.1.16: the document version must match the most recent
    // revision-history number.
    if numbers.last().map(String::as_str) != Some(version.as_str()) {
        return Err(invalid(
            ctx,
            format!(
                "tracking.version '{version}' does not match the most recent revision_history number '{}'",
                numbers.last().cloned().unwrap_or_default()
            ),
        ));
    }
    if let Some(distribution) = document.find("distribution") {
        let tlp = need_object(distribution, "tlp", "CSAF document distribution")?;
        let label = need_string(tlp, "label", "CSAF document distribution.tlp")?;
        if !matches!(label.as_str(), "WHITE" | "GREEN" | "AMBER" | "RED") {
            return Err(invalid(
                ctx,
                format!("distribution.tlp.label '{label}' is not a CSAF TLP label"),
            ));
        }
    }

    // -- the product tree
    let product_tree = need_object(doc, "product_tree", ctx)?;
    let mut product_ids: Vec<String> = Vec::new();
    if let Some(Value::Array(branches)) = product_tree.find("branches") {
        for branch in branches {
            collect_branch(branch, &mut product_ids)?;
        }
    }
    if let Some(Value::Array(names)) = product_tree.find("full_product_names") {
        for name in names {
            let id = need_string(name, "product_id", "CSAF product_tree full_product_names")?;
            if !product_ids.contains(&id) {
                product_ids.push(id);
            }
        }
    }
    if product_ids.is_empty() {
        return Err(invalid(
            ctx,
            "product_tree defines no product (a CSAF document names its products)",
        ));
    }

    // -- vulnerabilities + the product_status cross reference
    let mut vulnerabilities = Vec::new();
    if let Some(value) = doc.find("vulnerabilities") {
        let Value::Array(items) = value else {
            return Err(invalid(ctx, "vulnerabilities must be an array"));
        };
        for (i, item) in items.iter().enumerate() {
            let ictx = format!("{ctx}: vulnerabilities[{i}]");
            let mut vuln = CsafVulnerability::default();
            if let Some(cve) = item.find("cve").and_then(Value::as_string) {
                if !cve.starts_with("CVE-") {
                    return Err(invalid(&ictx, format!("cve '{cve}' is not a CVE id")));
                }
                vuln.id = cve;
            } else if let Some(ids) = item.find("ids") {
                let Value::Array(ids) = ids else {
                    return Err(invalid(&ictx, "ids must be an array"));
                };
                if ids.is_empty() {
                    return Err(invalid(&ictx, "ids[] is empty"));
                }
                for id in ids {
                    need_string(id, "system_name", &ictx)?;
                    let text = need_string(id, "text", &ictx)?;
                    if vuln.id.is_empty() {
                        vuln.id = text;
                    }
                }
            } else {
                return Err(invalid(
                    &ictx,
                    "a vulnerability carries neither cve nor ids (CSAF requires one)",
                ));
            }
            let product_status = need_object(item, "product_status", &ictx)?;
            let Value::Object(statuses) = product_status else {
                unreachable!("need_object returned an object");
            };
            if statuses.is_empty() {
                return Err(invalid(&ictx, "product_status is empty"));
            }
            for (status, _) in statuses {
                let list = string_array(product_status, status, &ictx)?;
                for id in &list {
                    if !product_ids.contains(id) {
                        return Err(invalid(
                            &ictx,
                            format!(
                                "product_status.{status} references product '{id}' which the product_tree does not define"
                            ),
                        ));
                    }
                }
                match status.as_str() {
                    "known_affected" => vuln.known_affected = list,
                    "known_not_affected" => vuln.known_not_affected = list,
                    "fixed" => vuln.fixed = list,
                    "under_investigation" => vuln.under_investigation = list,
                    "unknown" | "first_affected" | "first_fixed" | "known_fixed"
                    | "last_affected" | "recommended" => {}
                    other => {
                        return Err(invalid(
                            &ictx,
                            format!(
                                "product_status key '{other}' is not a CSAF 2.0 product status"
                            ),
                        ))
                    }
                }
            }
            if let Some(flags) = item.find("flags") {
                let Value::Array(flags) = flags else {
                    return Err(invalid(&ictx, "flags must be an array"));
                };
                for flag in flags {
                    let label = need_string(flag, "label", &ictx)?;
                    if !CSAF_FLAG_LABELS.contains(&label.as_str()) {
                        return Err(invalid(
                            &ictx,
                            format!("flags label '{label}' is not a CSAF 2.0 flag label"),
                        ));
                    }
                    for id in string_array(flag, "product_ids", &ictx)? {
                        if !product_ids.contains(&id) {
                            return Err(invalid(
                                &ictx,
                                format!(
                                    "flags reference product '{id}' which the product_tree does not define"
                                ),
                            ));
                        }
                    }
                }
            }
            vulnerabilities.push(vuln);
        }
    }
    Ok(CsafSummary {
        category,
        csaf_version,
        tracking_id,
        product_ids,
        vulnerabilities,
    })
}

/// The CSAF 2.0 flag labels (the VEX justification vocabulary under the
/// CSAF spelling).
pub const CSAF_FLAG_LABELS: [&str; 6] = [
    "component_not_present",
    "vulnerable_code_not_present",
    "vulnerable_code_not_in_execute_path",
    "vulnerable_code_cannot_be_controlled_by_adversary",
    "inline_mitigations_already_exist",
    "vulnerable_code_not_under_attack",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ledger::Ledger;
    use crate::model::{AdvisoryStatus, Severity};

    fn ledger() -> Ledger {
        Ledger {
            schema_version: Some(1),
            entries: vec![
                AdvisoryEntry {
                    id: "CVE-2026-0001".to_string(),
                    aliases: vec!["GHSA-aaaa-bbbb-cccc".to_string()],
                    component: "botan".to_string(),
                    pin: "3.14.1".to_string(),
                    severity: Severity::High,
                    status: AdvisoryStatus::Open,
                    fixed_in: None,
                    remediation: "upgrade botan to 3.15.0".to_string(),
                    evidence: None,
                    summary: Some("use-after-free in botan".to_string()),
                    references: vec!["https://example.com/advisory/1".to_string()],
                },
                AdvisoryEntry {
                    id: "GHSA-dddd-eeee-ffff".to_string(),
                    aliases: Vec::new(),
                    component: "zlib".to_string(),
                    pin: "1.3.1".to_string(),
                    severity: Severity::Low,
                    status: AdvisoryStatus::NotApplicable,
                    fixed_in: None,
                    remediation: "no action".to_string(),
                    evidence: Some(
                        "the vulnerable code is not reachable from the shipped build".to_string(),
                    ),
                    summary: None,
                    references: Vec::new(),
                },
            ],
        }
    }

    fn products() -> Vec<CsafProduct> {
        vec![
            CsafProduct {
                name: "botan".to_string(),
                version: "3.14.1".to_string(),
                purl: "pkg:cargo/botan@3.14.1".to_string(),
            },
            CsafProduct {
                name: "zlib".to_string(),
                version: "1.3.1".to_string(),
                purl: "pkg:generic/zlib@1.3.1".to_string(),
            },
        ]
    }

    #[test]
    fn the_csaf_document_validates_and_maps_every_status() {
        let text = csaf_advisory_document(
            &ledger(),
            &products(),
            "2027-01-01T00:00:00Z",
            "tebako advisory ledger",
            "tebako",
            "https://tebako.org",
        )
        .unwrap();
        let doc = tebako_json::parse(&text).unwrap();
        let summary = validate(&doc).unwrap();
        assert_eq!(summary.category, "csaf_vex");
        assert_eq!(summary.csaf_version, "2.0");
        assert_eq!(summary.tracking_id, "tebako-vex-20270101");
        assert_eq!(summary.product_ids.len(), 2);
        assert_eq!(summary.vulnerabilities.len(), 2);
        assert_eq!(summary.count("known_affected"), 1);
        assert_eq!(summary.count("known_not_affected"), 1);
        // the not-affected flag carries the OpenVEX justification label
        let flags = doc.find("vulnerabilities").unwrap();
        let Value::Array(items) = flags else {
            panic!("vulnerabilities must be an array");
        };
        let ghsa = items
            .iter()
            .find(|v| {
                v.find("ids")
                    .map(|ids| match ids {
                        Value::Array(list) => list.iter().any(|id| {
                            id.find("text").and_then(Value::as_string).as_deref()
                                == Some("GHSA-dddd-eeee-ffff")
                        }),
                        _ => false,
                    })
                    .unwrap_or(false)
            })
            .expect("the GHSA entry");
        let flag = ghsa
            .find("flags")
            .and_then(|f| match f {
                Value::Array(list) => list.first(),
                _ => None,
            })
            .expect("a flag");
        assert_eq!(
            flag.find("label").unwrap().as_string().unwrap(),
            "vulnerable_code_not_in_execute_path"
        );
        // deterministic
        let again = csaf_advisory_document(
            &ledger(),
            &products(),
            "2027-01-01T00:00:00Z",
            "tebako advisory ledger",
            "tebako",
            "https://tebako.org",
        )
        .unwrap();
        assert_eq!(text, again);
    }

    #[test]
    fn an_empty_ledger_is_a_valid_csaf_document() {
        let text = csaf_advisory_document(
            &Ledger::empty(),
            &products(),
            "2027-01-01T00:00:00Z",
            "tebako advisory ledger",
            "tebako",
            "https://tebako.org",
        )
        .unwrap();
        let doc = tebako_json::parse(&text).unwrap();
        let summary = validate(&doc).unwrap();
        assert_eq!(summary.vulnerabilities.len(), 0);
        assert_eq!(summary.product_ids.len(), 2);
    }

    #[test]
    fn an_entry_outside_the_inventory_is_a_named_error() {
        let mut l = ledger();
        l.entries[0].pin = "9.9.9".to_string();
        let e = csaf_advisory_document(
            &l,
            &products(),
            "2027-01-01T00:00:00Z",
            "t",
            "tebako",
            "https://tebako.org",
        )
        .unwrap_err();
        assert!(
            e.to_string().contains("not present in the inventory"),
            "{e}"
        );
    }

    #[test]
    fn a_status_reference_outside_the_product_tree_is_refused() {
        let text = csaf_advisory_document(
            &ledger(),
            &products(),
            "2027-01-01T00:00:00Z",
            "t",
            "tebako",
            "https://tebako.org",
        )
        .unwrap();
        let doc = tebako_json::parse(&text).unwrap();
        // drop the product tree's second branch → zlib's status row dangles
        let mut doc = doc;
        if let Value::Object(members) = &mut doc {
            for (key, value) in members.iter_mut() {
                if key == "product_tree" {
                    if let Value::Object(tree) = value {
                        for (k, v) in tree.iter_mut() {
                            if k == "branches" {
                                if let Value::Array(branches) = v {
                                    branches.pop();
                                }
                            }
                        }
                    }
                }
            }
        }
        let e = validate(&doc).unwrap_err();
        assert!(
            e.to_string().contains("product_tree does not define"),
            "{e}"
        );
    }
}
