//! Deterministic replay from the audit ledger (spec 44).
//!
//! `tebako run --record <run-id>` records a run's pins and output digests
//! as `replay-*` journal lines (spec 40's line grammar); `tebako replay
//! <run-id>` reads that record back — from a copied journal alone on a
//! clean host — re-executes the run under the reconstructed hermetic
//! environment, and proves stdout, stderr and the exit code byte-identical.
//!
//! The honesty law (spec 44 §3): time, host entropy and network are named
//! source classes. A declaration (`--clock-free`, `--pin-time`, `--seed`,
//! `--hermetic`) pins an axis; the recorder's journal-slice observation
//! overrides a declaration that the run itself contradicted; an unpinned
//! axis makes replay refuse with a `stochastic-input` finding naming the
//! class — never silent drift.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sha2::{Digest, Sha256};
use tebako_json::Value;

use crate::audit::{self, Ledger};
use crate::error::TebakoError;
use crate::run::{plan_run, RunArgs};

/// A replay finding / refusal (spec 44 §5, spec 06 §4).
pub const EX_TEBAKO_REPLAY: i32 = tpkg::EX_TEBAKO_REPLAY;
const EX_USAGE: i32 = 64;
const EX_TEBAKO_IO: i32 = 74;

/// The report document's version key and value (spec 44 §4.2).
pub const SCHEMA_KEY: &str = "replay_report_schema";
pub const SCHEMA_VERSION: u64 = 1;

/// The recorded-run journal event names (schema replay-report.yaml).
pub const RUN_EVENT: &str = "replay-run";
pub const ARGV_EVENT: &str = "replay-argv";
pub const ENV_EVENT: &str = "replay-env";
pub const INPUT_EVENT: &str = "replay-input";
pub const READ_EVENT: &str = "replay-read";
pub const SEED_EVENT: &str = "replay-seed";
pub const SOURCE_EVENT: &str = "replay-source";
pub const OUTPUT_EVENT: &str = "replay-output";
pub const RECORD_VERSION: &str = "1";

/// Host-bound environment variables: re-supplied fresh on every run,
/// never recorded as inputs and never pinnable with `--env`/`--seed`.
pub const HOST_BOUND_ENV: &[&str] = &[
    "HOME",
    "TMPDIR",
    "PWD",
    "OLDPWD",
    "SHLVL",
    "_",
    "TEBAKO_HOME",
    "TEBAKO_JAIL_JOURNAL",
];

/// The fixed axis order of the report and the refusal findings.
pub const AXES: [&str; 3] = ["time", "entropy", "network"];

const USAGE: &str = "usage: tebako replay <run-id> [--journal <path>] [--package <path>] [--json]";

// ------------------------------------------------------------- primitives

/// Is `key` one of the host-bound environment variables?
pub fn is_host_bound_key(key: &str) -> bool {
    HOST_BOUND_ENV.contains(&key)
}

/// The run-id grammar: `[A-Za-z0-9][A-Za-z0-9._-]{0,63}`.
pub fn valid_run_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Percent-encode a journal value: safe bytes `[A-Za-z0-9._~/-]`, every
/// other byte `%XX` (uppercase). A replay value never carries a space or
/// a newline, so the spec 40 line grammar stays unambiguous.
pub fn encode_value(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~' | b'/' | b'-') {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Decode a percent-encoded journal value. A malformed escape is an error
/// naming the value — never a silent replacement character.
pub fn decode_value(s: &str) -> Result<String, String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(format!("truncated percent escape in '{s}'"));
            }
            let hex = |b: u8| -> Option<u8> {
                match b {
                    b'0'..=b'9' => Some(b - b'0'),
                    b'a'..=b'f' => Some(b - b'a' + 10),
                    b'A'..=b'F' => Some(b - b'A' + 10),
                    _ => None,
                }
            };
            let hi =
                hex(bytes[i + 1]).ok_or_else(|| format!("malformed percent escape in '{s}'"))?;
            let lo =
                hex(bytes[i + 2]).ok_or_else(|| format!("malformed percent escape in '{s}'"))?;
            out.push(hi * 16 + lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| format!("non-UTF-8 percent-decoded value in '{s}'"))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest: [u8; 32] = Sha256::digest(bytes).into();
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn hash_file(path: &Path) -> std::io::Result<(String, u64)> {
    let mut f = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut size = 0u64;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        size += n as u64;
    }
    let digest: [u8; 32] = hasher.finalize().into();
    let mut hex = String::with_capacity(64);
    for b in digest {
        let _ = write!(hex, "{b:02x}");
    }
    Ok((hex, size))
}

fn usage_error(message: impl Into<String>) -> TebakoError {
    TebakoError::new(format!("{} ({USAGE})", message.into()), EX_USAGE)
}

fn io_error(message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, EX_TEBAKO_IO)
}

fn replay_error(message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, EX_TEBAKO_REPLAY)
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn absolute_path(path: &Path, cwd: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

fn display_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

// -------------------------------------------------------------- the report

/// One pinned read-set entry (report `read_set[]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadEntry {
    pub kind: String,
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

/// One key/value pin (report `env[]` / `seeds[]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyValue {
    pub key: String,
    pub value: String,
}

/// One source axis's determinism verdict (journal `replay-source`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourcePin {
    pub axis: String,
    pub class: String,
    pub pinned: bool,
    pub epoch: Option<u64>,
    pub detail: String,
}

/// One output stream's digest (journal `replay-output stream=…`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamDigest {
    pub sha256: String,
    pub size: u64,
}

/// One stream's recorded-vs-actual comparison (report `outputs[]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputResult {
    pub stream: String,
    pub expected_sha256: String,
    pub expected_size: u64,
    pub actual_sha256: Option<String>,
    pub actual_size: Option<u64>,
    pub matched: bool,
}

/// The exit-code comparison (report `exit_code`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitResult {
    pub expected: i32,
    pub actual: Option<i32>,
    pub matched: bool,
}

/// One differing output (report `diff[]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffEntry {
    pub stream: String,
    pub expected: String,
    pub actual: String,
}

/// One named finding (report `findings[]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub code: String,
    pub source_class: Option<String>,
    pub detail: String,
}

/// The `replay_report_schema: 1` document (spec 44 §4.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayReport {
    pub run_id: String,
    pub verdict: &'static str,
    pub journal: String,
    pub package_path: String,
    pub package_sha256: String,
    pub package_size: u64,
    pub argv: Vec<String>,
    pub cwd: String,
    pub env: Vec<KeyValue>,
    pub read_set: Vec<ReadEntry>,
    pub seeds: Vec<KeyValue>,
    pub time_source: SourcePin,
    pub sources: Vec<SourcePin>,
    pub outputs: Vec<OutputResult>,
    pub exit_code: ExitResult,
    pub diff: Vec<DiffEntry>,
    pub findings: Vec<Finding>,
}

fn num_v(n: impl ToString) -> Value {
    Value::Number(n.to_string())
}

impl ReplayReport {
    /// The JSON document's value tree (key order fixed by the schema).
    pub fn to_json_value(&self) -> Value {
        let obj = |items: Vec<(&str, Value)>| -> Value {
            Value::Object(items.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
        };
        let str_v = |s: &str| Value::String(s.to_string());
        let kv_json = |rows: &[KeyValue]| {
            Value::Array(
                rows.iter()
                    .map(|r| obj(vec![("key", str_v(&r.key)), ("value", str_v(&r.value))]))
                    .collect(),
            )
        };
        let read_json = Value::Array(
            self.read_set
                .iter()
                .map(|r| {
                    obj(vec![
                        ("kind", str_v(&r.kind)),
                        ("path", str_v(&r.path)),
                        ("sha256", str_v(&r.sha256)),
                        ("size", num_v(r.size)),
                    ])
                })
                .collect(),
        );
        let source_json = |s: &SourcePin| {
            obj(vec![
                ("axis", str_v(&s.axis)),
                ("class", str_v(&s.class)),
                ("pinned", Value::Bool(s.pinned)),
                ("detail", str_v(&s.detail)),
            ])
        };
        let time_source = obj(vec![
            ("class", str_v(&self.time_source.class)),
            (
                "epoch",
                match self.time_source.epoch {
                    Some(e) => num_v(e),
                    None => Value::Null,
                },
            ),
            ("detail", str_v(&self.time_source.detail)),
        ]);
        let outputs = Value::Array(
            self.outputs
                .iter()
                .map(|o| {
                    obj(vec![
                        ("stream", str_v(&o.stream)),
                        ("expected_sha256", str_v(&o.expected_sha256)),
                        ("expected_size", num_v(o.expected_size)),
                        (
                            "actual_sha256",
                            match &o.actual_sha256 {
                                Some(s) => str_v(s),
                                None => Value::Null,
                            },
                        ),
                        (
                            "actual_size",
                            match o.actual_size {
                                Some(n) => num_v(n),
                                None => Value::Null,
                            },
                        ),
                        ("match", Value::Bool(o.matched)),
                    ])
                })
                .collect(),
        );
        let exit_code = obj(vec![
            ("expected", num_v(self.exit_code.expected)),
            (
                "actual",
                match self.exit_code.actual {
                    Some(n) => num_v(n),
                    None => Value::Null,
                },
            ),
            ("match", Value::Bool(self.exit_code.matched)),
        ]);
        let diff = Value::Array(
            self.diff
                .iter()
                .map(|d| {
                    obj(vec![
                        ("stream", str_v(&d.stream)),
                        ("expected", str_v(&d.expected)),
                        ("actual", str_v(&d.actual)),
                    ])
                })
                .collect(),
        );
        let findings = Value::Array(
            self.findings
                .iter()
                .map(|f| {
                    obj(vec![
                        ("code", str_v(&f.code)),
                        (
                            "source_class",
                            match &f.source_class {
                                Some(s) => str_v(s),
                                None => Value::Null,
                            },
                        ),
                        ("detail", str_v(&f.detail)),
                    ])
                })
                .collect(),
        );
        obj(vec![
            (SCHEMA_KEY, num_v(SCHEMA_VERSION)),
            ("run_id", str_v(&self.run_id)),
            ("verdict", str_v(self.verdict)),
            ("journal", str_v(&self.journal)),
            (
                "package",
                obj(vec![
                    ("path", str_v(&self.package_path)),
                    ("sha256", str_v(&self.package_sha256)),
                    ("size", num_v(self.package_size)),
                ]),
            ),
            (
                "argv",
                Value::Array(self.argv.iter().map(|a| str_v(a)).collect()),
            ),
            ("cwd", str_v(&self.cwd)),
            ("env", kv_json(&self.env)),
            ("read_set", read_json),
            ("seeds", kv_json(&self.seeds)),
            ("time_source", time_source),
            (
                "sources",
                Value::Array(self.sources.iter().map(source_json).collect()),
            ),
            ("outputs", outputs),
            ("exit_code", exit_code),
            ("diff", diff),
            ("findings", findings),
        ])
    }

    pub fn to_json_string(&self) -> String {
        format!("{}\n", tebako_json::to_string(&self.to_json_value()))
    }

    /// The human rendering (stdout when `--json` is absent).
    pub fn render_human(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "replay {}: {}", self.run_id, self.verdict);
        let _ = writeln!(out, "  journal: {}", self.journal);
        let _ = writeln!(
            out,
            "  package: {} sha256:{} ({} bytes)",
            self.package_path, self.package_sha256, self.package_size
        );
        let _ = writeln!(out, "  cwd: {}", self.cwd);
        let _ = writeln!(out, "  read-set ({}):", self.read_set.len());
        for r in &self.read_set {
            let _ = writeln!(
                out,
                "    {} {} sha256:{} ({} bytes)",
                r.kind, r.path, r.sha256, r.size
            );
        }
        if self.seeds.is_empty() {
            let _ = writeln!(out, "  seeds (0): (none)");
        } else {
            let joined = self
                .seeds
                .iter()
                .map(|s| format!("{}={}", s.key, s.value))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(out, "  seeds ({}): {}", self.seeds.len(), joined);
        }
        let epoch = self
            .time_source
            .epoch
            .map(|e| e.to_string())
            .unwrap_or_else(|| "-".to_string());
        let _ = writeln!(
            out,
            "  time-source: class={} epoch={} — {}",
            self.time_source.class, epoch, self.time_source.detail
        );
        let _ = writeln!(out, "  sources:");
        for s in &self.sources {
            let _ = writeln!(
                out,
                "    {}: class={} {} — {}",
                s.axis,
                s.class,
                if s.pinned { "pinned" } else { "UNPINNED" },
                s.detail
            );
        }
        let _ = writeln!(out, "  outputs:");
        for o in &self.outputs {
            let actual = match (&o.actual_sha256, o.actual_size) {
                (Some(sha), Some(size)) => format!("sha256:{sha} ({size} bytes)"),
                _ => "not-run".to_string(),
            };
            let _ = writeln!(
                out,
                "    {}: expected sha256:{} ({} bytes) actual {} — {}",
                o.stream,
                o.expected_sha256,
                o.expected_size,
                actual,
                if o.matched { "match" } else { "DIFF" }
            );
        }
        let expected_exit = format!("exit {}", self.exit_code.expected);
        let actual_exit = match self.exit_code.actual {
            Some(c) => format!("exit {c}"),
            None => "not-run".to_string(),
        };
        let _ = writeln!(
            out,
            "  exit-code: expected {} actual {} — {}",
            expected_exit,
            actual_exit,
            if self.exit_code.matched {
                "match"
            } else {
                "DIFF"
            }
        );
        if !self.diff.is_empty() {
            let _ = writeln!(out, "  diff ({}):", self.diff.len());
            for d in &self.diff {
                let _ = writeln!(
                    out,
                    "    {}: expected {} != actual {}",
                    d.stream, d.expected, d.actual
                );
            }
        }
        if !self.findings.is_empty() {
            let _ = writeln!(out, "  findings ({}):", self.findings.len());
            for f in &self.findings {
                match &f.source_class {
                    Some(class) => {
                        let _ = writeln!(out, "    {} [{}]: {}", f.code, class, f.detail);
                    }
                    None => {
                        let _ = writeln!(out, "    {}: {}", f.code, f.detail);
                    }
                }
            }
        }
        out
    }
}

// ------------------------------------------------------- recorded records

#[derive(Debug, Clone)]
struct RecordedRun {
    run_id: String,
    package_path: String,
    package_sha256: String,
    package_size: u64,
    cwd: String,
    argv: Vec<String>,
    env: BTreeMap<String, String>,
    artifact: Option<ReadEntry>,
    inputs: Vec<ReadEntry>,
    reads: Vec<ReadEntry>,
    seeds: BTreeMap<String, String>,
    sources: BTreeMap<String, SourcePin>,
    stdout: Option<StreamDigest>,
    stderr: Option<StreamDigest>,
    exit_code: Option<i32>,
}

fn record_field<'a>(r: &'a audit::Record, key: &str, run_id: &str) -> Result<&'a str, TebakoError> {
    r.fields.get(key).map(String::as_str).ok_or_else(|| {
        replay_error(format!(
            "malformed replay record for run '{run_id}' at journal line {}: '{key}' is missing from event={}",
            r.line, r.event
        ))
    })
}

fn record_decoded(r: &audit::Record, key: &str, run_id: &str) -> Result<String, TebakoError> {
    let raw = record_field(r, key, run_id)?;
    decode_value(raw).map_err(|e| {
        replay_error(format!(
            "malformed replay record for run '{run_id}' at journal line {}: {e}",
            r.line
        ))
    })
}

fn record_u64(r: &audit::Record, key: &str, run_id: &str) -> Result<u64, TebakoError> {
    let raw = record_field(r, key, run_id)?;
    raw.parse::<u64>().map_err(|_| {
        replay_error(format!(
            "malformed replay record for run '{run_id}' at journal line {}: '{key}={raw}' is not a byte count",
            r.line
        ))
    })
}

fn parse_bool(raw: &str) -> Option<bool> {
    match raw {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// Validate one source record's class/pinned pair against the schema's
/// vocabulary (spec 44 §3).
fn validate_source(
    axis: &str,
    class: &str,
    pinned: bool,
    epoch: Option<u64>,
    detail: String,
) -> Result<SourcePin, String> {
    let expected = match axis {
        "time" => match class {
            "none" | "frozen" => Some(true),
            "wall" => Some(false),
            other => return Err(format!("unknown time class '{other}'")),
        },
        "entropy" => match class {
            "none" | "seeded" => Some(true),
            "host" => Some(false),
            other => return Err(format!("unknown entropy class '{other}'")),
        },
        "network" => match class {
            "none" => Some(true),
            "unrestricted" => Some(false),
            other => return Err(format!("unknown network class '{other}'")),
        },
        other => return Err(format!("unknown source axis '{other}'")),
    };
    if expected != Some(pinned) {
        return Err(format!(
            "axis={axis} class={class} disagrees with pinned={pinned}"
        ));
    }
    if class == "frozen" && epoch.is_none() {
        return Err("axis=time class=frozen carries no epoch".to_string());
    }
    if class != "frozen" && epoch.is_some() {
        return Err(format!("axis={axis} class={class} carries an epoch"));
    }
    Ok(SourcePin {
        axis: axis.to_string(),
        class: class.to_string(),
        pinned,
        epoch,
        detail,
    })
}

fn find_run(ledger: &Ledger, run_id: &str, journal: &Path) -> Result<RecordedRun, TebakoError> {
    let mut rec = RecordedRun {
        run_id: run_id.to_string(),
        package_path: String::new(),
        package_sha256: String::new(),
        package_size: 0,
        cwd: String::new(),
        argv: Vec::new(),
        env: BTreeMap::new(),
        artifact: None,
        inputs: Vec::new(),
        reads: Vec::new(),
        seeds: BTreeMap::new(),
        sources: BTreeMap::new(),
        stdout: None,
        stderr: None,
        exit_code: None,
    };
    let mut header_seen = false;
    let mut argv: BTreeMap<usize, String> = BTreeMap::new();
    let mut header_line = 0usize;
    for r in &ledger.records {
        if r.fields.get("run").map(String::as_str) != Some(run_id) {
            continue;
        }
        match r.event.as_str() {
            RUN_EVENT => {
                if header_seen {
                    return Err(replay_error(format!(
                        "run '{run_id}' has more than one replay-run header in {} (lines {header_line} and {})",
                        journal.display(),
                        r.line
                    )));
                }
                header_seen = true;
                header_line = r.line;
                let v = record_field(r, "v", run_id)?;
                if v != RECORD_VERSION {
                    return Err(replay_error(format!(
                        "recorded run '{run_id}' declares replay record v={v}; this tebako reads v={RECORD_VERSION}"
                    )));
                }
                rec.package_path = record_decoded(r, "package", run_id)?;
                rec.package_sha256 = record_field(r, "sha256", run_id)?.to_string();
                rec.package_size = record_u64(r, "size", run_id)?;
                rec.cwd = record_decoded(r, "cwd", run_id)?;
            }
            ARGV_EVENT => {
                let idx = record_u64(r, "i", run_id)? as usize;
                let value = record_decoded(r, "value", run_id)?;
                argv.insert(idx, value);
            }
            ENV_EVENT => {
                let key = record_decoded(r, "key", run_id)?;
                let value = record_decoded(r, "value", run_id)?;
                rec.env.insert(key, value);
            }
            INPUT_EVENT => {
                let kind = record_field(r, "kind", run_id)?;
                let entry = ReadEntry {
                    kind: kind.to_string(),
                    path: record_decoded(r, "path", run_id)?,
                    sha256: record_field(r, "sha256", run_id)?.to_string(),
                    size: record_u64(r, "size", run_id)?,
                };
                match kind {
                    "artifact" => rec.artifact = Some(entry),
                    "input" => rec.inputs.push(entry),
                    other => {
                        return Err(replay_error(format!(
                            "malformed replay record for run '{run_id}' at journal line {}: unknown replay-input kind '{other}'",
                            r.line
                        )))
                    }
                }
            }
            READ_EVENT => rec.reads.push(ReadEntry {
                kind: "read".to_string(),
                path: record_decoded(r, "path", run_id)?,
                sha256: record_field(r, "sha256", run_id)?.to_string(),
                size: record_u64(r, "size", run_id)?,
            }),
            SEED_EVENT => {
                let key = record_decoded(r, "key", run_id)?;
                let value = record_decoded(r, "value", run_id)?;
                rec.seeds.insert(key, value);
            }
            SOURCE_EVENT => {
                let axis = record_field(r, "axis", run_id)?.to_string();
                let class = record_field(r, "class", run_id)?.to_string();
                let pinned = parse_bool(record_field(r, "pinned", run_id)?).ok_or_else(|| {
                    replay_error(format!(
                        "malformed replay record for run '{run_id}' at journal line {}: pinned must be true|false",
                        r.line
                    ))
                })?;
                let epoch = match r.fields.get("epoch").map(String::as_str) {
                    Some("-") | None => None,
                    Some(raw) => Some(raw.parse::<u64>().map_err(|_| {
                        replay_error(format!(
                            "malformed replay record for run '{run_id}' at journal line {}: epoch='{raw}' is not unix seconds",
                            r.line
                        ))
                    })?),
                };
                let detail = record_decoded(r, "detail", run_id)?;
                let pin = validate_source(&axis, &class, pinned, epoch, detail).map_err(|e| {
                    replay_error(format!(
                        "malformed replay record for run '{run_id}' at journal line {}: {e}",
                        r.line
                    ))
                })?;
                rec.sources.insert(axis, pin);
            }
            OUTPUT_EVENT => {
                if let Some(stream) = r.fields.get("stream").map(String::as_str) {
                    let digest = StreamDigest {
                        sha256: record_field(r, "sha256", run_id)?.to_string(),
                        size: record_u64(r, "size", run_id)?,
                    };
                    match stream {
                        "stdout" => rec.stdout = Some(digest),
                        "stderr" => rec.stderr = Some(digest),
                        other => {
                            return Err(replay_error(format!(
                                "malformed replay record for run '{run_id}' at journal line {}: unknown output stream '{other}'",
                                r.line
                            )))
                        }
                    }
                } else if r.fields.get("kind").map(String::as_str) == Some("exit") {
                    let raw = record_field(r, "code", run_id)?;
                    rec.exit_code = Some(raw.parse::<i32>().map_err(|_| {
                        replay_error(format!(
                            "malformed replay record for run '{run_id}' at journal line {}: code='{raw}' is not an exit code",
                            r.line
                        ))
                    })?);
                } else {
                    return Err(replay_error(format!(
                        "malformed replay record for run '{run_id}' at journal line {}: replay-output needs stream=stdout|stderr or kind=exit",
                        r.line
                    )));
                }
            }
            _ => {}
        }
    }
    if !header_seen {
        return Err(replay_error(format!(
            "no recorded run '{run_id}' in {} — list recorded runs with `tebako audit --event {RUN_EVENT} --json`",
            journal.display()
        )));
    }
    // Contiguous argv indices 0..n.
    let count = argv.len();
    let mut args = Vec::with_capacity(count);
    for i in 0..count {
        let Some(v) = argv.remove(&i) else {
            return Err(replay_error(format!(
                "recorded run '{run_id}' has a gap in its argv records: missing index {i}"
            )));
        };
        args.push(v);
    }
    if !argv.is_empty() {
        return Err(replay_error(format!(
            "recorded run '{run_id}' has non-contiguous argv indices"
        )));
    }
    rec.argv = args;

    let mut missing = Vec::new();
    for axis in AXES {
        if !rec.sources.contains_key(axis) {
            missing.push(format!("replay-source axis={axis}"));
        }
    }
    if rec.stdout.is_none() {
        missing.push("replay-output stream=stdout".to_string());
    }
    if rec.stderr.is_none() {
        missing.push("replay-output stream=stderr".to_string());
    }
    if rec.exit_code.is_none() {
        missing.push("replay-output kind=exit".to_string());
    }
    if !missing.is_empty() {
        return Err(replay_error(format!(
            "recorded run '{run_id}' in {} is incomplete: missing {} — the recording process did not finish its post-run records",
            journal.display(),
            missing.join(", ")
        )));
    }
    Ok(rec)
}

// ------------------------------------------------------------- the sources

/// Derive the three source classes from the record flags (spec 44 §3).
pub fn derive_sources(parsed: &RunArgs, seeds: &BTreeMap<String, String>) -> Vec<SourcePin> {
    let time = if let Some(epoch) = parsed.pin_time {
        SourcePin {
            axis: "time".to_string(),
            class: "frozen".to_string(),
            pinned: true,
            epoch: Some(epoch),
            detail: format!(
                "SOURCE_DATE_EPOCH={epoch} pinned (TZ=UTC); wall-clock syscalls are not intercepted"
            ),
        }
    } else if parsed.clock_free || parsed.hermetic {
        SourcePin {
            axis: "time".to_string(),
            class: "none".to_string(),
            pinned: true,
            epoch: None,
            detail: "declared clock-free (payload reads no clock)".to_string(),
        }
    } else {
        SourcePin {
            axis: "time".to_string(),
            class: "wall".to_string(),
            pinned: false,
            epoch: None,
            detail: "wall clock is not pinnable — pass --pin-time or --clock-free (or --hermetic) to declare the time source".to_string(),
        }
    };
    let entropy = if !seeds.is_empty() {
        SourcePin {
            axis: "entropy".to_string(),
            class: "seeded".to_string(),
            pinned: true,
            epoch: None,
            detail: format!(
                "seed pins: {}",
                seeds.keys().cloned().collect::<Vec<_>>().join(", ")
            ),
        }
    } else if parsed.entropy_free || parsed.hermetic {
        SourcePin {
            axis: "entropy".to_string(),
            class: "none".to_string(),
            pinned: true,
            epoch: None,
            detail: "declared entropy-free (payload reads no host entropy)".to_string(),
        }
    } else {
        SourcePin {
            axis: "entropy".to_string(),
            class: "host".to_string(),
            pinned: false,
            epoch: None,
            detail: "host entropy is not pinnable — pass --seed or --entropy-free (or --hermetic) to declare the entropy source".to_string(),
        }
    };
    let network = if parsed.network_free || parsed.hermetic {
        SourcePin {
            axis: "network".to_string(),
            class: "none".to_string(),
            pinned: true,
            epoch: None,
            detail: "declared network-free (payload performs no network I/O)".to_string(),
        }
    } else {
        SourcePin {
            axis: "network".to_string(),
            class: "unrestricted".to_string(),
            pinned: false,
            epoch: None,
            detail: "network is not pinnable — pass --network-free (or --hermetic) to declare the network source".to_string(),
        }
    };
    vec![time, entropy, network]
}

fn source_map(sources: Vec<SourcePin>) -> BTreeMap<String, SourcePin> {
    sources.into_iter().map(|s| (s.axis.clone(), s)).collect()
}

// ------------------------------------------------------------- observation

#[derive(Debug, Default)]
struct Observations {
    network: Option<String>,
    entropy: Option<String>,
    reads: Vec<ReadEntry>,
}

const ENTROPY_PATHS: [&str; 3] = [
    "/dev/urandom",
    "/dev/random",
    "/proc/sys/kernel/random/uuid",
];

const NETWORK_EVENTS: [&str; 18] = [
    "fetch",
    "delta-fetch",
    "runtime-fetch-verified",
    "runtime-index-verified",
    "bundle-fetch-verified",
    "bundle-fetch-unverified",
    "key-retrieval",
    "key-retrieval-failed",
    "payload-installed",
    "mirror-materialized",
    "payload-mirror-served",
    "bundle-staged",
    "bundle-runtime-warm",
    "unsigned-runtime-fetch",
    "runtime-source-registry",
    "runtime-source-registry-error",
    "runtime-source-shadow",
    "network-config",
];

fn is_network_event(event: &str) -> bool {
    NETWORK_EVENTS.contains(&event)
}

fn is_entropy_path(path: &str) -> bool {
    ENTROPY_PATHS.contains(&path)
}

fn is_excluded_read(path: &Path, home: Option<&Path>, journal: &Path) -> bool {
    if path == journal {
        return true;
    }
    if let Some(home) = home {
        if path.starts_with(home) {
            return true;
        }
    }
    false
}

/// Inspect the journal bytes appended while the recorded child ran: network
/// activity and entropy reads override a declared source class (the honesty
/// law, spec 44 §3); digestable host reads join the read-set.
fn observe_slice(bytes: &[u8], home: Option<&Path>, journal: &Path) -> Observations {
    let mut obs = Observations::default();
    if bytes.is_empty() {
        return obs;
    }
    let ledger = Ledger::parse(bytes);
    let mut reads: BTreeMap<String, ReadEntry> = BTreeMap::new();
    for r in &ledger.records {
        if r.event.starts_with("replay-") {
            continue;
        }
        if is_network_event(&r.event) {
            obs.network
                .get_or_insert_with(|| format!("event={}", r.event));
            continue;
        }
        if matches!(r.event.as_str(), "jail-allow" | "jail-deny" | "vfs-deny") {
            let op = r.fields.get("op").map(String::as_str).unwrap_or("");
            if let Some(peer) = r.fields.get("peer").filter(|_| obs.network.is_none()) {
                obs.network = Some(format!("event={} peer={peer}", r.event));
            }
            if op == "connect" && obs.network.is_none() {
                obs.network = Some(format!("event={} op=connect", r.event));
            }
            if op != "read" {
                continue;
            }
            let Some(path) = r.fields.get("path") else {
                continue;
            };
            if is_entropy_path(path) {
                obs.entropy.get_or_insert_with(|| path.clone());
                continue;
            }
            let p = Path::new(path);
            if !p.is_absolute() || is_excluded_read(p, home, journal) {
                continue;
            }
            let Ok(meta) = std::fs::metadata(p) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let Ok((sha, size)) = hash_file(p) else {
                continue;
            };
            reads.entry(path.clone()).or_insert(ReadEntry {
                kind: "read".to_string(),
                path: path.clone(),
                sha256: sha,
                size,
            });
        }
    }
    obs.reads = reads.into_values().collect();
    obs
}

// -------------------------------------------------------- environment build

fn host_env(cwd: &Path, journal: &Path) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            env.insert("HOME".to_string(), home);
        }
    }
    if let Ok(tmp) = std::env::var("TMPDIR") {
        if !tmp.is_empty() {
            env.insert("TMPDIR".to_string(), tmp);
        }
    }
    env.insert("PWD".to_string(), display_path(cwd));
    if let Some(home) = tfs::journal::tebako_home_dir() {
        env.insert("TEBAKO_HOME".to_string(), display_path(&home));
    }
    env.insert("TEBAKO_JAIL_JOURNAL".to_string(), display_path(journal));
    env
}

fn assemble_env(
    host: &BTreeMap<String, String>,
    env_pins: &BTreeMap<String, String>,
    seeds: &BTreeMap<String, String>,
    time: &SourcePin,
) -> BTreeMap<String, String> {
    let mut env = host.clone();
    for (k, v) in env_pins {
        env.insert(k.clone(), v.clone());
    }
    for (k, v) in seeds {
        env.insert(k.clone(), v.clone());
    }
    if time.class == "frozen" {
        if let Some(epoch) = time.epoch {
            env.insert("SOURCE_DATE_EPOCH".to_string(), epoch.to_string());
            env.insert("TZ".to_string(), "UTC".to_string());
        }
    }
    env
}

// ------------------------------------------------------------ child capture

struct Captured {
    sha256: String,
    size: u64,
}

fn stream_hash<R: Read>(mut r: R, echo: bool, to_stderr: bool) -> std::io::Result<Captured> {
    let mut hasher = Sha256::new();
    let mut size = 0u64;
    let mut buf = [0u8; 8192];
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        size += n as u64;
        if echo {
            if to_stderr {
                stderr.write_all(&buf[..n])?;
                stderr.flush()?;
            } else {
                stdout.write_all(&buf[..n])?;
                stdout.flush()?;
            }
        }
    }
    let digest: [u8; 32] = hasher.finalize().into();
    let mut hex = String::with_capacity(64);
    for b in digest {
        let _ = write!(hex, "{b:02x}");
    }
    Ok(Captured { sha256: hex, size })
}

fn exit_code(status: std::process::ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        code
    } else {
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            128 + status.signal().unwrap_or(1)
        }
        #[cfg(not(unix))]
        {
            1
        }
    }
}

fn spawn_captured(
    program: &Path,
    args: &[String],
    env: &BTreeMap<String, String>,
    cwd: &Path,
    echo: bool,
) -> Result<(Captured, Captured, i32), TebakoError> {
    let mut cmd = Command::new(program);
    cmd.args(args).env_clear();
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| {
        io_error(format!(
            "cannot execute the package {}: {e}",
            program.display()
        ))
    })?;
    let out_pipe = child
        .stdout
        .take()
        .ok_or_else(|| io_error("the recorded process has no stdout pipe"))?;
    let err_pipe = child
        .stderr
        .take()
        .ok_or_else(|| io_error("the recorded process has no stderr pipe"))?;
    let out_thread = std::thread::spawn(move || stream_hash(out_pipe, echo, false));
    let err_thread = std::thread::spawn(move || stream_hash(err_pipe, echo, true));
    let status = child.wait().map_err(|e| {
        io_error(format!(
            "cannot wait for the package {}: {e}",
            program.display()
        ))
    })?;
    let out = out_thread
        .join()
        .map_err(|_| io_error("the stdout reader panicked"))?
        .map_err(|e| io_error(format!("cannot read the package's stdout: {e}")))?;
    let err = err_thread
        .join()
        .map_err(|_| io_error("the stderr reader panicked"))?
        .map_err(|e| io_error(format!("cannot read the package's stderr: {e}")))?;
    Ok((out, err, exit_code(status)))
}

// -------------------------------------------------------------- journal I/O

fn resolve_journal(explicit: Option<&Path>) -> Result<PathBuf, TebakoError> {
    if let Some(path) = explicit {
        return Ok(path.to_path_buf());
    }
    tfs::journal::journal_file().ok_or_else(|| {
        io_error(
            "no tebako home resolves, so there is no audit journal to read or write (set TEBAKO_HOME or TEBAKO_JAIL_JOURNAL)",
        )
    })
}

fn append_journal(path: &Path, bodies: &[String]) -> Result<(), TebakoError> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| io_error(format!("cannot create {}: {e}", dir.display())))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| {
            io_error(format!(
                "cannot open the audit journal {}: {e}",
                path.display()
            ))
        })?;
    let mut buf = String::new();
    for body in bodies {
        let _ = writeln!(buf, "{} {}", unix_now(), body);
    }
    file.write_all(buf.as_bytes()).map_err(|e| {
        io_error(format!(
            "cannot write the audit journal {}: {e}",
            path.display()
        ))
    })
}

// ------------------------------------------------------------ record a run

#[allow(clippy::too_many_arguments)]
fn pre_lines(
    run_id: &str,
    package: &Path,
    package_sha256: &str,
    package_size: u64,
    cwd: &Path,
    argv: &[String],
    env: &BTreeMap<String, String>,
    inputs: &[ReadEntry],
    seeds: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(format!(
        "event={RUN_EVENT} run={run_id} v={RECORD_VERSION} package={} sha256={package_sha256} size={package_size} cwd={}",
        encode_value(&display_path(package)),
        encode_value(&display_path(cwd))
    ));
    for (i, arg) in argv.iter().enumerate() {
        lines.push(format!(
            "event={ARGV_EVENT} run={run_id} i={i} value={}",
            encode_value(arg)
        ));
    }
    for (k, v) in env {
        lines.push(format!(
            "event={ENV_EVENT} run={run_id} key={} value={}",
            encode_value(k),
            encode_value(v)
        ));
    }
    lines.push(format!(
        "event={INPUT_EVENT} run={run_id} kind=artifact path={} sha256={package_sha256} size={package_size}",
        encode_value(&display_path(package))
    ));
    for input in inputs {
        lines.push(format!(
            "event={INPUT_EVENT} run={run_id} kind=input path={} sha256={} size={}",
            encode_value(&input.path),
            input.sha256,
            input.size
        ));
    }
    for (k, v) in seeds {
        lines.push(format!(
            "event={SEED_EVENT} run={run_id} key={} value={}",
            encode_value(k),
            encode_value(v)
        ));
    }
    lines
}

fn source_line(run_id: &str, source: &SourcePin) -> String {
    let epoch = match source.epoch {
        Some(e) if source.axis == "time" => format!(" epoch={e}"),
        _ => String::new(),
    };
    format!(
        "event={SOURCE_EVENT} run={run_id} axis={} class={} pinned={}{} detail={}",
        source.axis,
        source.class,
        if source.pinned { "true" } else { "false" },
        epoch,
        encode_value(&source.detail)
    )
}

/// `tebako run --record <run-id> ...` — execute the package hermetically,
/// stream its output, and append the recorded-run events to the journal.
/// Returns the child's exit code (the command's exit code).
pub fn record_run(parsed: &RunArgs, run_id: &str) -> Result<i32, TebakoError> {
    if !valid_run_id(run_id) {
        return Err(usage_error(format!(
            "run id '{run_id}' is malformed — the grammar is [A-Za-z0-9][A-Za-z0-9._-]{{0,63}}"
        )));
    }
    let plan = plan_run(parsed)?;
    let journal = resolve_journal(None)?;

    let already_recorded = std::fs::read(&journal)
        .map(|bytes| {
            Ledger::parse(&bytes).records.iter().any(|r| {
                r.event == RUN_EVENT && r.fields.get("run").map(String::as_str) == Some(run_id)
            })
        })
        .unwrap_or(false);
    if already_recorded {
        return Err(replay_error(format!(
            "run id '{run_id}' is already recorded in {} — pick a new id (one id, one record)",
            journal.display()
        )));
    }

    let cwd = std::env::current_dir()
        .map_err(|e| io_error(format!("cannot read the working directory: {e}")))?;
    let package = absolute_path(&plan.program, &cwd);
    let (package_sha256, package_size) = hash_file(&package).map_err(|e| {
        io_error(format!(
            "cannot read the package {}: {e}",
            package.display()
        ))
    })?;

    let mut inputs = Vec::new();
    for raw in &parsed.inputs {
        let path = absolute_path(Path::new(raw), &cwd);
        let (sha256, size) = hash_file(&path)
            .map_err(|e| io_error(format!("cannot read --input {}: {e}", path.display())))?;
        inputs.push(ReadEntry {
            kind: "input".to_string(),
            path: display_path(&path),
            sha256,
            size,
        });
    }
    // Deterministic read-set order: sort inputs by path.
    inputs.sort_by(|a, b| a.path.cmp(&b.path));

    let mut env_pins: BTreeMap<String, String> = BTreeMap::new();
    env_pins.insert(
        "PATH".to_string(),
        std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_string()),
    );
    for (k, v) in &plan.env {
        env_pins.insert(k.clone(), v.clone());
    }
    for (k, v) in &parsed.env_pins {
        env_pins.insert(k.clone(), v.clone());
    }
    let seeds: BTreeMap<String, String> = parsed.seeds.iter().cloned().collect();

    let mut sources = source_map(derive_sources(parsed, &seeds));
    // A network grant in the effective jail is a declared network input:
    // never paper over it, even under --hermetic/--network-free.
    let granted_network = plan
        .env
        .iter()
        .find(|(k, _)| k == "TEBAKO_JAIL")
        .and_then(|(_, spec)| tpkg::HostJail::parse_env_spec(spec).ok())
        .filter(|jail| !jail.network.is_empty());
    if let Some(jail) = granted_network {
        sources.insert(
            "network".to_string(),
            SourcePin {
                axis: "network".to_string(),
                class: "unrestricted".to_string(),
                pinned: false,
                epoch: None,
                detail: format!(
                    "effective jail grants {} network peer(s) — network is not pinnable",
                    jail.network.len()
                ),
            },
        );
    }

    let host = host_env(&cwd, &journal);
    let time = sources
        .get("time")
        .cloned()
        .ok_or_else(|| replay_error("internal: time source missing"))?;
    let child_env = assemble_env(&host, &env_pins, &seeds, &time);

    let pre = pre_lines(
        run_id,
        &package,
        &package_sha256,
        package_size,
        &cwd,
        &plan.args,
        &env_pins,
        &inputs,
        &seeds,
    );
    append_journal(&journal, &pre)?;
    let offset = std::fs::metadata(&journal).map(|m| m.len()).unwrap_or(0);

    let (out, err, code) = spawn_captured(&package, &plan.args, &child_env, &cwd, true)?;

    // Observation override: read the journal slice the child appended.
    let new_bytes = std::fs::read(&journal)
        .map(|bytes| {
            if bytes.len() as u64 >= offset {
                bytes[offset as usize..].to_vec()
            } else {
                Vec::new()
            }
        })
        .unwrap_or_default();
    let observations = observe_slice(
        &new_bytes,
        tfs::journal::tebako_home_dir().as_deref(),
        &journal,
    );

    if let Some(detail) = &observations.network {
        sources.insert(
            "network".to_string(),
            SourcePin {
                axis: "network".to_string(),
                class: "unrestricted".to_string(),
                pinned: false,
                epoch: None,
                detail: format!("observed network activity: {detail}"),
            },
        );
    }
    if let Some(path) = &observations.entropy {
        sources.insert(
            "entropy".to_string(),
            SourcePin {
                axis: "entropy".to_string(),
                class: "host".to_string(),
                pinned: false,
                epoch: None,
                detail: format!("observed host entropy read: {path}"),
            },
        );
    }

    let mut post: Vec<String> = Vec::new();
    for read in &observations.reads {
        post.push(format!(
            "event={READ_EVENT} run={run_id} path={} sha256={} size={}",
            encode_value(&read.path),
            read.sha256,
            read.size
        ));
    }
    for axis in AXES {
        let Some(source) = sources.get(axis) else {
            return Err(replay_error(format!("internal: source {axis} missing")));
        };
        post.push(source_line(run_id, source));
    }
    post.push(format!(
        "event={OUTPUT_EVENT} run={run_id} stream=stdout sha256={} size={}",
        out.sha256, out.size
    ));
    post.push(format!(
        "event={OUTPUT_EVENT} run={run_id} stream=stderr sha256={} size={}",
        err.sha256, err.size
    ));
    post.push(format!(
        "event={OUTPUT_EVENT} run={run_id} kind=exit code={code}"
    ));
    append_journal(&journal, &post)?;

    eprintln!(
        "tebako: replay: recorded run '{run_id}' in {} (stdout sha256:{} {}, stderr sha256:{} {}, exit {code})",
        journal.display(),
        out.sha256,
        out.size,
        err.sha256,
        err.size
    );
    Ok(code)
}

// ---------------------------------------------------------------- replay

#[allow(clippy::too_many_arguments)]
fn build_report(
    record: &RecordedRun,
    journal: &Path,
    package_path_used: &str,
    verdict: &'static str,
    outputs: Vec<OutputResult>,
    exit_code: ExitResult,
    diff: Vec<DiffEntry>,
    findings: Vec<Finding>,
) -> ReplayReport {
    let artifact = record.artifact.clone().unwrap_or(ReadEntry {
        kind: "artifact".to_string(),
        path: record.package_path.clone(),
        sha256: record.package_sha256.clone(),
        size: record.package_size,
    });
    let mut read_set = Vec::with_capacity(1 + record.inputs.len() + record.reads.len());
    read_set.push(artifact);
    read_set.extend(record.inputs.iter().cloned());
    read_set.extend(record.reads.iter().cloned());
    read_set.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.path.cmp(&b.path)));

    let env: Vec<KeyValue> = record
        .env
        .iter()
        .map(|(k, v)| KeyValue {
            key: k.clone(),
            value: v.clone(),
        })
        .collect();
    let seeds: Vec<KeyValue> = record
        .seeds
        .iter()
        .map(|(k, v)| KeyValue {
            key: k.clone(),
            value: v.clone(),
        })
        .collect();
    let sources: Vec<SourcePin> = AXES
        .iter()
        .filter_map(|a| record.sources.get(*a).cloned())
        .collect();
    let time_source = record
        .sources
        .get("time")
        .cloned()
        .unwrap_or_else(|| SourcePin {
            axis: "time".to_string(),
            class: "wall".to_string(),
            pinned: false,
            epoch: None,
            detail: String::new(),
        });
    ReplayReport {
        run_id: record.run_id.clone(),
        verdict,
        journal: display_path(journal),
        package_path: package_path_used.to_string(),
        package_sha256: record.package_sha256.clone(),
        package_size: record.package_size,
        argv: record.argv.clone(),
        cwd: record.cwd.clone(),
        env,
        read_set,
        seeds,
        time_source,
        sources,
        outputs,
        exit_code,
        diff,
        findings,
    }
}

fn unexecuted_outputs(record: &RecordedRun) -> Vec<OutputResult> {
    [
        (
            "stdout",
            record.stdout.clone().unwrap_or(StreamDigest {
                sha256: String::new(),
                size: 0,
            }),
        ),
        (
            "stderr",
            record.stderr.clone().unwrap_or(StreamDigest {
                sha256: String::new(),
                size: 0,
            }),
        ),
    ]
    .into_iter()
    .map(|(stream, pin)| OutputResult {
        stream: stream.to_string(),
        expected_sha256: pin.sha256,
        expected_size: pin.size,
        actual_sha256: None,
        actual_size: None,
        matched: false,
    })
    .collect()
}

/// `tebako replay <run-id> [--journal <path>] [--package <path>] [--json]`.
/// Returns the rendered report (JSON or human, newline-terminated) and the
/// exit code (0 replayed, 82 finding).
pub fn run(args: &[String]) -> Result<(String, i32), TebakoError> {
    let mut run_id: Option<String> = None;
    let mut journal_opt: Option<PathBuf> = None;
    let mut package_opt: Option<PathBuf> = None;
    let mut json = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (arg.as_str(), None),
        };
        let take_value = |i: &mut usize| -> Result<String, TebakoError> {
            if let Some(v) = &inline {
                return Ok(v.clone());
            }
            *i += 1;
            args.get(*i)
                .cloned()
                .ok_or_else(|| usage_error(format!("option '{flag}' requires a value")))
        };
        match flag {
            "--journal" => journal_opt = Some(PathBuf::from(take_value(&mut i)?)),
            "--package" => package_opt = Some(PathBuf::from(take_value(&mut i)?)),
            "--json" => {
                if inline.is_some() {
                    return Err(usage_error("option '--json' takes no value"));
                }
                json = true;
            }
            _ if flag.starts_with("--") => {
                return Err(usage_error(format!("unknown replay option '{flag}'")));
            }
            _ => {
                if run_id.is_some() {
                    return Err(usage_error(format!(
                        "replay takes one run id ('{}' is a second)",
                        args[i]
                    )));
                }
                run_id = Some(args[i].clone());
            }
        }
        i += 1;
    }
    let Some(run_id) = run_id else {
        return Err(usage_error("replay needs a run id"));
    };
    if !valid_run_id(&run_id) {
        return Err(usage_error(format!(
            "run id '{run_id}' is malformed — the grammar is [A-Za-z0-9][A-Za-z0-9._-]{{0,63}}"
        )));
    }

    let journal = resolve_journal(journal_opt.as_deref())?;
    let bytes = std::fs::read(&journal).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            io_error(format!(
                "no audit journal at {} — this host has run no tebako loads yet (set TEBAKO_HOME or TEBAKO_JAIL_JOURNAL, or pass --journal)",
                journal.display()
            ))
        } else {
            io_error(format!("cannot read the audit journal {}: {e}", journal.display()))
        }
    })?;
    let ledger = Ledger::parse(&bytes);
    let record = find_run(&ledger, &run_id, &journal)?;

    let recorded_pkg_path = record.package_path.clone();
    let package_used = package_opt
        .as_deref()
        .map(|p| {
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            display_path(&absolute_path(p, &cwd))
        })
        .unwrap_or_else(|| recorded_pkg_path.clone());

    // 1. Pre-run findings: journal damage + unpinned stochastic inputs.
    let mut findings: Vec<Finding> = Vec::new();
    if !ledger.malformed.is_empty() {
        let first = &ledger.malformed[0];
        findings.push(Finding {
            code: "journal-damaged".to_string(),
            source_class: None,
            detail: format!(
                "the audit journal {} holds {} unparseable line(s); the first is line {}: {}",
                journal.display(),
                ledger.malformed.len(),
                first.line,
                first.raw
            ),
        });
    }
    for axis in AXES {
        if let Some(source) = record.sources.get(axis).filter(|s| !s.pinned) {
            findings.push(Finding {
                code: "stochastic-input".to_string(),
                source_class: Some(axis.to_string()),
                detail: format!(
                    "source class '{}' is unpinned ({}): {}",
                    axis, source.class, source.detail
                ),
            });
        }
    }
    if !findings.is_empty() {
        let report = build_report(
            &record,
            &journal,
            &package_used,
            "refused",
            unexecuted_outputs(&record),
            ExitResult {
                expected: record.exit_code.unwrap_or(0),
                actual: None,
                matched: false,
            },
            Vec::new(),
            findings,
        );
        let rendered = if json {
            report.to_json_string()
        } else {
            report.render_human()
        };
        return Ok((rendered, EX_TEBAKO_REPLAY));
    }

    // 2. Pin checks: package artifact, read-set entries, cwd.
    let mut pin_findings: Vec<Finding> = Vec::new();
    let pkg_path = PathBuf::from(&package_used);
    if !pkg_path.is_file() {
        pin_findings.push(Finding {
            code: "artifact-missing".to_string(),
            source_class: None,
            detail: format!(
                "the recorded package is missing at {} — restore it or pass --package <path>",
                pkg_path.display()
            ),
        });
    } else {
        match hash_file(&pkg_path) {
            Ok((sha, size)) => {
                if sha != record.package_sha256 || size != record.package_size {
                    pin_findings.push(Finding {
                        code: "artifact-drift".to_string(),
                        source_class: None,
                        detail: format!(
                            "package {} drifted: expected sha256:{} ({} bytes), actual sha256:{sha} ({size} bytes)",
                            pkg_path.display(),
                            record.package_sha256,
                            record.package_size
                        ),
                    });
                }
            }
            Err(e) => pin_findings.push(Finding {
                code: "artifact-missing".to_string(),
                source_class: None,
                detail: format!("cannot read the package {}: {e}", pkg_path.display()),
            }),
        }
    }
    for entry in record.inputs.iter().chain(record.reads.iter()) {
        let path = Path::new(&entry.path);
        if !path.is_file() {
            pin_findings.push(Finding {
                code: "input-missing".to_string(),
                source_class: None,
                detail: format!(
                    "read-set {} entry is missing: {} ({}) — restore it before replaying",
                    entry.kind, entry.path, entry.sha256
                ),
            });
            continue;
        }
        match hash_file(path) {
            Ok((sha, size)) => {
                if sha != entry.sha256 || size != entry.size {
                    pin_findings.push(Finding {
                        code: "input-drift".to_string(),
                        source_class: None,
                        detail: format!(
                            "read-set {} {} drifted: expected sha256:{} ({} bytes), actual sha256:{sha} ({size} bytes)",
                            entry.kind, entry.path, entry.sha256, entry.size
                        ),
                    });
                }
            }
            Err(e) => pin_findings.push(Finding {
                code: "input-missing".to_string(),
                source_class: None,
                detail: format!("cannot read read-set {} {}: {e}", entry.kind, entry.path),
            }),
        }
    }
    let cwd = PathBuf::from(&record.cwd);
    if !cwd.is_dir() {
        pin_findings.push(Finding {
            code: "cwd-missing".to_string(),
            source_class: None,
            detail: format!(
                "the recorded working directory {} does not exist — restore it before replaying",
                cwd.display()
            ),
        });
    }
    if !pin_findings.is_empty() {
        let report = build_report(
            &record,
            &journal,
            &package_used,
            "refused",
            unexecuted_outputs(&record),
            ExitResult {
                expected: record.exit_code.unwrap_or(0),
                actual: None,
                matched: false,
            },
            Vec::new(),
            pin_findings,
        );
        let rendered = if json {
            report.to_json_string()
        } else {
            report.render_human()
        };
        return Ok((rendered, EX_TEBAKO_REPLAY));
    }

    // 3. Reconstruct the environment and execute.
    let host = host_env(&cwd, &journal);
    let time = record
        .sources
        .get("time")
        .cloned()
        .ok_or_else(|| replay_error(format!("recorded run '{run_id}' has no time source")))?;
    let child_env = assemble_env(&host, &record.env, &record.seeds, &time);
    let (out, err, code) = spawn_captured(&pkg_path, &record.argv, &child_env, &cwd, false)?;

    // 4. Compare outputs byte-for-byte (digests + sizes) and exit code.
    let mut outputs = Vec::new();
    let mut diff = Vec::new();
    let mut drift_findings = Vec::new();
    let expected_streams = [
        (
            "stdout",
            record.stdout.clone().unwrap_or(StreamDigest {
                sha256: String::new(),
                size: 0,
            }),
            &out,
        ),
        (
            "stderr",
            record.stderr.clone().unwrap_or(StreamDigest {
                sha256: String::new(),
                size: 0,
            }),
            &err,
        ),
    ];
    for (stream, expected, actual) in expected_streams {
        let matched = expected.sha256 == actual.sha256 && expected.size == actual.size;
        outputs.push(OutputResult {
            stream: stream.to_string(),
            expected_sha256: expected.sha256.clone(),
            expected_size: expected.size,
            actual_sha256: Some(actual.sha256.clone()),
            actual_size: Some(actual.size),
            matched,
        });
        if !matched {
            diff.push(DiffEntry {
                stream: stream.to_string(),
                expected: format!("sha256:{} ({} B)", expected.sha256, expected.size),
                actual: format!("sha256:{} ({} B)", actual.sha256, actual.size),
            });
            drift_findings.push(Finding {
                code: "output-drift".to_string(),
                source_class: None,
                detail: format!(
                    "{} differs: expected sha256:{} ({} bytes), actual sha256:{} ({} bytes)",
                    stream, expected.sha256, expected.size, actual.sha256, actual.size
                ),
            });
        }
    }
    let expected_exit = record.exit_code.unwrap_or(0);
    let exit_matched = code == expected_exit;
    if !exit_matched {
        diff.push(DiffEntry {
            stream: "exit".to_string(),
            expected: format!("exit {expected_exit}"),
            actual: format!("exit {code}"),
        });
        drift_findings.push(Finding {
            code: "exit-drift".to_string(),
            source_class: None,
            detail: format!("exit code differs: expected exit {expected_exit}, actual exit {code}"),
        });
    }
    let verdict = if drift_findings.is_empty() {
        "replayed"
    } else {
        "drifted"
    };
    let report = build_report(
        &record,
        &journal,
        &package_used,
        verdict,
        outputs,
        ExitResult {
            expected: expected_exit,
            actual: Some(code),
            matched: exit_matched,
        },
        diff,
        drift_findings,
    );
    let rendered = if json {
        report.to_json_string()
    } else {
        report.render_human()
    };
    let exit = if verdict == "replayed" {
        0
    } else {
        EX_TEBAKO_REPLAY
    };
    Ok((rendered, exit))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_encoding_round_trips_and_never_carries_a_space_or_newline() {
        for raw in [
            "/tmp/a b/c\nline",
            "100%",
            "a=b;c::d",
            "",
            "hello_world-1.2.3~/:PATH",
            "utf8-é-ß",
        ] {
            let encoded = encode_value(raw);
            assert!(
                !encoded.contains(' ') && !encoded.contains('\n'),
                "{encoded}"
            );
            assert_eq!(decode_value(&encoded).unwrap(), raw);
        }
        assert!(decode_value("%2").is_err());
        assert!(decode_value("%ZZ").is_err());
    }

    #[test]
    fn run_id_grammar() {
        assert!(valid_run_id("fixture-det"));
        assert!(valid_run_id("r_1.2-3"));
        assert!(valid_run_id("A"));
        assert!(!valid_run_id(""));
        assert!(!valid_run_id("-leading"));
        assert!(!valid_run_id("has space"));
        assert!(!valid_run_id("has/slash"));
        assert!(!valid_run_id(&"a".repeat(65)));
    }

    #[test]
    fn sources_derive_by_axis_and_flag() {
        let base = RunArgs {
            package: "pkg".into(),
            jail: None,
            mounts: Vec::new(),
            no_host: false,
            args: Vec::new(),
            record: Some("r1".into()),
            seeds: Vec::new(),
            env_pins: Vec::new(),
            inputs: Vec::new(),
            pin_time: None,
            clock_free: false,
            entropy_free: false,
            network_free: false,
            hermetic: false,
            airgap: false,
            receipt: false,
        };
        let derived = derive_sources(&base, &BTreeMap::new());
        let map: BTreeMap<_, _> = derived.into_iter().map(|s| (s.axis.clone(), s)).collect();
        assert_eq!(map["time"].class, "wall");
        assert!(!map["time"].pinned);
        assert_eq!(map["entropy"].class, "host");
        assert!(!map["entropy"].pinned);
        assert_eq!(map["network"].class, "unrestricted");
        assert!(!map["network"].pinned);

        let hermetic = RunArgs {
            hermetic: true,
            ..base.clone()
        };
        let map: BTreeMap<_, _> = derive_sources(&hermetic, &BTreeMap::new())
            .into_iter()
            .map(|s| (s.axis.clone(), s))
            .collect();
        assert_eq!(map["time"].class, "none");
        assert!(map["time"].pinned);
        assert_eq!(map["entropy"].class, "none");
        assert_eq!(map["network"].class, "none");

        let mut seeds = BTreeMap::new();
        seeds.insert("TEBAKO_SEED".to_string(), "abc".to_string());
        let pinned = RunArgs {
            pin_time: Some(1_767_225_600),
            hermetic: true,
            ..base.clone()
        };
        let map: BTreeMap<_, _> = derive_sources(&pinned, &seeds)
            .into_iter()
            .map(|s| (s.axis.clone(), s))
            .collect();
        assert_eq!(map["time"].class, "frozen");
        assert_eq!(map["time"].epoch, Some(1_767_225_600));
        assert_eq!(map["entropy"].class, "seeded");
        assert_eq!(map["network"].class, "none");
    }

    #[test]
    fn source_validation_rejects_a_class_pinned_mismatch() {
        assert!(validate_source("time", "wall", true, None, String::new()).is_err());
        assert!(validate_source("time", "frozen", true, None, String::new()).is_err());
        assert!(validate_source("entropy", "seeded", false, None, String::new()).is_err());
        assert!(validate_source("network", "none", true, None, String::new()).is_ok());
        assert!(validate_source("time", "wall", false, None, String::new()).is_ok());
    }

    #[test]
    fn observation_reads_journal_slice_and_overrides_declared_sources() {
        let slice = b"1 event=jail-allow path=/dev/urandom op=read source=record\n2 event=jail-allow peer=1.2.3.4:443 op=connect source=record\n";
        let obs = observe_slice(slice, None, Path::new("/tmp/journal.log"));
        assert_eq!(obs.entropy.as_deref(), Some("/dev/urandom"));
        assert!(obs.network.as_deref().unwrap().contains("peer=1.2.3.4:443"));
        let slice = b"1 event=fetch origin=https://x.test/a sha256=abc\n";
        let obs = observe_slice(slice, None, Path::new("/tmp/journal.log"));
        assert!(obs.network.as_deref().unwrap().contains("event=fetch"));
    }

    #[test]
    fn report_json_shape_is_locked() {
        let source = |axis: &str, class: &str, pinned: bool, epoch: Option<u64>| SourcePin {
            axis: axis.to_string(),
            class: class.to_string(),
            pinned,
            epoch,
            detail: "detail".to_string(),
        };
        let report = ReplayReport {
            run_id: "r1".to_string(),
            verdict: "replayed",
            journal: "/j".to_string(),
            package_path: "/p".to_string(),
            package_sha256: "a".repeat(64),
            package_size: 1,
            argv: vec!["arg".to_string()],
            cwd: "/".to_string(),
            env: vec![KeyValue {
                key: "PATH".to_string(),
                value: "/bin".to_string(),
            }],
            read_set: vec![ReadEntry {
                kind: "artifact".to_string(),
                path: "/p".to_string(),
                sha256: "a".repeat(64),
                size: 1,
            }],
            seeds: vec![KeyValue {
                key: "TEBAKO_SEED".to_string(),
                value: "s".to_string(),
            }],
            time_source: source("time", "none", true, None),
            sources: vec![
                source("time", "none", true, None),
                source("entropy", "seeded", true, None),
                source("network", "none", true, None),
            ],
            outputs: vec![OutputResult {
                stream: "stdout".to_string(),
                expected_sha256: "b".repeat(64),
                expected_size: 1,
                actual_sha256: Some("b".repeat(64)),
                actual_size: Some(1),
                matched: true,
            }],
            exit_code: ExitResult {
                expected: 0,
                actual: Some(0),
                matched: true,
            },
            diff: Vec::new(),
            findings: Vec::new(),
        };
        let json = report.to_json_string();
        let doc = tebako_json::parse(json.trim()).unwrap();
        assert_eq!(doc.find(SCHEMA_KEY).unwrap().as_u64(), Some(1));
        let keys: Vec<String> = match &doc {
            Value::Object(items) => items.iter().map(|(k, _)| k.clone()).collect(),
            _ => panic!("not an object"),
        };
        assert_eq!(
            keys,
            vec![
                "replay_report_schema",
                "run_id",
                "verdict",
                "journal",
                "package",
                "argv",
                "cwd",
                "env",
                "read_set",
                "seeds",
                "time_source",
                "sources",
                "outputs",
                "exit_code",
                "diff",
                "findings"
            ]
        );
        let human = report.render_human();
        assert!(human.contains("replay r1: replayed"), "{human}");
        assert!(human.contains("time-source: class=none"), "{human}");
    }
}
