//! `tebako trace explain --timing` and `tebako trace run --timing`
//! integration (spec 25 §9, tebako#1446): the boot waterfall's human
//! view, the JSON / Chrome-trace / OTLP artifacts, and the orchestrator's
//! first-output mark.

use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/waterfall/boot-waterfall.jsonl")
}

fn workdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tebako-waterfall-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Run {
    rc: i32,
    stdout: String,
    stderr: String,
}

fn tebako(args: &[&str]) -> Run {
    let out = Command::new(env!("CARGO_BIN_EXE_tebako"))
        .args(args)
        .output()
        .unwrap();
    Run {
        rc: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

#[test]
fn explain_timing_names_the_slowest_phase_and_writes_the_artifacts() {
    let dir = workdir("explain");
    let chrome = dir.join("chrome.json");
    let otlp = dir.join("otlp.json");
    let r = tebako(&[
        "trace",
        "explain",
        "--timing",
        fixture().to_str().unwrap(),
        "--chrome-trace",
        chrome.to_str().unwrap(),
        "--otlp",
        otlp.to_str().unwrap(),
    ]);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert!(
        r.stdout.contains("slowest phase: interpreter-init"),
        "stdout: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("top paths by event time:"),
        "stdout: {}",
        r.stdout
    );
    assert!(r.stdout.contains("/__tfs__/app.rb"), "stdout: {}", r.stdout);
    assert!(
        r.stdout.contains("top blocks (decompressed):"),
        "stdout: {}",
        r.stdout
    );
    assert!(r.stdout.contains("big.bin"), "stdout: {}", r.stdout);
    for phase in [
        "mount-open",
        "verify",
        "decompress",
        "shim",
        "interpreter-init",
        "first-output",
        "exit",
    ] {
        assert!(r.stdout.contains(phase), "missing {phase}: {}", r.stdout);
    }
    // The banner never rides stdout (the machine-contract rule).
    assert!(
        !r.stdout.contains("Tebako executable packager version"),
        "banner leaked: {}",
        r.stdout
    );

    // Chrome trace: a JSON array with the metadata row + phase rows.
    let chrome_text = std::fs::read_to_string(&chrome).unwrap();
    let doc = tebako_json::parse(&chrome_text).expect("chrome trace parses");
    let tebako_json::Value::Array(rows) = doc else {
        panic!("chrome trace is an array");
    };
    assert!(rows.len() >= 8, "{}", rows.len());
    assert!(rows.iter().any(|r| r
        .find("name")
        .and_then(tebako_json::Value::as_string)
        .as_deref()
        == Some("interpreter-init")));

    // OTLP: the audit OTel document shape with the waterfall scope.
    let otlp_text = std::fs::read_to_string(&otlp).unwrap();
    let doc = tebako_json::parse(&otlp_text).expect("otlp parses");
    assert!(doc.find("resourceSpans").is_some(), "{otlp_text}");
    assert!(otlp_text.contains("tebako.waterfall"), "{otlp_text}");
}

#[test]
fn explain_timing_json_emits_the_waterfall_schema_document() {
    let r = tebako(&[
        "trace",
        "explain",
        "--timing",
        "--json",
        fixture().to_str().unwrap(),
    ]);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    let doc = tebako_json::parse(r.stdout.trim()).expect("waterfall JSON parses");
    assert_eq!(
        doc.find("waterfall_schema")
            .and_then(tebako_json::Value::as_u64),
        Some(1)
    );
    assert_eq!(
        doc.find("slowest_phase")
            .and_then(tebako_json::Value::as_string)
            .as_deref(),
        Some("interpreter-init")
    );
    assert_eq!(
        doc.find("source")
            .and_then(tebako_json::Value::as_string)
            .as_deref(),
        Some("phase-events")
    );
    let tebako_json::Value::Array(phases) = doc.find("phases").unwrap() else {
        panic!("phases array");
    };
    let mount = phases
        .iter()
        .find(|p| {
            p.find("name")
                .and_then(tebako_json::Value::as_string)
                .as_deref()
                == Some("mount-open")
        })
        .expect("mount-open row");
    assert_eq!(
        mount.find("dur_us").and_then(tebako_json::Value::as_u64),
        Some(12000)
    );
    let counters = mount.find("counters").unwrap();
    assert_eq!(
        counters.find("opens").and_then(tebako_json::Value::as_u64),
        Some(2)
    );
    let tebako_json::Value::Array(blocks) = doc.find("top_blocks").unwrap() else {
        panic!("top_blocks array");
    };
    assert_eq!(
        blocks[0]
            .find("path")
            .and_then(tebako_json::Value::as_string)
            .as_deref(),
        Some("/__tfs__/lib/big.bin")
    );
}

#[test]
fn explain_timing_on_a_plain_capture_labels_inferred_and_errors_are_named() {
    // A capture with ordinary events only: inferred, never pretending.
    let dir = workdir("inferred");
    let capture = dir.join("plain.jsonl");
    std::fs::write(
        &capture,
        "{\"v\":1,\"ts\":\"2026-08-20T01:00:00.001000Z\",\"pid\":7,\"tid\":1,\"op\":\"mount\",\"path\":\"/__tfs__\",\"verdict\":\"ok\",\"detail\":{},\"dur_us\":900}\n",
    )
    .unwrap();
    let r = tebako(&["trace", "explain", "--timing", capture.to_str().unwrap()]);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert!(
        r.stdout.contains("source: inferred"),
        "stdout: {}",
        r.stdout
    );
    assert!(
        r.stdout
            .contains("note: the capture carries no `phase` events"),
        "stdout: {}",
        r.stdout
    );

    // Usage / IO errors are the trace-verbs exit 2.
    let r = tebako(&["trace", "explain", "--timing", "--json"]);
    assert_eq!(r.rc, 2);
    assert!(
        r.stderr.contains("usage: tebako trace explain --timing"),
        "stderr: {}",
        r.stderr
    );
    let r = tebako(&["trace", "explain", "--timing", "/nonexistent/capture.jsonl"]);
    assert_eq!(r.rc, 2);
    assert!(r.stderr.contains("cannot read"), "stderr: {}", r.stderr);
    let empty = dir.join("empty.jsonl");
    std::fs::write(&empty, "").unwrap();
    let r = tebako(&["trace", "explain", "--timing", empty.to_str().unwrap()]);
    assert_eq!(r.rc, 2);
    assert!(
        r.stderr.contains("carries no trace events"),
        "stderr: {}",
        r.stderr
    );
}

#[cfg(unix)]
#[test]
fn trace_run_timing_writes_the_artifacts_and_stamps_first_output() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = workdir("run");
    let pkg = dir.join("pkg");
    std::fs::write(&pkg, "#!/bin/sh\necho hello-from-payload\nexit 0\n").unwrap();
    std::fs::set_permissions(&pkg, std::fs::Permissions::from_mode(0o755)).unwrap();
    let capture = dir.join("capture.jsonl");
    let timeline = dir.join("timeline.json");
    let chrome = dir.join("chrome.json");
    let draft = dir.join("draft.yaml");
    let r = tebako(&[
        "trace",
        "run",
        pkg.to_str().unwrap(),
        "--timing",
        "--capture",
        capture.to_str().unwrap(),
        "--timeline",
        timeline.to_str().unwrap(),
        "--chrome-trace",
        chrome.to_str().unwrap(),
        "--out",
        draft.to_str().unwrap(),
    ]);
    assert_eq!(r.rc, 0, "stdout: {} stderr: {}", r.stdout, r.stderr);
    assert!(
        r.stdout.contains("hello-from-payload"),
        "the payload's output is forwarded: {}",
        r.stdout
    );
    assert!(r.stderr.contains("slowest phase:"), "stderr: {}", r.stderr);
    // The orchestrator's first-output mark landed in the capture so
    // `trace explain --timing` can replay it.
    let capture_text = std::fs::read_to_string(&capture).unwrap();
    assert!(
        capture_text.contains("\"verdict\":\"first-output\""),
        "capture: {capture_text}"
    );
    // The JSON and Chrome-trace artifacts exist and parse.
    let doc = tebako_json::parse(std::fs::read_to_string(&timeline).unwrap().trim())
        .expect("timeline parses");
    assert_eq!(
        doc.find("waterfall_schema")
            .and_then(tebako_json::Value::as_u64),
        Some(1)
    );
    assert_eq!(
        doc.find("exit_code").and_then(tebako_json::Value::as_u64),
        Some(0)
    );
    assert!(
        doc.find("total_us")
            .and_then(tebako_json::Value::as_u64)
            .unwrap()
            > 0
    );
    let _ = tebako_json::parse(&std::fs::read_to_string(&chrome).unwrap()).expect("chrome parses");
    // And the appended capture replays through explain --timing.
    let r = tebako(&["trace", "explain", "--timing", capture.to_str().unwrap()]);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert!(r.stdout.contains("boot waterfall"), "stdout: {}", r.stdout);
}
