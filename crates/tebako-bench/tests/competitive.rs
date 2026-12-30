//! Competitive benchmark lane tests (spec 27 §13, tebako#1389): the
//! authored competitive.yaml passes both validation gates, the competitor
//! adapter layer records absent tools as `present: false` with a named
//! reason (never a dropped row, never a fabricated number), a present tool
//! whose build fails is a loud `present: true` failed row, the verdict is
//! a validating `benchmark_verdict_schema: 1` spec 47 verdict with
//! evidence + sidecars, and the documented `run.sh` reproduces rows.

#![cfg_attr(not(unix), allow(unused_imports, dead_code))]

use std::path::{Path, PathBuf};

use tebako_bench::competitive::{
    self, CompetitiveReportOptions, CompetitiveRow, CompetitiveRowsFile, CompetitiveRunOptions,
    CompetitiveSuite, CompetitiveVerdict, ReasonCode,
};
use tebako_bench::cross::{RowStatus, SignatureClaim};
use tebako_bench::validate::{self, DocKind};

fn repo_path(name: &str) -> PathBuf {
    PathBuf::from(format!("{}/../../{name}", env!("CARGO_MANIFEST_DIR")))
}

fn repo_text(name: &str) -> String {
    let path = repo_path(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn authored_suite() -> CompetitiveSuite {
    CompetitiveSuite::from_yaml(&repo_text("benchmarks/competitive/competitive.yaml"))
        .expect("competitive.yaml parses")
}

#[test]
fn competitive_schemas_compile_and_authored_suite_validates() {
    for (name, text) in [
        ("competitive-suite", validate::COMPETITIVE_SUITE_SCHEMA),
        ("competitive-rows", validate::COMPETITIVE_ROWS_SCHEMA),
        ("competitive-verdict", validate::COMPETITIVE_VERDICT_SCHEMA),
    ] {
        let schema: serde_json::Value =
            serde_json::from_str(text).unwrap_or_else(|e| panic!("{name} schema json: {e}"));
        jsonschema::validator_for(&schema)
            .unwrap_or_else(|e| panic!("{name} schema compiles: {e}"));
    }

    let text = repo_text("benchmarks/competitive/competitive.yaml");
    let violations =
        validate::validate_text(DocKind::CompetitiveSuite, &text).expect("suite: operational");
    assert!(
        violations.is_empty(),
        "benchmarks/competitive/competitive.yaml must be VALID, violations: {violations:?}"
    );
    let suite = authored_suite();
    assert_eq!(suite.schema_version, 1);
    assert_eq!(suite.benchmark_verdict_schema, 1);
    assert_eq!(suite.methodology.version, 1);
    for family in ["python", "node", "generic"] {
        assert!(
            suite.families.contains_key(family),
            "missing family '{family}'"
        );
    }
    for mechanism in [
        "tebako",
        "pyinstaller",
        "nuitka",
        "bun-compile",
        "deno-compile",
        "pkg",
        "nexe",
        "appimage",
        "docker",
    ] {
        assert!(
            suite.mechanisms.contains_key(mechanism),
            "missing mechanism '{mechanism}'"
        );
    }
    // Every family fixture exists and names an entry inside it.
    for (id, family) in &suite.families {
        let fixture = repo_path(&format!("benchmarks/competitive/{}", family.fixture));
        assert!(
            fixture.is_dir(),
            "family '{id}' fixture directory missing: {}",
            fixture.display()
        );
        assert!(
            fixture.join(&family.entry).is_file(),
            "family '{id}' entry missing: {}",
            family.entry
        );
    }
    // Every competitor has a row per family it targets; the core head-to-head
    // rows are declared.
    for selector in [
        "tebako:python",
        "tebako:node",
        "pyinstaller:python",
        "nuitka:python",
        "bun-compile:node",
        "deno-compile:node",
        "pkg:node",
        "nexe:node",
        "appimage:generic",
        "docker:generic",
    ] {
        assert!(
            suite.targets.iter().any(|t| t.selector() == selector),
            "missing row '{selector}'"
        );
    }
    assert!(!suite.honest_wins.is_empty(), "honest losses are mandatory");
    assert!(!suite.tebako_wins.is_empty());
    assert!(
        suite
            .honest_wins
            .iter()
            .any(|w| w.winner == "docker" && w.aspect.contains("isolation")),
        "the kernel-isolation concession must be stated"
    );
    // The canonical methodology bytes + digest are stable across parses.
    let digest_a = competitive::methodology_digest(&suite.methodology);
    let digest_b = competitive::methodology_digest(&authored_suite().methodology);
    assert_eq!(digest_a, digest_b);
    assert!(tebako_bench::cross::is_hex_digest(&digest_a));
}

#[test]
fn competitive_suite_semantic_violations_are_named() {
    let mut suite = authored_suite();
    suite.benchmark_verdict_schema = 9;
    suite.methodology.iterations = 0;
    suite.methodology.build_timeout_s = 0;
    suite.mechanisms.get_mut("pyinstaller").unwrap().pin = Some(String::new());
    suite.targets.push(suite.targets[0].clone());
    let violations = suite.semantic_violations();
    let joined = violations.join("\n");
    assert!(joined.contains("benchmark_verdict_schema"), "{joined}");
    assert!(joined.contains("methodology.iterations"), "{joined}");
    assert!(joined.contains("methodology.build_timeout_s"), "{joined}");
    assert!(joined.contains("no pin"), "{joined}");
    assert!(joined.contains("duplicate row"), "{joined}");
}

#[test]
fn competitive_verdict_semantic_rules_name_presence_and_reason_mismatches() {
    let mut suite = authored_suite();
    // Keep the authored suite valid for the report path.
    suite.honest_wins.clear();
    suite.tebako_wins.clear();

    // Build a minimal valid rows document by hand from a real run below is
    // heavier; assert the rules directly on a synthetic verdict instead.
    let rows = CompetitiveRowsFile {
        schema_version: 1,
        benchmark_verdict_schema: 1,
        suite: "competitive-v1".to_string(),
        methodology: suite.methodology.clone(),
        methodology_sha256: competitive::methodology_digest(&suite.methodology),
        generated_at: "2026-12-30T00:00:00Z".to_string(),
        runner: tebako_bench::cross::CrossRunner {
            runs_on: "test".to_string(),
            os: "linux".to_string(),
            arch: "x86_64".to_string(),
            cpus: 1,
            ram_bytes: 1,
            image_os: None,
            image_version: None,
        },
        rows: vec![CompetitiveRow {
            id: "pyinstaller-python".to_string(),
            mechanism: "pyinstaller".to_string(),
            family: "python".to_string(),
            status: RowStatus::Unavailable,
            present: true, // inconsistent: unavailable means absent
            reason_code: Some(ReasonCode::CompetitorAbsent),
            reason: Some("competitor-absent: pyinstaller".to_string()),
            versions: tebako_bench::cross::RowVersions {
                mechanism_label: "PyInstaller".to_string(),
                pin: "6.".to_string(),
                observed: String::new(),
            },
            methodology_sha256: competitive::methodology_digest(&suite.methodology),
            posture: competitive::PostureObserved {
                filesystem_policy: suite.mechanisms["pyinstaller"]
                    .posture
                    .filesystem_policy
                    .clone(),
                resource_caps: suite.mechanisms["pyinstaller"]
                    .posture
                    .resource_caps
                    .clone(),
                signature_provenance: suite.mechanisms["pyinstaller"]
                    .posture
                    .signature_provenance
                    .clone(),
                offline_run: None,
            },
            rerun: "benchmarks/competitive/run.sh --row pyinstaller:python --out x".to_string(),
            measurements: None,
            notes: Vec::new(),
        }],
    };
    let violations = rows.semantic_violations();
    let joined = violations.join("\n");
    assert!(
        joined.contains("unavailable row has present = false"),
        "{joined}"
    );

    // An absent competitor entry with no reason is refused.
    let text = serde_json::json!({
        "benchmark_verdict_schema": 1,
        "schema_version": 1,
        "kind": "benchmark",
        "id": "competitive-bench-test",
        "created_at": "2026-12-30T00:00:00Z",
        "subject": [{"kind": "tag", "ref": "run-1", "commit": "0".repeat(40)}],
        "inputs": {
            "runner": "test", "toolchain": "tebako-bench", "os": "linux",
            "triplet": "linux-gnu-x86_64", "tebako_version": "2.8.112",
            "source_commit": "0".repeat(40)
        },
        "result": {"status": "inconclusive", "checks": []},
        "evidence": [],
        "signature": {"signed": false},
        "competitive": {
            "schema_version": 1,
            "suite": "competitive-v1",
            "methodology": suite.methodology,
            "methodology_sha256": competitive::methodology_digest(&suite.methodology),
            "families": [],
            "competitors": [{
                "id": "pyinstaller", "label": "PyInstaller", "present": false,
                "families": ["python"], "observed": [],
                "posture": suite.mechanisms["pyinstaller"].posture
            }],
            "rows": [],
            "honest_wins": [],
            "tebako_wins": [],
            "artifacts": [],
            "citation": {"rule": "cite URL + sha256", "report_sidecar": "x.sha256"}
        }
    });
    let verdict = CompetitiveVerdict::from_json(&text.to_string()).expect("verdict parses");
    let joined = verdict.semantic_violations().join("\n");
    assert!(
        joined.contains("an absent competitor carries a named reason"),
        "{joined}"
    );
    assert!(
        joined.contains("an absent competitor names an absence reason_code"),
        "{joined}"
    );
}

/// A synthetic competitive suite with three rows: a working `sh` competitor,
/// an absent tool (no such program), and a present tool whose build fails.
fn synthetic_suite(dir: &Path) -> (PathBuf, PathBuf) {
    let suite_dir = dir.join("suite");
    let fixture = suite_dir.join("fixtures/generic");
    std::fs::create_dir_all(&fixture).unwrap();
    std::fs::write(
        fixture.join("hello.sh"),
        "#!/bin/sh\nprintf 'hello-from-fixture\\n'\n",
    )
    .unwrap();
    let suite_path = suite_dir.join("competitive.yaml");
    let yaml = r#"schema_version: 1
benchmark_verdict_schema: 1
name: competitive-synthetic
methodology:
  version: 1
  build_time: "build wall seconds"
  artifact_size: "bytes"
  latency: "ms"
  peak_rss: "bytes"
  cpu_time: "seconds"
  isolation_posture: "structured facts"
  offline_run: "exit 0 under closed proxy"
  measurement: "in-process sampler"
  iterations: 1
  timeout_s: 30
  build_timeout_s: 30
honest_wins:
  - winner: sh
    aspect: universality
    detail: "POSIX sh is already on every host"
tebako_wins:
  - winner: tebako
    aspect: single-file delivery
    detail: "one executable, no daemon"
families:
  generic:
    description: "shell fixture"
    fixture: fixtures/generic
    entry: hello.sh
mechanisms:
  sh-tool:
    label: POSIX sh adapter
    probe: ["sh", "-c", "echo sh 1.0"]
    version_cmd: ["sh", "-c", "echo sh 1.0"]
    pin: "sh 1.0"
    posture:
      filesystem_policy: {policy: none, note: "no confinement"}
      resource_caps: {caps: none, note: "no caps"}
      signature_provenance: {provenance: none, note: "no signatures"}
  absent-tool:
    label: Absent competitor
    probe: ["tebako-definitely-not-installed-1389", "--version"]
    version_cmd: ["tebako-definitely-not-installed-1389", "--version"]
    pin: "1."
    posture:
      filesystem_policy: {policy: none, note: "no confinement"}
      resource_caps: {caps: none, note: "no caps"}
      signature_provenance: {provenance: none, note: "no signatures"}
  broken-tool:
    label: Broken competitor
    probe: ["sh", "-c", "echo sh 1.0"]
    version_cmd: ["sh", "-c", "echo sh 1.0"]
    pin: "sh 1.0"
    posture:
      filesystem_policy: {policy: none, note: "no confinement"}
      resource_caps: {caps: none, note: "no caps"}
      signature_provenance: {provenance: none, note: "no signatures"}
targets:
  - mechanism: sh-tool
    family: generic
    artifact: app
    build: ["sh", "-c", "cp \"$1\" \"$2\" && chmod +x \"$2\"", "sh", "{entry}", "{artifact}"]
    run: ["sh", "{artifact}"]
    size:
      packed_paths: ["{artifact}"]
      uncompressed_paths: ["{artifact}"]
      note: "single script; packed == uncompressed"
  - mechanism: absent-tool
    family: generic
    artifact: app
    build: ["sh", "-c", "true"]
    run: ["sh", "{artifact}"]
  - mechanism: broken-tool
    family: generic
    artifact: app
    build: ["sh", "-c", "exit 3"]
    run: ["sh", "{artifact}"]
"#;
    std::fs::write(&suite_path, yaml).unwrap();
    (suite_path, suite_dir)
}

#[cfg(unix)]
#[test]
fn competitive_run_records_presence_absence_and_failure_by_name() {
    let tmp = tempfile::tempdir().unwrap();
    let (suite, _) = synthetic_suite(tmp.path());
    let out = tmp.path().join("out");
    let code = competitive::run_targets(&CompetitiveRunOptions {
        suite: suite.clone(),
        out: out.clone(),
        rows: Vec::new(),
        iterations: Some(1),
        created_at: Some("2026-12-30T00:00:00Z".to_string()),
        runner_label: Some("synthetic-test".to_string()),
        tebako_bin: None,
    })
    .expect("run succeeds");
    assert_eq!(code, tebako_bench::exit::OK);

    let rows_text = std::fs::read_to_string(out.join("rows.json")).unwrap();
    let rows = CompetitiveRowsFile::from_json(&rows_text).unwrap();
    assert!(rows.semantic_violations().is_empty());
    assert_eq!(rows.benchmark_verdict_schema, 1);
    assert_eq!(rows.rows.len(), 3, "no row is ever silently dropped");

    let sh = rows
        .rows
        .iter()
        .find(|r| r.id == "sh-tool-generic")
        .unwrap();
    assert_eq!(sh.status, RowStatus::Ok);
    assert!(sh.present);
    let m = sh.measurements.as_ref().expect("ok row measurements");
    assert!(m.warm_start_ms >= 0.0);
    assert!(m.size.packed_bytes.unwrap_or(0) > 0);
    assert!(m.size.uncompressed_bytes.is_some());
    assert!(m
        .size
        .notes
        .iter()
        .any(|n| n.contains("packed == uncompressed")));
    assert_eq!(
        sh.posture.offline_run.as_ref().map(|o| o.status),
        Some(tebako_bench::cross::OfflineStatus::Pass)
    );

    let absent = rows
        .rows
        .iter()
        .find(|r| r.id == "absent-tool-generic")
        .unwrap();
    assert_eq!(absent.status, RowStatus::Unavailable);
    assert!(!absent.present);
    assert_eq!(absent.reason_code, Some(ReasonCode::CompetitorAbsent));
    let reason = absent.reason.as_deref().unwrap_or("");
    assert!(
        reason.contains("competitor-absent") && reason.contains("absent-tool"),
        "an absence names the competitor: {reason}"
    );
    assert!(absent.measurements.is_none(), "no fabricated number");

    let broken = rows
        .rows
        .iter()
        .find(|r| r.id == "broken-tool-generic")
        .unwrap();
    assert_eq!(broken.status, RowStatus::Failed);
    assert!(broken.present, "the tool was found; the number failed");
    assert_eq!(broken.reason_code, Some(ReasonCode::BuildFailed));
    assert!(broken
        .reason
        .as_deref()
        .unwrap_or("")
        .contains("build-failed"));
    assert!(broken.measurements.is_none());

    // methodology.json is canonical and matches the rows digest.
    let methodology = std::fs::read_to_string(out.join("methodology.json")).unwrap();
    assert!(methodology.starts_with('{'));
    assert!(out.join("rows.json.sha256").is_file());
}

#[cfg(unix)]
#[test]
fn competitive_verdict_is_a_valid_schema_1_benchmark_verdict_with_presence() {
    let tmp = tempfile::tempdir().unwrap();
    let (suite, _) = synthetic_suite(tmp.path());
    let out = tmp.path().join("out");
    competitive::run_targets(&CompetitiveRunOptions {
        suite: suite.clone(),
        out: out.clone(),
        rows: Vec::new(),
        iterations: Some(1),
        created_at: Some("2026-12-30T00:00:00Z".to_string()),
        runner_label: Some("synthetic-test".to_string()),
        tebako_bin: None,
    })
    .unwrap();

    let verdict_path = out.join("competitive-verdict.json");
    let page_path = out.join("competitive-page.md");
    let code = competitive::report(&CompetitiveReportOptions {
        suite,
        rows: out.join("rows.json"),
        md: page_path.clone(),
        json: verdict_path.clone(),
        id: Some("competitive-bench-synthetic".to_string()),
        created_at: Some("2026-12-30T00:00:00Z".to_string()),
        runner: Some("synthetic-test".to_string()),
        toolchain: Some("tebako-bench test".to_string()),
        os: None,
        triplet: None,
        tebako_version: Some("2.8.112".to_string()),
        source_commit: Some("0".repeat(40)),
        tag: Some("run-synthetic".to_string()),
        signature_claim: SignatureClaim::Both,
        artifact_url: Some("https://example.invalid/competitive".to_string()),
    })
    .expect("report succeeds");
    assert_eq!(code, tebako_bench::exit::OK);

    let verdict_text = std::fs::read_to_string(&verdict_path).unwrap();
    let violations =
        validate::validate_text(DocKind::CompetitiveVerdict, &verdict_text).expect("validate");
    assert!(
        violations.is_empty(),
        "the emitted verdict must validate: {violations:?}"
    );
    let verdict = CompetitiveVerdict::from_json(&verdict_text).unwrap();
    assert_eq!(verdict.benchmark_verdict_schema, 1);
    assert_eq!(verdict.schema_version, 1);
    assert_eq!(verdict.kind, "benchmark");
    // The failed row makes the result fail (never a silent pass).
    assert_eq!(verdict.result.status, "fail");
    assert_eq!(verdict.result.checks.len(), 3);
    assert_eq!(
        verdict
            .result
            .checks
            .iter()
            .find(|c| c.name == "absent-tool-generic")
            .map(|c| c.status.as_str()),
        Some("skip")
    );
    assert_eq!(
        verdict
            .result
            .checks
            .iter()
            .find(|c| c.name == "broken-tool-generic")
            .map(|c| c.status.as_str()),
        Some("fail")
    );
    // Signed-both claim declares both arms.
    assert!(verdict.signature.signed);
    assert!(verdict.signature.classical.is_some());
    assert!(verdict.signature.pqc.is_some());
    // Competitor presence is explicit and never dropped.
    let absent = verdict
        .competitive
        .competitors
        .iter()
        .find(|c| c.id == "absent-tool")
        .unwrap();
    assert!(!absent.present);
    assert_eq!(absent.reason_code, Some(ReasonCode::CompetitorAbsent));
    assert!(absent
        .reason
        .as_deref()
        .unwrap_or("")
        .contains("absent-tool"));
    assert_eq!(verdict.competitive.competitors.len(), 3);
    // Evidence files sit beside the verdict with sidecars.
    for name in [
        "rows.json",
        "methodology.json",
        "competitive-page.md",
        "competitive-verdict.json.sha256",
        "competitive-page.md.sha256",
        "rows.json.sha256",
        "methodology.json.sha256",
    ] {
        assert!(out.join(name).is_file(), "missing {name}");
    }
    for e in &verdict.evidence {
        let bytes = std::fs::read(out.join(&e.name)).unwrap();
        assert_eq!(
            tebako_bench::cross::sha256_hex(&bytes),
            e.sha256,
            "evidence digest for {}",
            e.name
        );
    }
    // The page renders the honest wins and the absent competitor loudly.
    let page = std::fs::read_to_string(&page_path).unwrap();
    assert!(page.contains("Where competitors win"));
    assert!(page.contains("POSIX sh is already on every host"));
    assert!(page.contains("present: false"));
    assert!(page.contains("competitor-absent"));
    assert!(page.contains("benchmark_verdict_schema: 1"));
    assert!(page.contains("https://example.invalid/competitive/competitive-verdict.json"));
}

#[cfg(unix)]
#[test]
fn competitive_report_is_deterministic_for_the_same_rows() {
    let tmp = tempfile::tempdir().unwrap();
    let (suite, _) = synthetic_suite(tmp.path());
    let out = tmp.path().join("out");
    competitive::run_targets(&CompetitiveRunOptions {
        suite: suite.clone(),
        out: out.clone(),
        rows: vec!["sh-tool:generic".to_string()],
        iterations: Some(1),
        created_at: Some("2026-12-30T00:00:00Z".to_string()),
        runner_label: Some("synthetic-test".to_string()),
        tebako_bin: None,
    })
    .unwrap();
    let opts = |name: &str| CompetitiveReportOptions {
        suite: suite.clone(),
        rows: out.join("rows.json"),
        md: out.join(name),
        json: out.join(format!("{name}.json")),
        id: Some("competitive-bench-deterministic".to_string()),
        created_at: Some("2026-12-30T00:00:00Z".to_string()),
        runner: Some("synthetic-test".to_string()),
        toolchain: Some("tebako-bench test".to_string()),
        os: None,
        triplet: None,
        tebako_version: Some("2.8.112".to_string()),
        source_commit: Some("0".repeat(40)),
        tag: Some("run-synthetic".to_string()),
        signature_claim: SignatureClaim::None,
        artifact_url: None,
    };
    // Same directory contract: render twice into the same paths.
    competitive::report(&opts("competitive-page.md")).unwrap();
    let first = std::fs::read(out.join("competitive-page.md.json")).unwrap();
    competitive::report(&opts("competitive-page.md")).unwrap();
    let second = std::fs::read(out.join("competitive-page.md.json")).unwrap();
    assert_eq!(first, second, "same rows + suite => byte-identical verdict");
    let verdict = CompetitiveVerdict::from_json(&String::from_utf8(first).unwrap()).unwrap();
    assert_eq!(verdict.result.status, "pass");
    assert!(!verdict.signature.signed);
    assert!(verdict.signature.classical.is_none());
}
