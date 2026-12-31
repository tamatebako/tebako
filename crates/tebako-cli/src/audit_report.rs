//! `tebako audit report` (tebako#1397): the offline auditor report.
//!
//! Reads one journal (the spec 40 ledger), verifies it against the local
//! seal or an explicit `--anchor <log>` checkpoint log, and renders the
//! runs, installs, upgrades, signature verifications, policy hashes and
//! anchor status as schema-versioned JSON, HTML or plain text. With a
//! signing key the report is signed classical + PQC (`tebako-pkg::sign`,
//! the one signing lane) with a `.sha256` sidecar; `tebako audit report
//! verify <file>` re-checks the sidecar and the signatures offline.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};
use tebako_json::Value;

use crate::agent;
use crate::audit::{self, Ledger, Record};
use crate::audit_event;
use crate::error::TebakoError;
use crate::receipt::{RunReceipt, EVENT as RECEIPT_EVENT};

const SCHEMA_KEY: &str = "audit_report_schema";
const SCHEMA_VERSION: u64 = 1;
const VERIFY_SCHEMA_KEY: &str = "audit_report_verify_schema";
const EX_USAGE: i32 = 64;
const EX_TEBAKO_IO: i32 = 74;
const EX_TEBAKO_SIGNATURE: i32 = 71;
const EX_TEBAKO_LEDGER: i32 = tpkg::EX_TEBAKO_LEDGER;

const USAGE: &str = "usage: tebako audit report [--format json|html|txt] [--since <t>] [--until <t>] [--agent <id>] [--anchor <log>] [--out <file>] [--journal <path>] [--strict] [--key <keyid> | --key-file <path>] [--pqc-key <keyid> | --pqc-key-file <path>] | tebako audit report verify <report-file> [--json]";

const INSTALL_EVENTS: &[&str] = &[
    "payload-installed",
    "payload-uninstalled",
    "runtime-own-install",
    "runtime-own-shim",
    "profile-applied",
    "runtime-own-uninstall",
    "bundle-installed",
    "bundle-staged",
    "origin-rebind",
    "registry-row-retired",
    "registry-key-pinned",
    "payload-cache-kept",
    "yank-refused",
    "yank-skip",
    "yank-bypass",
    "yank-installed-warning",
];

const UPGRADE_EVENTS: &[&str] = &["bundle-upgraded", "self-update"];

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message.into(), code)
}

fn s(v: &str) -> Value {
    Value::String(v.to_string())
}
fn n(v: impl ToString) -> Value {
    Value::Number(v.to_string())
}
fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Object(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn sha256_hex(bytes: &[u8]) -> String {
    let d: [u8; 32] = Sha256::digest(bytes).into();
    let mut out = String::with_capacity(64);
    for b in d {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ------------------------------------------------------------------ parse

#[derive(Default)]
struct ReportRequest {
    format: Option<String>,
    since: Option<u64>,
    until: Option<u64>,
    agent: Option<String>,
    anchor: Option<PathBuf>,
    out: Option<PathBuf>,
    journal: Option<PathBuf>,
    strict: bool,
    keyid: Option<String>,
    key_file: Option<PathBuf>,
    pqc_keyid: Option<String>,
    pqc_key_file: Option<PathBuf>,
}

impl ReportRequest {
    fn signing_requested(&self) -> bool {
        self.keyid.is_some() || self.key_file.is_some()
    }
    fn pqc_requested(&self) -> bool {
        self.pqc_keyid.is_some() || self.pqc_key_file.is_some()
    }
}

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

// ------------------------------------------------------------------- run

pub fn run(args: &[String]) -> Result<(), TebakoError> {
    if args.first().map(String::as_str) == Some("verify") {
        return run_verify(&args[1..]);
    }
    let mut req = ReportRequest::default();
    let mut json_alias = false;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].clone();
        if arg == "--json" {
            json_alias = true;
            i += 1;
            continue;
        }
        let (flag, _) = match arg.split_once('=') {
            Some((f, _)) if f.starts_with("--") => (f, ()),
            _ => (arg.as_str(), ()),
        };
        match flag {
            "--format" => {
                req.format = Some(value_of(args, &mut i, "--format")?);
            }
            "--since" => {
                let raw = value_of(args, &mut i, "--since")?;
                req.since = Some(audit::parse_time(&raw)?);
            }
            "--until" => {
                let raw = value_of(args, &mut i, "--until")?;
                req.until = Some(audit::parse_time(&raw)?);
            }
            "--agent" => {
                let raw = value_of(args, &mut i, "--agent")?;
                if !agent::valid_agent_id(&raw) {
                    return Err(err(
                        EX_USAGE,
                        format!(
                            "--agent {raw:?} is not a valid agent id ([A-Za-z0-9][A-Za-z0-9._-]{{0,63}}) ({USAGE})"
                        ),
                    ));
                }
                req.agent = Some(raw);
            }
            "--anchor" => req.anchor = Some(PathBuf::from(value_of(args, &mut i, "--anchor")?)),
            "--out" => req.out = Some(PathBuf::from(value_of(args, &mut i, "--out")?)),
            "--journal" => req.journal = Some(PathBuf::from(value_of(args, &mut i, "--journal")?)),
            "--key" => req.keyid = Some(value_of(args, &mut i, "--key")?),
            "--key-file" => {
                req.key_file = Some(PathBuf::from(value_of(args, &mut i, "--key-file")?))
            }
            "--pqc-key" => req.pqc_keyid = Some(value_of(args, &mut i, "--pqc-key")?),
            "--pqc-key-file" => {
                req.pqc_key_file = Some(PathBuf::from(value_of(args, &mut i, "--pqc-key-file")?))
            }
            "--strict" => req.strict = true,
            other => {
                return Err(err(
                    EX_USAGE,
                    format!("unknown audit report option '{other}' ({USAGE})"),
                ))
            }
        }
        i += 1;
    }
    let mut format = req.format.clone().unwrap_or_else(|| {
        if json_alias {
            "json".to_string()
        } else {
            "txt".to_string()
        }
    });
    if json_alias && req.format.is_some() && format != "json" {
        return Err(err(
            EX_USAGE,
            format!("--json selects the JSON format, conflicting with --format {format}"),
        ));
    }
    if json_alias {
        format = "json".to_string();
    }
    if !matches!(format.as_str(), "json" | "html" | "txt") {
        return Err(err(
            EX_USAGE,
            format!("unknown audit report format '{format}' — use json, html or txt ({USAGE})"),
        ));
    }
    if req.pqc_requested() && !req.signing_requested() {
        return Err(err(
            EX_USAGE,
            format!(
                "--pqc-key/--pqc-key-file require --key/--key-file — the PQC arm rides a signed report ({USAGE})"
            ),
        ));
    }
    if req.signing_requested() && req.out.is_none() {
        return Err(err(
            EX_USAGE,
            format!("signing the report needs --out <file> (the .asc/.pqc.asc arms sit beside it) ({USAGE})"),
        ));
    }

    let journal = audit::resolve_journal(req.journal.clone())?;
    let ledger = Ledger::read(&journal)?;
    if req.strict && !ledger.malformed.is_empty() {
        let first = &ledger.malformed[0];
        return Err(err(
            EX_TEBAKO_LEDGER,
            format!(
                "the audit journal holds {} unparseable line(s); the first is line {}: {}",
                ledger.malformed.len(),
                first.line,
                first.raw
            ),
        ));
    }

    let query = audit::Query {
        since: req.since,
        until: req.until,
        ..Default::default()
    };
    let mut selected = query.select(&ledger);
    if let Some(id) = &req.agent {
        // `--agent <id>`: the identity's own records — every record whose
        // `agent=` is the id, plus the global halt/resume controls, which
        // govern every identity.
        selected.retain(|r| {
            r.fields.get("agent").map(String::as_str) == Some(id.as_str())
                || matches!(r.event.as_str(), agent::EVENT_HALT | agent::EVENT_RESUME)
        });
    }

    let keyring = match tfs::journal::tebako_home_dir() {
        Some(hv) => tebako_signer::verification_keyring(&hv).unwrap_or_default(),
        None => Vec::new(),
    };
    let rv = audit::verify_for_report(&journal, &ledger, req.anchor.as_deref())?;
    let v = &rv.verification;

    // Resolve the signing keys up front so the document can name the arms
    // it is about to carry.
    let mut home_for_sign: Option<PathBuf> = None;
    let mut signer_keyid: Option<String> = None;
    let mut signer_pqc_keyid: Option<String> = None;
    if req.signing_requested() {
        let home = tfs::journal::tebako_home_dir().ok_or_else(|| {
            err(
                EX_TEBAKO_IO,
                "no tebako home resolves for the signing key (set TEBAKO_HOME)",
            )
        })?;
        let press = tebako_pkg::sign::resolve_signing_key(
            req.keyid.as_deref(),
            req.key_file.as_deref(),
            &home,
        )
        .map_err(|e| err(EX_TEBAKO_SIGNATURE, e))?;
        let pqc_key = if req.pqc_requested() {
            Some(
                tebako_pkg::sign::resolve_signing_key(
                    req.pqc_keyid.as_deref(),
                    req.pqc_key_file.as_deref(),
                    &home,
                )
                .map_err(|e| err(EX_TEBAKO_SIGNATURE, e))?,
            )
        } else {
            None
        };
        let pqc_arm = match &pqc_key {
            Some(k) => tebako_signer::pqc::pqc_arm_fingerprint(&k.secret_key)
                .map_err(|e| err(EX_TEBAKO_SIGNATURE, e.to_string()))?,
            None => tebako_signer::pqc::pqc_arm_fingerprint(&press.secret_key)
                .map_err(|e| err(EX_TEBAKO_SIGNATURE, e.to_string()))?,
        };
        if req.pqc_requested() && pqc_arm.is_none() {
            return Err(err(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "a PQC signing key was supplied but this build cannot serve the PQC arm ({}) — refusing to emit a classical-only report",
                    tebako_signer::pqc::compiled_out_reason()
                ),
            ));
        }
        signer_keyid = Some(press.keyid_hex());
        signer_pqc_keyid = if pqc_arm.is_some() {
            Some(
                pqc_key
                    .map(|k| k.keyid_hex())
                    .unwrap_or_else(|| press.keyid_hex()),
            )
        } else {
            None
        };
        home_for_sign = Some(home);
    }

    // -- aggregation
    let mut problems: Vec<Value> = Vec::new();
    let mut runs: Vec<Value> = Vec::new();
    let mut installs: Vec<Value> = Vec::new();
    let mut upgrades: Vec<Value> = Vec::new();
    let mut verifications: Vec<Value> = Vec::new();
    let mut policy_map: BTreeMap<String, (String, u64)> = BTreeMap::new();
    let mut jail_denials: u64 = 0;
    // `--agent <id>` evidence counters (spec 51 §7).
    let mut agent_calls: u64 = 0;
    let mut agent_allowed: u64 = 0;
    let mut agent_denials: u64 = 0;
    let mut agent_reasons: BTreeMap<String, u64> = BTreeMap::new();
    let mut agent_credentials: BTreeMap<String, u64> = BTreeMap::new();
    let mut agent_tools: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut agent_receipts: u64 = 0;
    let mut agent_receipts_signed: u64 = 0;
    let mut agent_receipts_valid: u64 = 0;
    let mut agent_revocations: u64 = 0;
    let mut agent_restores: u64 = 0;
    let mut agent_halts: u64 = 0;
    let mut agent_resumes: u64 = 0;
    for rec in &selected {
        if rec.event == "jail-deny" {
            jail_denials += 1;
        }
        if rec.event == "mcp-call" {
            agent_calls += 1;
            let decision = rec.fields.get("decision").map(String::as_str).unwrap_or(
                if rec
                    .fields
                    .get("exit")
                    .map(String::as_str)
                    .is_some_and(|e| e != "-")
                {
                    "allow"
                } else {
                    "deny"
                },
            );
            let denied = decision != "allow";
            if denied {
                agent_denials += 1;
                let reason = rec
                    .fields
                    .get("reason")
                    .cloned()
                    .unwrap_or_else(|| "-".to_string());
                *agent_reasons.entry(reason).or_insert(0) += 1;
            } else {
                agent_allowed += 1;
            }
            let tool = rec
                .fields
                .get("tool")
                .cloned()
                .unwrap_or_else(|| "-".to_string());
            let entry = agent_tools.entry(tool).or_insert((0, 0));
            entry.0 += 1;
            if denied {
                entry.1 += 1;
            }
            let credential = rec
                .fields
                .get("credential")
                .cloned()
                .unwrap_or_else(|| "-".to_string());
            *agent_credentials.entry(credential).or_insert(0) += 1;
        } else if rec.event == agent::EVENT_REVOKE {
            agent_revocations += 1;
        } else if rec.event == agent::EVENT_RESTORE {
            agent_restores += 1;
        } else if rec.event == agent::EVENT_HALT {
            agent_halts += 1;
        } else if rec.event == agent::EVENT_RESUME {
            agent_resumes += 1;
        }
        if let Some(policy) = rec
            .fields
            .get("jail")
            .or_else(|| rec.fields.get("jail_policy"))
            .or_else(|| rec.fields.get("policy"))
            .filter(|p| !p.is_empty() && p.as_str() != "-")
        {
            let policy = crate::replay::decode_value(policy).unwrap_or_else(|_| policy.clone());
            let digest = rec
                .fields
                .get("jail_sha256")
                .filter(|h| h.len() == 64)
                .cloned()
                .unwrap_or_else(|| sha256_hex(policy.as_bytes()));
            let entry = policy_map.entry(digest).or_insert_with(|| (policy, 0));
            entry.1 += 1;
        }
        if rec.event == RECEIPT_EVENT {
            match RunReceipt::parse(rec) {
                Ok(r) => {
                    let sig = r.verify_signature(&keyring);
                    if req.agent.is_some() {
                        agent_receipts += 1;
                        if r.signed() {
                            agent_receipts_signed += 1;
                        }
                        if sig == "valid" {
                            agent_receipts_valid += 1;
                        }
                    }
                    runs.push(obj(vec![
                        ("line", n(rec.line)),
                        ("ts", n(r.ts)),
                        ("argv", Value::Array(r.argv.iter().map(|a| s(a)).collect())),
                        ("package", s(&r.package)),
                        ("package_sha256", s(&r.package_sha256)),
                        ("package_bytes", n(r.package_bytes)),
                        ("runtime_ref", s(&r.runtime_ref)),
                        ("runtime_sha256", s(&r.runtime_sha256)),
                        ("jail", s(&r.jail)),
                        ("jail_sha256", s(&r.jail_sha256)),
                        (
                            "profile",
                            r.profile.as_deref().map(s).unwrap_or(Value::Null),
                        ),
                        (
                            "profile_sha256",
                            r.profile_sha256.as_deref().map(s).unwrap_or(Value::Null),
                        ),
                        ("exit_code", n(r.exit_code)),
                        ("stdout_sha256", s(&r.stdout_sha256)),
                        ("stdout_bytes", n(r.stdout_bytes)),
                        ("stderr_sha256", s(&r.stderr_sha256)),
                        ("stderr_bytes", n(r.stderr_bytes)),
                        ("airgap", Value::Bool(r.airgap)),
                        ("agent", r.agent.as_deref().map(s).unwrap_or(Value::Null)),
                        ("signer", if r.signed() { s(&r.key) } else { Value::Null }),
                        ("signature", s(sig)),
                    ]));
                }
                Err(e) => problems.push(obj(vec![
                    ("line", n(rec.line)),
                    ("kind", s("run-receipt")),
                    ("detail", s(&e)),
                ])),
            }
            continue;
        }
        if INSTALL_EVENTS.contains(&rec.event.as_str()) {
            installs.push(record_doc(rec));
        }
        if UPGRADE_EVENTS.contains(&rec.event.as_str()) || rec.event.contains("upgrade") {
            upgrades.push(record_doc(rec));
        }
        let class = audit_event::event_class(&rec.event, &rec.fields);
        if class == "verify" || class == "trust" {
            verifications.push(obj(vec![
                ("line", n(rec.line)),
                ("ts", n(rec.ts)),
                ("event", s(&rec.event)),
                ("signer", field_or_null(rec, "signer")),
                ("verdict", field_or_null(rec, "verdict")),
                ("fields", fields_doc(rec)),
            ]));
        }
    }
    let policy_hashes: Vec<Value> = policy_map
        .into_iter()
        .map(|(digest, (policy, count))| {
            obj(vec![
                ("sha256", s(&digest)),
                ("policy", s(&policy)),
                ("observations", n(count)),
            ])
        })
        .collect();

    let agent_evidence: Option<Value> = match &req.agent {
        None => None,
        Some(id) => {
            let home = tfs::journal::tebako_home_dir();
            let policy = home.as_deref().and_then(|h| agent::load_policy(h, id).ok());
            let revoked_reason = home.as_deref().and_then(|h| agent::revoked(h, id));
            let halted_reason = home.as_deref().and_then(agent::halted);
            let policy_doc = match &policy {
                Some(p) => obj(vec![
                    ("id", s(&p.id)),
                    (
                        "description",
                        p.description.as_deref().map(s).unwrap_or(Value::Null),
                    ),
                    ("credential_sha256", s(&p.credential_sha256)),
                    (
                        "tools",
                        Value::Array(p.tools.iter().map(|t| s(t)).collect()),
                    ),
                    (
                        "limits",
                        obj(vec![
                            (
                                "cpu_seconds",
                                p.limits.cpu_seconds.map(n).unwrap_or(Value::Null),
                            ),
                            (
                                "memory",
                                p.limits.memory_bytes.map(n).unwrap_or(Value::Null),
                            ),
                            (
                                "processes",
                                p.limits.processes.map(n).unwrap_or(Value::Null),
                            ),
                            (
                                "wall_seconds",
                                p.limits.wall_seconds.map(n).unwrap_or(Value::Null),
                            ),
                            (
                                "spec",
                                s(&if p.limits.is_empty() {
                                    "-".to_string()
                                } else {
                                    p.limits.to_spec()
                                }),
                            ),
                        ]),
                    ),
                ]),
                None => Value::Null,
            };
            let bounds_hits = *agent_reasons.get("bounds").unwrap_or(&0);
            let allowlist_denials = *agent_reasons.get("allowlist").unwrap_or(&0);
            let sealed_ok = v.outcome == audit::Outcome::Sealed && v.signature != "invalid";
            let tampered = v.outcome == audit::Outcome::Tampered || v.signature == "invalid";
            let credentials_ok = policy.as_ref().is_some_and(|p| {
                agent_credentials.len() == 1 && agent_credentials.contains_key(&p.credential_sha256)
            });
            let recorded_credentials: Vec<&str> =
                agent_credentials.keys().map(String::as_str).collect();
            let item =
                |id: &str, framework: &str, title: &str, status: &str, evidence: String| -> Value {
                    obj(vec![
                        ("id", s(id)),
                        ("framework", s(framework)),
                        ("item", s(title)),
                        ("status", s(status)),
                        ("evidence", s(&evidence)),
                    ])
                };
            let ncsc = "UK NCSC agentic-AI guidance";
            let ai_act = "EU AI Act";
            let ncsc1 = if agent_calls == 0 {
                item(
                    "NCSC-1",
                    ncsc,
                    "Unique, attributable per-agent identity and credential",
                    "not-exercised",
                    format!("no mcp-call record carries agent={id} in the selected window"),
                )
            } else if credentials_ok {
                item(
                    "NCSC-1",
                    ncsc,
                    "Unique, attributable per-agent identity and credential",
                    "satisfied",
                    format!(
                        "{agent_calls} of {agent_calls} mcp-call record(s) carry agent={id} and credential={} matching the policy's credential_sha256",
                        policy.as_ref().map(|p| p.credential_sha256.as_str()).unwrap_or("-")
                    ),
                )
            } else {
                item(
                    "NCSC-1",
                    ncsc,
                    "Unique, attributable per-agent identity and credential",
                    "gap",
                    format!(
                        "mcp-call credentials recorded: [{}]; the policy expects {}",
                        recorded_credentials.join(","),
                        policy
                            .as_ref()
                            .map(|p| p.credential_sha256.clone())
                            .unwrap_or_else(|| "no readable policy document".to_string())
                    ),
                )
            };
            let ncsc2 = match &policy {
                None => item(
                    "NCSC-2",
                    ncsc,
                    "Deny-by-default tool authorisation (per-agent allowlist)",
                    "gap",
                    format!(
                        "no readable policy document for '{id}' under the tebako home — the allowlist is not attested"
                    ),
                ),
                Some(p) if p.allows_all() => item(
                    "NCSC-2",
                    ncsc,
                    "Deny-by-default tool authorisation (per-agent allowlist)",
                    "partial",
                    format!(
                        "the policy allows every tool (tools: *) with {allowlist_denials} allowlist refusal(s) — author an explicit tool list for least privilege"
                    ),
                ),
                Some(p) => item(
                    "NCSC-2",
                    ncsc,
                    "Deny-by-default tool authorisation (per-agent allowlist)",
                    "satisfied",
                    format!(
                        "deny-by-default allowlist [{}]; {agent_calls} call(s): {agent_allowed} allowed, {agent_denials} denied, {allowlist_denials} for tools outside the allowlist",
                        p.tools.join(",")
                    ),
                ),
            };
            let ncsc3 = match &policy {
                None => item(
                    "NCSC-3",
                    ncsc,
                    "Least-privilege capability upper bounds (tighten-only)",
                    "gap",
                    "no readable policy document — no agent-side capability ceiling is attested".to_string(),
                ),
                Some(p) if !p.limits.is_empty() || bounds_hits > 0 => item(
                    "NCSC-3",
                    ncsc,
                    "Least-privilege capability upper bounds (tighten-only)",
                    "satisfied",
                    format!(
                        "agent limits: {}; {bounds_hits} bounds refusal(s) recorded — every limit may only tighten the payload's declared bounds and is refused by name otherwise",
                        p.limits.to_spec()
                    ),
                ),
                Some(_) => item(
                    "NCSC-3",
                    ncsc,
                    "Least-privilege capability upper bounds (tighten-only)",
                    "partial",
                    format!(
                        "calls ran inside the payload's declared bounds; the policy declares no tighter agent limits and no bounds refusal was recorded ({bounds_hits} bounds hit(s))"
                    ),
                ),
            };
            let currently_revoked = revoked_reason.is_some();
            let ncsc4 = if currently_revoked || agent_revocations > 0 {
                item(
                    "NCSC-4",
                    ncsc,
                    "Emergency shutdown — identity revocation and global halt",
                    "satisfied",
                    format!(
                        "revocation lock {}; {agent_revocations} agent-revoke, {agent_restores} agent-restore, {agent_halts} agent-halt, {agent_resumes} agent-resume record(s); the gateway re-checks the lock on every call",
                        if currently_revoked { "present" } else { "absent" }
                    ),
                )
            } else {
                item(
                    "NCSC-4",
                    ncsc,
                    "Emergency shutdown — identity revocation and global halt",
                    "partial",
                    format!(
                        "the kill switch is available (`tebako agent revoke {id}`, `tebako agent halt`); no revocation recorded in this window (lock absent, {agent_halts} halt record(s))"
                    ),
                )
            };
            let ncsc5 = if tampered {
                item(
                    "NCSC-5",
                    ncsc,
                    "Comprehensive, tamper-evident audit logging of tool calls",
                    "gap",
                    format!(
                        "the journal anchor failed: outcome={} signature={}",
                        v.outcome.as_str(),
                        v.signature
                    ),
                )
            } else if sealed_ok {
                item(
                    "NCSC-5",
                    ncsc,
                    "Comprehensive, tamper-evident audit logging of tool calls",
                    "satisfied",
                    format!(
                        "journal anchored (outcome={}, signature={}); {agent_calls} mcp-call record(s); {} malformed line(s) in the ledger",
                        v.outcome.as_str(),
                        v.signature,
                        ledger.malformed.len()
                    ),
                )
            } else {
                item(
                    "NCSC-5",
                    ncsc,
                    "Comprehensive, tamper-evident audit logging of tool calls",
                    "partial",
                    format!(
                        "the journal is unsealed — the {agent_calls} mcp-call record(s) are present but not tamper-evident; run `tebako audit --seal`"
                    ),
                )
            };
            let ai12 = if agent_calls == 0 {
                item(
                    "EU-AI-ACT-12",
                    ai_act,
                    "Article 12 — record-keeping (automatic logging)",
                    "not-exercised",
                    format!("no mcp-call record carries agent={id} in the selected window"),
                )
            } else if sealed_ok && ledger.malformed.is_empty() {
                item(
                    "EU-AI-ACT-12",
                    ai_act,
                    "Article 12 — record-keeping (automatic logging)",
                    "satisfied",
                    format!(
                        "{agent_calls} tool-call record(s) retained in the anchored ledger (outcome={}); 0 malformed lines",
                        v.outcome.as_str()
                    ),
                )
            } else {
                item(
                    "EU-AI-ACT-12",
                    ai_act,
                    "Article 12 — record-keeping (automatic logging)",
                    "partial",
                    format!(
                        "{agent_calls} tool-call record(s) retained; anchor outcome={}, {} malformed line(s) — seal the journal and keep the ledger intact for retention",
                        v.outcome.as_str(),
                        ledger.malformed.len()
                    ),
                )
            };
            let ai14 = if agent_receipts == 0 {
                item(
                    "EU-AI-ACT-14",
                    ai_act,
                    "Article 14 — human oversight (signed receipts, revocable authority)",
                    "not-exercised",
                    format!(
                        "no run-receipt attributed to '{id}' in the selected window; {agent_revocations} revocation record(s) record operator control"
                    ),
                )
            } else if agent_receipts_valid == agent_receipts {
                item(
                    "EU-AI-ACT-14",
                    ai_act,
                    "Article 14 — human oversight (signed receipts, revocable authority)",
                    "satisfied",
                    format!(
                        "{agent_receipts} signed run receipt(s), all {agent_receipts_valid} verified against the trusted keyring; {agent_revocations} revocation record(s)"
                    ),
                )
            } else {
                item(
                    "EU-AI-ACT-14",
                    ai_act,
                    "Article 14 — human oversight (signed receipts, revocable authority)",
                    "partial",
                    format!(
                        "{agent_receipts} run receipt(s): {agent_receipts_signed} signed, {agent_receipts_valid} verified — sign receipts with a key in the trusted keyring"
                    ),
                )
            };
            Some(obj(vec![
                ("agent", s(id)),
                ("policy", policy_doc),
                ("revoked", Value::Bool(revoked_reason.is_some())),
                (
                    "revoked_reason",
                    revoked_reason.as_deref().map(s).unwrap_or(Value::Null),
                ),
                ("halted", Value::Bool(halted_reason.is_some())),
                (
                    "halted_reason",
                    halted_reason.as_deref().map(s).unwrap_or(Value::Null),
                ),
                ("calls", n(agent_calls)),
                ("allowed", n(agent_allowed)),
                ("denials", n(agent_denials)),
                ("bounds_hits", n(bounds_hits)),
                ("allowlist_denials", n(allowlist_denials)),
                (
                    "denials_by_reason",
                    Value::Object(
                        agent_reasons
                            .iter()
                            .map(|(k, c)| (k.clone(), n(c)))
                            .collect(),
                    ),
                ),
                (
                    "tools",
                    Value::Array(
                        agent_tools
                            .iter()
                            .map(|(tool, (calls, denials))| {
                                obj(vec![
                                    ("tool", s(tool)),
                                    ("calls", n(calls)),
                                    ("denials", n(denials)),
                                ])
                            })
                            .collect(),
                    ),
                ),
                ("receipts", n(agent_receipts)),
                ("receipts_signed", n(agent_receipts_signed)),
                ("receipts_valid", n(agent_receipts_valid)),
                ("revocations", n(agent_revocations)),
                ("restores", n(agent_restores)),
                ("halts", n(agent_halts)),
                ("resumes", n(agent_resumes)),
                (
                    "ncsc_checklist",
                    Value::Array(vec![ncsc1, ncsc2, ncsc3, ncsc4, ncsc5, ai12, ai14]),
                ),
            ]))
        }
    };

    let anchor_doc = anchor_doc(&rv, req.anchor.as_deref());
    let proved = [
        "the journal's records match the chained digest and the verifying seal / anchored checkpoint (or the report states the ledger is unsealed)".to_string(),
        "each signed run receipt's detached signature verifies against this host's trusted keyring under the receipt's canonical payload".to_string(),
        "the listed runs bind argv, package digest, runtime digest, jail policy digest, profile digest, exit code and stdout/stderr sha256 + byte counts".to_string(),
        "the listed installs, upgrades and signature verifications are exactly the matching journal records, in file order".to_string(),
    ];
    let not_proved = [
        "an unsealed or unsigned journal can be rewritten and re-sealed by anyone with write access to the host — the report proves integrity only against the anchor/seal it verified against".to_string(),
        "the journal proves what the tebako surfaces recorded, not what the payload did outside an interposed/jailed surface (statically linked binaries and raw syscalls are the documented jail boundary)".to_string(),
        "timestamps come from the writing host's clock (unix seconds); wall-clock correctness is not proved".to_string(),
        "a compromised host or a compromised signing key defeats the cryptographic evidence; key custody is the operator's".to_string(),
        "output digests bind the bytes tebako observed on stdout/stderr; they do not attest to side effects on other channels".to_string(),
    ];

    let signing_doc = signing_doc(&req, signer_keyid.as_deref(), signer_pqc_keyid.as_deref());

    let mut doc_members: Vec<(&str, Value)> = vec![
        (SCHEMA_KEY, n(SCHEMA_VERSION)),
        ("generated_at", s(&audit_event::rfc3339_utc(unix_now()))),
        (
            "generator",
            obj(vec![
                ("name", s("tebako")),
                ("version", s(env!("CARGO_PKG_VERSION"))),
            ]),
        ),
        ("journal", s(&journal.display().to_string())),
        (
            "window",
            obj(vec![
                ("since", req.since.map(n).unwrap_or(Value::Null)),
                ("until", req.until.map(n).unwrap_or(Value::Null)),
            ]),
        ),
        (
            "totals",
            obj(vec![
                ("lines", n(ledger.lines.len())),
                ("records", n(ledger.records.len())),
                ("malformed", n(ledger.malformed.len())),
                ("selected", n(selected.len())),
                ("runs", n(runs.len())),
                ("installs", n(installs.len())),
                ("upgrades", n(upgrades.len())),
                ("signature_verifications", n(verifications.len())),
                ("policy_hashes", n(policy_hashes.len())),
                ("jail_denials", n(jail_denials)),
            ]),
        ),
        (
            "anchor",
            obj(vec![
                (
                    "mode",
                    s(if req.anchor.is_some() {
                        "anchor-log"
                    } else if v.outcome == audit::Outcome::Unsealed {
                        "none"
                    } else {
                        "seal"
                    }),
                ),
                (
                    "anchor_log",
                    req.anchor
                        .as_ref()
                        .map(|p| s(&p.display().to_string()))
                        .unwrap_or(Value::Null),
                ),
                ("outcome", s(v.outcome.as_str())),
                (
                    "verified",
                    Value::Bool(v.outcome == audit::Outcome::Sealed && v.signature != "invalid"),
                ),
                ("finding", v.finding.map(s).unwrap_or(Value::Null)),
                ("detail", s(&v.detail)),
                ("sealed_lines", n(v.sealed_lines)),
                ("tail", n(v.tail)),
                ("head", s(&v.head)),
                ("seal_ts", n(v.seal_ts)),
                ("signer", v.signer.as_deref().map(s).unwrap_or(Value::Null)),
                ("signature", s(v.signature)),
                (
                    "divergence",
                    match v.divergence {
                        Some((from, to)) => obj(vec![("from_line", n(from)), ("to_line", n(to))]),
                        None => Value::Null,
                    },
                ),
                ("anchor_detail", anchor_doc),
            ]),
        ),
        ("runs", Value::Array(runs)),
        ("installs", Value::Array(installs)),
        ("upgrades", Value::Array(upgrades)),
        ("signature_verifications", Value::Array(verifications)),
        ("policy_hashes", Value::Array(policy_hashes)),
        (
            "malformed",
            Value::Array(
                ledger
                    .malformed
                    .iter()
                    .map(|m| obj(vec![("line", n(m.line)), ("raw", s(&m.raw))]))
                    .collect(),
            ),
        ),
        ("problems", Value::Array(problems)),
        (
            "proved",
            Value::Array(proved.iter().map(|p| s(p)).collect()),
        ),
        (
            "not_proved",
            Value::Array(not_proved.iter().map(|p| s(p)).collect()),
        ),
        ("signing", signing_doc),
    ];
    if let Some(evidence) = agent_evidence {
        doc_members.push(("agent_evidence", evidence));
    }
    let doc = obj(doc_members);

    let rendered = match format.as_str() {
        "json" => format!("{}\n", tebako_json::to_string(&doc)),
        "html" => render_html(&doc),
        _ => render_txt(&doc),
    };

    if let Some(out) = &req.out {
        write_report(out, rendered.as_bytes())?;
        let digest = sha256_hex(rendered.as_bytes());
        let sidecar = sidecar_path(out);
        let base = out
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_else(|| out.display().to_string());
        std::fs::write(&sidecar, format!("{digest}  {base}\n")).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot write the report sidecar {}: {e}", sidecar.display()),
            )
        })?;
        if req.signing_requested() {
            let home = home_for_sign.as_deref().expect("resolved with the key");
            let outcome = tebako_pkg::sign::sign_files(
                home,
                &tebako_pkg::sign::SignSpec {
                    keyid: req.keyid.as_deref(),
                    key_file: req.key_file.as_deref(),
                    pqc_keyid: req.pqc_keyid.as_deref(),
                    pqc_key_file: req.pqc_key_file.as_deref(),
                    no_sums: true,
                    sums_dir: None,
                    passphrase: None,
                    artifacts: std::slice::from_ref(out),
                    pqc_profile: None,
                    require_pqc_only: false,
                },
            )
            .map_err(|e| err(EX_TEBAKO_SIGNATURE, e))?;
            if Some(&outcome.keyid) != signer_keyid.as_ref()
                || outcome.pqc_keyid != signer_pqc_keyid
            {
                return Err(err(
                    EX_TEBAKO_SIGNATURE,
                    "the report signature used a different key than the report names",
                ));
            }
            if req.pqc_requested() && outcome.pqc_keyid.is_none() {
                return Err(err(
                    EX_TEBAKO_SIGNATURE,
                    format!(
                        "a PQC signing key was supplied but this build cannot serve the PQC arm ({}) — refusing to emit a classical-only report",
                        tebako_signer::pqc::compiled_out_reason()
                    ),
                ));
            }
            eprintln!(
                "tebako: signed report {} (keyid {}; pqc {}) + .sha256 sidecar {}",
                out.display(),
                outcome.keyid,
                outcome.pqc_keyid.as_deref().unwrap_or("none"),
                sidecar.display()
            );
        } else {
            eprintln!(
                "tebako: WARNING: audit report written WITHOUT a signature — the .sha256 sidecar detects edits, not forgery (supply --key <keyid> or --key-file <path>)"
            );
        }
    } else {
        print!("{rendered}");
    }

    if v.outcome == audit::Outcome::Tampered || v.signature == "invalid" {
        let forged_anchor = req.anchor.is_some()
            && (v.signature == "invalid"
                || v.finding == Some(crate::journal_anchor::FINDING_ANCHOR_SIGNATURE_INVALID));
        let code = if forged_anchor {
            EX_TEBAKO_SIGNATURE
        } else {
            EX_TEBAKO_LEDGER
        };
        let finding = v.finding.unwrap_or("tampered");
        return Err(err(
            code,
            format!("{}: {}: {}", journal.display(), finding, v.detail),
        ));
    }
    Ok(())
}

fn field_or_null(rec: &Record, key: &str) -> Value {
    rec.fields.get(key).map(|v| s(v)).unwrap_or(Value::Null)
}

fn fields_doc(rec: &Record) -> Value {
    Value::Object(
        rec.fields
            .iter()
            .filter(|(k, _)| k.as_str() != "event")
            .map(|(k, v)| (k.clone(), s(v)))
            .collect(),
    )
}

fn record_doc(rec: &Record) -> Value {
    obj(vec![
        ("line", n(rec.line)),
        ("ts", n(rec.ts)),
        ("event", s(&rec.event)),
        ("name", field_or_null(rec, "name")),
        ("version", field_or_null(rec, "version")),
        ("sha256", field_or_null(rec, "sha256")),
        ("fields", fields_doc(rec)),
    ])
}

fn anchor_doc(rv: &audit::ReportVerification, anchor_log: Option<&Path>) -> Value {
    match (&rv.anchor, anchor_log) {
        (Some(a), Some(_)) => obj(vec![
            ("log", s(&a.log.display().to_string())),
            ("checkpoints", n(a.heads)),
            ("seq", n(a.newest.seq)),
            ("ts", n(a.newest.ts)),
            ("root", s(&a.newest.root)),
            ("lines", n(a.newest.lines)),
            ("head", s(&a.newest.head)),
            ("prev", s(&a.newest.prev)),
            ("sound", Value::Bool(a.sound)),
            ("signature", s(a.signature)),
            ("finding", a.finding.map(s).unwrap_or(Value::Null)),
            ("detail", s(&a.detail)),
            (
                "problems",
                Value::Array(
                    a.problems
                        .iter()
                        .map(|p| obj(vec![("finding", s(p.finding)), ("detail", s(&p.detail))]))
                        .collect(),
                ),
            ),
        ]),
        _ => Value::Null,
    }
}

fn signing_doc(req: &ReportRequest, keyid: Option<&str>, pqc_keyid: Option<&str>) -> Value {
    if !req.signing_requested() {
        return obj(vec![
            ("signed", Value::Bool(false)),
            ("signer", Value::Null),
            (
                "unsigned_note",
                s("UNSIGNED — no signing key supplied (--key/--key-file); the .sha256 sidecar detects edits, not forgery"),
            ),
        ]);
    }
    let mut arms = Vec::new();
    if let Some(out) = &req.out {
        let name = out
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_else(|| out.display().to_string());
        arms.push(obj(vec![
            ("path", s(&format!("{name}.asc"))),
            ("arm", s("classical")),
            ("keyid", s(keyid.unwrap_or("-"))),
        ]));
        if let Some(pqc) = pqc_keyid {
            arms.push(obj(vec![
                ("path", s(&format!("{name}.pqc.asc"))),
                ("arm", s("pqc")),
                ("keyid", s(pqc)),
            ]));
        }
    }
    obj(vec![
        ("signed", Value::Bool(true)),
        (
            "signer",
            obj(vec![
                ("keyid", s(keyid.unwrap_or("-"))),
                ("pqc_keyid", pqc_keyid.map(s).unwrap_or(Value::Null)),
            ]),
        ),
        (
            "sidecar",
            req.out
                .as_ref()
                .map(|p| s(&sidecar_path(p).display().to_string()))
                .unwrap_or(Value::Null),
        ),
        ("arms", Value::Array(arms)),
    ])
}

fn sidecar_path(out: &Path) -> PathBuf {
    let name = out
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_else(|| out.display().to_string());
    out.with_file_name(format!("{name}.sha256"))
}

fn write_report(out: &Path, bytes: &[u8]) -> Result<(), TebakoError> {
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot create {}: {e}", parent.display()),
                )
            })?;
        }
    }
    std::fs::write(out, bytes).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot write the audit report {}: {e}", out.display()),
        )
    })
}

// -------------------------------------------------------------- rendering

fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.find(key)
}

fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    match get(v, key) {
        Some(Value::String(s)) => Some(s.as_str()),
        _ => None,
    }
}

fn i64_of(v: &Value, key: &str) -> Option<i64> {
    match get(v, key) {
        Some(Value::Number(s)) => s.parse().ok(),
        _ => None,
    }
}

fn u64_of(v: &Value, key: &str) -> Option<u64> {
    get(v, key).and_then(Value::as_u64)
}

fn array_of<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    match get(v, key) {
        Some(Value::Array(items)) => items.as_slice(),
        _ => &[],
    }
}

fn render_txt(doc: &Value) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "tebako audit report (audit_report_schema {})",
        u64_of(doc, "audit_report_schema").unwrap_or(0)
    );
    let _ = writeln!(
        out,
        "generated: {}",
        str_of(doc, "generated_at").unwrap_or("-")
    );
    let _ = writeln!(out, "journal:   {}", str_of(doc, "journal").unwrap_or("-"));
    let anchor = get(doc, "anchor").cloned().unwrap_or(Value::Null);
    let _ = writeln!(
        out,
        "anchor:    mode={} outcome={} verified={} finding={} signature={}",
        str_of(&anchor, "mode").unwrap_or("-"),
        str_of(&anchor, "outcome").unwrap_or("-"),
        get(&anchor, "verified")
            .and_then(|v| match v {
                Value::Bool(b) => Some(*b),
                _ => None,
            })
            .unwrap_or(false),
        str_of(&anchor, "finding").unwrap_or("none"),
        str_of(&anchor, "signature").unwrap_or("-"),
    );
    let _ = writeln!(out, "  {}", str_of(&anchor, "detail").unwrap_or(""));
    let _ = writeln!(out, "totals:");
    if let Some(t) = get(doc, "totals") {
        for key in [
            "lines",
            "records",
            "malformed",
            "selected",
            "runs",
            "installs",
            "upgrades",
            "signature_verifications",
            "policy_hashes",
            "jail_denials",
        ] {
            let _ = writeln!(out, "  {key}: {}", u64_of(t, key).unwrap_or(0));
        }
    }
    if let Some(ev) = get(doc, "agent_evidence") {
        let _ = writeln!(
            out,
            "\nAgent evidence ({}): calls={} allowed={} denials={} bounds_hits={} allowlist_denials={} receipts={} receipts_valid={} revocations={} revoked={} halted={}",
            str_of(ev, "agent").unwrap_or("-"),
            u64_of(ev, "calls").unwrap_or(0),
            u64_of(ev, "allowed").unwrap_or(0),
            u64_of(ev, "denials").unwrap_or(0),
            u64_of(ev, "bounds_hits").unwrap_or(0),
            u64_of(ev, "allowlist_denials").unwrap_or(0),
            u64_of(ev, "receipts").unwrap_or(0),
            u64_of(ev, "receipts_valid").unwrap_or(0),
            u64_of(ev, "revocations").unwrap_or(0),
            get(ev, "revoked")
                .and_then(|v| match v {
                    Value::Bool(b) => Some(*b),
                    _ => None,
                })
                .unwrap_or(false),
            get(ev, "halted")
                .and_then(|v| match v {
                    Value::Bool(b) => Some(*b),
                    _ => None,
                })
                .unwrap_or(false),
        );
        for item in array_of(ev, "ncsc_checklist") {
            let _ = writeln!(
                out,
                "  [{}] {} {} — {}",
                str_of(item, "status").unwrap_or("-"),
                str_of(item, "id").unwrap_or("-"),
                str_of(item, "item").unwrap_or("-"),
                str_of(item, "evidence").unwrap_or("")
            );
        }
    }
    let _ = writeln!(out, "\nRuns:");
    for r in array_of(doc, "runs") {
        let argv: Vec<String> = array_of(r, "argv")
            .iter()
            .filter_map(|v| v.as_string())
            .collect();
        let _ = writeln!(
            out,
            "  line {} ts={} airgap={} exit={} signature={} signer={}",
            u64_of(r, "line").unwrap_or(0),
            u64_of(r, "ts").unwrap_or(0),
            get(r, "airgap")
                .and_then(|v| match v {
                    Value::Bool(b) => Some(*b),
                    _ => None,
                })
                .unwrap_or(false),
            i64_of(r, "exit_code").unwrap_or(0),
            str_of(r, "signature").unwrap_or("-"),
            str_of(r, "signer").unwrap_or("-"),
        );
        let _ = writeln!(out, "    argv: {}", argv.join(" "));
        let _ = writeln!(
            out,
            "    package: {} (sha256 {}, {} bytes)",
            str_of(r, "package").unwrap_or("-"),
            str_of(r, "package_sha256").unwrap_or("-"),
            u64_of(r, "package_bytes").unwrap_or(0)
        );
        let _ = writeln!(
            out,
            "    runtime: {} (sha256 {})",
            str_of(r, "runtime_ref").unwrap_or("-"),
            str_of(r, "runtime_sha256").unwrap_or("-")
        );
        let _ = writeln!(
            out,
            "    jail: {} (sha256 {}) profile={} (sha256 {})",
            str_of(r, "jail").unwrap_or("-"),
            str_of(r, "jail_sha256").unwrap_or("-"),
            str_of(r, "profile").unwrap_or("-"),
            str_of(r, "profile_sha256").unwrap_or("-")
        );
        let _ = writeln!(
            out,
            "    stdout: sha256 {} ({} bytes); stderr: sha256 {} ({} bytes)",
            str_of(r, "stdout_sha256").unwrap_or("-"),
            u64_of(r, "stdout_bytes").unwrap_or(0),
            str_of(r, "stderr_sha256").unwrap_or("-"),
            u64_of(r, "stderr_bytes").unwrap_or(0)
        );
    }
    for (title, key) in [
        ("Installs", "installs"),
        ("Upgrades", "upgrades"),
        ("Signature verifications", "signature_verifications"),
    ] {
        let _ = writeln!(out, "\n{title}:");
        for item in array_of(doc, key) {
            let _ = writeln!(
                out,
                "  line {} ts={} event={} name={} version={} signer={}",
                u64_of(item, "line").unwrap_or(0),
                u64_of(item, "ts").unwrap_or(0),
                str_of(item, "event").unwrap_or("-"),
                str_of(item, "name").unwrap_or("-"),
                str_of(item, "version").unwrap_or("-"),
                str_of(item, "signer").unwrap_or("-")
            );
        }
    }
    let _ = writeln!(out, "\nPolicy hashes:");
    for p in array_of(doc, "policy_hashes") {
        let _ = writeln!(
            out,
            "  sha256 {} ({} observation(s)) {}",
            str_of(p, "sha256").unwrap_or("-"),
            u64_of(p, "observations").unwrap_or(0),
            str_of(p, "policy").unwrap_or("-")
        );
    }
    let _ = writeln!(out, "\nSigning:");
    if let Some(sg) = get(doc, "signing") {
        let _ = writeln!(
            out,
            "  signed={} signer={}",
            get(sg, "signed")
                .and_then(|v| match v {
                    Value::Bool(b) => Some(*b),
                    _ => None,
                })
                .unwrap_or(false),
            str_of(sg, "unsigned_note").unwrap_or("-")
        );
        if let Some(signer) = get(sg, "signer") {
            let _ = writeln!(
                out,
                "  keyid={} pqc_keyid={}",
                str_of(signer, "keyid").unwrap_or("-"),
                str_of(signer, "pqc_keyid").unwrap_or("-")
            );
        }
    }
    let _ = writeln!(out, "\nProved:");
    for p in array_of(doc, "proved") {
        if let Some(text) = p.as_string() {
            let _ = writeln!(out, "  - {text}");
        }
    }
    let _ = writeln!(out, "\nNot proved:");
    for p in array_of(doc, "not_proved") {
        if let Some(text) = p.as_string() {
            let _ = writeln!(out, "  - {text}");
        }
    }
    let problems = array_of(doc, "problems");
    if !problems.is_empty() {
        let _ = writeln!(out, "\nProblems:");
        for p in problems {
            let _ = writeln!(
                out,
                "  line {}: {}",
                u64_of(p, "line").unwrap_or(0),
                str_of(p, "detail").unwrap_or("-")
            );
        }
    }
    out
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn render_html(doc: &Value) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    out.push_str("<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\">\n");
    let _ = writeln!(
        out,
        "<title>tebako audit report {}</title>",
        html_escape(str_of(doc, "generated_at").unwrap_or("-"))
    );
    out.push_str("<style>body{font-family:sans-serif;margin:2em}table{border-collapse:collapse;margin:1em 0}td,th{border:1px solid #999;padding:.3em .6em;text-align:left;vertical-align:top}code{background:#f4f4f4;padding:0 .2em}</style>\n");
    out.push_str("</head><body>\n<h1>tebako audit report</h1>\n");
    let _ = writeln!(
        out,
        "<p>schema <code>audit_report_schema: {}</code>; generated <code>{}</code>; journal <code>{}</code></p>",
        u64_of(doc, "audit_report_schema").unwrap_or(0),
        html_escape(str_of(doc, "generated_at").unwrap_or("-")),
        html_escape(str_of(doc, "journal").unwrap_or("-"))
    );
    let anchor = get(doc, "anchor").cloned().unwrap_or(Value::Null);
    let _ = writeln!(
        out,
        "<h2>Anchor</h2><p>mode <code>{}</code>; outcome <code>{}</code>; verified <code>{}</code>; finding <code>{}</code>; signature <code>{}</code></p><p>{}</p>",
        html_escape(str_of(&anchor, "mode").unwrap_or("-")),
        html_escape(str_of(&anchor, "outcome").unwrap_or("-")),
        get(&anchor, "verified")
            .and_then(|v| match v {
                Value::Bool(b) => Some(*b),
                _ => None,
            })
            .unwrap_or(false),
        html_escape(str_of(&anchor, "finding").unwrap_or("none")),
        html_escape(str_of(&anchor, "signature").unwrap_or("-")),
        html_escape(str_of(&anchor, "detail").unwrap_or(""))
    );
    if let Some(t) = get(doc, "totals") {
        out.push_str("<h2>Totals</h2><table><tr><th>key</th><th>value</th></tr>\n");
        for key in [
            "lines",
            "records",
            "malformed",
            "selected",
            "runs",
            "installs",
            "upgrades",
            "signature_verifications",
            "policy_hashes",
            "jail_denials",
        ] {
            let _ = writeln!(
                out,
                "<tr><td>{}</td><td>{}</td></tr>",
                key,
                u64_of(t, key).unwrap_or(0)
            );
        }
        out.push_str("</table>\n");
    }
    if let Some(ev) = get(doc, "agent_evidence") {
        let _ = writeln!(
            out,
            "<h2>Agent evidence ({})</h2><p>calls={} allowed={} denials={} bounds_hits={} allowlist_denials={} receipts={} receipts_valid={} revocations={} revoked={} halted={}</p>",
            html_escape(str_of(ev, "agent").unwrap_or("-")),
            u64_of(ev, "calls").unwrap_or(0),
            u64_of(ev, "allowed").unwrap_or(0),
            u64_of(ev, "denials").unwrap_or(0),
            u64_of(ev, "bounds_hits").unwrap_or(0),
            u64_of(ev, "allowlist_denials").unwrap_or(0),
            u64_of(ev, "receipts").unwrap_or(0),
            u64_of(ev, "receipts_valid").unwrap_or(0),
            u64_of(ev, "revocations").unwrap_or(0),
            get(ev, "revoked")
                .and_then(|v| match v {
                    Value::Bool(b) => Some(*b),
                    _ => None,
                })
                .unwrap_or(false),
            get(ev, "halted")
                .and_then(|v| match v {
                    Value::Bool(b) => Some(*b),
                    _ => None,
                })
                .unwrap_or(false),
        );
        out.push_str("<table><tr><th>status</th><th>id</th><th>framework</th><th>item</th><th>evidence</th></tr>\n");
        for item in array_of(ev, "ncsc_checklist") {
            let _ = writeln!(
                out,
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                html_escape(str_of(item, "status").unwrap_or("-")),
                html_escape(str_of(item, "id").unwrap_or("-")),
                html_escape(str_of(item, "framework").unwrap_or("-")),
                html_escape(str_of(item, "item").unwrap_or("-")),
                html_escape(str_of(item, "evidence").unwrap_or("")),
            );
        }
        out.push_str("</table>\n");
    }
    out.push_str("<h2>Runs</h2><table><tr><th>line</th><th>ts</th><th>airgap</th><th>exit</th><th>argv</th><th>package sha256</th><th>runtime sha256</th><th>jail sha256</th><th>stdout</th><th>stderr</th><th>signature</th></tr>\n");
    for r in array_of(doc, "runs") {
        let argv: Vec<String> = array_of(r, "argv")
            .iter()
            .filter_map(|v| v.as_string())
            .collect();
        let _ = writeln!(
            out,
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td><code>{}</code></td><td><code>{}</code></td><td><code>{}</code></td><td><code>{}</code></td><td><code>{} ({} B)</code></td><td><code>{} ({} B)</code></td><td>{}</td></tr>",
            u64_of(r, "line").unwrap_or(0),
            u64_of(r, "ts").unwrap_or(0),
            get(r, "airgap")
                .and_then(|v| match v {
                    Value::Bool(b) => Some(*b),
                    _ => None,
                })
                .unwrap_or(false),
            i64_of(r, "exit_code").unwrap_or(0),
            html_escape(&argv.join(" ")),
            html_escape(str_of(r, "package_sha256").unwrap_or("-")),
            html_escape(str_of(r, "runtime_sha256").unwrap_or("-")),
            html_escape(str_of(r, "jail_sha256").unwrap_or("-")),
            html_escape(str_of(r, "stdout_sha256").unwrap_or("-")),
            u64_of(r, "stdout_bytes").unwrap_or(0),
            html_escape(str_of(r, "stderr_sha256").unwrap_or("-")),
            u64_of(r, "stderr_bytes").unwrap_or(0),
            html_escape(str_of(r, "signature").unwrap_or("-")),
        );
    }
    out.push_str("</table>\n");
    for (title, key) in [
        ("Installs", "installs"),
        ("Upgrades", "upgrades"),
        ("Signature verifications", "signature_verifications"),
    ] {
        let _ = writeln!(
            out,
            "<h2>{title}</h2><table><tr><th>line</th><th>ts</th><th>event</th><th>name</th><th>version</th><th>signer</th></tr>"
        );
        for item in array_of(doc, key) {
            let _ = writeln!(
                out,
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                u64_of(item, "line").unwrap_or(0),
                u64_of(item, "ts").unwrap_or(0),
                html_escape(str_of(item, "event").unwrap_or("-")),
                html_escape(str_of(item, "name").unwrap_or("-")),
                html_escape(str_of(item, "version").unwrap_or("-")),
                html_escape(str_of(item, "signer").unwrap_or("-")),
            );
        }
        out.push_str("</table>\n");
    }
    out.push_str("<h2>Policy hashes</h2><table><tr><th>sha256</th><th>observations</th><th>policy</th></tr>\n");
    for p in array_of(doc, "policy_hashes") {
        let _ = writeln!(
            out,
            "<tr><td><code>{}</code></td><td>{}</td><td><code>{}</code></td></tr>",
            html_escape(str_of(p, "sha256").unwrap_or("-")),
            u64_of(p, "observations").unwrap_or(0),
            html_escape(str_of(p, "policy").unwrap_or("-")),
        );
    }
    out.push_str("</table>\n<h2>Proved</h2><ul>\n");
    for p in array_of(doc, "proved") {
        if let Some(text) = p.as_string() {
            let _ = writeln!(out, "<li>{}</li>", html_escape(&text));
        }
    }
    out.push_str("</ul>\n<h2>Not proved</h2><ul>\n");
    for p in array_of(doc, "not_proved") {
        if let Some(text) = p.as_string() {
            let _ = writeln!(out, "<li>{}</li>", html_escape(&text));
        }
    }
    out.push_str("</ul>\n</body></html>\n");
    out
}

// ---------------------------------------------------------- report verify

fn run_verify(args: &[String]) -> Result<(), TebakoError> {
    let mut json = false;
    let mut path: Option<PathBuf> = None;
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            other if other.starts_with("--") => {
                return Err(err(
                    EX_USAGE,
                    format!("unknown audit report verify option '{other}' ({USAGE})"),
                ))
            }
            other => {
                if path.is_some() {
                    return Err(err(
                        EX_USAGE,
                        format!("audit report verify takes one report file ({USAGE})"),
                    ));
                }
                path = Some(PathBuf::from(other));
            }
        }
    }
    let report = path.ok_or_else(|| {
        err(
            EX_USAGE,
            format!("audit report verify needs a report file ({USAGE})"),
        )
    })?;
    let bytes = std::fs::read(&report).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot read the report {}: {e}", report.display()),
        )
    })?;
    let digest = sha256_hex(&bytes);
    let sidecar = sidecar_path(&report);
    let side_text = std::fs::read_to_string(&sidecar).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!(
                "cannot read the report sidecar {}: {e} — the report has no .sha256 sidecar to verify",
                sidecar.display()
            ),
        )
    })?;
    let expected = side_text
        .split_whitespace()
        .next()
        .ok_or_else(|| {
            err(
                EX_TEBAKO_LEDGER,
                format!("the report sidecar {} is empty", sidecar.display()),
            )
        })?
        .to_ascii_lowercase();
    if expected != digest {
        return Err(err(
            EX_TEBAKO_LEDGER,
            format!(
                "the report {} was tampered: its sha256 is {digest}, but the sidecar {} records {expected}",
                report.display(),
                sidecar.display()
            ),
        ));
    }
    let home = tfs::journal::tebako_home_dir();
    let keyring = match &home {
        Some(h) => tebako_signer::verification_keyring(h).unwrap_or_default(),
        None => Vec::new(),
    };
    let asc = report.with_file_name(format!(
        "{}.asc",
        report
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default()
    ));
    let pqc = report.with_file_name(format!(
        "{}.pqc.asc",
        report
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default()
    ));
    let mut arm_count = 0usize;
    let mut verified_arms: Vec<Value> = Vec::new();
    for (arm, sig_path) in [("classical", &asc), ("pqc", &pqc)] {
        match std::fs::read(sig_path) {
            Ok(signature) => {
                match tebako_signer::verify_detached_full(&keyring, &bytes, &signature) {
                    Ok(tebako_signer::VerifyOutcome::Trusted(keyid)) => {
                        arm_count += 1;
                        verified_arms.push(obj(vec![
                            ("arm", s(arm)),
                            ("path", s(&sig_path.display().to_string())),
                            ("keyid", s(&keyid)),
                            ("signature", s("valid")),
                        ]));
                    }
                    Ok(tebako_signer::VerifyOutcome::Untrusted(keyid)) => {
                        return Err(err(
                            EX_TEBAKO_SIGNATURE,
                            format!(
                                "the report {} {} signature is by an untrusted key (keyid {keyid}) — import the signer's public key into $TEBAKO_HOME's trusted keyring (tebako keys import)",
                                report.display(),
                                arm
                            ),
                        ))
                    }
                    Ok(tebako_signer::VerifyOutcome::Invalid(_)) => {
                        return Err(err(
                            EX_TEBAKO_SIGNATURE,
                            format!(
                                "the report {} {} signature over {} is invalid (forged or the report bytes changed)",
                                report.display(),
                                arm,
                                sig_path.display()
                            ),
                        ))
                    }
                    Err(e) => {
                        return Err(err(
                            EX_TEBAKO_SIGNATURE,
                            format!(
                                "the report {} {} signature cannot be checked: {e}",
                                report.display(),
                                arm
                            ),
                        ))
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(err(
                    EX_TEBAKO_IO,
                    format!(
                        "cannot read the report signature {}: {e}",
                        sig_path.display()
                    ),
                ))
            }
        }
    }
    let signed = arm_count > 0;
    if !signed {
        eprintln!(
            "tebako: WARNING: report verified by its .sha256 sidecar only — UNSIGNED (no .asc arm beside {})",
            report.display()
        );
    }
    if json {
        let doc = obj(vec![
            (VERIFY_SCHEMA_KEY, n(1)),
            ("report", s(&report.display().to_string())),
            ("sha256", s(&digest)),
            ("sidecar", s(&sidecar.display().to_string())),
            ("ok", Value::Bool(true)),
            ("signed", Value::Bool(signed)),
            ("arms", Value::Array(verified_arms)),
        ]);
        println!("{}", tebako_json::to_string(&doc));
    } else {
        println!(
            "OK: {}: sha256 {} matches the sidecar (signature {})",
            report.display(),
            digest,
            if signed { "valid" } else { "unsigned" }
        );
    }
    Ok(())
}
