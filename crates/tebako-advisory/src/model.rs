//! The shared advisory evidence model: the `advisories:` block of a
//! registry/index (spec 04 §2, registry schema MINOR 12) and the entries of
//! the in-repo seen-CVE ledger (`docs/spec/schemas/cve-ledger.yaml`). One
//! shape, one validator — monitor output, ledger records and published
//! advisory evidence cannot drift apart.

use serde::{Deserialize, Serialize};

use crate::error::{invalid, AdvisoryError};

/// The schema MAJOR of the registry/shard `advisories:` block.
pub const ADVISORIES_SCHEMA_VERSION: u32 = 1;
/// The schema MAJOR of the in-repo seen-CVE ledger.
pub const LEDGER_SCHEMA_VERSION: u32 = 1;

/// Security severity, normalized across OSV, GHSA and NVD. Ordered from
/// least to most severe so merged findings carry the maximum.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    #[default]
    Unknown,
    Low,
    #[serde(alias = "moderate")]
    Medium,
    High,
    Critical,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Unknown => "unknown",
            Severity::Low => "low",
            Severity::Medium => "medium",
            Severity::High => "high",
            Severity::Critical => "critical",
        }
    }
}

impl std::fmt::Display for Severity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// The status of a matched advisory at a pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AdvisoryStatus {
    /// The pin falls inside the affected range (and no evidence-backed
    /// not-applicable determination overrides it).
    Open,
    /// The pin is at or past the fix boundary.
    FixedInPin,
    /// Evidence-backed determination that the advisory does not apply to
    /// this pin/component.
    NotApplicable,
    /// Triage is pending: the advisory matches the pin/component but no
    /// affected/not-affected determination has been recorded yet. Used by
    /// compliance-bundle advisory snapshots (spec 45) and carried by the
    /// shared ledger model; the monitor never emits it.
    UnderInvestigation,
    /// The artifact/version is quarantined by its registry row (spec 04
    /// §2, registry MINOR 13) — withheld pending investigation. Evidence
    /// carries the row's reason; `remediation` names the replacement.
    Quarantined,
    /// The artifact/version is yanked by its registry row (spec 04 §2,
    /// registry MINOR 13) — a signed, advisory-backed takedown. Evidence
    /// carries the row's reason; `remediation` names the replacement.
    Yanked,
}

impl AdvisoryStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            AdvisoryStatus::Open => "open",
            AdvisoryStatus::FixedInPin => "fixed-in-pin",
            AdvisoryStatus::NotApplicable => "not-applicable",
            AdvisoryStatus::UnderInvestigation => "under-investigation",
            AdvisoryStatus::Quarantined => "quarantined",
            AdvisoryStatus::Yanked => "yanked",
        }
    }

    /// True for the two registry-status states (spec 04 §2, MINOR 13) —
    /// the entries emitted from a row's `status:`/`advisories:` fields.
    pub fn is_registry_status(self) -> bool {
        matches!(self, AdvisoryStatus::Quarantined | AdvisoryStatus::Yanked)
    }
}

impl std::fmt::Display for AdvisoryStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// One deterministic advisory finding — the unit shared by the monitor
/// output, the seen-CVE ledger and a registry/shard `advisories:` list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdvisoryEntry {
    /// Canonical CVE/OSV/GHSA id (a CVE id when one exists).
    pub id: String,
    /// Other identifiers for the same advisory (OSV/GHSA/CVE aliases),
    /// sorted and excluding `id`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// The vendored component the pin belongs to (`botan`, `zlib`, ...).
    pub component: String,
    /// The pinned version the finding was evaluated against.
    pub pin: String,
    pub severity: Severity,
    pub status: AdvisoryStatus,
    /// The version that closes the advisory, when the feed publishes one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_in: Option<String>,
    /// The actionable remediation, deterministic for the status.
    pub remediation: String,
    /// Evidence for an evidence-backed `not-applicable` determination.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    /// The feed's summary, when it carries one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Feed references (URLs), sorted and deduplicated.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub references: Vec<String>,
}

impl AdvisoryEntry {
    pub fn validate(&self, context: &str) -> Result<(), AdvisoryError> {
        let check_nonempty = |field: &str, value: &str| -> Result<(), AdvisoryError> {
            if value.trim().is_empty() {
                return Err(invalid(context, format!("{field} must not be empty")));
            }
            Ok(())
        };
        if self.id.chars().any(char::is_whitespace) {
            return Err(invalid(
                context,
                format!("id '{}' must not contain whitespace", self.id),
            ));
        }
        check_nonempty("id", &self.id)?;
        check_nonempty("component", &self.component)?;
        check_nonempty("pin", &self.pin)?;
        check_nonempty("remediation", &self.remediation)?;
        for (i, alias) in self.aliases.iter().enumerate() {
            if alias.trim().is_empty() {
                return Err(invalid(context, format!("aliases[{i}] must not be empty")));
            }
            if alias == &self.id {
                return Err(invalid(
                    context,
                    format!("aliases[{i}] repeats the canonical id '{}'", self.id),
                ));
            }
        }
        for (i, reference) in self.references.iter().enumerate() {
            if reference.trim().is_empty() {
                return Err(invalid(
                    context,
                    format!("references[{i}] must not be empty"),
                ));
            }
        }
        if let Some(fixed_in) = &self.fixed_in {
            if fixed_in.trim().is_empty() {
                return Err(invalid(context, "fixed_in must not be empty when present"));
            }
        }
        match self.status {
            AdvisoryStatus::NotApplicable => {
                let ok = self
                    .evidence
                    .as_deref()
                    .map(|e| !e.trim().is_empty())
                    .unwrap_or(false);
                if !ok {
                    return Err(invalid(
                        context,
                        "status not-applicable requires evidence (evidence-backed determination)",
                    ));
                }
            }
            AdvisoryStatus::FixedInPin => {
                let ok = self
                    .fixed_in
                    .as_deref()
                    .map(|f| !f.trim().is_empty())
                    .unwrap_or(false);
                if !ok {
                    return Err(invalid(context, "status fixed-in-pin requires fixed_in"));
                }
            }
            AdvisoryStatus::Open | AdvisoryStatus::UnderInvestigation => {}
            // Registry-status entries carry the row's reason as their
            // evidence (spec 04 §2, MINOR 13) — never a bare status.
            AdvisoryStatus::Quarantined | AdvisoryStatus::Yanked => {
                let ok = self
                    .evidence
                    .as_deref()
                    .map(|e| !e.trim().is_empty())
                    .unwrap_or(false);
                if !ok {
                    return Err(invalid(
                        context,
                        format!(
                            "status {} requires evidence (the registry row's reason)",
                            self.status
                        ),
                    ));
                }
            }
        }
        if !matches!(
            self.status,
            AdvisoryStatus::NotApplicable | AdvisoryStatus::Quarantined | AdvisoryStatus::Yanked
        ) && self
            .evidence
            .as_deref()
            .is_some_and(|e| e.trim().is_empty())
        {
            return Err(invalid(context, "evidence must not be empty when present"));
        }
        Ok(())
    }
}

fn check_schema_version(
    what: &str,
    declared: Option<u32>,
    spoken: u32,
) -> Result<(), AdvisoryError> {
    match declared {
        None => Err(AdvisoryError::SchemaVersion {
            what: what.to_string(),
            declared: None,
            spoken,
        }),
        Some(v) if v > spoken => Err(AdvisoryError::SchemaVersion {
            what: what.to_string(),
            declared: Some(v),
            spoken,
        }),
        Some(v) if v != spoken => Err(AdvisoryError::SchemaVersion {
            what: what.to_string(),
            declared: Some(v),
            spoken,
        }),
        Some(_) => Ok(()),
    }
}

/// The additive head `advisories:` block of a registry/index document
/// (spec 04 §2, MINOR 12). Schema-versioned and inert to resolution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdvisoryBlock {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<u32>,
    #[serde(default)]
    pub entries: Vec<AdvisoryEntry>,
}

impl AdvisoryBlock {
    pub fn new(entries: Vec<AdvisoryEntry>) -> Self {
        AdvisoryBlock {
            schema_version: Some(ADVISORIES_SCHEMA_VERSION),
            entries,
        }
    }

    pub fn validate(&self, context: &str) -> Result<(), AdvisoryError> {
        let what = format!("{context} advisories block");
        check_schema_version(&what, self.schema_version, ADVISORIES_SCHEMA_VERSION)?;
        check_entries(&what, &self.entries)
    }
}

pub fn check_entries(what: &str, entries: &[AdvisoryEntry]) -> Result<(), AdvisoryError> {
    let mut keys: Vec<(&str, &str)> = Vec::with_capacity(entries.len());
    for (i, entry) in entries.iter().enumerate() {
        entry.validate(&format!("{what} entry {i}"))?;
        let key = (entry.component.as_str(), entry.id.as_str());
        if keys.contains(&key) {
            return Err(invalid(
                what,
                format!(
                    "duplicate advisory entry for component '{}' id '{}'",
                    entry.component, entry.id
                ),
            ));
        }
        keys.push(key);
    }
    Ok(())
}

/// A registry/shard fragment carrying the `advisories:` key, the shape a
/// publisher/feedstock can merge into its `tpkg-registry.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdvisoriesFragment {
    pub advisories: AdvisoryBlock,
}

/// Validate a schema-versioned `advisories:` block parsed from a registry.
pub fn validate_schema_version(
    what: &str,
    declared: Option<u32>,
    spoken: u32,
) -> Result<(), AdvisoryError> {
    check_schema_version(what, declared, spoken)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(status: AdvisoryStatus) -> AdvisoryEntry {
        AdvisoryEntry {
            id: "CVE-2026-118765".to_string(),
            aliases: vec!["OSV-2026-118765".to_string()],
            component: "botan".to_string(),
            pin: "3.13.0".to_string(),
            severity: Severity::High,
            status,
            fixed_in: Some("3.14.1".to_string()),
            remediation: "bump botan to 3.14.1 or later".to_string(),
            evidence: None,
            summary: Some("AutoSeeded_RNG".to_string()),
            references: vec!["https://botan.randombit.net/security.html".to_string()],
        }
    }

    #[test]
    fn an_advisory_block_round_trips_through_yaml() {
        let block = AdvisoryBlock::new(vec![entry(AdvisoryStatus::Open)]);
        block.validate("test").unwrap();
        let yaml = serde_norway::to_string(&block).unwrap();
        let back: AdvisoryBlock = serde_norway::from_str(&yaml).unwrap();
        assert_eq!(block, back);
        assert!(yaml.contains("schema_version: 1"));
        assert!(yaml.contains("status: open"));
    }

    #[test]
    fn advisory_validation_names_missing_evidence_and_fixed_versions() {
        let mut e = entry(AdvisoryStatus::NotApplicable);
        e.evidence = None;
        let err = e.validate("test entry").unwrap_err();
        assert!(err.to_string().contains("requires evidence"), "{err}");

        let mut e = entry(AdvisoryStatus::FixedInPin);
        e.fixed_in = None;
        let err = e.validate("test entry").unwrap_err();
        assert!(err.to_string().contains("requires fixed_in"), "{err}");

        let mut e = entry(AdvisoryStatus::Open);
        e.id = "bad id".to_string();
        let err = e.validate("test entry").unwrap_err();
        assert!(err.to_string().contains("whitespace"), "{err}");

        let mut e = entry(AdvisoryStatus::Open);
        e.remediation = "  ".to_string();
        let err = e.validate("test entry").unwrap_err();
        assert!(
            err.to_string().contains("remediation must not be empty"),
            "{err}"
        );
    }

    #[test]
    fn schema_version_errors_are_named() {
        let none = AdvisoryBlock {
            schema_version: None,
            entries: vec![],
        };
        let err = none.validate("test").unwrap_err();
        assert!(
            err.to_string().contains("carries no schema_version"),
            "{err}"
        );
        let newer = AdvisoryBlock {
            schema_version: Some(2),
            entries: vec![],
        };
        let err = newer.validate("test").unwrap_err();
        assert!(err.to_string().contains("upgrade"), "{err}");
        let duplicate = AdvisoryBlock::new(vec![
            entry(AdvisoryStatus::Open),
            entry(AdvisoryStatus::Open),
        ]);
        let err = duplicate.validate("test").unwrap_err();
        assert!(
            err.to_string().contains("duplicate advisory entry"),
            "{err}"
        );
    }

    #[test]
    fn under_investigation_round_trips_through_yaml() {
        let mut e = entry(AdvisoryStatus::UnderInvestigation);
        e.fixed_in = None;
        e.evidence = None;
        let block = AdvisoryBlock::new(vec![e]);
        block.validate("test").unwrap();
        let yaml = serde_norway::to_string(&block).unwrap();
        assert!(yaml.contains("status: under-investigation"), "{yaml}");
        let back: AdvisoryBlock = serde_norway::from_str(&yaml).unwrap();
        assert_eq!(back, block);
    }
}
