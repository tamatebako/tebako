//! tebako-verify — the standalone offline verifier: bundles, completion
//! certificates, compliance bundles, verdicts and detached signatures.
//!
//! ```text
//! tebako-verify bundle <dir|archive> [--anchors <file|dir>] [--json]
//! tebako-verify certificate <dir|archive> [--anchors <file|dir>] [--json]
//! tebako-verify compliance <bundle-dir|archive> [--anchors <file|dir>] [--json]
//! tebako-verify verdict <file|dir> [--anchors <file|dir>] [--json]
//! tebako-verify reproduce <verdict-file|dir> --artifacts <dir>
//!                        [--source-tarball <file>]... [--anchors <file|dir>] [--json]
//! tebako-verify signature --keyring <file> <artifact> [<asc>...]
//!                        [--anchors <file|dir>] [--json]
//! ```
//!
//! No store, no `TEBAKO_HOME`, no network, no shell-outs. The trust set
//! is the embedded first-party roots plus the out-of-band anchors
//! (`--anchors`: PGP public keys and/or pinned fingerprints). Every
//! failure is a named exit code plus a named finding:
//!
//! | exit | class |
//! |---|---|
//! | 0 | verified |
//! | 64 | usage |
//! | 65 | malformed manifest / descriptor / verdict / certificate |
//! | 70 | digest / size mismatch (bundle integrity) |
//! | 71 | signature invalid, untrusted or missing when claimed |
//! | 72 | trust anchor failure (unmatched pin, unreadable key material) |
//! | 74 | I/O failure |
//! | 83 | evidence finding (missing/mismatched evidence, sidecars, unexpected files) |

use std::path::PathBuf;
use std::process::ExitCode;

use tebako_json::Value;
use tebako_verify::error::{VerifyError, EX_EVIDENCE, EX_TRUST, EX_USAGE};
use tebako_verify::sig::{KeyringSource, PurePgpVerifier};
use tebako_verify::trust::{build_trust, Trust};

/// The `--json` document's schema key and version.
pub const DOCUMENT_KEY: &str = "verify_schema";
pub const DOCUMENT_VERSION: u64 = 1;

const HELP: &str = "\
tebako-verify — the standalone offline verifier (no store, no network, no shell-outs)

usage:
  tebako-verify bundle <dir|archive> [--anchors <file|dir>] [--json]
  tebako-verify certificate <dir|archive> [--anchors <file|dir>] [--json]
  tebako-verify compliance <bundle-dir|archive> [--anchors <file|dir>] [--json]
  tebako-verify verdict <file|dir> [--anchors <file|dir>] [--json]
  tebako-verify reproduce <verdict-file|dir> --artifacts <dir>
                         [--source-tarball <file>]... [--anchors <file|dir>] [--json]
  tebako-verify signature --keyring <file> <artifact> [<asc>...]
                         [--anchors <file|dir>] [--require-pqc-only] [--json]
  tebako-verify --version | --help

`reproduce` (spec 52): verify a reproducibility verdict, then compare the
rebuilt artifacts in --artifacts (named as the verdict's artifacts[].name)
against the verdict's pinned digests; prints the human diff summary or the
`reproducibility_report_schema: 1` document (--json) and names the first
differing byte on a mismatch (exit 83). The rebuild itself is the documented
step (`tfs mkimage` at the pinned SOURCE_DATE_EPOCH, spec 52 §3).

Trust inputs:
  --anchors <file|dir>   out-of-band anchors on top of the embedded roots:
                         armored PGP public key block(s) and/or pinned
                         fingerprints (40-hex v4 / 64-hex v6, one per line)
  --keyring <file>       the trusted public key file for `signature`
  --require-pqc-only     refuse a classical-only signature (the PQC-only
                         policy, spec 09 §5c; also TEBAKO_REQUIRE_PQC_ONLY=1)

Exit codes: 0 verified; 64 usage; 65 malformed; 70 digest mismatch;
71 signature invalid/untrusted/missing; 72 trust anchor; 74 I/O;
83 evidence finding. `--json` prints one schema-versioned document
(``verify_schema: 1``) on stdout for both success and failure.";

struct Parsed {
    command: String,
    positional: Vec<String>,
    anchors: Vec<PathBuf>,
    keyring: Option<PathBuf>,
    artifacts: Option<PathBuf>,
    source_tarballs: Vec<PathBuf>,
    require_pqc_only: bool,
    json: bool,
}

impl Parsed {
    fn parse(args: &[String]) -> Result<Self, VerifyError> {
        let Some(command) = args.first() else {
            return Err(VerifyError::new(HELP, EX_USAGE));
        };
        let mut out = Parsed {
            command: command.clone(),
            positional: Vec::new(),
            anchors: Vec::new(),
            keyring: None,
            artifacts: None,
            source_tarballs: Vec::new(),
            require_pqc_only: false,
            json: args.iter().any(|a| a == "--json"),
        };
        let mut i = 1usize;
        while i < args.len() {
            let arg = &args[i];
            match arg.as_str() {
                "--json" => out.json = true,
                "--require-pqc-only" => out.require_pqc_only = true,
                "--anchors" => {
                    let value = args.get(i + 1).ok_or_else(|| {
                        VerifyError::new("--anchors needs a <file|dir> value", EX_USAGE)
                    })?;
                    out.anchors.push(PathBuf::from(value));
                    i += 1;
                }
                "--keyring" => {
                    let value = args.get(i + 1).ok_or_else(|| {
                        VerifyError::new("--keyring needs a <file> value", EX_USAGE)
                    })?;
                    out.keyring = Some(PathBuf::from(value));
                    i += 1;
                }
                "--artifacts" => {
                    let value = args.get(i + 1).ok_or_else(|| {
                        VerifyError::new("--artifacts needs a <dir> value", EX_USAGE)
                    })?;
                    out.artifacts = Some(PathBuf::from(value));
                    i += 1;
                }
                "--source-tarball" => {
                    let value = args.get(i + 1).ok_or_else(|| {
                        VerifyError::new("--source-tarball needs a <file> value", EX_USAGE)
                    })?;
                    out.source_tarballs.push(PathBuf::from(value));
                    i += 1;
                }
                other if other.starts_with("--") => {
                    return Err(VerifyError::new(
                        format!("unknown option '{other}'"),
                        EX_USAGE,
                    ));
                }
                other => out.positional.push(other.to_string()),
            }
            i += 1;
        }
        Ok(out)
    }

    fn one_target(&self, command: &str) -> Result<PathBuf, VerifyError> {
        match self.positional.as_slice() {
            [one] => Ok(PathBuf::from(one)),
            [] => Err(VerifyError::new(
                format!("{command} needs one <dir|archive> target"),
                EX_USAGE,
            )),
            _ => Err(VerifyError::new(
                format!("{command} takes exactly one target"),
                EX_USAGE,
            )),
        }
    }
}

/// A fixed keyring (the trust set is built once per run).
struct FixedKeyring(Vec<u8>);

impl KeyringSource for FixedKeyring {
    fn keyring(&self) -> Result<Vec<u8>, String> {
        Ok(self.0.clone())
    }
}

fn document(
    command: &str,
    target: &str,
    trust: Option<&Trust>,
    ok: bool,
    exit_code: i32,
    findings: &[VerifyError],
    result: Value,
) -> Value {
    Value::Object(vec![
        (
            DOCUMENT_KEY.to_string(),
            Value::Number(DOCUMENT_VERSION.to_string()),
        ),
        (
            "tool".to_string(),
            Value::String("tebako-verify".to_string()),
        ),
        (
            "version".to_string(),
            Value::String(env!("CARGO_PKG_VERSION").to_string()),
        ),
        ("command".to_string(), Value::String(command.to_string())),
        ("target".to_string(), Value::String(target.to_string())),
        ("ok".to_string(), Value::Bool(ok)),
        (
            "exit_code".to_string(),
            Value::Number(exit_code.to_string()),
        ),
        (
            "findings".to_string(),
            Value::Array(findings.iter().map(|f| f.to_json()).collect()),
        ),
        (
            "trust".to_string(),
            match trust {
                Some(trust) => trust.report.to_json(),
                None => Value::Null,
            },
        ),
        ("result".to_string(), result),
    ])
}

enum Outcome {
    Ok {
        result: Value,
        summary: String,
    },
    Failed {
        findings: Vec<VerifyError>,
        exit_code: i32,
        result: Value,
    },
}

fn run_bundle(parsed: &Parsed, _trust: &Trust) -> Outcome {
    let target = match parsed.one_target("bundle") {
        Ok(t) => t,
        Err(e) => return simple_failure(e),
    };
    match tebako_verify::bundle::verify(&target, &tebako_verify::bundle::DefaultProfileChecker) {
        Ok(report) => {
            let runtimes: Vec<Value> = report
                .runtime_ids
                .iter()
                .map(|(engine, version, tebako)| {
                    Value::Object(vec![
                        ("engine".to_string(), Value::String(engine.clone())),
                        ("version".to_string(), Value::String(version.clone())),
                        ("tebako".to_string(), Value::String(tebako.clone())),
                    ])
                })
                .collect();
            let profile = report
                .to_json()
                .find("profile")
                .cloned()
                .unwrap_or(Value::Null);
            let result = Value::Object(vec![
                ("profile".to_string(), profile),
                ("files".to_string(), Value::Number(report.files.to_string())),
                ("payload".to_string(), Value::String(report.payload.clone())),
                ("version".to_string(), Value::String(report.version.clone())),
                (
                    "platform".to_string(),
                    Value::String(report.platform.clone()),
                ),
                ("tebako".to_string(), Value::String(report.tebako.clone())),
                (
                    "runtimes".to_string(),
                    Value::Number(report.runtimes.to_string()),
                ),
                ("runtime_ids".to_string(), Value::Array(runtimes)),
                (
                    "commands".to_string(),
                    Value::Array(report.commands.iter().cloned().map(Value::String).collect()),
                ),
            ]);
            let summary = format!(
                "tebako-verify bundle: OK — {} files, payload {} {} ({}), runtimes {}",
                report.files, report.payload, report.version, report.platform, report.runtimes
            );
            Outcome::Ok { result, summary }
        }
        Err(e) => simple_failure(e),
    }
}

fn run_compliance(parsed: &Parsed, trust: &Trust) -> Outcome {
    let target = match parsed.one_target("compliance") {
        Ok(t) => t,
        Err(e) => return simple_failure(e),
    };
    let keyring = FixedKeyring(trust.keyring.clone());
    match tebako_verify::compliance::verify(&target, &keyring, &PurePgpVerifier) {
        Ok(report) => {
            let mut result = Value::Object(vec![
                (
                    "evidence_files".to_string(),
                    Value::Number(report.evidence_files.to_string()),
                ),
                (
                    "subjects".to_string(),
                    Value::Number(report.subjects.to_string()),
                ),
                (
                    "components".to_string(),
                    Value::Number(report.components.to_string()),
                ),
                (
                    "sidecars".to_string(),
                    Value::Number(report.sidecars.to_string()),
                ),
                ("signed".to_string(), Value::Bool(report.signed)),
                (
                    "signatures_verified".to_string(),
                    Value::Number(report.signatures_verified.to_string()),
                ),
                (
                    "vex_statements".to_string(),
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
                (
                    "provenance_source".to_string(),
                    Value::String(report.provenance_source.clone()),
                ),
                (
                    "advisories".to_string(),
                    Value::Number(report.advisories.to_string()),
                ),
            ]);
            if let Some(cra) = &report.cra_pack {
                if let Value::Object(members) = &mut result {
                    members.push((
                        "cra_pack".to_string(),
                        tebako_verify::cra::summary_json(cra),
                    ));
                }
            }
            let summary = match &report.cra_pack {
                Some(cra) => format!(
                    "tebako-verify compliance: OK — CRA technical-documentation pack: {} Annex VII section(s), {} Annex I requirement(s) ({} satisfied / {} attested / {} not applicable), {} CE-readiness item(s) ({} open), {} Article 14 incident(s), embedded compliance bundle {} subject(s) / {} SBOM component(s) / {} bundle arm(s) verified, {} pack signature arm(s) verified (signed)",
                    cra.sections,
                    cra.requirements,
                    cra.satisfied,
                    cra.attested,
                    cra.not_applicable,
                    cra.ce_items,
                    cra.ce_open,
                    cra.incidents,
                    cra.bundle_subjects,
                    cra.bundle_components,
                    cra.bundle_signatures_verified,
                    report.signatures_verified,
                ),
                None => format!(
                    "tebako-verify compliance: OK — {} evidence file(s), {} subject(s), {} SBOM component(s), {} sidecar(s), {} signature arm(s) verified ({})",
                    report.evidence_files,
                    report.subjects,
                    report.components,
                    report.sidecars,
                    report.signatures_verified,
                    if report.signed { "signed" } else { "UNSIGNED" }
                ),
            };
            Outcome::Ok { result, summary }
        }
        Err(e) => simple_failure(e),
    }
}

fn run_certificate(parsed: &Parsed, trust: &Trust) -> Outcome {
    let target = match parsed.one_target("certificate") {
        Ok(t) => t,
        Err(e) => return simple_failure(e),
    };
    let keyring = FixedKeyring(trust.keyring.clone());
    match tebako_verify::certificate::verify(&target, &keyring, &PurePgpVerifier) {
        Ok(report) => {
            let summary = format!(
                "tebako-verify certificate: OK — {}, checklist {}, {} check(s) passed, {} evidence file(s), signer {} (fingerprint {}){}, {} signature arm(s) verified",
                target.display(),
                report.checklist_id,
                report.checks.len(),
                report.evidence,
                report.keyid,
                report.fingerprint,
                match &report.pqc_keyid {
                    Some(k) => format!(" + pqc {k}"),
                    None => String::new(),
                },
                report.arms.len()
            );
            Outcome::Ok {
                result: report.to_json(),
                summary,
            }
        }
        Err(e) => simple_failure(e),
    }
}

fn run_verdict(parsed: &Parsed, trust: &Trust) -> Outcome {
    let target = match parsed.one_target("verdict") {
        Ok(t) => t,
        Err(e) => return simple_failure(e),
    };
    let label = target.display().to_string();
    match tebako_verify::evidence::verify_local(
        &target,
        &label,
        None,
        &trust.keyring,
        &PurePgpVerifier,
    ) {
        Ok(verified) => {
            let doc = tebako_verify::evidence::render_json(&label, &verified);
            let verdicts = doc
                .find("verdicts")
                .cloned()
                .unwrap_or(Value::Array(Vec::new()));
            let result = Value::Object(vec![
                (
                    "verified".to_string(),
                    Value::Number(verified.len().to_string()),
                ),
                ("verdicts".to_string(), verdicts),
            ]);
            let summary = format!(
                "tebako-verify verdict: OK — {} verdict(s) verified\n{}",
                verified.len(),
                verified
                    .iter()
                    .map(|v| format!(
                        "  {}: {} ({}) result={} — signature: {}",
                        v.path,
                        v.verdict.kind,
                        v.verdict.id,
                        v.verdict.result.status,
                        v.signature_state
                    ))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
            Outcome::Ok { result, summary }
        }
        Err(e) => simple_failure(e),
    }
}

fn run_reproduce(parsed: &Parsed, trust: &Trust) -> Outcome {
    let target = match parsed.one_target("reproduce") {
        Ok(t) => t,
        Err(e) => return simple_failure(e),
    };
    let label = target.display().to_string();
    match tebako_verify::reproduce::reproduce_local(
        &target,
        &label,
        parsed.artifacts.as_deref(),
        &parsed.source_tarballs,
        &trust.keyring,
        &PurePgpVerifier,
    ) {
        Ok(result) => {
            if !parsed.json {
                for report in &result.reports {
                    print!("{}", report.render_human());
                }
            }
            let json = result.to_json();
            if result.status() == "pass" {
                Outcome::Ok {
                    result: json,
                    summary: String::new(),
                }
            } else {
                Outcome::Failed {
                    findings: result.findings,
                    exit_code: EX_EVIDENCE,
                    result: json,
                }
            }
        }
        Err(e) => simple_failure(e),
    }
}

fn run_signature(parsed: &Parsed, trust: &Trust) -> Outcome {
    let Some(keyring) = &parsed.keyring else {
        return simple_failure(VerifyError::new(
            "signature needs --keyring <file> (the trusted public key file)",
            EX_USAGE,
        ));
    };
    if !keyring.is_file() {
        return simple_failure(VerifyError::new(
            format!("--keyring {} is not a readable file", keyring.display()),
            EX_TRUST,
        ));
    }
    let Some(artifact) = parsed.positional.first() else {
        return simple_failure(VerifyError::new(
            "signature needs an <artifact> to verify",
            EX_USAGE,
        ));
    };
    let artifact_path = PathBuf::from(artifact);
    let explicit: Vec<PathBuf> = parsed.positional[1..].iter().map(PathBuf::from).collect();
    let policy = match tebako_verify::signature::PqcPolicy::from_flag_and_env(
        parsed.require_pqc_only,
        &|k| std::env::var(k).ok(),
    ) {
        Ok(policy) => policy,
        Err(e) => return simple_failure(e),
    };
    match tebako_verify::signature::verify_artifact_with_policy(
        &artifact_path,
        &explicit,
        &trust.keys,
        policy,
    ) {
        Ok(report) => {
            let exit_code = report.exit_code();
            let findings = report.findings();
            let result = report.to_json();
            if exit_code == 0 {
                let arms = report
                    .arms
                    .iter()
                    .map(|a| {
                        format!(
                            "{} {} ({})",
                            a.arm,
                            a.keyid.clone().unwrap_or_default(),
                            a.algorithm.clone().unwrap_or_default()
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                Outcome::Ok {
                    result,
                    summary: format!(
                        "tebako-verify signature: OK — {} trusted ({arms}); sha256 {}",
                        report.artifact, report.artifact_sha256
                    ),
                }
            } else {
                Outcome::Failed {
                    findings,
                    exit_code,
                    result,
                }
            }
        }
        Err(e) => simple_failure(e),
    }
}

fn simple_failure(e: VerifyError) -> Outcome {
    let exit_code = e.code;
    Outcome::Failed {
        result: Value::Null,
        findings: vec![e],
        exit_code,
    }
}

fn emit(parsed: &Parsed, target: &str, trust: Option<&Trust>, outcome: Outcome) -> ExitCode {
    let (exit_code, findings, result, ok, summary) = match outcome {
        Outcome::Ok { result, summary } => (0, Vec::new(), result, true, Some(summary)),
        Outcome::Failed {
            findings,
            exit_code,
            result,
        } => (exit_code, findings, result, false, None),
    };
    if parsed.json {
        let doc = document(
            &parsed.command,
            target,
            trust,
            ok,
            exit_code,
            &findings,
            result,
        );
        println!("{}", tebako_json::to_string(&doc));
    } else if let Some(summary) = summary {
        if !summary.is_empty() {
            println!("{summary}");
        }
    } else {
        for finding in &findings {
            eprintln!("tebako-verify: {}", finding.message);
        }
    }
    ExitCode::from(exit_code.clamp(0, 255) as u8)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("{HELP}");
        return ExitCode::from(EX_USAGE as u8);
    }
    match args[0].as_str() {
        "--version" | "-V" | "version" => {
            println!("tebako-verify {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        "--help" | "-h" | "help" => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    let parsed = match Parsed::parse(&args) {
        Ok(p) => p,
        Err(e) => {
            let code = e.code;
            if args.iter().any(|a| a == "--json") {
                let doc = document(
                    args.first().map(String::as_str).unwrap_or(""),
                    "",
                    None,
                    false,
                    code,
                    &[e],
                    Value::Null,
                );
                println!("{}", tebako_json::to_string(&doc));
            } else {
                eprintln!("tebako-verify: {}", e.message);
            }
            return ExitCode::from(code as u8);
        }
    };
    let command = parsed.command.clone();
    let known = [
        "bundle",
        "certificate",
        "compliance",
        "verdict",
        "reproduce",
        "signature",
    ];
    if !known.contains(&command.as_str()) {
        let e = VerifyError::new(
            format!(
                "unknown command '{command}' — expected bundle, certificate, compliance, verdict, reproduce or signature"
            ),
            EX_USAGE,
        );
        return emit(&parsed, "", None, simple_failure(e));
    }
    // The trust inputs: anchors (plus the `signature` keyring file).
    let mut anchor_sources: Vec<PathBuf> = Vec::new();
    if let Some(keyring) = &parsed.keyring {
        if command != "signature" {
            let e = VerifyError::new("--keyring only applies to `signature`", EX_USAGE);
            return emit(&parsed, "", None, simple_failure(e));
        }
        anchor_sources.push(keyring.clone());
    }
    anchor_sources.extend(parsed.anchors.iter().cloned());
    let target_label = parsed.positional.first().cloned().unwrap_or_default();
    let trust = match build_trust(&anchor_sources) {
        Ok(t) => t,
        Err(e) => return emit(&parsed, &target_label, None, simple_failure(e)),
    };
    let outcome = match command.as_str() {
        "bundle" => run_bundle(&parsed, &trust),
        "certificate" => run_certificate(&parsed, &trust),
        "compliance" => run_compliance(&parsed, &trust),
        "verdict" => run_verdict(&parsed, &trust),
        "reproduce" => run_reproduce(&parsed, &trust),
        "signature" => run_signature(&parsed, &trust),
        _ => unreachable!("command validated above"),
    };
    emit(&parsed, &target_label, Some(&trust), outcome)
}
