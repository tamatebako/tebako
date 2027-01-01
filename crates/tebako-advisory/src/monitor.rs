//! The advisory monitor core: merge the normalized advisories from every
//! feed, evaluate them against the pinned components, compute the status
//! transitions and render deterministic findings, ledger and issue-plan
//! documents.

use std::collections::BTreeSet;

use serde::Serialize;

use crate::error::{invalid, yaml_err, AdvisoryError};
use crate::feed::NormalizedAdvisory;
use crate::ledger::{issue_actions, update_ledger, IssueAction, Ledger};
use crate::model::{AdvisoriesFragment, AdvisoryBlock, AdvisoryEntry, AdvisoryStatus, Severity};
use crate::pins::PinsDocument;
use crate::version::Version;

struct Accum {
    component: String,
    ids: BTreeSet<String>,
    severity: Severity,
    summary: Option<String>,
    references: BTreeSet<String>,
    intervals: Vec<crate::version::Interval>,
    fixed_versions: BTreeSet<String>,
}

fn overlaps(a: &BTreeSet<String>, b: &BTreeSet<String>) -> bool {
    a.iter().any(|id| b.contains(id))
}

fn canonical_id(ids: &BTreeSet<String>) -> String {
    for prefix in ["CVE-", "GHSA-", "OSV-"] {
        if let Some(id) = ids.iter().find(|id| id.starts_with(prefix)) {
            return id.clone();
        }
    }
    ids.iter().next().cloned().unwrap_or_default()
}

/// Merge advisories that describe the same issue (matching component and a
/// shared CVE/OSV/GHSA alias) into one deterministic advisory.
pub fn merge_advisories(
    advisories: &[NormalizedAdvisory],
) -> Result<Vec<NormalizedAdvisory>, AdvisoryError> {
    let mut sorted = advisories.to_vec();
    sorted.sort_by(|a, b| {
        a.component
            .cmp(&b.component)
            .then_with(|| a.primary_id.cmp(&b.primary_id))
            .then_with(|| a.aliases.cmp(&b.aliases))
    });
    let mut accums: Vec<Accum> = Vec::new();
    for advisory in sorted {
        let mut ids = BTreeSet::new();
        ids.insert(advisory.primary_id.clone());
        for alias in &advisory.aliases {
            if !alias.trim().is_empty() {
                ids.insert(alias.clone());
            }
        }
        let existing = accums
            .iter_mut()
            .find(|acc| acc.component == advisory.component && overlaps(&acc.ids, &ids));
        match existing {
            Some(acc) => {
                acc.ids.extend(ids);
                acc.severity = acc.severity.max(advisory.severity);
                if acc.summary.is_none() {
                    acc.summary = advisory.summary;
                }
                acc.references.extend(advisory.references);
                acc.intervals.extend(advisory.intervals);
                acc.fixed_versions.extend(advisory.fixed_versions);
            }
            None => accums.push(Accum {
                component: advisory.component,
                ids,
                severity: advisory.severity,
                summary: advisory.summary,
                references: advisory.references.into_iter().collect(),
                intervals: advisory.intervals,
                fixed_versions: advisory.fixed_versions.into_iter().collect(),
            }),
        }
    }
    let mut merged: Vec<NormalizedAdvisory> = accums
        .into_iter()
        .map(|acc| {
            let id = canonical_id(&acc.ids);
            let aliases = acc
                .ids
                .iter()
                .filter(|candidate| **candidate != id)
                .cloned()
                .collect();
            NormalizedAdvisory {
                primary_id: id,
                aliases,
                component: acc.component,
                severity: acc.severity,
                summary: acc.summary,
                references: acc.references.into_iter().collect(),
                intervals: acc.intervals,
                fixed_versions: acc.fixed_versions.into_iter().collect(),
            }
        })
        .collect();
    merged.sort_by(|a, b| {
        a.component
            .cmp(&b.component)
            .then_with(|| a.primary_id.cmp(&b.primary_id))
    });
    Ok(merged)
}

fn fixed_versions_of(advisory: &NormalizedAdvisory) -> Result<Vec<Version>, AdvisoryError> {
    let context = format!("advisory {} fixed version", advisory.primary_id);
    let mut fixed: Vec<Version> = Vec::new();
    for raw in &advisory.fixed_versions {
        let parsed = Version::parse(raw, &context)?;
        if !fixed.contains(&parsed) {
            fixed.push(parsed);
        }
    }
    for interval in &advisory.intervals {
        if let Some(bound) = &interval.end {
            let parsed = bound.version().clone();
            if !fixed.contains(&parsed) {
                fixed.push(parsed);
            }
        }
    }
    Ok(fixed)
}

/// Evaluate merged advisories against the pins and the prior ledger.
pub fn evaluate(
    pins: &PinsDocument,
    advisories: &[NormalizedAdvisory],
    previous: &Ledger,
) -> Result<Vec<AdvisoryEntry>, AdvisoryError> {
    let mut findings = Vec::new();
    for advisory in advisories {
        let component = pins
            .component(&advisory.component)
            .filter(|c| c.name == advisory.component)
            .ok_or_else(|| {
                invalid(
                    "advisory evaluation",
                    format!(
                        "advisory '{}' names unknown component '{}'",
                        advisory.primary_id, advisory.component
                    ),
                )
            })?;
        let pin_version = Version::parse(
            &component.version,
            &format!("component '{}' pin", component.name),
        )?;
        let fixed = fixed_versions_of(advisory)?;
        let affected = advisory
            .intervals
            .iter()
            .any(|interval| interval.contains(&pin_version));
        let prior = previous.find_prior(&component.name, &advisory.primary_id, &advisory.aliases);
        let not_applicable_override = prior.filter(|entry| {
            entry.status == AdvisoryStatus::NotApplicable
                && entry.pin == component.version
                && entry
                    .evidence
                    .as_deref()
                    .map(|e| !e.trim().is_empty())
                    .unwrap_or(false)
        });

        if !component.linked {
            let evidence = component
                .not_linked_evidence
                .clone()
                .unwrap_or_else(|| "component is not linked into shipped artifacts".to_string());
            findings.push(AdvisoryEntry {
                id: advisory.primary_id.clone(),
                aliases: advisory.aliases.clone(),
                component: component.name.clone(),
                pin: component.version.clone(),
                severity: advisory.severity,
                status: AdvisoryStatus::NotApplicable,
                fixed_in: None,
                remediation: format!("no action: not applicable — {evidence}"),
                evidence: Some(evidence),
                summary: advisory.summary.clone(),
                references: advisory.references.clone(),
            });
        } else if let Some(prior) = not_applicable_override {
            let evidence = prior.evidence.clone().unwrap_or_default();
            findings.push(AdvisoryEntry {
                id: advisory.primary_id.clone(),
                aliases: advisory.aliases.clone(),
                component: component.name.clone(),
                pin: component.version.clone(),
                severity: advisory.severity,
                status: AdvisoryStatus::NotApplicable,
                fixed_in: None,
                remediation: format!("no action: not applicable — {evidence}"),
                evidence: Some(evidence),
                summary: advisory.summary.clone(),
                references: advisory.references.clone(),
            });
        } else if affected {
            let fixed_in = fixed
                .iter()
                .filter(|version| **version > pin_version)
                .min()
                .or_else(|| fixed.iter().max())
                .map(|version| version.as_str().to_string());
            let remediation = match &fixed_in {
                Some(fix) => format!(
                    "bump {} pin {} to {} or later",
                    component.name, component.version, fix
                ),
                None => format!(
                    "no fixed version is published for {} {} yet; assess reachability and either patch or record an evidence-backed not-applicable determination",
                    component.name, component.version
                ),
            };
            findings.push(AdvisoryEntry {
                id: advisory.primary_id.clone(),
                aliases: advisory.aliases.clone(),
                component: component.name.clone(),
                pin: component.version.clone(),
                severity: advisory.severity,
                status: AdvisoryStatus::Open,
                fixed_in,
                remediation,
                evidence: None,
                summary: advisory.summary.clone(),
                references: advisory.references.clone(),
            });
        } else {
            let fixed_at_or_before = fixed
                .iter()
                .filter(|version| **version <= pin_version)
                .max();
            match fixed_at_or_before {
                Some(fix) => {
                    let fixed_in = fix.as_str().to_string();
                    findings.push(AdvisoryEntry {
                        id: advisory.primary_id.clone(),
                        aliases: advisory.aliases.clone(),
                        component: component.name.clone(),
                        pin: component.version.clone(),
                        severity: advisory.severity,
                        status: AdvisoryStatus::FixedInPin,
                        remediation: format!(
                            "no action: pin {} is at or past the fix ({})",
                            component.version, fixed_in
                        ),
                        fixed_in: Some(fixed_in),
                        evidence: None,
                        summary: advisory.summary.clone(),
                        references: advisory.references.clone(),
                    });
                }
                None => {
                    let evidence = format!(
                        "pin {} is outside every affected version range for this advisory",
                        component.version
                    );
                    findings.push(AdvisoryEntry {
                        id: advisory.primary_id.clone(),
                        aliases: advisory.aliases.clone(),
                        component: component.name.clone(),
                        pin: component.version.clone(),
                        severity: advisory.severity,
                        status: AdvisoryStatus::NotApplicable,
                        fixed_in: None,
                        remediation: format!("no action: not applicable — {evidence}"),
                        evidence: Some(evidence),
                        summary: advisory.summary.clone(),
                        references: advisory.references.clone(),
                    });
                }
            }
        }
    }
    findings.sort_by(|a, b| a.component.cmp(&b.component).then_with(|| a.id.cmp(&b.id)));
    Ok(findings)
}

pub struct ScanResult {
    pub findings: Vec<AdvisoryEntry>,
    pub ledger: Ledger,
    pub issues: Vec<IssueAction>,
}

/// The scan core over an already-parsed advisory set: merge the
/// advisories that describe the same issue, evaluate them against the
/// pins and the prior ledger, validate every finding, and produce the
/// updated ledger and the issue plan.
pub fn scan_merged(
    pins: &PinsDocument,
    previous: &Ledger,
    advisories: &[NormalizedAdvisory],
    issue_label: &str,
) -> Result<ScanResult, AdvisoryError> {
    pins.validate()?;
    previous.validate()?;
    let merged = merge_advisories(advisories)?;
    let findings = evaluate(pins, &merged, previous)?;
    for (i, finding) in findings.iter().enumerate() {
        finding.validate(&format!("finding {i}"))?;
    }
    let ledger = update_ledger(previous, &findings)?;
    let issues = issue_actions(previous, &findings, issue_label);
    Ok(ScanResult {
        findings,
        ledger,
        issues,
    })
}

pub fn scan(
    pins: &PinsDocument,
    previous: &Ledger,
    advisories: &[NormalizedAdvisory],
    issue_label: &str,
) -> Result<ScanResult, AdvisoryError> {
    scan_merged(pins, previous, advisories, issue_label)
}

// ---------------------------------------------------------------------
// Deterministic rendering
// ---------------------------------------------------------------------

fn jstr(value: &str) -> tebako_json::Value {
    tebako_json::Value::String(value.to_string())
}

fn entry_json(entry: &AdvisoryEntry) -> tebako_json::Value {
    use tebako_json::Value as J;
    let mut members: Vec<(String, J)> = Vec::new();
    members.push(("id".to_string(), jstr(&entry.id)));
    if !entry.aliases.is_empty() {
        members.push((
            "aliases".to_string(),
            J::Array(entry.aliases.iter().map(|a| jstr(a)).collect()),
        ));
    }
    members.push(("component".to_string(), jstr(&entry.component)));
    members.push(("pin".to_string(), jstr(&entry.pin)));
    members.push(("severity".to_string(), jstr(entry.severity.as_str())));
    members.push(("status".to_string(), jstr(entry.status.as_str())));
    if let Some(fixed_in) = &entry.fixed_in {
        members.push(("fixed_in".to_string(), jstr(fixed_in)));
    }
    members.push(("remediation".to_string(), jstr(&entry.remediation)));
    if let Some(evidence) = &entry.evidence {
        members.push(("evidence".to_string(), jstr(evidence)));
    }
    if let Some(summary) = &entry.summary {
        members.push(("summary".to_string(), jstr(summary)));
    }
    if !entry.references.is_empty() {
        members.push((
            "references".to_string(),
            J::Array(entry.references.iter().map(|r| jstr(r)).collect()),
        ));
    }
    J::Object(members)
}

/// The machine-readable findings document (`schema_version: 1`).
pub fn findings_json(findings: &[AdvisoryEntry]) -> String {
    use tebako_json::Value as J;
    let doc = J::Object(vec![
        ("schema_version".to_string(), J::Number("1".to_string())),
        (
            "findings".to_string(),
            J::Array(findings.iter().map(entry_json).collect()),
        ),
    ]);
    let mut out = tebako_json::to_string(&doc);
    out.push('\n');
    out
}

#[derive(Serialize)]
struct FindingsDocument<'a> {
    schema_version: u32,
    findings: &'a [AdvisoryEntry],
}

pub fn findings_yaml(findings: &[AdvisoryEntry]) -> Result<String, AdvisoryError> {
    let doc = FindingsDocument {
        schema_version: 1,
        findings,
    };
    serde_norway::to_string(&doc)
        .map_err(|e| yaml_err("findings document serialization", e.to_string()))
}

pub fn findings_text(findings: &[AdvisoryEntry]) -> String {
    if findings.is_empty() {
        return "no findings\n".to_string();
    }
    let mut out = String::new();
    for entry in findings {
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\n",
            entry.status, entry.severity, entry.component, entry.pin, entry.id, entry.remediation
        ));
    }
    out
}

/// The additive `advisories:` fragment a registry/index or release shard
/// can merge (`docs/spec/schemas/tpkg-registry.yaml`, MINOR 12).
pub fn advisories_fragment_yaml(findings: &[AdvisoryEntry]) -> Result<String, AdvisoryError> {
    let fragment = AdvisoriesFragment {
        advisories: AdvisoryBlock::new(findings.to_vec()),
    };
    fragment.advisories.validate("advisories fragment")?;
    serde_norway::to_string(&fragment)
        .map_err(|e| yaml_err("advisories fragment serialization", e.to_string()))
}

fn issue_json(action: &IssueAction) -> tebako_json::Value {
    use tebako_json::Value as J;
    J::Object(vec![
        ("id".to_string(), jstr(&action.id)),
        ("component".to_string(), jstr(&action.component)),
        ("pin".to_string(), jstr(&action.pin)),
        ("severity".to_string(), jstr(&action.severity)),
        ("status".to_string(), jstr(&action.status)),
        ("action".to_string(), jstr(action.disposition.as_str())),
        ("label".to_string(), jstr(&action.label)),
        ("marker".to_string(), jstr(&action.marker)),
        ("title".to_string(), jstr(&action.title)),
        ("body".to_string(), jstr(&action.body)),
        ("close_comment".to_string(), jstr(&action.close_comment)),
    ])
}

/// The machine-readable issue plan (`schema_version: 1`). One entry per
/// finding; the workflow applies entries whose `action` is not `none`.
pub fn issue_actions_json(actions: &[IssueAction]) -> String {
    use tebako_json::Value as J;
    let doc = J::Object(vec![
        ("schema_version".to_string(), J::Number("1".to_string())),
        (
            "issues".to_string(),
            J::Array(actions.iter().map(issue_json).collect()),
        ),
    ]);
    let mut out = tebako_json::to_string(&doc);
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::parse_feed;
    use crate::pins::PinsDocument;

    const PINS: &str = r#"
schema_version: 1
components:
  - name: botan
    aliases: [botan, botan-3, randombit:botan]
    version: "3.13.0"
  - name: zlib
    aliases: [zlib]
    version: "1.3.1"
"#;

    const OSV: &str = r#"{"vulns":[{"id":"OSV-2026-118765","aliases":["CVE-2026-118765"],"summary":"AutoSeeded_RNG","database_specific":{"severity":"HIGH"},"affected":[{"package":{"ecosystem":"OSS-Fuzz","name":"botan"},"ranges":[{"type":"ECOSYSTEM","events":[{"introduced":"3.7.0"},{"fixed":"3.14.1"}]}]}],"references":[{"url":"https://botan.randombit.net/security.html"}]}]}"#;

    #[test]
    fn merge_dedupes_across_feeds_and_keeps_the_highest_severity() {
        let pins = PinsDocument::from_yaml(PINS).unwrap();
        let osv = parse_feed("osv.json", OSV, &pins).unwrap();
        let ghsa = parse_feed(
            "ghsa.json",
            r#"[{"ghsa_id":"GHSA-aaaa-bbbb-cccc","cve_id":"CVE-2026-118765","summary":"AutoSeeded_RNG","severity":"critical","vulnerabilities":[{"package":{"name":"botan"},"vulnerable_version_range":">= 3.7.0, < 3.14.1","first_patched_version":"3.14.1"}]}]"#,
            &pins,
        )
        .unwrap();
        let mut all = osv;
        all.extend(ghsa);
        let merged = merge_advisories(&all).unwrap();
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].primary_id, "CVE-2026-118765");
        assert_eq!(merged[0].severity, Severity::Critical);
        assert!(merged[0].aliases.contains(&"OSV-2026-118765".to_string()));
        assert!(merged[0]
            .aliases
            .contains(&"GHSA-aaaa-bbbb-cccc".to_string()));
    }
}
