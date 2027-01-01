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
//! tebako-verify provenance <statement.json> [--artifact <file>]... [--json]
//! tebako-verify sigstore-bundle <bundle.json> [--artifact <file>]...
//!                        [--log-key <file>]... [--fulcio-root <file>]
//!                        [--require-anchored] [--json]
//! tebako-verify policy <bundle-dir|archive> [--anchors <file|dir>]
//!                        [--require-signed] [--require-provenance <source>]
//!                        [--require-cbom] [--require-csaf]
//!                        [--require-reproducibility] [--require-no-affected]
//!                        [--max-affected <n>] [--require-clean-vex]
//!                        [--advisories <ledger.yaml|dir>] [--out <file>] [--json]
//!                        [--require-vex] [--require-timeline-closed]
//!                        [--max-timeline-open <n>]
//!                        [--out <file>] [--json]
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
  tebako-verify provenance <statement.json> [--artifact <file>]... [--json]
  tebako-verify sigstore-bundle <bundle.json> [--artifact <file>]...
                         [--log-key <file>]... [--fulcio-root <file>]
                         [--require-anchored] [--json]
  tebako-verify policy <bundle-dir|archive> [--anchors <file|dir>]
                         [--require-signed] [--require-provenance <source>]
                         [--require-cbom] [--require-csaf] [--require-sbom]
                         [--require-sbom-complete]
                         [--require-sbom-layer <payload|runtime|stack>]...
                         [--require-reproducibility] [--require-no-affected]
                         [--max-affected <n>] [--require-clean-vex]
                         [--advisories <ledger.yaml|dir>]
                         [--require-vex] [--require-timeline-closed]
                         [--max-timeline-open <n>]
                         [--out <file>] [--json]
  tebako-verify sbom <sbom.cdx.json> [--manifest <manifest.yaml>
                         --subject <tree-hash>] [--json]
  tebako-verify sbom <embedded.cdx.json> --sidecar <artifact.cdx.json>
                         --artifact <file> [--json]
  tebako-verify --version | --help

`provenance` (spec 53 §1): validate an in-toto Statement v1 carrying a
SLSA Provenance v1.1 (or legacy v1) predicate — statement shape, subject
digests, SLSA required fields — and bind every --artifact to a subject
digest (a mismatch is exit 70, an uncovered artifact exit 83).

`sigstore-bundle` (spec 53 §2): verify a Sigstore bundle offline — the
DSSE/message signature with the bundle's own key, the RFC 6962 Merkle
inclusion proof of its tlog entry, the signed checkpoint, the artifact
binding (DSSE in-toto subjects or messageDigest), and — when pinned —
the log key (--log-key) and Fulcio root (--fulcio-root); without them
the bundle is verified for integrity and reported unanchored
(--require-anchored refuses that, exit 72).

`policy` (spec 53 §5): verify a compliance bundle and evaluate the
declared requirements into one `policy_summary_schema: 1` document, the
machine-readable gate (decision allow/deny; deny exits 83).
`--advisories <ledger.yaml|dir>` (spec 50 §9) evaluates the advisory
gates against a REFRESHED advisory ledger — an air-gap host's applied
snapshot (`$TEBAKO_HOME/advisories/`, the directory or its
`advisory-ledger.yaml`) — re-deriving the mechanical VEX against the
bundle's own SBOM inventory, so the gate reflects the refreshed state
offline.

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
    artifact_list: Vec<PathBuf>,
    log_keys: Vec<PathBuf>,
    fulcio_root: Option<PathBuf>,
    require_anchored: bool,
    out: Option<PathBuf>,
    require_signed: bool,
    require_provenance: Option<String>,
    require_cbom: bool,
    require_csaf: bool,
    require_reproducibility: bool,
    require_no_affected: bool,
    max_affected: Option<usize>,
    require_clean_vex: bool,
    require_sbom: bool,
    require_sbom_complete: bool,
    require_sbom_layers: Vec<String>,
    sidecar: Option<PathBuf>,
    manifest: Option<PathBuf>,
    subject: Option<String>,
    advisories: Option<PathBuf>,
    require_vex: bool,
    require_timeline_closed: bool,
    max_timeline_open: Option<usize>,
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
            artifact_list: Vec::new(),
            log_keys: Vec::new(),
            fulcio_root: None,
            require_anchored: false,
            out: None,
            require_signed: false,
            require_provenance: None,
            require_cbom: false,
            require_csaf: false,
            require_reproducibility: false,
            require_no_affected: false,
            max_affected: None,
            require_clean_vex: false,
            require_sbom: false,
            require_sbom_complete: false,
            require_sbom_layers: Vec::new(),
            sidecar: None,
            manifest: None,
            subject: None,
            advisories: None,
            require_vex: false,
            require_timeline_closed: false,
            max_timeline_open: None,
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
                "--artifact" => {
                    let value = args.get(i + 1).ok_or_else(|| {
                        VerifyError::new("--artifact needs a <file> value", EX_USAGE)
                    })?;
                    out.artifact_list.push(PathBuf::from(value));
                    i += 1;
                }
                "--log-key" => {
                    let value = args.get(i + 1).ok_or_else(|| {
                        VerifyError::new("--log-key needs a <file> value", EX_USAGE)
                    })?;
                    out.log_keys.push(PathBuf::from(value));
                    i += 1;
                }
                "--fulcio-root" => {
                    let value = args.get(i + 1).ok_or_else(|| {
                        VerifyError::new("--fulcio-root needs a <file> value", EX_USAGE)
                    })?;
                    out.fulcio_root = Some(PathBuf::from(value));
                    i += 1;
                }
                "--out" => {
                    let value = args
                        .get(i + 1)
                        .ok_or_else(|| VerifyError::new("--out needs a <file> value", EX_USAGE))?;
                    out.out = Some(PathBuf::from(value));
                    i += 1;
                }
                "--require-anchored" => out.require_anchored = true,
                "--require-signed" => out.require_signed = true,
                "--require-cbom" => out.require_cbom = true,
                "--require-csaf" => out.require_csaf = true,
                "--require-reproducibility" => out.require_reproducibility = true,
                "--require-no-affected" => out.require_no_affected = true,
                "--require-clean-vex" => out.require_clean_vex = true,
                "--require-sbom" => out.require_sbom = true,
                "--require-sbom-complete" => out.require_sbom_complete = true,
                "--require-sbom-layer" => {
                    let value = args.get(i + 1).ok_or_else(|| {
                        VerifyError::new(
                            "--require-sbom-layer needs a <layer> value (payload, runtime or stack)",
                            EX_USAGE,
                        )
                    })?;
                    if !matches!(value.as_str(), "payload" | "runtime" | "stack") {
                        return Err(VerifyError::new(
                            format!(
                                "--require-sbom-layer '{value}' is not a layer (payload, runtime or stack)"
                            ),
                            EX_USAGE,
                        ));
                    }
                    out.require_sbom_layers.push(value.clone());
                    i += 1;
                }
                "--sidecar" => {
                    let value = args.get(i + 1).ok_or_else(|| {
                        VerifyError::new("--sidecar needs a <file> value", EX_USAGE)
                    })?;
                    out.sidecar = Some(PathBuf::from(value));
                    i += 1;
                }
                "--manifest" => {
                    let value = args.get(i + 1).ok_or_else(|| {
                        VerifyError::new("--manifest needs a <file> value", EX_USAGE)
                    })?;
                    out.manifest = Some(PathBuf::from(value));
                    i += 1;
                }
                "--subject" => {
                    let value = args.get(i + 1).ok_or_else(|| {
                        VerifyError::new("--subject needs a <sha256> value", EX_USAGE)
                    })?;
                    out.subject = Some(value.clone());
                    i += 1;
                }
                "--require-vex" => out.require_vex = true,
                "--require-timeline-closed" => out.require_timeline_closed = true,
                "--require-provenance" => {
                    let value = args.get(i + 1).ok_or_else(|| {
                        VerifyError::new(
                            "--require-provenance needs a <source> value (supplied, synthesized or any)",
                            EX_USAGE,
                        )
                    })?;
                    if !matches!(value.as_str(), "supplied" | "synthesized" | "any") {
                        return Err(VerifyError::new(
                            format!(
                                "--require-provenance '{value}' is not supplied, synthesized or any"
                            ),
                            EX_USAGE,
                        ));
                    }
                    out.require_provenance = Some(value.clone());
                    i += 1;
                }
                "--max-affected" => {
                    let value = args.get(i + 1).ok_or_else(|| {
                        VerifyError::new("--max-affected needs a <n> value", EX_USAGE)
                    })?;
                    let max = value.parse::<usize>().map_err(|_| {
                        VerifyError::new(
                            format!("--max-affected '{value}' is not a non-negative integer"),
                            EX_USAGE,
                        )
                    })?;
                    out.max_affected = Some(max);
                    i += 1;
                }
                "--max-timeline-open" => {
                    let value = args.get(i + 1).ok_or_else(|| {
                        VerifyError::new("--max-timeline-open needs a <n> value", EX_USAGE)
                    })?;
                    let max = value.parse::<usize>().map_err(|_| {
                        VerifyError::new(
                            format!("--max-timeline-open '{value}' is not a non-negative integer"),
                            EX_USAGE,
                        )
                    })?;
                    out.max_timeline_open = Some(max);
                    i += 1;
                }
                "--keyring" => {
                    let value = args.get(i + 1).ok_or_else(|| {
                        VerifyError::new("--keyring needs a <file> value", EX_USAGE)
                    })?;
                    out.keyring = Some(PathBuf::from(value));
                    i += 1;
                }
                "--advisories" => {
                    let value = args.get(i + 1).ok_or_else(|| {
                        VerifyError::new(
                            "--advisories needs a <ledger.yaml|dir> value (the applied advisory snapshot)",
                            EX_USAGE,
                        )
                    })?;
                    out.advisories = Some(PathBuf::from(value));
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

fn run_provenance(parsed: &Parsed, _trust: &Trust) -> Outcome {
    let target = match parsed.one_target("provenance") {
        Ok(t) => t,
        Err(e) => return simple_failure(e),
    };
    match tebako_verify::provenance::verify_file(&target, &parsed.artifact_list) {
        Ok(verified) => {
            let summary = &verified.summary;
            let result = verified.to_json();
            let artifacts = if verified.artifacts.is_empty() {
                String::new()
            } else {
                format!(
                    ", {} artifact(s) bound: {}",
                    verified.artifacts.len(),
                    verified
                        .artifacts
                        .iter()
                        .map(|a| format!("{} -> {}", a.path, a.subject))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            Outcome::Ok {
                result,
                summary: format!(
                    "tebako-verify provenance: OK — in-toto Statement v1, {}, buildType {}, builder {}, {} subject(s), {} resolved dependencies{artifacts}",
                    summary.predicate_type,
                    summary.build_type,
                    summary.builder_id,
                    summary.subjects.len(),
                    summary.resolved_dependencies,
                ),
            }
        }
        Err(e) => simple_failure(e),
    }
}

fn run_sigstore(parsed: &Parsed, _trust: &Trust) -> Outcome {
    let target = match parsed.one_target("sigstore-bundle") {
        Ok(t) => t,
        Err(e) => return simple_failure(e),
    };
    let read = |path: &PathBuf, what: &str| -> Result<Vec<u8>, VerifyError> {
        std::fs::read(path).map_err(|e| {
            VerifyError::new(
                format!("cannot read {what} {}: {e}", path.display()),
                tebako_verify::EX_IO,
            )
        })
    };
    let mut log_keys = Vec::new();
    for path in &parsed.log_keys {
        match read(path, "--log-key") {
            Ok(bytes) => log_keys.push(bytes),
            Err(e) => return simple_failure(e),
        }
    }
    let fulcio_root = match &parsed.fulcio_root {
        Some(path) => match read(path, "--fulcio-root") {
            Ok(bytes) => Some(bytes),
            Err(e) => return simple_failure(e),
        },
        None => None,
    };
    let options = tebako_verify::sigstore::SigstoreOptions {
        artifacts: parsed.artifact_list.clone(),
        log_keys,
        fulcio_root,
        require_anchored: parsed.require_anchored,
        now_unix: None,
    };
    match tebako_verify::sigstore::verify_file(&target, &options) {
        Ok(report) => {
            let result = report.to_json();
            let summary = format!(
                "tebako-verify sigstore-bundle: OK — {} signature verified with its embedded {} key; tlog entry {} (tree {}) inclusion proof {} (checkpoint {}, SET {}); certificate {}; {} — {}",
                report.kind,
                report.key_source,
                report
                    .tlog
                    .log_index
                    .map(|i| i.to_string())
                    .unwrap_or_else(|| "-".to_string()),
                report
                    .tlog
                    .tree_size
                    .map(|i| i.to_string())
                    .unwrap_or_else(|| "-".to_string()),
                if report.tlog.inclusion_proof { "verified" } else { "absent" },
                if report.tlog.checkpoint { "verified" } else { "absent" },
                report.tlog.set,
                report
                    .certificate
                    .as_ref()
                    .map(|c| format!("chain {} ({} link(s), {})", c.chain, c.chain_len, c.spki_alg))
                    .unwrap_or_else(|| "none (public key)".to_string()),
                if report.anchored {
                    "anchored".to_string()
                } else {
                    "UNANCHORED (integrity verified; pin --log-key / --fulcio-root to anchor identity)".to_string()
                },
                if report.artifacts.is_empty() {
                    "no artifact bound".to_string()
                } else {
                    format!(
                        "{} artifact(s) bound: {}",
                        report.artifacts.len(),
                        report
                            .artifacts
                            .iter()
                            .map(|a| format!("{} (sha256 {})", a.path, a.sha256))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
            );
            Outcome::Ok { result, summary }
        }
        Err(e) => simple_failure(e),
    }
}

fn run_policy(parsed: &Parsed, trust: &Trust) -> Outcome {
    let target = match parsed.one_target("policy") {
        Ok(t) => t,
        Err(e) => return simple_failure(e),
    };
    let requirements = tebako_verify::policy::PolicyRequirements {
        require_signed: parsed.require_signed,
        require_provenance: parsed.require_provenance.clone(),
        require_cbom: parsed.require_cbom,
        require_csaf: parsed.require_csaf,
        require_reproducibility: parsed.require_reproducibility,
        require_no_affected: parsed.require_no_affected,
        max_affected: parsed.max_affected,
        require_clean_vex: parsed.require_clean_vex,
        require_sbom: parsed.require_sbom,
        require_sbom_complete: parsed.require_sbom_complete,
        require_sbom_layers: parsed.require_sbom_layers.clone(),
        advisories: parsed.advisories.as_ref().map(|path| {
            if path.is_dir() {
                path.join("advisory-ledger.yaml")
            } else {
                path.clone()
            }
        }),
        require_vex: parsed.require_vex,
        require_timeline_closed: parsed.require_timeline_closed,
        max_timeline_open: parsed.max_timeline_open,
    };
    let keyring = FixedKeyring(trust.keyring.clone());
    let summary =
        tebako_verify::policy::evaluate(&target, &keyring, &PurePgpVerifier, &requirements);
    let document = summary.to_json();
    // The policy document is the deliverable of `--out` — written for
    // both decisions, before the exit code is chosen.
    if let Some(path) = &parsed.out {
        let mut text = tebako_json::to_string(&document);
        text.push('\n');
        if let Err(e) = std::fs::write(path, text) {
            return simple_failure(VerifyError::new(
                format!("cannot write {}: {e}", path.display()),
                tebako_verify::EX_IO,
            ));
        }
    }
    if summary.decision() == "allow" {
        Outcome::Ok {
            result: document,
            summary: format!("tebako-verify policy: ALLOW\n{}", summary.render_human()),
        }
    } else {
        let findings: Vec<VerifyError> = summary
            .deny_reasons
            .iter()
            .map(|reason| VerifyError::new(reason.clone(), summary.exit_code()))
            .collect();
        Outcome::Failed {
            findings,
            exit_code: summary.exit_code(),
            result: document,
        }
    }
}

/// `tebako-verify sbom <sbom.cdx.json> [--manifest <manifest.yaml>
/// [--subject <sha256>]] [--json]` (spec 15 §8c): validate a composite
/// SBOM document, and — with the payload manifest and the image's tree
/// hash — the embedded round trip (subject digest == image digest,
/// `identity.sbom.ref` resolves to the embed location, the merged
/// sources' digests have group roots).
fn run_sbom(parsed: &Parsed, _trust: &Trust) -> Outcome {
    let target = match parsed.one_target("sbom") {
        Ok(t) => t,
        Err(e) => return simple_failure(e),
    };
    let text = match std::fs::read_to_string(&target) {
        Ok(text) => text,
        Err(e) => {
            return simple_failure(VerifyError::new(
                format!("cannot read {}: {e}", target.display()),
                tebako_verify::EX_IO,
            ))
        }
    };
    if let Some(sidecar_path) = &parsed.sidecar {
        // the artifact-bound sidecar lane: the target is the embedded
        // SBOM document, --sidecar the artifact's `<artifact>.cdx.json`,
        // --artifact the artifact file whose sha256 the sidecar subject
        // must be
        let sidecar_text = match std::fs::read_to_string(sidecar_path) {
            Ok(text) => text,
            Err(e) => {
                return simple_failure(VerifyError::new(
                    format!("cannot read {}: {e}", sidecar_path.display()),
                    tebako_verify::EX_IO,
                ))
            }
        };
        let Some(artifact_path) = parsed.artifact_list.first() else {
            return simple_failure(VerifyError::new(
                "--sidecar needs --artifact <file> (the artifact whose sha256 the sidecar's subject must be)",
                EX_USAGE,
            ));
        };
        let artifact_sha = match std::fs::read(artifact_path) {
            Ok(bytes) => tebako_verify::evidence::sha256_hex(&bytes),
            Err(e) => {
                return simple_failure(VerifyError::new(
                    format!("cannot read {}: {e}", artifact_path.display()),
                    tebako_verify::EX_IO,
                ))
            }
        };
        let result = tebako_verify::sbom::validate_sidecar(&sidecar_text, &text, &artifact_sha);
        return match result {
            Ok(report) => Outcome::Ok {
                result: tebako_verify::sbom::sidecar_report_json(&report),
                summary: format!(
                    "sidecar SBOM verified: subject sha256 {} (artifact), {} component(s), references embedded sha256 {}",
                    report.subject_sha256, report.components, report.embedded_sha256
                ),
            },
            Err(e) => simple_failure(e),
        };
    }
    let result = match &parsed.manifest {
        Some(manifest_path) => {
            let manifest = match std::fs::read_to_string(manifest_path) {
                Ok(m) => m,
                Err(e) => {
                    return simple_failure(VerifyError::new(
                        format!("cannot read {}: {e}", manifest_path.display()),
                        tebako_verify::EX_IO,
                    ))
                }
            };
            let subject = match &parsed.subject {
                Some(subject) => subject.clone(),
                None => {
                    return simple_failure(VerifyError::new(
                        "with --manifest the payload image's tree hash is required (--subject <sha256>) — the embedded SBOM's subject digest is the payload's merkle root",
                        EX_USAGE,
                    ))
                }
            };
            tebako_verify::sbom::validate_embedded(&manifest, &text, &subject)
        }
        None => tebako_verify::sbom::validate_document(&text),
    };
    match result {
        Ok(report) => Outcome::Ok {
            result: tebako_verify::sbom::report_json(&report),
            summary: format!(
                "embedded SBOM verified: {}@{} sha256 {}, {} component(s), {} merged source(s), {} group root(s)",
                report.subject_name,
                report.subject_version,
                report.subject_sha256,
                report.components,
                report.sources,
                report.roots
            ),
        },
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
        "provenance",
        "sigstore-bundle",
        "policy",
        "sbom",
    ];
    if !known.contains(&command.as_str()) {
        let e = VerifyError::new(
            format!(
                "unknown command '{command}' — expected bundle, certificate, compliance, verdict, reproduce, signature, provenance, sigstore-bundle, policy or sbom"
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
        "provenance" => run_provenance(&parsed, &trust),
        "sigstore-bundle" => run_sigstore(&parsed, &trust),
        "policy" => run_policy(&parsed, &trust),
        "sbom" => run_sbom(&parsed, &trust),
        _ => unreachable!("command validated above"),
    };
    emit(&parsed, &target_label, Some(&trust), outcome)
}
