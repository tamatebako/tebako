//! Per-agent identity, the tool allowlist and the operator kill switch
//! (spec 51, tamatebako/tebako#1426).
//!
//! An agent identity is a named credential plus a deny-by-default policy
//! document under `$TEBAKO_HOME/agents/<id>.yaml`. The MCP gateway
//! (`tebako mcp`, spec 46) reads `TEBAKO_AGENT_ID` + `TEBAKO_AGENT_CREDENTIAL`
//! from its environment, resolves the identity on EVERY call (so a
//! revocation lands on the next dispatch, not the next restart) and
//! refuses a tool outside the identity's allowlist by name.
//!
//! The operator control is `tebako agent`: `revoke`/`restore` write or
//! remove the lock file `agents/<id>.revoked`, `halt`/`resume` the global
//! lock file `agents/halt.lock`, and every control action appends its
//! `event=agent-*` record to the audit journal (spec 40's line grammar).

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use tebako_json::Value as J;

use crate::error::TebakoError;

/// The agent policy document's schema version (spec 51 §2).
pub const SCHEMA_VERSION: u64 = 1;
/// The `tebako agent list --json` document's contract version.
pub const LIST_SCHEMA: u64 = 1;
/// The identity environment variable the gateway reads.
pub const AGENT_ID_ENV: &str = "TEBAKO_AGENT_ID";
/// The credential environment variable the gateway verifies against the
/// policy's `credential_sha256`.
pub const AGENT_CREDENTIAL_ENV: &str = "TEBAKO_AGENT_CREDENTIAL";
/// The journal events the operator control writes.
pub const EVENT_REVOKE: &str = "agent-revoke";
pub const EVENT_RESTORE: &str = "agent-restore";
pub const EVENT_HALT: &str = "agent-halt";
pub const EVENT_RESUME: &str = "agent-resume";
/// The allow-any-tool token of a policy's `tools:` list.
pub const WILDCARD: &str = "*";

pub const EX_USAGE: i32 = 64;
pub const EX_TEBAKO_JAIL: i32 = 73;
pub const EX_TEBAKO_IO: i32 = 74;

const USAGE: &str = "usage: tebako agent list [--json] | tebako agent revoke <id> [--reason <text>] | tebako agent restore <id> | tebako agent halt [--reason <text>] | tebako agent resume";

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, code)
}

pub(crate) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A journal token: no whitespace or control characters (`-` when empty).
pub fn token(value: &str) -> String {
    if value.is_empty() {
        return "-".to_string();
    }
    value
        .chars()
        .map(|c| {
            if c.is_whitespace() || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect()
}

/// An agent id: `[A-Za-z0-9][A-Za-z0-9._-]{0,63}` — one journal token,
/// one file stem, never a path.
pub fn valid_agent_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .enumerate()
            .all(|(i, b)| b.is_ascii_alphanumeric() || (i > 0 && matches!(b, b'.' | b'_' | b'-')))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest: [u8; 32] = Sha256::digest(bytes).into();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// The credential fingerprint (`sha256` of the credential bytes, lowercase
/// hex) — the value a policy's `credential_sha256` declares and the value
/// the journal and receipts record. The credential itself never enters the
/// ledger.
pub fn credential_sha256(credential: &str) -> String {
    sha256_hex(credential.as_bytes())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

// ---------------------------------------------------------------------
// identity (the environment)
// ---------------------------------------------------------------------

/// The identity a gateway process runs as, read from the environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentIdentity {
    pub id: String,
    credential: Option<String>,
}

impl AgentIdentity {
    /// Resolve the identity from an environment lookup. No
    /// `TEBAKO_AGENT_ID` (or an empty one) is an unmanaged process; a
    /// malformed id is `Err` (the gateway fails closed, never silently
    /// unmanaged).
    pub fn from_env(
        lookup: impl Fn(&str) -> Option<String>,
    ) -> Result<Option<AgentIdentity>, String> {
        let Some(raw_id) = lookup(AGENT_ID_ENV).filter(|v| !v.is_empty()) else {
            return Ok(None);
        };
        if !valid_agent_id(&raw_id) {
            return Err(format!(
                "{AGENT_ID_ENV} value {raw_id:?} is not a valid agent id ([A-Za-z0-9][A-Za-z0-9._-]{{0,63}})"
            ));
        }
        let credential = lookup(AGENT_CREDENTIAL_ENV).filter(|v| !v.is_empty());
        Ok(Some(AgentIdentity {
            id: raw_id,
            credential,
        }))
    }

    /// The credential fingerprint for the ledger, or `None` when no
    /// credential was presented.
    pub fn credential_fingerprint(&self) -> Option<String> {
        self.credential.as_deref().map(credential_sha256)
    }
}

/// The journal tokens an identity contributes (`-` when absent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTag {
    pub id: String,
    pub credential: String,
}

impl AgentTag {
    pub fn none() -> AgentTag {
        AgentTag {
            id: "-".to_string(),
            credential: "-".to_string(),
        }
    }

    pub fn of(identity: Option<&AgentIdentity>) -> AgentTag {
        match identity {
            Some(identity) => AgentTag {
                id: token(&identity.id),
                credential: identity
                    .credential_fingerprint()
                    .map(|c| token(&c))
                    .unwrap_or_else(|| "-".to_string()),
            },
            None => AgentTag::none(),
        }
    }
}

// ---------------------------------------------------------------------
// the policy document
// ---------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyDoc {
    agent: PolicyBody,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyBody {
    schema_version: u64,
    id: String,
    #[serde(default)]
    description: Option<String>,
    credential_sha256: String,
    #[serde(default)]
    tools: Vec<String>,
    #[serde(default)]
    limits: Option<LimitsDoc>,
    #[serde(default)]
    network: Option<NetworkDoc>,
    #[serde(default)]
    secrets: Vec<String>,
    #[serde(default)]
    quotas: Option<QuotasDoc>,
}

/// The egress allowlist block (spec 51 §2, §4.1): a deny-by-default
/// network ceiling over the payload's declared grants.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct NetworkDoc {
    #[serde(default)]
    allow: Vec<String>,
}

/// The quota block (spec 51 §2, §4.3): the per-window ceilings the
/// gateway charges an identity's calls against.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct QuotasDoc {
    #[serde(default)]
    calls_per_minute: Option<u64>,
    #[serde(default)]
    bytes: Option<u64>,
    #[serde(default)]
    wall_seconds: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct LimitsDoc {
    #[serde(default)]
    cpu_seconds: Option<u64>,
    #[serde(default)]
    memory: Option<serde_norway::Value>,
    #[serde(default)]
    processes: Option<u64>,
    #[serde(default)]
    wall_seconds: Option<u64>,
}

/// One agent's resolved policy.
#[derive(Debug, Clone)]
pub struct AgentPolicy {
    pub id: String,
    pub description: Option<String>,
    pub credential_sha256: String,
    pub tools: Vec<String>,
    pub limits: tpkg::ResourceBounds,
    /// The egress allowlist (spec 51 §4.1). Empty = deny every network
    /// grant a payload declares.
    pub egress: crate::egress::EgressAllowlist,
    /// The secret names this identity may receive by inherited file
    /// descriptor (spec 51 §4.2) — names only, never values.
    pub secrets: Vec<String>,
    /// The identity's quota ceilings (spec 51 §4.3).
    pub quotas: crate::mcp_quota::Quotas,
}

impl AgentPolicy {
    /// The deny-by-default allowlist decision: exact tool names, or the
    /// explicit `*` wildcard.
    pub fn allows(&self, tool: &str) -> bool {
        self.tools.iter().any(|t| t == WILDCARD || t == tool)
    }

    /// True when the policy carries the explicit `*` wildcard.
    pub fn allows_all(&self) -> bool {
        self.tools.iter().any(|t| t == WILDCARD)
    }
}

/// A named policy refusal: the journal's `reason=` token and the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub reason: &'static str,
    pub message: String,
}

fn refusal(reason: &'static str, message: impl Into<String>) -> Refusal {
    Refusal {
        reason,
        message: message.into(),
    }
}

pub fn agents_dir(home: &Path) -> PathBuf {
    home.join("agents")
}

pub fn policy_path(home: &Path, id: &str) -> PathBuf {
    agents_dir(home).join(format!("{id}.yaml"))
}

/// The revocation lock file of an identity.
pub fn revoke_lock(home: &Path, id: &str) -> PathBuf {
    agents_dir(home).join(format!("{id}.revoked"))
}

/// The global kill-switch lock file.
pub fn halt_lock(home: &Path) -> PathBuf {
    agents_dir(home).join("halt.lock")
}

fn limits_from_doc(doc: &LimitsDoc) -> Result<tpkg::ResourceBounds, String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(v) = doc.cpu_seconds {
        parts.push(format!("cpu_seconds={v}"));
    }
    if let Some(v) = &doc.memory {
        let text = match v {
            serde_norway::Value::Number(n) => n.to_string(),
            serde_norway::Value::String(s) => s.clone(),
            _ => {
                return Err("agent.limits.memory must be a byte count or a size string".to_string())
            }
        };
        parts.push(format!("memory={text}"));
    }
    if let Some(v) = doc.processes {
        parts.push(format!("processes={v}"));
    }
    if let Some(v) = doc.wall_seconds {
        parts.push(format!("wall_seconds={v}"));
    }
    if parts.is_empty() {
        return Ok(tpkg::ResourceBounds::EMPTY);
    }
    tpkg::ResourceBounds::parse(&parts.join(",")).map_err(|e| match e {
        tpkg::JailError::Spec(m) => format!("agent.limits: {m}"),
        other => format!("agent.limits: {other}"),
    })
}

/// Load and validate one identity's policy document (spec 51 §2). Every
/// failure is a named message — the caller fails closed.
pub fn load_policy(home: &Path, id: &str) -> Result<AgentPolicy, String> {
    let path = policy_path(home, id);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        format!(
            "unknown agent identity '{id}': cannot read the policy {} ({e})",
            path.display()
        )
    })?;
    let doc: PolicyDoc = serde_norway::from_str(&text)
        .map_err(|e| format!("agent policy {} is malformed: {e}", path.display()))?;
    let body = doc.agent;
    if body.schema_version != SCHEMA_VERSION {
        return Err(format!(
            "agent policy {} declares schema_version {} — this tebako speaks {SCHEMA_VERSION}",
            path.display(),
            body.schema_version
        ));
    }
    if body.id != id {
        return Err(format!(
            "agent policy {} names agent '{}' but lives at {id}.yaml — one id per document",
            path.display(),
            body.id
        ));
    }
    let credential_sha256 = body.credential_sha256.to_ascii_lowercase();
    if credential_sha256.len() != 64 || !credential_sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!(
            "agent policy {} declares a malformed credential_sha256 '{credential_sha256}' — want 64 hex characters",
            path.display()
        ));
    }
    for tool in &body.tools {
        if tool != WILDCARD && !valid_tool_token(tool) {
            return Err(format!(
                "agent policy {} lists a malformed tool name {tool:?}",
                path.display()
            ));
        }
    }
    let limits = body
        .limits
        .as_ref()
        .map(limits_from_doc)
        .transpose()?
        .unwrap_or_default();
    let egress = crate::egress::EgressAllowlist::parse(
        body.network
            .as_ref()
            .map(|n| n.allow.as_slice())
            .unwrap_or(&[]),
    )
    .map_err(|e| format!("agent policy {}: {e}", path.display()))?;
    for name in &body.secrets {
        if !crate::mcp_secrets::valid_secret_name(name) {
            return Err(format!(
                "agent policy {} lists a malformed secret name {name:?} — a secret name is [A-Za-z_][A-Za-z0-9_]*",
                path.display()
            ));
        }
        if body.secrets.iter().filter(|n| *n == name).count() > 1 {
            return Err(format!(
                "agent policy {} lists the secret {name:?} twice",
                path.display()
            ));
        }
    }
    let quotas = quotas_from_doc(body.quotas.as_ref())?;
    Ok(AgentPolicy {
        id: body.id,
        description: body.description,
        credential_sha256,
        tools: body.tools,
        limits,
        egress,
        secrets: body.secrets,
        quotas,
    })
}

/// The `agent.quotas:` block (spec 51 §2): each dimension is a positive
/// integer or absent — a zero budget is malformed and fails the policy
/// closed, like a malformed limit.
fn quotas_from_doc(doc: Option<&QuotasDoc>) -> Result<crate::mcp_quota::Quotas, String> {
    let Some(doc) = doc else {
        return Ok(crate::mcp_quota::Quotas::default());
    };
    for (key, value) in [
        ("calls_per_minute", doc.calls_per_minute),
        ("bytes", doc.bytes),
        ("wall_seconds", doc.wall_seconds),
    ] {
        if value == Some(0) {
            return Err(format!(
                "agent.quotas.{key} must be a positive integer (a zero budget is not a policy)"
            ));
        }
    }
    Ok(crate::mcp_quota::Quotas {
        calls_per_minute: doc.calls_per_minute,
        bytes: doc.bytes,
        wall_seconds: doc.wall_seconds,
    })
}

fn valid_tool_token(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b > 0x20 && b != 0x7f && b != b'=' && b != b';')
}

// ---------------------------------------------------------------------
// the kill switch
// ---------------------------------------------------------------------

/// Whether the global halt lock is present (the reason text it carries).
pub fn halted(home: &Path) -> Option<String> {
    let path = halt_lock(home);
    if !path.exists() {
        return None;
    }
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let reason = text
        .lines()
        .find_map(|l| l.strip_prefix("reason="))
        .unwrap_or("-");
    Some(reason.to_string())
}

/// Whether an identity's revocation lock is present (the reason text).
pub fn revoked(home: &Path, id: &str) -> Option<String> {
    let path = revoke_lock(home, id);
    if !path.exists() {
        return None;
    }
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let reason = text
        .lines()
        .find_map(|l| l.strip_prefix("reason="))
        .unwrap_or("-");
    Some(reason.to_string())
}

/// Authorize one tool call for a resolved identity: the revocation lock,
/// the policy document, the credential and the allowlist, in that order.
/// A refusal names its class (`revoked`, `identity`, `credential`,
/// `allowlist`) and the tool — never the credential.
pub fn authorize(
    home: &Path,
    identity: &AgentIdentity,
    tool: &str,
) -> Result<AgentPolicy, Refusal> {
    if let Some(reason) = revoked(home, &identity.id) {
        return Err(refusal(
            "revoked",
            format!(
                "agent '{}' is revoked (lock {}; reason: {reason}) — restore with `tebako agent restore {}`",
                identity.id,
                revoke_lock(home, &identity.id).display(),
                identity.id
            ),
        ));
    }
    let policy = load_policy(home, &identity.id).map_err(|e| refusal("identity", e))?;
    let presented = identity
        .credential_fingerprint()
        .ok_or_else(|| {
            refusal(
                "credential",
                format!(
                    "agent '{}' presented no credential — set {AGENT_CREDENTIAL_ENV} to the identity's credential",
                    identity.id
                ),
            )
        })?;
    if !constant_time_eq(presented.as_bytes(), policy.credential_sha256.as_bytes()) {
        return Err(refusal(
            "credential",
            format!(
                "agent '{}' presented a credential that does not match the policy's credential_sha256",
                identity.id
            ),
        ));
    }
    if !policy.allows(tool) {
        let listed = if policy.tools.is_empty() {
            "none".to_string()
        } else {
            policy.tools.join(",")
        };
        return Err(refusal(
            "allowlist",
            format!(
                "tool '{tool}' is not in the allowlist of agent '{}' — the agent policy is deny-by-default (tools: {listed})",
                identity.id
            ),
        ));
    }
    Ok(policy)
}

// ---------------------------------------------------------------------
// the journal
// ---------------------------------------------------------------------

/// Append one record body to `$TEBAKO_HOME/journal.log` (spec 40's line
/// grammar: `<unix seconds> <body>`) and return its 1-based line number.
pub fn append_event(home: &Path, body: &str) -> std::io::Result<u64> {
    let path = home.join("journal.log");
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let existing = std::fs::read(&path).unwrap_or_default();
    let newlines = existing.iter().filter(|b| **b == b'\n').count() as u64;
    let mut line_no = newlines + 1;
    let mut prefix = String::new();
    if !existing.is_empty() && !existing.ends_with(b"\n") {
        prefix.push('\n');
        line_no += 1;
    }
    let text = format!("{prefix}{} {body}\n", unix_now());
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    file.write_all(text.as_bytes())?;
    Ok(line_no)
}

// ---------------------------------------------------------------------
// the CLI: `tebako agent <verb>`
// ---------------------------------------------------------------------

fn value_of(args: &[String], i: &mut usize, name: &str) -> Result<String, TebakoError> {
    if let Some(rest) = args
        .get(*i)
        .and_then(|a| a.strip_prefix(&format!("{name}=")))
    {
        return Ok(rest.to_string());
    }
    *i += 1;
    args.get(*i)
        .cloned()
        .ok_or_else(|| err(EX_USAGE, format!("{name} needs a value ({USAGE})")))
}

/// True when this `tebako agent` invocation is read-only (`list`).
pub fn is_read_only(args: &[String]) -> bool {
    args.first().map(String::as_str) == Some("list")
}

/// `tebako agent <verb>` — the operator control of the agent kill switch.
pub fn run(args: &[String], home: &Path) -> Result<i32, TebakoError> {
    let Some(verb) = args.first().map(String::as_str) else {
        return Err(err(EX_USAGE, USAGE));
    };
    let rest = &args[1..];
    match verb {
        "list" => run_list(rest, home),
        "revoke" => run_revoke(rest, home),
        "restore" => run_restore(rest, home),
        "halt" => run_halt(rest, home),
        "resume" => run_resume(rest, home),
        other => Err(err(
            EX_USAGE,
            format!("unknown agent option '{other}' ({USAGE})"),
        )),
    }
}

fn require_id(args: &[String]) -> Result<String, TebakoError> {
    let Some(id) = args.first() else {
        return Err(err(EX_USAGE, USAGE));
    };
    if !valid_agent_id(id) {
        return Err(err(
            EX_USAGE,
            format!("agent id {id:?} is not valid ([A-Za-z0-9][A-Za-z0-9._-]{{0,63}})"),
        ));
    }
    Ok(id.clone())
}

fn reason_of(args: &[String]) -> Result<Option<String>, TebakoError> {
    let mut reason = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--reason" => reason = Some(value_of(args, &mut i, "--reason")?),
            other => {
                return Err(err(
                    EX_USAGE,
                    format!("unknown agent option '{other}' ({USAGE})"),
                ))
            }
        }
        i += 1;
    }
    Ok(reason)
}

fn run_list(args: &[String], home: &Path) -> Result<i32, TebakoError> {
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            other => {
                return Err(err(
                    EX_USAGE,
                    format!("unknown agent list option '{other}' ({USAGE})"),
                ))
            }
        }
    }
    let dir = agents_dir(home);
    let mut ids: Vec<String> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(id) = name.strip_suffix(".yaml") {
                if valid_agent_id(id) && !ids.iter().any(|x| x == id) {
                    ids.push(id.to_string());
                }
            }
        }
    }
    ids.sort();
    let halt = halted(home);
    let mut agents: Vec<J> = Vec::new();
    for id in &ids {
        match load_policy(home, id) {
            Ok(policy) => {
                let revoked = revoked(home, id);
                agents.push(jobj(vec![
                    ("id", jstr(&policy.id)),
                    (
                        "description",
                        policy.description.as_deref().map(jstr).unwrap_or(J::Null),
                    ),
                    ("revoked", J::Bool(revoked.is_some())),
                    (
                        "revoked_reason",
                        revoked.as_deref().map(jstr).unwrap_or(J::Null),
                    ),
                    ("credential_sha256", jstr(&policy.credential_sha256)),
                    (
                        "tools",
                        J::Array(policy.tools.iter().map(|t| jstr(t)).collect()),
                    ),
                    (
                        "limits",
                        jobj(vec![
                            ("cpu_seconds", opt_num(policy.limits.cpu_seconds)),
                            ("memory", opt_num(policy.limits.memory_bytes)),
                            ("processes", opt_num(policy.limits.processes)),
                            ("wall_seconds", opt_num(policy.limits.wall_seconds)),
                        ]),
                    ),
                    (
                        "network",
                        jobj(vec![(
                            "allow",
                            J::Array(
                                policy
                                    .egress
                                    .to_spec()
                                    .split(',')
                                    .filter(|e| !e.is_empty())
                                    .map(jstr)
                                    .collect(),
                            ),
                        )]),
                    ),
                    (
                        "secrets",
                        J::Array(policy.secrets.iter().map(|s| jstr(s)).collect()),
                    ),
                    (
                        "quotas",
                        jobj(vec![
                            ("calls_per_minute", opt_num(policy.quotas.calls_per_minute)),
                            ("bytes", opt_num(policy.quotas.bytes)),
                            ("wall_seconds", opt_num(policy.quotas.wall_seconds)),
                        ]),
                    ),
                ]));
            }
            Err(message) => {
                agents.push(jobj(vec![("id", jstr(id)), ("error", jstr(&message))]));
            }
        }
    }
    if json {
        let doc = jobj(vec![
            ("agent_list_schema", J::Number(LIST_SCHEMA.to_string())),
            ("tebako_version", jstr(env!("CARGO_PKG_VERSION"))),
            ("home", jstr(&home.display().to_string())),
            ("halted", J::Bool(halt.is_some())),
            (
                "halted_reason",
                halt.as_deref().map(jstr).unwrap_or(J::Null),
            ),
            ("agents", J::Array(agents)),
        ]);
        println!("{}", tebako_json::to_string(&doc));
        return Ok(0);
    }
    match &halt {
        Some(reason) => println!("halted: every agent tool call is refused (reason: {reason})"),
        None => println!("halted: no"),
    }
    if ids.is_empty() {
        println!(
            "no agent identities under {} (author one policy document per identity)",
            dir.display()
        );
        return Ok(0);
    }
    for id in &ids {
        match load_policy(home, id) {
            Ok(policy) => {
                let state = match revoked(home, id) {
                    Some(reason) => format!("revoked ({reason})"),
                    None => "active".to_string(),
                };
                let tools = if policy.tools.is_empty() {
                    "none".to_string()
                } else {
                    policy.tools.join(",")
                };
                println!("{id}  {state}  tools={tools}");
            }
            Err(message) => println!("{id}  INVALID  {message}"),
        }
    }
    Ok(0)
}

fn run_revoke(args: &[String], home: &Path) -> Result<i32, TebakoError> {
    let id = require_id(args)?;
    let reason = reason_of(&args[1..])?.unwrap_or_else(|| "-".to_string());
    let dir = agents_dir(home);
    std::fs::create_dir_all(&dir).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot create {}: {e}", dir.display()),
        )
    })?;
    let lock = revoke_lock(home, &id);
    let body = format!("ts={}\nreason={}\n", unix_now(), token(&reason));
    std::fs::write(&lock, body).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot write {}: {e}", lock.display()),
        )
    })?;
    let journal_body = format!(
        "event={EVENT_REVOKE} agent={} reason={}",
        token(&id),
        token(&reason)
    );
    let line = append_event(home, &journal_body).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!(
                "agent '{id}' is revoked (lock {}), but the journal record failed: {e}",
                lock.display()
            ),
        )
    })?;
    println!(
        "revoked agent '{id}' (lock {}; journal line {line}) — every subsequent dispatch for this identity is refused",
        lock.display()
    );
    Ok(0)
}

fn run_restore(args: &[String], home: &Path) -> Result<i32, TebakoError> {
    let id = require_id(args)?;
    if args.len() > 1 {
        return Err(err(
            EX_USAGE,
            format!("unknown agent restore option '{}' ({USAGE})", args[1]),
        ));
    }
    let lock = revoke_lock(home, &id);
    if !lock.exists() {
        println!("agent '{id}' is not revoked");
        return Ok(0);
    }
    std::fs::remove_file(&lock).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot remove {}: {e}", lock.display()),
        )
    })?;
    let journal_body = format!("event={EVENT_RESTORE} agent={}", token(&id));
    let line = append_event(home, &journal_body).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!(
                "agent '{id}' was restored (lock {} removed), but the journal record failed: {e}",
                lock.display()
            ),
        )
    })?;
    println!("restored agent '{id}' (journal line {line})");
    Ok(0)
}

fn run_halt(args: &[String], home: &Path) -> Result<i32, TebakoError> {
    let reason = reason_of(args)?.unwrap_or_else(|| "-".to_string());
    let dir = agents_dir(home);
    std::fs::create_dir_all(&dir).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot create {}: {e}", dir.display()),
        )
    })?;
    let lock = halt_lock(home);
    let body = format!("ts={}\nreason={}\n", unix_now(), token(&reason));
    std::fs::write(&lock, body).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot write {}: {e}", lock.display()),
        )
    })?;
    let journal_body = format!("event={EVENT_HALT} reason={}", token(&reason));
    let line = append_event(home, &journal_body).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!(
                "the agent gateway is halted (lock {}), but the journal record failed: {e}",
                lock.display()
            ),
        )
    })?;
    println!(
        "halted the agent gateway (lock {}; journal line {line}) — every tool call is refused until `tebako agent resume`",
        lock.display()
    );
    Ok(0)
}

fn run_resume(args: &[String], home: &Path) -> Result<i32, TebakoError> {
    if !args.is_empty() {
        return Err(err(
            EX_USAGE,
            format!("unknown agent resume option '{}' ({USAGE})", args[0]),
        ));
    }
    let lock = halt_lock(home);
    if !lock.exists() {
        println!("the agent gateway is not halted");
        return Ok(0);
    }
    std::fs::remove_file(&lock).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot remove {}: {e}", lock.display()),
        )
    })?;
    let journal_body = format!("event={EVENT_RESUME}");
    let line = append_event(home, &journal_body).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!(
                "the agent gateway was resumed (lock {} removed), but the journal record failed: {e}",
                lock.display()
            ),
        )
    })?;
    println!("resumed the agent gateway (journal line {line})");
    Ok(0)
}

// ---------------------------------------------------------------------
// the small JSON helpers (the same shapes the gateway emits)
// ---------------------------------------------------------------------

fn jstr(s: &str) -> J {
    J::String(s.to_string())
}

fn jnum(n: impl ToString) -> J {
    J::Number(n.to_string())
}

fn opt_num(v: Option<u64>) -> J {
    v.map(jnum).unwrap_or(J::Null)
}

fn jobj(members: Vec<(&str, J)>) -> J {
    J::Object(
        members
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_ids_are_one_journal_token_never_a_path() {
        for ok in ["agent-alpha", "a", "ci.bot_1", "A1"] {
            assert!(valid_agent_id(ok), "{ok}");
        }
        for bad in [
            "",
            "-lead",
            ".dot",
            "a/b",
            "a b",
            "a=b",
            "a;b",
            &"x".repeat(65),
        ] {
            assert!(!valid_agent_id(bad), "{bad}");
        }
    }

    #[test]
    fn credential_fingerprint_is_the_sha256_hex() {
        let fp = credential_sha256("s3cret");
        assert_eq!(fp.len(), 64);
        assert!(fp.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(fp, credential_sha256("s3cret"));
        assert_ne!(fp, credential_sha256("other"));
    }

    #[test]
    fn limits_norway_block_parses_through_the_one_grammar() {
        let doc: LimitsDoc =
            serde_norway::from_str("cpu_seconds: 10\nmemory: 64M\nwall_seconds: 5\n").unwrap();
        let b = limits_from_doc(&doc).unwrap();
        assert_eq!(b.cpu_seconds, Some(10));
        assert_eq!(b.memory_bytes, Some(64 * 1024 * 1024));
        assert_eq!(b.wall_seconds, Some(5));
        assert_eq!(b.processes, None);
        let doc: LimitsDoc = serde_norway::from_str("memory: 1024\n").unwrap();
        assert_eq!(limits_from_doc(&doc).unwrap().memory_bytes, Some(1024));
        let doc: LimitsDoc = serde_norway::from_str("memory: 12X\n").unwrap();
        assert!(limits_from_doc(&doc).unwrap_err().contains("unknown unit"));
        let doc: LimitsDoc = serde_norway::from_str("cpu_seconds: 0\n").unwrap();
        assert!(limits_from_doc(&doc).unwrap_err().contains("positive"));
    }

    #[test]
    fn identity_from_env_is_unmanaged_without_an_id_and_malformed_ids_fail_closed() {
        let none = AgentIdentity::from_env(|_| None).unwrap();
        assert!(none.is_none());
        let empty = AgentIdentity::from_env(|k| (k == AGENT_ID_ENV).then(String::new)).unwrap();
        assert!(empty.is_none());
        let err = AgentIdentity::from_env(|k| (k == AGENT_ID_ENV).then(|| "bad id".to_string()))
            .unwrap_err();
        assert!(err.contains("not a valid agent id"), "{err}");
        let id = AgentIdentity::from_env(|k| match k {
            AGENT_ID_ENV => Some("bot-1".to_string()),
            AGENT_CREDENTIAL_ENV => Some("tok".to_string()),
            _ => None,
        })
        .unwrap()
        .unwrap();
        assert_eq!(id.id, "bot-1");
        assert_eq!(id.credential_fingerprint(), Some(credential_sha256("tok")));
        let tag = AgentTag::of(Some(&id));
        assert_eq!(tag.id, "bot-1");
        assert_eq!(tag.credential, credential_sha256("tok"));
        assert_eq!(AgentTag::of(None), AgentTag::none());
    }
}
