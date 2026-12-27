//! `tebako solve` — tree solving and lockfiles (spec 42).
//!
//! Resolution today answers one edge at a time. A composition is a
//! constraint problem: the maximal assignment that satisfies every edge
//! at once, or a named conflict that says which requirement, which
//! candidates, and why.
//!
//! This module owns three things and nothing else:
//!
//! - the requirement set (edges with their provenance, the closure map,
//!   the host triplet);
//! - the search (deterministic, one version per name, no silent
//!   downgrade);
//! - the lockfile (content anchors and snapshot roots, never URLs;
//!   byte-identical round-trip; `--locked` refuses drift, naming the
//!   drifted rows).
//!
//! Runtime edges (`language`, `runtime`) are NOT solved here: their pick
//! is spec 05's resolver, and a second matcher in this file would drift
//! from the dispatcher's. They are refused by name until that seam is
//! wired (spec 42 §2).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use tebako_resolve::registry::{PlatformSelection, Registry};
use tpkg::Platform;

use crate::error::TebakoError;

/// The solver's exit class (spec 42 §5): a named conflict, lockfile
/// drift, or a malformed requirement set.
pub const EX_TEBAKO_SOLVE: i32 = 81;

/// The lockfile's own schema version (spec 42 §6).
pub const LOCK_VERSION: u32 = 1;

/// The canonical file name (spec 42 §6).
pub const LOCK_FILE: &str = "tebako.lock";

/// One requirement edge (spec 03 §2.3's grammar, minus the fields that
/// are mount-side only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edge {
    pub kind: EdgeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub implementation: Option<String>,
    pub constraint: String,
    /// The triplets the edge resolves on; absent = every triplet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub triplets: Option<Vec<String>>,
    /// The edge's provenance (spec 42 §2): who declared it. A seed edge
    /// may author it (the press names its recipe); a closure edge's
    /// source is STAMPED by the solver with the chosen candidate's
    /// closure key (`<kind> <name>@<version>`) — the key the press
    /// supplied the edges under is the one authority, never re-authored
    /// inside the list (spec 00 §10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl Edge {
    /// How the edge is spelled in a conflict or a lockfile note.
    fn declared(&self) -> String {
        let target = match (&self.name, &self.engine) {
            (Some(name), _) => name.clone(),
            (None, Some(engine)) => match &self.implementation {
                Some(implementation) => format!("{engine}({implementation})"),
                None => engine.clone(),
            },
            (None, None) => "<no target>".to_string(),
        };
        format!("{} {target} {}", self.kind, self.constraint)
    }

    /// Who declared the edge: the authored or stamped source, or the
    /// requirement set itself for an unauthored seed edge.
    fn source_label(&self) -> &str {
        self.source.as_deref().unwrap_or("the requirement set")
    }

    /// The edge with its provenance — how a conflict names an edge
    /// (spec 42 §5: a failing resolution names the edges AND their
    /// sources).
    fn declared_with_source(&self) -> String {
        format!("{} (declared by {})", self.declared(), self.source_label())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EdgeKind {
    App,
    Data,
    Language,
    Runtime,
    Toolkit,
}

impl EdgeKind {
    fn rank(self) -> u8 {
        match self {
            EdgeKind::App => 0,
            EdgeKind::Data => 1,
            EdgeKind::Language => 2,
            EdgeKind::Runtime => 3,
            EdgeKind::Toolkit => 4,
        }
    }

    fn is_payload_edge(self) -> bool {
        matches!(self, EdgeKind::App | EdgeKind::Data | EdgeKind::Toolkit)
    }
}

impl fmt::Display for EdgeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            EdgeKind::App => "app",
            EdgeKind::Data => "data",
            EdgeKind::Language => "language",
            EdgeKind::Runtime => "runtime",
            EdgeKind::Toolkit => "toolkit",
        };
        f.write_str(s)
    }
}

/// The solved `(kind, name) -> version` row (spec 42 §4/§6).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Assignment {
    pub kind: EdgeKind,
    pub name: String,
    pub version: String,
    pub triplet: String,
    /// The artifact's own anchor, or `-` for a universal row whose pin
    /// lives in the release ref (spec 41 §2's rendering convention).
    pub sha256: String,
}

/// An edge that does not apply on this host (spec 42 §2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skipped {
    pub edge: String,
    pub triplet: String,
    pub reason: String,
}

/// One registry snapshot root the lock was solved against (spec 42 §6,
/// spec 41 §2): content identity, never a URL or a host name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RegistrySnapshot {
    pub snapshot: String,
}

/// `tebako.lock` (spec 42 §6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lock {
    pub lock_version: u32,
    pub assignments: Vec<Assignment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<Skipped>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub registries: Vec<RegistrySnapshot>,
}

/// The requirement set the solver consumes (spec 42 §2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SolveRequest {
    pub triplet: String,
    #[serde(default)]
    pub requires: Vec<Edge>,
    /// `<kind> <name>@<version>` -> that payload's own `requires:`
    /// (from L1 — the registry does not carry DEPENDS by the layer
    /// model). A missing key for a chosen candidate is a named
    /// `solve-closure-missing`.
    #[serde(default)]
    pub closure: BTreeMap<String, Vec<Edge>>,
}

impl SolveRequest {
    pub fn from_yaml(text: &str) -> Result<SolveRequest, TebakoError> {
        serde_norway::from_str(text).map_err(|e| {
            TebakoError::new(
                format!("the requirement set is not parseable: {e}"),
                EX_TEBAKO_SOLVE,
            )
        })
    }
}

/// A candidate the search may pick.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate {
    kind: EdgeKind,
    name: String,
    version: String,
    triplet: String,
    sha256: String,
    /// The closure key: `<kind> <name>@<version>`.
    key: String,
}

impl Candidate {
    fn assignment(&self) -> Assignment {
        Assignment {
            kind: self.kind,
            name: self.name.clone(),
            version: self.version.clone(),
            triplet: self.triplet.clone(),
            sha256: self.sha256.clone(),
        }
    }
}

/// Why a row was not a candidate (spec 42 §5's `excluded` column).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Exclusion {
    Constraint,
    Platform,
    Withdrawn,
    Yanked,
    Quarantined,
}

impl Exclusion {
    fn as_str(self) -> &'static str {
        match self {
            Exclusion::Constraint => "constraint",
            Exclusion::Platform => "platform",
            Exclusion::Withdrawn => "withdrawn",
            Exclusion::Yanked => "yanked",
            Exclusion::Quarantined => "quarantined",
        }
    }
}

/// The one-version-per-name collision (spec 42 §5's `pinned` row): the
/// version the forcing edge's branch assigned, and the forcing edge
/// itself — the conflict names BOTH edges and BOTH sources.
#[derive(Debug, Clone)]
struct PinnedBy {
    version: String,
    via: Edge,
}

/// One failed search step, rendered by [`Conflict::render`].
#[derive(Debug, Clone)]
struct Conflict {
    edge: Edge,
    triplet: String,
    depth: usize,
    rows: Vec<(String, Option<Exclusion>)>,
    /// The reason the search could not proceed where the edge's target
    /// was already assigned (spec 42 §5's `pinned`).
    pinned: Option<PinnedBy>,
}

impl Conflict {
    fn render(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "solve-conflict: {}\n  needs {} on {}\n",
            self.edge.declared_with_source(),
            self.edge.declared(),
            self.triplet
        ));
        let live: Vec<&str> = self
            .rows
            .iter()
            .filter(|(_, excluded)| excluded.is_none())
            .map(|(version, _)| version.as_str())
            .collect();
        out.push_str(&format!(
            "  candidates: {}\n",
            if live.is_empty() {
                "-".to_string()
            } else {
                live.iter()
                    .map(|v| v.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        ));
        let excluded: Vec<String> = self
            .rows
            .iter()
            .filter_map(|(version, excluded)| {
                excluded.map(|e| format!("{version} — {}", e.as_str()))
            })
            .collect();
        if !excluded.is_empty() {
            out.push_str(&format!("  excluded: {}\n", excluded.join("; ")));
        }
        if let Some(pinned) = &self.pinned {
            out.push_str(&format!(
                "  pinned: {} {} is already required by {} — one version per name\n",
                target_key(&self.edge),
                pinned.version,
                pinned.via.declared_with_source()
            ));
        }
        out.push_str(&format!("  fix: {}\n", self.fix()));
        out
    }

    /// The smallest change that would satisfy the edge, when one is
    /// derivable from the rows in hand. Never a guess about versions the
    /// registries do not carry.
    fn fix(&self) -> String {
        if let Some(pinned) = &self.pinned {
            return format!(
                "relax one of the two edges — {} or {} — so one version of {} satisfies both, or split the composition",
                self.edge.declared(),
                pinned.via.declared(),
                target_key(&self.edge)
            );
        }
        let live: Vec<&String> = self
            .rows
            .iter()
            .filter(|(_, excluded)| excluded.is_none())
            .map(|(version, _)| version)
            .collect();
        if live.is_empty() {
            return "no row in the configured registries satisfies this edge — configure a registry that carries it, or relax the constraint"
                .to_string();
        }
        format!(
            "the live candidates ({}) exist; the edge was rejected for the reason above",
            live.iter()
                .map(|v| v.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )
    }
}

/// The solve failed: always [`EX_TEBAKO_SOLVE`], always named.
fn solve_error(message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, EX_TEBAKO_SOLVE)
}

/// One pending edge plus the path of chosen closure keys that produced
/// it (spec 42 §2's cycle rule): seed edges carry an empty path; a
/// candidate's own requires: carry the path down to that candidate.
#[derive(Debug, Clone)]
struct PendingEdge {
    edge: Edge,
    path: Vec<String>,
}

/// A closure loop: an edge whose target is already on the path that
/// produced it (spec 42 §2's `solve-cycle`).
#[derive(Debug, Clone)]
struct Cycle {
    /// The repeated closure key chain, ancestor first and repeated last
    /// (`data a@1.0 -> data b@1.0 -> data a@1.0`).
    path: Vec<String>,
    edge: Edge,
    depth: usize,
}

impl Cycle {
    fn render(&self) -> String {
        format!(
            "solve-cycle: {}\n  edge: {} (declared by {})\n  fix: break the loop — one of these payloads must drop or re-pin the edge that closes it\n",
            self.path.join(" -> "),
            self.edge.declared(),
            self.edge.source_label()
        )
    }
}

/// The deepest failure the search recorded: a conflict or a cycle.
#[derive(Debug, Clone)]
enum Failure {
    Conflict(Conflict),
    Cycle(Cycle),
}

impl Failure {
    fn depth(&self) -> usize {
        match self {
            Failure::Conflict(conflict) => conflict.depth,
            Failure::Cycle(cycle) => cycle.depth,
        }
    }

    fn render(&self) -> String {
        match self {
            Failure::Conflict(conflict) => conflict.render(),
            Failure::Cycle(cycle) => cycle.render(),
        }
    }
}

/// Solve a requirement set (spec 42 §4).
///
/// `registries` are the documents the press is configured with; their
/// order never affects the answer.
pub fn solve(registries: &[&Registry], request: &SolveRequest) -> Result<Lock, TebakoError> {
    let host = Platform::from_str(&request.triplet).map_err(|e| {
        solve_error(format!(
            "triplet {:?} is not a tebako platform: {e}",
            request.triplet
        ))
    })?;

    // Constraints are parsed once, up front: a malformed constraint is a
    // requirement-set error, not a solve failure.
    for edge in request
        .requires
        .iter()
        .chain(request.closure.values().flatten())
    {
        if !edge.kind.is_payload_edge() {
            return Err(solve_error(format!(
                "solve-runtime-edge: {} — a runtime edge's pick is spec 05's resolver; \
                 tree solving covers payload edges (app, data, toolkit) until that seam is wired",
                edge.declared()
            )));
        }
        tpkg::versions::parse_constraint(&edge.constraint)
            .map_err(|e| solve_error(format!("{}: {e}", edge.declared())))?;
    }

    let mut skipped: Vec<Skipped> = Vec::new();
    let mut edges: Vec<PendingEdge> = Vec::new();
    for edge in &request.requires {
        if applies_on(edge, &host) {
            edges.push(PendingEdge {
                edge: edge.clone(),
                path: Vec::new(),
            });
        } else {
            skipped.push(Skipped {
                edge: edge.declared(),
                triplet: host.to_string(),
                reason: "triplet-not-listed".to_string(),
            });
        }
    }

    let mut assigned: BTreeMap<(EdgeKind, String), (Candidate, Edge)> = BTreeMap::new();
    let mut deepest: Option<Failure> = None;
    let ok = search(
        registries,
        request,
        &host,
        &mut assigned,
        edges,
        &mut deepest,
        0,
    )?;
    if !ok {
        let failure = deepest.expect("a failed search records its deepest conflict");
        return Err(solve_error(failure.render()));
    }

    let mut assignments: Vec<Assignment> = assigned
        .into_values()
        .map(|(candidate, _)| candidate.assignment())
        .collect();
    assignments.sort();
    skipped.sort_by(|a, b| {
        (a.edge.clone(), a.triplet.clone()).cmp(&(b.edge.clone(), b.triplet.clone()))
    });
    Ok(Lock {
        lock_version: LOCK_VERSION,
        assignments,
        skipped,
        registries: Vec::new(),
    })
}

/// Does the edge apply on this host? An edge with no `triplets:` applies
/// everywhere; otherwise the host must be listed (spec 03 §2.3).
fn applies_on(edge: &Edge, host: &Platform) -> bool {
    match &edge.triplets {
        None => true,
        Some(list) => list.iter().any(|t| t == &host.to_string()),
    }
}

/// The depth-first search (spec 42 §4): assign in canonical order,
/// highest version first, backtracking when a deeper edge cannot be
/// satisfied. The first complete assignment is therefore the maximal
/// one under the spec's component order.
///
/// `assigned` is keyed by the assignment's own key — (kind, name), spec
/// 42 §4: a data slice and a toolkit of one name are two payloads — and
/// carries, beside the candidate, the edge whose pick placed it, so a
/// pinned conflict names that edge and its source, never an anonymous
/// "another edge".
#[allow(clippy::too_many_arguments)]
fn search(
    registries: &[&Registry],
    request: &SolveRequest,
    host: &Platform,
    assigned: &mut BTreeMap<(EdgeKind, String), (Candidate, Edge)>,
    mut pending: Vec<PendingEdge>,
    deepest: &mut Option<Failure>,
    depth: usize,
) -> Result<bool, TebakoError> {
    pending.sort_by_key(|a| (a.edge.kind.rank(), target_key(&a.edge)));

    // Edges whose (kind, name) is already assigned are decided: check,
    // never assign a second version of the same payload (spec 42 §4's
    // one-version law). An edge that closes onto a candidate on its own
    // path is a cycle (spec 42 §2): the branch cannot satisfy it, so it
    // is abandoned (a candidate superset never unsolves a solvable set);
    // when no acyclic assignment exists the refusal is `solve-cycle`.
    loop {
        let mut progressed = false;
        let mut index = 0;
        while index < pending.len() {
            let queued = pending[index].clone();
            let edge = queued.edge.clone();
            if let Some(name) = &edge.name {
                if let Some((existing, via)) = assigned.get(&(edge.kind, name.clone())) {
                    let key = format!("{} {}@{}", edge.kind, name, existing.version);
                    if let Some(start) = queued.path.iter().position(|p| p == &key) {
                        let mut path = queued.path[start..].to_vec();
                        path.push(key);
                        remember(
                            deepest,
                            Failure::Cycle(Cycle {
                                path,
                                edge: edge.clone(),
                                depth,
                            }),
                        );
                        return Ok(false);
                    }
                    let constraint = tpkg::versions::parse_constraint(&edge.constraint)
                        .map_err(|e| solve_error(format!("{}: {e}", edge.declared())))?;
                    if !constraint.matches(&existing.version) {
                        let (_, rows) = candidates(registries, &edge, host);
                        remember(
                            deepest,
                            Failure::Conflict(Conflict {
                                edge: edge.clone(),
                                triplet: host.to_string(),
                                depth,
                                rows,
                                pinned: Some(PinnedBy {
                                    version: existing.version.clone(),
                                    via: via.clone(),
                                }),
                            }),
                        );
                        return Ok(false);
                    }
                    pending.remove(index);
                    progressed = true;
                    continue;
                }
            }
            index += 1;
        }
        if !progressed {
            break;
        }
    }

    let Some(queued) = pending.first().cloned() else {
        return Ok(true);
    };
    let edge = queued.edge;

    let (live, rows) = candidates(registries, &edge, host);
    if live.is_empty() {
        remember(
            deepest,
            Failure::Conflict(Conflict {
                edge: edge.clone(),
                triplet: host.to_string(),
                depth,
                rows,
                pinned: None,
            }),
        );
        return Ok(false);
    }

    for candidate in live {
        let key = candidate.key.clone();
        assigned.insert(
            (candidate.kind, candidate.name.clone()),
            (candidate.clone(), edge.clone()),
        );
        // The path check above catches a loop on the current branch; two
        // roots can also meet into a loop once both ends are assigned
        // (each was reached from its own path, so neither path sees the
        // other). Re-check the whole assigned closure graph: the new
        // candidate cannot have created a cycle that does not pass
        // through it.
        if let Some((path, closing)) = assigned_cycle(&key, &queued.path, assigned, request) {
            remember(
                deepest,
                Failure::Cycle(Cycle {
                    path,
                    edge: closing,
                    depth,
                }),
            );
            assigned.remove(&(candidate.kind, candidate.name.clone()));
            continue;
        }
        let mut child_path = queued.path.clone();
        child_path.push(key.clone());
        let mut expanded: Vec<PendingEdge> = pending[1..].to_vec();
        match request.closure.get(&key) {
            Some(children) => {
                for child in children {
                    if applies_on(child, host) {
                        // The closure key is the edge's one provenance
                        // authority (spec 42 §2): the payload@version
                        // whose L1 requires: the press read the edge
                        // from. Stamped, never re-authored.
                        let mut child = child.clone();
                        child.source = Some(key.clone());
                        expanded.push(PendingEdge {
                            edge: child,
                            path: child_path.clone(),
                        });
                    }
                }
            }
            None => {
                assigned.remove(&(candidate.kind, candidate.name.clone()));
                return Err(solve_error(format!(
                    "solve-closure-missing: {key} has no entry in the closure map — the press must supply the payload's own requires: (L1), an implicit \"no dependencies\" is never assumed"
                )));
            }
        }
        if search(
            registries,
            request,
            host,
            assigned,
            expanded,
            deepest,
            depth + 1,
        )? {
            return Ok(true);
        }
        assigned.remove(&(candidate.kind, candidate.name.clone()));
    }
    // Keep a cycle recorded at this depth: the synthetic conflict below
    // carries no candidate rows and would only mask the honest refusal.
    let cycle_at_this_depth =
        matches!(deepest, Some(Failure::Cycle(cycle)) if cycle.depth == depth);
    if !cycle_at_this_depth {
        remember(
            deepest,
            Failure::Conflict(Conflict {
                edge,
                triplet: host.to_string(),
                depth,
                rows: Vec::new(),
                pinned: None,
            }),
        );
    }
    Ok(false)
}

/// A cycle through `start` in the closure graph of the currently
/// assigned candidates. Every assigned candidate contributes its
/// closure edges whose target is assigned too; the graph was acyclic
/// before `start` joined it, so any cycle passes through `start`.
/// Returns the key path (start first and repeated last) and the edge
/// that closes it, stamped with its declaring key.
fn assigned_cycle(
    start: &str,
    ancestors: &[String],
    assigned: &BTreeMap<(EdgeKind, String), (Candidate, Edge)>,
    request: &SolveRequest,
) -> Option<(Vec<String>, Edge)> {
    let mut edges_of: BTreeMap<String, Vec<(String, Edge)>> = BTreeMap::new();
    for (candidate, _) in assigned.values() {
        let mut out: Vec<(String, Edge)> = Vec::new();
        if let Some(children) = request.closure.get(&candidate.key) {
            for child in children {
                let Some(name) = child.name.as_deref() else {
                    continue;
                };
                let Some((target, _)) = assigned.get(&(child.kind, name.to_string())) else {
                    continue;
                };
                let mut closing = child.clone();
                closing.source = Some(candidate.key.clone());
                out.push((target.key.clone(), closing));
            }
        }
        edges_of.insert(candidate.key.clone(), out);
    }
    let mut path = vec![start.to_string()];
    let mut on_path = BTreeSet::new();
    on_path.insert(start.to_string());
    let (path, mut closing) = walk_cycle(start, start, &edges_of, &mut path, &mut on_path)?;
    // Render the loop from its outermost ancestor when the assignment
    // that closed it is descended from part of it — the same canonical
    // start the path-based check reports. The closing edge follows the
    // new start: it is the edge its new predecessor declares.
    let members = &path[..path.len() - 1];
    let rotated = ancestors
        .iter()
        .find_map(|ancestor| members.iter().position(|member| member == ancestor))
        .map(|index| {
            let mut out = members.to_vec();
            out.rotate_left(index);
            let first = out[0].clone();
            out.push(first);
            out
        });
    if let Some(out) = &rotated {
        let new_start = &out[0];
        let predecessor = &out[out.len() - 2];
        if let Some(edge) = edges_of
            .get(predecessor)
            .and_then(|list| list.iter().find(|(target, _)| target == new_start))
            .map(|(_, edge)| edge.clone())
        {
            closing = edge;
        }
        return Some((out.clone(), closing));
    }
    Some((path, closing))
}

fn walk_cycle(
    node: &str,
    start: &str,
    edges_of: &BTreeMap<String, Vec<(String, Edge)>>,
    path: &mut Vec<String>,
    on_path: &mut BTreeSet<String>,
) -> Option<(Vec<String>, Edge)> {
    for (next, edge) in edges_of.get(node)? {
        if next == start {
            let mut cycle_path = path.clone();
            cycle_path.push(start.to_string());
            return Some((cycle_path, edge.clone()));
        }
        if on_path.contains(next) {
            let pos = path.iter().position(|p| p == next).unwrap_or(0);
            let mut cycle_path = path[pos..].to_vec();
            cycle_path.push(next.clone());
            return Some((cycle_path, edge.clone()));
        }
        path.push(next.clone());
        on_path.insert(next.clone());
        if let Some(found) = walk_cycle(next, start, edges_of, path, on_path) {
            return Some(found);
        }
        on_path.remove(next);
        path.pop();
    }
    None
}

fn remember(deepest: &mut Option<Failure>, failure: Failure) {
    let replace = match deepest {
        None => true,
        Some(current) => {
            let (new_depth, current_depth) = (failure.depth(), current.depth());
            if new_depth != current_depth {
                new_depth > current_depth
            } else {
                // At equal depth a conflict (which names candidates and
                // reasons) outranks a cycle; otherwise the later record
                // wins, preserving the prior conflict tiebreak.
                !matches!(
                    (&failure, current),
                    (Failure::Cycle(_), Failure::Conflict(_))
                )
            }
        }
    };
    if replace {
        *deepest = Some(failure);
    }
}

fn target_key(edge: &Edge) -> String {
    match (&edge.name, &edge.engine) {
        (Some(name), _) => name.clone(),
        (None, Some(engine)) => match &edge.implementation {
            Some(implementation) => format!("{engine}({implementation})"),
            None => engine.clone(),
        },
        (None, None) => String::new(),
    }
}

/// Every row the edge could consider, plus why each rejected row was
/// rejected (spec 42 §5's `excluded` column).
fn candidates(
    registries: &[&Registry],
    edge: &Edge,
    host: &Platform,
) -> (Vec<Candidate>, Vec<(String, Option<Exclusion>)>) {
    let constraint = tpkg::versions::parse_constraint(&edge.constraint)
        .expect("constraints are validated before the search");
    let want = edge.kind;
    let Some(name) = edge.name.as_deref() else {
        return (Vec::new(), Vec::new());
    };
    let mut live: Vec<Candidate> = Vec::new();
    let mut rows: Vec<(String, Option<Exclusion>)> = Vec::new();

    for registry in registries {
        let Some(payload) = registry.payload(name) else {
            continue;
        };
        if kind_of(payload.kind) != want {
            continue;
        }
        for version in &payload.versions {
            let Some(view) = version
                .resolve_variant(payload.default_variant.as_deref())
                .ok()
            else {
                rows.push((version.version.clone(), Some(Exclusion::Platform)));
                continue;
            };
            // spec 42 §3 + spec 04 §2 (MINOR 13): withdrawn, yanked and
            // quarantined rows are never candidates; each names its own
            // exclusion reason so the conflict report says which state
            // emptied the candidate space.
            let exclusion = if version.is_withdrawn() {
                Some(Exclusion::Withdrawn)
            } else if version.is_yanked() {
                Some(Exclusion::Yanked)
            } else if version.is_quarantined() {
                Some(Exclusion::Quarantined)
            } else if !constraint.matches(&version.version) {
                Some(Exclusion::Constraint)
            } else if view.select(*host).is_none() {
                Some(Exclusion::Platform)
            } else {
                None
            };
            if exclusion.is_some() {
                rows.push((version.version.clone(), exclusion));
                continue;
            }
            let (triplet, sha256) = match view.select(*host) {
                Some(PlatformSelection::Selected { sha256, .. }) => {
                    (host.to_string(), sha256.to_string())
                }
                // A universal row's anchor lives in the release ref
                // (spec 04 §1); `-` is spec 41 §2's rendering for "not
                // carried here".
                Some(PlatformSelection::Universal) => ("universal".to_string(), "-".to_string()),
                None => unreachable!("exclusion covers the None arm"),
            };
            rows.push((version.version.clone(), None));
            live.push(Candidate {
                kind: want,
                name: payload.name.clone(),
                version: version.version.clone(),
                triplet,
                sha256,
                key: format!("{want} {}@{}", payload.name, version.version),
            });
        }
    }
    live.sort_by(|a, b| {
        tpkg::versions::compare(&b.version, &a.version)
            .then(a.name.cmp(&b.name))
            .then(a.sha256.cmp(&b.sha256))
            // Two documents may spell one logical version two ways ("1.0"
            // vs "1.0.0" — compare() Equal): the byte order of the
            // spelling breaks the tie, so the pick never depends on the
            // documents' order (spec 42 §4's determinism law).
            .then(a.version.cmp(&b.version))
            .then(a.triplet.cmp(&b.triplet))
    });
    live.dedup_by(|a, b| a.name == b.name && a.version == b.version && a.triplet == b.triplet);
    // The report rows are a SET over version spellings: the same version
    // excluded in two documents for different reasons (yanked in one,
    // not published for this host in another) renders ONE reason by a
    // fixed priority — a live copy anywhere wins, then withdrawn, then
    // platform, then constraint — never the documents' order (spec 42
    // §4's determinism law covers the refusal text too).
    rows.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| exclusion_rank(&a.1).cmp(&exclusion_rank(&b.1)))
    });
    rows.dedup_by(|a, b| a.0 == b.0);
    (live, rows)
}

/// The fixed reason priority for the dedup (lower wins): a live copy is
/// the row's true state; among exclusions, the yank is the most
/// actionable fact, a platform gap next, a constraint miss last.
fn exclusion_rank(excluded: &Option<Exclusion>) -> u8 {
    match excluded {
        None => 0,
        Some(Exclusion::Yanked) => 1,
        Some(Exclusion::Quarantined) => 2,
        Some(Exclusion::Withdrawn) => 3,
        Some(Exclusion::Platform) => 4,
        Some(Exclusion::Constraint) => 5,
    }
}

fn kind_of(kind: tpkg::PayloadKind) -> EdgeKind {
    match kind {
        tpkg::PayloadKind::App => EdgeKind::App,
        tpkg::PayloadKind::Data => EdgeKind::Data,
        tpkg::PayloadKind::Toolkit => EdgeKind::Toolkit,
        tpkg::PayloadKind::Runtime => EdgeKind::Runtime,
        tpkg::PayloadKind::Language => EdgeKind::Language,
    }
}

/// Render a lockfile (spec 42 §6): a function of the assignment alone.
pub fn render_lock(lock: &Lock) -> Result<String, TebakoError> {
    serde_norway::to_string(lock)
        .map_err(|e| solve_error(format!("the lockfile could not be rendered: {e}")))
}

/// Parse a lockfile (spec 42 §6).
pub fn parse_lock(text: &str) -> Result<Lock, TebakoError> {
    let lock: Lock = serde_norway::from_str(text)
        .map_err(|e| solve_error(format!("the lockfile is not parseable: {e}")))?;
    if lock.lock_version != LOCK_VERSION {
        return Err(solve_error(format!(
            "lockfile lock_version {} is not {LOCK_VERSION} — re-solve without --locked and commit the new lock",
            lock.lock_version
        )));
    }
    Ok(lock)
}

/// `--locked`: refuse to change the assignment (spec 42 §6).
pub fn check_locked(existing: &Lock, solved: &Lock) -> Result<(), TebakoError> {
    // Invalidation is explicit (spec 42 §6): a lockfile solved against
    // different registry documents is refused by name before any drift
    // comparison — a stale snapshot is never silently re-solved.
    let existing_roots: BTreeSet<&str> = existing
        .registries
        .iter()
        .map(|r| r.snapshot.as_str())
        .collect();
    let solved_roots: BTreeSet<&str> = solved
        .registries
        .iter()
        .map(|r| r.snapshot.as_str())
        .collect();
    if existing_roots != solved_roots {
        let mut lines = String::new();
        for root in existing_roots.difference(&solved_roots) {
            lines.push_str(&format!("  locked:  {root}\n"));
        }
        for root in solved_roots.difference(&existing_roots) {
            lines.push_str(&format!("  current: {root}\n"));
        }
        return Err(solve_error(format!(
            "lock-stale-registry: the lockfile's registries: snapshot no longer matches the configured documents — re-solve without --locked and commit the new lock\n{lines}"
        )));
    }
    if existing.assignments == solved.assignments && existing.skipped == solved.skipped {
        return Ok(());
    }
    let mut lines = String::new();
    // The drift is named row by row before the two full listings: a lock
    // entry that no longer satisfies says its own name (spec 42 §6).
    let locked: BTreeMap<(EdgeKind, &str), &Assignment> = existing
        .assignments
        .iter()
        .map(|a| ((a.kind, a.name.as_str()), a))
        .collect();
    let fresh: BTreeMap<(EdgeKind, &str), &Assignment> = solved
        .assignments
        .iter()
        .map(|a| ((a.kind, a.name.as_str()), a))
        .collect();
    let keys: BTreeMap<(EdgeKind, &str), ()> = locked
        .keys()
        .chain(fresh.keys())
        .map(|k| (*k, ()))
        .collect();
    for (key, ()) in keys {
        match (locked.get(&key), fresh.get(&key)) {
            (Some(l), Some(s)) if l == s => {}
            (Some(l), Some(s)) if l.version == s.version && l.triplet == s.triplet => {
                lines.push_str(&format!(
                    "  drifted: {} {} {} ({}) anchor {} -> {}\n",
                    l.kind,
                    l.name,
                    l.version,
                    l.triplet,
                    short_anchor(&l.sha256),
                    short_anchor(&s.sha256)
                ));
            }
            (Some(l), Some(s)) => {
                lines.push_str(&format!(
                    "  drifted: {} {} locked {} ({}) solved {} ({})\n",
                    l.kind, l.name, l.version, l.triplet, s.version, s.triplet
                ));
            }
            (Some(l), None) => {
                lines.push_str(&format!(
                    "  dropped: {} {} {} ({}) — the lock holds it, the solve no longer assigns it\n",
                    l.kind, l.name, l.version, l.triplet
                ));
            }
            (None, Some(s)) => {
                lines.push_str(&format!(
                    "  added: {} {} {} ({}) — the solve assigns it, the lock does not carry it\n",
                    s.kind, s.name, s.version, s.triplet
                ));
            }
            (None, None) => unreachable!("the key came from one of the two maps"),
        }
    }
    // Skipped rows are part of the assignment's verdict (spec 42 §2):
    // a changed, dropped, or added skip is drift the same way.
    let locked_skipped: BTreeMap<(&str, &str), &Skipped> = existing
        .skipped
        .iter()
        .map(|s| ((s.edge.as_str(), s.triplet.as_str()), s))
        .collect();
    let fresh_skipped: BTreeMap<(&str, &str), &Skipped> = solved
        .skipped
        .iter()
        .map(|s| ((s.edge.as_str(), s.triplet.as_str()), s))
        .collect();
    let skipped_keys: BTreeMap<(&str, &str), ()> = locked_skipped
        .keys()
        .chain(fresh_skipped.keys())
        .map(|k| (*k, ()))
        .collect();
    for (key, ()) in skipped_keys {
        match (locked_skipped.get(&key), fresh_skipped.get(&key)) {
            (Some(l), Some(s)) if l.reason == s.reason => {}
            (Some(l), Some(s)) => {
                lines.push_str(&format!(
                    "  skipped-drifted: {} on {} locked {} solved {}\n",
                    l.edge, l.triplet, l.reason, s.reason
                ));
            }
            (Some(l), None) => {
                lines.push_str(&format!(
                    "  skipped-dropped: {} on {} ({}) — the lock holds it, the solve no longer skips it\n",
                    l.edge, l.triplet, l.reason
                ));
            }
            (None, Some(s)) => {
                lines.push_str(&format!(
                    "  skipped-added: {} on {} ({}) — the solve skips it, the lock does not carry it\n",
                    s.edge, s.triplet, s.reason
                ));
            }
            (None, None) => unreachable!("the key came from one of the two maps"),
        }
    }
    for a in &existing.assignments {
        lines.push_str(&format!(
            "  locked: {} {} {} {}\n",
            a.kind, a.name, a.version, a.triplet
        ));
    }
    for a in &solved.assignments {
        lines.push_str(&format!(
            "  solve:  {} {} {} {}\n",
            a.kind, a.name, a.version, a.triplet
        ));
    }
    for s in &existing.skipped {
        lines.push_str(&format!(
            "  locked skipped: {} on {} ({})\n",
            s.edge, s.triplet, s.reason
        ));
    }
    for s in &solved.skipped {
        lines.push_str(&format!(
            "  solve skipped:  {} on {} ({})\n",
            s.edge, s.triplet, s.reason
        ));
    }
    Err(solve_error(format!(
        "lock-drift: the solve disagrees with {LOCK_FILE} — run tebako solve without --locked and commit the new lock\n{lines}"
    )))
}

/// The drift row's anchor rendering: the digest's leading bytes, or the
/// universal row's `-` whole (spec 41 §2's rendering convention).
fn short_anchor(sha256: &str) -> &str {
    if sha256.len() > 12 {
        &sha256[..12]
    } else {
        sha256
    }
}

/// `tebako solve <request.yaml> --registry <path|ref>... [--lock <path>]
/// [--locked] [--write-lock <path>] [--json]` (spec 42 §6).
pub fn run(args: Vec<String>) -> Result<(), TebakoError> {
    let mut request_path: Option<String> = None;
    let mut registry_inputs: Vec<String> = Vec::new();
    let mut lock_path: Option<String> = None;
    let mut write_lock: Option<String> = None;
    let mut locked = false;
    let mut json = false;

    let mut rest = args.into_iter().peekable();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--registry" | "--lock" | "--write-lock" => {
                let Some(value) = rest.next() else {
                    return Err(solve_error(format!("{arg} needs a value")));
                };
                match arg.as_str() {
                    "--registry" => registry_inputs.push(value),
                    "--lock" => lock_path = Some(value),
                    _ => write_lock = Some(value),
                }
            }
            "--locked" => locked = true,
            "--json" => json = true,
            "--help" | "-h" => {
                return Err(solve_error(
                    "usage: tebako solve <request.yaml> --registry <path|ref> [--registry …] \
                     [--lock <path>] [--locked] [--write-lock <path>] [--json]",
                ));
            }
            other if other.starts_with("--") => {
                return Err(solve_error(format!(
                    "unknown option '{other}' (usage: tebako solve <request.yaml> --registry <path|ref> …)"
                )));
            }
            other => {
                if request_path.is_some() {
                    return Err(solve_error(
                        "tebako solve takes exactly one requirement set",
                    ));
                }
                request_path = Some(other.to_string());
            }
        }
    }

    let Some(request_path) = request_path else {
        return Err(solve_error(
            "usage: tebako solve <request.yaml> --registry <path|ref> [--registry …]",
        ));
    };
    if registry_inputs.is_empty() {
        return Err(solve_error(
            "solve needs at least one --registry (the candidate space is the published documents, never a network probe)",
        ));
    }

    let text = std::fs::read_to_string(&request_path).map_err(|e| {
        solve_error(format!(
            "the requirement set {request_path} is not readable: {e}"
        ))
    })?;
    let request = SolveRequest::from_yaml(&text)?;

    let mut registries: Vec<Registry> = Vec::new();
    for input in &registry_inputs {
        registries.push(crate::registry::load(input)?);
    }
    let refs: Vec<&Registry> = registries.iter().collect();

    let mut lock = solve(&refs, &request)?;
    let mut roots: Vec<String> = Vec::new();
    for registry in &registries {
        let lines = crate::registry_log::canonical_lines(registry)?;
        roots.push(crate::registry_log::hex(&crate::registry_log::tree_root(
            &lines,
        )));
    }
    roots.sort();
    roots.dedup();
    lock.registries = roots
        .into_iter()
        .map(|snapshot| RegistrySnapshot { snapshot })
        .collect();

    if locked {
        let path = lock_path.clone().unwrap_or_else(|| LOCK_FILE.to_string());
        let existing = std::fs::read_to_string(&path).map_err(|e| {
            solve_error(format!(
                "--locked needs the lockfile {path}, which is not readable: {e}"
            ))
        })?;
        let existing = parse_lock(&existing)?;
        check_locked(&existing, &lock)?;
    }

    let rendered = render_lock(&lock)?;
    if let Some(path) = &write_lock {
        std::fs::write(path, &rendered)
            .map_err(|e| solve_error(format!("the lockfile {path} could not be written: {e}")))?;
    }

    if json {
        print!("{rendered}");
        return Ok(());
    }
    for assignment in &lock.assignments {
        println!(
            "{} {} {} {} {}",
            assignment.kind,
            assignment.name,
            assignment.version,
            assignment.triplet,
            assignment.sha256
        );
    }
    for skipped in &lock.skipped {
        println!(
            "skipped {} on {} ({})",
            skipped.edge, skipped.triplet, skipped.reason
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry(yaml: &str) -> Registry {
        Registry::from_yaml(yaml).expect("the fixture registry parses")
    }

    fn fixture() -> Registry {
        registry(
            r#"
schema_version: 1
payloads:
- name: iso-codes
  kind: data
  versions:
  - version: '2024.1'
    platforms:
      aarch64-macos:
        artifact: iso-codes-2024.1-macos-arm64.tfs
        sha256: '1111111111111111111111111111111111111111111111111111111111111111'
      x86_64-linux-gnu:
        artifact: iso-codes-2024.1-linux-gnu-x86_64.tfs
        sha256: '1111111111111111111111111111111111111111111111111111111111111111'
    release:
      ref: tfs:github:tebako-packages/fixture:2024.1
  - version: '2024.2'
    platforms:
      aarch64-macos:
        artifact: iso-codes-2024.2.tfs
        sha256: '2222222222222222222222222222222222222222222222222222222222222222'
      x86_64-linux-gnu:
        artifact: iso-codes-2024.2-linux.tfs
        sha256: '3333333333333333333333333333333333333333333333333333333333333333'
    release:
      ref: tfs:github:tebako-packages/fixture:2024.2
- name: gtk-layer
  kind: toolkit
  versions:
  - version: '3.24.1'
    platforms:
      aarch64-macos:
        artifact: gtk-3.24.1.tfs
        sha256: '4444444444444444444444444444444444444444444444444444444444444444'
    release:
      ref: tfs:github:tebako-packages/fixture:3.24.1
  - version: '3.25.0'
    platforms:
      aarch64-macos:
        artifact: gtk-3.25.0.tfs
        sha256: '5555555555555555555555555555555555555555555555555555555555555555'
    release:
      ref: tfs:github:tebako-packages/fixture:3.25.0
"#,
        )
    }

    fn universal_fixture() -> Registry {
        registry(
            r#"
schema_version: 1
payloads:
- name: iso-codes
  kind: data
  versions:
  - version: '2024.1'
    platforms: universal
    release:
      ref: tfs:github:tebako-packages/fixture:2024.1?sha256=1111111111111111111111111111111111111111111111111111111111111111
"#,
        )
    }

    fn request(requires: Vec<Edge>, closure: &[(&str, Vec<Edge>)]) -> SolveRequest {
        SolveRequest {
            triplet: "aarch64-macos".to_string(),
            requires,
            closure: closure
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        }
    }

    fn data_edge(name: &str, constraint: &str) -> Edge {
        edge(EdgeKind::Data, name, constraint)
    }

    fn toolkit_edge(name: &str, constraint: &str) -> Edge {
        edge(EdgeKind::Toolkit, name, constraint)
    }

    fn edge(kind: EdgeKind, name: &str, constraint: &str) -> Edge {
        Edge {
            kind,
            name: Some(name.to_string()),
            engine: None,
            implementation: None,
            constraint: constraint.to_string(),
            triplets: None,
            source: None,
        }
    }

    #[test]
    fn the_maximal_assignment_is_chosen() {
        let reg = fixture();
        let regs = [&reg];
        let solved = solve(
            &regs,
            &request(
                vec![data_edge("iso-codes", ">= 2024.1")],
                &[("data iso-codes@2024.2", Vec::new())],
            ),
        )
        .expect("the set solves");
        assert_eq!(solved.assignments.len(), 1);
        assert_eq!(solved.assignments[0].version, "2024.2");
        assert_eq!(solved.assignments[0].triplet, "aarch64-macos");
    }

    #[test]
    fn a_constraint_conflict_names_the_candidates_and_reasons() {
        let reg = fixture();
        let regs = [&reg];
        let err = solve(
            &regs,
            &request(vec![data_edge("iso-codes", ">= 2099.1")], &[]),
        )
        .expect_err("the set cannot solve");
        assert_eq!(err.code, EX_TEBAKO_SOLVE);
        assert!(err.message.contains("solve-conflict"), "{}", err.message);
        assert!(
            err.message.contains("excluded: 2024.1 — constraint"),
            "{}",
            err.message
        );
        assert!(
            err.message.contains("2024.2 — constraint"),
            "{}",
            err.message
        );
        // An unauthored seed edge's source is the requirement set itself.
        assert!(
            err.message
                .contains("data iso-codes >= 2099.1 (declared by the requirement set)"),
            "{}",
            err.message
        );
    }

    #[test]
    fn an_authored_seed_source_is_the_declared_by() {
        let reg = fixture();
        let regs = [&reg];
        let mut edge = data_edge("iso-codes", ">= 2099.1");
        edge.source = Some("recipe: metanorma-cli".to_string());
        let err = solve(&regs, &request(vec![edge], &[])).expect_err("cannot solve");
        assert!(
            err.message
                .contains("data iso-codes >= 2099.1 (declared by recipe: metanorma-cli)"),
            "{}",
            err.message
        );
    }

    #[test]
    fn a_platform_gap_is_named_as_such() {
        let reg = fixture();
        let regs = [&reg];
        let mut req = request(vec![data_edge("iso-codes", "= 2024.2")], &[]);
        req.triplet = "x86_64-linux-musl".to_string();
        let err = solve(&regs, &req).expect_err("no musl row");
        assert!(err.message.contains("platform"), "{}", err.message);
    }

    #[test]
    fn one_version_per_name_is_a_pinned_conflict() {
        let reg = fixture();
        let regs = [&reg];
        let err = solve(
            &regs,
            &request(
                vec![
                    data_edge("iso-codes", ">= 2024.2"),
                    data_edge("iso-codes", "= 2024.1"),
                ],
                &[
                    ("data iso-codes@2024.1", Vec::new()),
                    ("data iso-codes@2024.2", Vec::new()),
                ],
            ),
        )
        .expect_err("two versions of one name");
        assert!(err.message.contains("pinned"), "{}", err.message);
        // Both edges are named with their sources — two unauthored seed
        // edges are declared by the requirement set itself.
        assert!(
            err.message
                .contains("data iso-codes = 2024.1 (declared by the requirement set)"),
            "{}",
            err.message
        );
        assert!(
            err.message
                .contains("data iso-codes >= 2024.2 (declared by the requirement set)"),
            "{}",
            err.message
        );
    }

    #[test]
    fn a_skipped_edge_is_recorded_not_silent() {
        let reg = fixture();
        let regs = [&reg];
        let mut edge = data_edge("iso-codes", ">= 2024.1");
        edge.triplets = Some(vec!["x86_64-linux-gnu".to_string()]);
        let solved = solve(&regs, &request(vec![edge], &[])).expect("vacuous solve");
        assert!(solved.assignments.is_empty());
        assert_eq!(solved.skipped.len(), 1);
        assert_eq!(solved.skipped[0].reason, "triplet-not-listed");
    }

    #[test]
    fn the_closure_expands_and_a_missing_entry_is_named() {
        let reg = fixture();
        let regs = [&reg];
        let gtk = toolkit_edge("gtk-layer", ">= 3.24");
        let solved = solve(
            &regs,
            &request(
                vec![data_edge("iso-codes", ">= 2024.1")],
                &[
                    ("data iso-codes@2024.2", vec![gtk]),
                    ("toolkit gtk-layer@3.25.0", Vec::new()),
                ],
            ),
        )
        .expect("the closure solves");
        assert_eq!(solved.assignments.len(), 2);
        assert!(solved.assignments.iter().any(|a| a.name == "gtk-layer"));

        let missing = solve(
            &regs,
            &request(vec![data_edge("iso-codes", ">= 2024.1")], &[]),
        )
        .expect_err("no closure entry");
        assert!(
            missing.message.contains("solve-closure-missing"),
            "{}",
            missing.message
        );
    }

    #[test]
    fn withdrawn_rows_are_not_candidates() {
        let reg = registry(
            r#"
schema_version: 1
payloads:
- name: iso-codes
  kind: data
  versions:
  - version: '2024.2'
    status: withdrawn
    platforms:
      aarch64-macos:
        artifact: iso-codes-2024.2.tfs
        sha256: '2222222222222222222222222222222222222222222222222222222222222222'
    release:
      ref: tfs:github:tebako-packages/fixture:2024.2
"#,
        );
        let regs = [&reg];
        let err = solve(
            &regs,
            &request(vec![data_edge("iso-codes", ">= 2024.1")], &[]),
        )
        .expect_err("the only row is withdrawn");
        assert!(err.message.contains("withdrawn"), "{}", err.message);
    }

    #[test]
    fn the_lock_round_trips_byte_identically() {
        let reg = fixture();
        let regs = [&reg];
        let req = request(
            vec![data_edge("iso-codes", ">= 2024.1")],
            &[("data iso-codes@2024.2", Vec::new())],
        );
        let first = solve(&regs, &req).expect("solves");
        let rendered = render_lock(&first).expect("renders");
        let parsed = parse_lock(&rendered).expect("parses");
        assert_eq!(first, parsed);
        assert_eq!(render_lock(&parsed).expect("renders"), rendered);

        let again = solve(&regs, &req).expect("solves again");
        assert_eq!(render_lock(&again).expect("renders"), rendered);
    }

    #[test]
    fn locked_refuses_drift() {
        let reg = fixture();
        let regs = [&reg];
        let solved = solve(
            &regs,
            &request(
                vec![data_edge("iso-codes", ">= 2024.1")],
                &[("data iso-codes@2024.2", Vec::new())],
            ),
        )
        .expect("solves");
        let mut stale = solved.clone();
        stale.assignments[0].version = "2024.1".to_string();
        let err = check_locked(&stale, &solved).expect_err("drift");
        assert!(err.message.contains("lock-drift"), "{}", err.message);
        check_locked(&solved, &solved).expect("no drift");
    }

    #[test]
    fn a_universal_row_locks_with_its_own_triplet_and_dash_anchor() {
        let reg = universal_fixture();
        let regs = [&reg];
        let solved = solve(
            &regs,
            &request(
                vec![data_edge("iso-codes", ">= 2024.0")],
                &[("data iso-codes@2024.1", Vec::new())],
            ),
        )
        .expect("solves");
        assert_eq!(solved.assignments[0].triplet, "universal");
        assert_eq!(solved.assignments[0].sha256, "-");
    }

    #[test]
    fn registry_order_does_not_change_the_lock() {
        let one = fixture();
        let two = fixture();
        let a = [&one, &two];
        let b = [&two, &one];
        let req = request(
            vec![data_edge("iso-codes", ">= 2024.1")],
            &[("data iso-codes@2024.2", Vec::new())],
        );
        assert_eq!(
            render_lock(&solve(&a, &req).expect("solves")).expect("renders"),
            render_lock(&solve(&b, &req).expect("solves")).expect("renders")
        );
    }

    #[test]
    fn a_runtime_edge_is_refused_by_name() {
        let reg = fixture();
        let regs = [&reg];
        let edge = Edge {
            kind: EdgeKind::Language,
            name: None,
            engine: Some("ruby".to_string()),
            implementation: None,
            constraint: ">= 3.3, < 5.0".to_string(),
            triplets: None,
            source: None,
        };
        let err = solve(&regs, &request(vec![edge], &[])).expect_err("runtime edge");
        assert!(
            err.message.contains("solve-runtime-edge"),
            "{}",
            err.message
        );
    }

    #[test]
    fn a_toolkit_edge_resolves_without_a_closure_entry() {
        // A leaf candidate still needs its closure key: the solver never
        // assumes "no dependencies" (spec 42 §2).
        let reg = fixture();
        let regs = [&reg];
        let err = solve(
            &regs,
            &request(vec![toolkit_edge("gtk-layer", ">= 3.24")], &[]),
        )
        .expect_err("closure missing");
        assert!(
            err.message.contains("solve-closure-missing"),
            "{}",
            err.message
        );
        let solved = solve(
            &regs,
            &request(
                vec![toolkit_edge("gtk-layer", ">= 3.24")],
                &[("toolkit gtk-layer@3.25.0", Vec::new())],
            ),
        )
        .expect("solves with the leaf entry");
        assert_eq!(solved.assignments[0].version, "3.25.0");
    }

    /// The deliberately conflicting DEPENDS set (tebako#1163): two slices
    /// require disjoint ranges of one shared payload. The conflict names
    /// BOTH edges and BOTH sources — the failing one and the one whose
    /// pick pinned the name.
    #[test]
    fn a_conflict_between_two_payload_edges_names_both_edges_and_their_sources() {
        let reg = registry(
            r#"
schema_version: 1
payloads:
- name: slice-a
  kind: toolkit
  versions:
  - version: '1.0.0'
    platforms:
      aarch64-macos:
        artifact: slice-a-1.0.0.tfs
        sha256: 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'
    release:
      ref: tfs:github:tebako-packages/fixture:1.0.0
- name: slice-b
  kind: toolkit
  versions:
  - version: '1.0.0'
    platforms:
      aarch64-macos:
        artifact: slice-b-1.0.0.tfs
        sha256: 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb'
    release:
      ref: tfs:github:tebako-packages/fixture:1.0.0
- name: shared
  kind: data
  versions:
  - version: '3.5.0'
    platforms:
      aarch64-macos:
        artifact: shared-3.5.0.tfs
        sha256: 'cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc'
    release:
      ref: tfs:github:tebako-packages/fixture:3.5.0
  - version: '4.1.0'
    platforms:
      aarch64-macos:
        artifact: shared-4.1.0.tfs
        sha256: 'dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd'
    release:
      ref: tfs:github:tebako-packages/fixture:4.1.0
"#,
        );
        let regs = [&reg];
        let err = solve(
            &regs,
            &request(
                vec![
                    toolkit_edge("slice-a", ">= 1.0"),
                    toolkit_edge("slice-b", ">= 1.0"),
                ],
                &[
                    ("toolkit slice-a@1.0.0", vec![data_edge("shared", ">= 4.0")]),
                    ("toolkit slice-b@1.0.0", vec![data_edge("shared", "< 4.0")]),
                    ("data shared@3.5.0", Vec::new()),
                    ("data shared@4.1.0", Vec::new()),
                ],
            ),
        )
        .expect_err("the two edges cannot both hold");
        assert_eq!(err.code, EX_TEBAKO_SOLVE);
        // Both edges and both sources are named, whichever orientation
        // the deepest conflict renders in.
        for needle in [
            "solve-conflict:",
            "data shared < 4.0 (declared by toolkit slice-b@1.0.0)",
            "data shared >= 4.0 (declared by toolkit slice-a@1.0.0)",
            "pinned: shared",
            "one version per name",
        ] {
            assert!(err.message.contains(needle), "{needle}\n{}", err.message);
        }
    }

    #[test]
    fn lock_drift_names_the_drifted_dropped_and_added_rows() {
        let reg = fixture();
        let regs = [&reg];
        let solved = solve(
            &regs,
            &request(
                vec![data_edge("iso-codes", ">= 2024.1")],
                &[("data iso-codes@2024.2", Vec::new())],
            ),
        )
        .expect("solves");

        // A drifted entry: the lock holds a version the solve no longer
        // picks.
        let mut stale = solved.clone();
        stale.assignments[0].version = "2024.1".to_string();
        let err = check_locked(&stale, &solved).expect_err("drift");
        assert!(
            err.message.contains(
                "drifted: data iso-codes locked 2024.1 (aarch64-macos) solved 2024.2 (aarch64-macos)"
            ),
            "{}",
            err.message
        );

        // A dropped entry: the lock holds a row the solve no longer
        // assigns at all.
        let mut grown = solved.clone();
        grown.assignments.push(Assignment {
            kind: EdgeKind::Toolkit,
            name: "gtk-layer".to_string(),
            version: "3.25.0".to_string(),
            triplet: "aarch64-macos".to_string(),
            sha256: "5555555555555555555555555555555555555555555555555555555555555555".to_string(),
        });
        grown.assignments.sort();
        let err = check_locked(&grown, &solved).expect_err("dropped");
        assert!(
            err.message
                .contains("dropped: toolkit gtk-layer 3.25.0 (aarch64-macos)"),
            "{}",
            err.message
        );
        // A row that agrees on both sides is NOT drift — only the named
        // differences print.
        assert!(
            !err.message.contains("drifted: data iso-codes"),
            "{}",
            err.message
        );
        let err = check_locked(&solved, &grown).expect_err("added");
        assert!(
            err.message
                .contains("added: toolkit gtk-layer 3.25.0 (aarch64-macos)"),
            "{}",
            err.message
        );

        // An anchor-only drift (same version, different digest) is named
        // as such.
        let mut repinned = solved.clone();
        repinned.assignments[0].sha256 =
            "9999999999999999999999999999999999999999999999999999999999999999".to_string();
        let err = check_locked(&repinned, &solved).expect_err("anchor drift");
        assert!(
            err.message
                .contains("drifted: data iso-codes 2024.2 (aarch64-macos) anchor 999999999999 -> 222222222222"),
            "{}",
            err.message
        );
    }

    /// The property suite's find (tebako#1163): the assignment is keyed
    /// `(kind, name)` (spec 42 §4) — a data slice and a toolkit sharing
    /// one name are TWO payloads and both resolve. Name-only keying
    /// silently dropped the second edge.
    #[test]
    fn a_data_slice_and_a_toolkit_of_one_name_are_two_payloads() {
        let data_reg = registry(
            r#"
schema_version: 1
payloads:
- name: shared
  kind: data
  versions:
  - version: '2.0'
    platforms:
      aarch64-macos:
        artifact: shared-data-2.0.tfs
        sha256: 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'
    release:
      ref: tfs:github:tebako-packages/fixture:2.0
"#,
        );
        let toolkit_reg = registry(
            r#"
schema_version: 1
payloads:
- name: shared
  kind: toolkit
  versions:
  - version: '3.0'
    platforms:
      aarch64-macos:
        artifact: shared-toolkit-3.0.tfs
        sha256: 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb'
    release:
      ref: tfs:github:tebako-packages/fixture:3.0
"#,
        );
        let regs = [&data_reg, &toolkit_reg];
        let solved = solve(
            &regs,
            &request(
                vec![
                    data_edge("shared", ">= 1.0"),
                    toolkit_edge("shared", ">= 1.0"),
                ],
                &[
                    ("data shared@2.0", Vec::new()),
                    ("toolkit shared@3.0", Vec::new()),
                ],
            ),
        )
        .expect("both payloads resolve");
        assert_eq!(solved.assignments.len(), 2);
        assert_eq!(solved.assignments[0].kind, EdgeKind::Data);
        assert_eq!(solved.assignments[0].version, "2.0");
        assert_eq!(solved.assignments[1].kind, EdgeKind::Toolkit);
        assert_eq!(solved.assignments[1].version, "3.0");
    }

    /// The deterministic report rows (spec 42 §5): the same version
    /// excluded in two documents for different reasons renders one reason
    /// by the fixed priority — the yank outranks the platform gap —
    /// whichever order the documents are configured in.
    #[test]
    fn an_exclusion_reason_never_depends_on_registry_order() {
        let withdrawn_reg = registry(
            r#"
schema_version: 1
payloads:
- name: iso-codes
  kind: data
  versions:
  - version: '2024.2'
    status: withdrawn
    platforms:
      aarch64-macos:
        artifact: iso-codes-2024.2.tfs
        sha256: '2222222222222222222222222222222222222222222222222222222222222222'
    release:
      ref: tfs:github:tebako-packages/fixture:2024.2
"#,
        );
        let gap_reg = registry(
            r#"
schema_version: 1
payloads:
- name: iso-codes
  kind: data
  versions:
  - version: '2024.2'
    platforms:
      x86_64-linux-gnu:
        artifact: iso-codes-2024.2-linux.tfs
        sha256: '3333333333333333333333333333333333333333333333333333333333333333'
    release:
      ref: tfs:github:tebako-packages/fixture:2024.2
"#,
        );
        let req = request(vec![data_edge("iso-codes", ">= 2024.1")], &[]);
        for regs in [[&withdrawn_reg, &gap_reg], [&gap_reg, &withdrawn_reg]] {
            let err = solve(&regs, &req).expect_err("no live row");
            assert!(
                err.message.contains("2024.2 — withdrawn"),
                "{}",
                err.message
            );
        }
    }

    /// The recursive five-level tree (tebako#1163; the solver half of arc
    /// 06's fixture family — the mount half is tfs/tests/nested_mounts.rs
    /// and hello-runtimes): lv-a requires lv-b requires … requires lv-e.
    /// The assignment is the maximal one at every level, and the rendered
    /// lock is byte-identical across re-runs and registry order.
    #[test]
    fn a_five_level_tree_resolves_deterministically() {
        let reg = registry(
            r#"
schema_version: 1
payloads:
- name: lv-a
  kind: data
  versions:
  - version: '1.0'
    platforms:
      aarch64-macos:
        artifact: lv-a-1.0.tfs
        sha256: 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'
    release:
      ref: tfs:github:tebako-packages/fixture:1.0
  - version: '2.0'
    platforms:
      aarch64-macos:
        artifact: lv-a-2.0.tfs
        sha256: 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb'
    release:
      ref: tfs:github:tebako-packages/fixture:2.0
- name: lv-b
  kind: data
  versions:
  - version: '1.0'
    platforms:
      aarch64-macos:
        artifact: lv-b-1.0.tfs
        sha256: 'cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc'
    release:
      ref: tfs:github:tebako-packages/fixture:1.0
  - version: '2.0'
    platforms:
      aarch64-macos:
        artifact: lv-b-2.0.tfs
        sha256: 'dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd'
    release:
      ref: tfs:github:tebako-packages/fixture:2.0
- name: lv-c
  kind: data
  versions:
  - version: '1.0'
    platforms:
      aarch64-macos:
        artifact: lv-c-1.0.tfs
        sha256: 'eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee'
    release:
      ref: tfs:github:tebako-packages/fixture:1.0
  - version: '2.0'
    platforms:
      aarch64-macos:
        artifact: lv-c-2.0.tfs
        sha256: 'ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff'
    release:
      ref: tfs:github:tebako-packages/fixture:2.0
- name: lv-d
  kind: data
  versions:
  - version: '1.0'
    platforms:
      aarch64-macos:
        artifact: lv-d-1.0.tfs
        sha256: '1111111111111111111111111111111111111111111111111111111111111111'
    release:
      ref: tfs:github:tebako-packages/fixture:1.0
  - version: '2.0'
    platforms:
      aarch64-macos:
        artifact: lv-d-2.0.tfs
        sha256: '2222222222222222222222222222222222222222222222222222222222222222'
    release:
      ref: tfs:github:tebako-packages/fixture:2.0
- name: lv-e
  kind: data
  versions:
  - version: '1.0'
    platforms:
      aarch64-macos:
        artifact: lv-e-1.0.tfs
        sha256: '3333333333333333333333333333333333333333333333333333333333333333'
    release:
      ref: tfs:github:tebako-packages/fixture:1.0
  - version: '2.0'
    platforms:
      aarch64-macos:
        artifact: lv-e-2.0.tfs
        sha256: '4444444444444444444444444444444444444444444444444444444444444444'
    release:
      ref: tfs:github:tebako-packages/fixture:2.0
"#,
        );
        // The closure: every candidate of every level requires the next
        // level; the leaves declare their own empty requires:.
        let levels = ["lv-a", "lv-b", "lv-c", "lv-d", "lv-e"];
        let closure: Vec<(String, Vec<Edge>)> = levels
            .iter()
            .enumerate()
            .flat_map(|(i, name)| {
                ["1.0", "2.0"].into_iter().map(move |v| {
                    let children = match levels.get(i + 1) {
                        Some(next) => vec![data_edge(next, ">= 1.0")],
                        None => Vec::new(),
                    };
                    (format!("data {name}@{v}"), children)
                })
            })
            .collect();
        let closure: Vec<(&str, Vec<Edge>)> = closure
            .iter()
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect();
        let req = request(vec![data_edge("lv-a", ">= 1.0")], &closure);

        let solved = solve(&[&reg], &req).expect("the five-level tree solves");
        let names: Vec<&str> = solved.assignments.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["lv-a", "lv-b", "lv-c", "lv-d", "lv-e"]);
        for assignment in &solved.assignments {
            assert_eq!(assignment.version, "2.0", "the maximal pick at its level");
        }

        // Byte-identical across re-runs and registry order, and the lock
        // round-trips (spec 42 §4/§6).
        let rendered = render_lock(&solved).expect("renders");
        assert_eq!(
            render_lock(&solve(&[&reg], &req).expect("re-solves")).expect("renders"),
            rendered
        );
        let reg2 = registry(&reg.to_yaml().expect("the fixture serializes"));
        let reversed = solve(&[&reg2, &reg], &req).expect("solves reversed");
        let forward = solve(&[&reg, &reg2], &req).expect("solves forward");
        assert_eq!(
            render_lock(&reversed).expect("renders"),
            render_lock(&forward).expect("renders")
        );
        assert_eq!(render_lock(&forward).expect("renders"), rendered);
        let parsed = parse_lock(&rendered).expect("parses");
        assert_eq!(parsed, solved);
        assert_eq!(render_lock(&parsed).expect("renders"), rendered);
    }

    fn graph_registry() -> Registry {
        let mut yaml = String::from("schema_version: 1\npayloads:\n");
        for name in ["root", "left", "right", "leaf"] {
            yaml.push_str(&format!(
                "- name: {name}\n  kind: data\n  versions:\n  - version: '1.0'\n    platforms:\n      aarch64-macos:\n        artifact: {name}-1.0.tfs\n        sha256: '{}'\n    release:\n      ref: tfs:github:tebako-packages/fixture:1.0\n",
                "1".repeat(64)
            ));
        }
        registry(&yaml)
    }

    /// Spec 42 §2: a cycle is a named error, never silently resolved and
    /// never a stack overflow — the refusal names the path as declared.
    #[test]
    fn a_cycle_is_named_with_its_path() {
        let reg = graph_registry();
        let req = request(
            vec![data_edge("root", ">= 1.0")],
            &[
                ("data root@1.0", vec![data_edge("left", ">= 1.0")]),
                ("data left@1.0", vec![data_edge("root", ">= 1.0")]),
            ],
        );
        let err = solve(&[&reg], &req).expect_err("the closure loops");
        assert_eq!(err.code, EX_TEBAKO_SOLVE);
        assert!(err.message.starts_with("solve-cycle: "), "{}", err.message);
        assert!(
            err.message
                .contains("data root@1.0 -> data left@1.0 -> data root@1.0"),
            "{}",
            err.message
        );
        assert!(
            err.message
                .contains("data root >= 1.0 (declared by data left@1.0)"),
            "{}",
            err.message
        );
    }

    /// Spec 42 §2: a payload repeated across two branches is a DAG, not a
    /// cycle, and it resolves once.
    #[test]
    fn a_diamond_is_not_a_cycle_and_resolves_once() {
        let reg = graph_registry();
        let req = request(
            vec![data_edge("root", ">= 1.0")],
            &[
                (
                    "data root@1.0",
                    vec![data_edge("left", ">= 1.0"), data_edge("right", ">= 1.0")],
                ),
                ("data left@1.0", vec![data_edge("leaf", ">= 1.0")]),
                ("data right@1.0", vec![data_edge("leaf", ">= 1.0")]),
                ("data leaf@1.0", Vec::new()),
            ],
        );
        let solved = solve(&[&reg], &req).expect("a diamond resolves");
        let names: Vec<&str> = solved.assignments.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["leaf", "left", "right", "root"]);
    }

    /// A cyclic branch is abandoned (spec 42 §4's monotonicity law): a
    /// higher candidate that closes a loop does not unsolve the set when
    /// an acyclic lower candidate exists.
    #[test]
    fn a_cyclic_candidate_backtracks_to_the_acyclic_one() {
        let reg = registry(
            r#"
schema_version: 1
payloads:
- name: root
  kind: data
  versions:
  - version: '1.0'
    platforms:
      aarch64-macos:
        artifact: root-1.0.tfs
        sha256: 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'
    release:
      ref: tfs:github:tebako-packages/fixture:1.0
  - version: '2.0'
    platforms:
      aarch64-macos:
        artifact: root-2.0.tfs
        sha256: 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb'
    release:
      ref: tfs:github:tebako-packages/fixture:2.0
- name: side
  kind: data
  versions:
  - version: '1.0'
    platforms:
      aarch64-macos:
        artifact: side-1.0.tfs
        sha256: 'cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc'
    release:
      ref: tfs:github:tebako-packages/fixture:1.0
"#,
        );
        let req = request(
            vec![data_edge("root", ">= 1.0")],
            &[
                ("data root@2.0", vec![data_edge("side", ">= 1.0")]),
                ("data side@1.0", vec![data_edge("root", ">= 1.0")]),
                ("data root@1.0", Vec::new()),
            ],
        );
        let solved = solve(&[&reg], &req).expect("backtracks to the acyclic candidate");
        assert_eq!(solved.assignments.len(), 1);
        assert_eq!(solved.assignments[0].name, "root");
        assert_eq!(solved.assignments[0].version, "1.0");
    }

    /// Two roots can each start their own path and still meet into a
    /// loop once both ends are assigned: the path-based cycle check
    /// alone sees neither, so the assigned closure graph must be checked
    /// too. The higher alpha closes the loop with beta and is abandoned
    /// for the acyclic lower candidate.
    #[test]
    fn two_roots_meeting_into_a_loop_backtrack_to_acyclic_candidate() {
        let reg = registry(
            r#"
schema_version: 1
payloads:
- name: alpha
  kind: toolkit
  versions:
  - version: '1.0.0'
    platforms:
      aarch64-macos:
        artifact: alpha-1.0.0.tfs
        sha256: 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'
    release:
      ref: tfs:github:tebako-packages/fixture:1.0.0
  - version: '3.0'
    platforms:
      aarch64-macos:
        artifact: alpha-3.0.tfs
        sha256: 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb'
    release:
      ref: tfs:github:tebako-packages/fixture:3.0
- name: beta
  kind: data
  versions:
  - version: '1.1'
    platforms:
      aarch64-macos:
        artifact: beta-1.1.tfs
        sha256: 'cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc'
    release:
      ref: tfs:github:tebako-packages/fixture:1.1
  - version: '2.1'
    platforms:
      aarch64-macos:
        artifact: beta-2.1.tfs
        sha256: 'dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd'
    release:
      ref: tfs:github:tebako-packages/fixture:2.1
"#,
        );
        let req = request(
            vec![toolkit_edge("alpha", "!= 1.1"), data_edge("beta", ">= 0")],
            &[
                ("data beta@2.1", vec![toolkit_edge("alpha", "!= 1.1")]),
                ("toolkit alpha@3.0", vec![data_edge("beta", ">= 0")]),
                ("data beta@1.1", Vec::new()),
                ("toolkit alpha@1.0.0", Vec::new()),
            ],
        );
        let solved = solve(&[&reg], &req).expect("the acyclic assignment solves");
        let pairs: Vec<(String, String)> = solved
            .assignments
            .iter()
            .map(|a| (a.name.clone(), a.version.clone()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("beta".to_string(), "2.1".to_string()),
                ("alpha".to_string(), "1.0.0".to_string()),
            ]
        );
    }

    /// Spec 42 §6's explicit invalidation: a lockfile whose registries:
    /// snapshot no longer matches the documents in hand is refused by
    /// name, never silently re-solved.
    #[test]
    fn a_stale_registry_snapshot_is_refused_by_name() {
        let reg = fixture();
        let mut lock = solve(&[&reg], &request(Vec::new(), &[])).expect("empty set solves");
        lock.registries = vec![RegistrySnapshot {
            snapshot: "aa".repeat(32),
        }];
        check_locked(&lock, &lock).expect("same snapshot is not drift");
        let mut stale = lock.clone();
        stale.registries = vec![RegistrySnapshot {
            snapshot: "bb".repeat(32),
        }];
        let err = check_locked(&stale, &lock).expect_err("stale snapshot");
        assert_eq!(err.code, EX_TEBAKO_SOLVE);
        assert!(
            err.message.contains("lock-stale-registry"),
            "{}",
            err.message
        );
        assert!(
            err.message
                .contains(&format!("locked:  {}", "bb".repeat(32))),
            "{}",
            err.message
        );
        assert!(
            err.message
                .contains(&format!("current: {}", "aa".repeat(32))),
            "{}",
            err.message
        );
    }

    /// Spec 42 §6's lockfile wire: the registries rows are snapshot
    /// mappings and the bytes round-trip identically.
    #[test]
    fn lockfile_snapshot_rows_round_trip_byte_identically() {
        let reg = fixture();
        let mut lock = solve(&[&reg], &request(Vec::new(), &[])).expect("empty set solves");
        lock.registries = vec![
            RegistrySnapshot {
                snapshot: "ab".repeat(32),
            },
            RegistrySnapshot {
                snapshot: "cd".repeat(32),
            },
        ];
        let rendered = render_lock(&lock).expect("renders");
        assert!(rendered.contains("registries:"), "{rendered}");
        assert!(rendered.contains("- snapshot:"), "{rendered}");
        let parsed = parse_lock(&rendered).expect("parses");
        assert_eq!(parsed, lock);
        assert_eq!(render_lock(&parsed).expect("renders"), rendered);
    }

    /// Spec 42 §2/§6: a skipped row is part of the lockfile verdict —
    /// changed, dropped, or added skipped rows are named drift.
    #[test]
    fn skipped_row_drift_is_named() {
        let reg = fixture();
        let skipped_edge = Edge {
            triplets: Some(vec!["x86_64-linux-gnu".to_string()]),
            ..data_edge("iso-codes", ">= 2024.1")
        };
        let solved = solve(&[&reg], &request(vec![skipped_edge], &[])).expect("skipped set solves");
        assert_eq!(solved.skipped.len(), 1);
        check_locked(&solved, &solved).expect("no drift");

        let mut no_skip = solved.clone();
        no_skip.skipped.clear();
        let err = check_locked(&solved, &no_skip).expect_err("skipped dropped");
        assert!(err.message.contains("lock-drift"), "{}", err.message);
        assert!(
            err.message.contains(
                "skipped-dropped: data iso-codes >= 2024.1 on aarch64-macos (triplet-not-listed)"
            ),
            "{}",
            err.message
        );
        let err = check_locked(&no_skip, &solved).expect_err("skipped added");
        assert!(
            err.message.contains(
                "skipped-added: data iso-codes >= 2024.1 on aarch64-macos (triplet-not-listed)"
            ),
            "{}",
            err.message
        );

        let mut changed = solved.clone();
        changed.skipped[0].reason = "changed-reason".to_string();
        let err = check_locked(&changed, &solved).expect_err("skipped drifted");
        assert!(
            err.message.contains(
                "skipped-drifted: data iso-codes >= 2024.1 on aarch64-macos locked changed-reason solved triplet-not-listed"
            ),
            "{}",
            err.message
        );
    }
}
