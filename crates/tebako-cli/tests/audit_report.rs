//! `tebako audit report` (tebako#1397): offline auditor reports in
//! json/html/txt, anchored verification, a tampered journal failing by
//! name in the report, classical + PQC report signing with a `.sha256`
//! sidecar, and offline report verification.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

struct Fixture {
    dir: PathBuf,
    home: PathBuf,
    journal: PathBuf,
    anchor: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "tebako-cli-audit-report-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        let home = dir.join("home");
        fs::create_dir_all(&home).unwrap();
        let journal = dir.join("journal.log");
        let jail_sha = sha256_hex(b"open;airgap");
        let lines = [
            "1761000000 event=payload-installed name=metanorma version=1.17.0 sha256=aaa origin=https://example.test/m.tfs".to_string(),
            "1761000001 event=payload-signature-trusted origin=https://example.test/m.tfs signer=abcdef0123456789".to_string(),
            "1761000002 event=jail-deny path=/etc/shadow op=read source=user".to_string(),
            "1761000003 event=bundle-upgraded name=app version=1.0 mode=prefix added=1 changed=0 unchanged=0 removed=0 source=/b.tar.gz".to_string(),
            format!(
                "1761000004 event=run-receipt argv=[\"app\",\"--flag\"] package=/opt/app package_sha256={} package_bytes=123 runtime_ref=ruby%403.4.2 runtime_sha256={} jail=open%3Bairgap jail_sha256={} profile=- profile_sha256=- exit_code=0 stdout_sha256={} stdout_bytes=12 stderr_sha256={} stderr_bytes=0 airgap=true key=- sig=-",
                "a".repeat(64),
                "b".repeat(64),
                jail_sha,
                "c".repeat(64),
                "d".repeat(64),
            ),
        ];
        fs::write(&journal, format!("{}\n", lines.join("\n"))).unwrap();
        let anchor = dir.join("anchor.log");
        Fixture {
            dir,
            home,
            journal,
            anchor,
        }
    }

    fn run_with(&self, args: &[&str], envs: &[(&str, &str)]) -> (i32, String, String) {
        let mut cmd = Command::new(tebako_bin());
        cmd.args(args)
            .env("TEBAKO_HOME", &self.home)
            .env("TEBAKO_JAIL_JOURNAL", &self.journal)
            .env_remove("TEBAKO_SIGN")
            .env_remove("TEBAKO_AIRGAP");
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let out = cmd.output().unwrap_or_else(|e| panic!("spawn failed: {e}"));
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        self.run_with(args, &[("TEBAKO_SIGN", "0")])
    }

    fn seal_anchored(&self) {
        let (code, stdout, stderr) =
            self.run(&["audit", "--seal", "--anchor", self.anchor.to_str().unwrap()]);
        assert_eq!(code, 0, "seal failed:\n{stdout}\n{stderr}");
    }

    fn json(&self, args: &[&str]) -> (i32, tebako_json::Value, String, String) {
        let (code, stdout, stderr) = self.run(args);
        let text = stdout
            .split("Tebako script failed:")
            .next()
            .unwrap_or_default()
            .trim();
        let doc = tebako_json::parse(text)
            .unwrap_or_else(|e| panic!("bad JSON ({e}): {text}\nstderr: {stderr}"));
        (code, doc, stdout, stderr)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let d: [u8; 32] = sha2::Sha256::digest(bytes).into();
    let mut out = String::with_capacity(64);
    for b in d {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

trait Tables {
    fn tables(&self) -> Vec<&tebako_json::Value>;
}

impl Tables for tebako_json::Value {
    fn tables(&self) -> Vec<&tebako_json::Value> {
        match self {
            tebako_json::Value::Array(items) => items.iter().collect(),
            tebako_json::Value::Object(_) => vec![self],
            _ => Vec::new(),
        }
    }
}

fn get<'a>(v: &'a tebako_json::Value, path: &[&str]) -> Option<&'a tebako_json::Value> {
    let mut cur = v;
    for key in path {
        cur = cur.find(key)?;
    }
    Some(cur)
}

fn str_at(v: &tebako_json::Value, path: &[&str]) -> Option<String> {
    get(v, path).and_then(|x| x.as_string())
}

fn u64_at(v: &tebako_json::Value, path: &[&str]) -> Option<u64> {
    get(v, path).and_then(|x| x.as_u64())
}

#[test]
fn report_renders_json_html_txt_with_every_offline_section() {
    let fx = Fixture::new("formats");
    fx.seal_anchored();

    let (code, doc, stdout, stderr) = fx.json(&[
        "audit",
        "report",
        "--format",
        "json",
        "--anchor",
        fx.anchor.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    assert_eq!(u64_at(&doc, &["audit_report_schema"]), Some(1));
    assert_eq!(
        str_at(&doc, &["anchor", "mode"]).as_deref(),
        Some("anchor-log")
    );
    assert_eq!(
        str_at(&doc, &["anchor", "outcome"]).as_deref(),
        Some("sealed")
    );
    assert_eq!(
        get(&doc, &["anchor", "verified"]),
        Some(&tebako_json::Value::Bool(true))
    );
    assert_eq!(
        get(&doc, &["anchor", "finding"]),
        Some(&tebako_json::Value::Null)
    );
    assert_eq!(u64_at(&doc, &["totals", "lines"]), Some(5));
    assert_eq!(u64_at(&doc, &["totals", "selected"]), Some(5));
    assert_eq!(u64_at(&doc, &["totals", "runs"]), Some(1));
    assert_eq!(u64_at(&doc, &["totals", "installs"]), Some(1));
    assert_eq!(u64_at(&doc, &["totals", "upgrades"]), Some(1));
    assert!(u64_at(&doc, &["totals", "signature_verifications"]).unwrap() >= 1);
    assert_eq!(u64_at(&doc, &["totals", "jail_denials"]), Some(1));
    assert_eq!(u64_at(&doc, &["totals", "policy_hashes"]), Some(1));

    let run = &get(&doc, &["runs"]).unwrap().tables()[0];
    assert_eq!(str_at(run, &["jail"]).as_deref(), Some("open;airgap"));
    assert_eq!(get(run, &["airgap"]), Some(&tebako_json::Value::Bool(true)));
    assert_eq!(str_at(run, &["signature"]).as_deref(), Some("unsigned"));
    let argv = get(run, &["argv"]).unwrap().tables();
    let argv: Vec<String> = argv.iter().filter_map(|v| v.as_string()).collect();
    assert_eq!(argv, vec!["app".to_string(), "--flag".to_string()]);

    let installs = get(&doc, &["installs"]).unwrap().tables();
    assert_eq!(installs.len(), 1);
    assert_eq!(
        str_at(installs[0], &["event"]).as_deref(),
        Some("payload-installed")
    );
    assert_eq!(str_at(installs[0], &["name"]).as_deref(), Some("metanorma"));
    let upgrades = get(&doc, &["upgrades"]).unwrap().tables();
    assert_eq!(
        str_at(upgrades[0], &["event"]).as_deref(),
        Some("bundle-upgraded")
    );
    let verifications = get(&doc, &["signature_verifications"]).unwrap().tables();
    assert!(verifications
        .iter()
        .any(
            |v| str_at(v, &["event"]).as_deref() == Some("payload-signature-trusted")
                && str_at(v, &["signer"]).as_deref() == Some("abcdef0123456789")
        ));
    let policies = get(&doc, &["policy_hashes"]).unwrap().tables();
    assert_eq!(
        str_at(policies[0], &["policy"]).as_deref(),
        Some("open;airgap")
    );
    assert_eq!(
        str_at(policies[0], &["sha256"]).as_deref(),
        Some(sha256_hex(b"open;airgap").as_str())
    );
    assert!(!get(&doc, &["proved"]).unwrap().tables().is_empty());
    assert!(!get(&doc, &["not_proved"]).unwrap().tables().is_empty());

    // --json is the JSON format alias.
    let (code, doc2, _, stderr) = fx.json(&[
        "audit",
        "report",
        "--json",
        "--anchor",
        fx.anchor.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(u64_at(&doc2, &["audit_report_schema"]), Some(1));

    // The window filters the records but never the file total.
    let (code, doc, _, stderr) = fx.json(&[
        "audit",
        "report",
        "--format",
        "json",
        "--anchor",
        fx.anchor.to_str().unwrap(),
        "--since",
        "1761000001",
        "--until",
        "1761000003",
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(u64_at(&doc, &["totals", "lines"]), Some(5));
    assert_eq!(u64_at(&doc, &["totals", "selected"]), Some(3));
    assert_eq!(u64_at(&doc, &["totals", "runs"]), Some(0));

    // HTML and txt render the same sections.
    let (code, html, stderr) = fx.run(&[
        "audit",
        "report",
        "--format",
        "html",
        "--anchor",
        fx.anchor.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert!(html.contains("<!DOCTYPE html>"), "{html}");
    assert!(html.contains("<h2>Runs</h2>"), "{html}");
    assert!(html.contains("open;airgap"), "{html}");
    assert!(html.contains("<h2>Not proved</h2>"), "{html}");

    let (code, txt, stderr) = fx.run(&[
        "audit",
        "report",
        "--format",
        "txt",
        "--anchor",
        fx.anchor.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert!(txt.contains("tebako audit report"), "{txt}");
    assert!(txt.contains("Runs:"), "{txt}");
    assert!(txt.contains("Policy hashes:"), "{txt}");
    assert!(txt.contains("Not proved:"), "{txt}");

    // --out writes the report and leaves stdout free of the document.
    let out = fx.dir.join("report.json");
    let (code, _stdout, stderr) = fx.run(&[
        "audit",
        "report",
        "--format",
        "json",
        "--anchor",
        fx.anchor.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(code, 0, "{stderr}");
    let written = fs::read_to_string(&out).unwrap();
    let doc = tebako_json::parse(written.trim()).unwrap();
    assert_eq!(u64_at(&doc, &["audit_report_schema"]), Some(1));
    assert!(out.with_file_name("report.json.sha256").is_file());
}

#[test]
fn tampered_journal_fails_anchor_verification_by_name_in_the_report() {
    let fx = Fixture::new("tamper");
    fx.seal_anchored();
    let original = fs::read_to_string(&fx.journal).unwrap();
    let mut lines: Vec<String> = original.lines().map(str::to_string).collect();
    lines[2] = "1761000002 event=jail-deny path=/etc/passwd op=read source=user".to_string();
    fs::write(&fx.journal, lines.join("\n") + "\n").unwrap();

    let out = fx.dir.join("tampered-report.json");
    let (code, stdout, stderr) = fx.run(&[
        "audit",
        "report",
        "--format",
        "json",
        "--anchor",
        fx.anchor.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    let all = format!("{stdout}\n{stderr}");
    assert_eq!(code, 80, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(
        all.contains("altered"),
        "the named finding must appear: {all}"
    );
    let written = fs::read_to_string(&out).expect("the report is still written");
    let doc = tebako_json::parse(written.trim()).unwrap();
    assert_eq!(
        str_at(&doc, &["anchor", "outcome"]).as_deref(),
        Some("tampered")
    );
    assert_eq!(
        str_at(&doc, &["anchor", "finding"]).as_deref(),
        Some("altered")
    );
    assert_eq!(
        get(&doc, &["anchor", "verified"]),
        Some(&tebako_json::Value::Bool(false))
    );
    assert_eq!(
        str_at(&doc, &["anchor", "anchor_detail", "finding"]).as_deref(),
        Some("altered")
    );

    // Removing a covered record is the named `removed` finding.
    lines.pop();
    fs::write(&fx.journal, lines.join("\n") + "\n").unwrap();
    let (code, stdout, stderr) = fx.run(&[
        "audit",
        "report",
        "--format",
        "json",
        "--anchor",
        fx.anchor.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    let all = format!("{stdout}\n{stderr}");
    assert_eq!(code, 80, "{all}");
    assert!(all.contains("removed"), "{all}");
}

#[test]
fn report_signs_classical_and_pqc_and_verifies_offline_until_tampered() {
    let fx = Fixture::new("signed");
    fx.seal_anchored();
    let dual = tebako_signer::pqc::generate_dual_mode_key(
        "tebako audit report test <dual@tebako.invalid>",
    )
    .expect("mint dual-mode key");
    let instrument = tebako_signer::pqc::export_signing_instrument(&dual.secret_key).unwrap();
    fs::create_dir_all(fx.home.join("keys")).unwrap();
    fs::write(fx.home.join("keys/ci-report.key"), &instrument).unwrap();
    let keyid = tebako_signer::hex_lower(
        &tebako_signer::keyid_bytes_from_fingerprint(&dual.primary_fingerprint).unwrap(),
    );

    let out = fx.dir.join("report.json");
    let (code, stdout, stderr) = fx.run(&[
        "audit",
        "report",
        "--format",
        "json",
        "--anchor",
        fx.anchor.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
        "--key",
        &keyid,
    ]);
    assert_eq!(code, 0, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(
        out.with_file_name("report.json.asc").is_file(),
        "classical arm"
    );
    assert!(
        out.with_file_name("report.json.pqc.asc").is_file(),
        "PQC arm"
    );
    assert!(
        out.with_file_name("report.json.sha256").is_file(),
        "sha256 sidecar"
    );
    let doc = tebako_json::parse(fs::read_to_string(&out).unwrap().trim()).unwrap();
    assert_eq!(
        get(&doc, &["signing", "signed"]),
        Some(&tebako_json::Value::Bool(true))
    );
    assert_eq!(
        str_at(&doc, &["signing", "signer", "keyid"]).as_deref(),
        Some(keyid.as_str())
    );
    assert!(str_at(&doc, &["signing", "signer", "pqc_keyid"]).is_some());
    let sidecar = fs::read_to_string(out.with_file_name("report.json.sha256")).unwrap();
    assert!(
        sidecar.starts_with(&sha256_hex(&fs::read(&out).unwrap())),
        "{sidecar}"
    );

    // Offline report verification: digest + both signature arms.
    let (code, stdout, stderr) = fx.run(&["audit", "report", "verify", out.to_str().unwrap()]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    assert!(stdout.contains("OK:"), "{stdout}");
    let (code, doc, _, stderr) =
        fx.json(&["audit", "report", "verify", out.to_str().unwrap(), "--json"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(u64_at(&doc, &["audit_report_verify_schema"]), Some(1));
    assert_eq!(
        get(&doc, &["signed"]),
        Some(&tebako_json::Value::Bool(true))
    );
    assert_eq!(get(&doc, &["arms"]).unwrap().tables().len(), 2);

    // A tampered report fails verification by name (sidecar digest mismatch).
    let original = fs::read(&out).unwrap();
    fs::write(&out, b"tampered report bytes\n").unwrap();
    let (code, stdout, stderr) = fx.run(&["audit", "report", "verify", out.to_str().unwrap()]);
    let all = format!("{stdout}\n{stderr}");
    assert_eq!(code, 80, "{all}");
    assert!(all.contains("tampered"), "{all}");
    fs::write(&out, &original).unwrap();

    // A rewritten classical signature fails closed (71).
    let asc = out.with_file_name("report.json.asc");
    let armored = fs::read_to_string(&asc).unwrap();
    let mut lines: Vec<String> = armored.lines().map(str::to_string).collect();
    let body_index = lines
        .iter()
        .position(|l| l.starts_with("iQ") || l.starts_with("wy") || l.starts_with("lQ"))
        .unwrap_or(3);
    let mut bytes = lines[body_index].clone().into_bytes();
    bytes[0] = if bytes[0] == b'A' { b'B' } else { b'A' };
    lines[body_index] = String::from_utf8(bytes).unwrap();
    fs::write(&asc, lines.join("\n") + "\n").unwrap();
    let (code, stdout, stderr) = fx.run(&["audit", "report", "verify", out.to_str().unwrap()]);
    let all = format!("{stdout}\n{stderr}");
    assert_eq!(code, 71, "{all}");
    assert!(
        all.contains("invalid") || all.contains("cannot be checked"),
        "{all}"
    );
    fs::write(&asc, armored).unwrap();

    // A verifier without the signer's key fails closed (71 untrusted).
    let other = fx.dir.join("other-home");
    fs::create_dir_all(&other).unwrap();
    let (code, stdout, stderr) = fx.run_with(
        &["audit", "report", "verify", out.to_str().unwrap()],
        &[("TEBAKO_HOME", other.to_str().unwrap())],
    );
    let all = format!("{stdout}\n{stderr}");
    assert_eq!(code, 71, "{all}");
    assert!(all.contains("untrusted"), "{all}");
}

#[test]
fn report_usage_and_missing_sidecar_are_named() {
    let fx = Fixture::new("usage");
    fx.seal_anchored();
    // Signing without --out is a usage error.
    let (code, stdout, stderr) = fx.run(&["audit", "report", "--key", "0123456789abcdef"]);
    let all = format!("{stdout}\n{stderr}");
    assert_eq!(code, 64, "{all}");
    assert!(all.contains("--out"), "{all}");
    // PQC key requires the classical key.
    let (code, stdout, stderr) = fx.run(&[
        "audit",
        "report",
        "--out",
        fx.dir.join("r.txt").to_str().unwrap(),
        "--pqc-key",
        "0123456789abcdef",
    ]);
    let all = format!("{stdout}\n{stderr}");
    assert_eq!(code, 64, "{all}");
    assert!(all.contains("--pqc-key"), "{all}");
    // Unknown format.
    let (code, stdout, stderr) = fx.run(&["audit", "report", "--format", "pdf"]);
    let all = format!("{stdout}\n{stderr}");
    assert_eq!(code, 64, "{all}");
    assert!(all.contains("unknown audit report format"), "{all}");
    // Verifying a report with no sidecar is the named IO error.
    let orphan = fx.dir.join("orphan.json");
    fs::write(&orphan, b"{}\n").unwrap();
    let (code, stdout, stderr) = fx.run(&["audit", "report", "verify", orphan.to_str().unwrap()]);
    let all = format!("{stdout}\n{stderr}");
    assert_eq!(code, 74, "{all}");
    assert!(all.contains(".sha256"), "{all}");
}
