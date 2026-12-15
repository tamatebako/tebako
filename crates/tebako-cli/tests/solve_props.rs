//! The tree solver's property tests (spec 42 §4's laws, tebako#1163):
//!
//! - **core-consistent** — a returned assignment satisfies EVERY edge of
//!   the expanded closure (the seed edges and the chosen candidates' own
//!   edges), every chosen row exists in the candidate space as published
//!   (never withdrawn, published for the host it locks), and one name
//!   holds one version;
//! - **monotone** — a candidate superset never unsolves a solvable set,
//!   and with flat (dependency-free) requests it never downgrades the
//!   pick;
//! - **byte laws** — the lock round-trips byte-identically and the
//!   registry order never changes the answer;
//! - **named failure** — every refusal is a named class, never a bare
//!   error.
//!
//! The harness shape follows the workspace's proptest pattern
//! (tebako-resolve/tpkg `tests/props.rs`).

use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;
use tebako_cli::solve::{self, Edge, EdgeKind, SolveRequest};
use tebako_resolve::registry::Registry;

/// The host every request solves for.
const HOST: &str = "aarch64-macos";

/// Small pools, deliberately: collisions across edges and registries are
/// the interesting cases (one name required by several edges, one version
/// published by two documents — "1.0" and "1.0.0" included, so
/// equal-comparing spellings ride the deterministic tiebreak too).
const NAMES: &[&str] = &["alpha", "beta", "gamma", "delta"];
const VERSIONS: &[&str] = &["0.9", "1.0", "1.0.0", "1.1", "1.2.1", "2.0", "2.1", "3.0"];
const CONSTRAINTS: &[&str] = &[
    ">= 0",
    ">= 1.0",
    ">= 1.1, < 3.0",
    "< 2.0",
    "= 1.1",
    "!= 1.1",
    "~> 1.0",
    "~> 2.0",
    ">= 2.0, < 3.0",
];

/// One payload's rows as generated (the registry YAML is rendered from
/// these; the solver never sees anything but the parsed document).
#[derive(Debug, Clone)]
struct PayloadRows {
    name: String,
    kind: EdgeKind,
    versions: Vec<VersionRow>,
}

#[derive(Debug, Clone)]
struct VersionRow {
    version: String,
    withdrawn: bool,
    /// `platforms: universal` when true, a per-triplet map otherwise.
    universal: bool,
    /// Per-triplet rows only: the host is published (a row without the
    /// host is the platform-gap case).
    on_host: bool,
}

/// A generated problem: the base document, an EXTRA document (the
/// candidate-superset arm), the seed edges, and a closure map covering
/// every candidate key of BOTH documents (so a missing entry is never
/// the generated shape — that refusal has its own unit test).
#[derive(Debug, Clone)]
struct Problem {
    base: Vec<PayloadRows>,
    extra: Vec<PayloadRows>,
    seed: Vec<Edge>,
    closure: BTreeMap<String, Vec<Edge>>,
}

fn closure_key(kind: EdgeKind, name: &str, version: &str) -> String {
    format!("{kind} {name}@{version}")
}

fn arb_kind() -> impl Strategy<Value = EdgeKind> {
    prop::sample::select(vec![EdgeKind::Data, EdgeKind::Toolkit])
}

fn arb_version_row() -> impl Strategy<Value = VersionRow> {
    (
        prop::bool::weighted(0.15),
        prop::bool::weighted(0.25),
        prop::bool::weighted(0.75),
    )
        .prop_map(|(withdrawn, universal, on_host)| VersionRow {
            version: String::new(),
            withdrawn,
            universal,
            on_host,
        })
}

fn arb_payload() -> impl Strategy<Value = PayloadRows> {
    (
        prop::sample::select(NAMES),
        arb_kind(),
        prop::sample::subsequence(VERSIONS, 1..=3usize),
    )
        .prop_flat_map(|(name, kind, versions)| {
            let count = versions.len();
            prop::collection::vec(arb_version_row(), count).prop_map(move |rows| PayloadRows {
                name: name.to_string(),
                kind,
                versions: versions
                    .iter()
                    .zip(rows)
                    .map(|(version, row)| VersionRow {
                        version: version.to_string(),
                        ..row
                    })
                    .collect(),
            })
        })
}

/// A document's payloads: distinct names (the registry validation law),
/// one to four of them.
fn arb_registry_rows() -> impl Strategy<Value = Vec<PayloadRows>> {
    prop::collection::vec(arb_payload(), 1..=4).prop_map(|payloads| {
        let mut seen = BTreeSet::new();
        payloads
            .into_iter()
            .filter(|p| seen.insert(p.name.clone()))
            .collect()
    })
}

fn arb_edge() -> impl Strategy<Value = Edge> {
    (
        arb_kind(),
        prop::sample::select(NAMES),
        prop::sample::select(CONSTRAINTS),
    )
        .prop_map(|(kind, name, constraint)| Edge {
            kind,
            name: Some(name.to_string()),
            engine: None,
            implementation: None,
            constraint: constraint.to_string(),
            triplets: None,
            source: None,
        })
}

fn arb_problem() -> impl Strategy<Value = Problem> {
    (arb_registry_rows(), arb_registry_rows()).prop_flat_map(|(base, extra)| {
        let keys: Vec<String> = base
            .iter()
            .chain(extra.iter())
            .flat_map(|p| {
                p.versions
                    .iter()
                    .map(|v| closure_key(p.kind, &p.name, &v.version))
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let key_count = keys.len();
        (
            prop::collection::vec(arb_edge(), 1..=3),
            prop::collection::vec(prop::collection::vec(arb_edge(), 0..=2), key_count),
        )
            .prop_map(move |(seed, children)| Problem {
                base: base.clone(),
                extra: extra.clone(),
                seed,
                closure: keys.clone().into_iter().zip(children).collect(),
            })
    })
}

/// A deterministic 64-lowercase-hex anchor per row (FNV-1a over the
/// row's identity — uniqueness is not required, format is).
fn sha_for(parts: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in parts.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:064x}")
}

fn registry_yaml(payloads: &[PayloadRows]) -> String {
    let mut out = String::from("schema_version: 1\npayloads:\n");
    for p in payloads {
        let kind = match p.kind {
            EdgeKind::Data => "data",
            EdgeKind::Toolkit => "toolkit",
            other => unreachable!("the generator emits data/toolkit, got {other:?}"),
        };
        out.push_str(&format!(
            "- name: {}\n  kind: {kind}\n  versions:\n",
            p.name
        ));
        for v in &p.versions {
            out.push_str(&format!("  - version: '{}'\n", v.version));
            if v.withdrawn {
                out.push_str("    status: withdrawn\n");
            }
            if v.universal {
                out.push_str("    platforms: universal\n");
            } else {
                out.push_str("    platforms:\n");
                let triplets: &[&str] = if v.on_host {
                    &[HOST, "x86_64-linux-gnu"]
                } else {
                    &["x86_64-linux-gnu"]
                };
                for triplet in triplets {
                    out.push_str(&format!(
                        "      {triplet}:\n        artifact: {}-{}-{triplet}.tfs\n        sha256: '{}'\n",
                        p.name,
                        v.version,
                        sha_for(&format!("{}:{}:{triplet}", p.name, v.version))
                    ));
                }
            }
            out.push_str(&format!(
                "    release:\n      ref: tfs:github:props/fixture:{}\n",
                v.version
            ));
        }
    }
    out
}

fn registry_of(payloads: &[PayloadRows]) -> Registry {
    let yaml = registry_yaml(payloads);
    Registry::from_yaml(&yaml)
        .unwrap_or_else(|e| panic!("generated registry must parse: {e}\n{yaml}"))
}

fn request_of(seed: &[Edge], closure: &BTreeMap<String, Vec<Edge>>) -> SolveRequest {
    SolveRequest {
        triplet: HOST.to_string(),
        requires: seed.to_vec(),
        closure: closure.clone(),
    }
}

/// The core-consistency check: the lock satisfies every edge of the
/// expanded closure, and every row it carries exists as published.
fn assert_core_consistent(registries: &[&Registry], request: &SolveRequest, lock: &solve::Lock) {
    // One version per (kind, name) — the assignment's own key (spec 42
    // §4): a data slice and a toolkit of one name are two payloads.
    let keys: Vec<(EdgeKind, &str)> = lock
        .assignments
        .iter()
        .map(|a| (a.kind, a.name.as_str()))
        .collect();
    let unique: BTreeSet<(EdgeKind, &str)> = keys.iter().copied().collect();
    assert_eq!(keys.len(), unique.len(), "one version per (kind, name)");

    let by_key: BTreeMap<(EdgeKind, &str), &solve::Assignment> = lock
        .assignments
        .iter()
        .map(|a| ((a.kind, a.name.as_str()), a))
        .collect();

    // Every applicable edge holds — the seed edges and the chosen
    // candidates' own edges (the closure key of every chosen row is
    // present by the solver's own closure-missing refusal).
    let mut edges: Vec<&Edge> = request.requires.iter().collect();
    for assignment in &lock.assignments {
        let key = closure_key(assignment.kind, &assignment.name, &assignment.version);
        let children = request
            .closure
            .get(&key)
            .unwrap_or_else(|| panic!("the chosen row {key} has a closure entry"));
        edges.extend(children.iter());
    }
    for edge in edges {
        let name = edge.name.as_deref().expect("generated edges name a target");
        let assigned = by_key
            .get(&(edge.kind, name))
            .unwrap_or_else(|| panic!("({:?}, {name}) is assigned (edge {edge:?})", edge.kind));
        let constraint = tpkg::versions::parse_constraint(&edge.constraint)
            .expect("generated constraints parse");
        assert!(
            constraint.matches(&assigned.version),
            "{} {}@{} satisfies {}",
            edge.kind,
            name,
            assigned.version,
            edge.constraint
        );
    }

    // Every chosen row exists in a registry as published: matching kind,
    // not withdrawn, and the locked triplet is one the row serves.
    for assignment in &lock.assignments {
        let mut found = false;
        for registry in registries {
            let Some(payload) = registry.payload(&assignment.name) else {
                continue;
            };
            let kind_matches = matches!(
                (payload.kind, assignment.kind),
                (tpkg::PayloadKind::Data, EdgeKind::Data)
                    | (tpkg::PayloadKind::Toolkit, EdgeKind::Toolkit)
                    | (tpkg::PayloadKind::App, EdgeKind::App)
            );
            if !kind_matches {
                continue;
            }
            let Some(row) = payload.version(&assignment.version) else {
                continue;
            };
            if row.is_withdrawn() {
                continue;
            }
            let view = row
                .resolve_variant(payload.default_variant.as_deref())
                .expect("generated rows resolve");
            match assignment.triplet.as_str() {
                "universal" => {
                    let host = HOST.parse().expect("host parses");
                    if matches!(
                        view.select(host),
                        Some(tebako_resolve::registry::PlatformSelection::Universal)
                    ) {
                        found = true;
                    }
                }
                t => {
                    let host = t.parse().expect("the locked triplet parses");
                    if matches!(
                        view.select(host),
                        Some(tebako_resolve::registry::PlatformSelection::Selected { .. })
                    ) {
                        found = true;
                    }
                }
            }
        }
        assert!(
            found,
            "{} {} exists as published",
            assignment.name, assignment.version
        );
    }
}

fn assert_acyclic(request: &SolveRequest, lock: &solve::Lock) {
    let key_of: BTreeMap<(EdgeKind, &str), String> = lock
        .assignments
        .iter()
        .map(|a| {
            (
                (a.kind, a.name.as_str()),
                format!("{} {}@{}", a.kind, a.name, a.version),
            )
        })
        .collect();
    fn visit(
        node: &str,
        request: &SolveRequest,
        key_of: &BTreeMap<(EdgeKind, &str), String>,
        color: &mut BTreeMap<String, u8>,
    ) -> bool {
        match color.get(node).copied().unwrap_or(0) {
            1 => return false,
            2 => return true,
            _ => {}
        }
        color.insert(node.to_string(), 1);
        if let Some(children) = request.closure.get(node) {
            for child in children {
                let Some(name) = child.name.as_deref() else {
                    continue;
                };
                let Some(next) = key_of.get(&(child.kind, name)) else {
                    continue;
                };
                if !visit(next, request, key_of, color) {
                    return false;
                }
            }
        }
        color.insert(node.to_string(), 2);
        true
    }
    let mut color: BTreeMap<String, u8> = BTreeMap::new();
    for assignment in &lock.assignments {
        let key = key_of
            .get(&(assignment.kind, assignment.name.as_str()))
            .expect("every assignment has a closure key");
        assert!(
            visit(key, request, &key_of, &mut color),
            "the solved closure loops through {key}"
        );
    }
}

proptest! {
    /// Core-consistent: whenever the set solves, the answer satisfies
    /// every edge of the expanded closure and every row exists as
    /// published.
    #[test]
    fn a_solution_is_core_consistent(problem in arb_problem()) {
        let base = registry_of(&problem.base);
        let extra = registry_of(&problem.extra);
        let regs = [&base, &extra];
        let request = request_of(&problem.seed, &problem.closure);
        if let Ok(lock) = solve::solve(&regs, &request) {
            assert_core_consistent(&regs, &request, &lock);
        }
    }

    /// Spec 42 §2: a solved assignment's closure is a DAG — a loop is
    /// never silently resolved.
    #[test]
    fn a_solution_is_acyclic(problem in arb_problem()) {
        let base = registry_of(&problem.base);
        let extra = registry_of(&problem.extra);
        let request = request_of(&problem.seed, &problem.closure);
        if let Ok(lock) = solve::solve(&[&base, &extra], &request) {
            assert_acyclic(&request, &lock);
        }
    }

    /// Monotone (solvability): adding a second document to the candidate
    /// space never flips a solvable set to a conflict — the search is
    /// complete, so the old assignment is still findable.
    #[test]
    fn a_candidate_superset_never_unsolves(problem in arb_problem()) {
        let base = registry_of(&problem.base);
        let extra = registry_of(&problem.extra);
        let request = request_of(&problem.seed, &problem.closure);
        if solve::solve(&[&base], &request).is_ok() {
            prop_assert!(
                solve::solve(&[&base, &extra], &request).is_ok(),
                "a candidate superset unsolved a solvable set"
            );
        }
    }

    /// Monotone (the pick): with flat requests (every closure entry
    /// empty — the per-name choices are independent), the superset's
    /// pick is never a downgrade of any name's version.
    #[test]
    fn a_candidate_superset_never_downgrades_flat_requests(problem in arb_problem()) {
        let flat: BTreeMap<String, Vec<Edge>> = problem
            .closure
            .keys()
            .map(|k| (k.clone(), Vec::new()))
            .collect();
        let base = registry_of(&problem.base);
        let extra = registry_of(&problem.extra);
        let request = request_of(&problem.seed, &flat);
        if let (Ok(narrow), Ok(wide)) = (
            solve::solve(&[&base], &request),
            solve::solve(&[&base, &extra], &request),
        ) {
            let narrow_by_key: BTreeMap<(EdgeKind, &str), &str> = narrow
                .assignments
                .iter()
                .map(|a| ((a.kind, a.name.as_str()), a.version.as_str()))
                .collect();
            for assignment in &wide.assignments {
                if let Some(before) = narrow_by_key.get(&(assignment.kind, assignment.name.as_str()))
                {
                    prop_assert_ne!(
                        tpkg::versions::compare(&assignment.version, before),
                        std::cmp::Ordering::Less,
                        "{} downgraded {} -> {}",
                        assignment.name,
                        before,
                        assignment.version
                    );
                }
            }
        }
    }

    /// The byte laws: the lock round-trips byte-identically.
    #[test]
    fn the_lock_round_trips_byte_identically(problem in arb_problem()) {
        let base = registry_of(&problem.base);
        let extra = registry_of(&problem.extra);
        let request = request_of(&problem.seed, &problem.closure);
        if let Ok(lock) = solve::solve(&[&base, &extra], &request) {
            let rendered = solve::render_lock(&lock).expect("renders");
            let parsed = solve::parse_lock(&rendered).expect("parses");
            prop_assert_eq!(&parsed, &lock);
            prop_assert_eq!(solve::render_lock(&parsed).expect("renders"), rendered);
        }
    }

    /// Determinism: the candidate space is a SET — the order the
    /// documents are configured in changes neither the answer nor the
    /// refusal.
    #[test]
    fn registry_order_changes_neither_answer_nor_refusal(problem in arb_problem()) {
        let base = registry_of(&problem.base);
        let extra = registry_of(&problem.extra);
        let request = request_of(&problem.seed, &problem.closure);
        let forward = solve::solve(&[&base, &extra], &request);
        let reversed = solve::solve(&[&extra, &base], &request);
        match (forward, reversed) {
            (Ok(a), Ok(b)) => prop_assert_eq!(
                solve::render_lock(&a).expect("renders"),
                solve::render_lock(&b).expect("renders")
            ),
            (Err(a), Err(b)) => prop_assert_eq!(a.message, b.message),
            (forward, reversed) => panic!(
                "order flipped the verdict: forward {:?}, reversed {:?}",
                forward.is_ok(),
                reversed.is_ok()
            ),
        }
    }

    /// Every refusal is a named class (spec 42 §2/§5) — never a bare
    /// error. Generated edges are payload edges with valid constraints and
    /// the closure covers every key, so the reachable refusals are a
    /// conflict or a cycle; each carries the failing edge's provenance.
    #[test]
    fn a_failure_is_always_named(problem in arb_problem()) {
        let base = registry_of(&problem.base);
        let extra = registry_of(&problem.extra);
        let request = request_of(&problem.seed, &problem.closure);
        if let Err(err) = solve::solve(&[&base, &extra], &request) {
            prop_assert_eq!(err.code, solve::EX_TEBAKO_SOLVE);
            if err.message.starts_with("solve-conflict: ") {
                prop_assert!(
                    err.message.contains("(declared by "),
                    "the failing edge's source is named: {}",
                    err.message
                );
            } else {
                prop_assert!(
                    err.message.starts_with("solve-cycle: "),
                    "the refusal is named: {}",
                    err.message
                );
                prop_assert!(
                    err.message.contains(" -> "),
                    "the cycle names its path: {}",
                    err.message
                );
                prop_assert!(
                    err.message.contains("(declared by "),
                    "the closing edge's source is named: {}",
                    err.message
                );
            }
        }
    }

    /// Spec 42 §6: the registries: snapshot rows round-trip byte-identically
    /// and an identical re-solve is accepted by --locked.
    #[test]
    fn a_lock_with_snapshots_round_trips_byte_identically(problem in arb_problem()) {
        let base = registry_of(&problem.base);
        let extra = registry_of(&problem.extra);
        let request = request_of(&problem.seed, &problem.closure);
        if let Ok(mut lock) = solve::solve(&[&base, &extra], &request) {
            lock.registries = vec![solve::RegistrySnapshot {
                snapshot: "ab".repeat(32),
            }];
            let rendered = solve::render_lock(&lock).expect("renders");
            let parsed = solve::parse_lock(&rendered).expect("parses");
            prop_assert_eq!(&parsed, &lock);
            prop_assert_eq!(solve::render_lock(&parsed).expect("renders"), rendered);
            let mut again = solve::solve(&[&base, &extra], &request).expect("re-solves");
            again.registries = lock.registries.clone();
            prop_assert!(solve::check_locked(&parsed, &again).is_ok());
        }
    }
}
