//! tebako-reproduce — the public reproducibility report (spec 51).
//!
//! A reproducibility verdict (spec 47) carries a `reproducibility` block:
//! the rebuild inputs its run pinned — `SOURCE_DATE_EPOCH`, the source
//! pin(s), the toolchain pin(s), an optional rebuild recipe — and the
//! per-artifact digests a third-party rebuild must reproduce. The block
//! is additive (spec 47 §2's evolution law: readers ignore keys they do
//! not know), so a verdict without one still verifies as before.
//!
//! This crate owns the block's grammar (strictly validated, fail-closed),
//! the digest comparison that names the FIRST differing byte, and the
//! `reproducibility_report_schema: 1` document rendered both as JSON and
//! as the human diff summary. It does no I/O: the surfaces that read
//! bytes (`tebako verify-reproduce`, `tebako-verify reproduce`) feed it
//! the rebuilt and reference bytes.
//!
//! Exit classes mirror spec 47 §6 (the findings ride the same classes):
//! 64 usage, 65 manifest/input shape, 74 I/O, 83 evidence (a digest
//! disagreement).

use sha2::{Digest, Sha256};
use tebako_json::Value;

/// The verdict key this crate owns (spec 47 §2 top level, additive).
pub const BLOCK_KEY: &str = "reproducibility";
/// The report document's schema key on stdout (`--json`).
pub const REPORT_KEY: &str = "reproducibility_report_schema";
/// The report document's schema version.
pub const REPORT_VERSION: u64 = 1;

/// Usage / malformed argument (spec 06 §4).
pub const EX_USAGE: i32 = 64;
/// Malformed shape: the block or a pin fails validation (spec 06 §4).
pub const EX_MANIFEST: i32 = 65;
/// A file the comparison needs is unreadable (spec 06 §4).
pub const EX_IO: i32 = 74;
/// A digest disagreement: the rebuilt bytes do not reproduce the pin,
/// or a source file does not hash to its pin (spec 47 §6).
pub const EX_EVIDENCE: i32 = 83;

/// The one rebuild recipe kind this build knows: the in-process LimniFS
/// payload-image writer with the pinned `SOURCE_DATE_EPOCH`.
pub const REBUILD_LIMNIFS_IMAGE: &str = "limnifs-image";

// ------------------------------------------------------------------- error

/// A named reproducibility failure: a stable finding token, the detail
/// naming the value/path, and the exit class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReproError {
    pub code: i32,
    pub finding: String,
    pub detail: String,
}

impl ReproError {
    pub fn new(finding: &str, detail: impl AsRef<str>, code: i32) -> Self {
        ReproError {
            code,
            finding: finding.to_string(),
            detail: detail.as_ref().to_string(),
        }
    }
}

impl std::fmt::Display for ReproError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "reproducibility: {}: {}", self.finding, self.detail)
    }
}

impl std::error::Error for ReproError {}

// ------------------------------------------------------------------- model

/// One pinned source input (a factory source tarball, or any named
/// source archive the rebuild consumes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourcePin {
    pub name: String,
    pub sha256: String,
}

/// One pinned toolchain component (the `tfs`/`tebako` writer release, a
/// compiler, a container image — anything the verdict pins by version).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolchainPin {
    pub name: String,
    pub version: String,
    pub sha256: Option<String>,
}

/// How to rebuild the artifact from a checkout of the pinned source
/// commit: image the source-relative directory `tree` with the kind's
/// writer at the block's `SOURCE_DATE_EPOCH`. `artifact` names which
/// `artifacts[]` pin the recipe produces; it may be omitted when the
/// block pins exactly one artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebuildRecipe {
    pub kind: String,
    pub tree: String,
    pub artifact: Option<String>,
}

/// One artifact digest the rebuild must reproduce.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactPin {
    pub name: String,
    pub sha256: String,
    pub size: Option<u64>,
}

/// The verdict's `reproducibility` block (spec 51 §2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReproBlock {
    pub source_date_epoch: u64,
    pub sources: Vec<SourcePin>,
    pub toolchain: Vec<ToolchainPin>,
    pub rebuild: Option<RebuildRecipe>,
    pub artifacts: Vec<ArtifactPin>,
}

// ---------------------------------------------------------------- parsing

fn kind_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn object<'a>(v: &'a Value, display: &str) -> Result<&'a [(String, Value)], ReproError> {
    match v {
        Value::Object(members) => Ok(members),
        other => Err(ReproError::new(
            "field-type",
            format!("`{display}` must be a JSON object, got {}", kind_of(other)),
            EX_MANIFEST,
        )),
    }
}

fn array<'a>(v: &'a Value, display: &str) -> Result<&'a [Value], ReproError> {
    match v {
        Value::Array(items) => Ok(items),
        other => Err(ReproError::new(
            "field-type",
            format!("`{display}` must be an array, got {}", kind_of(other)),
            EX_MANIFEST,
        )),
    }
}

fn field<'a>(
    obj: &'a [(String, Value)],
    key: &str,
    display: &str,
) -> Result<&'a Value, ReproError> {
    obj.iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
        .ok_or_else(|| {
            ReproError::new(
                "field-missing",
                format!("required field `{display}` is missing"),
                EX_MANIFEST,
            )
        })
}

fn str_field(obj: &[(String, Value)], key: &str, display: &str) -> Result<String, ReproError> {
    match field(obj, key, display)? {
        Value::String(s) if !s.is_empty() => Ok(s.clone()),
        Value::String(_) => Err(ReproError::new(
            "field-empty",
            format!("field `{display}` must not be empty"),
            EX_MANIFEST,
        )),
        other => Err(ReproError::new(
            "field-type",
            format!("field `{display}` must be a string, got {}", kind_of(other)),
            EX_MANIFEST,
        )),
    }
}

fn opt_str_field(
    obj: &[(String, Value)],
    key: &str,
    display: &str,
) -> Result<Option<String>, ReproError> {
    match obj.iter().find(|(k, _)| k == key) {
        None | Some((_, Value::Null)) => Ok(None),
        Some((_, Value::String(s))) if !s.is_empty() => Ok(Some(s.clone())),
        Some((_, Value::String(_))) => Err(ReproError::new(
            "field-empty",
            format!("field `{display}` must not be empty when present"),
            EX_MANIFEST,
        )),
        Some((_, other)) => Err(ReproError::new(
            "field-type",
            format!("field `{display}` must be a string, got {}", kind_of(other)),
            EX_MANIFEST,
        )),
    }
}

/// A bare file name: no path separators, not `.` or `..`, not empty.
pub fn is_bare_name(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && !s.contains(['/', '\\', '\0'])
        && !s.chars().any(|c| c.is_control())
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn bare_field(obj: &[(String, Value)], key: &str, display: &str) -> Result<String, ReproError> {
    let value = str_field(obj, key, display)?;
    if !is_bare_name(&value) {
        return Err(ReproError::new(
            "field-invalid",
            format!(
                "`{display}` '{value}' must be a bare file name (no path separators, not `.`/`..`)"
            ),
            EX_MANIFEST,
        ));
    }
    Ok(value)
}

fn sha_field(obj: &[(String, Value)], key: &str, display: &str) -> Result<String, ReproError> {
    let value = str_field(obj, key, display)?;
    if !is_sha256_hex(&value) {
        return Err(ReproError::new(
            "field-invalid",
            format!("`{display}` '{value}' must be 64 hex chars (a sha256 digest)"),
            EX_MANIFEST,
        ));
    }
    Ok(value.to_ascii_lowercase())
}

/// A source-relative directory: no absolute prefix, no `..` segment, no
/// backslash, not empty.
fn is_relative_tree(s: &str) -> bool {
    if s.is_empty() || s.starts_with('/') || s.contains('\\') {
        return false;
    }
    s.split('/')
        .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn parse_epoch(value: &Value, display: &str) -> Result<u64, ReproError> {
    let raw = match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.clone(),
        other => {
            return Err(ReproError::new(
                "field-type",
                format!(
                    "`{display}` must be a decimal integer string or number, got {}",
                    kind_of(other)
                ),
                EX_MANIFEST,
            ))
        }
    };
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ReproError::new(
            "field-invalid",
            format!("`{display}` '{raw}' is not a non-negative integer number of seconds"),
            EX_MANIFEST,
        ));
    }
    raw.parse::<u64>().map_err(|_| {
        ReproError::new(
            "field-invalid",
            format!("`{display}` '{raw}' is not a non-negative integer number of seconds"),
            EX_MANIFEST,
        )
    })
}

fn parse_sources(v: &Value) -> Result<Vec<SourcePin>, ReproError> {
    let items = array(v, "reproducibility.sources")?;
    let mut sources: Vec<SourcePin> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let display = format!("reproducibility.sources[{i}]");
        let obj = object(item, &display)?;
        let name = bare_field(obj, "name", &format!("{display}.name"))?;
        let sha256 = sha_field(obj, "sha256", &format!("{display}.sha256"))?;
        if sources.iter().any(|s| s.name == name) {
            return Err(ReproError::new(
                "source-duplicate",
                format!("source pin `{name}` is listed more than once"),
                EX_MANIFEST,
            ));
        }
        sources.push(SourcePin { name, sha256 });
    }
    Ok(sources)
}

fn parse_toolchain(v: &Value) -> Result<Vec<ToolchainPin>, ReproError> {
    let items = array(v, "reproducibility.toolchain")?;
    if items.is_empty() {
        return Err(ReproError::new(
            "field-empty",
            "`reproducibility.toolchain` must name at least one pinned toolchain component",
            EX_MANIFEST,
        ));
    }
    let mut toolchain: Vec<ToolchainPin> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let display = format!("reproducibility.toolchain[{i}]");
        let obj = object(item, &display)?;
        let name = str_field(obj, "name", &format!("{display}.name"))?;
        let version = str_field(obj, "version", &format!("{display}.version"))?;
        let sha256 = match opt_str_field(obj, "sha256", &format!("{display}.sha256"))? {
            Some(s) if !is_sha256_hex(&s) => {
                return Err(ReproError::new(
                    "field-invalid",
                    format!("`{display}.sha256` '{s}' must be 64 hex chars (a sha256 digest)"),
                    EX_MANIFEST,
                ))
            }
            Some(s) => Some(s.to_ascii_lowercase()),
            None => None,
        };
        if toolchain.iter().any(|t| t.name == name) {
            return Err(ReproError::new(
                "toolchain-duplicate",
                format!("toolchain pin `{name}` is listed more than once"),
                EX_MANIFEST,
            ));
        }
        toolchain.push(ToolchainPin {
            name,
            version,
            sha256,
        });
    }
    Ok(toolchain)
}

fn parse_rebuild(v: &Value, artifacts: &[ArtifactPin]) -> Result<RebuildRecipe, ReproError> {
    let obj = object(v, "reproducibility.rebuild")?;
    let kind = str_field(obj, "kind", "reproducibility.rebuild.kind")?;
    if kind != REBUILD_LIMNIFS_IMAGE {
        return Err(ReproError::new(
            "rebuild-kind-unknown",
            format!(
                "rebuild kind `{kind}` is not known to this build (known: {REBUILD_LIMNIFS_IMAGE}) — upgrade tebako"
            ),
            EX_MANIFEST,
        ));
    }
    let tree = str_field(obj, "tree", "reproducibility.rebuild.tree")?;
    if !is_relative_tree(&tree) {
        return Err(ReproError::new(
            "field-invalid",
            format!("`reproducibility.rebuild.tree` '{tree}' must be a source-relative directory path (no leading `/`, no `..`)"),
            EX_MANIFEST,
        ));
    }
    let artifact = opt_str_field(obj, "artifact", "reproducibility.rebuild.artifact")?;
    match &artifact {
        Some(name) => {
            if !artifacts.iter().any(|a| &a.name == name) {
                return Err(ReproError::new(
                    "field-invalid",
                    format!(
                        "`reproducibility.rebuild.artifact` '{name}' does not name an artifact pin of this verdict"
                    ),
                    EX_MANIFEST,
                ));
            }
        }
        None => {
            if artifacts.len() > 1 {
                return Err(ReproError::new(
                    "field-missing",
                    "`reproducibility.rebuild.artifact` is required when the verdict pins more than one artifact — the recipe produces exactly one of them",
                    EX_MANIFEST,
                ));
            }
        }
    }
    Ok(RebuildRecipe {
        kind,
        tree,
        artifact,
    })
}

fn parse_artifacts(v: &Value) -> Result<Vec<ArtifactPin>, ReproError> {
    let items = array(v, "reproducibility.artifacts")?;
    if items.is_empty() {
        return Err(ReproError::new(
            "field-empty",
            "`reproducibility.artifacts` must name at least one artifact digest",
            EX_MANIFEST,
        ));
    }
    let mut artifacts: Vec<ArtifactPin> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let display = format!("reproducibility.artifacts[{i}]");
        let obj = object(item, &display)?;
        let name = bare_field(obj, "name", &format!("{display}.name"))?;
        let sha256 = sha_field(obj, "sha256", &format!("{display}.sha256"))?;
        let size = match obj.iter().find(|(k, _)| k == "size") {
            None | Some((_, Value::Null)) => None,
            Some((_, Value::Number(raw))) => Some(parse_epoch(
                &Value::Number(raw.clone()),
                &format!("{display}.size"),
            )?),
            Some((_, other)) => {
                return Err(ReproError::new(
                    "field-type",
                    format!(
                        "`{display}.size` must be an integer, got {}",
                        kind_of(other)
                    ),
                    EX_MANIFEST,
                ))
            }
        };
        if artifacts.iter().any(|a| a.name == name) {
            return Err(ReproError::new(
                "artifact-duplicate",
                format!("artifact pin `{name}` is listed more than once"),
                EX_MANIFEST,
            ));
        }
        artifacts.push(ArtifactPin { name, sha256, size });
    }
    Ok(artifacts)
}

/// Parse the `reproducibility` block out of a verdict document. `Ok(None)`
/// when the verdict carries none (the key is additive — a verdict without
/// it is not malformed). Unknown keys inside the block are ignored (spec
/// 47's additive evolution law); a missing or mistyped required key is a
/// named finding in the manifest class (65).
pub fn parse_block(verdict_text: &str) -> Result<Option<ReproBlock>, ReproError> {
    let doc = tebako_json::parse(verdict_text).map_err(|e| {
        ReproError::new(
            "malformed-json",
            format!("the verdict is not a JSON document: {e}"),
            EX_MANIFEST,
        )
    })?;
    let root = object(&doc, "verdict")?;
    let block = match root.iter().find(|(k, _)| k == BLOCK_KEY) {
        None | Some((_, Value::Null)) => return Ok(None),
        Some((_, value)) => value,
    };
    let obj = object(block, "reproducibility")?;

    let source_date_epoch = parse_epoch(
        field(
            obj,
            "source_date_epoch",
            "reproducibility.source_date_epoch",
        )?,
        "reproducibility.source_date_epoch",
    )?;

    let sources = match obj.iter().find(|(k, _)| k == "sources") {
        None | Some((_, Value::Null)) => Vec::new(),
        Some((_, value)) => parse_sources(value)?,
    };
    let toolchain = parse_toolchain(field(obj, "toolchain", "reproducibility.toolchain")?)?;
    let artifacts = parse_artifacts(field(obj, "artifacts", "reproducibility.artifacts")?)?;
    let rebuild = match obj.iter().find(|(k, _)| k == "rebuild") {
        None | Some((_, Value::Null)) => None,
        Some((_, value)) => Some(parse_rebuild(value, &artifacts)?),
    };

    Ok(Some(ReproBlock {
        source_date_epoch,
        sources,
        toolchain,
        rebuild,
        artifacts,
    }))
}

// --------------------------------------------------------------- digests

/// The lowercase hex sha256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

// ------------------------------------------------------------- comparison

/// The first byte where two artifacts disagree (spec 51 §3): the offset,
/// both bytes (absent when one side ended there), and both sizes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirstDiff {
    pub offset: u64,
    pub expected_byte: Option<u8>,
    pub actual_byte: Option<u8>,
    pub expected_size: u64,
    pub actual_size: u64,
}

/// The first differing byte of `expected` vs `actual`; `None` when the
/// bytes are identical. A pure length difference reports the offset where
/// the shorter side ends with that side's byte absent.
pub fn first_diff(expected: &[u8], actual: &[u8]) -> Option<FirstDiff> {
    let common = expected.len().min(actual.len());
    for i in 0..common {
        if expected[i] != actual[i] {
            return Some(FirstDiff {
                offset: i as u64,
                expected_byte: Some(expected[i]),
                actual_byte: Some(actual[i]),
                expected_size: expected.len() as u64,
                actual_size: actual.len() as u64,
            });
        }
    }
    if expected.len() == actual.len() {
        return None;
    }
    Some(FirstDiff {
        offset: common as u64,
        expected_byte: expected.get(common).copied(),
        actual_byte: actual.get(common).copied(),
        expected_size: expected.len() as u64,
        actual_size: actual.len() as u64,
    })
}

/// Whether one artifact reproduced its pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactStatus {
    Match,
    Mismatch,
}

impl ArtifactStatus {
    pub fn word(self) -> &'static str {
        match self {
            ArtifactStatus::Match => "match",
            ArtifactStatus::Mismatch => "mismatch",
        }
    }
}

/// One artifact's comparison outcome: the pin, the bytes actually
/// produced, and — on a mismatch — the first differing byte when the
/// reference (published) bytes were available.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactOutcome {
    pub name: String,
    pub expected_sha256: String,
    pub actual_sha256: String,
    pub expected_size: Option<u64>,
    pub actual_size: u64,
    pub status: ArtifactStatus,
    pub first_diff: Option<FirstDiff>,
}

/// Compare rebuilt bytes against one artifact pin. `reference` is the
/// published artifact's bytes when available — it is what the byte-level
/// first difference is measured against; without it a digest mismatch is
/// reported with `first_diff: None`.
pub fn compare_artifact(
    pin: &ArtifactPin,
    actual: &[u8],
    reference: Option<&[u8]>,
) -> ArtifactOutcome {
    let actual_sha256 = sha256_hex(actual);
    let size_ok = pin.size.is_none_or(|s| s == actual.len() as u64);
    let status = if actual_sha256 == pin.sha256 && size_ok {
        ArtifactStatus::Match
    } else {
        ArtifactStatus::Mismatch
    };
    let first_diff = match (status, reference) {
        (ArtifactStatus::Mismatch, Some(reference)) => first_diff(reference, actual),
        _ => None,
    };
    ArtifactOutcome {
        name: pin.name.clone(),
        expected_sha256: pin.sha256.clone(),
        actual_sha256,
        expected_size: pin.size,
        actual_size: actual.len() as u64,
        status,
        first_diff,
    }
}

/// Whether one pin was checked, and whether it agreed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinStatus {
    Match,
    Mismatch,
    /// The pin exists in the verdict but this run had nothing to check
    /// it against (no source archive supplied; the local tool's name
    /// does not match the pinned component).
    Unchecked,
}

impl PinStatus {
    pub fn word(self) -> &'static str {
        match self {
            PinStatus::Match => "match",
            PinStatus::Mismatch => "mismatch",
            PinStatus::Unchecked => "unchecked",
        }
    }
}

/// One source pin's check: the expected digest and, when the archive was
/// supplied, the actual one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceOutcome {
    pub name: String,
    pub expected_sha256: String,
    pub actual_sha256: Option<String>,
    pub status: PinStatus,
}

/// Check one supplied source archive against the pin carrying its name.
/// A supplied archive no pin names is `source-pin-unknown` (65) — a
/// supplied archive that hashes differently is a `Mismatch` outcome (the
/// caller exits 83).
pub fn check_source(
    pins: &[SourcePin],
    name: &str,
    bytes: &[u8],
) -> Result<SourceOutcome, ReproError> {
    let pin = pins.iter().find(|p| p.name == name).ok_or_else(|| {
        ReproError::new(
            "source-pin-unknown",
            format!(
                "`{name}` is not a source pin of this verdict (pinned: {})",
                if pins.is_empty() {
                    "(none)".to_string()
                } else {
                    pins.iter()
                        .map(|p| p.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            ),
            EX_MANIFEST,
        )
    })?;
    let actual = sha256_hex(bytes);
    let status = if actual == pin.sha256 {
        PinStatus::Match
    } else {
        PinStatus::Mismatch
    };
    Ok(SourceOutcome {
        name: pin.name.clone(),
        expected_sha256: pin.sha256.clone(),
        actual_sha256: Some(actual),
        status,
    })
}

/// One toolchain pin's check against the local tool identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolchainOutcome {
    pub name: String,
    pub expected_version: String,
    pub actual_version: Option<String>,
    pub actual_sha256: Option<String>,
    pub status: PinStatus,
}

/// Compare every toolchain pin with the local tool identities supplied
/// (`(name, version)` — e.g. `("tfs", "2.8.113")`). A pin this run holds
/// no local identity for is `Unchecked`, never a silent match.
pub fn check_toolchain(pins: &[ToolchainPin], local: &[(&str, &str)]) -> Vec<ToolchainOutcome> {
    pins.iter()
        .map(
            |pin| match local.iter().find(|(name, _)| *name == pin.name) {
                Some((_, version)) => {
                    let status = if *version == pin.version {
                        PinStatus::Match
                    } else {
                        PinStatus::Mismatch
                    };
                    ToolchainOutcome {
                        name: pin.name.clone(),
                        expected_version: pin.version.clone(),
                        actual_version: Some((*version).to_string()),
                        actual_sha256: None,
                        status,
                    }
                }
                None => ToolchainOutcome {
                    name: pin.name.clone(),
                    expected_version: pin.version.clone(),
                    actual_version: None,
                    actual_sha256: None,
                    status: PinStatus::Unchecked,
                },
            },
        )
        .collect()
}

// ----------------------------------------------------------------- report

/// The verdict the report is about (the spec 47 head fields).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportVerdict {
    pub id: String,
    pub kind: String,
    pub result: String,
    pub path: String,
    pub signature: String,
}

/// The overall reproducibility report (spec 51 §4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub verdict: ReportVerdict,
    pub source_date_epoch: u64,
    pub rebuild_tree: Option<String>,
    pub sources: Vec<SourceOutcome>,
    pub toolchain: Vec<ToolchainOutcome>,
    pub artifacts: Vec<ArtifactOutcome>,
}

impl Report {
    /// The report is `pass` iff at least one artifact was compared, every
    /// compared artifact matched its pin, and no checked source pin
    /// disagreed; otherwise `fail`. An unchecked pin is not a failure
    /// (the report says `unchecked` beside it), and a toolchain pin that
    /// differs from the local tool is recorded without failing: the
    /// rebuild's byte identity is the claim, and a different tool
    /// reproducing the same bytes is a stronger result, not a weaker one.
    pub fn status(&self) -> &'static str {
        let artifacts_ok = !self.artifacts.is_empty()
            && self
                .artifacts
                .iter()
                .all(|a| a.status == ArtifactStatus::Match);
        let sources_ok = self.sources.iter().all(|s| s.status != PinStatus::Mismatch);
        if artifacts_ok && sources_ok {
            "pass"
        } else {
            "fail"
        }
    }

    pub fn matched(&self) -> usize {
        self.artifacts
            .iter()
            .filter(|a| a.status == ArtifactStatus::Match)
            .count()
    }

    pub fn mismatched(&self) -> usize {
        self.artifacts
            .iter()
            .filter(|a| a.status == ArtifactStatus::Mismatch)
            .count()
    }

    /// The `reproducibility_report_schema: 1` JSON document (spec 51 §4.1).
    pub fn to_json(&self) -> Value {
        let s = |v: &str| Value::String(v.to_string());
        let opt = |v: Option<&str>| match v {
            Some(v) => Value::String(v.to_string()),
            None => Value::Null,
        };
        let verdict = Value::Object(vec![
            ("id".to_string(), s(&self.verdict.id)),
            ("kind".to_string(), s(&self.verdict.kind)),
            ("result".to_string(), s(&self.verdict.result)),
            ("path".to_string(), s(&self.verdict.path)),
            ("signature".to_string(), s(&self.verdict.signature)),
        ]);
        let sources: Vec<Value> = self
            .sources
            .iter()
            .map(|src| {
                Value::Object(vec![
                    ("name".to_string(), s(&src.name)),
                    ("expected_sha256".to_string(), s(&src.expected_sha256)),
                    (
                        "actual_sha256".to_string(),
                        opt(src.actual_sha256.as_deref()),
                    ),
                    ("status".to_string(), s(src.status.word())),
                ])
            })
            .collect();
        let toolchain: Vec<Value> = self
            .toolchain
            .iter()
            .map(|t| {
                Value::Object(vec![
                    ("name".to_string(), s(&t.name)),
                    ("expected_version".to_string(), s(&t.expected_version)),
                    (
                        "actual_version".to_string(),
                        opt(t.actual_version.as_deref()),
                    ),
                    ("status".to_string(), s(t.status.word())),
                ])
            })
            .collect();
        let artifacts: Vec<Value> = self
            .artifacts
            .iter()
            .map(|a| {
                let first_diff = match &a.first_diff {
                    None => Value::Null,
                    Some(d) => Value::Object(vec![
                        ("offset".to_string(), Value::Number(d.offset.to_string())),
                        (
                            "expected_byte".to_string(),
                            match d.expected_byte {
                                Some(b) => Value::String(format!("{b:02x}")),
                                None => Value::Null,
                            },
                        ),
                        (
                            "actual_byte".to_string(),
                            match d.actual_byte {
                                Some(b) => Value::String(format!("{b:02x}")),
                                None => Value::Null,
                            },
                        ),
                        (
                            "expected_size".to_string(),
                            Value::Number(d.expected_size.to_string()),
                        ),
                        (
                            "actual_size".to_string(),
                            Value::Number(d.actual_size.to_string()),
                        ),
                    ]),
                };
                Value::Object(vec![
                    ("name".to_string(), s(&a.name)),
                    ("expected_sha256".to_string(), s(&a.expected_sha256)),
                    ("actual_sha256".to_string(), s(&a.actual_sha256)),
                    (
                        "expected_size".to_string(),
                        match a.expected_size {
                            Some(n) => Value::Number(n.to_string()),
                            None => Value::Null,
                        },
                    ),
                    (
                        "actual_size".to_string(),
                        Value::Number(a.actual_size.to_string()),
                    ),
                    ("status".to_string(), s(a.status.word())),
                    ("first_diff".to_string(), first_diff),
                ])
            })
            .collect();
        Value::Object(vec![
            (
                REPORT_KEY.to_string(),
                Value::Number(REPORT_VERSION.to_string()),
            ),
            ("verdict".to_string(), verdict),
            (
                "source_date_epoch".to_string(),
                Value::Number(self.source_date_epoch.to_string()),
            ),
            (
                "rebuild_tree".to_string(),
                match &self.rebuild_tree {
                    Some(t) => Value::String(t.clone()),
                    None => Value::Null,
                },
            ),
            ("sources".to_string(), Value::Array(sources)),
            ("toolchain".to_string(), Value::Array(toolchain)),
            ("artifacts".to_string(), Value::Array(artifacts)),
            (
                "result".to_string(),
                Value::Object(vec![
                    ("status".to_string(), s(self.status())),
                    (
                        "matched".to_string(),
                        Value::Number(self.matched().to_string()),
                    ),
                    (
                        "mismatched".to_string(),
                        Value::Number(self.mismatched().to_string()),
                    ),
                ]),
            ),
        ])
    }

    /// The human diff summary (spec 51 §4.2): one line per pin, one line
    /// per artifact, and — on a mismatch — the first differing byte named
    /// with its offset and both bytes.
    pub fn render_human(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "{}: reproducibility verdict {} — {} artifact(s), {} matched, {} mismatched\n",
            if self.status() == "pass" {
                "OK"
            } else {
                "FAIL"
            },
            self.verdict.id,
            self.artifacts.len(),
            self.matched(),
            self.mismatched()
        ));
        out.push_str(&format!(
            "  verdict: {} (result={}, signature={}) {}\n",
            self.verdict.kind, self.verdict.result, self.verdict.signature, self.verdict.path
        ));
        out.push_str(&format!(
            "  pins: SOURCE_DATE_EPOCH={}{}\n",
            self.source_date_epoch,
            match &self.rebuild_tree {
                Some(tree) => format!(", rebuild tree `{tree}`"),
                None => String::new(),
            }
        ));
        for src in &self.sources {
            match src.status {
                PinStatus::Unchecked => out.push_str(&format!(
                    "    source {}: sha256={} (unchecked — archive not supplied)\n",
                    src.name, src.expected_sha256
                )),
                PinStatus::Match => out.push_str(&format!(
                    "    source {}: sha256={} MATCH\n",
                    src.name, src.expected_sha256
                )),
                PinStatus::Mismatch => out.push_str(&format!(
                    "    source {}: MISMATCH — the verdict pins {} but the supplied archive hashes to {}\n",
                    src.name,
                    src.expected_sha256,
                    src.actual_sha256.as_deref().unwrap_or("?")
                )),
            }
        }
        for t in &self.toolchain {
            match t.status {
                PinStatus::Unchecked => out.push_str(&format!(
                    "    toolchain {}: version {} (unchecked — no local identity for this component)\n",
                    t.name, t.expected_version
                )),
                PinStatus::Match => out.push_str(&format!(
                    "    toolchain {}: version {} MATCH (local {})\n",
                    t.name,
                    t.expected_version,
                    t.actual_version.as_deref().unwrap_or("?")
                )),
                PinStatus::Mismatch => out.push_str(&format!(
                    "    toolchain {}: version {} differs from local {} (recorded; the artifact digest below is the claim)\n",
                    t.name,
                    t.expected_version,
                    t.actual_version.as_deref().unwrap_or("?")
                )),
            }
        }
        for a in &self.artifacts {
            match a.status {
                ArtifactStatus::Match => out.push_str(&format!(
                    "  {}  MATCH  sha256={} ({} B)\n",
                    a.name, a.actual_sha256, a.actual_size
                )),
                ArtifactStatus::Mismatch => {
                    out.push_str(&format!(
                        "  {}  MISMATCH  declared sha256={} ({} B), rebuilt sha256={} ({} B)\n",
                        a.name,
                        a.expected_sha256,
                        match a.expected_size {
                            Some(n) => n.to_string(),
                            None => "?".to_string(),
                        },
                        a.actual_sha256,
                        a.actual_size
                    ));
                    match &a.first_diff {
                        Some(d) => out.push_str(&format!(
                            "    first differing byte at offset {}: declared {}, rebuilt {}\n",
                            d.offset,
                            match d.expected_byte {
                                Some(b) => format!("0x{b:02x}"),
                                None => "(end of file)".to_string(),
                            },
                            match d.actual_byte {
                                Some(b) => format!("0x{b:02x}"),
                                None => "(end of file)".to_string(),
                            }
                        )),
                        None => out.push_str(
                            "    the published reference bytes were not supplied — no byte-level diff (pass the published artifact directory)\n",
                        ),
                    }
                }
            }
        }
        out.push_str(&format!(
            "  result: {} ({} matched, {} mismatched)\n",
            self.status(),
            self.matched(),
            self.mismatched()
        ));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verdict_with(block: &str) -> String {
        format!(
            r#"{{
              "schema_version": 1,
              "kind": "reproducibility",
              "id": "repro-2026-12-31-1-a1",
              "created_at": "2026-12-31T00:00:00Z",
              "subject": [{{"kind": "artifact", "ref": "repro-app.tfs", "sha256": "{sha}"}}],
              "inputs": {{"runner": "github-actions ubuntu-24.04", "toolchain": "tfs 2.8.113", "os": "linux", "triplet": "universal", "tebako_version": "2.8.113", "source_commit": "{commit}"}},
              "result": {{"status": "pass", "checks": [{{"name": "cross-host-image-identity", "status": "pass", "detail": "both legs imaged byte-identically"}}]}},
              "evidence": [{{"name": "repro-app.tfs", "sha256": "{sha}"}}],
              "signature": {{"signed": false}},
              "reproducibility": {block}
            }}"#,
            sha = "a".repeat(64),
            commit = "b".repeat(40),
        )
    }

    const GOOD_BLOCK: &str = r#"{
      "source_date_epoch": "1700000000",
      "sources": [{"name": "tfs-ruby-4.0.9-src.tar.gz", "sha256": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"}],
      "toolchain": [{"name": "tfs", "version": "2.8.113"}],
      "rebuild": {"kind": "limnifs-image", "tree": "ci/fixtures/repro-payload"},
      "artifacts": [{"name": "repro-app.tfs", "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "size": 806}]
    }"#;

    #[test]
    fn a_verdict_without_the_block_parses_as_none() {
        let text = verdict_with("null");
        assert_eq!(parse_block(&text).unwrap(), None);
        let bare = r#"{"schema_version": 1, "kind": "reproducibility"}"#;
        assert_eq!(parse_block(bare).unwrap(), None);
    }

    #[test]
    fn a_well_formed_block_parses_into_the_pin_model() {
        let block = parse_block(&verdict_with(GOOD_BLOCK)).unwrap().unwrap();
        assert_eq!(block.source_date_epoch, 1_700_000_000);
        assert_eq!(
            block.sources,
            vec![SourcePin {
                name: "tfs-ruby-4.0.9-src.tar.gz".to_string(),
                sha256: "c".repeat(64),
            }]
        );
        assert_eq!(
            block.toolchain,
            vec![ToolchainPin {
                name: "tfs".to_string(),
                version: "2.8.113".to_string(),
                sha256: None,
            }]
        );
        assert_eq!(
            block.rebuild,
            Some(RebuildRecipe {
                kind: REBUILD_LIMNIFS_IMAGE.to_string(),
                tree: "ci/fixtures/repro-payload".to_string(),
                artifact: None,
            })
        );
        assert_eq!(
            block.artifacts,
            vec![ArtifactPin {
                name: "repro-app.tfs".to_string(),
                sha256: "a".repeat(64),
                size: Some(806),
            }]
        );
    }

    #[test]
    fn the_epoch_accepts_a_json_number_and_refuses_a_malformed_one() {
        let block = GOOD_BLOCK.replace("\"1700000000\"", "1700000000");
        assert_eq!(
            parse_block(&verdict_with(&block))
                .unwrap()
                .unwrap()
                .source_date_epoch,
            1_700_000_000
        );
        let bad = GOOD_BLOCK.replace("\"1700000000\"", "\"17000x\"");
        let e = parse_block(&verdict_with(&bad)).unwrap_err();
        assert_eq!(e.code, EX_MANIFEST);
        assert_eq!(e.finding, "field-invalid");
    }

    #[test]
    fn a_missing_required_pin_is_named() {
        let block =
            r#"{"source_date_epoch": "0", "toolchain": [{"name": "tfs", "version": "2.8.113"}]}"#;
        let e = parse_block(&verdict_with(block)).unwrap_err();
        assert_eq!(e.finding, "field-missing");
        assert_eq!(e.code, EX_MANIFEST);
        assert!(
            e.detail.contains("reproducibility.artifacts"),
            "{}",
            e.detail
        );
    }

    #[test]
    fn unknown_rebuild_kinds_and_traversing_trees_are_refused_by_name() {
        let kind = GOOD_BLOCK.replace("limnifs-image", "magic-image");
        let e = parse_block(&verdict_with(&kind)).unwrap_err();
        assert_eq!(e.finding, "rebuild-kind-unknown");
        let tree = GOOD_BLOCK.replace("ci/fixtures/repro-payload", "../outside");
        let e = parse_block(&verdict_with(&tree)).unwrap_err();
        assert_eq!(e.finding, "field-invalid");
        let abs = GOOD_BLOCK.replace("ci/fixtures/repro-payload", "/etc");
        let e = parse_block(&verdict_with(&abs)).unwrap_err();
        assert_eq!(e.finding, "field-invalid");
    }

    #[test]
    fn unsafe_or_duplicate_names_are_refused() {
        let unsafe_name = GOOD_BLOCK.replace(
            "\"name\": \"repro-app.tfs\"",
            "\"name\": \"../repro-app.tfs\"",
        );
        let e = parse_block(&verdict_with(&unsafe_name)).unwrap_err();
        assert_eq!(e.finding, "field-invalid");
        let dup = r#"{"source_date_epoch": "0", "toolchain": [{"name": "tfs", "version": "1"}],
            "artifacts": [{"name": "a.tfs", "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
                           {"name": "a.tfs", "sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}]}"#;
        let e = parse_block(&verdict_with(dup)).unwrap_err();
        assert_eq!(e.finding, "artifact-duplicate");
        let dup_tc = r#"{"source_date_epoch": "0", "toolchain": [{"name": "tfs", "version": "1"}, {"name": "tfs", "version": "2"}],
            "artifacts": [{"name": "a.tfs", "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}]}"#;
        let e = parse_block(&verdict_with(dup_tc)).unwrap_err();
        assert_eq!(e.finding, "toolchain-duplicate");
    }

    #[test]
    fn an_unknown_key_inside_the_block_is_ignored() {
        let block = GOOD_BLOCK.replace(
            "\"source_date_epoch\": \"1700000000\",",
            "\"source_date_epoch\": \"1700000000\", \"future_extension\": 7,",
        );
        let parsed = parse_block(&verdict_with(&block)).unwrap().unwrap();
        assert_eq!(parsed.source_date_epoch, 1_700_000_000);
    }

    #[test]
    fn malformed_verdict_json_is_named() {
        let e = parse_block("{not json").unwrap_err();
        assert_eq!(e.finding, "malformed-json");
        assert_eq!(e.code, EX_MANIFEST);
    }

    #[test]
    fn first_diff_names_the_first_differing_byte() {
        assert_eq!(first_diff(b"same", b"same"), None);
        let d = first_diff(b"abcdef", b"abcXef").unwrap();
        assert_eq!(d.offset, 3);
        assert_eq!(d.expected_byte, Some(b'd'));
        assert_eq!(d.actual_byte, Some(b'X'));
        assert_eq!((d.expected_size, d.actual_size), (6, 6));
    }

    #[test]
    fn first_diff_reports_a_length_difference_at_the_shorter_end() {
        let d = first_diff(b"abc", b"abcd").unwrap();
        assert_eq!(d.offset, 3);
        assert_eq!(d.expected_byte, None);
        assert_eq!(d.actual_byte, Some(b'd'));
        assert_eq!((d.expected_size, d.actual_size), (3, 4));
        let d = first_diff(b"abcd", b"abc").unwrap();
        assert_eq!(d.offset, 3);
        assert_eq!(d.expected_byte, Some(b'd'));
        assert_eq!(d.actual_byte, None);
    }

    #[test]
    fn a_reproduced_artifact_is_a_match_and_a_changed_byte_is_a_mismatch() {
        let bytes = b"payload bytes";
        let pin = ArtifactPin {
            name: "repro-app.tfs".to_string(),
            sha256: sha256_hex(bytes),
            size: Some(bytes.len() as u64),
        };
        let outcome = compare_artifact(&pin, bytes, Some(bytes));
        assert_eq!(outcome.status, ArtifactStatus::Match);
        assert!(outcome.first_diff.is_none());

        let mut rebuilt = bytes.to_vec();
        rebuilt[8] = b'X';
        let outcome = compare_artifact(&pin, &rebuilt, Some(bytes));
        assert_eq!(outcome.status, ArtifactStatus::Mismatch);
        let d = outcome.first_diff.unwrap();
        assert_eq!(d.offset, 8);
        assert_eq!(d.expected_byte, Some(b'b'));
        assert_eq!(d.actual_byte, Some(b'X'));
    }

    #[test]
    fn a_size_only_disagreement_is_a_mismatch() {
        let bytes = b"payload";
        let pin = ArtifactPin {
            name: "a.tfs".to_string(),
            sha256: sha256_hex(bytes),
            size: Some(99),
        };
        let outcome = compare_artifact(&pin, bytes, None);
        assert_eq!(outcome.status, ArtifactStatus::Mismatch);
        assert!(outcome.first_diff.is_none());
    }

    #[test]
    fn a_source_archive_is_checked_against_the_pin_naming_it() {
        let pins = vec![SourcePin {
            name: "src.tar.gz".to_string(),
            sha256: sha256_hex(b"archive"),
        }];
        let ok = check_source(&pins, "src.tar.gz", b"archive").unwrap();
        assert_eq!(ok.status, PinStatus::Match);
        let bad = check_source(&pins, "src.tar.gz", b"tampered").unwrap();
        assert_eq!(bad.status, PinStatus::Mismatch);
        assert_eq!(
            bad.actual_sha256.as_deref(),
            Some(sha256_hex(b"tampered").as_str())
        );
        let e = check_source(&pins, "other.tar.gz", b"archive").unwrap_err();
        assert_eq!(e.finding, "source-pin-unknown");
        let e = check_source(&[], "anything", b"").unwrap_err();
        assert_eq!(e.finding, "source-pin-unknown");
    }

    #[test]
    fn a_toolchain_pin_without_a_local_identity_stays_unchecked() {
        let pins = vec![
            ToolchainPin {
                name: "tfs".to_string(),
                version: "2.8.113".to_string(),
                sha256: None,
            },
            ToolchainPin {
                name: "container".to_string(),
                version: "ubuntu-24.04".to_string(),
                sha256: None,
            },
        ];
        let out = check_toolchain(&pins, &[("tfs", "2.8.113")]);
        assert_eq!(out[0].status, PinStatus::Match);
        assert_eq!(out[0].actual_version.as_deref(), Some("2.8.113"));
        assert_eq!(out[1].status, PinStatus::Unchecked);
        assert_eq!(out[1].actual_version, None);
        let out = check_toolchain(&pins, &[("tfs", "2.8.99")]);
        assert_eq!(out[0].status, PinStatus::Mismatch);
    }

    #[test]
    fn the_report_passes_only_when_every_compared_artifact_and_pin_agrees() {
        let bytes = b"image bytes";
        let pin = ArtifactPin {
            name: "repro-app.tfs".to_string(),
            sha256: sha256_hex(bytes),
            size: Some(bytes.len() as u64),
        };
        let mut report = Report {
            verdict: ReportVerdict {
                id: "repro-1".to_string(),
                kind: "reproducibility".to_string(),
                result: "pass".to_string(),
                path: "repro.verdict.json".to_string(),
                signature: "unsigned".to_string(),
            },
            source_date_epoch: 1_700_000_000,
            rebuild_tree: Some("ci/fixtures/repro-payload".to_string()),
            sources: vec![SourceOutcome {
                name: "src.tar.gz".to_string(),
                expected_sha256: sha256_hex(b"archive"),
                actual_sha256: Some(sha256_hex(b"archive")),
                status: PinStatus::Match,
            }],
            toolchain: check_toolchain(
                &[ToolchainPin {
                    name: "tfs".to_string(),
                    version: "2.8.113".to_string(),
                    sha256: None,
                }],
                &[("tfs", "2.8.113")],
            ),
            artifacts: vec![compare_artifact(&pin, bytes, Some(bytes))],
        };
        assert_eq!(report.status(), "pass");
        assert_eq!((report.matched(), report.mismatched()), (1, 0));

        let mut rebuilt = bytes.to_vec();
        rebuilt[0] = b'I';
        report.artifacts = vec![compare_artifact(&pin, &rebuilt, Some(bytes))];
        assert_eq!(report.status(), "fail");
        assert_eq!((report.matched(), report.mismatched()), (0, 1));
    }

    #[test]
    fn a_toolchain_pin_mismatch_is_recorded_without_failing_the_report() {
        let bytes = b"image bytes";
        let pin = ArtifactPin {
            name: "repro-app.tfs".to_string(),
            sha256: sha256_hex(bytes),
            size: None,
        };
        let report = Report {
            verdict: ReportVerdict {
                id: "repro-3".to_string(),
                kind: "reproducibility".to_string(),
                result: "pass".to_string(),
                path: "v.json".to_string(),
                signature: "signed".to_string(),
            },
            source_date_epoch: 1_700_000_000,
            rebuild_tree: None,
            sources: vec![],
            toolchain: check_toolchain(
                &[ToolchainPin {
                    name: "tfs".to_string(),
                    version: "2.8.57".to_string(),
                    sha256: None,
                }],
                &[("tfs", "2.8.113")],
            ),
            artifacts: vec![compare_artifact(&pin, bytes, None)],
        };
        assert_eq!(report.toolchain[0].status, PinStatus::Mismatch);
        assert_eq!(report.status(), "pass");
        assert!(report.render_human().contains("differs from local 2.8.113"));
    }

    #[test]
    fn a_rebuild_recipe_needs_an_artifact_name_when_several_pins_exist() {
        let block = r#"{"source_date_epoch": "0", "toolchain": [{"name": "tfs", "version": "1"}],
            "rebuild": {"kind": "limnifs-image", "tree": "tree"},
            "artifacts": [{"name": "a.tfs", "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
                           {"name": "b.tfs", "sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}]}"#;
        let e = parse_block(&verdict_with(block)).unwrap_err();
        assert_eq!(e.finding, "field-missing");
        let named = block.replace(
            "\"tree\": \"tree\"",
            "\"tree\": \"tree\", \"artifact\": \"b.tfs\"",
        );
        let parsed = parse_block(&verdict_with(&named)).unwrap().unwrap();
        assert_eq!(parsed.rebuild.unwrap().artifact.as_deref(), Some("b.tfs"));
        let unknown = block.replace(
            "\"tree\": \"tree\"",
            "\"tree\": \"tree\", \"artifact\": \"c.tfs\"",
        );
        let e = parse_block(&verdict_with(&unknown)).unwrap_err();
        assert_eq!(e.finding, "field-invalid");
    }

    #[test]
    fn the_json_report_carries_the_schema_pins_and_per_artifact_first_diff() {
        let bytes = b"image bytes";
        let pin = ArtifactPin {
            name: "repro-app.tfs".to_string(),
            sha256: sha256_hex(bytes),
            size: Some(bytes.len() as u64),
        };
        let mut rebuilt = bytes.to_vec();
        rebuilt[6] = b'B';
        let report = Report {
            verdict: ReportVerdict {
                id: "repro-1".to_string(),
                kind: "reproducibility".to_string(),
                result: "pass".to_string(),
                path: "repro.verdict.json".to_string(),
                signature: "signed".to_string(),
            },
            source_date_epoch: 1_700_000_000,
            rebuild_tree: None,
            sources: vec![],
            toolchain: vec![],
            artifacts: vec![compare_artifact(&pin, &rebuilt, Some(bytes))],
        };
        let doc = report.to_json();
        assert_eq!(
            doc.find(REPORT_KEY),
            Some(&Value::Number(REPORT_VERSION.to_string()))
        );
        assert_eq!(
            doc.find("source_date_epoch"),
            Some(&Value::Number("1700000000".to_string()))
        );
        let artifacts = match doc.find("artifacts") {
            Some(Value::Array(items)) => items.clone(),
            other => panic!("artifacts must be an array, got {other:?}"),
        };
        let art = &artifacts[0];
        assert_eq!(
            art.find("name"),
            Some(&Value::String("repro-app.tfs".to_string()))
        );
        assert_eq!(
            art.find("status"),
            Some(&Value::String("mismatch".to_string()))
        );
        let diff = art.find("first_diff").expect("first_diff present");
        assert_eq!(diff.find("offset"), Some(&Value::Number("6".to_string())));
        assert_eq!(
            diff.find("actual_byte"),
            Some(&Value::String("42".to_string()))
        );
        let result = doc.find("result").expect("result present");
        assert_eq!(
            result.find("status"),
            Some(&Value::String("fail".to_string()))
        );
        assert_eq!(
            result.find("mismatched"),
            Some(&Value::Number("1".to_string()))
        );
    }

    #[test]
    fn the_human_report_names_the_first_differing_byte_and_the_artifact() {
        let bytes = b"image bytes";
        let pin = ArtifactPin {
            name: "repro-app.tfs".to_string(),
            sha256: sha256_hex(bytes),
            size: Some(bytes.len() as u64),
        };
        let mut rebuilt = bytes.to_vec();
        rebuilt[6] = b'B';
        let report = Report {
            verdict: ReportVerdict {
                id: "repro-1".to_string(),
                kind: "reproducibility".to_string(),
                result: "pass".to_string(),
                path: "repro.verdict.json".to_string(),
                signature: "unsigned".to_string(),
            },
            source_date_epoch: 1_700_000_000,
            rebuild_tree: None,
            sources: vec![],
            toolchain: vec![],
            artifacts: vec![compare_artifact(&pin, &rebuilt, Some(bytes))],
        };
        let text = report.render_human();
        assert!(
            text.starts_with("FAIL: reproducibility verdict repro-1"),
            "{text}"
        );
        assert!(text.contains("repro-app.tfs  MISMATCH"), "{text}");
        assert!(text.contains("first differing byte at offset 6"), "{text}");
        assert!(text.contains("rebuilt 0x42"), "{text}");
        assert!(
            text.contains("result: fail (0 matched, 1 mismatched)"),
            "{text}"
        );
    }

    #[test]
    fn a_matching_report_renders_the_match_line() {
        let bytes = b"image bytes";
        let pin = ArtifactPin {
            name: "repro-app.tfs".to_string(),
            sha256: sha256_hex(bytes),
            size: None,
        };
        let report = Report {
            verdict: ReportVerdict {
                id: "repro-2".to_string(),
                kind: "reproducibility".to_string(),
                result: "pass".to_string(),
                path: "v.json".to_string(),
                signature: "signed".to_string(),
            },
            source_date_epoch: 0,
            rebuild_tree: Some("ci/fixtures/repro-payload".to_string()),
            sources: vec![],
            toolchain: vec![],
            artifacts: vec![compare_artifact(&pin, bytes, None)],
        };
        let text = report.render_human();
        assert!(
            text.starts_with("OK: reproducibility verdict repro-2"),
            "{text}"
        );
        assert!(text.contains("repro-app.tfs  MATCH"), "{text}");
        assert!(text.contains("SOURCE_DATE_EPOCH=0"), "{text}");
    }
}
