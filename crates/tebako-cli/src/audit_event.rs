//! The structured audit event record (spec 40 §5.2, tebako#1352).
//!
//! `tebako audit --json` and `tebako audit export` project each journal
//! line into a schema-versioned JSON object (`schema_version: 1`, grammar
//! in `docs/spec/schemas/audit-event.yaml`). The journal stays the source
//! of truth: everything here is a read-only projection of the
//! `<unix seconds> event=<name> <key>=<value> …` line grammar
//! (`crates/tfs/src/journal.rs` / the bootstrap), never a second writer.
//!
//! The module also owns the two privacy rules (spec 40 §5.4):
//! environment values never enter a record, and argv/field values named
//! by the redaction policy (`TEBAKO_AUDIT_REDACT`) become `***`; and the
//! opt-in OpenTelemetry mapping (spec 40 §5.3): one OTLP/HTTP JSON span
//! per record, resource `service.name=tebako`.

use std::collections::{BTreeMap, BTreeSet};

use sha2::{Digest, Sha256};

use crate::audit::Record;

/// The structured record's schema version (spec 40 §5.2). Version 1
/// forever: extensions add keys, never retype or rename one.
pub const SCHEMA_VERSION: u64 = 1;

/// The OTLP resource service name (spec 40 §5.3).
pub const SERVICE_NAME: &str = "tebako";
/// The OTLP instrumentation scope name.
pub const SCOPE_NAME: &str = "tebako.audit";

/// The redaction placeholder (spec 40 §5.4).
pub const REDACTED: &str = "***";

/// The redaction-policy environment variable (spec 40 §5.4):
/// comma-separated tokens. A token starting with `-` names an argv flag
/// (`--password`): the following argv element and a `--flag=value` suffix
/// are replaced with `***`. Any other token names a journal field key
/// whose value becomes `***` (the `argv` key replaces the whole argv
/// array with a single `***` element).
pub const REDACT_ENV: &str = "TEBAKO_AUDIT_REDACT";

/// The OTLP/HTTP traces endpoint environment variable (spec 40 §5.3).
/// Naming an endpoint is not enough to send: the export must also opt in
/// with `--send` (or an explicit `--otel-endpoint`).
pub const OTEL_ENDPOINT_ENV: &str = "TEBAKO_OTEL_ENDPOINT";

// -------------------------------------------------------------- redaction

/// The parsed redaction policy (spec 40 §5.4).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RedactionPolicy {
    /// argv flags whose values are replaced; each starts with `-`.
    pub argv_flags: Vec<String>,
    /// journal field keys whose values are replaced.
    pub fields: Vec<String>,
}

impl RedactionPolicy {
    /// Parse a policy list (comma-separated tokens, trimmed, empties
    /// ignored). Tokens starting with `-` are argv flags; all others are
    /// journal field keys.
    pub fn parse(raw: &str) -> RedactionPolicy {
        let mut policy = RedactionPolicy::default();
        for token in raw.split(',') {
            let token = token.trim();
            if token.is_empty() {
                continue;
            }
            if token.starts_with('-') {
                if !policy.argv_flags.iter().any(|f| f == token) {
                    policy.argv_flags.push(token.to_string());
                }
            } else if !policy.fields.iter().any(|f| f == token) {
                policy.fields.push(token.to_string());
            }
        }
        policy
    }

    /// The policy this process runs with (`TEBAKO_AUDIT_REDACT`).
    pub fn from_env() -> RedactionPolicy {
        match std::env::var(REDACT_ENV) {
            Ok(raw) => RedactionPolicy::parse(&raw),
            Err(_) => RedactionPolicy::default(),
        }
    }

    fn redacts_field(&self, key: &str) -> bool {
        self.fields.iter().any(|f| f == key)
    }
}

/// Environment values never enter a record (spec 40 §5.4). The journal
/// writers have no environment map; `replay-env` is the one event that
/// carries an env KEY=value pair, so its `value` is dropped here.
fn is_env_value_field(journal_event: &str, key: &str) -> bool {
    key == "env"
        || key == "environment"
        || key.starts_with("env_")
        || key.starts_with("env.")
        || (journal_event == "replay-env" && key == "value")
}

// ---------------------------------------------------------------- record

/// One structured audit event (spec 40 §5.2). Every field is always
/// present in the JSON object; unavailable scalars are `null` and
/// unavailable lists are `[]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventRecord {
    pub schema_version: u64,
    /// UTC RFC 3339 (`YYYY-MM-DDTHH:MM:SSZ`).
    pub timestamp: String,
    pub unix: u64,
    /// The canonical event class (`dispatch`, `start`, `exit`, `denial`,
    /// `resource-kill`, `fetch`, `verify`, `trust`, `install`, `mount`,
    /// `policy`, `publish`, `replay`, `other`).
    pub event: String,
    /// The raw `event=` token from the journal line.
    pub journal_event: String,
    /// Stable content id: SHA-256 hex of the journal line's exact bytes
    /// (newline excluded).
    pub journal_id: String,
    /// The journal line's 1-based line number.
    pub journal_line: usize,
    pub actor: Actor,
    pub parent: Parent,
    pub tool: Tool,
    pub runtime: Runtime,
    pub argv: Vec<String>,
    pub policy: Policy,
    pub mounts: Vec<String>,
    pub exit: Exit,
    pub duration_ms: Option<u64>,
    pub signature: Signature,
    /// The unconsumed journal fields (`k=v`), sorted by key and redacted.
    pub detail: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Actor {
    pub name: Option<String>,
    pub pid: Option<u64>,
    pub uid: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parent {
    pub name: Option<String>,
    pub pid: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tool {
    pub name: Option<String>,
    pub version: Option<String>,
    pub digest: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Runtime {
    pub engine: Option<String>,
    pub version: Option<String>,
    pub digest: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Policy {
    pub jail: Option<String>,
    pub resources: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Exit {
    pub code: Option<i64>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    /// `signed` | `unsigned` | `unverified` | `invalid` | `unknown`.
    pub state: String,
    pub signer: Option<String>,
}

/// The canonical event class for a raw journal event (spec 40 §5.2's
/// table). Unknown events are `other` — forward compatibility is the
/// point of a ledger.
pub fn event_class(journal_event: &str, fields: &BTreeMap<String, String>) -> &'static str {
    match journal_event {
        "dispatch"
        | "spawn-shim-note"
        | "unlocked-pick"
        | "runtime-edge-resolved"
        | "executable-edge-resolved"
        | "provider-runtime-resolved"
        | "shim-selection"
        | "shim-bare-secondary"
        | "shim-conflict-keep"
        | "shim-conflict-replace"
        | "shim-conflict-rename"
        | "shim-shadow"
        | "shim-alias-add"
        | "shim-alias-remove" => "dispatch",
        e if e.starts_with("shim-") => "dispatch",
        "mcp-call" => "dispatch",
        "agent-revoke" | "agent-restore" | "agent-halt" | "agent-resume" => "policy",
        "start" | "exec" | "launch" => "start",
        "run-receipt" => "run",
        "exit" | "run-exit" => "exit",
        "jail-deny" | "vfs-deny" | "quota-exceeded" => "denial",
        "jail-resource" => {
            if fields.get("op").map(String::as_str) == Some("kill") {
                "resource-kill"
            } else {
                "policy"
            }
        }
        "composition" | "overlay" | "decrypt" | "lazy-seed" | "slice-augment" | "slice-overlap"
        | "slice-skip" | "visibility" | "layout-grant" => "mount",
        "fetch"
        | "delta-fetch"
        | "mirror-materialized"
        | "payload-mirror-served"
        | "bundle-staged"
        | "runtime-warm"
        | "lazy-fallback" => "fetch",
        "runtime-fetch-verified"
        | "runtime-index-verified"
        | "bundle-fetch-verified"
        | "bundle-fetch-unverified"
        | "payload-signature-trusted"
        | "legacy-unsigned-accepted"
        | "unsigned-runtime-fetch"
        | "v2-trusted"
        | "v2-trusted-root"
        | "v2-trusted-forwarded"
        | "v2-unverified-accepted"
        | "v2-slots-verified"
        | "v2-slots-cache-hit" => "verify",
        e if e.starts_with("pqc-") => "verify",
        "key-retrieval"
        | "key-retrieval-failed"
        | "trusted-key-removed"
        | "trust-ca-added"
        | "trust-ca-removed"
        | "bundle-trusted-root"
        | "bundle-trusted-forwarded"
        | "trust-bridge-java-gap" => "trust",
        "bundle-installed"
        | "bundle-upgrade"
        | "bundle-rollback"
        | "medium-produced"
        | "medium-accepted"
        | "advisory-applied"
        | "payload-installed"
        | "payload-uninstalled"
        | "runtime-own-install"
        | "runtime-own-shim"
        | "profile-applied"
        | "origin-rebind"
        | "registry-row-retired"
        | "registry-key-pinned"
        | "yank-refused"
        | "yank-skip"
        | "yank-bypass"
        | "yank-installed-warning"
        | "stale-registry-serve"
        | "registry-chase"
        | "runtime-source-registry"
        | "runtime-source-registry-error"
        | "runtime-source-registry-skip"
        | "runtime-source-shadow"
        | "edge-platform-skip" => "install",
        "jail-allow"
        | "vfs-write"
        | "lib-load"
        | "network-config"
        | "press-sign-opt-out"
        | "trusted-cache-write-failed" => "policy",
        "payload-published" => "publish",
        e if e.starts_with("replay-") => "replay",
        _ => "other",
    }
}

/// Render unix seconds as UTC RFC 3339 (`YYYY-MM-DDTHH:MM:SSZ`).
pub fn rfc3339_utc(unix: u64) -> String {
    let secs = i64::try_from(unix).unwrap_or(i64::MAX);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, mo, d) = civil_from_days(days);
    let (h, mi, s) = (rem / 3_600, (rem % 3_600) / 60, rem % 60);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

/// Days since 1970-01-01 → (year, month, day), Howard Hinnant's inverse
/// of [`crate::audit::parse_time`]'s closed form.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn first_of(
    fields: &BTreeMap<String, String>,
    keys: &[&str],
    consumed: &mut BTreeSet<String>,
) -> Option<String> {
    for key in keys {
        if let Some(value) = fields.get(*key) {
            consumed.insert((*key).to_string());
            return Some(value.clone());
        }
    }
    None
}

fn parse_u64_field(
    fields: &BTreeMap<String, String>,
    key: &str,
    consumed: &mut BTreeSet<String>,
) -> Option<u64> {
    let value = fields.get(key)?;
    consumed.insert(key.to_string());
    match value.parse::<u64>() {
        Ok(n) => Some(n),
        Err(_) => {
            consumed.remove(key);
            None
        }
    }
}

/// Split the journal `argv` value into elements: a JSON array when the
/// value begins with `[` (via `tebako_json`), otherwise whitespace-split
/// tokens.
fn parse_argv(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.starts_with('[') {
        if let Ok(tebako_json::Value::Array(items)) = tebako_json::parse(trimmed) {
            if items
                .iter()
                .all(|v| matches!(v, tebako_json::Value::String(_)))
            {
                return items.into_iter().filter_map(|v| v.as_string()).collect();
            }
        }
    }
    trimmed.split_whitespace().map(str::to_string).collect()
}

/// Apply the argv redaction rules (spec 40 §5.4): a redacted flag's
/// following element becomes `***`, and a `flag=value` suffix becomes
/// `flag=***`.
fn redact_argv(argv: &[String], policy: &RedactionPolicy) -> Vec<String> {
    let mut out = Vec::with_capacity(argv.len());
    let mut redact_next = false;
    for arg in argv {
        if redact_next {
            out.push(REDACTED.to_string());
            redact_next = false;
            continue;
        }
        if policy.argv_flags.iter().any(|f| f == arg) {
            out.push(arg.clone());
            redact_next = true;
            continue;
        }
        let mut redacted = arg.clone();
        for flag in &policy.argv_flags {
            let prefix = format!("{flag}=");
            if arg.starts_with(&prefix) {
                redacted = format!("{prefix}{REDACTED}");
                break;
            }
        }
        out.push(redacted);
    }
    out
}

fn signature_of(journal_event: &str, fields: &BTreeMap<String, String>) -> Signature {
    let signer = fields
        .get("signer")
        .filter(|s| !s.is_empty() && s.as_str() != "-")
        .cloned();
    let state = if journal_event.contains("unverified") {
        "unverified"
    } else if journal_event.contains("unsigned") || journal_event.contains("legacy-unsigned") {
        "unsigned"
    } else if let Some(sig) = fields.get("signature") {
        match sig.as_str() {
            "valid" | "signed" | "trusted" => "signed",
            "invalid" => "invalid",
            "unsigned" => "unsigned",
            "unverified" => "unverified",
            _ => "unknown",
        }
    } else if signer.is_some()
        || journal_event.contains("trusted")
        || journal_event.contains("-verified")
        || journal_event == "payload-signature-trusted"
    {
        "signed"
    } else if fields.get("signer").map(String::as_str) == Some("-") {
        "unsigned"
    } else {
        "unknown"
    };
    Signature {
        state: state.to_string(),
        signer,
    }
}

impl EventRecord {
    /// Project one journal record into the structured event. `raw_bytes`
    /// are the line's exact journal bytes (the `journal_id` digest input).
    pub fn project(rec: &Record, raw_bytes: &[u8], policy: &RedactionPolicy) -> EventRecord {
        let journal_event = rec.event.clone();
        let mut fields = rec.fields.clone();
        fields.remove("event");
        let redacted_keys: Vec<String> = policy
            .fields
            .iter()
            .filter(|k| fields.contains_key(*k) && !is_env_value_field(&journal_event, k))
            .cloned()
            .collect();
        for key in redacted_keys {
            fields.insert(key, REDACTED.to_string());
        }
        // Env values never enter a record.
        fields.retain(|k, _| !is_env_value_field(&journal_event, k));

        let mut consumed: BTreeSet<String> = BTreeSet::new();
        consumed.insert("event".to_string());

        let actor = Actor {
            name: first_of(&fields, &["actor"], &mut consumed),
            pid: parse_u64_field(&fields, "pid", &mut consumed),
            uid: parse_u64_field(&fields, "uid", &mut consumed),
        };
        let parent = Parent {
            name: first_of(&fields, &["parent"], &mut consumed),
            pid: parse_u64_field(&fields, "ppid", &mut consumed),
        };
        let tool = Tool {
            name: first_of(&fields, &["name", "payload", "tool"], &mut consumed),
            version: first_of(&fields, &["version", "tool_version"], &mut consumed),
            digest: first_of(&fields, &["sha256", "digest"], &mut consumed),
        };
        let runtime = Runtime {
            engine: first_of(&fields, &["engine", "runtime_engine"], &mut consumed),
            version: first_of(&fields, &["lang_version", "runtime_version"], &mut consumed),
            digest: first_of(
                &fields,
                &["runtime_sha256", "runtime_digest", "image_sha256"],
                &mut consumed,
            ),
        };
        let argv = match first_of(&fields, &["argv", "args"], &mut consumed) {
            Some(_) if policy.redacts_field("argv") || policy.redacts_field("args") => {
                vec![REDACTED.to_string()]
            }
            Some(raw) => redact_argv(&parse_argv(&raw), policy),
            None => Vec::new(),
        };
        let mut policy_out = Policy {
            jail: first_of(
                &fields,
                &["jail", "jail_policy", "policy", "mode"],
                &mut consumed,
            ),
            resources: first_of(&fields, &["resources", "resource_policy"], &mut consumed),
        };
        if policy_out.resources.is_none() && fields.contains_key("bound") {
            let bound = fields.get("bound").cloned().unwrap_or_default();
            let value = fields
                .get("value")
                .cloned()
                .unwrap_or_else(|| "-".to_string());
            consumed.insert("bound".to_string());
            if fields.contains_key("value") {
                consumed.insert("value".to_string());
            }
            policy_out.resources = Some(format!("bound={bound} value={value}"));
        }
        let mounts = match first_of(&fields, &["mounts", "mount", "mount_point"], &mut consumed) {
            Some(raw) => raw
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect(),
            None => Vec::new(),
        };
        let mut exit = Exit::default();
        if let Some(raw) = fields.get("exit_code") {
            consumed.insert("exit_code".to_string());
            exit.code = raw.parse::<i64>().ok();
        }
        if let Some(raw) = fields.get("exit_name") {
            consumed.insert("exit_name".to_string());
            exit.name = Some(raw.clone());
        }
        if let Some(raw) = fields.get("exit") {
            consumed.insert("exit".to_string());
            match raw.parse::<i64>() {
                Ok(code) => {
                    if exit.code.is_none() {
                        exit.code = Some(code);
                    }
                }
                Err(_) => {
                    if exit.name.is_none() {
                        exit.name = Some(raw.clone());
                    }
                }
            }
        }
        let duration_ms = parse_u64_field(&fields, "duration_ms", &mut consumed)
            .or_else(|| parse_u64_field(&fields, "dur_ms", &mut consumed));
        let signature = signature_of(&journal_event, &fields);
        for key in ["signer", "signature"] {
            if fields.contains_key(key) {
                consumed.insert(key.to_string());
            }
        }

        let detail: BTreeMap<String, String> = fields
            .into_iter()
            .filter(|(k, _)| !consumed.contains(k))
            .collect();

        let mut hasher = Sha256::new();
        hasher.update(raw_bytes);
        let journal_id = hex(&hasher.finalize());

        EventRecord {
            schema_version: SCHEMA_VERSION,
            timestamp: rfc3339_utc(rec.ts),
            unix: rec.ts,
            event: event_class(&journal_event, &rec.fields).to_string(),
            journal_event,
            journal_id,
            journal_line: rec.line,
            actor,
            parent,
            tool,
            runtime,
            argv,
            policy: policy_out,
            mounts,
            exit,
            duration_ms,
            signature,
            detail,
        }
    }

    /// The JSON object form (key order is the schema's listed order).
    pub fn to_value(&self) -> tebako_json::Value {
        use tebako_json::Value;
        let opt_str = |v: &Option<String>| match v {
            Some(s) => Value::String(s.clone()),
            None => Value::Null,
        };
        let opt_num = |v: Option<u64>| match v {
            Some(n) => Value::Number(n.to_string()),
            None => Value::Null,
        };
        let list = |items: &[String]| {
            Value::Array(items.iter().map(|s| Value::String(s.clone())).collect())
        };
        Value::Object(vec![
            (
                "schema_version".to_string(),
                Value::Number(self.schema_version.to_string()),
            ),
            (
                "timestamp".to_string(),
                Value::String(self.timestamp.clone()),
            ),
            ("unix".to_string(), Value::Number(self.unix.to_string())),
            ("event".to_string(), Value::String(self.event.clone())),
            (
                "journal_event".to_string(),
                Value::String(self.journal_event.clone()),
            ),
            (
                "journal_id".to_string(),
                Value::String(self.journal_id.clone()),
            ),
            (
                "journal_line".to_string(),
                Value::Number(self.journal_line.to_string()),
            ),
            (
                "actor".to_string(),
                Value::Object(vec![
                    ("name".to_string(), opt_str(&self.actor.name)),
                    ("pid".to_string(), opt_num(self.actor.pid)),
                    ("uid".to_string(), opt_num(self.actor.uid)),
                ]),
            ),
            (
                "parent".to_string(),
                Value::Object(vec![
                    ("name".to_string(), opt_str(&self.parent.name)),
                    ("pid".to_string(), opt_num(self.parent.pid)),
                ]),
            ),
            (
                "tool".to_string(),
                Value::Object(vec![
                    ("name".to_string(), opt_str(&self.tool.name)),
                    ("version".to_string(), opt_str(&self.tool.version)),
                    ("digest".to_string(), opt_str(&self.tool.digest)),
                ]),
            ),
            (
                "runtime".to_string(),
                Value::Object(vec![
                    ("engine".to_string(), opt_str(&self.runtime.engine)),
                    ("version".to_string(), opt_str(&self.runtime.version)),
                    ("digest".to_string(), opt_str(&self.runtime.digest)),
                ]),
            ),
            ("argv".to_string(), list(&self.argv)),
            (
                "policy".to_string(),
                Value::Object(vec![
                    ("jail".to_string(), opt_str(&self.policy.jail)),
                    ("resources".to_string(), opt_str(&self.policy.resources)),
                ]),
            ),
            ("mounts".to_string(), list(&self.mounts)),
            (
                "exit".to_string(),
                Value::Object(vec![
                    (
                        "code".to_string(),
                        match self.exit.code {
                            Some(c) => Value::Number(c.to_string()),
                            None => Value::Null,
                        },
                    ),
                    ("name".to_string(), opt_str(&self.exit.name)),
                ]),
            ),
            ("duration_ms".to_string(), opt_num(self.duration_ms)),
            (
                "signature".to_string(),
                Value::Object(vec![
                    (
                        "state".to_string(),
                        Value::String(self.signature.state.clone()),
                    ),
                    ("signer".to_string(), opt_str(&self.signature.signer)),
                ]),
            ),
            (
                "detail".to_string(),
                Value::Object(
                    self.detail
                        .iter()
                        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                        .collect(),
                ),
            ),
        ])
    }

    /// One compact JSONL line, no trailing newline.
    pub fn to_json_line(&self) -> String {
        tebako_json::to_line(&self.to_value())
    }
}

// ------------------------------------------------------------------ OTLP

pub(crate) fn string_value(s: &str) -> tebako_json::Value {
    tebako_json::Value::Object(vec![(
        "stringValue".to_string(),
        tebako_json::Value::String(s.to_string()),
    )])
}

pub(crate) fn int_value(n: i64) -> tebako_json::Value {
    // OTLP/JSON encodes int64 as a decimal string (proto3 JSON mapping).
    tebako_json::Value::Object(vec![(
        "intValue".to_string(),
        tebako_json::Value::String(n.to_string()),
    )])
}

fn bool_value(b: bool) -> tebako_json::Value {
    tebako_json::Value::Object(vec![("boolValue".to_string(), tebako_json::Value::Bool(b))])
}

fn array_value(items: &[String]) -> tebako_json::Value {
    tebako_json::Value::Object(vec![(
        "arrayValue".to_string(),
        tebako_json::Value::Object(vec![(
            "values".to_string(),
            tebako_json::Value::Array(items.iter().map(|s| string_value(s)).collect()),
        )]),
    )])
}

pub(crate) fn attribute(key: &str, value: tebako_json::Value) -> tebako_json::Value {
    tebako_json::Value::Object(vec![
        (
            "key".to_string(),
            tebako_json::Value::String(key.to_string()),
        ),
        ("value".to_string(), value),
    ])
}

/// OTLP attribute helpers reused by the boot-waterfall spans (spec 25 §9).
pub(crate) fn otlp_string_attribute(key: &str, value: &str) -> tebako_json::Value {
    attribute(key, string_value(value))
}

pub(crate) fn otlp_int_attribute(key: &str, value: i64) -> tebako_json::Value {
    attribute(key, int_value(value))
}

pub(crate) fn otlp_bool_attribute(key: &str, value: bool) -> tebako_json::Value {
    attribute(key, bool_value(value))
}

fn push_str_attr(attrs: &mut Vec<tebako_json::Value>, key: &str, value: &Option<String>) {
    if let Some(v) = value {
        attrs.push(attribute(key, string_value(v)));
    }
}

fn push_num_attr(attrs: &mut Vec<tebako_json::Value>, key: &str, value: Option<u64>) {
    if let Some(n) = value {
        attrs.push(attribute(key, int_value(n as i64)));
    }
}

fn span_attributes(r: &EventRecord) -> Vec<tebako_json::Value> {
    let mut attrs = vec![
        attribute("tebako.schema_version", int_value(r.schema_version as i64)),
        attribute("tebako.timestamp", string_value(&r.timestamp)),
        attribute("tebako.unix", int_value(r.unix as i64)),
        attribute("tebako.event", string_value(&r.event)),
        attribute("tebako.journal_event", string_value(&r.journal_event)),
        attribute("tebako.journal_id", string_value(&r.journal_id)),
        attribute("tebako.journal_line", int_value(r.journal_line as i64)),
    ];
    push_str_attr(&mut attrs, "tebako.actor.name", &r.actor.name);
    push_num_attr(&mut attrs, "tebako.actor.pid", r.actor.pid);
    push_num_attr(&mut attrs, "tebako.actor.uid", r.actor.uid);
    push_str_attr(&mut attrs, "tebako.parent.name", &r.parent.name);
    push_num_attr(&mut attrs, "tebako.parent.pid", r.parent.pid);
    push_str_attr(&mut attrs, "tebako.tool.name", &r.tool.name);
    push_str_attr(&mut attrs, "tebako.tool.version", &r.tool.version);
    push_str_attr(&mut attrs, "tebako.tool.digest", &r.tool.digest);
    push_str_attr(&mut attrs, "tebako.runtime.engine", &r.runtime.engine);
    push_str_attr(&mut attrs, "tebako.runtime.version", &r.runtime.version);
    push_str_attr(&mut attrs, "tebako.runtime.digest", &r.runtime.digest);
    attrs.push(attribute("tebako.argv", array_value(&r.argv)));
    push_str_attr(&mut attrs, "tebako.policy.jail", &r.policy.jail);
    push_str_attr(&mut attrs, "tebako.policy.resources", &r.policy.resources);
    attrs.push(attribute("tebako.mounts", array_value(&r.mounts)));
    if let Some(code) = r.exit.code {
        attrs.push(attribute("tebako.exit.code", int_value(code)));
    }
    push_str_attr(&mut attrs, "tebako.exit.name", &r.exit.name);
    push_num_attr(&mut attrs, "tebako.duration_ms", r.duration_ms);
    attrs.push(attribute(
        "tebako.signature.state",
        string_value(&r.signature.state),
    ));
    push_str_attr(&mut attrs, "tebako.signature.signer", &r.signature.signer);
    for (k, v) in &r.detail {
        attrs.push(attribute(&format!("tebako.detail.{k}"), string_value(v)));
    }
    attrs
}

/// The span name (spec 40 §5.3): `tebako.<event>` with the canonical
/// class — `tebako.dispatch`, `tebako.denial`, `tebako.resource-kill`.
pub fn span_name(r: &EventRecord) -> String {
    format!("tebako.{}", r.event)
}

fn is_error(r: &EventRecord) -> bool {
    matches!(r.event.as_str(), "denial" | "resource-kill")
        || r.exit.code.map(|c| c != 0).unwrap_or(false)
        || r.signature.state == "invalid"
}

/// The OTLP `Status.code` (0 UNSET, 2 ERROR).
fn status_code(r: &EventRecord) -> i64 {
    if is_error(r) {
        2
    } else {
        0
    }
}

fn nanos(unix: u64, extra_ms: u64) -> String {
    unix.saturating_mul(1_000_000_000)
        .saturating_add(extra_ms.saturating_mul(1_000_000))
        .to_string()
}

/// Project one record to an OTLP span (spec 40 §5.3): deterministic
/// trace/span ids from the `journal_id`, one span per record, attributes
/// `tebako.<field>` carrying the record's fields.
pub fn span(r: &EventRecord) -> tebako_json::Value {
    use tebako_json::Value;
    let trace_id: String = r.journal_id.chars().take(32).collect();
    let span_id: String = r.journal_id.chars().skip(32).take(16).collect();
    let start = nanos(r.unix, 0);
    let end = nanos(r.unix, r.duration_ms.unwrap_or(0));
    let status = if is_error(r) {
        let message = format!("{} {}", r.event, r.journal_event);
        Value::Object(vec![
            (
                "code".to_string(),
                Value::Number(status_code(r).to_string()),
            ),
            ("message".to_string(), Value::String(message)),
        ])
    } else {
        Value::Object(vec![(
            "code".to_string(),
            Value::Number(status_code(r).to_string()),
        )])
    };
    Value::Object(vec![
        ("traceId".to_string(), Value::String(trace_id)),
        ("spanId".to_string(), Value::String(span_id)),
        ("name".to_string(), Value::String(span_name(r))),
        ("kind".to_string(), Value::Number("1".to_string())),
        ("startTimeUnixNano".to_string(), Value::String(start)),
        ("endTimeUnixNano".to_string(), Value::String(end)),
        ("attributes".to_string(), Value::Array(span_attributes(r))),
        ("status".to_string(), status),
    ])
}

/// The OTLP/HTTP JSON traces document shape (spec 40 §5.3): resource
/// `service.name=tebako` + the named instrumentation scope, with the
/// given spans. Shared by the audit export and the boot waterfall
/// (`crates/tebako-cli/src/trace/waterfall.rs`, spec 25 §9) — one shape,
/// two producers.
pub(crate) fn otlp_traces_document(
    scope_name: &str,
    scope_version: &str,
    spans: Vec<tebako_json::Value>,
) -> tebako_json::Value {
    use tebako_json::Value;
    let resource = Value::Object(vec![(
        "attributes".to_string(),
        Value::Array(vec![
            attribute("service.name", string_value(SERVICE_NAME)),
            attribute("service.version", string_value(env!("CARGO_PKG_VERSION"))),
        ]),
    )]);
    let scope = Value::Object(vec![
        ("name".to_string(), Value::String(scope_name.to_string())),
        (
            "version".to_string(),
            Value::String(scope_version.to_string()),
        ),
    ]);
    let scope_spans = Value::Object(vec![
        ("scope".to_string(), scope),
        ("spans".to_string(), Value::Array(spans)),
    ]);
    Value::Object(vec![(
        "resourceSpans".to_string(),
        Value::Array(vec![Value::Object(vec![
            ("resource".to_string(), resource),
            ("scopeSpans".to_string(), Value::Array(vec![scope_spans])),
        ])]),
    )])
}

/// The OTLP/HTTP JSON traces payload (spec 40 §5.3): resource
/// `service.name=tebako`, scope `tebako.audit`, one span per record.
pub fn otlp_traces_payload(records: &[EventRecord]) -> tebako_json::Value {
    let spans: Vec<tebako_json::Value> = records.iter().map(span).collect();
    let version = SCHEMA_VERSION.to_string();
    otlp_traces_document(SCOPE_NAME, &version, spans)
}

/// Render the OTLP/HTTP JSON payload for `records`.
pub fn otlp_json(records: &[EventRecord]) -> String {
    tebako_json::to_string(&otlp_traces_payload(records))
}

// ------------------------------------------------------------------- CEF

/// CEF header escaping: `\|` and `\\` (a header field can carry neither a
/// literal pipe nor a trailing backslash); control characters become `_`.
fn cef_header(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '|' => out.push_str("\\|"),
            c if c.is_control() => out.push('_'),
            c => out.push(c),
        }
    }
    out
}

/// CEF extension escaping: `\=` and `\\`; whitespace becomes `_` so one
/// record stays one space-delimited syslog line.
fn cef_extension(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '=' => out.push_str("\\="),
            c if c.is_whitespace() || c.is_control() => out.push('_'),
            c => out.push(c),
        }
    }
    out
}

/// One CEF (ArcSight Common Event Format) line for a record (spec 40
/// §5.5, spec 51 §5): `CEF:0|Tebako|tebako|<ver>|<event>|<event>
/// <decision>|<severity>|<extensions>`. A tool-call (`mcp-call`) record
/// carries the agent identity (`suser`, `suid`), the tool (`act`), the
/// decision (`outcome` + `cs4`) and the refusal class (`reason` + `cs5`)
/// — the compact SIEM/SOAR line beside the full OTLP export. Every value
/// is redaction-projected (the record is the same `EventRecord` the JSONL
/// and OTLP exports read).
pub fn cef_line(r: &EventRecord) -> String {
    let detail = |key: &str| -> Option<&str> {
        r.detail
            .get(key)
            .map(String::as_str)
            .filter(|v| !v.is_empty() && *v != "-")
    };
    let agent = detail("agent");
    let credential = detail("credential");
    let decision = detail("decision");
    let reason = detail("reason");
    let outcome_field = detail("outcome");
    let error_code = detail("error");
    let tool = r.tool.name.as_deref();
    let is_tool_call = r.journal_event == "mcp-call";
    let severity = if is_tool_call {
        if decision == Some("deny") {
            7
        } else if outcome_field == Some("failed") {
            8
        } else {
            3
        }
    } else if r.event == "denial" || r.event == "resource-kill" || r.signature.state == "invalid" {
        8
    } else {
        3
    };
    let kind = decision.unwrap_or(r.event.as_str());
    let act = tool.unwrap_or(r.journal_event.as_str());
    let outcome = if is_tool_call {
        decision.unwrap_or("-")
    } else {
        r.event.as_str()
    };
    let exit = r
        .exit
        .code
        .map(|c| c.to_string())
        .unwrap_or_else(|| "-".to_string());
    let duration = r
        .duration_ms
        .map(|d| d.to_string())
        .unwrap_or_else(|| "-".to_string());
    let extensions = [
        ("rt", r.unix.saturating_mul(1000).to_string()),
        ("suser", agent.unwrap_or("-").to_string()),
        ("suid", credential.unwrap_or("-").to_string()),
        ("act", act.to_string()),
        ("outcome", outcome.to_string()),
        ("reason", reason.unwrap_or("-").to_string()),
        ("cs1Label", "event".to_string()),
        ("cs1", r.journal_event.clone()),
        ("cs2Label", "tool".to_string()),
        ("cs2", tool.unwrap_or("-").to_string()),
        ("cs3Label", "agent".to_string()),
        ("cs3", agent.unwrap_or("-").to_string()),
        ("cs4Label", "decision".to_string()),
        ("cs4", decision.unwrap_or("-").to_string()),
        ("cs5Label", "reason".to_string()),
        ("cs5", reason.unwrap_or("-").to_string()),
        ("cs6Label", "journal_id".to_string()),
        ("cs6", r.journal_id.clone()),
        ("exit", exit),
        ("error", error_code.unwrap_or("-").to_string()),
        ("duration_ms", duration),
        ("cs7Label", "signature".to_string()),
        ("cs7", r.signature.state.clone()),
    ]
    .iter()
    .map(|(k, v)| format!("{k}={}", cef_extension(v)))
    .collect::<Vec<_>>()
    .join(" ");
    format!(
        "CEF:0|Tebako|tebako|{}|{}|{} {}|{}|{}",
        env!("CARGO_PKG_VERSION"),
        cef_header(&r.journal_event),
        cef_header(&r.journal_event),
        cef_header(kind),
        severity,
        extensions
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::{parse_record, Ledger};

    fn record_of(line: &str) -> EventRecord {
        let ledger = Ledger::parse(format!("{line}\n").as_bytes());
        let rec = parse_record(1, line).expect("parses");
        let raw = ledger.lines[0].clone();
        EventRecord::project(&rec, &raw, &RedactionPolicy::default())
    }

    #[test]
    fn a_dispatch_line_projects_every_schema_field() {
        let r = record_of(
            "1761000000 event=dispatch name=metanorma version=1.17.0 sha256=abc123 \
             actor=alice parent=shim pid=1234 ppid=1 engine=ruby lang_version=3.3.6 \
             runtime_sha256=def456 argv=[\"metanorma\",\"--output\",\"out.pdf\"] \
             jail=strict resources=cpu=1 mount=/app signer=key1",
        );
        assert_eq!(r.schema_version, 1);
        assert_eq!(r.timestamp, "2025-10-20T22:40:00Z");
        assert_eq!(r.unix, 1_761_000_000);
        assert_eq!(r.event, "dispatch");
        assert_eq!(r.journal_event, "dispatch");
        assert_eq!(r.journal_id.len(), 64);
        assert_eq!(r.journal_line, 1);
        assert_eq!(r.actor.name.as_deref(), Some("alice"));
        assert_eq!(r.actor.pid, Some(1234));
        assert_eq!(r.actor.uid, None);
        assert_eq!(r.parent.name.as_deref(), Some("shim"));
        assert_eq!(r.parent.pid, Some(1));
        assert_eq!(r.tool.name.as_deref(), Some("metanorma"));
        assert_eq!(r.tool.version.as_deref(), Some("1.17.0"));
        assert_eq!(r.tool.digest.as_deref(), Some("abc123"));
        assert_eq!(r.runtime.engine.as_deref(), Some("ruby"));
        assert_eq!(r.runtime.version.as_deref(), Some("3.3.6"));
        assert_eq!(r.runtime.digest.as_deref(), Some("def456"));
        assert_eq!(
            r.argv,
            vec!["metanorma", "--output", "out.pdf"]
                .into_iter()
                .map(String::from)
                .collect::<Vec<_>>()
        );
        assert_eq!(r.policy.jail.as_deref(), Some("strict"));
        assert_eq!(r.policy.resources.as_deref(), Some("cpu=1"));
        assert_eq!(r.mounts, vec!["/app".to_string()]);
        assert_eq!(r.exit.code, None);
        assert_eq!(r.duration_ms, None);
        assert_eq!(r.signature.state, "signed");
        assert_eq!(r.signature.signer.as_deref(), Some("key1"));
        assert!(r.detail.is_empty(), "{:?}", r.detail);
    }

    #[test]
    fn denials_and_resource_kills_map_to_their_named_classes() {
        let d = record_of("1761000002 event=jail-deny path=/etc/shadow op=read source=policy.yaml");
        assert_eq!(d.event, "denial");
        assert_eq!(d.journal_event, "jail-deny");
        assert_eq!(
            d.detail.get("path").map(String::as_str),
            Some("/etc/shadow")
        );
        assert_eq!(d.detail.get("op").map(String::as_str), Some("read"));
        assert_eq!(
            d.detail.get("source").map(String::as_str),
            Some("policy.yaml")
        );
        assert_eq!(d.signature.state, "unknown");

        let k = record_of(
            "1761000003 event=jail-resource bound=wall_seconds value=60 op=kill cause=wall source=manifest+user",
        );
        assert_eq!(k.event, "resource-kill");
        assert_eq!(
            k.policy.resources.as_deref(),
            Some("bound=wall_seconds value=60")
        );
        assert_eq!(k.detail.get("op").map(String::as_str), Some("kill"));
        assert_eq!(k.detail.get("cause").map(String::as_str), Some("wall"));
    }

    #[test]
    fn exit_and_duration_project_from_the_journal_fields() {
        let r = record_of("1761000004 event=exit exit_code=0 exit_name=ok duration_ms=123");
        assert_eq!(r.event, "exit");
        assert_eq!(r.exit.code, Some(0));
        assert_eq!(r.exit.name.as_deref(), Some("ok"));
        assert_eq!(r.duration_ms, Some(123));
    }

    #[test]
    fn the_journal_id_is_the_exact_line_digest_and_changes_with_a_byte() {
        let a = record_of("1761000000 event=dispatch name=a");
        let b = record_of("1761000000 event=dispatch name=b");
        assert_ne!(a.journal_id, b.journal_id);
        let mut h = Sha256::new();
        h.update(b"1761000000 event=dispatch name=a");
        assert_eq!(a.journal_id, hex(&h.finalize()));
    }

    #[test]
    fn env_values_never_enter_a_record() {
        let r = record_of("1761000000 event=replay-env run=r1 key=API_TOKEN value=supersecret");
        let line = r.to_json_line();
        assert!(!line.contains("supersecret"), "{line}");
        // The field-shaped env keys are dropped as well.
        let r = record_of("1761000000 event=exec env=SECRET=shh env_HOME=/root");
        let line = r.to_json_line();
        assert!(!line.contains("shh"), "{line}");
    }

    #[test]
    fn redaction_replaces_sensitive_argv_and_fields_with_stars() {
        let policy = RedactionPolicy::parse("--password, --token, path");
        let rec = parse_record(
            1,
            "1761000000 event=exec argv=[\"tool\",\"--password\",\"s3cr3t\",\"--token=abc\",\"--ok\",\"v\"] path=/home/u/.secret",
        )
        .unwrap();
        let r = EventRecord::project(
            &rec,
            b"1761000000 event=exec argv=[\"tool\",\"--password\",\"s3cr3t\",\"--token=abc\",\"--ok\",\"v\"] path=/home/u/.secret",
            &policy,
        );
        let line = r.to_json_line();
        assert!(!line.contains("s3cr3t"), "{line}");
        assert!(!line.contains("--token=abc"), "{line}");
        assert!(!line.contains("/home/u/.secret"), "{line}");
        assert_eq!(
            r.argv,
            vec!["tool", "--password", "***", "--token=***", "--ok", "v"]
        );
        assert_eq!(r.detail.get("path").map(String::as_str), Some("***"));
    }

    #[test]
    fn argv_accepts_whitespace_and_json_array_forms() {
        assert_eq!(
            parse_argv("tool --flag value"),
            vec![
                "tool".to_string(),
                "--flag".to_string(),
                "value".to_string()
            ]
        );
        assert_eq!(
            parse_argv("[\"a b\",\"c\"]"),
            vec!["a b".to_string(), "c".to_string()]
        );
    }

    #[test]
    fn timestamp_rendering_round_trips_through_the_time_parser() {
        for ts in [0u64, 1, 1_761_000_000, 1_800_000_000, 2_000_000_000] {
            let text = rfc3339_utc(ts);
            assert_eq!(crate::audit::parse_time(&text).unwrap(), ts, "{text}");
        }
        assert_eq!(rfc3339_utc(1_761_000_000), "2025-10-20T22:40:00Z");
    }

    #[test]
    fn otlp_payload_carries_one_span_per_record_with_record_attributes() {
        let d = record_of(
            "1761000000 event=dispatch name=metanorma version=1.17.0 sha256=abc actor=alice engine=ruby lang_version=3.3.6",
        );
        let deny = record_of("1761000001 event=jail-deny path=/etc/shadow op=read source=policy");
        let kill = record_of(
            "1761000002 event=jail-resource bound=wall_seconds value=60 op=kill cause=wall source=manifest",
        );
        let payload = otlp_traces_payload(&[d.clone(), deny, kill]);
        let resource_spans = payload.find("resourceSpans").unwrap();
        let tebako_json::Value::Array(rs) = resource_spans else {
            panic!("resourceSpans must be an array");
        };
        assert_eq!(rs.len(), 1);
        let resource = rs[0].find("resource").unwrap();
        let attrs = resource.find("attributes").unwrap();
        let tebako_json::Value::Array(attrs) = attrs else {
            panic!("attributes array");
        };
        let service = attrs
            .iter()
            .find(|a| a.find("key").and_then(|k| k.as_string()).as_deref() == Some("service.name"))
            .unwrap();
        assert_eq!(
            service
                .find("value")
                .unwrap()
                .find("stringValue")
                .and_then(|v| v.as_string())
                .as_deref(),
            Some("tebako")
        );
        let scope_spans = rs[0].find("scopeSpans").unwrap();
        let tebako_json::Value::Array(ss) = scope_spans else {
            panic!("scopeSpans array");
        };
        let spans = ss[0].find("spans").unwrap();
        let tebako_json::Value::Array(spans) = spans else {
            panic!("spans array");
        };
        assert_eq!(spans.len(), 3);
        assert_eq!(
            spans[0].find("name").and_then(|v| v.as_string()).as_deref(),
            Some("tebako.dispatch")
        );
        assert_eq!(
            spans[1].find("name").and_then(|v| v.as_string()).as_deref(),
            Some("tebako.denial")
        );
        assert_eq!(
            spans[2].find("name").and_then(|v| v.as_string()).as_deref(),
            Some("tebako.resource-kill")
        );
        assert_eq!(
            spans[1]
                .find("status")
                .unwrap()
                .find("code")
                .and_then(|v| v.as_u64()),
            Some(2)
        );
        assert_eq!(
            spans[0]
                .find("status")
                .unwrap()
                .find("code")
                .and_then(|v| v.as_u64()),
            Some(0)
        );
        let attrs = spans[0].find("attributes").unwrap();
        let tebako_json::Value::Array(attrs) = attrs else {
            panic!("span attributes");
        };
        let find = |key: &str| -> Option<String> {
            attrs
                .iter()
                .find(|a| a.find("key").and_then(|k| k.as_string()).as_deref() == Some(key))
                .and_then(|a| a.find("value"))
                .and_then(|v| v.find("stringValue"))
                .and_then(|v| v.as_string())
        };
        assert_eq!(find("tebako.tool.name").as_deref(), Some("metanorma"));
        assert_eq!(find("tebako.event").as_deref(), Some("dispatch"));
        assert_eq!(
            find("tebako.journal_id"),
            d.to_value().find("journal_id").and_then(|v| v.as_string())
        );
        let trace_id = spans[0]
            .find("traceId")
            .and_then(|v| v.as_string())
            .unwrap();
        assert_eq!(trace_id.len(), 32);
        let span_id = spans[0].find("spanId").and_then(|v| v.as_string()).unwrap();
        assert_eq!(span_id.len(), 16);
    }

    #[test]
    fn event_classes_cover_the_documented_vocabulary_and_default_to_other() {
        let empty = BTreeMap::new();
        assert_eq!(event_class("jail-deny", &empty), "denial");
        assert_eq!(event_class("vfs-deny", &empty), "denial");
        assert_eq!(event_class("spawn-shim-note", &empty), "dispatch");
        assert_eq!(event_class("exec", &empty), "start");
        assert_eq!(event_class("exit", &empty), "exit");
        assert_eq!(event_class("fetch", &empty), "fetch");
        assert_eq!(event_class("payload-installed", &empty), "install");
        assert_eq!(event_class("payload-published", &empty), "publish");
        assert_eq!(event_class("replay-run", &empty), "replay");
        assert_eq!(event_class("anything-new", &empty), "other");
        let mut kill = BTreeMap::new();
        kill.insert("op".to_string(), "kill".to_string());
        assert_eq!(event_class("jail-resource", &kill), "resource-kill");
    }

    #[test]
    fn signature_states_follow_the_event_and_signer_fields() {
        assert_eq!(
            record_of("1761000000 event=payload-signature-trusted signer=abc")
                .signature
                .state,
            "signed"
        );
        assert_eq!(
            record_of("1761000000 event=legacy-unsigned-accepted origin=x")
                .signature
                .state,
            "unsigned"
        );
        assert_eq!(
            record_of("1761000000 event=bundle-fetch-unverified keyid=k")
                .signature
                .state,
            "unverified"
        );
        assert_eq!(
            record_of("1761000000 event=payload-published name=a signer=-")
                .signature
                .state,
            "unsigned"
        );
        assert_eq!(
            record_of("1761000000 event=fetch origin=x").signature.state,
            "unknown"
        );
    }
}
