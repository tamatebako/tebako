//! Sealed run receipts (tebako#1397): one signed `run-receipt` journal
//! line per `tebako run --airgap` / `--receipt`, then the journal sealed
//! over it (the same seal machinery `tebako audit --seal` uses).
//!
//! The receipt binds a run's argv, package digest, runtime digest, the
//! effective jail policy digest, the hardened profile (when applied), the
//! exit code, and the sha256 + byte count of stdout and stderr, plus the
//! air-gap flag. The line is a first-class journal record (spec 40's line
//! grammar), so the chain and `tebako audit --seal`/`--verify` cover it;
//! the record also carries its own detached signature (`key`/`sig`) over
//! the canonical `tebako-run-receipt-v1` payload.

use std::io::Read as _;
use std::path::Path;

use sha2::{Digest as _, Sha256};

use crate::audit::{self, Ledger, Record};
use crate::error::TebakoError;
use crate::run::{ExecOutcome, RunPlan};

/// The journal event name.
pub const EVENT: &str = "run-receipt";
/// The canonical signed payload's first line (a receipt with no agent
/// identity — the original v1 payload, byte-identical to every receipt
/// written before spec 51).
pub const PAYLOAD_TAG: &str = "tebako-run-receipt-v1";
/// The canonical signed payload's first line for a receipt that carries
/// an agent identity (spec 51 §3): the v1 lines plus `agent` and
/// `agent_credential` (the credential fingerprint, never the credential).
pub const PAYLOAD_TAG_V2: &str = "tebako-run-receipt-v2";

const EX_TEBAKO_IO: i32 = 74;

/// One run receipt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunReceipt {
    pub ts: u64,
    pub argv: Vec<String>,
    pub package: String,
    pub package_sha256: String,
    pub package_bytes: u64,
    pub runtime_ref: String,
    pub runtime_sha256: String,
    pub jail: String,
    pub jail_sha256: String,
    pub profile: Option<String>,
    pub profile_sha256: Option<String>,
    pub exit_code: i32,
    pub stdout_sha256: String,
    pub stdout_bytes: u64,
    pub stderr_sha256: String,
    pub stderr_bytes: u64,
    pub airgap: bool,
    /// The agent identity that ran the package (`TEBAKO_AGENT_ID`), when
    /// one was present (spec 51 §3).
    pub agent: Option<String>,
    /// The agent credential's sha256 fingerprint, when a credential was
    /// presented.
    pub agent_credential: Option<String>,
    /// The signer's keyid hex, or `-` when unsigned.
    pub key: String,
    /// The detached armored signature hex-encoded, or `-`.
    pub sig: String,
}

impl RunReceipt {
    pub fn signed(&self) -> bool {
        self.key != "-" && self.sig != "-"
    }

    /// The canonical signed payload (byte-exact, so a verifier
    /// reconstructs it instead of trusting the line's own text). A receipt
    /// without an agent identity signs the v1 payload unchanged; one with
    /// an identity signs the v2 payload (the v1 lines plus the two agent
    /// lines).
    pub fn payload(&self) -> String {
        let base = format!(
            "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
            self.ts,
            encode_argv(&self.argv),
            encode_value(&self.package),
            self.package_sha256,
            self.package_bytes,
            encode_value(&self.runtime_ref),
            self.runtime_sha256,
            encode_value(&self.jail),
            self.jail_sha256,
            self.profile.as_deref().unwrap_or("-"),
            self.profile_sha256.as_deref().unwrap_or("-"),
            self.exit_code,
            self.stdout_sha256,
            self.stdout_bytes,
            self.stderr_sha256,
            self.stderr_bytes,
            self.airgap,
            self.key,
        );
        if self.agent.is_none() && self.agent_credential.is_none() {
            return format!("{PAYLOAD_TAG}\n{base}");
        }
        format!(
            "{PAYLOAD_TAG_V2}\n{base}\n{}\n{}",
            self.agent.as_deref().unwrap_or("-"),
            self.agent_credential.as_deref().unwrap_or("-"),
        )
    }

    /// Render the journal line body (without the leading timestamp).
    pub fn body(&self) -> String {
        format!(
            "event={EVENT} argv={} package={} package_sha256={} package_bytes={} runtime_ref={} runtime_sha256={} jail={} jail_sha256={} profile={} profile_sha256={} exit_code={} stdout_sha256={} stdout_bytes={} stderr_sha256={} stderr_bytes={} airgap={} agent={} agent_credential={} key={} sig={}",
            encode_argv(&self.argv),
            encode_value(&self.package),
            self.package_sha256,
            self.package_bytes,
            encode_value(&self.runtime_ref),
            self.runtime_sha256,
            encode_value(&self.jail),
            self.jail_sha256,
            self.profile.as_deref().unwrap_or("-"),
            self.profile_sha256.as_deref().unwrap_or("-"),
            self.exit_code,
            self.stdout_sha256,
            self.stdout_bytes,
            self.stderr_sha256,
            self.stderr_bytes,
            self.airgap,
            self.agent.as_deref().unwrap_or("-"),
            self.agent_credential.as_deref().unwrap_or("-"),
            self.key,
            self.sig,
        )
    }

    pub fn line(&self) -> String {
        format!("{} {}", self.ts, self.body())
    }

    /// Parse a journal record into a receipt. Every required field must be
    /// present and well formed — a damaged receipt is a named error, never
    /// a skipped line.
    pub fn parse(rec: &Record) -> Result<RunReceipt, String> {
        fn req<'a>(rec: &'a Record, name: &str) -> Result<&'a str, String> {
            rec.fields
                .get(name)
                .map(String::as_str)
                .ok_or_else(|| format!("run receipt line {} is missing '{name}'", rec.line))
        }
        let parse_u64 = |name: &str| -> Result<u64, String> {
            req(rec, name)?
                .parse()
                .map_err(|_| format!("run receipt line {} has an unreadable '{name}'", rec.line))
        };
        let parse_i64 = |name: &str| -> Result<i32, String> {
            req(rec, name)?
                .parse()
                .map_err(|_| format!("run receipt line {} has an unreadable '{name}'", rec.line))
        };
        let hex = |name: &str| -> Result<String, String> {
            let v = req(rec, name)?;
            if v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()) {
                Ok(v.to_ascii_lowercase())
            } else {
                Err(format!(
                    "run receipt line {} has a malformed {name} '{v}'",
                    rec.line
                ))
            }
        };
        let opt_dash = |name: &str| -> Result<Option<String>, String> {
            let v = req(rec, name)?;
            if v == "-" {
                Ok(None)
            } else {
                decode_value(v).map(Some)
            }
        };
        let opt_hex = |name: &str| -> Result<Option<String>, String> {
            let v = req(rec, name)?;
            if v == "-" {
                return Ok(None);
            }
            if v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()) {
                Ok(Some(v.to_ascii_lowercase()))
            } else {
                Err(format!(
                    "run receipt line {} has a malformed {name} '{v}'",
                    rec.line
                ))
            }
        };
        let airgap = match req(rec, "airgap")? {
            "true" => true,
            "false" => false,
            other => {
                return Err(format!(
                    "run receipt line {} has a malformed airgap '{other}'",
                    rec.line
                ))
            }
        };
        let argv = decode_argv(req(rec, "argv")?)
            .map_err(|e| format!("run receipt line {}: {e}", rec.line))?;
        // The agent identity fields are optional: a receipt written before
        // spec 51 has neither key, and `-` is the explicit absent value.
        let opt_opt = |name: &str| -> Result<Option<String>, String> {
            match rec.fields.get(name).map(String::as_str) {
                None | Some("-") => Ok(None),
                Some(v) => decode_value(v).map(Some),
            }
        };
        let agent = opt_opt("agent")?;
        let agent_credential = match opt_opt("agent_credential")? {
            Some(v) if v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()) => {
                Some(v.to_ascii_lowercase())
            }
            Some(v) => {
                return Err(format!(
                    "run receipt line {} has a malformed agent_credential '{v}'",
                    rec.line
                ))
            }
            None => None,
        };
        Ok(RunReceipt {
            ts: rec.ts,
            argv,
            package: decode_value(req(rec, "package")?)
                .map_err(|e| format!("run receipt line {}: {e}", rec.line))?,
            package_sha256: hex("package_sha256")?,
            package_bytes: parse_u64("package_bytes")?,
            runtime_ref: decode_value(req(rec, "runtime_ref")?)
                .map_err(|e| format!("run receipt line {}: {e}", rec.line))?,
            runtime_sha256: match req(rec, "runtime_sha256")? {
                "-" => "-".to_string(),
                v if v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()) => {
                    v.to_ascii_lowercase()
                }
                v => {
                    return Err(format!(
                        "run receipt line {} has a malformed runtime_sha256 '{v}'",
                        rec.line
                    ))
                }
            },
            jail: decode_value(req(rec, "jail")?)
                .map_err(|e| format!("run receipt line {}: {e}", rec.line))?,
            jail_sha256: match req(rec, "jail_sha256")? {
                "-" => "-".to_string(),
                v if v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()) => {
                    v.to_ascii_lowercase()
                }
                v => {
                    return Err(format!(
                        "run receipt line {} has a malformed jail_sha256 '{v}'",
                        rec.line
                    ))
                }
            },
            profile: opt_dash("profile")?,
            profile_sha256: opt_hex("profile_sha256")?,
            exit_code: parse_i64("exit_code")?,
            stdout_sha256: hex("stdout_sha256")?,
            stdout_bytes: parse_u64("stdout_bytes")?,
            stderr_sha256: hex("stderr_sha256")?,
            stderr_bytes: parse_u64("stderr_bytes")?,
            airgap,
            agent,
            agent_credential,
            key: req(rec, "key")?.to_string(),
            sig: req(rec, "sig")?.to_string(),
        })
    }

    /// Verify the record's own signature against `keyring`: `valid` |
    /// `unknown-key` | `invalid` | `unsigned`.
    pub fn verify_signature(&self, keyring: &[u8]) -> &'static str {
        if !self.signed() {
            return "unsigned";
        }
        if (self.key == "-") != (self.sig == "-") {
            return "invalid";
        }
        let Some(sig) = from_hex(&self.sig) else {
            return "invalid";
        };
        match tebako_signer::verify_detached_full(keyring, self.payload().as_bytes(), &sig) {
            Ok(tebako_signer::VerifyOutcome::Trusted(_)) => "valid",
            Ok(tebako_signer::VerifyOutcome::Untrusted(_)) => "unknown-key",
            Ok(tebako_signer::VerifyOutcome::Invalid(_)) => "invalid",
            Err(_) => "invalid",
        }
    }
}

/// Percent-encode a journal value (the replay grammar's safe alphabet) so
/// the line stays one unambiguous token.
pub fn encode_value(s: &str) -> String {
    crate::replay::encode_value(s)
}

fn decode_value(s: &str) -> Result<String, String> {
    crate::replay::decode_value(s)
}

/// Encode argv as a JSON array with every space and control character
/// escaped — valid JSON, no literal space, so the journal line's
/// space-delimited grammar stays unambiguous.
pub fn encode_argv(args: &[String]) -> String {
    let mut out = String::from("[");
    for (i, arg) in args.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('"');
        for ch in arg.chars() {
            match ch {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if c.is_control() || c == ' ' || c == '\u{7f}' => {
                    out.push_str(&format!("\\u{:04x}", c as u32));
                }
                c => out.push(c),
            }
        }
        out.push('"');
    }
    out.push(']');
    out
}

fn decode_argv(raw: &str) -> Result<Vec<String>, String> {
    let value = tebako_json::parse(raw).map_err(|e| format!("malformed argv ({e})"))?;
    let tebako_json::Value::Array(items) = value else {
        return Err(format!("argv is not a JSON array: {raw}"));
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(
            item.as_string()
                .ok_or_else(|| format!("argv element is not a string: {raw}"))?
                .to_string(),
        );
    }
    Ok(out)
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

fn from_hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    for pair in s.as_bytes().chunks(2) {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out.push((hi * 16 + lo) as u8);
    }
    Some(out)
}

fn hash_file(path: &Path) -> Result<(String, u64), TebakoError> {
    let mut f = std::fs::File::open(path).map_err(|e| {
        TebakoError::new(
            format!("cannot read the package {}: {e}", path.display()),
            EX_TEBAKO_IO,
        )
    })?;
    let mut hasher = Sha256::new();
    let mut size = 0u64;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).map_err(|e| {
            TebakoError::new(
                format!("cannot read the package {}: {e}", path.display()),
                EX_TEBAKO_IO,
            )
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        size += n as u64;
    }
    let digest: [u8; 32] = hasher.finalize().into();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    Ok((hex, size))
}

/// The package's runtime metadata: ref plus the locked digest pin when
/// the type-2 manifest carries one.
fn runtime_metadata(package: &Path) -> (String, String) {
    let mut f = match std::fs::File::open(package) {
        Ok(f) => f,
        Err(_) => return ("-".to_string(), "-".to_string()),
    };
    let manifest = match tpkg::read_from(&mut f) {
        Ok(m) => m,
        Err(_) => return ("-".to_string(), "-".to_string()),
    };
    let mut runtime_ref = manifest.runtime_ref_str().unwrap_or("-").to_string();
    let mut runtime_sha = "-".to_string();
    if let Ok(Some(pm)) = manifest.package_manifest() {
        if let Some(entry) = pm.entries.first() {
            if !entry.runtime_ref.is_empty() {
                runtime_ref = entry.runtime_ref.clone();
            }
        }
        if let Some(lock) = &pm.lock {
            if let Some(rt) = &lock.runtime {
                for artifact in [&rt.exe, &rt.image, &rt.dll].into_iter().flatten() {
                    if let Some(pin) = artifact.sha256.for_host(tpkg::Platform::host()) {
                        if pin.len() == 64 && pin.bytes().all(|b| b.is_ascii_hexdigit()) {
                            runtime_sha = pin.to_ascii_lowercase();
                            break;
                        }
                    }
                }
            }
        }
    }
    (runtime_ref, runtime_sha)
}

/// Record one run receipt after a completed captured run, then seal the
/// journal over it. Every failure is a named error (`EX_TEBAKO_IO`) — a
/// receipt that cannot be written or anchored never fakes success.
pub fn record_receipt(
    plan: &RunPlan,
    outcome: &ExecOutcome,
    airgap: bool,
) -> Result<RunReceipt, TebakoError> {
    let journal = tfs::journal::journal_file().ok_or_else(|| {
        TebakoError::new(
            "cannot record the run receipt: no audit journal path resolves (set TEBAKO_HOME or TEBAKO_JAIL_JOURNAL)",
            EX_TEBAKO_IO,
        )
    })?;
    let (package_sha256, package_bytes) = hash_file(&plan.program)?;
    let (runtime_ref, runtime_sha256) = runtime_metadata(&plan.program);
    let jail = plan
        .env
        .iter()
        .find(|(k, _)| k == "TEBAKO_JAIL")
        .map(|(_, v)| v.clone())
        .unwrap_or_else(|| "-".to_string());
    let jail_sha256 = if jail == "-" {
        "-".to_string()
    } else {
        sha256_hex(jail.as_bytes())
    };
    let (profile, profile_sha256) = if jail == "-" {
        (None, None)
    } else {
        match tpkg::HostJail::parse_env_spec(&jail) {
            Ok(j) => match j.hardened {
                Some(p) => (
                    Some(p.as_str().to_string()),
                    Some(sha256_hex(p.as_str().as_bytes())),
                ),
                None => (None, None),
            },
            Err(_) => (None, None),
        }
    };
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // The agent identity that ran the package (spec 51 §3): attribution
    // rides the signed receipt's canonical payload. A malformed
    // `TEBAKO_AGENT_ID` is a named error, never a silently anonymous
    // receipt.
    let identity =
        crate::agent::AgentIdentity::from_env(|k| std::env::var(k).ok()).map_err(|e| {
            TebakoError::new(format!("cannot record the run receipt: {e}"), EX_TEBAKO_IO)
        })?;
    let (agent, agent_credential) = match &identity {
        Some(identity) => (Some(identity.id.clone()), identity.credential_fingerprint()),
        None => (None, None),
    };
    let mut receipt = RunReceipt {
        ts,
        argv: plan.args.clone(),
        package: plan.program.display().to_string(),
        package_sha256,
        package_bytes,
        runtime_ref,
        runtime_sha256,
        jail,
        jail_sha256,
        profile,
        profile_sha256,
        exit_code: outcome.exit_code,
        stdout_sha256: outcome.stdout_sha256.clone(),
        stdout_bytes: outcome.stdout_bytes,
        stderr_sha256: outcome.stderr_sha256.clone(),
        stderr_bytes: outcome.stderr_bytes,
        airgap,
        agent,
        agent_credential,
        key: "-".to_string(),
        sig: "-".to_string(),
    };

    let mut home_for_seal: Option<std::path::PathBuf> = None;
    match audit::seal_signing_key(None)? {
        Some((home, key)) => {
            match tebako_signer::register_trusted(&home, &key.public_key) {
                Ok(_) => {}
                Err(e) => eprintln!(
                    "tebako: WARNING: the run receipt was signed with key {} but that key could not be registered in this store's trusted keyring ({e}) — 'tebako audit report' will report the signer as unknown",
                    key.keyid_hex()
                ),
            }
            receipt.key = key.keyid_hex();
            let sig = tebako_signer::sign_detached(
                receipt.payload().as_bytes(),
                &key.secret_key,
                &key.fingerprint,
            )
            .map_err(|e| {
                TebakoError::new(
                    format!(
                        "cannot sign the run receipt with key {}: {e}",
                        key.keyid_hex()
                    ),
                    EX_TEBAKO_IO,
                )
            })?;
            receipt.sig = audit::hex(&sig);
            home_for_seal = Some(home);
        }
        None => {
            eprintln!(
                "tebako: WARNING: run receipt recorded WITHOUT a signature — configure a key with 'tebako keys'"
            );
        }
    }

    if let Some(dir) = journal.parent() {
        std::fs::create_dir_all(dir).map_err(|e| {
            TebakoError::new(
                format!("cannot create {}: {e}", dir.display()),
                EX_TEBAKO_IO,
            )
        })?;
    }
    {
        use std::io::Write as _;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&journal)
            .map_err(|e| {
                TebakoError::new(
                    format!("cannot open the audit journal {}: {e}", journal.display()),
                    EX_TEBAKO_IO,
                )
            })?;
        writeln!(f, "{}", receipt.line()).map_err(|e| {
            TebakoError::new(
                format!("cannot write the run receipt to {}: {e}", journal.display()),
                EX_TEBAKO_IO,
            )
        })?;
    }

    // Anchor the receipt by construction: the same seal writer
    // `tebako audit --seal` uses appends a chained-digest seal over the
    // journal (including this receipt). A seal that cannot be written is
    // a named error, never a silent unanchored "success".
    let seal_home = home_for_seal.or_else(tfs::journal::tebako_home_dir);
    let outcome = audit::seal_journal_at_with_anchor(&journal, seal_home.as_deref(), None)
        .map_err(|e| {
            TebakoError::new(
                format!("cannot seal the run receipt: {}", e.message),
                e.code,
            )
        })?;
    if let Some(warning) = &outcome.0.warning {
        eprintln!("{warning}");
    }
    eprintln!(
        "tebako: run receipt recorded in {} (package sha256:{}, jail sha256:{}, exit {}, airgap {})",
        journal.display(),
        receipt.package_sha256,
        receipt.jail_sha256,
        receipt.exit_code,
        receipt.airgap
    );
    Ok(receipt)
}

/// Read and parse every run-receipt record in a ledger.
pub fn receipts_in(ledger: &Ledger) -> Result<Vec<RunReceipt>, String> {
    let mut out = Vec::new();
    for rec in &ledger.records {
        if rec.event == EVENT {
            out.push(RunReceipt::parse(rec)?);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(agent: Option<(&str, &str)>) -> RunReceipt {
        let hex = "a".repeat(64);
        RunReceipt {
            ts: 1_761_000_000,
            argv: vec!["app".to_string(), "--flag".to_string()],
            package: "/opt/app".to_string(),
            package_sha256: hex.clone(),
            package_bytes: 123,
            runtime_ref: "ruby@3.4.2".to_string(),
            runtime_sha256: hex.clone(),
            jail: "open;airgap".to_string(),
            jail_sha256: hex.clone(),
            profile: None,
            profile_sha256: None,
            exit_code: 0,
            stdout_sha256: hex.clone(),
            stdout_bytes: 12,
            stderr_sha256: hex.clone(),
            stderr_bytes: 0,
            airgap: true,
            agent: agent.map(|(id, _)| id.to_string()),
            agent_credential: agent.map(|(_, fp)| fp.to_string()),
            key: "-".to_string(),
            sig: "-".to_string(),
        }
    }

    fn parse(line: &str) -> RunReceipt {
        let rec = crate::audit::parse_record(1, line).expect("record parses");
        RunReceipt::parse(&rec).expect("receipt parses")
    }

    #[test]
    fn payload_tag_is_v1_without_an_agent_and_v2_with_one() {
        let plain = sample(None);
        assert!(plain.payload().starts_with("tebako-run-receipt-v1\n"));
        assert_eq!(plain.payload().lines().count(), 19);
        let attributed = sample(Some(("alpha", &"b".repeat(64))));
        let payload = attributed.payload();
        assert!(payload.starts_with("tebako-run-receipt-v2\n"), "{payload}");
        assert_eq!(payload.lines().count(), 21);
        assert!(payload
            .ends_with("alpha\nbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"));
    }

    #[test]
    fn body_round_trips_the_agent_identity_and_legacy_lines_still_parse() {
        let attributed = sample(Some(("alpha", &"b".repeat(64))));
        let parsed = parse(&attributed.line());
        assert_eq!(parsed, attributed);
        assert_eq!(parsed.agent.as_deref(), Some("alpha"));
        assert_eq!(parsed.agent_credential, Some("b".repeat(64)));

        let plain = sample(None);
        let parsed = parse(&plain.line());
        assert_eq!(parsed.agent, None);
        assert_eq!(parsed.agent_credential, None);

        // A receipt written before spec 51 has neither agent key.
        let legacy = plain.line().replace("agent=- agent_credential=- ", "");
        let parsed = parse(&legacy);
        assert_eq!(parsed, plain);
    }

    #[test]
    fn a_malformed_agent_credential_is_a_named_parse_error() {
        let line = sample(Some(("alpha", &"b".repeat(64))))
            .line()
            .replace(&"b".repeat(64), "not-a-sha256");
        let rec = crate::audit::parse_record(1, &line).expect("record parses");
        let err = RunReceipt::parse(&rec).unwrap_err();
        assert!(err.contains("malformed agent_credential"), "{err}");
    }
}
