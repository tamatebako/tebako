//! The in-repo seen-CVE ledger (`security/seen-cve-ledger.yaml`): the
//! monitor's durable state across runs, schema-versioned YAML. It records
//! every matched advisory and its current status; transitions drive the
//! advisory-issue plan the CI workflow applies.

use serde::{Deserialize, Serialize};

use crate::error::{yaml_err, AdvisoryError};
use crate::model::{
    check_entries, validate_schema_version, AdvisoryEntry, AdvisoryStatus, LEDGER_SCHEMA_VERSION,
};

/// The issue label the workflow uses for its one-issue-per-advisory
/// rolling issues.
pub const ADVISORY_ISSUE_LABEL: &str = "cve-advisory";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ledger {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    #[serde(default)]
    pub entries: Vec<AdvisoryEntry>,
}

impl Ledger {
    pub fn empty() -> Ledger {
        Ledger {
            schema_version: Some(LEDGER_SCHEMA_VERSION),
            entries: Vec::new(),
        }
    }

    pub fn from_yaml(text: &str) -> Result<Ledger, AdvisoryError> {
        let ledger: Ledger =
            serde_norway::from_str(text).map_err(|e| yaml_err("seen-CVE ledger", e.to_string()))?;
        ledger.validate()?;
        Ok(ledger)
    }

    pub fn to_yaml(&self) -> Result<String, AdvisoryError> {
        serde_norway::to_string(self)
            .map_err(|e| yaml_err("seen-CVE ledger serialization", e.to_string()))
    }

    pub fn validate(&self) -> Result<(), AdvisoryError> {
        let what = "seen-CVE ledger";
        validate_schema_version(what, self.schema_version, LEDGER_SCHEMA_VERSION)?;
        check_entries(what, &self.entries)
    }

    /// Find the prior ledger entry for a finding: same component and either
    /// the same canonical id or a shared alias (feed ids can move from
    /// OSV/GHSA to CVE when a CVE is assigned).
    pub fn find_prior<'a>(
        &'a self,
        component: &str,
        id: &str,
        aliases: &[String],
    ) -> Option<&'a AdvisoryEntry> {
        let matches = |entry: &AdvisoryEntry| {
            if entry.component != component {
                return false;
            }
            entry.id == id
                || entry.aliases.iter().any(|a| a == id)
                || aliases.iter().any(|a| a == &entry.id)
                || aliases.iter().any(|a| entry.aliases.iter().any(|b| a == b))
        };
        self.entries.iter().find(|entry| matches(entry))
    }
}

/// The issue action the workflow applies for one finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IssueDisposition {
    /// Create the advisory issue (no prior ledger entry, or the last
    /// recorded state was resolved and the advisory is open again).
    Open,
    /// The advisory is open and was already open — refresh the issue in
    /// place.
    Update,
    /// The advisory moved off `open` (fixed-in-pin or not-applicable) from
    /// an `open` ledger state — close the advisory issue.
    Close,
    /// No issue action: a resolved advisory that was never open.
    None,
}

impl IssueDisposition {
    pub fn as_str(self) -> &'static str {
        match self {
            IssueDisposition::Open => "open",
            IssueDisposition::Update => "update",
            IssueDisposition::Close => "close",
            IssueDisposition::None => "none",
        }
    }
}

/// One deterministic issue action emitted for the CI workflow. The
/// workflow finds the existing issue by `marker` in the issue body and
/// runs the exact `gh issue` command for `disposition`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueAction {
    pub id: String,
    pub component: String,
    pub pin: String,
    pub severity: String,
    pub status: String,
    pub disposition: IssueDisposition,
    pub label: String,
    pub marker: String,
    pub title: String,
    pub body: String,
    pub close_comment: String,
}

impl IssueAction {
    pub fn marker_for(component: &str, id: &str) -> String {
        format!("<!-- cve-advisory: {component}:{id} -->")
    }
}

/// Compute the issue plan for the current findings against the previous
/// ledger. Deterministic: same inputs, same actions and bodies.
pub fn issue_actions(
    previous: &Ledger,
    findings: &[AdvisoryEntry],
    label: &str,
) -> Vec<IssueAction> {
    let label = if label.trim().is_empty() {
        ADVISORY_ISSUE_LABEL
    } else {
        label
    };
    findings
        .iter()
        .map(|finding| {
            let prior = previous.find_prior(&finding.component, &finding.id, &finding.aliases);
            let prior_open = prior.map(|p| p.status) == Some(AdvisoryStatus::Open);
            let disposition = match finding.status {
                // The registry-status states (spec 04 §2, MINOR 13) are
                // active takedown advisories — they open/refresh an issue
                // like `open` does.
                AdvisoryStatus::Open | AdvisoryStatus::Quarantined | AdvisoryStatus::Yanked => {
                    if prior_open {
                        IssueDisposition::Update
                    } else {
                        IssueDisposition::Open
                    }
                }
                AdvisoryStatus::UnderInvestigation => {
                    if prior_open {
                        IssueDisposition::Update
                    } else {
                        IssueDisposition::Open
                    }
                }
                AdvisoryStatus::FixedInPin | AdvisoryStatus::NotApplicable => {
                    if prior_open {
                        IssueDisposition::Close
                    } else {
                        IssueDisposition::None
                    }
                }
            };
            let marker = IssueAction::marker_for(&finding.component, &finding.id);
            let title = advisory_title(finding);
            let body = advisory_body(finding, &marker);
            let close_comment = format!(
                "Advisory {} for {} is now `{}` at pin {}: {}",
                finding.id, finding.component, finding.status, finding.pin, finding.remediation
            );
            IssueAction {
                id: finding.id.clone(),
                component: finding.component.clone(),
                pin: finding.pin.clone(),
                severity: finding.severity.as_str().to_string(),
                status: finding.status.as_str().to_string(),
                disposition,
                label: label.to_string(),
                marker,
                title,
                body,
                close_comment,
            }
        })
        .collect()
}

fn advisory_title(finding: &AdvisoryEntry) -> String {
    let fix = finding
        .fixed_in
        .as_deref()
        .map(|f| format!("fixed in {f}"))
        .unwrap_or_else(|| "no fix published".to_string());
    format!(
        "[cve-advisory] {} affects {} {} ({}) — {}",
        finding.id, finding.component, finding.pin, finding.severity, fix
    )
}

fn advisory_body(finding: &AdvisoryEntry, marker: &str) -> String {
    let mut out = String::new();
    out.push_str(marker);
    out.push_str("\n\n");
    out.push_str(&format!(
        "## {} affects {} {}\n\n",
        finding.id, finding.component, finding.pin
    ));
    out.push_str(&format!("- **Status**: `{}`\n", finding.status));
    out.push_str(&format!("- **Component**: `{}`\n", finding.component));
    out.push_str(&format!("- **Pinned version**: `{}`\n", finding.pin));
    out.push_str(&format!("- **Severity**: `{}`\n", finding.severity));
    out.push_str(&format!(
        "- **Fixed in**: {}\n",
        finding.fixed_in.as_deref().unwrap_or("not published")
    ));
    let mut ids = vec![finding.id.clone()];
    ids.extend(finding.aliases.iter().cloned());
    out.push_str(&format!("- **Advisory ids**: {}\n", ids.join(", ")));
    out.push_str(&format!("- **Remediation**: {}\n", finding.remediation));
    if let Some(evidence) = &finding.evidence {
        out.push_str(&format!("- **Evidence**: {}\n", evidence));
    }
    if let Some(summary) = &finding.summary {
        out.push_str(&format!("\n{}\n", summary));
    }
    if !finding.references.is_empty() {
        out.push_str("\nReferences:\n");
        for reference in &finding.references {
            out.push_str(&format!("- {reference}\n"));
        }
    }
    out.push_str("\nAdvisory evidence is tracked in `security/seen-cve-ledger.yaml` and mirrored by the vendored-crypto CVE monitor.\n");
    out
}

/// Merge current findings into the ledger, preserving seen entries that no
/// longer appear in the feeds. Returns the sorted, schema-version-stamped
/// ledger.
pub fn update_ledger(
    previous: &Ledger,
    findings: &[AdvisoryEntry],
) -> Result<Ledger, AdvisoryError> {
    let mut entries = previous.entries.clone();
    for finding in findings {
        let index = entries.iter().position(|entry| {
            entry.component == finding.component
                && (entry.id == finding.id
                    || entry.aliases.iter().any(|a| a == &finding.id)
                    || finding.aliases.iter().any(|a| a == &entry.id)
                    || entry
                        .aliases
                        .iter()
                        .any(|a| finding.aliases.iter().any(|b| a == b)))
        });
        match index {
            Some(i) => entries[i] = finding.clone(),
            None => entries.push(finding.clone()),
        }
    }
    entries.sort_by(|a, b| a.component.cmp(&b.component).then_with(|| a.id.cmp(&b.id)));
    let ledger = Ledger {
        schema_version: Some(LEDGER_SCHEMA_VERSION),
        entries,
    };
    ledger.validate()?;
    Ok(ledger)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Severity;

    fn finding(status: AdvisoryStatus, pin: &str) -> AdvisoryEntry {
        AdvisoryEntry {
            id: "CVE-2026-118765".to_string(),
            aliases: vec!["OSV-2026-118765".to_string()],
            component: "botan".to_string(),
            pin: pin.to_string(),
            severity: Severity::High,
            status,
            fixed_in: Some("3.14.1".to_string()),
            remediation: format!("bump botan {pin} to 3.14.1 or later"),
            evidence: (status == AdvisoryStatus::NotApplicable)
                .then(|| "not reached in shipped build".to_string()),
            summary: Some("AutoSeeded_RNG".to_string()),
            references: vec![],
        }
    }

    #[test]
    fn ledger_round_trips_and_rejects_bad_entries() {
        let ledger =
            update_ledger(&Ledger::empty(), &[finding(AdvisoryStatus::Open, "3.13.0")]).unwrap();
        let yaml = ledger.to_yaml().unwrap();
        assert!(yaml.contains("schema_version: 1"));
        let back = Ledger::from_yaml(&yaml).unwrap();
        assert_eq!(ledger, back);

        let missing_version = "entries: []\n";
        let err = Ledger::from_yaml(missing_version).unwrap_err();
        assert!(
            err.to_string().contains("carries no schema_version"),
            "{err}"
        );

        let bad = "schema_version: 1\nentries:\n  - id: CVE-2026-1\n    component: botan\n    pin: '3.13.0'\n    severity: high\n    status: bogus\n    remediation: x\n";
        let err = Ledger::from_yaml(bad).unwrap_err();
        assert!(err.to_string().contains("YAML"), "{err}");
    }

    #[test]
    fn issue_actions_open_update_and_close_on_transitions() {
        let empty = Ledger::empty();
        let open = vec![finding(AdvisoryStatus::Open, "3.13.0")];
        let actions = issue_actions(&empty, &open, ADVISORY_ISSUE_LABEL);
        assert_eq!(actions[0].disposition, IssueDisposition::Open);
        assert!(actions[0].title.contains("CVE-2026-118765"));
        assert!(actions[0].body.contains("3.13.0"));
        assert!(actions[0].body.contains("bump botan 3.13.0 to 3.14.1"));
        assert!(actions[0].body.contains(&actions[0].marker));

        let open_ledger = update_ledger(&empty, &open).unwrap();
        let same = issue_actions(&open_ledger, &open, ADVISORY_ISSUE_LABEL);
        assert_eq!(same[0].disposition, IssueDisposition::Update);

        let fixed = vec![finding(AdvisoryStatus::FixedInPin, "3.14.1")];
        let close = issue_actions(&open_ledger, &fixed, ADVISORY_ISSUE_LABEL);
        assert_eq!(close[0].disposition, IssueDisposition::Close);
        assert!(close[0].body.contains("fixed-in-pin"));

        let never_open = issue_actions(&empty, &fixed, ADVISORY_ISSUE_LABEL);
        assert_eq!(never_open[0].disposition, IssueDisposition::None);
    }
}
