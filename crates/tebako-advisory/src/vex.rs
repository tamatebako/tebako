//! VEX coupling for registry status rows (spec 04 §2, registry MINOR 13).
//!
//! A registry row's signed `status:` declaration (`yanked` /
//! `quarantined`) names the advisory ids that justify it. This module is
//! the ONE mapping from that declaration into the shared advisory model
//! ([`AdvisoryEntry`]) and a deterministic, machine-readable VEX-shaped
//! JSON document ([`vex_json`]) — one owner, so the registry resolver, the
//! seen-CVE ledger and any future compliance-bundle consumer agree.
//!
//! Mapping (normative, documented in spec 04 §2 and
//! `docs/spec/schemas/vex.yaml`):
//!
//! - one [`AdvisoryEntry`] per advisory id named by the row; a row with no
//!   advisory id (only `quarantined` may) emits one entry with the
//!   synthetic id `tebako-status:<payload>@<version>`;
//! - `component` carries the PAYLOAD name and `pin` the VERSION (a status
//!   advisory is about a payload artifact, never a vendored library);
//! - `status` is `quarantined` or `yanked` — additive
//!   [`AdvisoryStatus`] variants that never collide with the CVE-feed
//!   states (`open` / `fixed-in-pin` / `not-applicable`);
//! - `evidence` carries the row's `reason` (required), `fixed_in` the
//!   row's `replacement` when present, `summary` the `effective` date
//!   when present, `remediation` the deterministic replacement action;
//! - the VEX state maps `open` -> `affected`, `fixed-in-pin` -> `fixed`,
//!   `not-applicable` -> `not_affected`, and both registry-status states
//!   -> `affected` (a yanked/quarantined artifact is treated as affected —
//!   fail closed).

use tebako_json::Value as J;

use crate::error::{invalid, AdvisoryError};
use crate::model::{AdvisoryEntry, AdvisoryStatus, Severity};

/// The VEX schema version (`tebako_vex_schema`) this module emits.
pub const VEX_SCHEMA_VERSION: u32 = 1;

/// The OpenVEX context string the document declares (the field names the
/// document reuses; the tebako subset is recorded by `tebako_vex_schema`).
pub const OPENVEX_CONTEXT: &str = "https://openvex.dev/ns/v0.2.0";

/// Map an advisory entry's structured evidence text to the OpenVEX
/// justification vocabulary (the controlled five-value list of OpenVEX
/// 0.2.0). The rule is a fixed keyword precedence (documented in spec 45
/// §5.1), so the same evidence always derives the same justification —
/// the OpenVEX document and the CSAF 2.0 VEX profile document (flags[])
/// both read THIS function.
pub fn derive_justification(evidence: &str) -> &'static str {
    let text = evidence.to_ascii_lowercase();
    let has_any = |needles: &[&str]| needles.iter().any(|n| text.contains(n));
    if has_any(&[
        "not linked",
        "not present",
        "absent",
        "not shipped",
        "not included",
        "outside every affected",
    ]) {
        "component_not_present"
    } else if has_any(&[
        "unreachable",
        "not reachable",
        "not in execute",
        "not called",
        "not invoked",
        "not used",
        "execute path",
    ]) {
        "vulnerable_code_not_in_execute_path"
    } else if has_any(&["mitigat", "disabled", "patched", "not enabled"]) {
        "inline_mitigations_already_exist"
    } else if has_any(&[
        "cannot be controlled",
        "not controllable",
        "adversary",
        "attacker",
    ]) {
        "vulnerable_code_cannot_be_controlled_by_adversary"
    } else {
        "vulnerable_code_not_present"
    }
}

/// The machine-readable VEX status vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VexState {
    NotAffected,
    Affected,
    Fixed,
    UnderInvestigation,
}

impl VexState {
    pub fn as_str(self) -> &'static str {
        match self {
            VexState::NotAffected => "not_affected",
            VexState::Affected => "affected",
            VexState::Fixed => "fixed",
            VexState::UnderInvestigation => "under_investigation",
        }
    }
}

impl AdvisoryStatus {
    /// The VEX state for this advisory status (see the module docs).
    pub fn vex_state(self) -> VexState {
        match self {
            AdvisoryStatus::Open | AdvisoryStatus::Quarantined | AdvisoryStatus::Yanked => {
                VexState::Affected
            }
            AdvisoryStatus::FixedInPin => VexState::Fixed,
            AdvisoryStatus::NotApplicable => VexState::NotAffected,
            AdvisoryStatus::UnderInvestigation => VexState::UnderInvestigation,
        }
    }
}

/// Map a registry row's status declaration into the shared advisory
/// entries (spec 04 §2, MINOR 13). `status` must be `yanked` or
/// `quarantined`; `reason` must be non-empty; `advisory_ids` may be empty
/// only for `quarantined` (a synthetic id is emitted then).
#[allow(clippy::too_many_arguments)]
pub fn status_advisory_entries(
    payload: &str,
    version: &str,
    status: &str,
    reason: &str,
    advisory_ids: &[String],
    replacement: Option<&str>,
    effective: Option<&str>,
) -> Result<Vec<AdvisoryEntry>, AdvisoryError> {
    let status = match status {
        "yanked" => AdvisoryStatus::Yanked,
        "quarantined" => AdvisoryStatus::Quarantined,
        other => {
            return Err(invalid(
                "registry status advisory",
                format!(
                "status '{other}' is not a registry status state — expected yanked or quarantined"
            ),
            ))
        }
    };
    if payload.trim().is_empty() || version.trim().is_empty() {
        return Err(invalid(
            "registry status advisory",
            "payload and version must not be empty",
        ));
    }
    if reason.trim().is_empty() {
        return Err(invalid(
            "registry status advisory",
            "reason must not be empty (the evidence for the status)",
        ));
    }
    if advisory_ids.is_empty() && status == AdvisoryStatus::Yanked {
        return Err(invalid(
            "registry status advisory",
            "status yanked requires at least one advisory id",
        ));
    }
    let ids: Vec<String> = if advisory_ids.is_empty() {
        vec![format!("tebako-status:{payload}@{version}")]
    } else {
        advisory_ids.to_vec()
    };
    let remediation = match replacement {
        Some(replacement) => format!(
            "remove {payload} {version} and use {replacement} (status: {}; reason: {reason})",
            status.as_str()
        ),
        None => format!(
            "remove {payload} {version} (status: {}; reason: {reason})",
            status.as_str()
        ),
    };
    let mut entries = Vec::with_capacity(ids.len());
    for id in ids {
        let entry = AdvisoryEntry {
            id,
            aliases: Vec::new(),
            component: payload.to_string(),
            pin: version.to_string(),
            severity: Severity::Unknown,
            status,
            fixed_in: replacement.map(str::to_string),
            remediation: remediation.clone(),
            evidence: Some(reason.to_string()),
            summary: effective.map(|date| format!("status effective {date}")),
            references: Vec::new(),
        };
        entry.validate("registry status advisory")?;
        entries.push(entry);
    }
    Ok(entries)
}

fn jstr(value: &str) -> J {
    J::String(value.to_string())
}

fn statement_json(entry: &AdvisoryEntry) -> J {
    let mut vulnerability = vec![("name".to_string(), jstr(&entry.id))];
    if !entry.aliases.is_empty() {
        vulnerability.push((
            "aliases".to_string(),
            J::Array(entry.aliases.iter().map(|a| jstr(a)).collect()),
        ));
    }
    let mut product = vec![
        ("component".to_string(), jstr(&entry.component)),
        ("pin".to_string(), jstr(&entry.pin)),
    ];
    if let Some(fixed_in) = &entry.fixed_in {
        product.push(("fixed_in".to_string(), jstr(fixed_in)));
    }
    let mut statement = vec![
        ("vulnerability".to_string(), J::Object(vulnerability)),
        ("products".to_string(), J::Array(vec![J::Object(product)])),
        (
            "status".to_string(),
            jstr(entry.status.vex_state().as_str()),
        ),
        ("tebako_status".to_string(), jstr(entry.status.as_str())),
        ("action_statement".to_string(), jstr(&entry.remediation)),
    ];
    if let Some(evidence) = &entry.evidence {
        statement.push(("justification".to_string(), jstr(evidence)));
    }
    if let Some(summary) = &entry.summary {
        statement.push(("summary".to_string(), jstr(summary)));
    }
    J::Object(statement)
}

/// Render the machine-readable VEX-shaped document (`tebako_vex_schema:
/// 1`) for `entries`. Deterministic: the document is a pure function of
/// the entry list (no clock, no locale).
pub fn vex_json(entries: &[AdvisoryEntry]) -> String {
    let doc = J::Object(vec![
        (
            "tebako_vex_schema".to_string(),
            J::Number(VEX_SCHEMA_VERSION.to_string()),
        ),
        ("@context".to_string(), jstr(OPENVEX_CONTEXT)),
        (
            "statements".to_string(),
            J::Array(entries.iter().map(statement_json).collect()),
        ),
    ]);
    let mut out = tebako_json::to_string(&doc);
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yanked_rows_map_to_advisory_entries_and_vex_statements() {
        let entries = status_advisory_entries(
            "app",
            "1.1",
            "yanked",
            "truncated archive in release asset",
            &[
                "CVE-2026-12345".to_string(),
                "GHSA-aaaa-bbbb-cccc".to_string(),
            ],
            Some("1.0"),
            Some("2026-12-28"),
        )
        .unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].component, "app");
        assert_eq!(entries[0].pin, "1.1");
        assert_eq!(entries[0].status, AdvisoryStatus::Yanked);
        assert_eq!(entries[0].fixed_in.as_deref(), Some("1.0"));
        assert_eq!(
            entries[0].evidence.as_deref(),
            Some("truncated archive in release asset")
        );
        assert!(entries[0].remediation.contains("use 1.0"));

        let json = vex_json(&entries);
        assert!(json.contains("\"tebako_vex_schema\": 1"), "{json}");
        assert!(json.contains("\"name\": \"CVE-2026-12345\""), "{json}");
        assert!(json.contains("\"status\": \"affected\""), "{json}");
        assert!(json.contains("\"tebako_status\": \"yanked\""), "{json}");
        assert!(json.contains("\"action_statement\":"), "{json}");
    }

    #[test]
    fn quarantined_without_an_advisory_id_emits_a_synthetic_id() {
        let entries = status_advisory_entries(
            "app",
            "1.1",
            "quarantined",
            "investigating reported issue",
            &[],
            None,
            None,
        )
        .unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "tebako-status:app@1.1");
        assert_eq!(entries[0].status, AdvisoryStatus::Quarantined);
        assert_eq!(entries[0].status.vex_state(), VexState::Affected);
    }

    #[test]
    fn status_mapping_refuses_bad_inputs_and_keeps_feed_states_distinct() {
        let err =
            status_advisory_entries("app", "1.1", "active", "x", &[], None, None).unwrap_err();
        assert!(
            err.to_string().contains("not a registry status state"),
            "{err}"
        );
        let err =
            status_advisory_entries("app", "1.1", "yanked", "x", &[], None, None).unwrap_err();
        assert!(
            err.to_string()
                .contains("requires at least one advisory id"),
            "{err}"
        );
        let err =
            status_advisory_entries("app", "1.1", "quarantined", " ", &[], None, None).unwrap_err();
        assert!(
            err.to_string().contains("reason must not be empty"),
            "{err}"
        );
        assert_eq!(AdvisoryStatus::Open.vex_state(), VexState::Affected);
        assert_eq!(AdvisoryStatus::FixedInPin.vex_state(), VexState::Fixed);
        assert_eq!(
            AdvisoryStatus::NotApplicable.vex_state(),
            VexState::NotAffected
        );
        assert_eq!(AdvisoryStatus::Yanked.vex_state(), VexState::Affected);
        assert!(AdvisoryStatus::Yanked.is_registry_status());
        assert!(!AdvisoryStatus::Open.is_registry_status());
    }
}
