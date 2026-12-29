//! The arc-04 close-out acceptance (tebako#1379):
//! ONE automated leg that records a real payload run with pins
//! (`--seed`, `--pin-time`, `--hermetic`), replays it from its journal
//! alone proving byte-for-byte output equality (SHA-256 + byte count +
//! exit code), and then anchors the recorded journal and proves a
//! tampered journal segment fails `tebako audit --verify --anchor` with
//! the named `altered` finding (spec 44 §6, spec 40 §4.5).
//!
//! The recording, replay and anchor surfaces each have their own suites
//! (`replay.rs`, `audit_anchor.rs`); this test is the end-to-end chain
//! the acceptance names, run by `cargo test --workspace` in CI.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn workdir(tag: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "tebako-replay-anchor-{tag}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const FIXTURE: &str = "#!/bin/sh\n\
set -eu\n\
input=\"$1\"\n\
arg=\"$2\"\n\
line=\"\"\n\
IFS= read -r line < \"$input\" || true\n\
printf 'argv=%s\\n' \"$arg\"\n\
printf 'input=%s\\n' \"$line\"\n\
printf 'seed=%s\\n' \"${TEBAKO_SEED-unset}\"\n\
printf 'epoch=%s\\n' \"${SOURCE_DATE_EPOCH-unset}\"\n\
printf 'to-stderr\\n' >&2\n\
exit 0\n";

fn script_pkg(dir: &Path, name: &str, body: &str) -> PathBuf {
    let pkg = dir.join(name);
    std::fs::write(&pkg, body).unwrap();
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&pkg, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    pkg
}

struct Run {
    rc: i32,
    stdout: String,
    stderr: String,
}

/// The controlled host environment: identical HOME/TMPDIR/PATH for every
/// invocation, a per-test TEBAKO_HOME, and optional extra env pairs.
fn tebako_in(
    home: &Path,
    user_home: &Path,
    tmp: &Path,
    cwd: &Path,
    args: &[&str],
    extra: &[(&str, &str)],
) -> Run {
    let mut cmd = Command::new(tebako_bin());
    cmd.args(args)
        .env_clear()
        .env("HOME", user_home)
        .env("TMPDIR", tmp)
        .env(
            "PATH",
            std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_string()),
        )
        .env("TEBAKO_HOME", home)
        .current_dir(cwd);
    for (key, value) in extra {
        cmd.env(key, value);
    }
    let out = cmd.output().unwrap();
    Run {
        rc: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn sha256(bytes: &[u8]) -> String {
    tebako_resolve::sha256_hex(bytes)
}

fn copy_journal(from_home: &Path, to_home: &Path) {
    std::fs::create_dir_all(to_home).unwrap();
    std::fs::copy(from_home.join("journal.log"), to_home.join("journal.log")).unwrap();
}

fn get<'a>(value: &'a tebako_json::Value, path: &[&str]) -> Option<&'a tebako_json::Value> {
    let mut cur = value;
    for key in path {
        cur = cur.find(key)?;
    }
    Some(cur)
}

fn string_at(value: &tebako_json::Value, path: &[&str]) -> Option<String> {
    get(value, path).and_then(|v| v.as_string())
}

fn u64_at(value: &tebako_json::Value, path: &[&str]) -> Option<u64> {
    get(value, path).and_then(|v| v.as_u64())
}

#[test]
fn recorded_run_replays_byte_identical_and_a_tampered_segment_fails_the_anchor_check() {
    let dir = workdir("closeout");
    let work = dir.join("work");
    let record_home = dir.join("record-home");
    let clean_home = dir.join("clean-home");
    let user_home = dir.join("user-home");
    let tmp = dir.join("tmp");
    for d in [&work, &user_home, &tmp] {
        std::fs::create_dir_all(d).unwrap();
    }
    let pkg = script_pkg(&work, "fixture-pkg", FIXTURE);
    let input = work.join("in.txt");
    std::fs::write(&input, "fixture-line\n").unwrap();

    // 1. Record a real payload run with every pin declared.
    let rec = tebako_in(
        &record_home,
        &user_home,
        &tmp,
        &work,
        &[
            "run",
            pkg.to_str().unwrap(),
            "--record",
            "run-closeout",
            "--hermetic",
            "--pin-time",
            "1767225600",
            "--seed",
            "TEBAKO_SEED=fixture-seed",
            "--input",
            input.to_str().unwrap(),
            "--",
            input.to_str().unwrap(),
            "alpha",
        ],
        &[],
    );
    assert_eq!(rec.rc, 0, "stdout: {} stderr: {}", rec.stdout, rec.stderr);
    assert!(rec.stdout.contains("argv=alpha"), "{}", rec.stdout);
    assert!(rec.stdout.contains("seed=fixture-seed"), "{}", rec.stdout);
    assert!(rec.stdout.contains("epoch=1767225600"), "{}", rec.stdout);

    // The payload's own bytes: 5 stdout lines and one stderr line.
    let payload_stdout = "argv=alpha\n\
        input=fixture-line\n\
        seed=fixture-seed\n\
        epoch=1767225600\n";
    let payload_stderr = "to-stderr\n";

    // 2. Clean host: ONLY the journal is copied into a fresh TEBAKO_HOME.
    copy_journal(&record_home, &clean_home);
    let rep = tebako_in(
        &clean_home,
        &user_home,
        &tmp,
        &work,
        &["replay", "run-closeout", "--json"],
        &[],
    );
    assert_eq!(rep.rc, 0, "stdout: {} stderr: {}", rep.stdout, rep.stderr);
    let doc = tebako_json::parse(rep.stdout.trim()).unwrap();
    assert_eq!(
        string_at(&doc, &["run_id"]).as_deref(),
        Some("run-closeout")
    );
    assert_eq!(string_at(&doc, &["verdict"]).as_deref(), Some("replayed"));

    // Byte-for-byte output equality: SHA-256 AND byte count for both
    // streams, and the exit code, with an empty diff and no findings.
    let stdout_doc = get(&doc, &["outputs"])
        .and_then(|v| match v {
            tebako_json::Value::Array(items) => items.first().cloned(),
            _ => None,
        })
        .expect("outputs[0]");
    assert_eq!(
        string_at(&stdout_doc, &["stream"]).as_deref(),
        Some("stdout")
    );
    assert_eq!(
        string_at(&stdout_doc, &["expected_sha256"]),
        Some(sha256(payload_stdout.as_bytes()))
    );
    assert_eq!(
        string_at(&stdout_doc, &["actual_sha256"]),
        Some(sha256(payload_stdout.as_bytes()))
    );
    assert_eq!(
        u64_at(&stdout_doc, &["expected_size"]),
        Some(payload_stdout.len() as u64)
    );
    assert_eq!(
        u64_at(&stdout_doc, &["actual_size"]),
        Some(payload_stdout.len() as u64)
    );
    let stderr_doc = get(&doc, &["outputs"])
        .and_then(|v| match v {
            tebako_json::Value::Array(items) => items.get(1).cloned(),
            _ => None,
        })
        .expect("outputs[1]");
    assert_eq!(
        string_at(&stderr_doc, &["stream"]).as_deref(),
        Some("stderr")
    );
    assert_eq!(
        string_at(&stderr_doc, &["expected_sha256"]),
        Some(sha256(payload_stderr.as_bytes()))
    );
    assert_eq!(
        string_at(&stderr_doc, &["actual_sha256"]),
        Some(sha256(payload_stderr.as_bytes()))
    );
    assert_eq!(
        u64_at(&stderr_doc, &["expected_size"]),
        Some(payload_stderr.len() as u64)
    );
    assert_eq!(
        u64_at(&stderr_doc, &["actual_size"]),
        Some(payload_stderr.len() as u64)
    );
    assert_eq!(
        get(&stderr_doc, &["match"]),
        Some(&tebako_json::Value::Bool(true))
    );
    assert_eq!(
        get(&stdout_doc, &["match"]),
        Some(&tebako_json::Value::Bool(true))
    );
    assert_eq!(u64_at(&doc, &["exit_code", "expected"]), Some(0));
    assert_eq!(u64_at(&doc, &["exit_code", "actual"]), Some(0));
    assert_eq!(
        get(&doc, &["exit_code", "match"]),
        Some(&tebako_json::Value::Bool(true))
    );
    assert_eq!(
        get(&doc, &["diff"]),
        Some(&tebako_json::Value::Array(Vec::new()))
    );
    assert_eq!(
        get(&doc, &["findings"]),
        Some(&tebako_json::Value::Array(Vec::new()))
    );

    // 3. Anchor the recorded journal (the checkpoint covers the recorded
    // run's replay records) as an unsigned seal (TEBAKO_SIGN=0).
    let journal = record_home.join("journal.log");
    let journal_s = journal.to_str().unwrap();
    let anchor = dir.join("anchor.log");
    let anchor_s = anchor.to_str().unwrap();
    let seal = tebako_in(
        &record_home,
        &user_home,
        &tmp,
        &work,
        &["audit", "--seal", "--anchor", anchor_s, "--json"],
        &[("TEBAKO_JAIL_JOURNAL", journal_s), ("TEBAKO_SIGN", "0")],
    );
    assert_eq!(
        seal.rc, 0,
        "stdout: {} stderr: {}",
        seal.stdout, seal.stderr
    );
    let seal_doc = tebako_json::parse(seal.stdout.trim()).unwrap();
    let anchored_lines = u64_at(&seal_doc, &["seal", "lines"]).expect("seal.lines");
    assert!(anchored_lines >= 4, "{anchored_lines}");
    assert_eq!(
        u64_at(&seal_doc, &["anchor", "lines"]),
        Some(anchored_lines)
    );
    assert_eq!(u64_at(&seal_doc, &["anchor", "seq"]), Some(0));

    // The anchor alone verifies the journal — the local seal file is not
    // consulted (removed here, as an auditor on another host would not
    // have it).
    let seal_file = record_home.join("journal.log.seal");
    if seal_file.is_file() {
        std::fs::remove_file(&seal_file).unwrap();
    }
    let verify = tebako_in(
        &record_home,
        &user_home,
        &tmp,
        &work,
        &["audit", "--verify", "--anchor", anchor_s, "--json"],
        &[("TEBAKO_JAIL_JOURNAL", journal_s), ("TEBAKO_SIGN", "0")],
    );
    assert_eq!(
        verify.rc, 0,
        "stdout: {} stderr: {}",
        verify.stdout, verify.stderr
    );
    let verify_doc = tebako_json::parse(verify.stdout.trim()).unwrap();
    assert_eq!(
        string_at(&verify_doc, &["verify", "outcome"]).as_deref(),
        Some("sealed")
    );
    assert_eq!(
        get(&verify_doc, &["verify", "finding"]),
        Some(&tebako_json::Value::Null)
    );

    // 4. Tamper one recorded journal segment: the stdout digest of the
    // recorded replay output is an altered segment the anchor covers.
    let original = std::fs::read_to_string(&journal).unwrap();
    let tampered = original.replacen(
        &format!(
            "stream=stdout sha256={} size={}",
            sha256(payload_stdout.as_bytes()),
            payload_stdout.len()
        ),
        &format!(
            "stream=stdout sha256={} size={}",
            "0".repeat(64),
            payload_stdout.len()
        ),
        1,
    );
    assert_ne!(
        tampered, original,
        "the recorded stdout digest was not found in the journal"
    );
    std::fs::write(&journal, &tampered).unwrap();

    let verify = tebako_in(
        &record_home,
        &user_home,
        &tmp,
        &work,
        &["audit", "--verify", "--anchor", anchor_s, "--json"],
        &[("TEBAKO_JAIL_JOURNAL", journal_s), ("TEBAKO_SIGN", "0")],
    );
    assert_eq!(
        verify.rc, 80,
        "stdout: {} stderr: {}",
        verify.stdout, verify.stderr
    );
    let json_text = verify
        .stdout
        .split("Tebako script failed:")
        .next()
        .unwrap_or_default()
        .trim();
    let verify_doc = tebako_json::parse(json_text).unwrap();
    assert_eq!(
        string_at(&verify_doc, &["verify", "outcome"]).as_deref(),
        Some("tampered")
    );
    assert_eq!(
        string_at(&verify_doc, &["verify", "finding"]).as_deref(),
        Some("altered")
    );
    assert_eq!(
        string_at(&verify_doc, &["verify", "anchor", "finding"]).as_deref(),
        Some("altered")
    );
    let detail = string_at(&verify_doc, &["verify", "detail"]).unwrap();
    assert!(detail.contains("altered"), "{detail}");
    // The anchor log itself is internally consistent (sound) — the
    // finding is the journal's divergence from the anchored checkpoint.
    assert_eq!(
        get(&verify_doc, &["verify", "anchor", "sound"]),
        Some(&tebako_json::Value::Bool(true))
    );
}
