//! The competitive benchmark lane (tebako#1389, spec 27 §13): head to head
//! against the tools users evaluate against — PyInstaller, Nuitka,
//! `bun build --compile`, `deno compile`, pkg/nexe, AppImage and plain
//! Docker/OCI images — on **the same fixture app per language family, the
//! same host, the same sampler**.
//!
//! Every competitor is optional by construction. A competitor whose probe
//! cannot be spawned is an explicit row with `present: false` and a named
//! reason (`competitor-absent: <name> …`) — never a dropped row, never a
//! fabricated number. A competitor that is present but whose build or run
//! fails is a loud `failed` row (`present: true`). The metrics are artifact
//! size (packed + uncompressed), build time, cold and warm exec-to-output
//! latency, peak RSS, CPU time, and the isolation posture as structured
//! facts (filesystem policy, resource caps, signature/provenance, offline
//! run).
//!
//! The verdict is a spec 47 verdict document (`kind: "benchmark"`,
//! `schema_version: 1`) carrying `benchmark_verdict_schema: 1` and an
//! additive `competitive` block, so the existing offline verifier
//! (`tebako audit evidence verify`), the existing signer (`tebako-pkg
//! sign`, classical + PQC arms) and the existing durable-verdict publish
//! lane (`.github/workflows/lib/verdict-publish.sh`) apply unchanged.
//! `tebako-bench` stays pure Rust and never signs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::cross::{
    self, ArtifactRef, CitationInfo, CrossRunner, EvidenceRow, HonestWin, OfflineOutcome,
    OfflineStatus, RowStatus, RowVersions, SignatureArm, SignatureBlock, SignatureClaim,
    VerdictCheck, VerdictInputs, VerdictResult, VerdictSubject,
};
use crate::error::BenchError;
use crate::exit;
use crate::sampler::Sampler;

/// The competitive verdict schema version (`benchmark_verdict_schema`).
/// Version 1 forever; additive keys only.
pub const BENCHMARK_VERDICT_SCHEMA: u32 = 1;

// ------------------------------------------------------------- the suite

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompetitiveSuite {
    pub schema_version: u32,
    pub benchmark_verdict_schema: u32,
    pub name: String,
    pub methodology: CompetitiveMethodology,
    #[serde(default)]
    pub honest_wins: Vec<HonestWin>,
    #[serde(default)]
    pub tebako_wins: Vec<HonestWin>,
    pub families: BTreeMap<String, Family>,
    pub mechanisms: BTreeMap<String, Competitor>,
    pub targets: Vec<CompetitiveTarget>,
}

/// The canonical methodology fields (spec 27 §13). Serialized in struct
/// field order; `methodology_sha256` hashes the compact JSON and
/// `methodology.json` carries the pretty JSON — byte-identical across runs
/// of the same suite document. The wall-clock fidelity of the numbers is a
/// property of the runner (a quiet CI runner), never of the harness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompetitiveMethodology {
    pub version: u32,
    pub build_time: String,
    pub artifact_size: String,
    pub latency: String,
    pub peak_rss: String,
    pub cpu_time: String,
    pub isolation_posture: String,
    pub offline_run: String,
    pub measurement: String,
    pub iterations: u32,
    pub timeout_s: u64,
    pub build_timeout_s: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Family {
    pub description: String,
    /// The shared fixture app directory (relative to the suite file).
    pub fixture: String,
    /// The entry file inside the fixture app.
    pub entry: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Competitor {
    pub label: String,
    #[serde(default)]
    pub probe: Vec<String>,
    #[serde(default)]
    pub version_cmd: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    pub posture: PostureDeclaration,
}

/// The authored isolation posture: three structured facts (a closed enum
/// plus a note), copied verbatim onto every row and every competitor row.
/// `offline_run` is measured per row, never declared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostureDeclaration {
    pub filesystem_policy: FilesystemPosture,
    pub resource_caps: ResourcePosture,
    pub signature_provenance: SignaturePosture,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesystemPosture {
    pub policy: FilesystemPolicy,
    pub note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FilesystemPolicy {
    /// No confinement: the host filesystem is fully visible.
    None,
    /// A declarative userland VFS policy (tebako's jail, spec 08).
    UserlandVfsJail,
    /// Linux kernel namespaces (container).
    KernelNamespaces,
    /// Runtime default-deny permissions (deno's permission model).
    DefaultDenyPermissions,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourcePosture {
    pub caps: ResourceCaps,
    pub note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ResourceCaps {
    None,
    /// POSIX rlimits installed by the jail (tebako's `resources:` grant).
    Rlimit,
    /// Container cgroups (Docker `--memory`/`--cpus`).
    Cgroup,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignaturePosture {
    pub provenance: SignatureProvenance,
    pub note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SignatureProvenance {
    None,
    /// Opt-in detached signatures verified offline (tebako, spec 09).
    OptInDetachedSignature,
    /// A content-addressed image digest (registry/OCI).
    RegistryImageDigest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompetitiveTarget {
    pub mechanism: String,
    pub family: String,
    /// The artifact name under `{artifact_dir}` that `build` produces.
    pub artifact: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_cmd: Option<Vec<String>>,
    /// The build argv (`{project}`, `{fixture}`, `{entry}`, `{work}`,
    /// `{out}`, `{artifact_dir}`, `{artifact}`). Measured as build time.
    pub build: Vec<String>,
    /// The run argv executed as the subject under test (`{artifact}`, …).
    pub run: Vec<String>,
    /// Optional run argv for the offline probe (default: `run`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offline_run: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<SizeSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

/// How the two size facts are measured after the build: declared paths
/// (regular files summed, directories recursed) or a declared command
/// printing an integer byte count. An unmeasurable fact is `null` with a
/// named note — never a zero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SizeSpec {
    #[serde(default)]
    pub packed_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub packed_command: Option<Vec<String>>,
    #[serde(default)]
    pub uncompressed_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uncompressed_command: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl CompetitiveTarget {
    /// The row identity: `<mechanism>-<family>`.
    pub fn row_id(&self) -> String {
        format!("{}-{}", self.mechanism, self.family)
    }

    /// The `--row` selector: `<mechanism>:<family>`.
    pub fn selector(&self) -> String {
        format!("{}:{}", self.mechanism, self.family)
    }

    /// The exact local rerun command printed on the page and in the report.
    pub fn rerun_command(&self) -> String {
        format!(
            "benchmarks/competitive/run.sh --row {} --out out/competitive-{}",
            self.selector(),
            self.row_id()
        )
    }
}

impl CompetitiveSuite {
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
        if self.benchmark_verdict_schema != BENCHMARK_VERDICT_SCHEMA {
            violations.push(format!(
                "benchmark_verdict_schema: expected {}, got {}",
                BENCHMARK_VERDICT_SCHEMA, self.benchmark_verdict_schema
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
        if self.methodology.build_timeout_s == 0 {
            violations.push("methodology.build_timeout_s: must be > 0".to_string());
        }
        for (field, text) in [
            ("build_time", &self.methodology.build_time),
            ("artifact_size", &self.methodology.artifact_size),
            ("latency", &self.methodology.latency),
            ("peak_rss", &self.methodology.peak_rss),
            ("cpu_time", &self.methodology.cpu_time),
            ("isolation_posture", &self.methodology.isolation_posture),
            ("offline_run", &self.methodology.offline_run),
            ("measurement", &self.methodology.measurement),
        ] {
            if text.trim().is_empty() {
                violations.push(format!("methodology.{field}: must not be empty"));
            }
        }
        for (id, family) in &self.families {
            if family.description.trim().is_empty() {
                violations.push(format!("families.{id}.description: must not be empty"));
            }
            if family.fixture.trim().is_empty() {
                violations.push(format!("families.{id}.fixture: must not be empty"));
            }
            if family.entry.trim().is_empty() {
                violations.push(format!("families.{id}.entry: must not be empty"));
            }
        }
        for (id, mech) in &self.mechanisms {
            if mech.label.trim().is_empty() {
                violations.push(format!("mechanisms.{id}.label: must not be empty"));
            }
            for (field, note) in [
                (
                    "posture.filesystem_policy",
                    &mech.posture.filesystem_policy.note,
                ),
                ("posture.resource_caps", &mech.posture.resource_caps.note),
                (
                    "posture.signature_provenance",
                    &mech.posture.signature_provenance.note,
                ),
            ] {
                if note.trim().is_empty() {
                    violations.push(format!("mechanisms.{id}.{field}.note: must not be empty"));
                }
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
            if !self.families.contains_key(&t.family) {
                violations.push(format!("{at}: unknown family '{}'", t.family));
            }
            if !seen.insert(t.selector()) {
                violations.push(format!(
                    "targets[{i}]: duplicate row '{}' — one row per mechanism × family",
                    t.selector()
                ));
            }
            if t.artifact.trim().is_empty() {
                violations.push(format!("{at}: artifact: must not be empty"));
            }
            if t.build.is_empty() {
                violations.push(format!("{at}: build: must not be empty"));
            }
            if t.run.is_empty() {
                violations.push(format!("{at}: run: must not be empty"));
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
            if let Some(size) = &t.size {
                if size.packed_paths.is_empty() && size.packed_command.is_none() {
                    violations.push(format!(
                        "{at}: size: declare packed_paths or packed_command (or drop the block)"
                    ));
                }
                if !size.uncompressed_paths.is_empty() && size.uncompressed_command.is_some() {
                    violations.push(format!(
                        "{at}: size: uncompressed_paths and uncompressed_command are mutually exclusive"
                    ));
                }
            }
        }
        violations
    }
}

/// The compact canonical methodology JSON and its sha256 digest.
pub fn methodology_digest(m: &CompetitiveMethodology) -> String {
    match serde_json::to_vec(m) {
        Ok(bytes) => cross::sha256_hex(&bytes),
        Err(_) => String::new(),
    }
}

pub fn methodology_pretty(m: &CompetitiveMethodology) -> String {
    let mut s = serde_json::to_string_pretty(m).unwrap_or_default();
    s.push('\n');
    s
}

// ------------------------------------------------------------- the rows

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompetitiveRowsFile {
    pub schema_version: u32,
    pub benchmark_verdict_schema: u32,
    pub suite: String,
    pub methodology: CompetitiveMethodology,
    pub methodology_sha256: String,
    pub generated_at: String,
    pub runner: CrossRunner,
    pub rows: Vec<CompetitiveRow>,
}

/// The named reason codes. `competitor-absent` / `competitor-unavailable`
/// are the two absence codes (`present: false`); the rest are failure
/// codes (`present: true`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReasonCode {
    /// The probe program could not be spawned (not installed / not on PATH).
    CompetitorAbsent,
    /// The probe ran but failed (e.g. a daemon not running).
    CompetitorUnavailable,
    /// The tool is present but its version does not contain the pin.
    VersionMismatch,
    /// The shared fixture directory is missing.
    FixtureMissing,
    /// The build command exited non-zero or could not be spawned.
    BuildFailed,
    /// The build command exceeded methodology.build_timeout_s.
    BuildTimeout,
    /// The first (cold) run exited non-zero.
    ColdRunFailed,
    /// A measured warm run exited non-zero.
    WarmRunFailed,
    /// A run exceeded methodology.timeout_s.
    RunTimeout,
}

impl ReasonCode {
    pub fn token(self) -> &'static str {
        match self {
            ReasonCode::CompetitorAbsent => "competitor-absent",
            ReasonCode::CompetitorUnavailable => "competitor-unavailable",
            ReasonCode::VersionMismatch => "version-mismatch",
            ReasonCode::FixtureMissing => "fixture-missing",
            ReasonCode::BuildFailed => "build-failed",
            ReasonCode::BuildTimeout => "build-timeout",
            ReasonCode::ColdRunFailed => "cold-run-failed",
            ReasonCode::WarmRunFailed => "warm-run-failed",
            ReasonCode::RunTimeout => "run-timeout",
        }
    }

    pub fn is_absence(self) -> bool {
        matches!(
            self,
            ReasonCode::CompetitorAbsent | ReasonCode::CompetitorUnavailable
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompetitiveRow {
    pub id: String,
    pub mechanism: String,
    pub family: String,
    pub status: RowStatus,
    /// Whether the competitor tool is present (usable) on this host. A
    /// missing tool is `present: false` with an absence reason — never a
    /// dropped row.
    pub present: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<ReasonCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub versions: RowVersions,
    pub methodology_sha256: String,
    pub posture: PostureObserved,
    pub rerun: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measurements: Option<CompetitiveMeasurements>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl CompetitiveRow {
    pub fn selector(&self) -> String {
        format!("{}:{}", self.mechanism, self.family)
    }
}

/// The declared posture plus the measured offline probe (present on ok
/// rows only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostureObserved {
    pub filesystem_policy: FilesystemPosture,
    pub resource_caps: ResourcePosture,
    pub signature_provenance: SignaturePosture,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offline_run: Option<OfflineOutcome>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompetitiveMeasurements {
    pub build_time_s: f64,
    pub cold_start_ms: f64,
    pub warm_start_ms: f64,
    pub warm_iterations: u32,
    pub peak_rss_bytes: u64,
    pub cpu_time_s: f64,
    pub cpu_user_s: f64,
    pub cpu_sys_s: f64,
    pub size: SizeMeasurement,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SizeMeasurement {
    pub packed_bytes: Option<u64>,
    pub uncompressed_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl CompetitiveRowsFile {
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
        if self.benchmark_verdict_schema != BENCHMARK_VERDICT_SCHEMA {
            violations.push(format!(
                "benchmark_verdict_schema: expected {}, got {}",
                BENCHMARK_VERDICT_SCHEMA, self.benchmark_verdict_schema
            ));
        }
        if self.suite.trim().is_empty() {
            violations.push("suite: must not be empty".to_string());
        }
        if !cross::is_hex_digest(&self.methodology_sha256) {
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
            violations.extend(row_violations(
                &format!("rows[{i}] ({})", row.id),
                row,
                &self.methodology_sha256,
            ));
            if !ids.insert(row.id.clone()) {
                violations.push(format!("rows[{i}] ({}): duplicate row id", row.id));
            }
        }
        violations
    }
}

fn row_violations(at: &str, row: &CompetitiveRow, methodology_sha: &str) -> Vec<String> {
    let mut violations = Vec::new();
    if row.id.trim().is_empty() || row.mechanism.trim().is_empty() || row.family.trim().is_empty() {
        violations.push(format!("{at}: id, mechanism and family must be non-empty"));
    }
    if row.rerun.trim().is_empty() {
        violations.push(format!("{at}: rerun must name the exact local command"));
    }
    if row.methodology_sha256 != methodology_sha {
        violations.push(format!(
            "{at}: methodology_sha256 disagrees with the rows document"
        ));
    }
    if row.posture.filesystem_policy.note.trim().is_empty()
        || row.posture.resource_caps.note.trim().is_empty()
        || row.posture.signature_provenance.note.trim().is_empty()
    {
        violations.push(format!("{at}: every posture fact carries a non-empty note"));
    }
    match row.status {
        RowStatus::Ok => {
            if !row.present {
                violations.push(format!("{at}: an ok row has present = true"));
            }
            if row.reason.is_some() || row.reason_code.is_some() {
                violations.push(format!("{at}: an ok row carries no reason"));
            }
            match &row.measurements {
                None => violations.push(format!("{at}: an ok row carries measurements")),
                Some(m) => {
                    for (name, value) in [
                        ("build_time_s", m.build_time_s),
                        ("cold_start_ms", m.cold_start_ms),
                        ("warm_start_ms", m.warm_start_ms),
                        ("cpu_time_s", m.cpu_time_s),
                        ("cpu_user_s", m.cpu_user_s),
                        ("cpu_sys_s", m.cpu_sys_s),
                    ] {
                        if !value.is_finite() || value < 0.0 {
                            violations.push(format!("{at}: {name} must be a finite number >= 0"));
                        }
                    }
                    if m.warm_iterations == 0 {
                        violations.push(format!("{at}: warm_iterations must be >= 1"));
                    }
                    match &row.posture.offline_run {
                        None => violations
                            .push(format!("{at}: an ok row carries the offline_run outcome")),
                        Some(o) => {
                            if o.detail.trim().is_empty() {
                                violations
                                    .push(format!("{at}: offline_run.detail must not be empty"));
                            }
                        }
                    }
                    if m.size.packed_bytes.is_none() && m.size.notes.is_empty() {
                        violations.push(format!("{at}: a null packed_bytes carries a named note"));
                    }
                    if m.size.uncompressed_bytes.is_none() && m.size.notes.is_empty() {
                        violations.push(format!(
                            "{at}: a null uncompressed_bytes carries a named note"
                        ));
                    }
                }
            }
        }
        RowStatus::Unavailable => {
            if row.present {
                violations.push(format!(
                    "{at}: an unavailable row has present = false (a loud absence)"
                ));
            }
            if row.measurements.is_some() {
                violations.push(format!("{at}: an unavailable row carries no measurements"));
            }
            if row.posture.offline_run.is_some() {
                violations.push(format!(
                    "{at}: an unavailable row carries no offline_run outcome"
                ));
            }
            match row.reason_code {
                Some(code) if code.is_absence() => {}
                _ => violations.push(format!(
                    "{at}: an unavailable row names an absence reason_code (competitor-absent | competitor-unavailable)"
                )),
            }
            if row
                .reason
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                violations.push(format!(
                    "{at}: an unavailable row carries a loud reason naming the competitor"
                ));
            }
        }
        RowStatus::Failed => {
            if !row.present {
                violations.push(format!(
                    "{at}: a failed row has present = true (the tool was found; the number failed)"
                ));
            }
            if row.measurements.is_some() {
                violations.push(format!("{at}: a failed row carries no measurements"));
            }
            match row.reason_code {
                Some(code) if !code.is_absence() => {}
                _ => violations.push(format!(
                    "{at}: a failed row names a failure reason_code (never an absence code)"
                )),
            }
            if row
                .reason
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                violations.push(format!(
                    "{at}: a failed row carries a loud reason (never a silent gap)"
                ));
            }
        }
    }
    violations
}

fn status_token(s: RowStatus) -> &'static str {
    match s {
        RowStatus::Ok => "ok",
        RowStatus::Failed => "failed",
        RowStatus::Unavailable => "unavailable",
    }
}

// ------------------------------------------------------------- the verdict

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompetitiveVerdict {
    #[serde(rename = "benchmark_verdict_schema")]
    pub benchmark_verdict_schema: u32,
    pub schema_version: u32,
    pub kind: String,
    pub id: String,
    pub created_at: String,
    pub subject: Vec<VerdictSubject>,
    pub inputs: VerdictInputs,
    pub result: VerdictResult,
    pub evidence: Vec<EvidenceRow>,
    pub signature: SignatureBlock,
    pub competitive: CompetitiveReport,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompetitiveReport {
    pub schema_version: u32,
    pub suite: String,
    pub methodology: CompetitiveMethodology,
    pub methodology_sha256: String,
    pub families: Vec<FamilyReportRow>,
    pub competitors: Vec<CompetitorReportRow>,
    pub rows: Vec<CompetitiveRow>,
    pub honest_wins: Vec<HonestWin>,
    pub tebako_wins: Vec<HonestWin>,
    pub artifacts: Vec<ArtifactRef>,
    pub citation: CitationInfo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FamilyReportRow {
    pub id: String,
    pub description: String,
    pub fixture: String,
    pub entry: String,
}

/// One competitor's presence and posture summary across its rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompetitorReportRow {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    pub present: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<ReasonCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub families: Vec<String>,
    pub observed: Vec<String>,
    pub posture: PostureDeclaration,
}

impl CompetitiveVerdict {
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
        if self.benchmark_verdict_schema != BENCHMARK_VERDICT_SCHEMA {
            violations.push(format!(
                "benchmark_verdict_schema: expected {}, got {}",
                BENCHMARK_VERDICT_SCHEMA, self.benchmark_verdict_schema
            ));
        }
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
        if !cross::is_rfc3339_utc(&self.created_at) {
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
                    if !s
                        .commit
                        .as_deref()
                        .map(cross::is_commit_digest)
                        .unwrap_or(false)
                    {
                        violations.push(format!(
                            "subject[{i}]: a tag subject carries a 40/64-hex commit"
                        ));
                    }
                }
                "artifact" => {
                    if !s
                        .sha256
                        .as_deref()
                        .map(cross::is_hex_digest)
                        .unwrap_or(false)
                    {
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
        if !cross::is_commit_digest(&self.inputs.source_commit) {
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
                if !cross::is_hex_digest(d) {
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
            if !cross::is_hex_digest(&e.sha256) {
                violations.push(format!("evidence[{i}]: sha256 must be 64 lowercase hex"));
            }
        }
        let c = &self.competitive;
        if c.schema_version != 1 {
            violations.push(format!(
                "competitive.schema_version: expected 1, got {}",
                c.schema_version
            ));
        }
        if !cross::is_hex_digest(&c.methodology_sha256) {
            violations.push("competitive.methodology_sha256: must be 64 hex chars".to_string());
        }
        let want = methodology_digest(&c.methodology);
        if want != c.methodology_sha256 {
            violations.push(format!(
                "competitive.methodology_sha256: {want} is the digest of the embedded methodology"
            ));
        }
        if c.suite != c.suite.trim() || c.suite.is_empty() {
            violations.push("competitive.suite: must not be empty".to_string());
        }
        let mut row_ids = std::collections::BTreeSet::new();
        for (i, row) in c.rows.iter().enumerate() {
            let at = format!("competitive.rows[{i}] ({})", row.id);
            if !row_ids.insert(row.id.clone()) {
                violations.push(format!("{at}: duplicate row id"));
            }
            violations.extend(row_violations(&at, row, &c.methodology_sha256));
        }
        for (i, comp) in c.competitors.iter().enumerate() {
            let at = format!("competitive.competitors[{i}] ({})", comp.id);
            if !comp.present
                && comp
                    .reason
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
            {
                violations.push(format!("{at}: an absent competitor carries a named reason"));
            }
            if comp.present && comp.reason_code.is_some() {
                violations.push(format!(
                    "{at}: a present competitor carries no absence reason_code"
                ));
            }
            match comp.reason_code {
                Some(code) if !comp.present && code.is_absence() => {}
                None if comp.present => {}
                _ => violations.push(format!(
                    "{at}: an absent competitor names an absence reason_code"
                )),
            }
        }
        if c.rows.iter().any(|r| r.status == RowStatus::Failed) && self.result.status != "fail" {
            violations
                .push("result.status: a failed row requires result.status = fail".to_string());
        }
        if c.rows.iter().any(|r| r.status == RowStatus::Unavailable) && self.result.status == "pass"
        {
            violations.push(
                "result.status: an unavailable row is a loud gap; result cannot be pass"
                    .to_string(),
            );
        }
        violations
    }
}

pub fn verdict_validate_text(text: &str) -> Result<Vec<String>, BenchError> {
    let mut violations = Vec::new();
    let value: serde_json::Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => return Ok(vec![format!("json: {e}")]),
    };
    let schema: serde_json::Value =
        serde_json::from_str(crate::validate::COMPETITIVE_VERDICT_SCHEMA).map_err(|e| {
            BenchError::operational(format!(
                "the embedded competitive-verdict schema does not parse (harness bug): {e}"
            ))
        })?;
    let validator = jsonschema::validator_for(&schema).map_err(|e| {
        BenchError::operational(format!(
            "the embedded competitive-verdict schema does not compile (harness bug): {e}"
        ))
    })?;
    for e in validator.iter_errors(&value) {
        violations.push(format!("schema: {}: {e}", e.instance_path));
    }
    match CompetitiveVerdict::from_json(text) {
        Ok(v) => violations.extend(
            v.semantic_violations()
                .into_iter()
                .map(|v| format!("semantic: {v}")),
        ),
        Err(e) => violations.push(format!("model: {e}")),
    }
    Ok(violations)
}

// ------------------------------------------------------------- runner

pub struct CompetitiveRunOptions {
    pub suite: PathBuf,
    pub out: PathBuf,
    /// `--row <mechanism>:<family>` filters (empty = every target).
    pub rows: Vec<String>,
    pub iterations: Option<u32>,
    pub created_at: Option<String>,
    pub runner_label: Option<String>,
    /// Replace the `tebako` program of tebako rows (local dry runs against
    /// a locally built binary). `TEBAKO_BENCH_TEBAKO_BIN` is the env twin.
    pub tebako_bin: Option<PathBuf>,
}

/// The one-command local run entry: execute the selected targets, write
/// `<out>/rows.json`, `<out>/methodology.json` (canonical, byte-identical
/// for the same suite) and their per-asset `.sha256` sidecars.
pub fn run_targets(opts: &CompetitiveRunOptions) -> Result<u8, BenchError> {
    let suite_text = std::fs::read_to_string(&opts.suite).map_err(|e| {
        BenchError::operational(format!("cannot read {}: {e}", opts.suite.display()))
    })?;
    let suite = CompetitiveSuite::from_yaml(&suite_text).map_err(|e| {
        BenchError::operational(format!("cannot parse {}: {e}", opts.suite.display()))
    })?;
    let violations = suite.semantic_violations();
    if !violations.is_empty() {
        return Err(BenchError::operational(format!(
            "{}: invalid competitive suite:\n  {}",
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
    let selected: Vec<&CompetitiveTarget> = if opts.rows.is_empty() {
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
    let build_timeout = Duration::from_secs(methodology.build_timeout_s.max(1));
    let tebako_bin = opts
        .tebako_bin
        .clone()
        .or_else(|| {
            std::env::var("TEBAKO_BENCH_TEBAKO_BIN")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from)
        })
        .map(|p| p.display().to_string());
    let runner = cross::runner_meta(opts.runner_label.as_deref());
    let mut rows = Vec::new();
    for target in &selected {
        let row = run_one_target(
            &suite,
            &suite_dir,
            &out,
            target,
            &digest,
            iterations,
            timeout,
            build_timeout,
            tebako_bin.as_deref(),
        )?;
        rows.push(row);
    }
    let generated_at = opts.created_at.clone().unwrap_or_else(cross::now_rfc3339);
    let rows_file = CompetitiveRowsFile {
        schema_version: 1,
        benchmark_verdict_schema: BENCHMARK_VERDICT_SCHEMA,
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
            "competitive run produced an invalid rows document (harness bug): {}",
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
    cross::write_sidecar(&rows_path, rows_json.as_bytes())?;
    let methodology_path = out.join("methodology.json");
    std::fs::write(&methodology_path, methodology_pretty(&methodology)).map_err(|e| {
        BenchError::operational(format!("cannot write {}: {e}", methodology_path.display()))
    })?;
    for row in &rows_file.rows {
        match row.status {
            RowStatus::Ok => {
                let m = row.measurements.as_ref();
                println!(
                    "OK      {}  build={:.2}s cold={:.1}ms warm={:.1}ms rss={}B packed={}B uncompressed={}B offline={}",
                    row.id,
                    m.map(|m| m.build_time_s).unwrap_or_default(),
                    m.map(|m| m.cold_start_ms).unwrap_or_default(),
                    m.map(|m| m.warm_start_ms).unwrap_or_default(),
                    m.map(|m| m.peak_rss_bytes).unwrap_or_default(),
                    m.and_then(|m| m.size.packed_bytes)
                        .map(|b| b.to_string())
                        .unwrap_or_else(|| "null".to_string()),
                    m.and_then(|m| m.size.uncompressed_bytes)
                        .map(|b| b.to_string())
                        .unwrap_or_else(|| "null".to_string()),
                    row.posture
                        .offline_run
                        .as_ref()
                        .map(|o| offline_token(o.status))
                        .unwrap_or("?")
                );
            }
            RowStatus::Failed => println!(
                "FAILED  {}  {}: {}",
                row.id,
                row.reason_code.map(ReasonCode::token).unwrap_or("failed"),
                row.reason.as_deref().unwrap_or("")
            ),
            RowStatus::Unavailable => println!(
                "ABSENT  {}  present=false  {}",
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
    if rows_file.rows.iter().any(|r| r.status == RowStatus::Ok) {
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

struct RunCtx {
    suite: PathBuf,
    fixture: PathBuf,
    entry: PathBuf,
    project: PathBuf,
    work: PathBuf,
    out: PathBuf,
    artifact_dir: PathBuf,
    artifact: PathBuf,
    cwd: PathBuf,
    tebako_bin: Option<String>,
}

impl RunCtx {
    fn render(&self, argv: &[String]) -> Vec<String> {
        argv.iter()
            .enumerate()
            .map(|(i, a)| self.arg(i, a))
            .collect()
    }

    fn arg(&self, index: usize, raw: &str) -> String {
        let mut s = raw
            .replace("{suite}", &self.suite.display().to_string())
            .replace("{fixture}", &self.fixture.display().to_string())
            .replace("{entry}", &self.entry.display().to_string())
            .replace("{project}", &self.project.display().to_string())
            .replace("{work}", &self.work.display().to_string())
            .replace("{out}", &self.out.display().to_string())
            .replace("{artifact_dir}", &self.artifact_dir.display().to_string())
            .replace("{artifact}", &self.artifact.display().to_string());
        if index == 0 {
            if let Some(bin) = &self.tebako_bin {
                if s == "tebako" {
                    s = bin.clone();
                }
            }
        }
        s
    }
}

#[allow(clippy::too_many_arguments)]
fn run_one_target(
    suite: &CompetitiveSuite,
    suite_dir: &Path,
    out: &Path,
    target: &CompetitiveTarget,
    methodology_sha: &str,
    iterations: u32,
    timeout: Duration,
    build_timeout: Duration,
    tebako_bin: Option<&str>,
) -> Result<CompetitiveRow, BenchError> {
    let mechanism = suite.mechanisms.get(&target.mechanism).ok_or_else(|| {
        BenchError::operational(format!("unknown mechanism {}", target.mechanism))
    })?;
    let family = suite
        .families
        .get(&target.family)
        .ok_or_else(|| BenchError::operational(format!("unknown family {}", target.family)))?;
    let row_id = target.row_id();
    let row_out = out.join(&row_id);
    let log_dir = out.join("logs").join(&row_id);
    let work = row_out.join("work");
    let _ = std::fs::remove_dir_all(&log_dir);
    let _ = std::fs::remove_dir_all(&work);
    for dir in [&log_dir, &work] {
        std::fs::create_dir_all(dir).map_err(|e| {
            BenchError::operational(format!("cannot create {}: {e}", dir.display()))
        })?;
    }
    let fixture = suite_dir.join(&family.fixture);
    let entry = fixture.join(&family.entry);
    let project = work.join("project");
    let artifact_dir = row_out.join("artifact");
    std::fs::create_dir_all(&artifact_dir).map_err(|e| {
        BenchError::operational(format!("cannot create {}: {e}", artifact_dir.display()))
    })?;
    let artifact = artifact_dir.join(&target.artifact);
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
    let posture_base = PostureObserved {
        filesystem_policy: mechanism.posture.filesystem_policy.clone(),
        resource_caps: mechanism.posture.resource_caps.clone(),
        signature_provenance: mechanism.posture.signature_provenance.clone(),
        offline_run: None,
    };
    let ctx = RunCtx {
        suite: suite_dir.to_path_buf(),
        fixture,
        entry,
        project,
        work: work.clone(),
        out: row_out.clone(),
        artifact_dir,
        artifact,
        cwd: work.clone(),
        tebako_bin: tebako_bin.map(String::from),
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
    let make_row = |status: RowStatus,
                    present: bool,
                    reason_code: Option<ReasonCode>,
                    reason: Option<String>,
                    observed: String,
                    posture: PostureObserved,
                    measurements: Option<CompetitiveMeasurements>,
                    notes: Vec<String>| CompetitiveRow {
        id: row_id.clone(),
        mechanism: target.mechanism.clone(),
        family: target.family.clone(),
        status,
        present,
        reason_code,
        reason,
        versions: RowVersions {
            observed,
            ..base_versions.clone()
        },
        methodology_sha256: methodology_sha.to_string(),
        posture,
        rerun: rerun.clone(),
        measurements,
        notes,
    };
    let unavailable = |code: ReasonCode, reason: String, notes: Vec<String>| {
        make_row(
            RowStatus::Unavailable,
            false,
            Some(code),
            Some(reason),
            String::new(),
            posture_base.clone(),
            None,
            notes,
        )
    };
    let failed = |code: ReasonCode, reason: String, observed: String, notes: Vec<String>| {
        make_row(
            RowStatus::Failed,
            true,
            Some(code),
            Some(reason),
            observed,
            posture_base.clone(),
            None,
            notes,
        )
    };

    // 1. Presence probe: a competitor that cannot be spawned is a loud,
    // named absence (never a dropped row, never a fabricated number).
    let probe_argv = target
        .probe
        .clone()
        .or_else(|| (!mechanism.probe.is_empty()).then(|| mechanism.probe.clone()));
    if let Some(probe) = probe_argv {
        if !probe.is_empty() {
            let log = next_log("probe");
            let argv = ctx.render(&probe);
            let shown = probe.join(" ");
            match cross::run_sample(&mut sampler, &argv, &ctx.cwd, &[], &log, timeout) {
                Err(e) => {
                    return Ok(unavailable(
                        ReasonCode::CompetitorAbsent,
                        format!(
                            "competitor-absent: {} — probe '{shown}' could not be spawned: {e}",
                            target.mechanism
                        ),
                        notes,
                    ))
                }
                Ok(s) if s.timed_out => {
                    return Ok(unavailable(
                        ReasonCode::CompetitorUnavailable,
                        format!(
                            "competitor-unavailable: {} — probe '{shown}' timed out after {}s",
                            target.mechanism,
                            timeout.as_secs()
                        ),
                        notes,
                    ))
                }
                Ok(s) if s.exit != 0 => {
                    return Ok(unavailable(
                        ReasonCode::CompetitorUnavailable,
                        format!(
                            "competitor-unavailable: {} — probe '{shown}' exited {}: {}",
                            target.mechanism,
                            s.exit,
                            cross::log_tail(&log)
                        ),
                        notes,
                    ))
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
    let version_argv = ctx.render(&version_cmd);
    let observed = match cross::run_sample(
        &mut sampler,
        &version_argv,
        &ctx.cwd,
        &[],
        &version_log,
        timeout,
    ) {
        Err(e) => {
            return Ok(failed(
                ReasonCode::VersionMismatch,
                format!("version command failed to spawn: {e}"),
                String::new(),
                notes,
            ))
        }
        Ok(s) if s.timed_out => {
            return Ok(failed(
                ReasonCode::VersionMismatch,
                format!("version command timed out after {}s", timeout.as_secs()),
                String::new(),
                notes,
            ))
        }
        Ok(s) if s.exit != 0 => {
            return Ok(failed(
                ReasonCode::VersionMismatch,
                format!(
                    "version command exited {}: {}",
                    s.exit,
                    cross::log_tail(&version_log)
                ),
                String::new(),
                notes,
            ))
        }
        Ok(_) => cross::log_text(&version_log),
    };
    let observed = observed.trim().replace(['\r', '\n'], " ");
    if !pin.trim().is_empty() && !observed.contains(&pin) {
        return Ok(failed(
            ReasonCode::VersionMismatch,
            format!(
                "version-mismatch: {} — observed '{observed}' does not contain pinned '{pin}'",
                target.mechanism
            ),
            observed,
            notes,
        ));
    }

    if !ctx.fixture.is_dir() {
        return Ok(failed(
            ReasonCode::FixtureMissing,
            format!("fixture-missing: {}", ctx.fixture.display()),
            observed,
            notes,
        ));
    }
    if !ctx.entry.is_file() {
        return Ok(failed(
            ReasonCode::FixtureMissing,
            format!("fixture-missing: entry {}", ctx.entry.display()),
            observed,
            notes,
        ));
    }
    // Stage the shared fixture app into the row's scratch dir so a build
    // tool never mutates the fixture.
    if let Err(e) = copy_tree(&ctx.fixture, &ctx.project) {
        return Ok(failed(
            ReasonCode::FixtureMissing,
            format!(
                "fixture-missing: cannot stage {} -> {}: {e}",
                ctx.fixture.display(),
                ctx.project.display()
            ),
            observed,
            notes,
        ));
    }

    // 3. Build (measured wall time).
    let build_argv = ctx.render(&target.build);
    let build_log = next_log("build");
    let build_time_s = match cross::run_sample(
        &mut sampler,
        &build_argv,
        &ctx.cwd,
        &[],
        &build_log,
        build_timeout,
    ) {
        Err(e) => {
            return Ok(failed(
                ReasonCode::BuildFailed,
                format!(
                    "build-failed: {} — build could not be spawned: {e}",
                    target.mechanism
                ),
                observed,
                notes,
            ))
        }
        Ok(s) if s.timed_out => {
            return Ok(failed(
                ReasonCode::BuildTimeout,
                format!(
                    "build-timeout: {} — build exceeded {}s",
                    target.mechanism,
                    build_timeout.as_secs()
                ),
                observed,
                notes,
            ))
        }
        Ok(s) if s.exit != 0 => {
            return Ok(failed(
                ReasonCode::BuildFailed,
                format!(
                    "build-failed: {} — build exited {}: {}",
                    target.mechanism,
                    s.exit,
                    cross::log_tail(&build_log)
                ),
                observed,
                notes,
            ))
        }
        Ok(s) => s.wall_s,
    };

    // 4. Cold run: the first invocation after the build, unprimed.
    let run_argv = ctx.render(&target.run);
    let cold_log = next_log("cold");
    let cold_start_ms =
        match cross::run_sample(&mut sampler, &run_argv, &ctx.cwd, &[], &cold_log, timeout) {
            Err(e) => {
                return Ok(failed(
                    ReasonCode::ColdRunFailed,
                    format!(
                        "cold-run-failed: {} — run could not be spawned: {e}",
                        target.mechanism
                    ),
                    observed,
                    notes,
                ))
            }
            Ok(s) if s.timed_out => {
                return Ok(failed(
                    ReasonCode::RunTimeout,
                    format!(
                        "run-timeout: {} — cold run exceeded {}s",
                        target.mechanism,
                        timeout.as_secs()
                    ),
                    observed,
                    notes,
                ))
            }
            Ok(s) if s.exit != 0 => {
                return Ok(failed(
                    ReasonCode::ColdRunFailed,
                    format!(
                        "cold-run-failed: {} — cold run exited {}: {}",
                        target.mechanism,
                        s.exit,
                        cross::log_tail(&cold_log)
                    ),
                    observed,
                    notes,
                ))
            }
            Ok(s) => s.wall_s * 1000.0,
        };

    // 5. Warm runs: `iterations` measured invocations after the cold run.
    let mut samples = Vec::new();
    for i in 1..=iterations {
        let log = next_log(&format!("warm-{i}"));
        match cross::run_sample(&mut sampler, &run_argv, &ctx.cwd, &[], &log, timeout) {
            Err(e) => {
                return Ok(failed(
                    ReasonCode::WarmRunFailed,
                    format!(
                        "warm-run-failed: {} — measured iteration {i} could not be spawned: {e}",
                        target.mechanism
                    ),
                    observed,
                    notes,
                ))
            }
            Ok(s) if s.timed_out => {
                return Ok(failed(
                    ReasonCode::RunTimeout,
                    format!(
                        "run-timeout: {} — measured iteration {i} exceeded {}s",
                        target.mechanism,
                        timeout.as_secs()
                    ),
                    observed,
                    notes,
                ))
            }
            Ok(s) if s.exit != 0 => {
                return Ok(failed(
                    ReasonCode::WarmRunFailed,
                    format!(
                        "warm-run-failed: {} — measured iteration {i} exited {}: {}",
                        target.mechanism,
                        s.exit,
                        cross::log_tail(&log)
                    ),
                    observed,
                    notes,
                ))
            }
            Ok(s) => samples.push(s),
        }
    }
    let warm_start_ms = cross::median(samples.iter().map(|s| s.wall_s * 1000.0).collect());
    let peak_rss_bytes = samples.iter().map(|s| s.peak_rss_bytes).max().unwrap_or(0);
    let cpu_user_s = cross::median(samples.iter().map(|s| s.cpu_user_s).collect());
    let cpu_sys_s = cross::median(samples.iter().map(|s| s.cpu_sys_s).collect());
    let cpu_time_s = cpu_user_s + cpu_sys_s;

    // 6. Offline run (warm-cache proxy-env probe, cross-system semantics).
    let offline_argv = match &target.offline_run {
        Some(cmd) => ctx.render(cmd),
        None => run_argv.clone(),
    };
    let offline_log = next_log("offline");
    let offline_env: Vec<(String, String)> = [
        ("HTTP_PROXY", "http://127.0.0.1:9"),
        ("HTTPS_PROXY", "http://127.0.0.1:9"),
        ("ALL_PROXY", "http://127.0.0.1:9"),
        ("http_proxy", "http://127.0.0.1:9"),
        ("https_proxy", "http://127.0.0.1:9"),
        ("all_proxy", "http://127.0.0.1:9"),
        ("NO_PROXY", ""),
        ("no_proxy", ""),
        ("TEBAKO_OFFLINE", "1"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let offline_run = match cross::run_sample(
        &mut sampler,
        &offline_argv,
        &ctx.cwd,
        &offline_env,
        &offline_log,
        timeout,
    ) {
        Err(e) => OfflineOutcome {
            status: OfflineStatus::Fail,
            detail: format!("offline run could not be spawned with proxy env: {e}"),
        },
        Ok(s) if s.timed_out => OfflineOutcome {
            status: OfflineStatus::Fail,
            detail: format!(
                "offline run timed out after {}s",
                timeout.as_secs()
            ),
        },
        Ok(s) if s.exit != 0 => OfflineOutcome {
            status: OfflineStatus::Fail,
            detail: format!(
                "offline run exited {} under offline env (proxies -> closed 127.0.0.1:9, TEBAKO_OFFLINE=1): {}",
                s.exit,
                cross::log_tail(&offline_log)
            ),
        },
        Ok(_) => OfflineOutcome {
            status: OfflineStatus::Pass,
            detail: "run exited 0 with HTTP(S)/ALL_PROXY -> closed loopback 127.0.0.1:9 and TEBAKO_OFFLINE=1".to_string(),
        },
    };

    // 7. Size: packed + uncompressed, each measured or null with a note.
    let size = measure_size(
        target.size.as_ref(),
        &ctx,
        &mut sampler,
        &mut next_log,
        timeout,
        &mut notes,
    )?;

    let posture = PostureObserved {
        offline_run: Some(offline_run),
        ..posture_base
    };
    Ok(make_row(
        RowStatus::Ok,
        true,
        None,
        None,
        observed,
        posture,
        Some(CompetitiveMeasurements {
            build_time_s,
            cold_start_ms,
            warm_start_ms,
            warm_iterations: iterations,
            peak_rss_bytes,
            cpu_time_s,
            cpu_user_s,
            cpu_sys_s,
            size,
        }),
        notes,
    ))
}

fn measure_size(
    spec: Option<&SizeSpec>,
    ctx: &RunCtx,
    sampler: &mut Sampler,
    next_log: &mut dyn FnMut(&str) -> PathBuf,
    timeout: Duration,
    notes: &mut Vec<String>,
) -> Result<SizeMeasurement, BenchError> {
    let Some(spec) = spec else {
        notes.push("size: no size spec authored for this target".to_string());
        return Ok(SizeMeasurement {
            packed_bytes: None,
            uncompressed_bytes: None,
            notes: vec!["no size spec authored for this target".to_string()],
        });
    };
    let mut size_notes = Vec::new();
    if let Some(n) = &spec.note {
        if !n.trim().is_empty() {
            size_notes.push(n.clone());
        }
    }
    let packed_bytes = measure_size_value(
        "packed",
        &spec.packed_paths,
        spec.packed_command.as_deref(),
        ctx,
        sampler,
        next_log,
        timeout,
        notes,
        &mut size_notes,
    );
    let uncompressed_bytes = measure_size_value(
        "uncompressed",
        &spec.uncompressed_paths,
        spec.uncompressed_command.as_deref(),
        ctx,
        sampler,
        next_log,
        timeout,
        notes,
        &mut size_notes,
    );
    Ok(SizeMeasurement {
        packed_bytes,
        uncompressed_bytes,
        notes: size_notes,
    })
}

#[allow(clippy::too_many_arguments)]
fn measure_size_value(
    label: &str,
    paths: &[String],
    command: Option<&[String]>,
    ctx: &RunCtx,
    sampler: &mut Sampler,
    next_log: &mut dyn FnMut(&str) -> PathBuf,
    timeout: Duration,
    notes: &mut Vec<String>,
    size_notes: &mut Vec<String>,
) -> Option<u64> {
    let mut record = |note: String| {
        notes.push(note.clone());
        size_notes.push(note);
    };
    if let Some(cmd) = command {
        let log = next_log(&format!("size-{label}"));
        let argv = ctx.render(cmd);
        let cap = timeout.min(Duration::from_secs(60));
        match cross::run_sample(sampler, &argv, &ctx.cwd, &[], &log, cap) {
            Ok(s) if !s.timed_out && s.exit == 0 => {
                let text = cross::log_text(&log);
                if let Some(bytes) = text
                    .lines()
                    .rev()
                    .find_map(|l| l.trim().parse::<u64>().ok())
                {
                    return Some(bytes);
                }
                record(format!(
                    "{label} size command produced no integer byte count: {}",
                    cross::log_tail(&log)
                ));
                return None;
            }
            Ok(s) if s.timed_out => {
                record(format!("{label} size command timed out"));
                return None;
            }
            Ok(s) => {
                record(format!(
                    "{label} size command exited {}: {}",
                    s.exit,
                    cross::log_tail(&log)
                ));
                return None;
            }
            Err(e) => {
                record(format!("{label} size command failed to spawn: {e}"));
                return None;
            }
        }
    }
    if paths.is_empty() {
        record(format!("{label} size: no path or command declared"));
        return None;
    }
    let mut total: u64 = 0;
    let mut found = false;
    for raw in paths {
        let rendered = ctx.arg(0, raw);
        match cross::path_bytes(Path::new(&rendered)) {
            Ok(Some(bytes)) => {
                found = true;
                total = total.saturating_add(bytes);
            }
            Ok(None) => record(format!("{label} size: declared path missing: {rendered}")),
            Err(e) => record(format!("{label} size: cannot measure {rendered}: {e}")),
        }
    }
    if found {
        Some(total)
    } else {
        None
    }
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    let mut entries: Vec<_> = std::fs::read_dir(from)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let src = entry.path();
        let dst = to.join(entry.file_name());
        let md = std::fs::symlink_metadata(&src)?;
        if md.is_dir() {
            copy_tree(&src, &dst)?;
        } else if md.is_file() {
            std::fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}

// ------------------------------------------------------------- report

pub struct CompetitiveReportOptions {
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

pub fn report(req: &CompetitiveReportOptions) -> Result<u8, BenchError> {
    let suite_text = std::fs::read_to_string(&req.suite).map_err(|e| {
        BenchError::operational(format!("cannot read {}: {e}", req.suite.display()))
    })?;
    let suite = CompetitiveSuite::from_yaml(&suite_text).map_err(|e| {
        BenchError::operational(format!("cannot parse {}: {e}", req.suite.display()))
    })?;
    let violations = suite.semantic_violations();
    if !violations.is_empty() {
        return Err(BenchError::operational(format!(
            "{}: invalid competitive suite:\n  {}",
            req.suite.display(),
            violations.join("\n  ")
        )));
    }
    let rows_bytes = std::fs::read(&req.rows)
        .map_err(|e| BenchError::operational(format!("cannot read {}: {e}", req.rows.display())))?;
    let rows_text = String::from_utf8_lossy(&rows_bytes);
    let rows_file = CompetitiveRowsFile::from_json(&rows_text).map_err(|e| {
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
            "rows document is for suite '{}', competitive.yaml is '{}'",
            rows_file.suite, suite.name
        )));
    }
    let suite_digest = methodology_digest(&suite.methodology);
    if rows_file.methodology_sha256 != suite_digest {
        return Err(BenchError::operational(format!(
            "rows document methodology sha256 {} disagrees with competitive.yaml's {} — rerun the rows against the current suite",
            rows_file.methodology_sha256, suite_digest
        )));
    }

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
    let methodology_name = "methodology.json".to_string();
    let methodology_path = json_dir.join(&methodology_name);
    let methodology_bytes = methodology_pretty(&suite.methodology).into_bytes();
    std::fs::write(&methodology_path, &methodology_bytes).map_err(|e| {
        BenchError::operational(format!("cannot write {}: {e}", methodology_path.display()))
    })?;
    cross::write_sidecar(&methodology_path, &methodology_bytes)?;

    let created_at = req.created_at.clone().unwrap_or_else(cross::now_rfc3339);
    let source_commit = req
        .source_commit
        .clone()
        .or_else(|| std::env::var("SOURCE_COMMIT").ok())
        .or_else(|| std::env::var("GITHUB_SHA").ok())
        .unwrap_or_else(|| "0000000000000000000000000000000000000000".to_string());
    if !cross::is_commit_digest(&source_commit) {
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
        .unwrap_or_else(|| cross::default_triplet(&rows_file.runner.os, &rows_file.runner.arch));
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
            "competitive-bench-{}-{}",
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

    let rows_sha = cross::sha256_hex(&rows_bytes);
    let methodology_sha = cross::sha256_hex(&methodology_bytes);
    let artifact_url = req.artifact_url.clone().filter(|s| !s.trim().is_empty());
    let url_for = |name: &str| -> Option<String> {
        artifact_url
            .as_ref()
            .map(|base| format!("{}/{}", base.trim_end_matches('/'), name))
    };

    let families: Vec<FamilyReportRow> = suite
        .families
        .iter()
        .map(|(id, f)| FamilyReportRow {
            id: id.clone(),
            description: f.description.clone(),
            fixture: f.fixture.clone(),
            entry: f.entry.clone(),
        })
        .collect();
    let competitors: Vec<CompetitorReportRow> = suite
        .mechanisms
        .iter()
        .filter_map(|(id, mech)| {
            let mech_rows: Vec<&CompetitiveRow> = rows_file
                .rows
                .iter()
                .filter(|r| r.mechanism == *id)
                .collect();
            // A filtered run (--row) omits mechanisms with no rows: they are
            // not reported as absent, because this run never probed them.
            if mech_rows.is_empty() {
                return None;
            }
            let present = mech_rows.iter().any(|r| r.present);
            let absent = mech_rows.iter().find(|r| !r.present);
            let mut families: Vec<String> = mech_rows.iter().map(|r| r.family.clone()).collect();
            families.sort();
            families.dedup();
            let mut observed: Vec<String> = mech_rows
                .iter()
                .filter(|r| !r.versions.observed.is_empty())
                .map(|r| r.versions.observed.clone())
                .collect();
            observed.sort();
            observed.dedup();
            Some(CompetitorReportRow {
                id: id.clone(),
                label: mech.label.clone(),
                pin: mech.pin.clone(),
                present,
                reason_code: absent.and_then(|r| r.reason_code),
                reason: absent.and_then(|r| r.reason.clone()),
                families,
                observed,
                posture: mech.posture.clone(),
            })
        })
        .collect();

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
        &competitors,
        &families,
        &rows_sha,
        &methodology_sha,
        &rows_name,
        &methodology_name,
        &page_name,
        &report_name,
        artifact_url.as_deref(),
    );
    std::fs::write(&req.md, page.as_bytes())
        .map_err(|e| BenchError::operational(format!("cannot write {}: {e}", req.md.display())))?;
    let page_sha = cross::sha256_hex(page.as_bytes());

    let artifacts = vec![
        ArtifactRef {
            name: rows_name.clone(),
            sha256: rows_sha.clone(),
            url: url_for(&rows_name),
        },
        ArtifactRef {
            name: methodology_name.clone(),
            sha256: methodology_sha.clone(),
            url: url_for(&methodology_name),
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
            name: methodology_name.clone(),
            sha256: methodology_sha.clone(),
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
            reference: methodology_name.clone(),
            commit: None,
            sha256: Some(methodology_sha.clone()),
        },
        VerdictSubject {
            kind: "artifact".to_string(),
            reference: page_name.clone(),
            commit: None,
            sha256: Some(page_sha.clone()),
        },
    ];

    let verdict = CompetitiveVerdict {
        benchmark_verdict_schema: BENCHMARK_VERDICT_SCHEMA,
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
        competitive: CompetitiveReport {
            schema_version: 1,
            suite: suite.name.clone(),
            methodology: suite.methodology.clone(),
            methodology_sha256: suite_digest,
            families,
            competitors,
            rows: rows_file.rows.clone(),
            honest_wins: suite.honest_wins.clone(),
            tebako_wins: suite.tebako_wins.clone(),
            artifacts,
            citation,
        },
    };
    let verdict_json = verdict
        .to_json()
        .map_err(|e| BenchError::operational(format!("verdict serialize: {e}")))?;
    let violations = verdict_validate_text(&verdict_json)?;
    if !violations.is_empty() {
        return Err(BenchError::operational(format!(
            "competitive verdict produced an invalid document (harness bug): {}",
            violations.join("; ")
        )));
    }
    std::fs::write(&req.json, verdict_json.as_bytes()).map_err(|e| {
        BenchError::operational(format!("cannot write {}: {e}", req.json.display()))
    })?;
    cross::write_sidecar(&req.json, verdict_json.as_bytes())?;
    cross::write_sidecar(&req.md, page.as_bytes())?;
    cross::write_sidecar(&req.rows, &rows_bytes)?;

    println!(
        "verdict: {} ({}) · page {} · rows {} · benchmark_verdict_schema {} · signature claim {}",
        req.json.display(),
        result_status,
        req.md.display(),
        req.rows.display(),
        BENCHMARK_VERDICT_SCHEMA,
        match req.signature_claim {
            SignatureClaim::None => "none (unsigned-first)",
            SignatureClaim::Classical => "classical",
            SignatureClaim::Pqc => "pqc",
            SignatureClaim::Both => "classical+pqc",
        }
    );
    Ok(exit::OK)
}

fn check_for_row(row: &CompetitiveRow) -> VerdictCheck {
    match row.status {
        RowStatus::Ok => {
            let detail = match &row.measurements {
                Some(m) => format!(
                    "build={:.3}s cold={:.1}ms warm={:.1}ms peak_rss={}B cpu={:.3}s packed={} uncompressed={} offline={}",
                    m.build_time_s,
                    m.cold_start_ms,
                    m.warm_start_ms,
                    m.peak_rss_bytes,
                    m.cpu_time_s,
                    opt_bytes(m.size.packed_bytes),
                    opt_bytes(m.size.uncompressed_bytes),
                    row.posture
                        .offline_run
                        .as_ref()
                        .map(|o| offline_token(o.status))
                        .unwrap_or("?")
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
        RowStatus::Unavailable => VerdictCheck {
            name: row.id.clone(),
            status: "skip".to_string(),
            detail: format!(
                "present=false {}: {}",
                row.reason_code.map(ReasonCode::token).unwrap_or("absent"),
                row.reason.as_deref().unwrap_or("")
            ),
            digest: None,
        },
        RowStatus::Failed => VerdictCheck {
            name: row.id.clone(),
            status: "fail".to_string(),
            detail: format!(
                "present=true {}: {}",
                row.reason_code.map(ReasonCode::token).unwrap_or("failed"),
                row.reason.as_deref().unwrap_or("")
            ),
            digest: None,
        },
    }
}

fn opt_bytes(v: Option<u64>) -> String {
    v.map(|b| format!("{b}B"))
        .unwrap_or_else(|| "null".to_string())
}

#[allow(clippy::too_many_arguments)]
fn render_page(
    suite: &CompetitiveSuite,
    rows_file: &CompetitiveRowsFile,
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
    competitors: &[CompetitorReportRow],
    families: &[FamilyReportRow],
    rows_sha: &str,
    methodology_sha: &str,
    rows_name: &str,
    methodology_name: &str,
    page_name: &str,
    report_name: &str,
    artifact_url: Option<&str>,
) -> String {
    let mut s = String::new();
    let mut w = |line: &str| {
        s.push_str(line);
        s.push('\n');
    };
    w("# Competitive benchmark — tebako vs PyInstaller, Nuitka, bun compile, deno compile, pkg/nexe, AppImage, Docker/OCI");
    w("");
    w(&format!(
        "Verdict `{id}` · `benchmark_verdict_schema: {BENCHMARK_VERDICT_SCHEMA}` · spec 47 verdict `schema_version: 1` · result **{result_status}** · created {created_at}"
    ));
    w("");
    w(&format!(
        "Runner: {runner} · toolchain: {toolchain} · OS: {os} · triplet: {triplet} · tebako: {tebako_version} · commit: {source_commit} · tag: {tag}"
    ));
    w("");
    w("Every number below comes from a runnable artifact produced by this lane; a competitor that is not installed is an explicit `present: false` row with a named reason, never a dropped row and never a fabricated number.");
    w("");
    w("## Methodology (canonical)");
    w("");
    w(&format!(
        "Methodology v{} · sha256 `{methodology_sha}` · iterations {} · run timeout {}s · build timeout {}s.",
        rows_file.methodology.version,
        rows_file.methodology.iterations,
        rows_file.methodology.timeout_s,
        rows_file.methodology.build_timeout_s
    ));
    w("");
    for (name, text) in [
        ("Build time", &rows_file.methodology.build_time),
        ("Artifact size", &rows_file.methodology.artifact_size),
        ("Latency", &rows_file.methodology.latency),
        ("Peak RSS", &rows_file.methodology.peak_rss),
        ("CPU time", &rows_file.methodology.cpu_time),
        (
            "Isolation posture",
            &rows_file.methodology.isolation_posture,
        ),
        ("Offline run", &rows_file.methodology.offline_run),
        ("Measurement", &rows_file.methodology.measurement),
    ] {
        w(&format!("- **{name}** — {}", collapse(text)));
    }
    w("");
    w("## Language families (the same fixture app per family)");
    w("");
    w("| family | description | fixture | entry |");
    w("|---|---|---|---|");
    for f in families {
        w(&format!(
            "| {} | {} | `{}` | `{}` |",
            escape_cell(&f.id),
            escape_cell(&f.description),
            escape_cell(&f.fixture),
            escape_cell(&f.entry)
        ));
    }
    w("");
    w("## Competitor presence and isolation posture");
    w("");
    w("| competitor | present | version observed | filesystem policy | resource caps | signature / provenance | reason |");
    w("|---|---|---|---|---|---|---|");
    for c in competitors {
        let observed = if c.observed.is_empty() {
            "—".to_string()
        } else {
            c.observed.join("; ")
        };
        w(&format!(
            "| {} ({}) | {} | {} | {} — {} | {} — {} | {} — {} | {} |",
            escape_cell(&c.label),
            escape_cell(&c.id),
            yes_no(c.present),
            escape_cell(&observed),
            policy_token(c.posture.filesystem_policy.policy),
            escape_cell(&c.posture.filesystem_policy.note),
            resource_token(c.posture.resource_caps.caps),
            escape_cell(&c.posture.resource_caps.note),
            provenance_token(c.posture.signature_provenance.provenance),
            escape_cell(&c.posture.signature_provenance.note),
            if c.present {
                "—".to_string()
            } else {
                format!(
                    "`{}` {}",
                    c.reason_code.map(ReasonCode::token).unwrap_or("absent"),
                    escape_cell(c.reason.as_deref().unwrap_or(""))
                )
            }
        ));
    }
    w("");
    w("## Measurements");
    w("");
    w("| row | mechanism | family | status | present | build (s) | cold (ms) | warm (ms) | peak RSS (B) | CPU (s) | packed (B) | uncompressed (B) | offline |");
    w("|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    for row in &rows_file.rows {
        match (&row.status, &row.measurements) {
            (RowStatus::Ok, Some(m)) => w(&format!(
                "| {} | {} | {} | ok | {} | {:.2} | {:.1} | {:.1} | {} | {:.3} | {} | {} | {} |",
                escape_cell(&row.id),
                escape_cell(&row.mechanism),
                escape_cell(&row.family),
                yes_no(row.present),
                m.build_time_s,
                m.cold_start_ms,
                m.warm_start_ms,
                m.peak_rss_bytes,
                m.cpu_time_s,
                m.size
                    .packed_bytes
                    .map(|b| b.to_string())
                    .unwrap_or_else(|| "null".to_string()),
                m.size
                    .uncompressed_bytes
                    .map(|b| b.to_string())
                    .unwrap_or_else(|| "null".to_string()),
                row.posture
                    .offline_run
                    .as_ref()
                    .map(|o| offline_token(o.status))
                    .unwrap_or("?")
            )),
            _ => w(&format!(
                "| {} | {} | {} | {} | {} | — | — | — | — | — | — | — | — |",
                escape_cell(&row.id),
                escape_cell(&row.mechanism),
                escape_cell(&row.family),
                status_token(row.status),
                yes_no(row.present)
            )),
        }
    }
    w("");
    w("## Absent competitors (present: false — loud gaps, never passes)");
    w("");
    let absent: Vec<&CompetitiveRow> = rows_file.rows.iter().filter(|r| !r.present).collect();
    if absent.is_empty() {
        w("Every declared competitor was present on this runner.");
    } else {
        for row in &absent {
            w(&format!(
                "- `{}` — `{}`: {}",
                row.id,
                row.reason_code.map(ReasonCode::token).unwrap_or("absent"),
                collapse(row.reason.as_deref().unwrap_or(""))
            ));
        }
    }
    w("");
    w("## Failed rows (the tool was present; the number failed)");
    w("");
    let failed: Vec<&CompetitiveRow> = rows_file
        .rows
        .iter()
        .filter(|r| r.status == RowStatus::Failed)
        .collect();
    if failed.is_empty() {
        w("No failed rows.");
    } else {
        for row in &failed {
            w(&format!(
                "- `{}` — `{}`: {}",
                row.id,
                row.reason_code.map(ReasonCode::token).unwrap_or("failed"),
                collapse(row.reason.as_deref().unwrap_or(""))
            ));
        }
    }
    w("");
    w("## Where competitors win (honest losses)");
    w("");
    for h in &suite.honest_wins {
        w(&format!(
            "- **{} — {}**: {}",
            h.winner,
            h.aspect,
            collapse(&h.detail)
        ));
    }
    w("");
    w("## Where tebako wins");
    w("");
    for h in &suite.tebako_wins {
        w(&format!(
            "- **{} — {}**: {}",
            h.winner,
            h.aspect,
            collapse(&h.detail)
        ));
    }
    w("");
    w("## Reproduce");
    w("");
    w("```console");
    w("$ benchmarks/competitive/run.sh --out out/competitive");
    w("```");
    w("");
    w("Per-row exact commands:");
    w("");
    for row in &rows_file.rows {
        w(&format!("- `{}`: `{}`", row.id, row.rerun));
    }
    w("");
    w("## Result checks");
    w("");
    w("| check | status | detail |");
    w("|---|---|---|");
    for c in checks {
        w(&format!(
            "| {} | {} | {} |",
            escape_cell(&c.name),
            c.status,
            escape_cell(&c.detail)
        ));
    }
    w("");
    w("## Artifacts and citation");
    w("");
    w(&format!(
        "- verdict: `{report_name}` (the signed spec 47 verdict; this page is evidence inside it)"
    ));
    w(&format!("- rows: `{rows_name}` (sha256 `{rows_sha}`)"));
    w(&format!(
        "- methodology: `{methodology_name}` (sha256 `{methodology_sha}`)"
    ));
    w(&format!("- page: `{page_name}`"));
    if let Some(base) = artifact_url {
        let base = base.trim_end_matches('/');
        w(&format!(
            "- verdict URL: {base}/{report_name} (cite URL + sha256; a CI run id is secondary only)"
        ));
        w(&format!("- immutable base URL: {base}/"));
    }
    w("");
    w("## Scope and limits");
    w("");
    w("This is evidence, not a race. Numbers are publishable only when produced on a quiet, dedicated runner (the scheduled workflow); a run on a loaded host is a correctness dry run and is labelled by its runner identity above. Container rows measure the host-visible CLI process tree only (container memory and VM disk are excluded and declared). The offline probe is a proxy-env check, not a firewall. `tebako-bench` stays CI tooling, never shipped.");
    s
}

fn policy_token(p: FilesystemPolicy) -> &'static str {
    match p {
        FilesystemPolicy::None => "none",
        FilesystemPolicy::UserlandVfsJail => "userland-vfs-jail",
        FilesystemPolicy::KernelNamespaces => "kernel-namespaces",
        FilesystemPolicy::DefaultDenyPermissions => "default-deny-permissions",
    }
}

fn resource_token(r: ResourceCaps) -> &'static str {
    match r {
        ResourceCaps::None => "none",
        ResourceCaps::Rlimit => "rlimit",
        ResourceCaps::Cgroup => "cgroup",
    }
}

fn provenance_token(p: SignatureProvenance) -> &'static str {
    match p {
        SignatureProvenance::None => "none",
        SignatureProvenance::OptInDetachedSignature => "opt-in-detached-signature",
        SignatureProvenance::RegistryImageDigest => "registry-image-digest",
    }
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn escape_cell(s: &str) -> String {
    escape_pipe(&collapse(s))
}

fn escape_pipe(s: &str) -> String {
    s.replace('|', "\\|")
}

fn yes_no(v: bool) -> &'static str {
    if v {
        "yes"
    } else {
        "no"
    }
}
