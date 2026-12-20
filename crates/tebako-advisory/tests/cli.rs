//! CLI-level tests of the monitor: file:// inputs, deterministic outputs,
//! the seed CVE transition, and fail-closed parse errors.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako-advisory"))
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn scratch(tag: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("tebako-advisory-cli-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(args: &[String]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("spawn tebako-advisory: {e}"))
}

fn file_url(path: &Path) -> String {
    format!("file://{}", path.display())
}

fn scan_args(
    pins: &Path,
    ledger: &Path,
    feeds: &[PathBuf],
    out_dir: &Path,
    tag: &str,
) -> Vec<String> {
    let mut args = vec![
        "scan".to_string(),
        "--pins".to_string(),
        file_url(pins),
        "--ledger".to_string(),
        file_url(ledger),
        "--format".to_string(),
        "json".to_string(),
        "--ledger-out".to_string(),
        out_dir
            .join(format!("{tag}-ledger.yaml"))
            .display()
            .to_string(),
        "--findings-out".to_string(),
        out_dir
            .join(format!("{tag}-findings.json"))
            .display()
            .to_string(),
        "--issues-out".to_string(),
        out_dir
            .join(format!("{tag}-issues.json"))
            .display()
            .to_string(),
        "--advisories-out".to_string(),
        out_dir
            .join(format!("{tag}-advisories.yaml"))
            .display()
            .to_string(),
    ];
    for feed in feeds {
        args.push("--feed".to_string());
        args.push(feed.display().to_string());
    }
    args
}

#[test]
fn scan_renders_deterministically_and_closes_the_seed_advisory_on_pin_bump() {
    let dir = scratch("seed");
    let ledger = dir.join("ledger.yaml");
    fs::write(&ledger, "schema_version: 1\nentries: []\n").unwrap();
    let feeds = vec![
        fixture("osv-autoseeded-rng.json"),
        fixture("nvd-scrypt.json"),
        fixture("ghsa-json-c.json"),
    ];
    let pins_old = fixture("pins-botan-3.13.0.yaml");
    let pins_new = fixture("pins-botan-3.14.1.yaml");

    let first = run(&scan_args(&pins_old, &ledger, &feeds, &dir, "first"));
    assert_eq!(
        first.status.code(),
        Some(0),
        "{first:?}\n{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let stdout = String::from_utf8_lossy(&first.stdout);
    let doc = tebako_json::parse(&stdout).unwrap();
    assert!(doc.find("findings").is_some(), "{stdout}");
    let issues =
        tebako_json::parse(&fs::read_to_string(dir.join("first-issues.json")).unwrap()).unwrap();
    let issue_rows = match issues.find("issues") {
        Some(tebako_json::Value::Array(rows)) => rows,
        other => panic!("expected issues array, got {other:?}"),
    };
    let auto_action = issue_rows
        .iter()
        .find(|row| {
            row.find("id").and_then(|v| v.as_string()).as_deref() == Some("CVE-2026-118765")
        })
        .unwrap();
    assert_eq!(
        auto_action
            .find("action")
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("open")
    );
    assert_eq!(
        auto_action
            .find("severity")
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("high")
    );
    assert_eq!(
        auto_action
            .find("pin")
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("3.13.0")
    );
    let ledger_text = fs::read_to_string(dir.join("first-ledger.yaml")).unwrap();
    assert!(ledger_text.contains("status: open"), "{ledger_text}");
    assert!(fs::read_to_string(dir.join("first-findings.json"))
        .unwrap()
        .contains("CVE-2026-118765"));
    let advisories_text = fs::read_to_string(dir.join("first-advisories.yaml")).unwrap();
    assert!(advisories_text.contains("advisories:"), "{advisories_text}");

    // Same inputs → byte-identical outputs.
    let again = run(&scan_args(&pins_old, &ledger, &feeds, &dir, "again"));
    assert_eq!(again.status.code(), Some(0));
    for suffix in [
        "findings.json",
        "issues.json",
        "ledger.yaml",
        "advisories.yaml",
    ] {
        assert_eq!(
            fs::read(dir.join(format!("first-{suffix}"))).unwrap(),
            fs::read(dir.join(format!("again-{suffix}"))).unwrap(),
            "{suffix} must be deterministic"
        );
    }

    // Pin moves past the fix → finding becomes fixed-in-pin and the
    // workflow gets a close action for the open issue.
    let moved = run(&scan_args(
        &pins_new,
        &dir.join("first-ledger.yaml"),
        &feeds,
        &dir,
        "moved",
    ));
    assert_eq!(moved.status.code(), Some(0), "{moved:?}");
    let moved_issues =
        tebako_json::parse(&fs::read_to_string(dir.join("moved-issues.json")).unwrap()).unwrap();
    let close_row = match moved_issues.find("issues") {
        Some(tebako_json::Value::Array(rows)) => rows
            .iter()
            .find(|row| {
                row.find("id").and_then(|v| v.as_string()).as_deref() == Some("CVE-2026-118765")
            })
            .unwrap()
            .clone(),
        other => panic!("expected issues array, got {other:?}"),
    };
    assert_eq!(
        close_row
            .find("action")
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("close")
    );
    assert_eq!(
        close_row
            .find("status")
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("fixed-in-pin")
    );
    assert_eq!(
        close_row.find("pin").and_then(|v| v.as_string()).as_deref(),
        Some("3.14.1")
    );
    let moved_ledger = fs::read_to_string(dir.join("moved-ledger.yaml")).unwrap();
    assert!(
        moved_ledger.contains("status: fixed-in-pin"),
        "{moved_ledger}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn malformed_inputs_fail_closed_before_writing_outputs() {
    let dir = scratch("reject");
    let ledger = dir.join("ledger.yaml");
    fs::write(&ledger, "schema_version: 1\nentries: []\n").unwrap();
    let pins = fixture("pins-botan-3.13.0.yaml");

    let out_path = dir.join("should-not-exist.json");
    let mut args = vec![
        "scan".to_string(),
        "--pins".to_string(),
        pins.display().to_string(),
        "--ledger".to_string(),
        ledger.display().to_string(),
        "--feed".to_string(),
        fixture("reject-malformed.json").display().to_string(),
        "--findings-out".to_string(),
        out_path.display().to_string(),
    ];
    let bad_feed = run(&args);
    assert_eq!(bad_feed.status.code(), Some(65), "{bad_feed:?}");
    assert!(
        String::from_utf8_lossy(&bad_feed.stderr).contains("cannot parse advisory feed"),
        "{}",
        String::from_utf8_lossy(&bad_feed.stderr)
    );
    assert!(
        !out_path.exists(),
        "no output may be written on a parse failure"
    );

    // Malformed ledger fails closed too.
    fs::write(&ledger, "schema_version: 1\nentries:\n  - id: x\n").unwrap();
    args[4] = ledger.display().to_string();
    args[6] = fixture("osv-autoseeded-rng.json").display().to_string();
    let bad_ledger = run(&args);
    assert_eq!(bad_ledger.status.code(), Some(65), "{bad_ledger:?}");
    assert!(
        String::from_utf8_lossy(&bad_ledger.stderr).contains("seen-CVE ledger"),
        "{}",
        String::from_utf8_lossy(&bad_ledger.stderr)
    );
    assert!(!out_path.exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn validate_verbs_report_and_name_errors() {
    let dir = scratch("validate");
    let pins = fixture("pins-botan-3.13.0.yaml");
    let out = run(&["validate-pins".to_string(), pins.display().to_string()]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("OK (5 component(s))"));

    let ledger = dir.join("ledger.yaml");
    fs::write(&ledger, "schema_version: 1\nentries: []\n").unwrap();
    let out = run(&["validate-ledger".to_string(), ledger.display().to_string()]);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("OK (0 entries)"));

    fs::write(&ledger, "schema_version: 99\nentries: []\n").unwrap();
    let out = run(&["validate-ledger".to_string(), ledger.display().to_string()]);
    assert_eq!(out.status.code(), Some(65), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("schema_version 99"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = fs::remove_dir_all(&dir);
}
