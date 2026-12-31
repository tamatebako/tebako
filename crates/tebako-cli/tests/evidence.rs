//! `tebako audit evidence verify` (spec 47, tebako#1345): signed,
//! schema-versioned verification verdicts — strict shape validation,
//! evidence/subject digest checks, both OpenPGP signature arms against a
//! temp home keyring, `TEBAKO_REQUIRE_SIGNED` fail-closed behaviour, the
//! `audit_evidence_schema: 1` JSON document, and release-asset resolution
//! over a `file://` mirror with no network.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tebako_json::Value;

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("tebako-cli-evidence-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct Fixture {
    dir: PathBuf,
    home: PathBuf,
    work: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let dir = scratch(tag);
        let home = dir.join("home");
        let work = dir.join("work");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&work).unwrap();
        Fixture { dir, home, work }
    }

    fn run_with(&self, args: &[&str], envs: &[(&str, &str)]) -> (i32, String, String) {
        let mut cmd = Command::new(tebako_bin());
        cmd.args(args)
            .env("TEBAKO_HOME", &self.home)
            .current_dir(&self.work)
            .env_remove("TEBAKO_REQUIRE_SIGNED")
            .env_remove("TEBAKO_SIGN")
            .env_remove("TEBAKO_EVIDENCE_MIRROR")
            .env_remove("HTTPS_PROXY")
            .env_remove("https_proxy")
            .env_remove("HTTP_PROXY")
            .env_remove("http_proxy")
            .env_remove("ALL_PROXY")
            .env_remove("all_proxy");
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
        self.run_with(args, &[])
    }

    fn json(&self, args: &[&str]) -> (i32, Value, String, String) {
        let (code, stdout, stderr) = self.run(args);
        let doc = tebako_json::parse(stdout.trim())
            .unwrap_or_else(|e| panic!("stdout is not one JSON document ({e}):\n{stdout}"));
        (code, doc, stdout, stderr)
    }

    fn classical_key(&self) -> tebako_signer::PressKey {
        let key = tebako_signer::press_local_key(&self.home).unwrap();
        tebako_signer::register_trusted(&self.home, &key.public_key).unwrap();
        key
    }

    fn untrusted_key(&self) -> tebako_signer::PressKey {
        let donor = self.dir.join("untrusted-home");
        fs::create_dir_all(&donor).unwrap();
        tebako_signer::press_local_key(&donor).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

const SOURCE_COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
const CHECK_DIGEST: &str = "abcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcdefabcd";
const RELEASE_REF: &str = "tfs:github:tamatebako/tebako:v2.0.0";

fn jstr(s: &str) -> Value {
    Value::String(s.to_string())
}

fn obj(members: Vec<(&str, Value)>) -> Value {
    Value::Object(
        members
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

fn set(value: Value, key: &str, new: Value) -> Value {
    let Value::Object(mut members) = value else {
        panic!("set on a non-object")
    };
    if let Some(member) = members.iter_mut().find(|(k, _)| k == key) {
        member.1 = new;
    } else {
        members.push((key.to_string(), new));
    }
    Value::Object(members)
}

fn remove(value: Value, key: &str) -> Value {
    let Value::Object(members) = value else {
        panic!("remove on a non-object")
    };
    Value::Object(members.into_iter().filter(|(k, _)| k != key).collect())
}

fn keys_of(value: &Value) -> Vec<String> {
    let Value::Object(members) = value else {
        panic!("keys_of on a non-object")
    };
    members.iter().map(|(k, _)| k.clone()).collect()
}

fn at<'a>(value: &'a Value, path: &[&str]) -> &'a Value {
    let mut cur = value;
    for key in path {
        cur = cur
            .find(key)
            .unwrap_or_else(|| panic!("missing `{key}` in {path:?}"));
    }
    cur
}

fn string_at(value: &Value, path: &[&str]) -> Option<String> {
    at_opt(value, path).and_then(Value::as_string)
}

fn items<'a>(value: &'a Value, path: &[&str]) -> &'a [Value] {
    match at(value, path) {
        Value::Array(items) => items,
        other => panic!("{path:?} is not an array: {other:?}"),
    }
}

fn at_opt<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut cur = value;
    for key in path {
        cur = cur.find(key)?;
    }
    Some(cur)
}

fn signature_value(signed: bool, classical: Option<&str>, pqc: Option<&str>) -> Value {
    let mut members = vec![("signed", Value::Bool(signed))];
    if let Some(asc) = classical {
        members.push((
            "classical",
            obj(vec![("asc", jstr(asc)), ("keyid", Value::Null)]),
        ));
    }
    if let Some(asc) = pqc {
        members.push(("pqc", obj(vec![("asc", jstr(asc)), ("keyid", Value::Null)])));
    }
    obj(members)
}

fn verdict_doc(
    id: &str,
    kind: &str,
    subject_artifact: Option<(&str, &str)>,
    evidence: &[(&str, &str)],
    signature: Value,
) -> Value {
    let mut subjects = vec![
        obj(vec![
            ("kind", jstr("release")),
            ("ref", jstr(RELEASE_REF)),
            ("commit", jstr(SOURCE_COMMIT)),
        ]),
        obj(vec![
            ("kind", jstr("tag")),
            ("ref", jstr("v2.0.0")),
            ("commit", jstr(SOURCE_COMMIT)),
        ]),
    ];
    if let Some((name, sha)) = subject_artifact {
        subjects.push(obj(vec![
            ("kind", jstr("artifact")),
            ("ref", jstr(name)),
            ("sha256", jstr(sha)),
        ]));
    }
    let evidence_rows = evidence
        .iter()
        .map(|(name, sha)| obj(vec![("name", jstr(name)), ("sha256", jstr(sha))]))
        .collect();
    obj(vec![
        ("schema_version", Value::Number("1".to_string())),
        ("kind", jstr(kind)),
        ("id", jstr(id)),
        ("created_at", jstr("2026-12-28T00:00:00Z")),
        ("subject", Value::Array(subjects)),
        (
            "inputs",
            obj(vec![
                ("runner", jstr("github-actions ubuntu-24.04")),
                ("toolchain", jstr("rust 1.88 + ruby 3.4.2")),
                ("os", jstr("linux")),
                ("triplet", jstr("x86_64-linux")),
                ("tebako_version", jstr("2.8.111")),
                ("source_commit", jstr(SOURCE_COMMIT)),
            ]),
        ),
        (
            "result",
            obj(vec![
                ("status", jstr("pass")),
                (
                    "checks",
                    Value::Array(vec![obj(vec![
                        ("name", jstr("reproducible-press")),
                        ("status", jstr("pass")),
                        ("detail", jstr("image bytes are deterministic")),
                        ("digest", jstr(CHECK_DIGEST)),
                    ])]),
                ),
            ]),
        ),
        ("evidence", Value::Array(evidence_rows)),
        ("signature", signature),
    ])
}

fn write_json(path: &Path, doc: &Value) {
    fs::write(path, tebako_json::to_string(doc)).unwrap();
}

fn write_evidence(dir: &Path, name: &str, bytes: &[u8]) -> String {
    fs::write(dir.join(name), bytes).unwrap();
    tebako_resolve::sha256_hex(bytes)
}

fn sign_file(secret: &[u8], fingerprint: &str, data: &[u8], path: &Path) {
    let sig = tebako_signer::sign_detached(data, secret, fingerprint).unwrap();
    fs::write(path, sig).unwrap();
}

fn dual_mode_key() -> tebako_signer::pqc::DualModeKeyResult {
    assert!(
        tebako_signer::pqc::supports_pqc(),
        "the vendored librnp must carry ENABLE_PQC for the dual-arm test"
    );
    tebako_signer::pqc::generate_dual_mode_key(
        "tebako-cli evidence verify test <evidence@tebako.invalid>",
    )
    .expect("mint a dual-mode key")
}

#[test]
fn signed_verdict_verifies_both_arms_and_emits_the_stable_document() {
    let fx = Fixture::new("signed");
    let evidence_sha = write_evidence(&fx.work, "repro-log.txt", b"reproduction log\n");
    let artifact = "tebako-2.8.111-x86_64-linux.tfs";
    let artifact_sha = write_evidence(&fx.work, artifact, b"the deterministic image bytes");

    let dm = dual_mode_key();
    tebako_signer::register_trusted(&fx.home, &dm.public_key).unwrap();
    let classical_asc = "repro.verdict.json.asc";
    let pqc_asc = "repro.verdict.json.pqc.asc";
    let doc = verdict_doc(
        "repro-2026-12-28-v2.0.0",
        "reproducibility",
        Some((artifact, &artifact_sha)),
        &[("repro-log.txt", &evidence_sha)],
        signature_value(true, Some(classical_asc), Some(pqc_asc)),
    );
    let verdict_path = fx.work.join("repro.verdict.json");
    write_json(&verdict_path, &doc);
    let bytes = fs::read(&verdict_path).unwrap();
    sign_file(
        &dm.secret_key,
        &dm.primary_fingerprint,
        &bytes,
        &fx.work.join(classical_asc),
    );
    sign_file(
        &dm.secret_key,
        &dm.pqc_sub_fingerprint,
        &bytes,
        &fx.work.join(pqc_asc),
    );

    let target = verdict_path.display().to_string();
    let (code, stdout, stderr) = fx.run(&["audit", "evidence", "verify", &target]);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("OK: 1 verdict(s) verified"), "{stdout}");
    assert!(stdout.contains("reproducibility"), "{stdout}");
    assert!(stdout.contains("repro-2026-12-28-v2.0.0"), "{stdout}");
    assert!(stdout.contains(RELEASE_REF), "{stdout}");
    assert!(stdout.contains("classical trusted"), "{stdout}");
    assert!(stdout.contains("pqc trusted"), "{stdout}");
    assert!(!stderr.contains("unsigned"), "{stderr}");

    let expected_primary = tebako_signer::hex_lower(
        &tebako_signer::keyid_bytes_from_fingerprint(&dm.primary_fingerprint).unwrap(),
    );
    let (code, doc, raw, _stderr) = fx.json(&["audit", "evidence", "verify", &target, "--json"]);
    assert_eq!(code, 0, "{raw}");
    assert_eq!(at(&doc, &["audit_evidence_schema"]).as_u64(), Some(1));
    assert_eq!(
        keys_of(&doc),
        vec!["audit_evidence_schema", "target", "verified", "verdicts"]
    );
    assert_eq!(at(&doc, &["verified"]).as_u64(), Some(1));
    assert_eq!(
        string_at(&doc, &["target"]).as_deref(),
        Some(target.as_str())
    );
    let verdict = &items(&doc, &["verdicts"])[0];
    assert_eq!(
        keys_of(verdict),
        vec![
            "path",
            "source",
            "sidecar",
            "id",
            "kind",
            "created_at",
            "result",
            "inputs",
            "subject",
            "evidence",
            "checks",
            "signature"
        ]
    );
    assert_eq!(
        string_at(verdict, &["id"]).as_deref(),
        Some("repro-2026-12-28-v2.0.0")
    );
    assert_eq!(
        string_at(verdict, &["kind"]).as_deref(),
        Some("reproducibility")
    );
    assert_eq!(string_at(verdict, &["result"]).as_deref(), Some("pass"));
    assert_eq!(string_at(verdict, &["source"]).as_deref(), Some("local"));
    assert_eq!(string_at(verdict, &["sidecar"]).as_deref(), Some("absent"));
    assert_eq!(
        string_at(verdict, &["inputs", "source_commit"]).as_deref(),
        Some(SOURCE_COMMIT)
    );
    let subjects = items(verdict, &["subject"]);
    assert_eq!(subjects.len(), 3);
    assert_eq!(
        string_at(&subjects[2], &["sha256"]).as_deref(),
        Some(artifact_sha.as_str())
    );
    let evidence = items(verdict, &["evidence"]);
    assert_eq!(evidence.len(), 1);
    assert_eq!(
        string_at(&evidence[0], &["state"]).as_deref(),
        Some("verified")
    );
    assert_eq!(
        string_at(&evidence[0], &["sha256"]).as_deref(),
        Some(evidence_sha.as_str())
    );
    let checks = items(verdict, &["checks"]);
    assert_eq!(
        string_at(&checks[0], &["name"]).as_deref(),
        Some("reproducible-press")
    );
    assert_eq!(
        string_at(&checks[0], &["digest"]).as_deref(),
        Some(CHECK_DIGEST)
    );
    assert_eq!(
        keys_of(at(verdict, &["signature"])),
        vec!["signed", "state", "classical", "pqc"]
    );
    assert_eq!(at(verdict, &["signature", "signed"]), &Value::Bool(true));
    assert_eq!(
        string_at(verdict, &["signature", "state"]).as_deref(),
        Some("signed")
    );
    assert_eq!(
        keys_of(at(verdict, &["signature", "classical"])),
        vec!["asc", "state", "keyid"]
    );
    assert_eq!(
        string_at(verdict, &["signature", "classical", "state"]).as_deref(),
        Some("trusted")
    );
    assert_eq!(
        string_at(verdict, &["signature", "classical", "keyid"]).as_deref(),
        Some(expected_primary.as_str())
    );
    assert_eq!(
        string_at(verdict, &["signature", "pqc", "state"]).as_deref(),
        Some("trusted")
    );
    assert_eq!(
        string_at(verdict, &["signature", "pqc", "keyid"]).as_deref(),
        Some(expected_primary.as_str())
    );

    // Both arms are verified: corrupting the PQC arm fails by name, and a
    // declared-but-missing arm fails by name.
    let bad_pqc = fx.work.join("bad-pqc");
    fs::create_dir_all(&bad_pqc).unwrap();
    fs::write(bad_pqc.join("repro-log.txt"), b"reproduction log\n").unwrap();
    fs::copy(&verdict_path, bad_pqc.join("repro.verdict.json")).unwrap();
    fs::copy(fx.work.join(classical_asc), bad_pqc.join(classical_asc)).unwrap();
    // the pqc signature over DIFFERENT bytes: the key is trusted, the signature is invalid
    let other_bytes = b"a different verdict body";
    let fraud =
        tebako_signer::sign_detached(other_bytes, &dm.secret_key, &dm.pqc_sub_fingerprint).unwrap();
    fs::write(bad_pqc.join(pqc_asc), fraud).unwrap();
    fs::copy(fx.work.join(artifact), bad_pqc.join(artifact)).unwrap();
    let bad_target = bad_pqc.join("repro.verdict.json").display().to_string();
    let (code, stdout, stderr) = fx.run(&["audit", "evidence", "verify", &bad_target]);
    assert_eq!(code, 71, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("signature-invalid"), "{stdout}");
    assert!(stdout.contains("pqc arm"), "{stdout}");

    fs::remove_file(bad_pqc.join(pqc_asc)).unwrap();
    let (code, stdout, stderr) = fx.run(&["audit", "evidence", "verify", &bad_target]);
    assert_eq!(code, 71, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("signature-missing"), "{stdout}");
    assert!(stdout.contains("pqc"), "{stdout}");
}

#[test]
fn tampered_or_missing_evidence_fails_named() {
    let fx = Fixture::new("evidence");
    let key = fx.classical_key();
    let sha = write_evidence(&fx.work, "scan-report.json", b"{\"findings\":0}\n");
    let doc = verdict_doc(
        "scan-2026-12-28",
        "compliance-scan",
        None,
        &[("scan-report.json", &sha)],
        signature_value(true, Some("scan.verdict.json.asc"), None),
    );
    let verdict_path = fx.work.join("scan.verdict.json");
    write_json(&verdict_path, &doc);
    let bytes = fs::read(&verdict_path).unwrap();
    sign_file(
        &key.secret_key,
        &key.fingerprint,
        &bytes,
        &fx.work.join("scan.verdict.json.asc"),
    );
    let target = verdict_path.display().to_string();
    let (code, stdout, stderr) = fx.run(&["audit", "evidence", "verify", &target]);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");

    // tamper the evidence bytes
    fs::write(fx.work.join("scan-report.json"), b"{\"findings\":99}\n").unwrap();
    let (code, stdout, stderr) = fx.run(&["audit", "evidence", "verify", &target]);
    assert_eq!(code, 83, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("evidence-digest-mismatch"), "{stdout}");
    assert!(stdout.contains("scan-report.json"), "{stdout}");

    // remove the evidence file
    fs::remove_file(fx.work.join("scan-report.json")).unwrap();
    let (code, stdout, stderr) = fx.run(&["audit", "evidence", "verify", &target]);
    assert_eq!(code, 83, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("evidence-missing"), "{stdout}");
    assert!(stdout.contains("scan-report.json"), "{stdout}");
}

#[test]
fn unsigned_refusal_claims_without_signatures_untrusted_and_tamper_are_named() {
    let fx = Fixture::new("signatures");
    let sha = write_evidence(&fx.work, "log.txt", b"log\n");

    // signed: true with NO signature arm: fail closed (71)
    let doc = verdict_doc(
        "claims-signed",
        "benchmark",
        None,
        &[("log.txt", &sha)],
        signature_value(true, None, None),
    );
    let path = fx.work.join("claims.verdict.json");
    write_json(&path, &doc);
    let target = path.display().to_string();
    let (code, stdout, stderr) = fx.run(&["audit", "evidence", "verify", &target]);
    assert_eq!(code, 71, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("signature-missing"), "{stdout}");
    assert!(stdout.contains("signed: true"), "{stdout}");

    // signed: false with no arm: accepted (unsigned first-class) with a warning
    let doc = verdict_doc(
        "unsigned-ok",
        "benchmark",
        None,
        &[("log.txt", &sha)],
        signature_value(false, None, None),
    );
    let unsigned_path = fx.work.join("unsigned.verdict.json");
    write_json(&unsigned_path, &doc);
    let unsigned_target = unsigned_path.display().to_string();
    let (code, stdout, stderr) = fx.run(&["audit", "evidence", "verify", &unsigned_target]);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("OK: 1 verdict(s) verified"), "{stdout}");
    assert!(stdout.contains("unsigned"), "{stdout}");
    assert!(stderr.contains("unsigned"), "{stderr}");
    assert!(stderr.contains("TEBAKO_REQUIRE_SIGNED=1"), "{stderr}");

    // TEBAKO_REQUIRE_SIGNED=1 fails closed on the unsigned verdict (71)
    let (code, stdout, stderr) = fx.run_with(
        &["audit", "evidence", "verify", &unsigned_target],
        &[("TEBAKO_REQUIRE_SIGNED", "1")],
    );
    assert_eq!(code, 71, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("unsigned-refused"), "{stdout}");
    assert!(stdout.contains("TEBAKO_REQUIRE_SIGNED=1"), "{stdout}");

    // untrusted signer: the signature is valid, the key is not in the keyring (72)
    let stranger = fx.untrusted_key();
    let doc = verdict_doc(
        "untrusted",
        "jail-conformance",
        None,
        &[("log.txt", &sha)],
        signature_value(true, Some("untrusted.verdict.json.asc"), None),
    );
    let untrusted_path = fx.work.join("untrusted.verdict.json");
    write_json(&untrusted_path, &doc);
    let bytes = fs::read(&untrusted_path).unwrap();
    sign_file(
        &stranger.secret_key,
        &stranger.fingerprint,
        &bytes,
        &fx.work.join("untrusted.verdict.json.asc"),
    );
    let (code, stdout, stderr) = fx.run(&[
        "audit",
        "evidence",
        "verify",
        untrusted_path.to_str().unwrap(),
    ]);
    assert_eq!(code, 72, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("signature-untrusted"), "{stdout}");
    assert!(stdout.contains(&stranger.keyid_hex()), "{stdout}");

    // a valid signature over the verdict is invalidated by tampering the verdict
    let key = fx.classical_key();
    let doc = verdict_doc(
        "tampered-subject",
        "package-path",
        None,
        &[("log.txt", &sha)],
        signature_value(true, Some("tampered.verdict.json.asc"), None),
    );
    let tampered_path = fx.work.join("tampered.verdict.json");
    write_json(&tampered_path, &doc);
    let bytes = fs::read(&tampered_path).unwrap();
    sign_file(
        &key.secret_key,
        &key.fingerprint,
        &bytes,
        &fx.work.join("tampered.verdict.json.asc"),
    );
    let tampered = tebako_json::to_string(&set(doc, "id", jstr("tampered-after-signing")));
    fs::write(&tampered_path, tampered).unwrap();
    let (code, stdout, stderr) = fx.run(&[
        "audit",
        "evidence",
        "verify",
        tampered_path.to_str().unwrap(),
    ]);
    assert_eq!(code, 71, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("signature-invalid"), "{stdout}");

    // an unsigned verdict with a valid signature PRESENT is not unsigned: it verifies
    let doc = verdict_doc(
        "signed-flag-false-but-arm-present",
        "package-path",
        None,
        &[("log.txt", &sha)],
        signature_value(false, Some("present.verdict.json.asc"), None),
    );
    let present_path = fx.work.join("present.verdict.json");
    write_json(&present_path, &doc);
    let bytes = fs::read(&present_path).unwrap();
    sign_file(
        &key.secret_key,
        &key.fingerprint,
        &bytes,
        &fx.work.join("present.verdict.json.asc"),
    );
    let (code, stdout, stderr) = fx.run_with(
        &[
            "audit",
            "evidence",
            "verify",
            present_path.to_str().unwrap(),
        ],
        &[("TEBAKO_REQUIRE_SIGNED", "1")],
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("classical trusted"), "{stdout}");
}

#[test]
fn malformed_verdicts_fail_named_in_the_manifest_class() {
    let fx = Fixture::new("schema");
    let sha = write_evidence(&fx.work, "log.txt", b"log\n");
    let base = verdict_doc(
        "schema-check",
        "reproducibility",
        None,
        &[("log.txt", &sha)],
        signature_value(false, None, None),
    );

    let cases: Vec<(&str, String, &str)> = vec![
        ("malformed.json", "{not json".to_string(), "malformed-json"),
        (
            "version.json",
            tebako_json::to_string(&set(
                base.clone(),
                "schema_version",
                Value::Number("2".to_string()),
            )),
            "schema-version-unsupported",
        ),
        (
            "missing-version.json",
            tebako_json::to_string(&remove(base.clone(), "schema_version")),
            "schema-version-missing",
        ),
        (
            "kind.json",
            tebako_json::to_string(&set(base.clone(), "kind", jstr("guess"))),
            "kind-unknown",
        ),
        (
            "missing-field.json",
            tebako_json::to_string(&set(
                base.clone(),
                "inputs",
                remove(at(&base, &["inputs"]).clone(), "runner"),
            )),
            "inputs.runner",
        ),
        (
            "inconsistent.json",
            tebako_json::to_string(&set(
                base.clone(),
                "result",
                obj(vec![
                    ("status", jstr("pass")),
                    (
                        "checks",
                        Value::Array(vec![obj(vec![
                            ("name", jstr("c")),
                            ("status", jstr("fail")),
                            ("detail", jstr("failed")),
                        ])]),
                    ),
                ]),
            )),
            "result-inconsistent",
        ),
        (
            "bad-tag.json",
            tebako_json::to_string(&set(
                base.clone(),
                "subject",
                Value::Array(vec![obj(vec![
                    ("kind", jstr("tag")),
                    ("ref", jstr("v2.0.0")),
                ])]),
            )),
            "subject[0].commit",
        ),
        (
            "unsafe-evidence.json",
            tebako_json::to_string(&set(
                base.clone(),
                "evidence",
                Value::Array(vec![obj(vec![
                    ("name", jstr("../escape.txt")),
                    ("sha256", jstr(&sha)),
                ])]),
            )),
            "evidence-path-unsafe",
        ),
    ];

    for (name, text, needle) in cases {
        let path = fx.work.join(name);
        fs::write(&path, text).unwrap();
        let (code, stdout, stderr) =
            fx.run(&["audit", "evidence", "verify", path.to_str().unwrap()]);
        assert_eq!(code, 65, "{name}: stdout: {stdout}\nstderr: {stderr}");
        assert!(stdout.contains(needle), "{name}: {stdout}");
    }
}

#[test]
fn subject_consistency_and_directory_mode() {
    let fx = Fixture::new("dir");
    let key = fx.classical_key();
    let evidence_sha = write_evidence(&fx.work, "log.txt", b"log\n");
    let artifact = "artifact.tfs";
    let artifact_sha = write_evidence(&fx.work, artifact, b"artifact bytes");
    let doc = verdict_doc(
        "dir-a",
        "package-path",
        Some((artifact, &artifact_sha)),
        &[("log.txt", &evidence_sha)],
        signature_value(true, Some("a.verdict.json.asc"), None),
    );
    let a_path = fx.work.join("a.verdict.json");
    write_json(&a_path, &doc);
    let bytes = fs::read(&a_path).unwrap();
    sign_file(
        &key.secret_key,
        &key.fingerprint,
        &bytes,
        &fx.work.join("a.verdict.json.asc"),
    );

    // matching subject file beside the verdict verifies
    let (code, stdout, stderr) = fx.run(&["audit", "evidence", "verify", a_path.to_str().unwrap()]);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");

    // a tampered subject artifact file fails named
    fs::write(fx.work.join(artifact), b"tampered artifact bytes").unwrap();
    let (code, stdout, stderr) = fx.run(&["audit", "evidence", "verify", a_path.to_str().unwrap()]);
    assert_eq!(code, 83, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("subject-digest-mismatch"), "{stdout}");
    fs::write(fx.work.join(artifact), b"artifact bytes").unwrap();

    // the same name in subject and evidence with two digests is inconsistent
    let evidence_dir = fx.work.join("inconsistent");
    fs::create_dir_all(&evidence_dir).unwrap();
    fs::write(evidence_dir.join(artifact), b"artifact bytes").unwrap();
    let other_sha = "f".repeat(64);
    let doc = verdict_doc(
        "dir-b",
        "package-path",
        Some((artifact, &other_sha)),
        &[(artifact, &artifact_sha)],
        signature_value(false, None, None),
    );
    let conflict_path = evidence_dir.join("conflict.verdict.json");
    write_json(&conflict_path, &doc);
    let (code, stdout, stderr) = fx.run(&[
        "audit",
        "evidence",
        "verify",
        conflict_path.to_str().unwrap(),
    ]);
    assert_eq!(code, 83, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("subject-evidence-mismatch"), "{stdout}");

    // directory mode verifies every *.verdict.json (and verdict.json), sorted
    let dir = fx.dir.join("verdicts");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("log.txt"), b"log\n").unwrap();
    let doc_b = verdict_doc(
        "dir-c",
        "benchmark",
        None,
        &[("log.txt", &evidence_sha)],
        signature_value(false, None, None),
    );
    write_json(&dir.join("b.verdict.json"), &doc_b);
    write_json(
        &dir.join("a.verdict.json"),
        &set(doc_b, "id", jstr("dir-a")),
    );
    let (code, doc, stdout, stderr) = fx.json(&[
        "audit",
        "evidence",
        "verify",
        dir.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(at(&doc, &["verified"]).as_u64(), Some(2));
    let Value::Array(verdicts) = at(&doc, &["verdicts"]) else {
        panic!("verdicts is not an array")
    };
    assert_eq!(string_at(&verdicts[0], &["id"]).as_deref(), Some("dir-a"));
    assert_eq!(string_at(&verdicts[1], &["id"]).as_deref(), Some("dir-c"));

    // an empty directory is a named no-verdicts error, a missing path a named not-found
    let empty = fx.dir.join("empty");
    fs::create_dir_all(&empty).unwrap();
    let (code, stdout, _stderr) = fx.run(&["audit", "evidence", "verify", empty.to_str().unwrap()]);
    assert_eq!(code, 74, "{stdout}");
    assert!(stdout.contains("no-verdicts"), "{stdout}");
    let (code, stdout, _stderr) = fx.run(&[
        "audit",
        "evidence",
        "verify",
        fx.dir.join("absent.json").to_str().unwrap(),
    ]);
    assert_eq!(code, 74, "{stdout}");
    assert!(stdout.contains("not-found"), "{stdout}");

    // a local .sha256 sidecar, when present, is verified
    let sidecar_dir = fx.dir.join("sidecar");
    fs::create_dir_all(&sidecar_dir).unwrap();
    fs::write(sidecar_dir.join("log.txt"), b"log\n").unwrap();
    let doc = verdict_doc(
        "sidecar-ok",
        "benchmark",
        None,
        &[("log.txt", &evidence_sha)],
        signature_value(false, None, None),
    );
    let sidecar_path = sidecar_dir.join("v.verdict.json");
    write_json(&sidecar_path, &doc);
    let bytes = fs::read(&sidecar_path).unwrap();
    fs::write(
        sidecar_dir.join("v.verdict.json.sha256"),
        format!("{}  v.verdict.json\n", tebako_resolve::sha256_hex(&bytes)),
    )
    .unwrap();
    let (code, doc, stdout, stderr) = fx.json(&[
        "audit",
        "evidence",
        "verify",
        sidecar_path.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert_eq!(
        string_at(&doc, &["verdicts"]),
        None,
        "verdicts is an array, not a string"
    );
    let verdicts = items(&doc, &["verdicts"]);
    assert_eq!(
        string_at(&verdicts[0], &["sidecar"]).as_deref(),
        Some("verified")
    );
    // a mismatching sidecar fails named
    fs::write(
        sidecar_dir.join("v.verdict.json.sha256"),
        format!("{}  v.verdict.json\n", "0".repeat(64)),
    )
    .unwrap();
    let (code, stdout, _stderr) = fx.run(&[
        "audit",
        "evidence",
        "verify",
        sidecar_path.to_str().unwrap(),
    ]);
    assert_eq!(code, 83, "{stdout}");
    assert!(stdout.contains("sidecar-mismatch"), "{stdout}");
}

#[test]
fn release_reference_fetches_the_verdict_and_sidecar_from_a_file_mirror_offline() {
    let fx = Fixture::new("release");
    let key = fx.classical_key();
    let release_dir = fx.dir.join("mirror").join("v2.0.0");
    fs::create_dir_all(&release_dir).unwrap();
    let log_sha = write_evidence(&release_dir, "repro-log.txt", b"mirror reproduction log\n");
    let asset = "repro.verdict.json";
    let doc = verdict_doc(
        "repro-release",
        "reproducibility",
        None,
        &[("repro-log.txt", &log_sha)],
        signature_value(true, Some("repro.verdict.json.asc"), None),
    );
    let asset_path = release_dir.join(asset);
    write_json(&asset_path, &doc);
    let bytes = fs::read(&asset_path).unwrap();
    let digest = tebako_resolve::sha256_hex(&bytes);
    fs::write(
        release_dir.join(format!("{asset}.sha256")),
        format!("{digest}  {asset}\n"),
    )
    .unwrap();
    sign_file(
        &key.secret_key,
        &key.fingerprint,
        &bytes,
        &release_dir.join(format!("{asset}.asc")),
    );

    // An unreachable proxy proves the fetch path stays offline: the service
    // reference is redirected to the file:// mirror, so no HTTP is attempted.
    let mirror = tebako_http::file_url(&fx.dir.join("mirror"));
    let (code, out_doc, stdout, stderr) = {
        let (code, stdout, stderr) = fx.run_with(
            &[
                "audit",
                "evidence",
                "verify",
                &format!("{RELEASE_REF}#{asset}"),
                "--json",
            ],
            &[
                ("TEBAKO_EVIDENCE_MIRROR", &mirror),
                ("HTTPS_PROXY", "http://127.0.0.1:9"),
                ("HTTP_PROXY", "http://127.0.0.1:9"),
            ],
        );
        let out_doc = tebako_json::parse(stdout.trim())
            .unwrap_or_else(|e| panic!("bad JSON ({e}): {stdout}\nstderr: {stderr}"));
        (code, out_doc, stdout, stderr)
    };
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    let verdicts = items(&out_doc, &["verdicts"]);
    assert_eq!(
        string_at(&verdicts[0], &["source"]).as_deref(),
        Some("release")
    );
    assert_eq!(
        string_at(&verdicts[0], &["sidecar"]).as_deref(),
        Some("verified")
    );
    assert_eq!(
        string_at(&verdicts[0], &["id"]).as_deref(),
        Some("repro-release")
    );

    // the same asset through a direct file:// URL needs no mirror override
    let (code, stdout, stderr) = fx.run(&[
        "audit",
        "evidence",
        "verify",
        &tebako_http::file_url(&asset_path),
    ]);
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("OK: 1 verdict(s) verified"), "{stdout}");

    // a release reference without a #artifact selector is a named usage error
    let (code, stdout, _stderr) = fx.run_with(
        &["audit", "evidence", "verify", RELEASE_REF],
        &[("TEBAKO_EVIDENCE_MIRROR", &mirror)],
    );
    assert_eq!(code, 64, "{stdout}");
    assert!(stdout.contains("release-ref-needs-artifact"), "{stdout}");

    // tampered verdict asset: the per-asset sidecar catches it
    let tampered = tebako_json::to_string(&set(doc.clone(), "id", jstr("swapped")));
    fs::write(&asset_path, tampered).unwrap();
    let (code, stdout, stderr) = fx.run_with(
        &[
            "audit",
            "evidence",
            "verify",
            &format!("{RELEASE_REF}#{asset}"),
        ],
        &[("TEBAKO_EVIDENCE_MIRROR", &mirror)],
    );
    assert_eq!(code, 83, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("sidecar-mismatch"), "{stdout}");

    // a missing sidecar is a named finding, never a monolith fallback
    fs::write(&asset_path, &bytes).unwrap();
    fs::remove_file(release_dir.join(format!("{asset}.sha256"))).unwrap();
    let (code, stdout, stderr) = fx.run_with(
        &[
            "audit",
            "evidence",
            "verify",
            &format!("{RELEASE_REF}#{asset}"),
        ],
        &[("TEBAKO_EVIDENCE_MIRROR", &mirror)],
    );
    assert_eq!(code, 83, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("sidecar-missing"), "{stdout}");

    // a local verdict verification needs no network either
    fs::write(&asset_path, &bytes).unwrap();
    let (code, stdout, stderr) = fx.run_with(
        &["audit", "evidence", "verify", asset_path.to_str().unwrap()],
        &[
            ("HTTPS_PROXY", "http://127.0.0.1:9"),
            ("HTTP_PROXY", "http://127.0.0.1:9"),
        ],
    );
    assert_eq!(code, 0, "stdout: {stdout}\nstderr: {stderr}");
    assert!(stdout.contains("OK: 1 verdict(s) verified"), "{stdout}");
}

#[test]
fn schema_card_matches_the_decoder() {
    let card_text = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/spec/schemas/verdict.yaml"
    ));
    let card: serde_norway::Value = serde_norway::from_str(card_text).expect("card parses");
    assert_eq!(card.get("schema").and_then(|v| v.as_str()), Some("verdict"));
    assert_eq!(card.get("schema_version").and_then(|v| v.as_u64()), Some(1));
    // MINOR 1: the additive reproducibility block (spec 52 §2).
    assert_eq!(card.get("schema_minor").and_then(|v| v.as_u64()), Some(1));
    assert_eq!(
        card.get("status").and_then(|v| v.as_str()),
        Some("normative")
    );
    assert_eq!(
        card.get("spec").and_then(|v| v.as_str()),
        Some("docs/spec/47-evidence-verdicts.md")
    );
    let record = card.get("record").expect("record block");
    let fields = record
        .get("fields")
        .and_then(|f| f.as_mapping())
        .expect("record.fields mapping");
    let field_keys: Vec<&str> = fields.keys().filter_map(|k| k.as_str()).collect();
    for required in [
        "schema_version",
        "kind",
        "id",
        "created_at",
        "subject",
        "inputs",
        "result",
        "evidence",
        "signature",
    ] {
        assert!(
            field_keys.contains(&required),
            "record.fields missing {required}: {field_keys:?}"
        );
    }
    let kinds: Vec<String> = record
        .get("fields")
        .and_then(|f| f.get("kind"))
        .and_then(|k| k.get("values"))
        .and_then(|v| v.as_sequence())
        .expect("kind.values")
        .iter()
        .map(|v| v.as_str().expect("kind string").to_string())
        .collect();
    assert_eq!(
        kinds,
        tebako_cli::evidence::VERDICT_KINDS
            .iter()
            .map(|k| k.to_string())
            .collect::<Vec<_>>()
    );
    assert_eq!(tebako_cli::evidence::DOCUMENT_KEY, "audit_evidence_schema");
    let errors = card
        .get("cli")
        .and_then(|c| c.get("errors"))
        .and_then(|e| e.as_sequence())
        .expect("cli.errors");
    let codes: Vec<u64> = errors
        .iter()
        .filter_map(|e| e.get("code").and_then(|c| c.as_u64()))
        .collect();
    for code in [64, 65, 71, 72, 74, 83] {
        assert!(
            codes.contains(&code),
            "cli.errors missing {code}: {codes:?}"
        );
    }
}
