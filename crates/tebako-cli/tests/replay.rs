//! `tebako run --record` / `tebako replay` e2e (spec 44 — deterministic
//! replay from the journal). The fixture package is a `#!/bin/sh` script
//! (the kernel execs it; no compiler, unix only), exactly like tests/run.rs.
//!
//! The clean-host proof: the recording's journal is copied ALONE into a
//! fresh `TEBAKO_HOME`, and replay re-executes the recorded run from that
//! ledger alone to byte-identical stdout/stderr/exit digests.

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
        "tebako-replay-e2e-{tag}-{}-{}",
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
ambient=none\n\
if [ -f ambient.txt ]; then\n\
  IFS= read -r ambient < ambient.txt || true\n\
fi\n\
printf 'argv=%s\\n' \"$arg\"\n\
printf 'input=%s\\n' \"$line\"\n\
printf 'seed=%s\\n' \"${TEBAKO_SEED-unset}\"\n\
printf 'epoch=%s\\n' \"${SOURCE_DATE_EPOCH-unset}\"\n\
printf 'ambient=%s\\n' \"$ambient\"\n\
printf 'to-stderr\\n' >&2\n\
exit 0\n";

const NET_EMITTER: &str = "#!/bin/sh\n\
printf '0 event=jail-allow peer=203.0.113.10:443 op=connect source=record\\n' >> \"$TEBAKO_JAIL_JOURNAL\"\n\
printf 'network-observed\\n'\n\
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

/// The controlled host environment: identical HOME/TMPDIR/PATH for the
/// record and replay invocations, a per-test TEBAKO_HOME.
fn tebako_in(home: &Path, user_home: &Path, tmp: &Path, cwd: &Path, args: &[&str]) -> Run {
    let out = Command::new(tebako_bin())
        .args(args)
        .env_clear()
        .env("HOME", user_home)
        .env("TMPDIR", tmp)
        .env(
            "PATH",
            std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_string()),
        )
        .env("TEBAKO_HOME", home)
        .current_dir(cwd)
        .output()
        .unwrap();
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

fn string_field(doc: &tebako_json::Value, key: &str) -> String {
    doc.find(key)
        .and_then(tebako_json::Value::as_string)
        .unwrap_or_else(|| panic!("missing string field {key}: {doc:?}"))
}

#[test]
fn a_recorded_deterministic_run_replays_byte_identical_from_its_journal_alone() {
    let dir = workdir("deterministic");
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

    let rec = tebako_in(
        &record_home,
        &user_home,
        &tmp,
        &work,
        &[
            "run",
            pkg.to_str().unwrap(),
            "--record",
            "run-det",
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
    );
    assert_eq!(rec.rc, 0, "stdout: {} stderr: {}", rec.stdout, rec.stderr);
    assert!(rec.stdout.contains("argv=alpha"), "{}", rec.stdout);
    assert!(rec.stdout.contains("input=fixture-line"), "{}", rec.stdout);
    assert!(rec.stdout.contains("seed=fixture-seed"), "{}", rec.stdout);
    assert!(rec.stdout.contains("epoch=1767225600"), "{}", rec.stdout);
    assert!(rec.stdout.contains("ambient=none"), "{}", rec.stdout);
    assert!(rec.stderr.contains("to-stderr"), "{}", rec.stderr);
    assert!(
        rec.stderr.contains("recorded run 'run-det'"),
        "{}",
        rec.stderr
    );

    let journal = std::fs::read_to_string(record_home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=replay-run run=run-det"),
        "{journal}"
    );
    assert!(
        journal.contains("event=replay-output run=run-det stream=stdout"),
        "{journal}"
    );

    // Clean host: ONLY the journal is copied into a fresh TEBAKO_HOME.
    copy_journal(&record_home, &clean_home);

    let rep = tebako_in(
        &clean_home,
        &user_home,
        &tmp,
        &work,
        &["replay", "run-det", "--json"],
    );
    assert_eq!(rep.rc, 0, "stdout: {} stderr: {}", rep.stdout, rep.stderr);
    let doc = tebako_json::parse(rep.stdout.trim()).unwrap();
    assert_eq!(doc.find("replay_report_schema").unwrap().as_u64(), Some(1));
    assert_eq!(string_field(&doc, "run_id"), "run-det");
    assert_eq!(string_field(&doc, "verdict"), "replayed");
    // The report names the read-set (artifact + input), the seeds, and the
    // time-source class used.
    let read_set = match doc.find("read_set").unwrap() {
        tebako_json::Value::Array(items) => items.clone(),
        other => panic!("read_set is not an array: {other:?}"),
    };
    assert_eq!(read_set.len(), 2, "{read_set:?}");
    assert_eq!(
        read_set[0]
            .find("kind")
            .and_then(tebako_json::Value::as_string),
        Some("artifact".to_string())
    );
    assert_eq!(
        read_set[1]
            .find("kind")
            .and_then(tebako_json::Value::as_string),
        Some("input".to_string())
    );
    assert_eq!(
        read_set[1]
            .find("sha256")
            .and_then(tebako_json::Value::as_string),
        Some(sha256(b"fixture-line\n"))
    );
    let seeds = match doc.find("seeds").unwrap() {
        tebako_json::Value::Array(items) => items.clone(),
        other => panic!("seeds is not an array: {other:?}"),
    };
    assert_eq!(seeds.len(), 1);
    assert_eq!(
        seeds[0].find("key").and_then(tebako_json::Value::as_string),
        Some("TEBAKO_SEED".to_string())
    );
    assert_eq!(
        seeds[0]
            .find("value")
            .and_then(tebako_json::Value::as_string),
        Some("fixture-seed".to_string())
    );
    let time_source = doc.find("time_source").unwrap();
    assert_eq!(
        time_source
            .find("class")
            .and_then(tebako_json::Value::as_string),
        Some("frozen".to_string())
    );
    assert_eq!(
        time_source
            .find("epoch")
            .and_then(tebako_json::Value::as_u64),
        Some(1_767_225_600)
    );
    let sources = match doc.find("sources").unwrap() {
        tebako_json::Value::Array(items) => items.clone(),
        other => panic!("sources is not an array: {other:?}"),
    };
    let pairs: Vec<(String, bool)> = sources
        .iter()
        .map(|s| {
            (
                s.find("class")
                    .and_then(tebako_json::Value::as_string)
                    .unwrap(),
                match s.find("pinned").unwrap() {
                    tebako_json::Value::Bool(b) => *b,
                    other => panic!("pinned not bool: {other:?}"),
                },
            )
        })
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("frozen".to_string(), true),
            ("seeded".to_string(), true),
            ("none".to_string(), true),
        ]
    );
    // Outputs are byte-identical: the report's stdout/stderr digests are
    // the fixture payload's own bytes (the CLI banner and the recorder's
    // stderr note are the `tebako run` surface, never the payload's stream).
    let payload_stdout = "argv=alpha\n\
        input=fixture-line\n\
        seed=fixture-seed\n\
        epoch=1767225600\n\
        ambient=none\n";
    let outputs = match doc.find("outputs").unwrap() {
        tebako_json::Value::Array(items) => items.clone(),
        other => panic!("outputs is not an array: {other:?}"),
    };
    assert_eq!(outputs.len(), 2);
    let stdout_doc = &outputs[0];
    assert_eq!(
        stdout_doc
            .find("stream")
            .and_then(tebako_json::Value::as_string),
        Some("stdout".to_string())
    );
    assert_eq!(
        stdout_doc
            .find("expected_sha256")
            .and_then(tebako_json::Value::as_string),
        Some(sha256(payload_stdout.as_bytes()))
    );
    assert_eq!(
        stdout_doc
            .find("actual_sha256")
            .and_then(tebako_json::Value::as_string),
        Some(sha256(payload_stdout.as_bytes()))
    );
    assert_eq!(
        stdout_doc.find("match"),
        Some(&tebako_json::Value::Bool(true))
    );
    let stderr_doc = &outputs[1];
    assert_eq!(
        stderr_doc
            .find("stream")
            .and_then(tebako_json::Value::as_string),
        Some("stderr".to_string())
    );
    assert_eq!(
        stderr_doc
            .find("expected_sha256")
            .and_then(tebako_json::Value::as_string),
        Some(sha256(b"to-stderr\n"))
    );
    assert_eq!(
        stderr_doc
            .find("actual_sha256")
            .and_then(tebako_json::Value::as_string),
        stderr_doc
            .find("expected_sha256")
            .and_then(tebako_json::Value::as_string)
    );
    assert_eq!(
        stderr_doc.find("match"),
        Some(&tebako_json::Value::Bool(true))
    );
    let exit = doc.find("exit_code").unwrap();
    assert_eq!(
        exit.find("expected").and_then(tebako_json::Value::as_u64),
        Some(0)
    );
    assert_eq!(
        exit.find("actual").and_then(tebako_json::Value::as_u64),
        Some(0)
    );
    assert_eq!(exit.find("match"), Some(&tebako_json::Value::Bool(true)));
    assert_eq!(
        doc.find("diff"),
        Some(&tebako_json::Value::Array(Vec::new()))
    );
    assert_eq!(
        doc.find("findings"),
        Some(&tebako_json::Value::Array(Vec::new()))
    );

    // A clean host stayed clean: replay is read-only, no store stamp or
    // network config written alongside the copied journal.
    assert!(
        !clean_home.join("config.yaml").exists(),
        "replay must not seed config.yaml on a clean host"
    );
    assert!(!clean_home.join("layout-version").exists());

    // The human rendering names the same facts.
    let human = tebako_in(&clean_home, &user_home, &tmp, &work, &["replay", "run-det"]);
    assert_eq!(
        human.rc, 0,
        "stdout: {} stderr: {}",
        human.stdout, human.stderr
    );
    assert!(
        human.stdout.contains("replay run-det: replayed"),
        "{}",
        human.stdout
    );
    assert!(human.stdout.contains("read-set (2):"), "{}", human.stdout);
    assert!(
        human.stdout.contains("seeds (1): TEBAKO_SEED=fixture-seed"),
        "{}",
        human.stdout
    );
    assert!(
        human
            .stdout
            .contains("time-source: class=frozen epoch=1767225600"),
        "{}",
        human.stdout
    );
}

#[test]
fn an_unpinned_time_source_is_refused_with_a_named_finding() {
    let dir = workdir("stochastic-time");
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

    // entropy and network are declared, time is left at its wall default.
    let rec = tebako_in(
        &record_home,
        &user_home,
        &tmp,
        &work,
        &[
            "run",
            pkg.to_str().unwrap(),
            "--record",
            "run-wall",
            "--entropy-free",
            "--network-free",
            "--input",
            input.to_str().unwrap(),
            "--",
            input.to_str().unwrap(),
            "alpha",
        ],
    );
    assert_eq!(rec.rc, 0, "stdout: {} stderr: {}", rec.stdout, rec.stderr);
    copy_journal(&record_home, &clean_home);

    let rep = tebako_in(
        &clean_home,
        &user_home,
        &tmp,
        &work,
        &["replay", "run-wall", "--json"],
    );
    assert_eq!(rep.rc, 82, "stdout: {} stderr: {}", rep.stdout, rep.stderr);
    let doc = tebako_json::parse(rep.stdout.trim()).unwrap();
    assert_eq!(
        doc.find("verdict").and_then(tebako_json::Value::as_string),
        Some("refused".to_string())
    );
    let findings = match doc.find("findings").unwrap() {
        tebako_json::Value::Array(items) => items.clone(),
        other => panic!("findings is not an array: {other:?}"),
    };
    let time_finding = findings
        .iter()
        .find(|f| {
            f.find("code")
                .and_then(tebako_json::Value::as_string)
                .as_deref()
                == Some("stochastic-input")
                && f.find("source_class")
                    .and_then(tebako_json::Value::as_string)
                    .as_deref()
                    == Some("time")
        })
        .unwrap_or_else(|| panic!("no named time finding: {findings:?}"));
    let detail = time_finding
        .find("detail")
        .and_then(tebako_json::Value::as_string)
        .unwrap();
    assert!(
        detail.contains("unpinned") && detail.contains("wall"),
        "{detail}"
    );
    // Refused = not executed: actual digests are null, diff empty.
    let outputs = match doc.find("outputs").unwrap() {
        tebako_json::Value::Array(items) => items.clone(),
        other => panic!("outputs not an array: {other:?}"),
    };
    assert!(outputs
        .iter()
        .all(|o| o.find("actual_sha256") == Some(&tebako_json::Value::Null)));
    let exit = doc.find("exit_code").unwrap();
    assert_eq!(exit.find("actual"), Some(&tebako_json::Value::Null));
    assert_eq!(
        doc.find("diff"),
        Some(&tebako_json::Value::Array(Vec::new()))
    );
    let time_source = doc.find("time_source").unwrap();
    assert_eq!(
        time_source
            .find("class")
            .and_then(tebako_json::Value::as_string),
        Some("wall".to_string())
    );
}

#[test]
fn a_hermetic_claim_contradicted_by_the_journal_is_refused_as_network() {
    let dir = workdir("observed-network");
    let work = dir.join("work");
    let record_home = dir.join("record-home");
    let clean_home = dir.join("clean-home");
    let user_home = dir.join("user-home");
    let tmp = dir.join("tmp");
    for d in [&work, &user_home, &tmp] {
        std::fs::create_dir_all(d).unwrap();
    }
    let pkg = script_pkg(&work, "net-pkg", NET_EMITTER);

    let rec = tebako_in(
        &record_home,
        &user_home,
        &tmp,
        &work,
        &[
            "run",
            pkg.to_str().unwrap(),
            "--record",
            "run-net",
            "--hermetic",
            "--seed",
            "TEBAKO_SEED=x",
        ],
    );
    assert_eq!(rec.rc, 0, "stdout: {} stderr: {}", rec.stdout, rec.stderr);
    let journal = std::fs::read_to_string(record_home.join("journal.log")).unwrap();
    assert!(
        journal.contains(
            "event=replay-source run=run-net axis=network class=unrestricted pinned=false"
        ),
        "declared --hermetic must be overridden by the observed network event:\n{journal}"
    );
    copy_journal(&record_home, &clean_home);

    let rep = tebako_in(
        &clean_home,
        &user_home,
        &tmp,
        &work,
        &["replay", "run-net", "--json"],
    );
    assert_eq!(rep.rc, 82, "stdout: {} stderr: {}", rep.stdout, rep.stderr);
    let doc = tebako_json::parse(rep.stdout.trim()).unwrap();
    assert_eq!(
        doc.find("verdict").and_then(tebako_json::Value::as_string),
        Some("refused".to_string())
    );
    let findings = match doc.find("findings").unwrap() {
        tebako_json::Value::Array(items) => items.clone(),
        other => panic!("findings not an array: {other:?}"),
    };
    let net = findings
        .iter()
        .find(|f| {
            f.find("code")
                .and_then(tebako_json::Value::as_string)
                .as_deref()
                == Some("stochastic-input")
                && f.find("source_class")
                    .and_then(tebako_json::Value::as_string)
                    .as_deref()
                    == Some("network")
        })
        .unwrap_or_else(|| panic!("no named network finding: {findings:?}"));
    let detail = net
        .find("detail")
        .and_then(tebako_json::Value::as_string)
        .unwrap();
    assert!(detail.contains("observed network activity"), "{detail}");
}

#[test]
fn a_changed_unpinned_input_surfaces_as_named_output_drift_not_silence() {
    let dir = workdir("drift");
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
    let ambient = work.join("ambient.txt");
    std::fs::write(&ambient, "A\n").unwrap();

    let rec = tebako_in(
        &record_home,
        &user_home,
        &tmp,
        &work,
        &[
            "run",
            pkg.to_str().unwrap(),
            "--record",
            "run-drift",
            "--hermetic",
            "--seed",
            "TEBAKO_SEED=fixture-seed",
            "--input",
            input.to_str().unwrap(),
            "--",
            input.to_str().unwrap(),
            "alpha",
        ],
    );
    assert_eq!(rec.rc, 0, "stdout: {} stderr: {}", rec.stdout, rec.stderr);
    assert!(rec.stdout.contains("ambient=A"), "{}", rec.stdout);
    copy_journal(&record_home, &clean_home);

    // Change an input the record never pinned: replay must catch the drift.
    std::fs::write(&ambient, "B\n").unwrap();
    let rep = tebako_in(
        &clean_home,
        &user_home,
        &tmp,
        &work,
        &["replay", "run-drift", "--json"],
    );
    assert_eq!(rep.rc, 82, "stdout: {} stderr: {}", rep.stdout, rep.stderr);
    let doc = tebako_json::parse(rep.stdout.trim()).unwrap();
    assert_eq!(
        doc.find("verdict").and_then(tebako_json::Value::as_string),
        Some("drifted".to_string())
    );
    let findings = match doc.find("findings").unwrap() {
        tebako_json::Value::Array(items) => items.clone(),
        other => panic!("findings not an array: {other:?}"),
    };
    assert!(
        findings.iter().any(|f| {
            f.find("code")
                .and_then(tebako_json::Value::as_string)
                .as_deref()
                == Some("output-drift")
        }),
        "{findings:?}"
    );
    let diff = match doc.find("diff").unwrap() {
        tebako_json::Value::Array(items) => items.clone(),
        other => panic!("diff not an array: {other:?}"),
    };
    assert!(!diff.is_empty());
    assert_eq!(
        diff[0]
            .find("stream")
            .and_then(tebako_json::Value::as_string),
        Some("stdout".to_string())
    );
    let exit = doc.find("exit_code").unwrap();
    assert_eq!(exit.find("match"), Some(&tebako_json::Value::Bool(true)));
}

#[test]
fn a_changed_declared_input_refuses_replay_with_a_named_finding() {
    let dir = workdir("input-drift");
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

    let rec = tebako_in(
        &record_home,
        &user_home,
        &tmp,
        &work,
        &[
            "run",
            pkg.to_str().unwrap(),
            "--record",
            "run-in",
            "--hermetic",
            "--input",
            input.to_str().unwrap(),
            "--",
            input.to_str().unwrap(),
            "alpha",
        ],
    );
    assert_eq!(rec.rc, 0, "stdout: {} stderr: {}", rec.stdout, rec.stderr);
    copy_journal(&record_home, &clean_home);
    std::fs::write(&input, "changed\n").unwrap();

    let rep = tebako_in(
        &clean_home,
        &user_home,
        &tmp,
        &work,
        &["replay", "run-in", "--json"],
    );
    assert_eq!(rep.rc, 82, "stdout: {} stderr: {}", rep.stdout, rep.stderr);
    let doc = tebako_json::parse(rep.stdout.trim()).unwrap();
    assert_eq!(
        doc.find("verdict").and_then(tebako_json::Value::as_string),
        Some("refused".to_string())
    );
    let findings = match doc.find("findings").unwrap() {
        tebako_json::Value::Array(items) => items.clone(),
        other => panic!("findings not an array: {other:?}"),
    };
    assert!(
        findings.iter().any(|f| {
            f.find("code")
                .and_then(tebako_json::Value::as_string)
                .as_deref()
                == Some("input-drift")
        }),
        "{findings:?}"
    );
}
