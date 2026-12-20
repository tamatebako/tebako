//! The conformance report: the machine-readable certification record
//! (`conformance_report_schema: 1`) and its human rendering.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::clause_map::{ClauseMap, KIT_NAME};

pub const REPORT_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub conformance_report_schema: u32,
    pub kit: String,
    pub kit_version: String,
    pub target: ReportTarget,
    pub clause_map: ReportClauseMap,
    /// `green` when every check passed, `red` otherwise.
    pub verdict: String,
    pub summary: Summary,
    pub checks: Vec<CheckOutcome>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReportTarget {
    /// `registry`, `factory-index`, `factory-release`, or `resolver`.
    pub kind: String,
    pub input: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReportClauseMap {
    pub schema: String,
    pub schema_version: u32,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub total: usize,
    pub passed: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct CheckOutcome {
    pub id: String,
    pub clause: String,
    pub surface: String,
    pub description: String,
    pub expected: String,
    /// `pass` or `fail`.
    pub status: String,
    pub observed: String,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

/// One check's raw result before the clause map supplies its metadata.
#[derive(Debug, Clone)]
pub struct SingleResult {
    pub passed: bool,
    pub observed: String,
    pub detail: String,
    pub exit_code: Option<i32>,
}

impl SingleResult {
    pub fn pass(observed: impl Into<String>, detail: impl Into<String>) -> Self {
        SingleResult {
            passed: true,
            observed: observed.into(),
            detail: detail.into(),
            exit_code: None,
        }
    }

    pub fn fail(observed: impl Into<String>, detail: impl Into<String>) -> Self {
        SingleResult {
            passed: false,
            observed: observed.into(),
            detail: detail.into(),
            exit_code: None,
        }
    }

    pub fn with_exit_code(mut self, exit_code: i32) -> Self {
        self.exit_code = Some(exit_code);
        self
    }
}

/// Assemble a report from the clause map and per-id results. Every test of
/// the requested surfaces gets a row in clause-map order; a test with no
/// produced result is a failure (the kit never silently drops a clause).
pub fn assemble(
    clause_map: &ClauseMap,
    target: ReportTarget,
    surfaces: &[&str],
    results: BTreeMap<String, SingleResult>,
) -> Report {
    let mut checks = Vec::new();
    let mut passed = 0usize;
    let mut failed = 0usize;
    for (group, test) in clause_map.tests_for(surfaces) {
        let clause = test.clause.clone().unwrap_or_else(|| group.clause.clone());
        let expected = test.expected.label();
        let result = results.get(&test.id).cloned().unwrap_or_else(|| {
            SingleResult::fail(
                "error:CheckMissing",
                format!(
                    "the kit produced no result for {} — the clause map and the runner disagree",
                    test.id
                ),
            )
        });
        if result.passed {
            passed += 1;
        } else {
            failed += 1;
        }
        checks.push(CheckOutcome {
            id: test.id.clone(),
            clause,
            surface: test.surface.clone(),
            description: test.description.clone(),
            expected,
            status: if result.passed { "pass" } else { "fail" }.to_string(),
            observed: result.observed,
            detail: result.detail,
            exit_code: result.exit_code,
        });
    }
    let total = passed + failed;
    let verdict = if failed == 0 { "green" } else { "red" }.to_string();
    Report {
        conformance_report_schema: REPORT_SCHEMA_VERSION,
        kit: KIT_NAME.to_string(),
        kit_version: env!("CARGO_PKG_VERSION").to_string(),
        target,
        clause_map: ReportClauseMap {
            schema: clause_map.schema.clone(),
            schema_version: clause_map.schema_version,
            sha256: clause_map.digest_sha256(),
        },
        verdict,
        summary: Summary {
            total,
            passed,
            failed,
        },
        checks,
    }
}

impl Report {
    pub fn is_green(&self) -> bool {
        self.verdict == "green"
    }

    /// The kit's verdict exit class: 0 green, 1 red.
    pub fn verdict_exit_code(&self) -> i32 {
        if self.is_green() {
            0
        } else {
            1
        }
    }

    pub fn json(&self) -> String {
        let mut text =
            serde_json::to_string_pretty(self).expect("the report is always serializable");
        text.push('\n');
        text
    }

    pub fn text(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "tebako-conformance report (schema {})\n",
            self.conformance_report_schema
        ));
        out.push_str(&format!(
            "target: {} {}",
            self.target.kind, self.target.input
        ));
        if let Some(sha) = &self.target.sha256 {
            out.push_str(&format!(" (sha256 {sha})"));
        }
        out.push('\n');
        out.push_str(&format!(
            "verdict: {} ({}/{} clause checks passed)\n",
            self.verdict.to_uppercase(),
            self.summary.passed,
            self.summary.total
        ));
        for check in &self.checks {
            out.push_str(&format!(
                "  [{}] {}  {}  {}\n",
                check.status.to_uppercase(),
                check.clause,
                check.id,
                check.description
            ));
            out.push_str(&format!(
                "         expected {}, observed {}",
                check.expected, check.observed
            ));
            if let Some(code) = check.exit_code {
                out.push_str(&format!(" (exit {code})"));
            }
            if !check.detail.is_empty() {
                out.push_str(&format!(" — {}", check.detail));
            }
            out.push('\n');
        }
        out.push_str(&format!(
            "tebako-conformance: {} ({} failed)\n",
            if self.is_green() {
                "CONFORMANT"
            } else {
                "NOT CONFORMANT"
            },
            self.summary.failed
        ));
        out
    }
}
