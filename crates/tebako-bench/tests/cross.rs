//! Cross-system benchmark tests (spec 27 §12, tebako#1344): the authored
//! systems.yaml passes both validation gates, the canonical methodology
//! digest is byte-identical across runs, the row runner exercises the
//! native hello fixture end-to-end, the report is a validating spec 47
//! verdict with evidence/sidecars, unavailable and failed rows are loud
//! gaps (never passes), and the documented `run.sh` command reproduces a
//! row into one output directory.

#![cfg_attr(not(unix), allow(unused_imports, dead_code))]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use tebako_bench::cross::{
    self, CrossReport, CrossRow, CrossRowsFile, CrossSuite, DaemonVmDeclaration, Declarations,
    DiskSpec, FeatureDeclaration, HonestWin, Mechanism, Methodology, OfflineStatus, ReportOptions,
    ReproStatus, ReproducibilityDeclaration, RowStatus, RowVersions, RunOptions, SignatureClaim,
    SignatureStatus, Target, WorkloadFixture,
};
use tebako_bench::validate::{self, DocKind};

fn repo_path(name: &str) -> PathBuf {
    PathBuf::from(format!("{}/../../{name}", env!("CARGO_MANIFEST_DIR")))
}

fn repo_text(name: &str) -> String {
    let path = repo_path(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn systems_suite() -> CrossSuite {
    CrossSuite::from_yaml(&repo_text("benchmarks/cross-system/systems.yaml"))
        .expect("systems.yaml parses")
}

fn decls() -> Declarations {
    Declarations {
        daemon_vm: DaemonVmDeclaration {
            required: false,
            note: "no daemon or VM".to_string(),
        },
        jail: FeatureDeclaration {
            included: false,
            note: "no isolation".to_string(),
        },
        signing: FeatureDeclaration {
            included: false,
            note: "no signing layer".to_string(),
        },
        reproducibility: ReproducibilityDeclaration {
            supported: true,
            note: "fixture-level determinism".to_string(),
        },
    }
}

fn method() -> Methodology {
    Methodology {
        version: 1,
        cold_start_warm_cache: "median wall".to_string(),
        disk_size: "bytes".to_string(),
        peak_rss: "bytes".to_string(),
        offline_run: "exit 0 under closed proxy".to_string(),
        signature_verification: "seconds".to_string(),
        reproducibility: "two-run digest".to_string(),
        measurement: "in-process sampler".to_string(),
        iterations: 1,
        timeout_s: 30,
    }
}

#[test]
fn cross_schemas_compile_and_authored_suite_validates() {
    for (name, text) in [
        ("cross-suite", validate::CROSS_SUITE_SCHEMA),
        ("cross-rows", validate::CROSS_ROWS_SCHEMA),
        ("cross-report", validate::CROSS_REPORT_SCHEMA),
    ] {
        let schema: serde_json::Value =
            serde_json::from_str(text).unwrap_or_else(|e| panic!("{name} schema json: {e}"));
        jsonschema::validator_for(&schema)
            .unwrap_or_else(|e| panic!("{name} schema compiles: {e}"));
    }

    let text = repo_text("benchmarks/cross-system/systems.yaml");
    let violations =
        validate::validate_text(DocKind::CrossSuite, &text).expect("systems.yaml: operational");
    assert!(
        violations.is_empty(),
        "benchmarks/cross-system/systems.yaml must be VALID, violations: {violations:?}"
    );

    let suite = CrossSuite::from_yaml(&text).expect("suite parses");
    assert_eq!(suite.schema_version, 1);
    assert_eq!(suite.methodology.version, 1);
    for mech in [
        "native", "tebako", "docker", "nix", "uv", "npm", "bun", "conda",
    ] {
        assert!(
            suite.mechanisms.contains_key(mech),
            "missing mechanism '{mech}'"
        );
    }
    assert_eq!(suite.workloads.len(), 5);
    assert!(
        !suite.honest_wins.is_empty(),
        "honest losses must be recorded"
    );
    assert!(!suite.tebako_wins.is_empty());
    assert!(
        suite
            .targets
            .iter()
            .any(|t| t.selector() == "native:hello-runtime"),
        "the reference hello row must exist"
    );
    // The canonical methodology bytes + digest are stable across parses.
    let digest_a = cross::methodology_digest(&suite.methodology);
    let digest_b = cross::methodology_digest(&systems_suite().methodology);
    assert_eq!(digest_a, digest_b);
    assert_eq!(digest_a.len(), 64);
    let pretty = cross::methodology_pretty(&suite.methodology);
    assert!(pretty.ends_with('\n'));
    let parsed: serde_json::Value = serde_json::from_str(&pretty).expect("methodology JSON parses");
    assert_eq!(parsed["version"], 1);
}

#[test]
fn cross_suite_semantic_violations_are_named() {
    let mut suite = systems_suite();
    suite.targets.push(suite.targets[0].clone());
    let joined = suite.semantic_violations().join("\n");
    assert!(joined.contains("duplicate row"), "got: {joined}");

    let mut suite = systems_suite();
    suite.targets[0].mechanism = "no-such-mechanism".to_string();
    let joined = suite.semantic_violations().join("\n");
    assert!(joined.contains("unknown mechanism"), "got: {joined}");

    let mut suite = systems_suite();
    suite.mechanisms.get_mut("tebako").unwrap().pin = None;
    for target in &mut suite.targets {
        if target.mechanism == "tebako" {
            target.pin = None;
        }
    }
    let joined = suite.semantic_violations().join("\n");
    assert!(joined.contains("no pin"), "got: {joined}");

    // The validate gate surfaces the semantic rule too.
    let yaml = serde_norway::to_string(&suite).expect("suite renders");
    let violations = validate::validate_text(DocKind::CrossSuite, &yaml).expect("operational");
    assert!(
        violations
            .iter()
            .any(|v| v.starts_with("semantic:") && v.contains("pin")),
        "validate must report the semantic pin rule, got: {violations:?}"
    );
}

fn synthetic_suite(dir: &Path) -> CrossSuite {
    let fixture = dir.join("fixtures/ok");
    std::fs::create_dir_all(&fixture).unwrap();
    std::fs::write(fixture.join("hello.sh"), "#!/bin/sh\nprintf 'ok\\n'\n").unwrap();

    let mut mechanisms = BTreeMap::new();
    mechanisms.insert(
        "ok".to_string(),
        Mechanism {
            label: "ok mechanism".to_string(),
            probe: Vec::new(),
            version_cmd: vec![
                "sh".to_string(),
                "-c".to_string(),
                "printf 'ok-1'".to_string(),
            ],
            pin: Some("ok-1".to_string()),
            declarations: decls(),
        },
    );
    mechanisms.insert(
        "missing".to_string(),
        Mechanism {
            label: "missing mechanism".to_string(),
            probe: vec!["definitely-not-a-real-binary-xyz-1344".to_string()],
            version_cmd: vec![
                "sh".to_string(),
                "-c".to_string(),
                "printf 'm-1'".to_string(),
            ],
            pin: Some("m-1".to_string()),
            declarations: decls(),
        },
    );
    mechanisms.insert(
        "badver".to_string(),
        Mechanism {
            label: "bad version mechanism".to_string(),
            probe: Vec::new(),
            version_cmd: vec![
                "sh".to_string(),
                "-c".to_string(),
                "printf 'v2'".to_string(),
            ],
            pin: Some("v1".to_string()),
            declarations: decls(),
        },
    );

    let mut workloads = BTreeMap::new();
    workloads.insert(
        "hello".to_string(),
        WorkloadFixture {
            description: "synthetic hello".to_string(),
            fixture: "fixtures/ok".to_string(),
        },
    );

    let command = vec!["sh".to_string(), "{fixture}/hello.sh".to_string()];
    let target = |mech: &str| Target {
        mechanism: mech.to_string(),
        workload: "hello".to_string(),
        pin: None,
        probe: None,
        version_cmd: None,
        prepare: Vec::new(),
        command: command.clone(),
        offline_command: None,
        disk: Some(DiskSpec {
            artifact_paths: vec!["{fixture}/hello.sh".to_string()],
            installed_paths: Vec::new(),
            artifact_command: None,
            installed_command: None,
        }),
        signature_verify: None,
        reproducibility: None,
        notes: None,
    };

    CrossSuite {
        schema_version: 1,
        name: "cross-synthetic".to_string(),
        methodology: method(),
        honest_wins: vec![HonestWin {
            winner: "docker".to_string(),
            aspect: "kernel isolation".to_string(),
            detail: "namespaces and cgroups".to_string(),
        }],
        tebako_wins: vec![HonestWin {
            winner: "tebako".to_string(),
            aspect: "single file".to_string(),
            detail: "no daemon".to_string(),
        }],
        mechanisms,
        workloads,
        targets: vec![target("ok"), target("missing"), target("badver")],
    }
}

#[test]
fn cross_rows_validation_rules() {
    let suite = systems_suite();
    let digest = cross::methodology_digest(&suite.methodology);
    let row = CrossRow {
        id: "native-hello-runtime".to_string(),
        mechanism: "native".to_string(),
        workload: "hello-runtime".to_string(),
        status: RowStatus::Ok,
        reason: None,
        versions: RowVersions {
            mechanism_label: "native host".to_string(),
            pin: "POSIX sh".to_string(),
            observed: "POSIX sh".to_string(),
        },
        methodology_sha256: digest.clone(),
        declarations: decls(),
        rerun: "benchmarks/cross-system/run.sh --row native:hello-runtime --out out/x".to_string(),
        measurements: Some(cross::Measurements {
            cold_start_warm_cache_s: 0.01,
            iterations: 1,
            artifact_disk_bytes: Some(10),
            installed_disk_bytes: Some(10),
            peak_rss_bytes: 1024,
            offline_run: cross::OfflineOutcome {
                status: OfflineStatus::Pass,
                detail: "exit 0".to_string(),
            },
            signature_verify: cross::SignatureVerifyOutcome {
                status: SignatureStatus::Unsupported,
                seconds: None,
                detail: "no signing layer".to_string(),
            },
            reproducibility: cross::ReproducibilityOutcome {
                status: ReproStatus::Reproduced,
                digest: Some("a".repeat(64)),
                detail: "two identical runs".to_string(),
            },
        }),
        notes: Vec::new(),
    };
    let rows = CrossRowsFile {
        schema_version: 1,
        suite: suite.name.clone(),
        methodology: suite.methodology.clone(),
        methodology_sha256: digest.clone(),
        generated_at: "2026-12-28T00:00:00Z".to_string(),
        runner: cross::CrossRunner {
            runs_on: "test".to_string(),
            os: "linux".to_string(),
            arch: "x86_64".to_string(),
            cpus: 2,
            ram_bytes: 1024,
            image_os: None,
            image_version: None,
        },
        rows: vec![row.clone()],
    };
    let text = rows.to_json().expect("rows render");
    let violations = validate::validate_text(DocKind::CrossRows, &text).expect("operational");
    assert!(violations.is_empty(), "valid rows: {violations:?}");

    // A failed row without a reason is refused by both gates.
    let mut bad = rows.clone();
    bad.rows[0].status = RowStatus::Failed;
    bad.rows[0].measurements = None;
    bad.rows[0].reason = None;
    let text = bad.to_json().expect("rows render");
    let violations = validate::validate_text(DocKind::CrossRows, &text).expect("operational");
    let joined = violations.join("\n");
    assert!(joined.contains("loud reason"), "got: {joined}");

    // A methodology digest that disagrees with the embedded fields is refused.
    let mut bad = rows.clone();
    bad.methodology_sha256 = "0".repeat(64);
    bad.rows[0].methodology_sha256 = "0".repeat(64);
    let joined = bad.semantic_violations().join("\n");
    assert!(
        joined.contains("digest of the embedded methodology"),
        "got: {joined}"
    );
}

#[cfg(unix)]
fn run_native_hello(out: &Path) -> std::process::ExitStatus {
    let suite = repo_path("benchmarks/cross-system/systems.yaml");
    let status = Command::new(env!("CARGO_BIN_EXE_tebako-bench"))
        .args([
            "cross",
            "run",
            "--suite",
            suite.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--row",
            "native:hello-runtime",
            "--iterations",
            "1",
            "--created-at",
            "2026-12-28T00:00:00Z",
            "--runner",
            "test-runner",
        ])
        .status()
        .expect("spawn tebako-bench cross run");
    status
}

#[cfg(unix)]
#[test]
fn cross_run_is_byte_identical_across_runs() {
    let tmp = tempfile::tempdir().unwrap();
    let out_a = tmp.path().join("a");
    let out_b = tmp.path().join("b");
    assert!(run_native_hello(&out_a).success(), "first run must succeed");
    assert!(
        run_native_hello(&out_b).success(),
        "second run must succeed"
    );

    let method_a = std::fs::read(out_a.join("methodology.json")).unwrap();
    let method_b = std::fs::read(out_b.join("methodology.json")).unwrap();
    assert_eq!(
        method_a, method_b,
        "methodology.json must be byte-identical"
    );

    let rows_a_text = std::fs::read_to_string(out_a.join("rows.json")).unwrap();
    let rows_b_text = std::fs::read_to_string(out_b.join("rows.json")).unwrap();
    let rows_a = CrossRowsFile::from_json(&rows_a_text).expect("rows parse");
    let rows_b = CrossRowsFile::from_json(&rows_b_text).expect("rows parse");
    assert_eq!(rows_a.methodology_sha256, rows_b.methodology_sha256);
    assert_eq!(
        rows_a.methodology_sha256,
        cross::methodology_digest(&systems_suite().methodology)
    );
    assert_eq!(rows_a.rows.len(), 1);
    let row = &rows_a.rows[0];
    assert_eq!(row.id, "native-hello-runtime");
    assert_eq!(row.status, RowStatus::Ok, "reason: {:?}", row.reason);
    let m = row
        .measurements
        .as_ref()
        .expect("ok row carries measurements");
    assert_eq!(m.iterations, 1);
    assert_eq!(m.offline_run.status, OfflineStatus::Pass);
    assert_eq!(m.reproducibility.status, ReproStatus::Reproduced);
    assert!(m.artifact_disk_bytes.is_some());
    assert!(m.installed_disk_bytes.is_some());
    assert!(m.peak_rss_bytes > 0);
    assert!(row.rerun.contains("--row native:hello-runtime"));

    // The per-asset sidecar pins rows.json.
    let sidecar = std::fs::read_to_string(out_a.join("rows.json.sha256")).unwrap();
    let want = cross::parse_sidecar(&sidecar, "rows.json").expect("sidecar grammar");
    assert_eq!(want, cross::sha256_hex(rows_a_text.as_bytes()));

    // The rows document re-enters the validation gates cleanly.
    let violations =
        validate::validate_text(DocKind::CrossRows, &rows_a_text).expect("operational");
    assert!(violations.is_empty(), "rows.json invalid: {violations:?}");
}

#[cfg(unix)]
#[test]
fn cross_report_is_a_valid_signed_verdict_with_page_and_sidecars() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("run");
    assert!(run_native_hello(&out).success());

    let report_path = out.join("report.json");
    let page_path = out.join("report.md");
    let rows_path = out.join("rows.json");
    let rc = cross::report(&ReportOptions {
        suite: repo_path("benchmarks/cross-system/systems.yaml"),
        rows: rows_path.clone(),
        md: page_path.clone(),
        json: report_path.clone(),
        id: Some("cross-bench-test".to_string()),
        created_at: Some("2026-12-28T00:00:00Z".to_string()),
        runner: Some("test-runner".to_string()),
        toolchain: Some("rust test".to_string()),
        os: Some("linux".to_string()),
        triplet: Some("linux-gnu-x86_64".to_string()),
        tebako_version: Some("2.8.111".to_string()),
        source_commit: Some("0123456789abcdef0123456789abcdef01234567".to_string()),
        tag: Some("v2.8.111".to_string()),
        signature_claim: SignatureClaim::Classical,
        artifact_url: Some("https://example.test/artifacts".to_string()),
    })
    .unwrap_or_else(|e| panic!("cross report: {e}"));
    assert_eq!(rc, 0);

    let report_text = std::fs::read_to_string(&report_path).unwrap();
    let violations =
        validate::validate_text(DocKind::CrossReport, &report_text).expect("operational");
    assert!(violations.is_empty(), "report invalid: {violations:?}");
    let report = CrossReport::from_json(&report_text).expect("report parses");
    assert_eq!(report.kind, "benchmark");
    assert_eq!(report.id, "cross-bench-test");
    assert_eq!(report.result.status, "pass");
    assert_eq!(report.result.checks.len(), 1);
    assert_eq!(report.result.checks[0].status, "pass");
    assert_eq!(report.cross_system.rows.len(), 1);
    assert!(!report.cross_system.honest_wins.is_empty());
    assert!(report.signature.signed);
    assert!(report.signature.classical.is_some());
    assert!(report.cross_system.citation.report_url.is_some());

    // Evidence digests match the files beside the verdict.
    let page_bytes = std::fs::read(&page_path).unwrap();
    let rows_bytes = std::fs::read(&rows_path).unwrap();
    for ev in &report.evidence {
        let bytes = if ev.name == "report.md" {
            &page_bytes
        } else if ev.name == "rows.json" {
            &rows_bytes
        } else {
            panic!("unexpected evidence {}", ev.name);
        };
        assert_eq!(ev.sha256, cross::sha256_hex(bytes), "{}", ev.name);
    }

    // Every artifact has a per-asset sidecar; no aggregate SHA256SUMS.
    for name in ["report.json", "report.md", "rows.json"] {
        let sidecar = std::fs::read_to_string(out.join(format!("{name}.sha256"))).unwrap();
        let want = cross::parse_sidecar(&sidecar, name).expect("sidecar grammar");
        let bytes = std::fs::read(out.join(name)).unwrap();
        assert_eq!(want, cross::sha256_hex(&bytes), "{name} sidecar");
    }
    assert!(!out.join("SHA256SUMS").exists());

    let page = String::from_utf8(page_bytes).expect("page utf8");
    for needle in [
        "Cross-system benchmark report",
        &format!("sha256 `{}`", report.cross_system.methodology_sha256),
        "Where competitors win (honest losses)",
        "kernel isolation",
        "Where tebako wins",
        "Mechanism declarations",
        "benchmarks/cross-system/run.sh --row native:hello-runtime",
        "Version matrix",
        "No aggregate `SHA256SUMS`",
    ] {
        assert!(page.contains(needle), "page missing '{needle}':\n{page}");
    }
}

#[cfg(unix)]
#[test]
fn cross_unavailable_and_failed_rows_are_loud_gaps() {
    let tmp = tempfile::tempdir().unwrap();
    let suite_dir = tmp.path().join("suite");
    std::fs::create_dir_all(&suite_dir).unwrap();
    let suite = synthetic_suite(&suite_dir);
    let suite_path = suite_dir.join("systems.yaml");
    std::fs::write(
        &suite_path,
        serde_norway::to_string(&suite).expect("suite serializes"),
    )
    .unwrap();
    let violations = validate::validate_text(
        DocKind::CrossSuite,
        &std::fs::read_to_string(&suite_path).unwrap(),
    )
    .expect("operational");
    assert!(
        violations.is_empty(),
        "synthetic suite invalid: {violations:?}"
    );

    let out = tmp.path().join("out");
    let rc = cross::run_targets(&RunOptions {
        suite: suite_path.clone(),
        out: out.clone(),
        rows: Vec::new(),
        iterations: Some(1),
        created_at: Some("2026-12-28T00:00:00Z".to_string()),
        runner_label: Some("test-runner".to_string()),
    })
    .unwrap_or_else(|e| panic!("cross run: {e}"));
    assert_eq!(rc, 0, "the ok row makes the run exit 0");

    let rows_text = std::fs::read_to_string(out.join("rows.json")).unwrap();
    let rows = CrossRowsFile::from_json(&rows_text).unwrap();
    let status = |id: &str| {
        rows.rows
            .iter()
            .find(|r| r.id == id)
            .unwrap_or_else(|| panic!("missing row {id}"))
            .status
    };
    assert_eq!(status("ok-hello"), RowStatus::Ok);
    assert_eq!(status("missing-hello"), RowStatus::Unavailable);
    assert_eq!(status("badver-hello"), RowStatus::Failed);
    let missing = rows.rows.iter().find(|r| r.id == "missing-hello").unwrap();
    assert!(missing.reason.as_deref().unwrap().contains("unavailable"));
    let badver = rows.rows.iter().find(|r| r.id == "badver-hello").unwrap();
    assert!(badver.reason.as_deref().unwrap().contains("pin mismatch"));
    assert!(missing.measurements.is_none());
    assert!(badver.measurements.is_none());

    let report_path = out.join("report.json");
    let page_path = out.join("report.md");
    let rc = cross::report(&ReportOptions {
        suite: suite_path.clone(),
        rows: out.join("rows.json"),
        md: page_path.clone(),
        json: report_path.clone(),
        id: None,
        created_at: Some("2026-12-28T00:00:00Z".to_string()),
        runner: None,
        toolchain: None,
        os: None,
        triplet: None,
        tebako_version: None,
        source_commit: Some("0123456789abcdef0123456789abcdef01234567".to_string()),
        tag: Some("untagged".to_string()),
        signature_claim: SignatureClaim::None,
        artifact_url: None,
    })
    .unwrap_or_else(|e| panic!("cross report: {e}"));
    assert_eq!(rc, 0);

    let report_text = std::fs::read_to_string(&report_path).unwrap();
    let violations =
        validate::validate_text(DocKind::CrossReport, &report_text).expect("operational");
    assert!(violations.is_empty(), "report invalid: {violations:?}");
    let report = CrossReport::from_json(&report_text).unwrap();
    assert_eq!(
        report.result.status, "fail",
        "a failed row fails the report"
    );
    let check_status = |name: &str| {
        report
            .result
            .checks
            .iter()
            .find(|c| c.name == name)
            .unwrap_or_else(|| panic!("missing check {name}"))
            .status
            .clone()
    };
    assert_eq!(check_status("ok-hello"), "pass");
    assert_eq!(check_status("missing-hello"), "skip");
    assert_eq!(check_status("badver-hello"), "fail");
    // A skip is never counted as a pass; the page names both gaps loudly.
    let page = std::fs::read_to_string(&page_path).unwrap();
    assert!(page.contains("Skipped / unavailable rows"));
    assert!(page.contains("missing-hello") && page.contains("unavailable"));
    assert!(page.contains("Failed rows") && page.contains("badver-hello"));
    assert!(page.contains("NEVER counted as a pass"));
}

#[cfg(unix)]
#[test]
fn cross_report_requires_shared_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("run");
    assert!(run_native_hello(&out).success());
    let other = tmp.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    let err = cross::report(&ReportOptions {
        suite: repo_path("benchmarks/cross-system/systems.yaml"),
        rows: out.join("rows.json"),
        md: other.join("report.md"),
        json: out.join("report.json"),
        id: None,
        created_at: Some("2026-12-28T00:00:00Z".to_string()),
        runner: None,
        toolchain: None,
        os: None,
        triplet: None,
        tebako_version: None,
        source_commit: Some("0123456789abcdef0123456789abcdef01234567".to_string()),
        tag: Some("untagged".to_string()),
        signature_claim: SignatureClaim::None,
        artifact_url: None,
    })
    .expect_err("detached destinations must be refused");
    assert!(
        err.message.contains("share one directory"),
        "{}",
        err.message
    );
}

#[cfg(unix)]
#[test]
fn documented_run_sh_reproduces_one_row() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("out");
    let script = repo_path("benchmarks/cross-system/run.sh");
    let status = Command::new("bash")
        .arg(&script)
        .args([
            "--row",
            "native:hello-runtime",
            "--out",
            out.to_str().unwrap(),
            "--iterations",
            "1",
            "--created-at",
            "2026-12-28T00:00:00Z",
        ])
        .env("TEBAKO_BENCH_BIN", env!("CARGO_BIN_EXE_tebako-bench"))
        .status()
        .expect("spawn run.sh");
    assert!(status.success(), "run.sh must reproduce the row");

    for name in [
        "rows.json",
        "methodology.json",
        "report.md",
        "report.json",
        "rows.json.sha256",
        "report.md.sha256",
        "report.json.sha256",
    ] {
        assert!(out.join(name).is_file(), "missing {name}");
    }
    let rows_text = std::fs::read_to_string(out.join("rows.json")).unwrap();
    let rows = CrossRowsFile::from_json(&rows_text).unwrap();
    assert_eq!(rows.rows.len(), 1);
    assert_eq!(rows.rows[0].id, "native-hello-runtime");
    assert_eq!(rows.rows[0].status, RowStatus::Ok);
    assert_eq!(
        rows.methodology_sha256,
        cross::methodology_digest(&systems_suite().methodology),
        "methodology fields must be byte-identical across runs of systems.yaml"
    );
    let report_text = std::fs::read_to_string(out.join("report.json")).unwrap();
    let violations =
        validate::validate_text(DocKind::CrossReport, &report_text).expect("operational");
    assert!(violations.is_empty(), "report invalid: {violations:?}");
    let page = std::fs::read_to_string(out.join("report.md")).unwrap();
    assert!(page.contains("benchmarks/cross-system/run.sh --row native:hello-runtime"));
}

#[test]
fn row_selector_spelling() {
    let suite = systems_suite();
    let target = suite
        .targets
        .iter()
        .find(|t| t.mechanism == "docker" && t.workload == "hello-runtime")
        .expect("docker hello row");
    assert_eq!(target.selector(), "docker:hello-runtime");
    assert_eq!(target.row_id(), "docker-hello-runtime");
    assert!(target
        .rerun_command()
        .contains("--row docker:hello-runtime"));
}
