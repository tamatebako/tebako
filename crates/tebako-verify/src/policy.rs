//! The policy summary document (spec 53 §5): the machine-readable
//! verdict a policy gate consumes — the compliance bundle's verification
//! result plus the caller's declared requirements, evaluated into one
//! `policy_summary_schema: 1` JSON document with an explicit `decision`
//! (`allow` / `deny`) and the named reasons. A policy engine (OPA, a CI
//! step, an admission hook) reads the document directly; nothing is
//! shelled out and nothing is re-derived from prose.
//!
//! Every requirement is a named check over the SAME offline
//! verification the bundle lane runs (`crate::compliance::verify`,
//! spec 45 §6): a requirement never relaxes the verification, it only
//! adds a gate on top of it. A bundle that fails verification is always
//! a `deny` — no requirement list can turn it into an `allow`.

use std::path::{Path, PathBuf};

use tebako_json::Value;

use crate::compliance::VerifyReport;
use crate::error::{VerifyError, EX_EVIDENCE};
use crate::sig::{KeyringSource, SignatureVerifier};

/// The `policy_summary_schema` version this module emits.
pub const POLICY_SUMMARY_SCHEMA: u64 = 1;
/// The policy identity recorded in every summary.
pub const POLICY_ID: &str = "tebako-compliance";
/// The named exit code of a denied policy decision (the evidence class,
/// spec 47 §7 — a gate that refused is an evidence finding).
pub const EX_POLICY_DENY: i32 = EX_EVIDENCE;

/// The requirements a gate declares. Every field is off by default: an
/// empty requirement set gates on the bundle's own verification alone
/// (always-on `bundle_integrity`).
#[derive(Debug, Clone, Default)]
pub struct PolicyRequirements {
    /// `--require-signed`: the bundle must carry signature arms.
    pub require_signed: bool,
    /// `--require-provenance supplied|synthesized`: the provenance
    /// source the bundle's statement must be (`None` accepts either).
    pub require_provenance: Option<String>,
    /// `--require-cbom`: the bundle must carry a CBOM.
    pub require_cbom: bool,
    /// `--require-csaf`: the bundle must carry a CSAF 2.0 advisory
    /// document.
    pub require_csaf: bool,
    /// `--require-sbom`: the bundle must carry an SBOM evidence file
    /// with a verified component inventory (spec 15 §8c, tebako#1475).
    pub require_sbom: bool,
    /// `--require-sbom-complete`: the bundle's SBOM must declare the
    /// `complete` composition aggregate (an incomplete/unknown composition
    /// is refused by name — spec 15 §8c).
    pub require_sbom_complete: bool,
    /// `--require-sbom-layer <payload|runtime|stack>` (repeatable): every
    /// named layer must carry at least one component in the bundle's SBOM.
    pub require_sbom_layers: Vec<String>,
    /// `--require-reproducibility`: the bundle must carry a
    /// reproducibility verdict.
    pub require_reproducibility: bool,
    /// `--require-no-affected`: refuse a bundle whose derived VEX marks
    /// any statement `affected`.
    pub require_no_affected: bool,
    /// `--max-affected <n>`: refuse a bundle whose derived VEX carries
    /// more than `n` `affected` statements.
    pub max_affected: Option<usize>,
    /// `--require-clean-vex`: `under_investigation` statements are also
    /// refused (a triage-pending advisory is not a clean advisory).
    pub require_clean_vex: bool,
    /// `--advisories <file|dir>`: evaluate the advisory gates against a
    /// REFRESHED advisory ledger (an air-gap host's applied snapshot,
    /// `$TEBAKO_HOME/advisories/advisory-ledger.yaml`) instead of the
    /// bundle's embedded snapshot (spec 50 §9).
    pub advisories: Option<PathBuf>,
    /// `--require-vex`: the bundle's VEX must carry at least one
    /// statement — a bundle whose `vex.json` states nothing carries no
    /// VEX determination at all (spec 53 §5).
    pub require_vex: bool,
    /// `--require-timeline-closed`: the target must be a CRA
    /// technical-documentation pack whose Article 14 timeline has every
    /// deadline row `met` (0 open rows). A target without a timeline is
    /// a deny — closed is required, absence is not closure.
    pub require_timeline_closed: bool,
    /// `--max-timeline-open <n>`: refuse a target whose Article 14
    /// timeline carries more than `n` open (`pending` / `late` /
    /// `missed`) deadline rows.
    pub max_timeline_open: Option<usize>,
}

impl PolicyRequirements {
    /// The declared requirement names, in the document's fixed order.
    pub fn names(&self) -> Vec<String> {
        let mut names = Vec::new();
        if self.require_signed {
            names.push("require_signed".to_string());
        }
        if let Some(source) = &self.require_provenance {
            names.push(format!("require_provenance:{source}"));
        }
        if self.require_cbom {
            names.push("require_cbom".to_string());
        }
        if self.require_csaf {
            names.push("require_csaf".to_string());
        }
        if self.require_sbom {
            names.push("require_sbom".to_string());
        }
        if self.require_sbom_complete {
            names.push("require_sbom_complete".to_string());
        }
        for layer in &self.require_sbom_layers {
            names.push(format!("require_sbom_layer:{layer}"));
        }
        if self.require_reproducibility {
            names.push("require_reproducibility".to_string());
        }
        if self.require_no_affected {
            names.push("require_no_affected".to_string());
        }
        if let Some(max) = self.max_affected {
            names.push(format!("max_affected:{max}"));
        }
        if self.require_clean_vex {
            names.push("require_clean_vex".to_string());
        }
        if let Some(path) = &self.advisories {
            names.push(format!("advisory_refresh:{}", path.display()));
        }
        if self.require_vex {
            names.push("require_vex".to_string());
        }
        if self.require_timeline_closed {
            names.push("require_timeline_closed".to_string());
        }
        if let Some(max) = self.max_timeline_open {
            names.push(format!("max_timeline_open:{max}"));
        }
        names
    }
}

/// One evaluated check.
#[derive(Debug, Clone)]
pub struct PolicyCheck {
    /// The check id (`bundle_integrity`, `require_signed`, …).
    pub id: String,
    /// Whether the check blocks the decision when it fails.
    pub required: bool,
    /// `pass` or `fail`.
    pub status: &'static str,
    /// The human-readable evidence for the status.
    pub detail: String,
}

/// The evaluated policy summary.
#[derive(Debug, Clone)]
pub struct PolicySummary {
    pub target: String,
    /// The bundle verification report, when verification ran to a report.
    pub report: Option<VerifyReport>,
    /// The bundle verification failure, when it failed.
    pub verify_error: Option<VerifyError>,
    pub requirements: PolicyRequirements,
    pub checks: Vec<PolicyCheck>,
    pub deny_reasons: Vec<String>,
    /// The refreshed advisory derivation, when `--advisories` supplied one.
    pub refresh: Option<crate::compliance::RefreshedAdvisories>,
}

impl PolicySummary {
    /// `allow` when every check passed; `deny` otherwise.
    pub fn decision(&self) -> &'static str {
        if self.deny_reasons.is_empty() {
            "allow"
        } else {
            "deny"
        }
    }

    /// The process exit code: 0 allow, 83 deny.
    pub fn exit_code(&self) -> i32 {
        if self.decision() == "allow" {
            0
        } else {
            EX_POLICY_DENY
        }
    }

    /// The `policy_summary_schema: 1` document.
    pub fn to_json(&self) -> Value {
        let s = |v: &str| Value::String(v.to_string());
        let checks: Vec<Value> = self
            .checks
            .iter()
            .map(|check| {
                Value::Object(vec![
                    ("id".to_string(), s(&check.id)),
                    ("required".to_string(), Value::Bool(check.required)),
                    ("status".to_string(), s(check.status)),
                    ("detail".to_string(), s(&check.detail)),
                ])
            })
            .collect();
        let bundle = match &self.report {
            Some(report) => {
                let subjects: Vec<Value> = report
                    .subject_identities
                    .iter()
                    .map(|(role, name, version, purl, sha)| {
                        Value::Object(vec![
                            ("role".to_string(), s(role)),
                            ("name".to_string(), s(name)),
                            ("version".to_string(), s(version)),
                            ("purl".to_string(), s(purl)),
                            ("sha256".to_string(), s(sha)),
                        ])
                    })
                    .collect();
                Value::Object(vec![
                    ("verified".to_string(), Value::Bool(true)),
                    ("exit_code".to_string(), Value::Number("0".to_string())),
                    ("manifest_sha256".to_string(), s(&report.manifest_sha256)),
                    ("generated_at".to_string(), s(&report.generated_at)),
                    ("subjects".to_string(), Value::Array(subjects)),
                ])
            }
            None => Value::Object(vec![
                ("verified".to_string(), Value::Bool(false)),
                (
                    "exit_code".to_string(),
                    Value::Number(
                        self.verify_error
                            .as_ref()
                            .map(|e| e.code)
                            .unwrap_or(EX_POLICY_DENY)
                            .to_string(),
                    ),
                ),
                ("manifest_sha256".to_string(), Value::Null),
                ("generated_at".to_string(), Value::Null),
                ("subjects".to_string(), Value::Array(Vec::new())),
            ]),
        };
        let observations = match &self.report {
            Some(report) => Value::Object(vec![
                ("signed".to_string(), Value::Bool(report.signed)),
                (
                    "signatures_verified".to_string(),
                    Value::Number(report.signatures_verified.to_string()),
                ),
                (
                    "provenance_source".to_string(),
                    s(&report.provenance_source),
                ),
                (
                    "sbom_components".to_string(),
                    Value::Number(report.components.to_string()),
                ),
                (
                    "evidence_files".to_string(),
                    Value::Number(report.evidence_files.to_string()),
                ),
                (
                    "advisories".to_string(),
                    Value::Number(report.advisories.to_string()),
                ),
                (
                    "vex".to_string(),
                    Value::Object(vec![
                        (
                            "statements".to_string(),
                            Value::Number(report.vex_statements.to_string()),
                        ),
                        (
                            "affected".to_string(),
                            Value::Number(report.affected.to_string()),
                        ),
                        (
                            "not_affected".to_string(),
                            Value::Number(report.not_affected.to_string()),
                        ),
                        (
                            "under_investigation".to_string(),
                            Value::Number(report.under_investigation.to_string()),
                        ),
                    ]),
                ),
                ("cbom".to_string(), Value::Bool(report.cbom)),
                ("sbom".to_string(), Value::Bool(report.sbom)),
                (
                    "sbom_aggregate".to_string(),
                    report
                        .sbom_aggregate
                        .as_ref()
                        .map(|a| s(a))
                        .unwrap_or(Value::Null),
                ),
                (
                    "sbom_layers".to_string(),
                    Value::Array(report.sbom_layers.iter().map(|l| s(l)).collect()),
                ),
                ("csaf".to_string(), Value::Bool(report.csaf)),
                (
                    "reproducibility".to_string(),
                    Value::Bool(report.reproducibility),
                ),
                (
                    "cra_pack".to_string(),
                    Value::Bool(report.cra_pack.is_some()),
                ),
                (
                    "timeline".to_string(),
                    match &report.cra_pack {
                        Some(pack) => Value::Object(vec![
                            (
                                "incidents".to_string(),
                                Value::Number(pack.incidents.to_string()),
                            ),
                            (
                                "deadlines".to_string(),
                                Value::Number(pack.timeline_deadlines.to_string()),
                            ),
                            (
                                "open".to_string(),
                                Value::Number(pack.timeline_open.to_string()),
                            ),
                        ]),
                        None => Value::Null,
                    },
                ),
            ]),
            None => Value::Null,
        };
        let refresh = match &self.refresh {
            Some(refreshed) => Value::Object(vec![
                ("ledger".to_string(), s(&refreshed.ledger_path)),
                ("ledger_sha256".to_string(), s(&refreshed.ledger_sha256)),
                (
                    "advisory_entries".to_string(),
                    Value::Number(refreshed.ledger_entries.to_string()),
                ),
                (
                    "vex".to_string(),
                    Value::Object(vec![
                        (
                            "statements".to_string(),
                            Value::Number(refreshed.statements.to_string()),
                        ),
                        (
                            "affected".to_string(),
                            Value::Number(refreshed.affected.to_string()),
                        ),
                        (
                            "not_affected".to_string(),
                            Value::Number(refreshed.not_affected.to_string()),
                        ),
                        (
                            "under_investigation".to_string(),
                            Value::Number(refreshed.under_investigation.to_string()),
                        ),
                    ]),
                ),
            ]),
            None => Value::Null,
        };
        let names: Vec<Value> = self
            .requirements
            .names()
            .into_iter()
            .map(Value::String)
            .collect();
        Value::Object(vec![
            (
                "policy_summary_schema".to_string(),
                Value::Number(POLICY_SUMMARY_SCHEMA.to_string()),
            ),
            ("tool".to_string(), s("tebako-verify")),
            ("version".to_string(), s(env!("CARGO_PKG_VERSION"))),
            ("target".to_string(), s(&self.target)),
            (
                "policy".to_string(),
                Value::Object(vec![
                    ("id".to_string(), s(POLICY_ID)),
                    ("requirements".to_string(), Value::Array(names)),
                ]),
            ),
            ("bundle".to_string(), bundle),
            ("observations".to_string(), observations),
            ("advisory_refresh".to_string(), refresh),
            ("checks".to_string(), Value::Array(checks)),
            ("decision".to_string(), s(self.decision())),
            (
                "deny_reasons".to_string(),
                Value::Array(self.deny_reasons.iter().map(|r| s(r)).collect()),
            ),
            (
                "exit_code".to_string(),
                Value::Number(self.exit_code().to_string()),
            ),
        ])
    }

    /// The human summary lines (one per check) plus the decision.
    pub fn render_human(&self) -> String {
        let mut out = String::new();
        for check in &self.checks {
            out.push_str(&format!(
                "  [{}] {}: {}\n",
                check.status, check.id, check.detail
            ));
        }
        out.push_str(&format!(
            "policy summary: {} — {} check(s), {} failure(s), exit {}\n",
            self.decision().to_uppercase(),
            self.checks.len(),
            self.deny_reasons.len(),
            self.exit_code()
        ));
        out
    }
}

fn check(id: &str, required: bool, passed: bool, detail: String) -> PolicyCheck {
    PolicyCheck {
        id: id.to_string(),
        required,
        status: if passed { "pass" } else { "fail" },
        detail,
    }
}

/// Evaluate a compliance bundle (directory or archive) against the
/// declared requirements. The bundle's own verification always runs
/// first and is always required.
pub fn evaluate(
    target: &Path,
    keyring: &dyn KeyringSource,
    verifier: &dyn SignatureVerifier,
    requirements: &PolicyRequirements,
) -> PolicySummary {
    let mut checks = Vec::new();
    let mut deny_reasons = Vec::new();
    let label = target.display().to_string();
    let report = match crate::compliance::verify(target, keyring, verifier) {
        Ok(report) => Some(report),
        Err(e) => {
            let detail = format!("{} (exit {})", e.message, e.code);
            checks.push(check("bundle_integrity", true, false, detail.clone()));
            deny_reasons.push(format!("bundle_integrity: {detail}"));
            return PolicySummary {
                target: label,
                report: None,
                verify_error: Some(e),
                requirements: requirements.clone(),
                checks,
                deny_reasons,
                refresh: None,
            };
        }
    };
    let report = report.expect("verified above");
    checks.push(check(
        "bundle_integrity",
        true,
        true,
        format!(
            "{} evidence file(s), {} subject(s), {} SBOM component(s), {} signature arm(s) verified",
            report.evidence_files,
            report.subjects,
            report.components,
            report.signatures_verified
        ),
    ));

    // The refreshed advisories (spec 50 §9): when `--advisories` names an
    // applied snapshot ledger, the advisory gates evaluate the derivation
    // from that ledger against the bundle's own inventory.
    let mut refresh: Option<crate::compliance::RefreshedAdvisories> = None;
    if let Some(path) = &requirements.advisories {
        match crate::compliance::refreshed_advisories(&report.root, path) {
            Ok(refreshed) => {
                checks.push(check(
                    "advisory_refresh",
                    true,
                    true,
                    format!(
                        "refreshed advisory ledger {} (sha256 {}): {} entr{}, {} VEX statement(s) — {} affected / {} not_affected / {} under_investigation",
                        refreshed.ledger_path,
                        refreshed.ledger_sha256,
                        refreshed.ledger_entries,
                        if refreshed.ledger_entries == 1 { "y" } else { "ies" },
                        refreshed.statements,
                        refreshed.affected,
                        refreshed.not_affected,
                        refreshed.under_investigation
                    ),
                ));
                refresh = Some(refreshed);
            }
            Err(e) => {
                let detail = format!("{} (exit {})", e.message, e.code);
                checks.push(check("advisory_refresh", true, false, detail.clone()));
                deny_reasons.push(format!("advisory_refresh: {detail}"));
            }
        }
    }
    let affected = refresh
        .as_ref()
        .map(|r| r.affected)
        .unwrap_or(report.affected);
    let under_investigation = refresh
        .as_ref()
        .map(|r| r.under_investigation)
        .unwrap_or(report.under_investigation);

    if requirements.require_signed {
        let passed = report.signed && report.signatures_verified > 0;
        let detail = if report.signed {
            format!(
                "signed; {} signature arm(s) verified",
                report.signatures_verified
            )
        } else {
            "the bundle is UNSIGNED".to_string()
        };
        let c = check("require_signed", true, passed, detail.clone());
        if !passed {
            deny_reasons.push(format!("require_signed: {detail}"));
        }
        checks.push(c);
    }
    if let Some(expected) = &requirements.require_provenance {
        let passed = if expected == "any" {
            true
        } else {
            report.provenance_source == *expected
        };
        let detail = format!(
            "provenance source is '{}' (required '{}')",
            report.provenance_source, expected
        );
        let c = check("require_provenance", true, passed, detail.clone());
        if !passed {
            deny_reasons.push(format!("require_provenance: {detail}"));
        }
        checks.push(c);
    }
    if requirements.require_cbom {
        let detail = if report.cbom {
            "the bundle carries cbom.cdx.json".to_string()
        } else {
            "the bundle carries no CBOM".to_string()
        };
        let c = check("require_cbom", true, report.cbom, detail.clone());
        if !report.cbom {
            deny_reasons.push(format!("require_cbom: {detail}"));
        }
        checks.push(c);
    }
    if requirements.require_sbom {
        let passed = report.sbom && report.components > 0;
        let detail = if !report.sbom {
            "the bundle carries no SBOM evidence file".to_string()
        } else if report.components == 0 {
            "the bundle's SBOM evidence carries no components".to_string()
        } else {
            format!(
                "the bundle carries SBOM evidence with {} component(s)",
                report.components
            )
        };
        let c = check("require_sbom", true, passed, detail.clone());
        if !passed {
            deny_reasons.push(format!("require_sbom: {detail}"));
        }
        checks.push(c);
    }
    if requirements.require_sbom_complete {
        let aggregate = report.sbom_aggregate.clone().unwrap_or_default();
        let passed = aggregate == "complete";
        let detail = if report.sbom_aggregate.is_none() {
            "the bundle's SBOM declares no composition aggregate - completeness is unknown"
                .to_string()
        } else {
            format!("the bundle's SBOM composition aggregate is '{aggregate}'")
        };
        let c = check("require_sbom_complete", true, passed, detail.clone());
        if !passed {
            deny_reasons.push(format!("require_sbom_complete: {detail}"));
        }
        checks.push(c);
    }
    for layer in &requirements.require_sbom_layers {
        let passed = report.sbom_layers.iter().any(|l| l == layer);
        let detail = if passed {
            format!("the bundle's SBOM carries {layer} layer components")
        } else {
            format!(
                "the bundle's SBOM carries no {layer} layer components (layers present: {})",
                if report.sbom_layers.is_empty() {
                    "none".to_string()
                } else {
                    report.sbom_layers.join(", ")
                }
            )
        };
        let id = format!("require_sbom_layer:{layer}");
        let c = check(&id, true, passed, detail.clone());
        if !passed {
            deny_reasons.push(format!("{id}: {detail}"));
        }
        checks.push(c);
    }
    if requirements.require_csaf {
        let detail = if report.csaf {
            "the bundle carries a CSAF 2.0 advisory document".to_string()
        } else {
            "the bundle carries no CSAF 2.0 advisory document".to_string()
        };
        let c = check("require_csaf", true, report.csaf, detail.clone());
        if !report.csaf {
            deny_reasons.push(format!("require_csaf: {detail}"));
        }
        checks.push(c);
    }
    if requirements.require_reproducibility {
        let passed = report.reproducibility;
        let detail = if report.reproducibility {
            "the bundle carries a reproducibility verdict".to_string()
        } else {
            "the bundle carries no reproducibility verdict".to_string()
        };
        let c = check("require_reproducibility", true, passed, detail.clone());
        if !passed {
            deny_reasons.push(format!("require_reproducibility: {detail}"));
        }
        checks.push(c);
    }
    if requirements.require_no_affected {
        let passed = affected == 0;
        let detail = format!("{affected} affected VEX statement(s)");
        let c = check("require_no_affected", true, passed, detail.clone());
        if !passed {
            deny_reasons.push(format!("require_no_affected: {detail}"));
        }
        checks.push(c);
    }
    if let Some(max) = requirements.max_affected {
        let passed = affected <= max;
        let detail = format!("{affected} affected VEX statement(s) (maximum {max})");
        let c = check("max_affected", true, passed, detail.clone());
        if !passed {
            deny_reasons.push(format!("max_affected: {detail}"));
        }
        checks.push(c);
    }
    if requirements.require_clean_vex {
        let total = affected + under_investigation;
        let passed = total == 0;
        let detail = format!(
            "{affected} affected + {under_investigation} under_investigation VEX statement(s)"
        );
        let c = check("require_clean_vex", true, passed, detail.clone());
        if !passed {
            deny_reasons.push(format!("require_clean_vex: {detail}"));
        }
        checks.push(c);
    }

    if requirements.require_vex {
        let passed = report.vex_statements > 0;
        let detail = if passed {
            format!(
                "the bundle's VEX carries {} statement(s)",
                report.vex_statements
            )
        } else {
            "the bundle's VEX carries 0 statements — no VEX determination covers the inventory"
                .to_string()
        };
        let c = check("require_vex", true, passed, detail.clone());
        if !passed {
            deny_reasons.push(format!("require_vex: {detail}"));
        }
        checks.push(c);
    }
    if requirements.require_timeline_closed {
        let (passed, detail) = match &report.cra_pack {
            Some(pack) if pack.timeline_deadlines == 0 => (
                false,
                "the CRA pack carries no Article 14 deadline rows".to_string(),
            ),
            Some(pack) => (
                pack.timeline_open == 0,
                format!(
                    "{} of {} Article 14 deadline row(s) are not met (open timeline: pending, late or missed)",
                    pack.timeline_open, pack.timeline_deadlines
                ),
            ),
            None => (
                false,
                "the target is not a CRA technical-documentation pack — it carries no Article 14 timeline".to_string(),
            ),
        };
        let c = check("require_timeline_closed", true, passed, detail.clone());
        if !passed {
            deny_reasons.push(format!("require_timeline_closed: {detail}"));
        }
        checks.push(c);
    }
    if let Some(max) = requirements.max_timeline_open {
        let open = report
            .cra_pack
            .as_ref()
            .map(|pack| pack.timeline_open)
            .unwrap_or(0);
        let passed = open <= max;
        let detail = match &report.cra_pack {
            Some(pack) => format!(
                "{} open Article 14 deadline row(s) of {} (maximum {max})",
                pack.timeline_open, pack.timeline_deadlines
            ),
            None => format!(
                "the target carries no Article 14 timeline (0 open deadline row(s), maximum {max})"
            ),
        };
        let c = check("max_timeline_open", true, passed, detail.clone());
        if !passed {
            deny_reasons.push(format!("max_timeline_open: {detail}"));
        }
        checks.push(c);
    }

    PolicySummary {
        target: label,
        report: Some(report),
        verify_error: None,
        requirements: requirements.clone(),
        checks,
        deny_reasons,
        refresh,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sig::{KeyringSource, PurePgpVerifier};

    struct EmptyKeyring;

    impl KeyringSource for EmptyKeyring {
        fn keyring(&self) -> Result<Vec<u8>, String> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn the_requirement_names_are_stable_and_ordered() {
        let reqs = PolicyRequirements {
            require_signed: true,
            require_provenance: Some("supplied".to_string()),
            require_cbom: true,
            require_csaf: true,
            require_sbom: true,
            require_sbom_complete: true,
            require_sbom_layers: vec!["payload".to_string(), "runtime".to_string()],
            require_reproducibility: true,
            require_no_affected: true,
            max_affected: Some(2),
            require_clean_vex: true,
            advisories: None,
            require_vex: true,
            require_timeline_closed: true,
            max_timeline_open: Some(0),
        };
        assert_eq!(
            reqs.names(),
            vec![
                "require_signed",
                "require_provenance:supplied",
                "require_cbom",
                "require_csaf",
                "require_sbom",
                "require_sbom_complete",
                "require_sbom_layer:payload",
                "require_sbom_layer:runtime",
                "require_reproducibility",
                "require_no_affected",
                "max_affected:2",
                "require_clean_vex",
                "require_vex",
                "require_timeline_closed",
                "max_timeline_open:0",
            ]
        );
    }

    #[test]
    fn an_absent_bundle_is_a_named_deny_with_the_verification_exit_code() {
        let dir =
            std::env::temp_dir().join(format!("tebako-policy-missing-{}", std::process::id()));
        let target = dir.join("does-not-exist");
        let summary = evaluate(
            &target,
            &EmptyKeyring,
            &PurePgpVerifier,
            &PolicyRequirements::default(),
        );
        assert_eq!(summary.decision(), "deny");
        assert_eq!(summary.exit_code(), EX_POLICY_DENY);
        let json = summary.to_json();
        assert_eq!(
            json.find("policy_summary_schema").unwrap().as_u64(),
            Some(POLICY_SUMMARY_SCHEMA)
        );
        assert_eq!(json.find("decision").unwrap().as_string().unwrap(), "deny");
        assert_eq!(summary.checks.len(), 1);
        assert_eq!(summary.checks[0].id, "bundle_integrity");
        assert_eq!(summary.checks[0].status, "fail");
    }

    #[test]
    fn a_malformed_manifest_denies_through_bundle_integrity() {
        let dir =
            std::env::temp_dir().join(format!("tebako-policy-malformed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("compliance.json"), "{ not json").unwrap();
        let summary = evaluate(
            &dir,
            &EmptyKeyring,
            &PurePgpVerifier,
            &PolicyRequirements {
                require_signed: true,
                ..PolicyRequirements::default()
            },
        );
        assert_eq!(summary.decision(), "deny");
        // a failed verification never gets past bundle_integrity: no
        // requirement check is evaluated on an unverified bundle
        assert_eq!(summary.checks.len(), 1);
        assert!(!summary.deny_reasons.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
