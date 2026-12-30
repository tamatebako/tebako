//! The controlled cross-system benchmark (tebako#1344, spec 27 §12):
//! the harness suite model, the row runner, the canonical methodology
//! digest, and the verdict-compatible signed-report + comparison-page
//! generator.
//!
//! The comparison is between mechanisms (tebako, Docker/OCI, Nix, uv,
//! npm, bun, conda, native host) running **the same fixtures** on the
//! same runner. Every row carries its mechanism's declarations (daemon/VM
//! requirement, jail, signing, reproducibility) so unlike things are never
//! compared silently, and a missing competitor is an explicit
//! `unavailable` row with a loud reason — never a pass.
//!
//! The report is a spec 47 verdict document (`kind: "benchmark"`,
//! `schema_version: 1`) with an additive `cross_system` block, so the
//! existing offline verifier (`tebako audit evidence verify`) and signer
//! (`tebako sign --no-sums`) apply unchanged. `tebako-bench` stays pure
//! Rust: signing is the external signer's job (tested in tebako-cli).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::BenchError;
use crate::exit;
use crate::sampler::{ChildSpec, Sample, Sampler};

// ------------------------------------------------------------- the suite

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrossSuite {
    pub schema_version: u32,
    pub name: String,
    pub methodology: Methodology,
    #[serde(default)]
    pub honest_wins: Vec<HonestWin>,
    #[serde(default)]
    pub tebako_wins: Vec<HonestWin>,
    pub mechanisms: BTreeMap<String, Mechanism>,
    pub workloads: BTreeMap<String, WorkloadFixture>,
    pub targets: Vec<Target>,
}

/// The canonical methodology fields (spec 27 §12). Serialized in struct
/// field order; `methodology_digest` hashes the compact JSON, and
/// `methodology.json` carries the pretty JSON — both byte-identical across
/// runs of the same suite document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Methodology {
    pub version: u32,
    pub cold_start_warm_cache: String,
    pub disk_size: String,
    pub peak_rss: String,
    pub offline_run: String,
    pub signature_verification: String,
    pub reproducibility: String,
    pub measurement: String,
    pub iterations: u32,
    pub timeout_s: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HonestWin {
    pub winner: String,
    pub aspect: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mechanism {
    pub label: String,
    #[serde(default)]
    pub probe: Vec<String>,
    #[serde(default)]
    pub version_cmd: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    pub declarations: Declarations,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Declarations {
    pub daemon_vm: DaemonVmDeclaration,
    pub jail: FeatureDeclaration,
    pub signing: FeatureDeclaration,
    pub reproducibility: ReproducibilityDeclaration,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonVmDeclaration {
    pub required: bool,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureDeclaration {
    pub included: bool,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReproducibilityDeclaration {
    pub supported: bool,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkloadFixture {
    pub description: String,
    pub fixture: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub mechanism: String,
    pub workload: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_cmd: Option<Vec<String>>,
    #[serde(default)]
    pub prepare: Vec<String>,
    pub command: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offline_command: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<DiskSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_verify: Option<VerifySpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reproducibility: Option<ReproSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskSpec {
    #[serde(default)]
    pub artifact_paths: Vec<String>,
    #[serde(default)]
    pub installed_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_command: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_command: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifySpec {
    pub command: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReproSpec {
    #[serde(default)]
    pub supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl Target {
    /// The row identity: `<mechanism>-<workload>`.
    pub fn row_id(&self) -> String {
        format!("{}-{}", self.mechanism, self.workload)
    }

    /// The `--row` selector: `<mechanism>:<workload>`.
    pub fn selector(&self) -> String {
        format!("{}:{}", self.mechanism, self.workload)
    }

    /// The exact local rerun command printed on the page and in the report.
    pub fn rerun_command(&self) -> String {
        format!(
            "benchmarks/cross-system/run.sh --row {} --out out/cross-{}",
            self.selector(),
            self.row_id()
        )
    }
}

impl CrossSuite {
    pub fn from_yaml(text: &str) -> Result<Self, serde_norway::Error> {
        serde_norway::from_str(text)
    }

    pub fn semantic_violations(&self) -> Vec<String> {
        let mut violations = Vec::new();
        if self.schema_version != 1 {
            violations.push(format!(
                "schema_version: expected 1, got {}",
                self.schema_version
            ));
        }
        if self.name.trim().is_empty() {
            violations.push("name: must not be empty".to_string());
        }
        if self.methodology.version != 1 {
            violations.push(format!(
                "methodology.version: expected 1, got {}",
                self.methodology.version
            ));
        }
        if self.methodology.iterations == 0 {
            violations.push("methodology.iterations: must be >= 1".to_string());
        }
        if self.methodology.timeout_s == 0 {
            violations.push("methodology.timeout_s: must be > 0".to_string());
        }
        for (field, text) in [
            (
                "cold_start_warm_cache",
                &self.methodology.cold_start_warm_cache,
            ),
            ("disk_size", &self.methodology.disk_size),
            ("peak_rss", &self.methodology.peak_rss),
            ("offline_run", &self.methodology.offline_run),
            (
                "signature_verification",
                &self.methodology.signature_verification,
            ),
            ("reproducibility", &self.methodology.reproducibility),
            ("measurement", &self.methodology.measurement),
        ] {
            if text.trim().is_empty() {
                violations.push(format!("methodology.{field}: must not be empty"));
            }
        }
        for (id, mech) in &self.mechanisms {
            if mech.label.trim().is_empty() {
                violations.push(format!("mechanisms.{id}.label: must not be empty"));
            }
            for (field, note) in [
                ("declarations.daemon_vm", &mech.declarations.daemon_vm.note),
                ("declarations.jail", &mech.declarations.jail.note),
                ("declarations.signing", &mech.declarations.signing.note),
                (
                    "declarations.reproducibility",
                    &mech.declarations.reproducibility.note,
                ),
            ] {
                if note.trim().is_empty() {
                    violations.push(format!("mechanisms.{id}.{field}.note: must not be empty"));
                }
            }
        }
        for (id, wl) in &self.workloads {
            if wl.description.trim().is_empty() {
                violations.push(format!("workloads.{id}.description: must not be empty"));
            }
            if wl.fixture.trim().is_empty() {
                violations.push(format!("workloads.{id}.fixture: must not be empty"));
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        for (i, t) in self.targets.iter().enumerate() {
            let at = format!("targets[{i}] ({})", t.selector());
            let mech = match self.mechanisms.get(&t.mechanism) {
                Some(m) => m,
                None => {
                    violations.push(format!("{at}: unknown mechanism '{}'", t.mechanism));
                    continue;
                }
            };
            if !self.workloads.contains_key(&t.workload) {
                violations.push(format!("{at}: unknown workload '{}'", t.workload));
            }
            if !seen.insert(t.selector()) {
                violations.push(format!(
                    "targets[{i}]: duplicate row '{}' — one row per mechanism × workload",
                    t.selector()
                ));
            }
            if t.command.is_empty() {
                violations.push(format!("{at}: command: must not be empty"));
            }
            let effective_version_cmd = t
                .version_cmd
                .as_ref()
                .filter(|v| !v.is_empty())
                .or_else(|| (!mech.version_cmd.is_empty()).then_some(&mech.version_cmd));
            if effective_version_cmd.is_none() {
                violations.push(format!(
                    "{at}: no version_cmd on the target or mechanism — versions must be recorded"
                ));
            }
            let effective_pin = t.pin.as_ref().or(mech.pin.as_ref());
            if effective_pin
                .map(String::as_str)
                .unwrap_or("")
                .trim()
                .is_empty()
            {
                violations.push(format!(
                    "{at}: no pin on the target or mechanism — versions are pinned, never floating"
                ));
            }
        }
        violations
    }
}

/// The compact canonical methodology JSON and its sha256 digest.
pub fn methodology_digest(m: &Methodology) -> String {
    match serde_json::to_vec(m) {
        Ok(bytes) => sha256_hex(&bytes),
        Err(_) => String::new(),
    }
}

pub fn methodology_pretty(m: &Methodology) -> String {
    let mut s = serde_json::to_string_pretty(m).unwrap_or_default();
    s.push('\n');
    s
}

// ------------------------------------------------------------- the rows

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrossRowsFile {
    pub schema_version: u32,
    pub suite: String,
    pub methodology: Methodology,
    pub methodology_sha256: String,
    pub generated_at: String,
    pub runner: CrossRunner,
    pub rows: Vec<CrossRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrossRunner {
    pub runs_on: String,
    pub os: String,
    pub arch: String,
    pub cpus: u32,
    pub ram_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_os: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_version: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RowStatus {
    Ok,
    Failed,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RowVersions {
    pub mechanism_label: String,
    pub pin: String,
    pub observed: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrossRow {
    pub id: String,
    pub mechanism: String,
    pub workload: String,
    pub status: RowStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub versions: RowVersions,
    pub methodology_sha256: String,
    pub declarations: Declarations,
    pub rerun: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measurements: Option<Measurements>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl CrossRow {
    /// The `--row` selector spelling: `<mechanism>:<workload>`.
    pub fn selector(&self) -> String {
        format!("{}:{}", self.mechanism, self.workload)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Measurements {
    pub cold_start_warm_cache_s: f64,
    pub iterations: u32,
    pub artifact_disk_bytes: Option<u64>,
    pub installed_disk_bytes: Option<u64>,
    pub peak_rss_bytes: u64,
    pub offline_run: OfflineOutcome,
    pub signature_verify: SignatureVerifyOutcome,
    pub reproducibility: ReproducibilityOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfflineOutcome {
    pub status: OfflineStatus,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OfflineStatus {
    Pass,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SignatureVerifyOutcome {
    pub status: SignatureStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<f64>,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SignatureStatus {
    Measured,
    Failed,
    Untested,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReproducibilityOutcome {
    pub status: ReproStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReproStatus {
    Reproduced,
    NotReproduced,
    Untested,
    Unsupported,
    Failed,
}

impl CrossRowsFile {
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        let mut s = serde_json::to_string_pretty(self)?;
        s.push('\n');
        Ok(s)
    }

    pub fn semantic_violations(&self) -> Vec<String> {
        let mut violations = Vec::new();
        if self.schema_version != 1 {
            violations.push(format!(
                "schema_version: expected 1, got {}",
                self.schema_version
            ));
        }
        if self.suite.trim().is_empty() {
            violations.push("suite: must not be empty".to_string());
        }
        if !is_hex_digest(&self.methodology_sha256) {
            violations.push("methodology_sha256: must be 64 lowercase hex chars".to_string());
        }
        let want = methodology_digest(&self.methodology);
        if want != self.methodology_sha256 {
            violations.push(format!(
                "methodology_sha256: {want} is the digest of the embedded methodology, document says {}",
                self.methodology_sha256
            ));
        }
        if self.runner.cpus == 0 {
            violations.push("runner.cpus: must be >= 1".to_string());
        }
        if self.runner.ram_bytes == 0 {
            violations.push("runner.ram_bytes: must be >= 1".to_string());
        }
        let mut ids = std::collections::BTreeSet::new();
        for (i, row) in self.rows.iter().enumerate() {
            let at = format!("rows[{i}] ({})", row.id);
            if !ids.insert(row.id.clone()) {
                violations.push(format!("{at}: duplicate row id"));
            }
            if row.id.trim().is_empty()
                || row.mechanism.trim().is_empty()
                || row.workload.trim().is_empty()
            {
                violations.push(format!(
                    "{at}: id, mechanism and workload must be non-empty"
                ));
            }
            if row.rerun.trim().is_empty() {
                violations.push(format!("{at}: rerun must name the exact local command"));
            }
            if row.methodology_sha256 != self.methodology_sha256 {
                violations.push(format!(
                    "{at}: methodology_sha256 disagrees with the rows document"
                ));
            }
            match row.status {
                RowStatus::Ok => {
                    if row.reason.is_some() {
                        violations.push(format!("{at}: an ok row carries no reason"));
                    }
                    match &row.measurements {
                        None => violations.push(format!("{at}: an ok row carries measurements")),
                        Some(m) => {
                            if !m.cold_start_warm_cache_s.is_finite()
                                || m.cold_start_warm_cache_s < 0.0
                            {
                                violations.push(format!(
                                    "{at}: cold_start_warm_cache_s must be a finite number >= 0"
                                ));
                            }
                            if m.iterations == 0 {
                                violations.push(format!("{at}: iterations must be >= 1"));
                            }
                            if m.offline_run.detail.trim().is_empty() {
                                violations
                                    .push(format!("{at}: offline_run.detail must not be empty"));
                            }
                            if m.signature_verify.detail.trim().is_empty() {
                                violations.push(format!(
                                    "{at}: signature_verify.detail must not be empty"
                                ));
                            }
                            if m.reproducibility.detail.trim().is_empty() {
                                violations.push(format!(
                                    "{at}: reproducibility.detail must not be empty"
                                ));
                            }
                            if let Some(s) = m.signature_verify.seconds {
                                if !s.is_finite() || s < 0.0 {
                                    violations.push(format!(
                                        "{at}: signature_verify.seconds must be >= 0"
                                    ));
                                }
                            }
                        }
                    }
                }
                RowStatus::Failed | RowStatus::Unavailable => {
                    if row.measurements.is_some() {
                        violations.push(format!(
                            "{at}: a {} row carries no measurements",
                            status_token(row.status)
                        ));
                    }
                    if row
                        .reason
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or("")
                        .is_empty()
                    {
                        violations.push(format!(
                            "{at}: a {} row carries a loud reason (never a silent gap)",
                            status_token(row.status)
                        ));
                    }
                }
            }
        }
        violations
    }
}

fn status_token(s: RowStatus) -> &'static str {
    match s {
        RowStatus::Ok => "ok",
        RowStatus::Failed => "failed",
        RowStatus::Unavailable => "unavailable",
    }
}

// ------------------------------------------------------------- the report

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrossReport {
    pub schema_version: u32,
    pub kind: String,
    pub id: String,
    pub created_at: String,
    pub subject: Vec<VerdictSubject>,
    pub inputs: VerdictInputs,
    pub result: VerdictResult,
    pub evidence: Vec<EvidenceRow>,
    pub signature: SignatureBlock,
    pub cross_system: CrossSystemReport,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerdictSubject {
    pub kind: String,
    #[serde(rename = "ref")]
    pub reference: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerdictInputs {
    pub runner: String,
    pub toolchain: String,
    pub os: String,
    pub triplet: String,
    pub tebako_version: String,
    pub source_commit: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerdictResult {
    pub status: String,
    pub checks: Vec<VerdictCheck>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerdictCheck {
    pub name: String,
    pub status: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceRow {
    pub name: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignatureBlock {
    pub signed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classical: Option<SignatureArm>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pqc: Option<SignatureArm>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignatureArm {
    pub asc: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrossSystemReport {
    pub schema_version: u32,
    pub suite: String,
    pub methodology: Methodology,
    pub methodology_sha256: String,
    pub mechanisms: Vec<MechanismReportRow>,
    pub rows: Vec<CrossRow>,
    pub honest_wins: Vec<HonestWin>,
    pub tebako_wins: Vec<HonestWin>,
    pub artifacts: Vec<ArtifactRef>,
    pub citation: CitationInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MechanismReportRow {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    pub declarations: Declarations,
    pub observed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactRef {
    pub name: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CitationInfo {
    pub rule: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report_url: Option<String>,
    pub report_sidecar: String,
}

impl CrossReport {
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }

    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        let mut s = serde_json::to_string_pretty(self)?;
        s.push('\n');
        Ok(s)
    }

    pub fn semantic_violations(&self) -> Vec<String> {
        let mut violations = Vec::new();
        if self.schema_version != 1 {
            violations.push(format!(
                "schema_version: expected 1, got {}",
                self.schema_version
            ));
        }
        if self.kind != "benchmark" {
            violations.push(format!("kind: expected benchmark, got '{}'", self.kind));
        }
        if self.id.is_empty()
            || !self
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        {
            violations
                .push("id: must match [A-Za-z0-9._-]+ (the spec 47 verdict grammar)".to_string());
        }
        if !is_rfc3339_utc(&self.created_at) {
            violations.push(
                "created_at: must be RFC 3339 UTC second precision (YYYY-MM-DDTHH:MM:SSZ)"
                    .to_string(),
            );
        }
        if self.subject.is_empty() {
            violations.push("subject: must carry at least one row".to_string());
        }
        for (i, s) in self.subject.iter().enumerate() {
            if s.reference.trim().is_empty() {
                violations.push(format!("subject[{i}]: ref must not be empty"));
            }
            match s.kind.as_str() {
                "tag" => {
                    if !s.commit.as_deref().map(is_commit_digest).unwrap_or(false) {
                        violations.push(format!(
                            "subject[{i}]: a tag subject carries a 40/64-hex commit"
                        ));
                    }
                }
                "artifact" => {
                    if !s.sha256.as_deref().map(is_hex_digest).unwrap_or(false) {
                        violations.push(format!(
                            "subject[{i}]: an artifact subject carries a 64-hex sha256"
                        ));
                    }
                    if s.reference.contains('/') || s.reference.contains('\\') {
                        violations.push(format!("subject[{i}]: artifact ref must be a bare name"));
                    }
                }
                "release" => {}
                other => violations.push(format!("subject[{i}]: unknown subject kind '{other}'")),
            }
        }
        for (name, value) in [
            ("inputs.runner", &self.inputs.runner),
            ("inputs.toolchain", &self.inputs.toolchain),
            ("inputs.os", &self.inputs.os),
            ("inputs.triplet", &self.inputs.triplet),
            ("inputs.tebako_version", &self.inputs.tebako_version),
        ] {
            if value.trim().is_empty() {
                violations.push(format!("{name}: must not be empty"));
            }
        }
        if !is_commit_digest(&self.inputs.source_commit) {
            violations.push("inputs.source_commit: must be 40 or 64 hex chars".to_string());
        }
        if !matches!(
            self.result.status.as_str(),
            "pass" | "fail" | "inconclusive"
        ) {
            violations.push(format!(
                "result.status: expected pass|fail|inconclusive, got '{}'",
                self.result.status
            ));
        }
        for (i, c) in self.result.checks.iter().enumerate() {
            if c.name.trim().is_empty() || c.detail.trim().is_empty() {
                violations.push(format!(
                    "result.checks[{i}]: name and detail must not be empty"
                ));
            }
            if !matches!(c.status.as_str(), "pass" | "fail" | "skip") {
                violations.push(format!(
                    "result.checks[{i}]: status must be pass|fail|skip, got '{}'",
                    c.status
                ));
            }
            if let Some(d) = &c.digest {
                if !is_hex_digest(d) {
                    violations.push(format!("result.checks[{i}]: digest must be 64 hex chars"));
                }
            }
        }
        if self.result.status == "pass" && self.result.checks.iter().any(|c| c.status == "fail") {
            violations
                .push("result: pass alongside a fail check (result-inconsistent)".to_string());
        }
        let mut names = std::collections::BTreeSet::new();
        for (i, e) in self.evidence.iter().enumerate() {
            if !names.insert(e.name.clone()) {
                violations.push(format!(
                    "evidence[{i}]: duplicate evidence name '{}'",
                    e.name
                ));
            }
            if e.name.is_empty()
                || e.name == "."
                || e.name == ".."
                || e.name.contains('/')
                || e.name.contains('\\')
            {
                violations.push(format!("evidence[{i}]: name must be a bare file name"));
            }
            if !is_hex_digest(&e.sha256) {
                violations.push(format!("evidence[{i}]: sha256 must be 64 lowercase hex"));
            }
        }
        let cs = &self.cross_system;
        if cs.schema_version != 1 {
            violations.push(format!(
                "cross_system.schema_version: expected 1, got {}",
                cs.schema_version
            ));
        }
        if !is_hex_digest(&cs.methodology_sha256) {
            violations.push("cross_system.methodology_sha256: must be 64 hex chars".to_string());
        }
        let want = methodology_digest(&cs.methodology);
        if want != cs.methodology_sha256 {
            violations.push(format!(
                "cross_system.methodology_sha256: {want} is the digest of the embedded methodology"
            ));
        }
        if cs.suite != cs.suite.trim() || cs.suite.is_empty() {
            violations.push("cross_system.suite: must not be empty".to_string());
        }
        let mut row_ids = std::collections::BTreeSet::new();
        for (i, row) in cs.rows.iter().enumerate() {
            let at = format!("cross_system.rows[{i}] ({})", row.id);
            if !row_ids.insert(row.id.clone()) {
                violations.push(format!("{at}: duplicate row id"));
            }
            if row.methodology_sha256 != cs.methodology_sha256 {
                violations.push(format!(
                    "{at}: row methodology_sha256 disagrees with the report"
                ));
            }
            match row.status {
                RowStatus::Ok => {
                    if row.measurements.is_none() {
                        violations.push(format!("{at}: an ok row carries measurements"));
                    }
                }
                RowStatus::Failed | RowStatus::Unavailable => {
                    if row
                        .reason
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or("")
                        .is_empty()
                    {
                        violations.push(format!(
                            "{at}: a {} row carries a loud reason",
                            status_token(row.status)
                        ));
                    }
                }
            }
        }
        if cs.rows.iter().any(|r| r.status == RowStatus::Failed) && self.result.status != "fail" {
            violations
                .push("result.status: a failed row requires result.status = fail".to_string());
        }
        if cs.rows.iter().any(|r| r.status == RowStatus::Unavailable)
            && self.result.status == "pass"
        {
            violations.push(
                "result.status: an unavailable row is a loud gap; result cannot be pass"
                    .to_string(),
            );
        }
        violations
    }
}

pub fn report_validate_text(text: &str) -> Result<Vec<String>, BenchError> {
    let mut violations = Vec::new();
    let value: serde_json::Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => return Ok(vec![format!("json: {e}")]),
    };
    let schema: serde_json::Value = serde_json::from_str(crate::validate::CROSS_REPORT_SCHEMA)
        .map_err(|e| {
            BenchError::operational(format!(
                "the embedded cross-report schema does not parse (harness bug): {e}"
            ))
        })?;
    let validator = jsonschema::validator_for(&schema).map_err(|e| {
        BenchError::operational(format!(
            "the embedded cross-report schema does not compile (harness bug): {e}"
        ))
    })?;
    for e in validator.iter_errors(&value) {
        violations.push(format!("schema: {}: {e}", e.instance_path));
    }
    match CrossReport::from_json(text) {
        Ok(r) => violations.extend(
            r.semantic_violations()
                .into_iter()
                .map(|v| format!("semantic: {v}")),
        ),
        Err(e) => violations.push(format!("model: {e}")),
    }
    Ok(violations)
}

// ------------------------------------------------------------- runner

pub struct RunOptions {
    pub suite: PathBuf,
    pub out: PathBuf,
    /// `--row <mechanism>:<workload>` filters (empty = every target).
    pub rows: Vec<String>,
    pub iterations: Option<u32>,
    pub created_at: Option<String>,
    pub runner_label: Option<String>,
}

/// The one-command local run entry: execute the selected targets, write
/// `<out>/rows.json`, `<out>/methodology.json` (canonical, byte-identical
/// for the same suite) and the per-asset `<rows>.sha256` sidecar.
pub fn run_targets(opts: &RunOptions) -> Result<u8, BenchError> {
    let suite_text = std::fs::read_to_string(&opts.suite).map_err(|e| {
        BenchError::operational(format!("cannot read {}: {e}", opts.suite.display()))
    })?;
    let suite = CrossSuite::from_yaml(&suite_text).map_err(|e| {
        BenchError::operational(format!("cannot parse {}: {e}", opts.suite.display()))
    })?;
    let violations = suite.semantic_violations();
    if !violations.is_empty() {
        return Err(BenchError::operational(format!(
            "{}: invalid cross-system suite:\n  {}",
            opts.suite.display(),
            violations.join("\n  ")
        )));
    }
    let suite_dir = opts
        .suite
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let suite_dir = std::fs::canonicalize(&suite_dir).unwrap_or(suite_dir);

    let selected: Vec<&Target> = if opts.rows.is_empty() {
        suite.targets.iter().collect()
    } else {
        let mut selected = Vec::new();
        for sel in &opts.rows {
            let target = suite
                .targets
                .iter()
                .find(|t| t.selector() == *sel)
                .ok_or_else(|| {
                    BenchError::operational(format!(
                        "--row '{sel}': no such row in {} (known: {})",
                        opts.suite.display(),
                        suite
                            .targets
                            .iter()
                            .map(|t| t.selector())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                })?;
            selected.push(target);
        }
        selected
    };

    std::fs::create_dir_all(&opts.out).map_err(|e| {
        BenchError::operational(format!("cannot create {}: {e}", opts.out.display()))
    })?;
    let out = std::fs::canonicalize(&opts.out).unwrap_or_else(|_| opts.out.clone());
    let methodology = suite.methodology.clone();
    let digest = methodology_digest(&methodology);
    let iterations = opts.iterations.unwrap_or(methodology.iterations).max(1);
    let timeout = Duration::from_secs(methodology.timeout_s.max(1));

    let runner = runner_meta(opts.runner_label.as_deref());
    let mut rows = Vec::new();
    for target in &selected {
        let row = run_one_target(
            &suite, &suite_dir, &out, target, &digest, iterations, timeout,
        )?;
        rows.push(row);
    }

    let generated_at = opts.created_at.clone().unwrap_or_else(now_rfc3339);
    let rows_file = CrossRowsFile {
        schema_version: 1,
        suite: suite.name.clone(),
        methodology: methodology.clone(),
        methodology_sha256: digest.clone(),
        generated_at,
        runner,
        rows,
    };
    let violations = rows_file.semantic_violations();
    if !violations.is_empty() {
        return Err(BenchError::operational(format!(
            "cross run produced an invalid rows document (harness bug): {}",
            violations.join("; ")
        )));
    }
    let rows_json = rows_file
        .to_json()
        .map_err(|e| BenchError::operational(format!("rows serialize: {e}")))?;
    let rows_path = out.join("rows.json");
    std::fs::write(&rows_path, &rows_json).map_err(|e| {
        BenchError::operational(format!("cannot write {}: {e}", rows_path.display()))
    })?;
    write_sidecar(&rows_path, rows_json.as_bytes())?;
    let methodology_path = out.join("methodology.json");
    std::fs::write(&methodology_path, methodology_pretty(&methodology)).map_err(|e| {
        BenchError::operational(format!("cannot write {}: {e}", methodology_path.display()))
    })?;

    for row in &rows_file.rows {
        match row.status {
            RowStatus::Ok => println!(
                "OK      {}  cold_start={:.3}s rss={}B offline={}",
                row.id,
                row.measurements
                    .as_ref()
                    .map(|m| m.cold_start_warm_cache_s)
                    .unwrap_or_default(),
                row.measurements
                    .as_ref()
                    .map(|m| m.peak_rss_bytes)
                    .unwrap_or_default(),
                row.measurements
                    .as_ref()
                    .map(|m| offline_token(m.offline_run.status))
                    .unwrap_or("?")
            ),
            RowStatus::Failed => println!(
                "FAILED  {}  {}",
                row.id,
                row.reason.as_deref().unwrap_or("")
            ),
            RowStatus::Unavailable => println!(
                "SKIPPED {}  unavailable: {}",
                row.id,
                row.reason.as_deref().unwrap_or("")
            ),
        }
    }
    println!(
        "rows: {} (methodology {} · sha256 {})",
        rows_path.display(),
        methodology.version,
        digest
    );

    let any_ok = rows_file.rows.iter().any(|r| r.status == RowStatus::Ok);
    if any_ok {
        Ok(exit::OK)
    } else {
        Ok(exit::INVALID)
    }
}

fn offline_token(s: OfflineStatus) -> &'static str {
    match s {
        OfflineStatus::Pass => "pass",
        OfflineStatus::Fail => "fail",
    }
}

pub(crate) fn runner_meta(override_label: Option<&str>) -> CrossRunner {
    let os = std::env::consts::OS.to_string();
    let arch = std::env::consts::ARCH.to_string();
    let runs_on = override_label
        .map(String::from)
        .or_else(|| std::env::var("CROSS_SYSTEM_RUNNER").ok())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("local {os}-{arch}"));
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1)
        .max(1);
    let ram_bytes = crate::ram_total_bytes().unwrap_or(1).max(1);
    let env_nonempty = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    CrossRunner {
        runs_on,
        os,
        arch,
        cpus,
        ram_bytes,
        image_os: env_nonempty("ImageOS"),
        image_version: env_nonempty("ImageVersion"),
    }
}

struct RunCtx {
    fixture: PathBuf,
    work: PathBuf,
    out: PathBuf,
    cwd: PathBuf,
}

impl RunCtx {
    fn render(&self, argv: &[String], artifact: Option<&Path>) -> Vec<String> {
        argv.iter().map(|a| self.render_arg(a, artifact)).collect()
    }

    fn render_arg(&self, arg: &str, artifact: Option<&Path>) -> String {
        let mut s = arg
            .replace("{fixture}", &self.fixture.display().to_string())
            .replace("{work}", &self.work.display().to_string())
            .replace("{out}", &self.out.display().to_string());
        if let Some(a) = artifact {
            s = s.replace("{artifact}", &a.display().to_string());
        }
        s
    }
}

fn run_one_target(
    suite: &CrossSuite,
    suite_dir: &Path,
    out: &Path,
    target: &Target,
    methodology_sha: &str,
    iterations: u32,
    timeout: Duration,
) -> Result<CrossRow, BenchError> {
    let mechanism = suite.mechanisms.get(&target.mechanism).ok_or_else(|| {
        BenchError::operational(format!("unknown mechanism {}", target.mechanism))
    })?;
    let workload = suite
        .workloads
        .get(&target.workload)
        .ok_or_else(|| BenchError::operational(format!("unknown workload {}", target.workload)))?;
    let row_id = target.row_id();
    let row_out = out.join(&row_id);
    let log_dir = out.join("logs").join(&row_id);
    let work = row_out.join("work");
    // Clean the row's own scratch/log dirs so a rerun is independent.
    let _ = std::fs::remove_dir_all(&log_dir);
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&log_dir).map_err(|e| {
        BenchError::operational(format!("cannot create {}: {e}", log_dir.display()))
    })?;
    std::fs::create_dir_all(&work)
        .map_err(|e| BenchError::operational(format!("cannot create {}: {e}", work.display())))?;
    let fixture = suite_dir.join(&workload.fixture);
    let pin = target
        .pin
        .clone()
        .or_else(|| mechanism.pin.clone())
        .unwrap_or_default();
    let base_versions = RowVersions {
        mechanism_label: mechanism.label.clone(),
        pin: pin.clone(),
        observed: String::new(),
    };
    let rerun = target.rerun_command();
    let ctx = RunCtx {
        fixture,
        work: work.clone(),
        out: row_out.clone(),
        cwd: work.clone(),
    };
    let mut notes: Vec<String> = Vec::new();
    if let Some(n) = &target.notes {
        if !n.trim().is_empty() {
            notes.push(n.clone());
        }
    }
    let mut sampler = Sampler::new();
    let mut log_seq = 0u32;
    let mut next_log = |label: &str| -> PathBuf {
        log_seq += 1;
        log_dir.join(format!("{log_seq:02}-{label}.log"))
    };

    let unavailable = |reason: String, observed: String, notes: Vec<String>| CrossRow {
        id: row_id.clone(),
        mechanism: target.mechanism.clone(),
        workload: target.workload.clone(),
        status: RowStatus::Unavailable,
        reason: Some(reason),
        versions: RowVersions {
            observed,
            ..base_versions.clone()
        },
        methodology_sha256: methodology_sha.to_string(),
        declarations: mechanism.declarations.clone(),
        rerun: rerun.clone(),
        measurements: None,
        notes,
    };
    let failed = |reason: String, observed: String, notes: Vec<String>| CrossRow {
        id: row_id.clone(),
        mechanism: target.mechanism.clone(),
        workload: target.workload.clone(),
        status: RowStatus::Failed,
        reason: Some(reason),
        versions: RowVersions {
            observed,
            ..base_versions.clone()
        },
        methodology_sha256: methodology_sha.to_string(),
        declarations: mechanism.declarations.clone(),
        rerun: rerun.clone(),
        measurements: None,
        notes,
    };

    if !ctx.fixture.is_dir() {
        return Ok(failed(
            format!("fixture directory missing: {}", ctx.fixture.display()),
            String::new(),
            notes,
        ));
    }

    let env_base = vec![
        (
            "CROSS_SYSTEM_MECHANISM".to_string(),
            target.mechanism.clone(),
        ),
        ("CROSS_SYSTEM_WORKLOAD".to_string(), target.workload.clone()),
    ];

    // 1. Availability probe (loud skip, never a false pass).
    let probe_argv = target
        .probe
        .clone()
        .or_else(|| (!mechanism.probe.is_empty()).then_some(mechanism.probe.clone()));
    if let Some(probe) = probe_argv {
        if !probe.is_empty() {
            let log = next_log("probe");
            let argv = ctx.render(&probe, None);
            match run_sample(&mut sampler, &argv, &ctx.cwd, &env_base, &log, timeout) {
                Err(e) => {
                    return Ok(unavailable(
                        format!("mechanism '{}' unavailable: {e}", target.mechanism),
                        String::new(),
                        notes,
                    ))
                }
                Ok(s) if s.timed_out => {
                    return Ok(unavailable(
                        format!(
                            "mechanism '{}' probe timed out after {}s",
                            target.mechanism,
                            timeout.as_secs()
                        ),
                        String::new(),
                        notes,
                    ))
                }
                Ok(s) if s.exit != 0 => {
                    let tail = log_tail(&log);
                    return Ok(unavailable(
                        format!(
                            "mechanism '{}' probe exited {}: {}",
                            target.mechanism, s.exit, tail
                        ),
                        String::new(),
                        notes,
                    ));
                }
                Ok(_) => {}
            }
        }
    }

    // 2. Version probe + pin match.
    let version_cmd = target
        .version_cmd
        .clone()
        .unwrap_or_else(|| mechanism.version_cmd.clone());
    let version_log = next_log("version");
    let version_argv = ctx.render(&version_cmd, None);
    let observed = match run_sample(
        &mut sampler,
        &version_argv,
        &ctx.cwd,
        &env_base,
        &version_log,
        timeout,
    ) {
        Err(e) => {
            return Ok(failed(
                format!("version command failed to spawn: {e}"),
                String::new(),
                notes,
            ))
        }
        Ok(s) if s.timed_out => {
            return Ok(failed(
                format!("version command timed out after {}s", timeout.as_secs()),
                String::new(),
                notes,
            ))
        }
        Ok(s) if s.exit != 0 => {
            return Ok(failed(
                format!(
                    "version command exited {}: {}",
                    s.exit,
                    log_tail(&version_log)
                ),
                String::new(),
                notes,
            ))
        }
        Ok(_) => log_text(&version_log),
    };
    let observed = observed.trim().replace(['\r', '\n'], " ");
    if !pin.trim().is_empty() && !observed.contains(&pin) {
        return Ok(failed(
            format!("version pin mismatch: observed '{observed}' does not contain pinned '{pin}'"),
            observed,
            notes,
        ));
    }

    // 3. Prepare (outside the measured span).
    if !target.prepare.is_empty() {
        let log = next_log("prepare");
        let argv = ctx.render(&target.prepare, None);
        match run_sample(&mut sampler, &argv, &ctx.cwd, &env_base, &log, timeout) {
            Err(e) => {
                return Ok(failed(
                    format!("prepare failed to spawn: {e}"),
                    observed,
                    notes,
                ))
            }
            Ok(s) if s.timed_out => {
                return Ok(failed(
                    format!("prepare timed out after {}s", timeout.as_secs()),
                    observed,
                    notes,
                ))
            }
            Ok(s) if s.exit != 0 => {
                return Ok(failed(
                    format!("prepare exited {}: {}", s.exit, log_tail(&log)),
                    observed,
                    notes,
                ));
            }
            Ok(_) => {}
        }
    }

    // 4. Primer (unmeasured warm cache) + measured invocations.
    let command = ctx.render(&target.command, None);
    let prime_log = next_log("prime");
    match run_sample(
        &mut sampler,
        &command,
        &ctx.cwd,
        &env_base,
        &prime_log,
        timeout,
    ) {
        Err(e) => {
            return Ok(failed(
                format!("primer failed to spawn: {e}"),
                observed,
                notes,
            ))
        }
        Ok(s) if s.timed_out => {
            return Ok(failed(
                format!("primer timed out after {}s", timeout.as_secs()),
                observed,
                notes,
            ))
        }
        Ok(s) if s.exit != 0 => {
            return Ok(failed(
                format!("primer exited {}: {}", s.exit, log_tail(&prime_log)),
                observed,
                notes,
            ));
        }
        Ok(_) => {}
    }
    let mut samples: Vec<Sample> = Vec::new();
    for i in 1..=iterations {
        let log = next_log(&format!("iter-{i}"));
        match run_sample(&mut sampler, &command, &ctx.cwd, &env_base, &log, timeout) {
            Err(e) => {
                return Ok(failed(
                    format!("measured iteration {i} failed to spawn: {e}"),
                    observed,
                    notes,
                ))
            }
            Ok(s) if s.timed_out => {
                return Ok(failed(
                    format!(
                        "measured iteration {i} timed out after {}s",
                        timeout.as_secs()
                    ),
                    observed,
                    notes,
                ))
            }
            Ok(s) if s.exit != 0 => {
                return Ok(failed(
                    format!(
                        "measured iteration {i} exited {}: {}",
                        s.exit,
                        log_tail(&log)
                    ),
                    observed,
                    notes,
                ));
            }
            Ok(s) => samples.push(s),
        }
    }
    let cold_start_warm_cache_s = median(samples.iter().map(|s| s.wall_s).collect());
    let peak_rss_bytes = samples.iter().map(|s| s.peak_rss_bytes).max().unwrap_or(0);

    // 5. Disk size (artifact + installed).
    let mut disk_notes: Vec<String> = Vec::new();
    let (artifact_disk_bytes, installed_disk_bytes) = measure_disk(
        target.disk.as_ref(),
        &ctx,
        &mut sampler,
        &mut next_log,
        &env_base,
        timeout,
        &mut disk_notes,
    )?;
    notes.extend(disk_notes);

    // 6. Offline probe.
    let offline_argv = match &target.offline_command {
        Some(cmd) => ctx.render(cmd, None),
        None => command.clone(),
    };
    let offline_detail_tail = target
        .offline_command
        .as_ref()
        .map(|_| "target-declared offline command")
        .unwrap_or("workload command");
    let offline_log = next_log("offline");
    let mut offline_env = env_base.clone();
    for (k, v) in [
        ("HTTP_PROXY", "http://127.0.0.1:9"),
        ("HTTPS_PROXY", "http://127.0.0.1:9"),
        ("ALL_PROXY", "http://127.0.0.1:9"),
        ("http_proxy", "http://127.0.0.1:9"),
        ("https_proxy", "http://127.0.0.1:9"),
        ("all_proxy", "http://127.0.0.1:9"),
        ("NO_PROXY", ""),
        ("no_proxy", ""),
        ("TEBAKO_OFFLINE", "1"),
        ("CROSS_SYSTEM_OFFLINE", "1"),
    ] {
        offline_env.push((k.to_string(), v.to_string()));
    }
    let offline_run = match run_sample(
        &mut sampler,
        &offline_argv,
        &ctx.cwd,
        &offline_env,
        &offline_log,
        timeout,
    ) {
        Err(e) => OfflineOutcome {
            status: OfflineStatus::Fail,
            detail: format!("{offline_detail_tail} could not spawn with proxy env: {e}"),
        },
        Ok(s) if s.timed_out => OfflineOutcome {
            status: OfflineStatus::Fail,
            detail: format!(
                "{offline_detail_tail} timed out under offline env after {}s",
                timeout.as_secs()
            ),
        },
        Ok(s) if s.exit != 0 => OfflineOutcome {
            status: OfflineStatus::Fail,
            detail: format!(
                "{offline_detail_tail} exited {} under offline env (proxies -> closed 127.0.0.1:9, TEBAKO_OFFLINE=1): {}",
                s.exit,
                log_tail(&offline_log)
            ),
        },
        Ok(_) => OfflineOutcome {
            status: OfflineStatus::Pass,
            detail: format!(
                "{offline_detail_tail} exited 0 with HTTP(S)/ALL_PROXY -> closed loopback 127.0.0.1:9 and TEBAKO_OFFLINE=1"
            ),
        },
    };

    // 7. Signature/trust verification time.
    let signature_verify = match &target.signature_verify {
        Some(spec) => {
            let log = next_log("signature-verify");
            let argv = ctx.render(&spec.command, None);
            let detail_prefix = spec
                .detail
                .clone()
                .unwrap_or_else(|| "declared signature/trust verification command".to_string());
            match run_sample(&mut sampler, &argv, &ctx.cwd, &env_base, &log, timeout) {
                Err(e) => SignatureVerifyOutcome {
                    status: SignatureStatus::Failed,
                    seconds: None,
                    detail: format!("{detail_prefix} failed to spawn: {e}"),
                },
                Ok(s) if s.timed_out => SignatureVerifyOutcome {
                    status: SignatureStatus::Failed,
                    seconds: Some(s.wall_s),
                    detail: format!("{detail_prefix} timed out after {}s", timeout.as_secs()),
                },
                Ok(s) if s.exit != 0 => SignatureVerifyOutcome {
                    status: SignatureStatus::Failed,
                    seconds: Some(s.wall_s),
                    detail: format!("{detail_prefix} exited {}: {}", s.exit, log_tail(&log)),
                },
                Ok(s) => SignatureVerifyOutcome {
                    status: SignatureStatus::Measured,
                    seconds: Some(s.wall_s),
                    detail: detail_prefix,
                },
            }
        }
        None => {
            if mechanism.declarations.signing.included {
                SignatureVerifyOutcome {
                    status: SignatureStatus::Untested,
                    seconds: None,
                    detail: "mechanism declares signing/trust; no verification command authored for this target in slice 0".to_string(),
                }
            } else {
                SignatureVerifyOutcome {
                    status: SignatureStatus::Unsupported,
                    seconds: None,
                    detail: format!(
                        "mechanism declares no signing/trust layer ({})",
                        mechanism.declarations.signing.note
                    ),
                }
            }
        }
    };

    // 8. Reproducibility outcome (where a command is declared).
    let reproducibility = match &target.reproducibility {
        Some(spec) if !spec.supported => ReproducibilityOutcome {
            status: ReproStatus::Unsupported,
            digest: None,
            detail: spec
                .detail
                .clone()
                .unwrap_or_else(|| "declared unsupported for this target".to_string()),
        },
        Some(spec) => match &spec.command {
            None => ReproducibilityOutcome {
                status: ReproStatus::Untested,
                digest: None,
                detail: spec.detail.clone().unwrap_or_else(|| {
                    "reproducibility command not authored for this target in slice 0".to_string()
                }),
            },
            Some(repro_cmd) => {
                let name = spec
                    .artifact_name
                    .clone()
                    .unwrap_or_else(|| "artifact.bin".to_string());
                let mut digests = Vec::new();
                let mut failure: Option<String> = None;
                for round in 1..=2 {
                    let artifact = work.join(format!("repro-{round}")).join(&name);
                    if let Some(parent) = artifact.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| {
                            BenchError::operational(format!(
                                "cannot create {}: {e}",
                                parent.display()
                            ))
                        })?;
                    }
                    let _ = std::fs::remove_file(&artifact);
                    let argv = ctx.render(repro_cmd, Some(&artifact));
                    let log = next_log(&format!("repro-{round}"));
                    match run_sample(&mut sampler, &argv, &ctx.cwd, &env_base, &log, timeout) {
                        Err(e) => {
                            failure = Some(format!("round {round} failed to spawn: {e}"));
                            break;
                        }
                        Ok(s) if s.timed_out => {
                            failure = Some(format!("round {round} timed out"));
                            break;
                        }
                        Ok(s) if s.exit != 0 => {
                            failure = Some(format!(
                                "round {round} exited {}: {}",
                                s.exit,
                                log_tail(&log)
                            ));
                            break;
                        }
                        Ok(_) => match std::fs::read(&artifact) {
                            Ok(bytes) if !bytes.is_empty() => {
                                digests.push(sha256_hex(&bytes));
                            }
                            Ok(_) => {
                                failure = Some(format!("round {round} produced an empty artifact"));
                                break;
                            }
                            Err(e) => {
                                failure = Some(format!(
                                    "round {round} produced no artifact at {}: {e}",
                                    artifact.display()
                                ));
                                break;
                            }
                        },
                    }
                }
                match (failure, digests.as_slice()) {
                    (Some(reason), _) => ReproducibilityOutcome {
                        status: ReproStatus::Failed,
                        digest: None,
                        detail: reason,
                    },
                    (None, [a, b]) if a == b => ReproducibilityOutcome {
                        status: ReproStatus::Reproduced,
                        digest: Some(a.clone()),
                        detail: format!(
                            "two independent runs produced byte-identical {name} (sha256 {a})"
                        ),
                    },
                    (None, [a, b]) => ReproducibilityOutcome {
                        status: ReproStatus::NotReproduced,
                        digest: None,
                        detail: format!(
                            "two runs differed: round 1 sha256 {a}, round 2 sha256 {b}"
                        ),
                    },
                    _ => ReproducibilityOutcome {
                        status: ReproStatus::Failed,
                        digest: None,
                        detail: "reproducibility probe did not produce two artifacts".to_string(),
                    },
                }
            }
        },
        None => {
            if mechanism.declarations.reproducibility.supported {
                ReproducibilityOutcome {
                    status: ReproStatus::Untested,
                    digest: None,
                    detail: "mechanism declares reproducibility support; no reproducibility command authored for this target in slice 0".to_string(),
                }
            } else {
                ReproducibilityOutcome {
                    status: ReproStatus::Unsupported,
                    digest: None,
                    detail: format!(
                        "mechanism declares no reproducibility contract ({})",
                        mechanism.declarations.reproducibility.note
                    ),
                }
            }
        }
    };

    Ok(CrossRow {
        id: row_id,
        mechanism: target.mechanism.clone(),
        workload: target.workload.clone(),
        status: RowStatus::Ok,
        reason: None,
        versions: RowVersions {
            mechanism_label: mechanism.label.clone(),
            pin,
            observed,
        },
        methodology_sha256: methodology_sha.to_string(),
        declarations: mechanism.declarations.clone(),
        rerun,
        measurements: Some(Measurements {
            cold_start_warm_cache_s,
            iterations,
            artifact_disk_bytes,
            installed_disk_bytes,
            peak_rss_bytes,
            offline_run,
            signature_verify,
            reproducibility,
        }),
        notes,
    })
}

#[allow(clippy::too_many_arguments)]
fn measure_disk(
    spec: Option<&DiskSpec>,
    ctx: &RunCtx,
    sampler: &mut Sampler,
    next_log: &mut impl FnMut(&str) -> PathBuf,
    env: &[(String, String)],
    timeout: Duration,
    notes: &mut Vec<String>,
) -> Result<(Option<u64>, Option<u64>), BenchError> {
    let Some(spec) = spec else {
        notes.push("disk: no disk paths/commands authored for this target".to_string());
        return Ok((None, None));
    };
    let artifact = measure_one_disk(
        "artifact",
        &spec.artifact_paths,
        spec.artifact_command.as_deref(),
        ctx,
        sampler,
        next_log,
        env,
        timeout,
        notes,
    )?;
    let installed = measure_one_disk(
        "installed",
        &spec.installed_paths,
        spec.installed_command.as_deref(),
        ctx,
        sampler,
        next_log,
        env,
        timeout,
        notes,
    )?;
    Ok((artifact, installed))
}

#[allow(clippy::too_many_arguments)]
fn measure_one_disk(
    label: &str,
    paths: &[String],
    command: Option<&[String]>,
    ctx: &RunCtx,
    sampler: &mut Sampler,
    next_log: &mut impl FnMut(&str) -> PathBuf,
    env: &[(String, String)],
    timeout: Duration,
    notes: &mut Vec<String>,
) -> Result<Option<u64>, BenchError> {
    if let Some(cmd) = command {
        let log = next_log(&format!("disk-{label}"));
        let argv = ctx.render(cmd, None);
        let timeout = timeout.min(Duration::from_secs(30));
        match run_sample(sampler, &argv, &ctx.cwd, env, &log, timeout) {
            Ok(s) if !s.timed_out && s.exit == 0 => {
                let text = log_text(&log);
                let parsed = text
                    .lines()
                    .rev()
                    .find_map(|l| l.trim().parse::<u64>().ok());
                if let Some(bytes) = parsed {
                    return Ok(Some(bytes));
                }
                notes.push(format!(
                    "{label} disk command produced no integer byte count: {}",
                    log_tail(&log)
                ));
                return Ok(None);
            }
            Ok(s) if s.timed_out => {
                notes.push(format!("{label} disk command timed out"));
                return Ok(None);
            }
            Ok(s) => {
                notes.push(format!(
                    "{label} disk command exited {}: {}",
                    s.exit,
                    log_tail(&log)
                ));
                return Ok(None);
            }
            Err(e) => {
                notes.push(format!("{label} disk command failed to spawn: {e}"));
                return Ok(None);
            }
        }
    }
    if paths.is_empty() {
        notes.push(format!("{label} disk: no path declared"));
        return Ok(None);
    }
    let mut total: u64 = 0;
    let mut found = false;
    for raw in paths {
        let rendered = ctx.render_arg(raw, None);
        match path_bytes(Path::new(&rendered)) {
            Ok(Some(bytes)) => {
                found = true;
                total = total.saturating_add(bytes);
            }
            Ok(None) => notes.push(format!("{label} disk: declared path missing: {rendered}")),
            Err(e) => notes.push(format!("{label} disk: cannot measure {rendered}: {e}")),
        }
    }
    Ok(if found { Some(total) } else { None })
}

pub(crate) fn path_bytes(path: &Path) -> std::io::Result<Option<u64>> {
    let md = match std::fs::symlink_metadata(path) {
        Ok(md) => md,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if md.file_type().is_symlink() {
        return Ok(Some(0));
    }
    if md.is_file() {
        return Ok(Some(md.len()));
    }
    if md.is_dir() {
        let mut total: u64 = 0;
        let mut entries: Vec<_> = std::fs::read_dir(path)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let child = entry.path();
            if let Some(bytes) = path_bytes(&child)? {
                total = total.saturating_add(bytes);
            }
        }
        return Ok(Some(total));
    }
    Ok(Some(0))
}

pub(crate) fn run_sample(
    sampler: &mut Sampler,
    argv: &[String],
    cwd: &Path,
    env: &[(String, String)],
    log_path: &Path,
    timeout: Duration,
) -> Result<Sample, String> {
    // Unique log per invocation: remove a stale file so log_tail reads only
    // this run's bytes (the sampler appends).
    let _ = std::fs::remove_file(log_path);
    sampler
        .run(&ChildSpec {
            argv: argv.to_vec(),
            cwd: cwd.to_path_buf(),
            env: env.to_vec(),
            log_path: log_path.to_path_buf(),
            timeout,
        })
        .map_err(|e| e.message)
}

pub(crate) fn log_text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

pub(crate) fn log_tail(path: &Path) -> String {
    let text = log_text(path);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return "(no output)".to_string();
    }
    let tail: String = trimmed
        .chars()
        .rev()
        .take(240)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    tail.replace(['\r', '\n'], " | ")
}

pub(crate) fn median(mut values: Vec<f64>) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = values.len();
    if n % 2 == 1 {
        values[n / 2]
    } else {
        (values[n / 2 - 1] + values[n / 2]) / 2.0
    }
}

// ------------------------------------------------------------- report

pub struct ReportOptions {
    pub suite: PathBuf,
    pub rows: PathBuf,
    pub md: PathBuf,
    pub json: PathBuf,
    pub id: Option<String>,
    pub created_at: Option<String>,
    pub runner: Option<String>,
    pub toolchain: Option<String>,
    pub os: Option<String>,
    pub triplet: Option<String>,
    pub tebako_version: Option<String>,
    pub source_commit: Option<String>,
    pub tag: Option<String>,
    pub signature_claim: SignatureClaim,
    pub artifact_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureClaim {
    None,
    Classical,
    Pqc,
    Both,
}

impl SignatureClaim {
    pub fn parse(s: &str) -> Result<Self, BenchError> {
        match s {
            "none" => Ok(SignatureClaim::None),
            "classical" => Ok(SignatureClaim::Classical),
            "pqc" => Ok(SignatureClaim::Pqc),
            "both" => Ok(SignatureClaim::Both),
            other => Err(BenchError::operational(format!(
                "unknown signature claim '{other}' (expected none|classical|pqc|both)"
            ))),
        }
    }
}

pub fn report(req: &ReportOptions) -> Result<u8, BenchError> {
    let suite_text = std::fs::read_to_string(&req.suite).map_err(|e| {
        BenchError::operational(format!("cannot read {}: {e}", req.suite.display()))
    })?;
    let suite = CrossSuite::from_yaml(&suite_text).map_err(|e| {
        BenchError::operational(format!("cannot parse {}: {e}", req.suite.display()))
    })?;
    let violations = suite.semantic_violations();
    if !violations.is_empty() {
        return Err(BenchError::operational(format!(
            "{}: invalid cross-system suite:\n  {}",
            req.suite.display(),
            violations.join("\n  ")
        )));
    }
    let rows_bytes = std::fs::read(&req.rows)
        .map_err(|e| BenchError::operational(format!("cannot read {}: {e}", req.rows.display())))?;
    let rows_text = String::from_utf8_lossy(&rows_bytes);
    let rows_file = CrossRowsFile::from_json(&rows_text).map_err(|e| {
        BenchError::operational(format!("cannot parse {}: {e}", req.rows.display()))
    })?;
    let violations = rows_file.semantic_violations();
    if !violations.is_empty() {
        return Err(BenchError::operational(format!(
            "{}: invalid rows document:\n  {}",
            req.rows.display(),
            violations.join("\n  ")
        )));
    }
    if rows_file.suite != suite.name {
        return Err(BenchError::operational(format!(
            "rows document is for suite '{}', systems.yaml is '{}'",
            rows_file.suite, suite.name
        )));
    }
    let suite_digest = methodology_digest(&suite.methodology);
    if rows_file.methodology_sha256 != suite_digest {
        return Err(BenchError::operational(format!(
            "rows document methodology sha256 {} disagrees with systems.yaml's {} — rerun the rows against the current suite",
            rows_file.methodology_sha256, suite_digest
        )));
    }

    // Evidence files must sit beside the report so the spec 47 offline
    // verifier finds them in the same directory (the local verification
    // contract).
    let json_dir = req
        .json
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    std::fs::create_dir_all(&json_dir).map_err(|e| {
        BenchError::operational(format!("cannot create {}: {e}", json_dir.display()))
    })?;
    let json_dir = std::fs::canonicalize(&json_dir).unwrap_or(json_dir);
    let rows_parent = req
        .rows
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let rows_parent = std::fs::canonicalize(&rows_parent).unwrap_or(rows_parent);
    let md_parent = req
        .md
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let md_parent = std::fs::canonicalize(&md_parent).unwrap_or(md_parent);
    if rows_parent != json_dir || md_parent != json_dir {
        return Err(BenchError::operational(format!(
            "report, page and rows must share one directory so evidence verification finds them beside the verdict (json: {}, md: {}, rows: {})",
            json_dir.display(),
            md_parent.display(),
            rows_parent.display()
        )));
    }
    let bare_name = |p: &Path| -> Result<String, BenchError> {
        p.file_name()
            .and_then(|n| n.to_str())
            .map(String::from)
            .ok_or_else(|| {
                BenchError::operational(format!("path has no file name: {}", p.display()))
            })
    };
    let report_name = bare_name(&req.json)?;
    let page_name = bare_name(&req.md)?;
    let rows_name = bare_name(&req.rows)?;

    let created_at = req.created_at.clone().unwrap_or_else(now_rfc3339);
    let source_commit = req
        .source_commit
        .clone()
        .or_else(|| std::env::var("SOURCE_COMMIT").ok())
        .or_else(|| std::env::var("GITHUB_SHA").ok())
        .unwrap_or_else(|| "0000000000000000000000000000000000000000".to_string());
    if !is_commit_digest(&source_commit) {
        return Err(BenchError::operational(format!(
            "source commit '{source_commit}' must be 40 or 64 hex chars"
        )));
    }
    let runner = req
        .runner
        .clone()
        .unwrap_or_else(|| rows_file.runner.runs_on.clone());
    let toolchain = req.toolchain.clone().unwrap_or_else(|| {
        format!(
            "tebako-bench {} + pinned competitor mechanisms ({} methodology v{})",
            env!("CARGO_PKG_VERSION"),
            suite.name,
            suite.methodology.version
        )
    });
    let os = req
        .os
        .clone()
        .unwrap_or_else(|| rows_file.runner.os.clone());
    let triplet = req
        .triplet
        .clone()
        .unwrap_or_else(|| default_triplet(&rows_file.runner.os, &rows_file.runner.arch));
    let tebako_version = req
        .tebako_version
        .clone()
        .or_else(|| {
            std::env::var("TEBAKO_VERSION")
                .ok()
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    let tag = req.tag.clone().unwrap_or_else(|| "untagged".to_string());
    let id = req.id.clone().unwrap_or_else(|| {
        let compact = created_at
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>();
        format!(
            "cross-bench-{}-{}",
            compact.chars().take(15).collect::<String>(),
            &suite_digest[..8]
        )
    });

    let checks: Vec<VerdictCheck> = rows_file.rows.iter().map(check_for_row).collect();
    let any_fail = rows_file.rows.iter().any(|r| r.status == RowStatus::Failed);
    let any_unavailable = rows_file
        .rows
        .iter()
        .any(|r| r.status == RowStatus::Unavailable);
    let result_status = if any_fail {
        "fail"
    } else if any_unavailable || rows_file.rows.is_empty() {
        "inconclusive"
    } else {
        "pass"
    };

    let rows_sha = sha256_hex(&rows_bytes);
    let artifact_url = req.artifact_url.clone().filter(|s| !s.trim().is_empty());
    let url_for = |name: &str| -> Option<String> {
        artifact_url
            .as_ref()
            .map(|base| format!("{}/{}", base.trim_end_matches('/'), name))
    };

    let mut mechanisms: Vec<MechanismReportRow> = suite
        .mechanisms
        .iter()
        .map(|(id, mech)| {
            let mut observed: Vec<String> = rows_file
                .rows
                .iter()
                .filter(|r| r.mechanism == *id && !r.versions.observed.is_empty())
                .map(|r| r.versions.observed.clone())
                .collect();
            observed.sort();
            observed.dedup();
            MechanismReportRow {
                id: id.clone(),
                label: mech.label.clone(),
                pin: mech.pin.clone(),
                declarations: mech.declarations.clone(),
                observed,
            }
        })
        .collect();
    mechanisms.sort_by(|a, b| a.id.cmp(&b.id));

    let citation = CitationInfo {
        rule: "Cite the immutable artifact URL plus its sha256 digest (and the code/release tag); a CI run id, when shown, is secondary only and its absence must never break the page (spec 47 §1).".to_string(),
        artifact_url: artifact_url.clone(),
        report_url: url_for(&report_name),
        report_sidecar: format!("{report_name}.sha256"),
    };

    let signature = match req.signature_claim {
        SignatureClaim::None => SignatureBlock {
            signed: false,
            classical: None,
            pqc: None,
        },
        SignatureClaim::Classical => SignatureBlock {
            signed: true,
            classical: Some(SignatureArm {
                asc: format!("{report_name}.asc"),
                keyid: None,
            }),
            pqc: None,
        },
        SignatureClaim::Pqc => SignatureBlock {
            signed: true,
            classical: None,
            pqc: Some(SignatureArm {
                asc: format!("{report_name}.pqc.asc"),
                keyid: None,
            }),
        },
        SignatureClaim::Both => SignatureBlock {
            signed: true,
            classical: Some(SignatureArm {
                asc: format!("{report_name}.asc"),
                keyid: None,
            }),
            pqc: Some(SignatureArm {
                asc: format!("{report_name}.pqc.asc"),
                keyid: None,
            }),
        },
    };

    // Render the page before the report so its digest can be evidence.
    let page = render_page(
        &suite,
        &rows_file,
        &id,
        &created_at,
        &runner,
        &toolchain,
        &os,
        &triplet,
        &tebako_version,
        &source_commit,
        &tag,
        result_status,
        &checks,
        &mechanisms,
        &rows_sha,
        &rows_name,
        &page_name,
        &report_name,
        artifact_url.as_deref(),
    );
    std::fs::write(&req.md, page.as_bytes())
        .map_err(|e| BenchError::operational(format!("cannot write {}: {e}", req.md.display())))?;
    let page_sha = sha256_hex(page.as_bytes());

    let artifacts = vec![
        ArtifactRef {
            name: rows_name.clone(),
            sha256: rows_sha.clone(),
            url: url_for(&rows_name),
        },
        ArtifactRef {
            name: page_name.clone(),
            sha256: page_sha.clone(),
            url: url_for(&page_name),
        },
    ];
    let evidence = vec![
        EvidenceRow {
            name: rows_name.clone(),
            sha256: rows_sha.clone(),
        },
        EvidenceRow {
            name: page_name.clone(),
            sha256: page_sha.clone(),
        },
    ];
    let subject = vec![
        VerdictSubject {
            kind: "tag".to_string(),
            reference: tag,
            commit: Some(source_commit.clone()),
            sha256: None,
        },
        VerdictSubject {
            kind: "artifact".to_string(),
            reference: rows_name.clone(),
            commit: None,
            sha256: Some(rows_sha.clone()),
        },
        VerdictSubject {
            kind: "artifact".to_string(),
            reference: page_name.clone(),
            commit: None,
            sha256: Some(page_sha.clone()),
        },
    ];

    let report = CrossReport {
        schema_version: 1,
        kind: "benchmark".to_string(),
        id,
        created_at,
        subject,
        inputs: VerdictInputs {
            runner,
            toolchain,
            os,
            triplet,
            tebako_version,
            source_commit,
        },
        result: VerdictResult {
            status: result_status.to_string(),
            checks,
        },
        evidence,
        signature,
        cross_system: CrossSystemReport {
            schema_version: 1,
            suite: suite.name.clone(),
            methodology: suite.methodology.clone(),
            methodology_sha256: suite_digest,
            mechanisms,
            rows: rows_file.rows.clone(),
            honest_wins: suite.honest_wins.clone(),
            tebako_wins: suite.tebako_wins.clone(),
            artifacts,
            citation,
        },
    };
    let report_json = report
        .to_json()
        .map_err(|e| BenchError::operational(format!("report serialize: {e}")))?;
    let violations = report_validate_text(&report_json)?;
    if !violations.is_empty() {
        return Err(BenchError::operational(format!(
            "cross report produced an invalid report document (harness bug): {}",
            violations.join("; ")
        )));
    }
    std::fs::write(&req.json, report_json.as_bytes()).map_err(|e| {
        BenchError::operational(format!("cannot write {}: {e}", req.json.display()))
    })?;
    write_sidecar(&req.json, report_json.as_bytes())?;
    write_sidecar(&req.md, page.as_bytes())?;
    write_sidecar(&req.rows, &rows_bytes)?;

    println!(
        "report: {} ({}) · page {} · rows {} · signature claim {}",
        req.json.display(),
        result_status,
        req.md.display(),
        req.rows.display(),
        match req.signature_claim {
            SignatureClaim::None => "none (unsigned-first)",
            SignatureClaim::Classical => "classical",
            SignatureClaim::Pqc => "pqc",
            SignatureClaim::Both => "classical+pqc",
        }
    );
    Ok(exit::OK)
}

fn check_for_row(row: &CrossRow) -> VerdictCheck {
    match row.status {
        RowStatus::Ok => {
            let m = row.measurements.as_ref();
            let detail = match m {
                Some(m) => format!(
                    "cold_start_warm_cache={:.3}s iterations={} peak_rss={}B offline={} signature_verify={} reproducibility={}",
                    m.cold_start_warm_cache_s,
                    m.iterations,
                    m.peak_rss_bytes,
                    offline_token(m.offline_run.status),
                    signature_token(m.signature_verify.status),
                    repro_token(m.reproducibility.status)
                ),
                None => "ok (measurements missing — invalid row)".to_string(),
            };
            VerdictCheck {
                name: row.id.clone(),
                status: "pass".to_string(),
                detail,
                digest: None,
            }
        }
        RowStatus::Failed => VerdictCheck {
            name: row.id.clone(),
            status: "fail".to_string(),
            detail: format!(
                "failed: {}",
                row.reason.as_deref().unwrap_or("no reason given")
            ),
            digest: None,
        },
        RowStatus::Unavailable => VerdictCheck {
            name: row.id.clone(),
            status: "skip".to_string(),
            detail: format!(
                "unavailable (skipped loudly, never counted as a pass): {}",
                row.reason.as_deref().unwrap_or("no reason given")
            ),
            digest: None,
        },
    }
}

fn signature_token(s: SignatureStatus) -> &'static str {
    match s {
        SignatureStatus::Measured => "measured",
        SignatureStatus::Failed => "failed",
        SignatureStatus::Untested => "untested",
        SignatureStatus::Unsupported => "unsupported",
    }
}

fn repro_token(s: ReproStatus) -> &'static str {
    match s {
        ReproStatus::Reproduced => "reproduced",
        ReproStatus::NotReproduced => "not-reproduced",
        ReproStatus::Untested => "untested",
        ReproStatus::Unsupported => "unsupported",
        ReproStatus::Failed => "failed",
    }
}

// ------------------------------------------------------------- markdown page

#[allow(clippy::too_many_arguments)]
fn render_page(
    suite: &CrossSuite,
    rows_file: &CrossRowsFile,
    id: &str,
    created_at: &str,
    runner: &str,
    toolchain: &str,
    os: &str,
    triplet: &str,
    tebako_version: &str,
    source_commit: &str,
    tag: &str,
    result_status: &str,
    checks: &[VerdictCheck],
    mechanisms: &[MechanismReportRow],
    rows_sha: &str,
    rows_name: &str,
    page_name: &str,
    report_name: &str,
    artifact_url: Option<&str>,
) -> String {
    let mut md = String::new();
    md.push_str(&format!(
        "# Cross-system benchmark report — {}\n\n",
        suite.name
    ));
    md.push_str(&format!("- Verdict id: `{id}`\n"));
    md.push_str(&format!(
        "- Result: **{}** ({} pass, {} skip, {} fail)\n",
        result_status,
        checks.iter().filter(|c| c.status == "pass").count(),
        checks.iter().filter(|c| c.status == "skip").count(),
        checks.iter().filter(|c| c.status == "fail").count(),
    ));
    md.push_str(&format!(
        "- Created at: `{created_at}` · tag `{tag}` · source commit `{source_commit}`\n"
    ));
    md.push_str(&format!(
        "- Report artifact: `{report_name}` (sha256 in `{report_name}.sha256`; evidence page `{page_name}`, rows `{rows_name}`)\n"
    ));
    md.push_str(&format!(
        "- Methodology: v{} · sha256 `{}` (byte-identical across runs of `benchmarks/cross-system/systems.yaml`)\n",
        suite.methodology.version, rows_file.methodology_sha256
    ));
    if let Some(url) = artifact_url {
        md.push_str(&format!(
            "- Artifact URL: {}/{report_name} (cite the immutable URL + its sha256 digest + the tag)",
            url.trim_end_matches('/')
        ));
        md.push('\n');
    } else {
        md.push_str("- Artifact URL: local artifact; when published, cite its immutable URL + sha256 digest + tag (spec 47 §1)\n");
    }
    md.push_str("\n## Methodology\n\n");
    let m = &suite.methodology;
    for (label, text) in [
        ("Cold start (warm cache)", &m.cold_start_warm_cache),
        ("Disk size", &m.disk_size),
        ("Peak RSS", &m.peak_rss),
        ("Offline run", &m.offline_run),
        ("Signature/trust verification", &m.signature_verification),
        ("Reproducibility", &m.reproducibility),
        ("Measurement", &m.measurement),
    ] {
        md.push_str(&format!("- **{label}:** {}\n", collapse(text)));
    }
    md.push_str(&format!(
        "- **Iterations / timeout:** {} measured iterations after one primer run; {} s timeout per command.\n\n",
        m.iterations, m.timeout_s
    ));

    md.push_str("## Run inputs\n\n");
    md.push_str(&format!("- Runner: {runner}\n"));
    md.push_str(&format!("- Toolchain: {toolchain}\n"));
    md.push_str(&format!("- OS: {os} · triplet: {triplet}\n"));
    md.push_str(&format!("- tebako version: {tebako_version}\n"));
    md.push_str(&format!(
        "- Runner host: {} cpus, {} bytes RAM\n\n",
        rows_file.runner.cpus, rows_file.runner.ram_bytes
    ));

    md.push_str("## Version matrix\n\n");
    md.push_str("| Mechanism | Label | Pin | Observed version |\n|---|---|---|---|\n");
    for mech in mechanisms {
        md.push_str(&format!(
            "| {} | {} | {} | {} |\n",
            mech.id,
            escape_pipe(&mech.label),
            mech.pin
                .as_deref()
                .map(escape_cell)
                .unwrap_or_else(|| "—".to_string()),
            if mech.observed.is_empty() {
                "—".to_string()
            } else {
                escape_cell(&mech.observed.join("; "))
            }
        ));
    }
    md.push('\n');
    md.push_str("Per-row observed versions:\n\n");
    md.push_str(
        "| Row | Mechanism | Workload | Pin | Observed | Status |\n|---|---|---|---|---|---|\n",
    );
    for row in &rows_file.rows {
        md.push_str(&format!(
            "| `{}` | {} | {} | {} | {} | {} |\n",
            row.id,
            row.mechanism,
            row.workload,
            escape_cell(&row.versions.pin),
            if row.versions.observed.is_empty() {
                "—".to_string()
            } else {
                escape_cell(&row.versions.observed)
            },
            status_token(row.status)
        ));
    }
    md.push('\n');

    md.push_str("## Mechanism declarations (what each includes / does not include)\n\n");
    md.push_str("| Mechanism | Daemon/VM required | Jail | Signing | Reproducibility |\n|---|---|---|---|---|\n");
    for mech in mechanisms {
        let d = &mech.declarations;
        md.push_str(&format!(
            "| {} | {} — {} | {} — {} | {} — {} | {} — {} |\n",
            mech.id,
            yes_no(d.daemon_vm.required),
            escape_cell(&d.daemon_vm.note),
            yes_no(d.jail.included),
            escape_cell(&d.jail.note),
            yes_no(d.signing.included),
            escape_cell(&d.signing.note),
            yes_no(d.reproducibility.supported),
            escape_cell(&d.reproducibility.note),
        ));
    }
    md.push('\n');

    md.push_str("## Measurements\n\n");
    md.push_str("| Row | Mechanism | Workload | Cold start (warm cache) s | Artifact disk (B) | Installed disk (B) | Peak RSS (B) | Offline run | Signature verify | Reproducibility |\n|---|---|---|---|---|---|---|---|---|---|\n");
    for row in rows_file.rows.iter().filter(|r| r.status == RowStatus::Ok) {
        let Some(m) = &row.measurements else {
            continue;
        };
        let sig = match m.signature_verify.seconds {
            Some(s) => format!("{} ({:.4}s)", signature_token(m.signature_verify.status), s),
            None => signature_token(m.signature_verify.status).to_string(),
        };
        let repro = match &m.reproducibility.digest {
            Some(d) => format!(
                "{} ({})",
                repro_token(m.reproducibility.status),
                &d[..12.min(d.len())]
            ),
            None => repro_token(m.reproducibility.status).to_string(),
        };
        md.push_str(&format!(
            "| `{}` | {} | {} | {:.3} | {} | {} | {} | {} | {} | {} |\n",
            row.id,
            row.mechanism,
            row.workload,
            m.cold_start_warm_cache_s,
            m.artifact_disk_bytes
                .map(|v| v.to_string())
                .unwrap_or_else(|| "—".to_string()),
            m.installed_disk_bytes
                .map(|v| v.to_string())
                .unwrap_or_else(|| "—".to_string()),
            m.peak_rss_bytes,
            offline_token(m.offline_run.status),
            sig,
            repro,
        ));
    }
    md.push('\n');
    if rows_file.rows.iter().all(|r| r.status != RowStatus::Ok) {
        md.push_str("_No row completed a measurement in this run._\n\n");
    }

    let skipped: Vec<&CrossRow> = rows_file
        .rows
        .iter()
        .filter(|r| r.status == RowStatus::Unavailable)
        .collect();
    md.push_str("## Skipped / unavailable rows (loud gaps)\n\n");
    if skipped.is_empty() {
        md.push_str("None.\n\n");
    } else {
        md.push_str(
            "These rows did NOT run and are NEVER counted as a pass (report result is `inconclusive` when any row is unavailable).\n\n",
        );
        for row in skipped {
            md.push_str(&format!(
                "- `{}` ({} / {}): **unavailable** — {}\n",
                row.id,
                row.mechanism,
                row.workload,
                collapse(row.reason.as_deref().unwrap_or("no reason given"))
            ));
        }
        md.push('\n');
    }

    let failed: Vec<&CrossRow> = rows_file
        .rows
        .iter()
        .filter(|r| r.status == RowStatus::Failed)
        .collect();
    md.push_str("## Failed rows\n\n");
    if failed.is_empty() {
        md.push_str("None.\n\n");
    } else {
        for row in failed {
            md.push_str(&format!(
                "- `{}` ({} / {}): **failed** — {}\n",
                row.id,
                row.mechanism,
                row.workload,
                collapse(row.reason.as_deref().unwrap_or("no reason given"))
            ));
        }
        md.push('\n');
    }

    md.push_str("## Where competitors win (honest losses)\n\n");
    for win in &suite.honest_wins {
        md.push_str(&format!(
            "- **{} — {}:** {}\n",
            win.winner,
            win.aspect,
            collapse(&win.detail)
        ));
    }
    if suite.honest_wins.is_empty() {
        md.push_str("(none recorded in systems.yaml — a comparison page without honest losses is incomplete)\n");
    }
    md.push_str("\n## Where tebako wins\n\n");
    for win in &suite.tebako_wins {
        md.push_str(&format!(
            "- **{} — {}:** {}\n",
            win.winner,
            win.aspect,
            collapse(&win.detail)
        ));
    }
    if suite.tebako_wins.is_empty() {
        md.push_str("(none recorded in systems.yaml)\n");
    }
    md.push('\n');

    md.push_str("## Rerun one row locally\n\n");
    md.push_str(
        "One documented command reproduces one row and writes the same methodology fields:\n\n",
    );
    md.push_str("```console\n$ benchmarks/cross-system/run.sh --row native:hello-runtime --out out/cross-native-hello-runtime\n```\n\n");
    md.push_str("Exact per-row rerun commands:\n\n");
    for row in &rows_file.rows {
        md.push_str(&format!("- `{}`: `{}`\n", row.selector(), row.rerun));
    }
    md.push('\n');

    md.push_str("## Artifacts\n\n");
    md.push_str("| Artifact | sha256 |\n|---|---|\n");
    md.push_str(&format!("| `{rows_name}` | `{rows_sha}` |\n"));
    md.push_str(&format!(
        "| `{page_name}` | digest in `{page_name}.sha256` (self-referential page) |\n"
    ));
    md.push_str(&format!(
        "| `{report_name}` | digest in `{report_name}.sha256` |\n"
    ));
    md.push_str("\nNo aggregate `SHA256SUMS` is written: every artifact carries its own per-asset `.sha256` sidecar (tebako#1323 / spec 47 §5).\n");
    md
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn escape_cell(s: &str) -> String {
    collapse(s).replace('|', "\\|")
}

fn escape_pipe(s: &str) -> String {
    escape_cell(s)
}

fn yes_no(v: bool) -> &'static str {
    if v {
        "yes"
    } else {
        "no"
    }
}

// ------------------------------------------------------------- helpers

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    let digest = h.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub fn write_sidecar(path: &Path, bytes: &[u8]) -> Result<(), BenchError> {
    let name = path.file_name().and_then(|n| n.to_str()).ok_or_else(|| {
        BenchError::operational(format!("path has no file name: {}", path.display()))
    })?;
    let sidecar = PathBuf::from(format!("{}.sha256", path.display()));
    let content = format!("{}  {}\n", sha256_hex(bytes), name);
    std::fs::write(&sidecar, content)
        .map_err(|e| BenchError::operational(format!("cannot write {}: {e}", sidecar.display())))
}

/// Parse a sidecar in the coreutils grammar `<64 hex>  <name>` (a `*`
/// binary marker accepted); the name must match `expected_name`. Shared
/// with the harness tests and the workflow's publication check.
pub fn parse_sidecar(text: &str, expected_name: &str) -> Result<String, String> {
    let line = text
        .lines()
        .next()
        .unwrap_or("")
        .trim_end_matches(['\r', '\n']);
    let mut parts = line.splitn(2, char::is_whitespace);
    let hash = parts.next().unwrap_or("").trim();
    let rest = parts.next().unwrap_or("").trim_start();
    let rest = rest.strip_prefix('*').unwrap_or(rest);
    if !is_hex_digest(hash) {
        return Err(format!("sidecar digest is not 64 lowercase hex: '{hash}'"));
    }
    if rest != expected_name {
        return Err(format!(
            "sidecar names '{rest}', expected '{expected_name}'"
        ));
    }
    Ok(hash.to_string())
}

pub fn is_hex_digest(s: &str) -> bool {
    s.len() == 64
        && s.chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

pub fn is_commit_digest(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64) && s.chars().all(|c| c.is_ascii_hexdigit())
}

pub(crate) fn is_rfc3339_utc(s: &str) -> bool {
    // Minimal strict check: YYYY-MM-DDTHH:MM:SSZ
    let bytes = s.as_bytes();
    if bytes.len() != 20 {
        return false;
    }
    let digits_ok = |range: std::ops::Range<usize>| bytes[range].iter().all(|b| b.is_ascii_digit());
    if !(digits_ok(0..4)
        && bytes[4] == b'-'
        && digits_ok(5..7)
        && bytes[7] == b'-'
        && digits_ok(8..10)
        && bytes[10] == b'T'
        && digits_ok(11..13)
        && bytes[13] == b':'
        && digits_ok(14..16)
        && bytes[16] == b':'
        && digits_ok(17..19)
        && bytes[19] == b'Z')
    {
        return false;
    }
    let month: u32 = s[5..7].parse().unwrap_or(0);
    let day: u32 = s[8..10].parse().unwrap_or(0);
    let hour: u32 = s[11..13].parse().unwrap_or(99);
    let min: u32 = s[14..16].parse().unwrap_or(99);
    let sec: u32 = s[17..19].parse().unwrap_or(99);
    (1..=12).contains(&month) && (1..=31).contains(&day) && hour <= 23 && min <= 59 && sec <= 60
}

pub(crate) fn default_triplet(os: &str, arch: &str) -> String {
    let arch = match arch {
        "aarch64" | "arm64" => "arm64",
        other => other,
    };
    match os {
        "macos" => format!("macos-{arch}"),
        "windows" => "windows-ucrt64".to_string(),
        "linux" => format!("linux-gnu-{arch}"),
        other => format!("{other}-{arch}"),
    }
}

pub fn now_rfc3339() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        y,
        m,
        d,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}
