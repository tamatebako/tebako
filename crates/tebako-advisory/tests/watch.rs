//! CLI-level tests of `tebako-advisory watch` and `tebako-advisory export`
//! (spec 53 §4/§4.1, tebako#1459): CSAF 2.0 + CISA KEV feed ingestion,
//! the named feed-shape refusals, the `--offline` refusal of a URL feed,
//! and the one-command CSAF 2.0 + OpenVEX emission.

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
    let dir = std::env::temp_dir().join(format!(
        "tebako-advisory-watch-{tag}-{}",
        std::process::id()
    ));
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

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

fn watch_args(pins: &Path, ledger: &Path, feeds: &[String], out_dir: &Path) -> Vec<String> {
    let mut args = vec![
        "watch".to_string(),
        "--pins".to_string(),
        file_url(pins),
        "--ledger".to_string(),
        file_url(ledger),
        "--format".to_string(),
        "json".to_string(),
        "--ledger-out".to_string(),
        out_dir.join("ledger.yaml").display().to_string(),
        "--findings-out".to_string(),
        out_dir.join("findings.json").display().to_string(),
        "--exploited-out".to_string(),
        out_dir.join("exploited.json").display().to_string(),
    ];
    for feed in feeds {
        args.push("--feed".to_string());
        args.push(feed.clone());
    }
    args
}

#[test]
fn watch_ingests_csaf_and_kev_and_reports_the_known_exploited_new_cve() {
    let dir = scratch("csaf-kev");
    let ledger = dir.join("ledger.yaml");
    fs::write(&ledger, "schema_version: 1\nentries: []\n").unwrap();
    let feeds = vec![
        fixture("csaf-vex-botan-1459.json").display().to_string(),
        fixture("kev-cisa-1459.json").display().to_string(),
    ];
    let pins = fixture("pins-botan-3.13.0.yaml");

    let first = run(&watch_args(&pins, &ledger, &feeds, &dir));
    assert_eq!(
        first.status.code(),
        Some(0),
        "{first:?}\n{}",
        stderr(&first)
    );
    let stdout = String::from_utf8_lossy(&first.stdout);
    let doc = tebako_json::parse(&stdout).unwrap();
    let findings = match doc.find("findings") {
        Some(tebako_json::Value::Array(rows)) => rows.clone(),
        other => panic!("expected findings array, got {other:?}"),
    };
    let finding = findings
        .iter()
        .find(|row| {
            row.find("id").and_then(|v| v.as_string()).as_deref() == Some("CVE-2027-14590")
        })
        .unwrap_or_else(|| panic!("CVE-2027-14590 missing from {stdout}"));
    assert_eq!(
        finding
            .find("component")
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("botan")
    );
    assert_eq!(
        finding.find("pin").and_then(|v| v.as_string()).as_deref(),
        Some("3.13.0")
    );
    assert_eq!(
        finding
            .find("status")
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("open")
    );
    assert_eq!(
        finding
            .find("severity")
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("high")
    );
    assert_eq!(
        finding
            .find("fixed_in")
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("3.14.1")
    );
    // the CSAF ids[] alias rides the finding
    match finding.find("aliases") {
        Some(tebako_json::Value::Array(aliases)) => assert!(aliases
            .iter()
            .any(|a| a.as_string().as_deref() == Some("GHSA-1459-aaaa-bbbb"))),
        other => panic!("expected aliases array, got {other:?}"),
    }

    // the KEV catalogue row matches the finding by CVE id
    let exploited = tebako_json::parse(&fs::read_to_string(dir.join("exploited.json")).unwrap())
        .unwrap();
    assert_eq!(
        exploited
            .find("tebako_kev_schema")
            .and_then(|v| v.as_u64()),
        Some(1)
    );
    let rows = match exploited.find("exploited") {
        Some(tebako_json::Value::Array(rows)) => rows.clone(),
        other => panic!("expected exploited array, got {other:?}"),
    };
    assert_eq!(rows.len(), 1, "{exploited:?}");
    assert_eq!(
        rows[0].find("id").and_then(|v| v.as_string()).as_deref(),
        Some("CVE-2027-14590")
    );
    assert_eq!(
        rows[0]
            .find("date_added")
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("2026-12-30")
    );

    // the ledger appended the finding
    let ledger_text = fs::read_to_string(dir.join("ledger.yaml")).unwrap();
    assert!(ledger_text.contains("CVE-2027-14590"), "{ledger_text}");
    assert!(ledger_text.contains("status: open"), "{ledger_text}");

    // determinism: the same inputs give byte-identical outputs
    let before = fs::read(dir.join("exploited.json")).unwrap();
    let ledger_before = fs::read(dir.join("ledger.yaml")).unwrap();
    let again = run(&watch_args(&pins, &ledger, &feeds, &dir));
    assert_eq!(again.status.code(), Some(0), "{}", stderr(&again));
    assert_eq!(fs::read(dir.join("exploited.json")).unwrap(), before);
    assert_eq!(fs::read(dir.join("ledger.yaml")).unwrap(), ledger_before);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn offline_refuses_a_url_feed_by_name() {
    let dir = scratch("offline");
    let ledger = dir.join("ledger.yaml");
    fs::write(&ledger, "schema_version: 1\nentries: []\n").unwrap();
    let mut args = watch_args(
        &fixture("pins-botan-3.13.0.yaml"),
        &ledger,
        &["https://feeds.example.invalid/osv.json".to_string()],
        &dir,
    );
    args.push("--offline".to_string());
    let output = run(&args);
    assert_eq!(output.status.code(), Some(65), "{output:?}");
    let message = stderr(&output);
    assert!(
        message.contains("network feeds are disabled in --offline mode"),
        "{message}"
    );
    assert!(message.contains("feeds.example.invalid"), "{message}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn feed_shapes_are_refused_by_name() {
    let dir = scratch("refusals");
    let ledger = dir.join("ledger.yaml");
    fs::write(&ledger, "schema_version: 1\nentries: []\n").unwrap();
    let pins = fixture("pins-botan-3.13.0.yaml");

    // a CSAF document from a version this monitor does not speak
    let output = run(&watch_args(
        &pins,
        &ledger,
        &[fixture("reject-csaf-version.json").display().to_string()],
        &dir,
    ));
    assert_eq!(output.status.code(), Some(65), "{output:?}");
    let message = stderr(&output);
    assert!(message.contains("csaf_version '3.0'"), "{message}");
    assert!(message.contains("CSAF 2.0 only"), "{message}");

    // a KEV row missing its dateAdded
    let output = run(&watch_args(
        &pins,
        &ledger,
        &[fixture("reject-kev-row.json").display().to_string()],
        &dir,
    ));
    assert_eq!(output.status.code(), Some(65), "{output:?}");
    let message = stderr(&output);
    assert!(message.contains("dateAdded"), "{message}");

    // an envelope no reader speaks
    let output = run(&watch_args(
        &pins,
        &ledger,
        &[fixture("reject-unknown-envelope.json").display().to_string()],
        &dir,
    ));
    assert_eq!(output.status.code(), Some(65), "{output:?}");
    let message = stderr(&output);
    assert!(
        message.contains("unrecognized advisory feed envelope"),
        "{message}"
    );
    assert!(message.contains("CSAF 2.0 document"), "{message}");
    assert!(message.contains("CISA KEV catalogue"), "{message}");

    // `scan` refuses a KEV catalogue by name: it is an exploitation
    // signal keyed by CVE id, never an affected-range feed
    let output = run(&[
        "scan".to_string(),
        "--pins".to_string(),
        file_url(&pins),
        "--ledger".to_string(),
        file_url(&ledger),
        "--feed".to_string(),
        fixture("kev-cisa-1459.json").display().to_string(),
    ]);
    assert_eq!(output.status.code(), Some(65), "{output:?}");
    let message = stderr(&output);
    assert!(message.contains("CISA KEV catalogue"), "{message}");
    assert!(
        message.contains("known-exploited signal keyed by CVE id"),
        "{message}"
    );
    assert!(message.contains("`watch`"), "{message}");

    // watch-only flags are refused on scan
    let output = run(&[
        "scan".to_string(),
        "--pins".to_string(),
        file_url(&pins),
        "--ledger".to_string(),
        file_url(&ledger),
        "--feed".to_string(),
        fixture("csaf-vex-botan-1459.json").display().to_string(),
        "--offline".to_string(),
    ]);
    assert_eq!(output.status.code(), Some(64), "{output:?}");
    assert!(
        stderr(&output).contains("--offline belongs to `tebako-advisory watch`"),
        "{}",
        stderr(&output)
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn export_emits_csaf_and_openvex_from_the_ledger_and_the_sbom() {
    let dir = scratch("export");
    let ledger = dir.join("ledger.yaml");
    fs::write(&ledger, "schema_version: 1\nentries: []\n").unwrap();
    let output = run(&watch_args(
        &fixture("pins-botan-3.13.0.yaml"),
        &ledger,
        &[
            fixture("csaf-vex-botan-1459.json").display().to_string(),
            fixture("kev-cisa-1459.json").display().to_string(),
        ],
        &dir,
    ));
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let ledger_out = dir.join("ledger.yaml");

    let out_dir = dir.join("export");
    let export = run(&[
        "export".to_string(),
        "--ledger".to_string(),
        ledger_out.display().to_string(),
        "--sbom".to_string(),
        fixture("sbom-botan-3.13.0.cdx.json")
            .display()
            .to_string(),
        "--out".to_string(),
        out_dir.display().to_string(),
        "--as-of".to_string(),
        "2027-01-01T00:00:00Z".to_string(),
    ]);
    assert_eq!(export.status.code(), Some(0), "{}", stderr(&export));
    assert!(
        stderr(&export).contains("3 product(s)"),
        "{}",
        stderr(&export)
    );
    assert!(
        stderr(&export).contains("1 vulnerability record(s)"),
        "{}",
        stderr(&export)
    );
    assert!(
        stderr(&export).contains("1 VEX statement(s)"),
        "{}",
        stderr(&export)
    );

    // csaf.json: a CSAF 2.0 VEX profile document over the inventory
    let csaf = tebako_json::parse(&fs::read_to_string(out_dir.join("csaf.json")).unwrap()).unwrap();
    let document = csaf.find("document").unwrap();
    assert_eq!(
        document.find("csaf_version").unwrap().as_string().unwrap(),
        "2.0"
    );
    assert_eq!(
        document.find("category").unwrap().as_string().unwrap(),
        "csaf_vex"
    );
    let vulnerabilities = match csaf.find("vulnerabilities").unwrap() {
        tebako_json::Value::Array(items) => items.clone(),
        other => panic!("expected vulnerabilities array, got {other:?}"),
    };
    let record = vulnerabilities
        .iter()
        .find(|v| v.find("cve").and_then(|c| c.as_string()).as_deref() == Some("CVE-2027-14590"))
        .unwrap_or_else(|| panic!("CVE-2027-14590 missing from {vulnerabilities:?}"));
    let status = record.find("product_status").unwrap();
    match status.find("known_affected").unwrap() {
        tebako_json::Value::Array(ids) => assert!(ids
            .iter()
            .any(|id| id.as_string().as_deref() == Some("pkg:generic/botan@3.13.0"))),
        other => panic!("expected known_affected array, got {other:?}"),
    }

    // vex.json: an OpenVEX 0.2.0 document over the same inventory
    let vex = tebako_json::parse(&fs::read_to_string(out_dir.join("vex.json")).unwrap()).unwrap();
    assert_eq!(
        vex.find("@context").unwrap().as_string().unwrap(),
        "https://openvex.dev/ns/v0.2.0"
    );
    let statements = match vex.find("statements").unwrap() {
        tebako_json::Value::Array(items) => items.clone(),
        other => panic!("expected statements array, got {other:?}"),
    };
    assert_eq!(statements.len(), 1, "{statements:?}");
    assert_eq!(
        statements[0]
            .find("status")
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("affected")
    );
    assert_eq!(
        statements[0]
            .find("vulnerability")
            .and_then(|v| v.find("name"))
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("CVE-2027-14590")
    );
    assert_eq!(
        statements[0]
            .find("products")
            .and_then(|p| match p {
                tebako_json::Value::Array(items) => items.first(),
                _ => None,
            })
            .and_then(|p| p.find("@id"))
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("pkg:generic/botan@3.13.0")
    );
    assert!(statements[0]
        .find("action_statement")
        .and_then(|v| v.as_string())
        .unwrap()
        .contains("3.14.1"));

    // determinism: re-export is byte-identical
    let csaf_before = fs::read(out_dir.join("csaf.json")).unwrap();
    let vex_before = fs::read(out_dir.join("vex.json")).unwrap();
    let again = run(&[
        "export".to_string(),
        "--ledger".to_string(),
        ledger_out.display().to_string(),
        "--sbom".to_string(),
        fixture("sbom-botan-3.13.0.cdx.json")
            .display()
            .to_string(),
        "--out".to_string(),
        out_dir.display().to_string(),
        "--as-of".to_string(),
        "2027-01-01T00:00:00Z".to_string(),
    ]);
    assert_eq!(again.status.code(), Some(0), "{}", stderr(&again));
    assert_eq!(fs::read(out_dir.join("csaf.json")).unwrap(), csaf_before);
    assert_eq!(fs::read(out_dir.join("vex.json")).unwrap(), vex_before);

    let _ = fs::remove_dir_all(&dir);
}
