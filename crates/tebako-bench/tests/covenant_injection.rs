//! The covenant 2.0 injection proof (tebako#1448): the authored
//! `benchmarks/covenant.yaml` carries the raised parity bounds and the new
//! axes, the evaluator accepts a reading at each bound and a synthesized
//! 10% regression trips each raised / new axis, the PLANNED rows validate
//! and never gate, and the producers the new axes name exist in
//! `benchmarks/suite-runtime.yaml`.

use std::path::PathBuf;

use tebako_bench::covenant::{
    evaluate, Cell, CellSource, Comparison, CovenantFile, Measure, MetricsFile, Shape, State,
};
use tebako_bench::result::RunMode;
use tebako_bench::suite::SuiteFile;
use tebako_bench::validate::{self, DocKind};

fn repo_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(name)
}

fn authored_covenant() -> CovenantFile {
    CovenantFile::load(&repo_path("benchmarks/covenant.yaml"))
        .expect("benchmarks/covenant.yaml parses and passes its checks")
}

fn cell<'a>(cov: &'a CovenantFile, id: &str) -> &'a Cell {
    cov.cells
        .iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("covenant.yaml declares the gated cell {id}"))
}

fn source_of<'a>(cov: &'a CovenantFile, id: &str) -> &'a CellSource {
    cell(cov, id)
        .source
        .as_ref()
        .unwrap_or_else(|| panic!("cell {id} carries a source"))
}

fn metrics(pairs: &[(&str, f64)]) -> MetricsFile {
    MetricsFile {
        schema_version: 1,
        release: Some("v2.9.99-covenant2-proof".to_string()),
        metrics: pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        witness: Default::default(),
    }
}

#[test]
fn covenant_2_0_raises_the_published_bounds_and_keeps_the_fail_safe_caps() {
    let cov = authored_covenant();

    // Raised parity bounds (tebako#1448).
    let cpu = cell(&cov, "steady.cpu.throughput");
    assert_eq!(cpu.comparison, Comparison::Ge);
    assert!(
        (cpu.bound - 0.85).abs() < 1e-12,
        "steady CPU >= 0.85x native"
    );
    let io = cell(&cov, "steady.io.throughput");
    assert_eq!(io.comparison, Comparison::Ge);
    assert!((io.bound - 0.7).abs() < 1e-12, "steady IO >= 0.7x native");

    // First-response parity per runtime class: <= 1.25x the same runtime's
    // native interpreter on the same host (the worst-of aggregate bounds
    // every class at 1.25x its own native arm).
    for (id, mode) in [
        ("first-response.cold.ratio", RunMode::Cold),
        ("first-response.warm.ratio", RunMode::Warm),
    ] {
        let c = cell(&cov, id);
        assert_eq!(c.comparison, Comparison::Le, "{id} is a le bound");
        assert!((c.bound - 1.25).abs() < 1e-12, "{id} is 1.25x native");
        assert_eq!(c.unit.as_deref(), Some("ratio-to-native"), "{id} unit");
        let s = source_of(&cov, id);
        assert_eq!(s.shape, Shape::Ratio, "{id} reads the ratio shape");
        assert_eq!(s.measure, Measure::Wall, "{id} rides the wall measure");
        assert_eq!(s.mode, mode, "{id} mode");
        assert_eq!(s.workloads, vec!["-boot".to_string()], "{id} selects -boot");
        assert_eq!(s.target, "tebako-", "{id} target prefix");
        assert!(
            s.baseline.is_none(),
            "{id} divides by the declared baseline"
        );
    }

    // The absolute fail-safe caps are KEPT (max wall / max bytes guards).
    for id in [
        "first-response.cold.median",
        "first-response.warm.median",
        "boot-to-entry.cold.median",
        "boot-to-entry.warm.median",
    ] {
        let c = cell(&cov, id);
        assert_eq!(c.comparison, Comparison::Le, "{id} fail-safe cap");
        assert!((c.bound - 3.0).abs() < 1e-12, "{id} keeps its 3.0 s cap");
    }
    let rss = cell(&cov, "memory.rss.peak");
    assert_eq!(rss.comparison, Comparison::Le);
    assert_eq!(rss.unit.as_deref(), Some("bytes"));
    assert_eq!(
        rss.bound, 671_088_640.0,
        "the max-bytes fail-safe guard stays"
    );

    // Every gated bound is finite; the evaluator holds no bound constants
    // (the authored document is the one owner).
    for c in &cov.cells {
        assert!(c.bound.is_finite(), "bound of {} is finite", c.id);
    }
}

#[test]
fn the_concurrency_axis_is_a_first_class_gate_row() {
    let cov = authored_covenant();
    let c = cell(&cov, "concurrency.statloop16.median");
    assert_eq!(c.comparison, Comparison::Le);
    let s = source_of(&cov, "concurrency.statloop16.median");
    assert_eq!(s.workloads, vec!["-statloop16".to_string()]);
    assert_eq!(s.target, "tebako-");
    assert_eq!(s.mode, RunMode::Warm);
    assert_eq!(s.shape, Shape::Ratio);
    // The single-way cell does not match the 16-thread legs (ends_with).
    let single = source_of(&cov, "filesystem.stat.median");
    assert!(
        !single
            .workloads
            .iter()
            .any(|w| "ruby-statloop16".ends_with(w)),
        "the -statloop selector must not swallow -statloop16"
    );
}

#[test]
fn a_ten_percent_regression_trips_each_raised_and_new_axis() {
    let cov = authored_covenant();

    // Each axis at its bound (a reading exactly at the bound passes) and
    // the factor a 10% regression applies: throughput cells (<) drop by
    // 0.90, cost/ratio cells (>) rise by 1.10.
    let axes = [
        ("steady.cpu.throughput", 0.85, 0.90),
        ("steady.io.throughput", 0.7, 0.90),
        ("first-response.cold.ratio", 1.25, 1.10),
        ("first-response.warm.ratio", 1.25, 1.10),
        ("concurrency.statloop16.median", 26.0, 1.10),
    ];

    let at_bound: Vec<(&str, f64)> = axes.iter().map(|(id, bound, _)| (*id, *bound)).collect();
    let passing = metrics(&at_bound);
    let clean = evaluate(&cov, &passing, None);
    assert_eq!(
        clean.verdict, "pass",
        "a reading at each bound satisfies the comparison"
    );
    for (id, ..) in &axes {
        let v = clean.cells.iter().find(|c| c.id == *id).unwrap();
        assert_eq!(v.state, State::Pass, "{id} at its bound passes");
    }

    for (id, _, factor) in axes {
        let r = evaluate(&cov, &passing, Some((id, factor)));
        assert_eq!(
            r.verdict, "fail",
            "{id} must trip the gate at a 10% regression (factor {factor})"
        );
        let tripped: Vec<&str> = r
            .cells
            .iter()
            .filter(|c| c.state == State::Over)
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(tripped, vec![id], "exactly the injected axis trips");
        let v = r.cells.iter().find(|c| c.id == id).unwrap();
        assert!(v.injected.is_some(), "{id} records its pre-injection value");
    }

    // The injection is axis-scoped: a key matching no cell leaves every
    // cell at its passing reading.
    let untouched = evaluate(&cov, &passing, Some(("no-such-axis", 0.10)));
    assert_eq!(untouched.verdict, "pass");
}

#[test]
fn planned_rows_validate_under_the_schema_card_and_never_gate() {
    let cov = authored_covenant();

    // The covenant 2.0 axis rows are PLANNED (no measured baseline exists).
    let expected = [
        "boot-bytes.lazy.median",
        "concurrency.scaling16.ratio",
        "update-bytes.delta.share",
        "store-size.store.bytes",
        "mmap-heavy.read.ratio",
        "first-response.cold.median.java",
        "first-response.cold.median.python",
        "first-response.cold.median.ruby",
        "first-response.cold.median.node",
        "first-response.cold.median.dotnet",
    ];
    for id in expected {
        let row = cov
            .planned
            .iter()
            .find(|p| p.id == id)
            .unwrap_or_else(|| panic!("covenant.yaml declares the planned row {id}"));
        assert!(
            !row.acceptance.trim().is_empty(),
            "{id} has acceptance text"
        );
        assert!(
            row.acceptance.contains("TO BE CALIBRATED") || row.acceptance.contains("PLANNED"),
            "{id} is honest that no bound is calibrated yet: {}",
            row.acceptance
        );
    }

    // The per-runtime first-response rows carry the covenant 2.0 shape:
    // the 1.25x-native parity bound recorded in the acceptance text, with
    // no invented number.
    for id in [
        "first-response.cold.median.java",
        "first-response.cold.median.python",
        "first-response.cold.median.ruby",
        "first-response.cold.median.node",
        "first-response.cold.median.dotnet",
    ] {
        let row = cov.planned.iter().find(|p| p.id == id).unwrap();
        assert!(
            row.acceptance.contains("1.25x"),
            "{id} records the 1.25x-native covenant 2.0 bound: {}",
            row.acceptance
        );
    }

    // The update-bytes row records the <= 20 % delta-share acceptance.
    let update = cov
        .planned
        .iter()
        .find(|p| p.id == "update-bytes.delta.share")
        .unwrap();
    assert!(
        update.acceptance.contains("20 %"),
        "the update-bytes row records the 20 % delta-share acceptance: {}",
        update.acceptance
    );

    // A planned row whose producer is a dashboard selection carries the
    // source; a producer on another channel omits it and names the channel.
    let mmap = cov
        .planned
        .iter()
        .find(|p| p.id == "mmap-heavy.read.ratio")
        .unwrap();
    let mmap_source = mmap.source.as_ref().expect("mmap-heavy dashboard source");
    assert_eq!(mmap_source.workloads, vec!["-mmap".to_string()]);
    assert_eq!(mmap_source.shape, Shape::Ratio);
    for id in [
        "boot-bytes.lazy.median",
        "update-bytes.delta.share",
        "store-size.store.bytes",
    ] {
        let row = cov.planned.iter().find(|p| p.id == id).unwrap();
        assert!(
            row.source.is_none(),
            "{id} has no dashboard producer and must not invent a source"
        );
        assert!(row.note.is_some(), "{id} names its producer channel");
    }

    // The evaluator skips the planned list: metrics keyed by planned ids
    // (even absurd ones) never appear in the verdict and never gate.
    let absurd: Vec<(&str, f64)> = expected.iter().map(|id| (*id, 1.0e12)).collect();
    let report = evaluate(&cov, &metrics(&absurd), None);
    for id in expected {
        assert!(
            !report.cells.iter().any(|c| c.id == id),
            "planned row {id} must never appear in the verdict"
        );
    }
    assert_eq!(report.verdict, "pass", "planned rows never gate");
    assert!(report.passes());
}

#[test]
fn the_new_axes_producers_exist_in_the_runtime_suite() {
    let text = std::fs::read_to_string(repo_path("benchmarks/suite-runtime.yaml"))
        .expect("benchmarks/suite-runtime.yaml readable");
    // Validate against the suite's embedded JSON Schema + model gates.
    let violations = validate::validate_text(DocKind::Suite, &text).expect("schema gate runs");
    assert!(
        violations.is_empty(),
        "suite-runtime.yaml must be VALID, violations: {violations:?}"
    );
    let suite = SuiteFile::from_yaml(&text).expect("suite-runtime.yaml parses");
    let workloads: Vec<&str> = suite.workloads.iter().map(|w| w.id.as_str()).collect();
    let targets: Vec<&str> = suite.targets.iter().map(|t| t.id.as_str()).collect();

    // The producers the new covenant axes select.
    for workload in ["ruby-statloop16", "python-statloop16", "python-mmap"] {
        assert!(
            workloads.contains(&workload),
            "suite-runtime.yaml declares the workload {workload} (got {workloads:?})"
        );
    }
    for target in [
        "on-system-ruby",
        "on-system-python",
        "on-system-java",
        "tebako-ruby",
        "tebako-python",
        "tebako-java",
        "extract-ruby",
    ] {
        assert!(
            targets.contains(&target),
            "suite-runtime.yaml declares the target {target} (got {targets:?})"
        );
    }

    // The per-runtime planned rows name targets: the three shipping
    // engines exist in the suite; node and dotnet are declared gaps.
    let cov = authored_covenant();
    for (id, target) in [
        ("first-response.cold.median.java", "tebako-java"),
        ("first-response.cold.median.python", "tebako-python"),
        ("first-response.cold.median.ruby", "tebako-ruby"),
    ] {
        let row = cov.planned.iter().find(|p| p.id == id).unwrap();
        let source = row.source.as_ref().unwrap();
        assert_eq!(source.target, target, "{id} source target");
        assert!(
            targets.contains(&target),
            "{id} target {target} is in the suite"
        );
    }
    for (id, target) in [
        ("first-response.cold.median.node", "tebako-node"),
        ("first-response.cold.median.dotnet", "tebako-dotnet"),
    ] {
        let row = cov.planned.iter().find(|p| p.id == id).unwrap();
        assert_eq!(row.source.as_ref().unwrap().target, target);
        assert!(
            !targets.contains(&target),
            "{id} stays a declared gap: {target} has no suite target yet"
        );
    }
}

fn dash_cell(
    workload: &str,
    target: &str,
    mode: RunMode,
    median_wall_s: f64,
) -> tebako_bench::report::DashboardCell {
    tebako_bench::report::DashboardCell {
        workload: workload.to_string(),
        target: target.to_string(),
        mode,
        n: 5,
        median_wall_s,
        min_wall_s: median_wall_s,
        max_wall_s: median_wall_s,
        stdev_wall_s: None,
        mean_wall_s: median_wall_s,
        median_first_output_s: None,
        median_cpu_s: median_wall_s,
        median_peak_rss_bytes: 10,
        speedup_vs_v1: None,
        paired_ratio_vs_baseline: None,
    }
}

#[test]
fn the_gated_parity_rows_are_produced_from_a_dashboard() {
    use tebako_bench::covenant::produce;
    use tebako_bench::report::{Dashboard, DashboardTriplet};

    let cov = authored_covenant();
    // The runtime suite's warm boot legs: ruby tebako 0.50 s vs native
    // 0.40 s (ratio 1.25), java tebako 1.50 s vs native 1.00 s (ratio
    // 1.5 — the worst leg). No cold on-system cell (the named gap, spec
    // 27 §10.3).
    let dash = Dashboard {
        suite: "runtime-on-system-vs-tebako".to_string(),
        generated_by: "test".to_string(),
        baseline: Some(tebako_bench::result::Baseline {
            target: "on-system".to_string(),
            label: "on-system".to_string(),
        }),
        notes: Vec::new(),
        triplets: vec![DashboardTriplet {
            triplet: "macos-arm64".to_string(),
            runner: tebako_bench::result::RunnerMeta {
                runs_on: "macos-15".to_string(),
                arch: "arm64".to_string(),
                cpus: 10,
                ram_bytes: 32 * 1024 * 1024 * 1024,
                image_os: Some("macos15".to_string()),
                image_version: Some("20261111.127".to_string()),
            },
            versions: Default::default(),
            cells: vec![
                dash_cell("ruby-boot", "on-system-ruby", RunMode::Warm, 0.40),
                dash_cell("ruby-boot", "tebako-ruby", RunMode::Warm, 0.50),
                dash_cell("java-boot", "on-system-java", RunMode::Warm, 1.00),
                dash_cell("java-boot", "tebako-java", RunMode::Warm, 1.50),
                dash_cell("ruby-boot", "tebako-ruby", RunMode::Cold, 0.60),
                dash_cell("ruby-statloop16", "on-system-ruby", RunMode::Warm, 0.20),
                dash_cell("ruby-statloop16", "tebako-ruby", RunMode::Warm, 2.00),
            ],
            unavailable: Vec::new(),
            failed: Vec::new(),
        }],
    };

    let m = produce(&cov, &[dash], Some("v2.9.99-proof"), None);
    let warm = m
        .metrics
        .get("first-response.warm.ratio")
        .copied()
        .expect("the warm ratio cell is produced from the boot legs");
    assert!(
        (warm - 1.5).abs() < 1e-9,
        "worst leg is java's 1.50 s / 1.00 s = 1.5 (got {warm})"
    );
    let concurrency = m
        .metrics
        .get("concurrency.statloop16.median")
        .copied()
        .expect("the 16-way cell is produced from the -statloop16 legs");
    assert!(
        (concurrency - 10.0).abs() < 1e-9,
        "2.00 / 0.20 = 10.0 (got {concurrency})"
    );
    assert!(
        !m.metrics.contains_key("first-response.cold.ratio"),
        "the cold ratio answers absent with no on-system cold arm — never an invented ratio"
    );
    // The gated rows the run did not carry answer absent at evaluation.
    let report = evaluate(&cov, &m, None);
    let cold = report
        .cells
        .iter()
        .find(|c| c.id == "first-response.cold.ratio")
        .unwrap();
    assert_eq!(cold.state, State::Absent);
}
