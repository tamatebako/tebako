//! `tebako search <term>... [--registry <path-or-ref>]... [--json]` — the
//! catalog search verb (spec 54 §2).
//!
//! Search is a CLIENT over the published catalogs, never a service: the
//! registry has no default search host (spec 04 §2), so the verb reads the
//! catalog documents the machine already knows — every registered
//! registry's `payloads:` rows and its `packages:` catalog rows (the
//! registry-of-registries axis, spec 04 §2a), or the sources named with
//! `--registry`. Each source is read through the dispatch-time registry
//! cache ([`tebako_shim::regcache`]): fresh cache → no fetch, stale cache
//! → fetch, `TEBAKO_OFFLINE=1` / the air-gap mode → cache-or-named-error.
//! No document is chased: a `packages:` row is listed with the registry
//! reference it names, and `tebako install <name>` performs the one-hop
//! chase itself.
//!
//! A source that cannot be read is a recorded warning, never a silent
//! empty result; when NO source could be read the failure is the named
//! error (the offline / manifest / io class of the failing reads).

use std::path::{Path, PathBuf};

use tebako_resolve::registry::{Registry, RegistryPackage, RegistryPayload};
use tebako_shim::{config, regcache, Ctx};

use crate::error::TebakoError;

const EX_USAGE: i32 = 64;
const EX_TEBAKO_UNAVAILABLE: i32 = 69;

/// The ranking tiers: an exact name hit outranks a prefix, a prefix a
/// substring, and every name hit outranks a hit on a descriptive field.
const RANK_NAME_EXACT: u32 = 100;
const RANK_NAME_PREFIX: u32 = 80;
const RANK_NAME_SUBSTRING: u32 = 60;
const RANK_ENTRYPOINT_EXACT: u32 = 50;
const RANK_ENTRYPOINT: u32 = 40;
const RANK_AXIS: u32 = 30;
const RANK_VERSION: u32 = 25;
const RANK_SUMMARY: u32 = 20;

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, code)
}

/// One matched payload row of a catalog document.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub name: String,
    pub kind: &'static str,
    pub engine: Option<String>,
    pub implementation: Option<String>,
    /// The row's versions in registry order, withdrawn/blocked rows
    /// annotated with their status (`1.2.3 (withdrawn)`).
    pub versions: Vec<String>,
    pub default: Option<String>,
    pub entrypoints: Vec<String>,
    /// The source document the row came from (a reference or a path).
    pub source: String,
    /// The fields the terms matched (`name`, `entrypoint`, `version`, …).
    pub matched: Vec<&'static str>,
    pub score: u32,
}

/// One matched `packages:` row — a catalog entry naming a feedstock's
/// registry (spec 04 §2a), never a payload the source itself serves.
#[derive(Debug, Clone, PartialEq)]
pub struct CatalogHit {
    pub name: String,
    pub kind: Option<String>,
    pub summary: Option<String>,
    /// The registry reference the row points at.
    pub registry: String,
    pub source: String,
    pub matched: Vec<&'static str>,
    pub score: u32,
}

/// A source document that could not be read (a soft hop failure).
#[derive(Debug, Clone, PartialEq)]
pub struct Warning {
    pub source: String,
    pub reason: String,
}

fn kind_name(kind: tpkg::PayloadKind) -> &'static str {
    match kind {
        tpkg::PayloadKind::App => "app",
        tpkg::PayloadKind::Data => "data",
        tpkg::PayloadKind::Toolkit => "toolkit",
        tpkg::PayloadKind::Runtime => "runtime",
        tpkg::PayloadKind::Language => "language",
    }
}

fn name_rank(name: &str, term: &str) -> Option<u32> {
    if name == term {
        Some(RANK_NAME_EXACT)
    } else if name.starts_with(term) {
        Some(RANK_NAME_PREFIX)
    } else if name.contains(term) {
        Some(RANK_NAME_SUBSTRING)
    } else {
        None
    }
}

fn contains_rank(haystack: &str, term: &str, exact: u32, contains: u32) -> Option<u32> {
    if haystack == term {
        Some(exact)
    } else if haystack.contains(term) {
        Some(contains)
    } else {
        None
    }
}

/// The best-ranked field one term matches on a payload row.
fn payload_term_rank(p: &RegistryPayload, term: &str) -> Option<(u32, &'static str)> {
    if let Some(rank) = name_rank(&p.name.to_lowercase(), term) {
        return Some((rank, "name"));
    }
    for v in &p.versions {
        for ep in &v.entrypoints {
            if let Some(rank) = contains_rank(
                &ep.to_lowercase(),
                term,
                RANK_ENTRYPOINT_EXACT,
                RANK_ENTRYPOINT,
            ) {
                return Some((rank, "entrypoint"));
            }
        }
    }
    if contains_rank(kind_name(p.kind), term, RANK_AXIS, RANK_AXIS).is_some() {
        return Some((RANK_AXIS, "kind"));
    }
    if let Some(engine) = &p.engine {
        if contains_rank(&engine.to_lowercase(), term, RANK_AXIS, RANK_AXIS).is_some() {
            return Some((RANK_AXIS, "engine"));
        }
    }
    if let Some(implementation) = &p.implementation {
        if contains_rank(&implementation.to_lowercase(), term, RANK_AXIS, RANK_AXIS).is_some() {
            return Some((RANK_AXIS, "implementation"));
        }
    }
    for v in &p.versions {
        if contains_rank(&v.version.to_lowercase(), term, RANK_VERSION, RANK_VERSION).is_some() {
            return Some((RANK_VERSION, "version"));
        }
    }
    None
}

/// The best-ranked field one term matches on a `packages:` catalog row.
fn catalog_term_rank(row: &RegistryPackage, term: &str) -> Option<(u32, &'static str)> {
    if let Some(rank) = name_rank(&row.name.to_lowercase(), term) {
        return Some((rank, "name"));
    }
    if let Some(kind) = &row.kind {
        if contains_rank(kind_name(*kind), term, RANK_AXIS, RANK_AXIS).is_some() {
            return Some((RANK_AXIS, "kind"));
        }
    }
    if let Some(summary) = &row.summary {
        if contains_rank(&summary.to_lowercase(), term, RANK_SUMMARY, RANK_SUMMARY).is_some() {
            return Some((RANK_SUMMARY, "summary"));
        }
    }
    None
}

fn push_label(matched: &mut Vec<&'static str>, label: &'static str) {
    if !matched.contains(&label) {
        matched.push(label);
    }
}

fn score_payload(p: &RegistryPayload, source: &str, terms: &[String]) -> Option<Hit> {
    let mut score = 0u32;
    let mut matched: Vec<&'static str> = Vec::new();
    for term in terms {
        let (rank, label) = payload_term_rank(p, term)?;
        score += rank;
        push_label(&mut matched, label);
    }
    let entrypoints: Vec<String> = {
        let mut names: Vec<String> = Vec::new();
        for v in &p.versions {
            for ep in &v.entrypoints {
                if !names.contains(ep) {
                    names.push(ep.clone());
                }
            }
        }
        names
    };
    let versions: Vec<String> = p
        .versions
        .iter()
        .map(|v| {
            if v.is_withdrawn() || v.is_blocked() {
                format!("{} ({})", v.version, v.status_display())
            } else {
                v.version.clone()
            }
        })
        .collect();
    Some(Hit {
        name: p.name.clone(),
        kind: kind_name(p.kind),
        engine: p.engine.clone(),
        implementation: p.implementation.clone(),
        versions,
        default: p.default.clone(),
        entrypoints,
        source: source.to_string(),
        matched,
        score,
    })
}

fn score_catalog(row: &RegistryPackage, source: &str, terms: &[String]) -> Option<CatalogHit> {
    let mut score = 0u32;
    let mut matched: Vec<&'static str> = Vec::new();
    for term in terms {
        let (rank, label) = catalog_term_rank(row, term)?;
        score += rank;
        push_label(&mut matched, label);
    }
    Some(CatalogHit {
        name: row.name.clone(),
        kind: row.kind.map(kind_name).map(str::to_string),
        summary: row.summary.clone(),
        registry: row.registry.clone(),
        source: source.to_string(),
        matched,
        score,
    })
}

/// Collect the matches of one parsed catalog document into `hits` /
/// `catalog`. Every term must match somewhere on the row (AND across
/// terms, OR across fields); matching is case-insensitive substring.
pub fn collect(
    source: &str,
    registry: &Registry,
    terms: &[String],
    hits: &mut Vec<Hit>,
    catalog: &mut Vec<CatalogHit>,
) {
    for p in &registry.payloads {
        if let Some(hit) = score_payload(p, source, terms) {
            hits.push(hit);
        }
    }
    for row in &registry.packages {
        if let Some(hit) = score_catalog(row, source, terms) {
            catalog.push(hit);
        }
    }
}

fn sort_hits(hits: &mut [Hit]) {
    hits.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.source.cmp(&b.source))
    });
}

fn sort_catalog(catalog: &mut [CatalogHit]) {
    catalog.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.source.cmp(&b.source))
    });
}

// ---------------------------------------------------------------------
// rendering
// ---------------------------------------------------------------------

fn s(text: &str) -> tebako_json::Value {
    tebako_json::Value::String(text.to_string())
}

fn opt_str(v: Option<&str>) -> tebako_json::Value {
    match v {
        Some(t) => s(t),
        None => tebako_json::Value::Null,
    }
}

fn obj(members: Vec<(&str, tebako_json::Value)>) -> tebako_json::Value {
    tebako_json::Value::Object(
        members
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

fn arr(items: Vec<tebako_json::Value>) -> tebako_json::Value {
    tebako_json::Value::Array(items)
}

fn json_doc(
    terms: &[String],
    sources: &[String],
    warnings: &[Warning],
    hits: &[Hit],
    catalog: &[CatalogHit],
) -> String {
    let doc = obj(vec![
        ("search_schema", tebako_json::Value::Number("1".into())),
        ("terms", arr(terms.iter().map(|t| s(t)).collect())),
        ("sources", arr(sources.iter().map(|t| s(t)).collect())),
        (
            "warnings",
            arr(warnings
                .iter()
                .map(|w| obj(vec![("source", s(&w.source)), ("reason", s(&w.reason))]))
                .collect()),
        ),
        (
            "results",
            arr(hits
                .iter()
                .map(|h| {
                    obj(vec![
                        ("name", s(&h.name)),
                        ("kind", s(h.kind)),
                        ("engine", opt_str(h.engine.as_deref())),
                        ("implementation", opt_str(h.implementation.as_deref())),
                        ("versions", arr(h.versions.iter().map(|v| s(v)).collect())),
                        ("default", opt_str(h.default.as_deref())),
                        (
                            "entrypoints",
                            arr(h.entrypoints.iter().map(|e| s(e)).collect()),
                        ),
                        ("source", s(&h.source)),
                        ("matched", arr(h.matched.iter().map(|m| s(m)).collect())),
                        ("score", tebako_json::Value::Number(h.score.to_string())),
                    ])
                })
                .collect()),
        ),
        (
            "catalog",
            arr(catalog
                .iter()
                .map(|c| {
                    obj(vec![
                        ("name", s(&c.name)),
                        ("kind", opt_str(c.kind.as_deref())),
                        ("summary", opt_str(c.summary.as_deref())),
                        ("registry", s(&c.registry)),
                        ("source", s(&c.source)),
                        ("matched", arr(c.matched.iter().map(|m| s(m)).collect())),
                        ("score", tebako_json::Value::Number(c.score.to_string())),
                    ])
                })
                .collect()),
        ),
    ]);
    format!("{}\n", tebako_json::to_string(&doc))
}

/// How many versions / entrypoints the human line renders before capping
/// (the `--json` document carries the full lists).
const HUMAN_VERSIONS: usize = 6;
const HUMAN_ENTRYPOINTS: usize = 6;

fn capped(items: &[String], limit: usize) -> String {
    if items.len() <= limit {
        return items.join(", ");
    }
    format!(
        "{}, … (+{} more)",
        items[..limit].join(", "),
        items.len() - limit
    )
}

fn human_doc(
    terms: &[String],
    warnings: &[Warning],
    hits: &[Hit],
    catalog: &[CatalogHit],
    loaded: usize,
) -> String {
    let mut out = String::new();
    for w in warnings {
        out.push_str(&format!("warning: {}: {}\n", w.source, w.reason));
    }
    if hits.is_empty() && catalog.is_empty() {
        out.push_str(&format!(
            "no payload matches '{}' in {loaded} catalog source(s)\n",
            terms.join(" ")
        ));
        return out;
    }
    for h in hits {
        let mut line = format!("{} ({}):", h.name, h.kind);
        if h.engine.is_some() || h.implementation.is_some() {
            let engine = h.engine.as_deref().unwrap_or("-");
            line.push_str(&format!(" engine {engine}"));
            if let Some(impl_name) = &h.implementation {
                line.push_str(&format!(" ({impl_name})"));
            }
        }
        line.push_str(&format!(
            " versions {}",
            capped(&h.versions, HUMAN_VERSIONS)
        ));
        if let Some(default) = &h.default {
            line.push_str(&format!(" [default {default}]"));
        }
        // The entrypoint list is what a command-name search matched on, and
        // it can be dozens of names long (metanorma declares 65) — it is
        // shown when the match was on an entrypoint, capped.
        if h.matched.contains(&"entrypoint") && !h.entrypoints.is_empty() {
            line.push_str(&format!(
                " entrypoints: {}",
                capped(&h.entrypoints, HUMAN_ENTRYPOINTS)
            ));
        }
        line.push_str(&format!("  <- {}", h.source));
        out.push_str(&line);
        out.push('\n');
    }
    if !catalog.is_empty() {
        if !hits.is_empty() {
            out.push('\n');
        }
        out.push_str("catalog entries (each names the registry that serves it):\n");
        for c in catalog {
            let mut line = format!("  {} ({})", c.name, c.kind.as_deref().unwrap_or("-"));
            if let Some(summary) = &c.summary {
                line.push_str(&format!(" - {summary}"));
            }
            line.push_str(&format!(" -> {}  <- {}", c.registry, c.source));
            out.push_str(&line);
            out.push('\n');
        }
    }
    if !hits.is_empty() {
        out.push_str(
            "\nnext: tebako install <name>@<version>  (install resolves the row and its runtime)\n",
        );
    }
    out
}

// ---------------------------------------------------------------------
// run
// ---------------------------------------------------------------------

/// `tebako search <term>... [--registry <path-or-ref>]... [--json]`.
///
/// Sources: the registered registries when no `--registry` is given, the
/// named documents otherwise. Returns the rendered report and the verdict
/// code (0 for a completed search, with or without matches).
pub fn run(
    home: &Path,
    terms: &[String],
    registries: &[String],
    json: bool,
) -> Result<(String, i32), TebakoError> {
    if terms.is_empty() {
        return Err(err(
            EX_USAGE,
            "tebako search needs a term (usage: tebako search <term>... [--registry <path-or-ref>]... [--json])",
        ));
    }
    if let Some(empty) = terms.iter().find(|t| t.trim().is_empty()) {
        return Err(err(
            EX_USAGE,
            format!("tebako search: the term '{empty}' is empty — a search term names something to look for"),
        ));
    }
    let lowered: Vec<String> = terms.iter().map(|t| t.to_lowercase()).collect();
    let ctx = Ctx {
        home: home.to_path_buf(),
        cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")),
        env: std::env::vars().collect(),
    };
    let sources: Vec<String> = if registries.is_empty() {
        let cfg = config::load_config(home).map_err(|e| err(i32::from(e.code), e.message))?;
        cfg.registries
            .iter()
            .map(|e| e.reference().to_string())
            .collect()
    } else {
        registries.to_vec()
    };
    if sources.is_empty() {
        return Err(err(
            EX_TEBAKO_UNAVAILABLE,
            "no registries registered — `tebako setup` seeds the official catalog, or `tebako add-registry <ref>` registers one (tebako search reads the published catalog documents, never a default host)",
        ));
    }

    let mut hits: Vec<Hit> = Vec::new();
    let mut catalog: Vec<CatalogHit> = Vec::new();
    let mut warnings: Vec<Warning> = Vec::new();
    let mut loaded = 0usize;
    let mut failure_code: Option<i32> = None;
    for source in &sources {
        match regcache::registry_for(home, source, &ctx) {
            Ok(registry) => {
                loaded += 1;
                collect(source, &registry, &lowered, &mut hits, &mut catalog);
            }
            Err(e) => {
                failure_code.get_or_insert(i32::from(e.code));
                warnings.push(Warning {
                    source: source.clone(),
                    reason: e.message,
                });
            }
        }
    }
    if loaded == 0 {
        return Err(err(
            failure_code.unwrap_or(EX_TEBAKO_UNAVAILABLE),
            format!(
                "tebako search could not read any registry source: {}",
                warnings
                    .iter()
                    .map(|w| format!("{}: {}", w.source, w.reason))
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
        ));
    }
    sort_hits(&mut hits);
    sort_catalog(&mut catalog);

    let out = if json {
        json_doc(terms, &sources, &warnings, &hits, &catalog)
    } else {
        human_doc(terms, &warnings, &hits, &catalog, loaded)
    };
    Ok((out, 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CATALOG: &str = "schema_version: 1\npayloads:\n  - name: metanorma\n    kind: app\n    versions:\n      - version: 1.16.9\n        platforms: universal\n        release: {ref: tfs:github:o/metanorma:1.16.9}\n        entrypoints: [metanorma]\n        runtime_requirement: {engine: ruby, constraint: \">= 3.3\"}\n      - version: 1.16.8\n        platforms: universal\n        release: {ref: tfs:github:o/metanorma:1.16.8}\n        entrypoints: [metanorma]\n    default: 1.16.9\n  - name: hello\n    kind: toolkit\n    versions:\n      - version: \"2.12\"\n        platforms: universal\n        release: {ref: tfs:github:tebako-packages/hello:2.12}\n        entrypoints: [hello]\n    default: \"2.12\"\n  - name: ruby\n    kind: runtime\n    engine: ruby\n    implementation: mri\n    versions:\n      - version: 3.3.12-0.16.29\n        platforms: universal\n        release: {ref: tfs:github:o/ruby:3.3.12-0.16.29}\npackages:\n  - name: inkscape\n    kind: toolkit\n    summary: Vector graphics editor\n    registry: tfs:github:tebako-packages/inkscape\n";

    fn terms(list: &[&str]) -> Vec<String> {
        list.iter().map(|t| t.to_string()).collect()
    }

    fn run_against(source: &str, doc: &str, list: &[&str]) -> (Vec<Hit>, Vec<CatalogHit>) {
        let registry = Registry::from_yaml(doc).expect("fixture registry parses");
        let mut hits = Vec::new();
        let mut catalog = Vec::new();
        collect(source, &registry, &terms(list), &mut hits, &mut catalog);
        sort_hits(&mut hits);
        sort_catalog(&mut catalog);
        (hits, catalog)
    }

    #[test]
    fn name_hits_rank_exact_over_prefix_over_substring() {
        let (hits, _) = run_against("catalog", CATALOG, &["hello"]);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "hello");
        assert_eq!(hits[0].matched, vec!["name"]);
        assert_eq!(hits[0].score, RANK_NAME_EXACT);

        let (hits, _) = run_against("catalog", CATALOG, &["meta"]);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].score, RANK_NAME_PREFIX);

        let (hits, _) = run_against("catalog", CATALOG, &["norma"]);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].score, RANK_NAME_SUBSTRING);
    }

    #[test]
    fn a_term_matches_kind_engine_entrypoint_and_version() {
        let (hits, _) = run_against("catalog", CATALOG, &["runtime"]);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].name, "ruby");
        assert_eq!(hits[0].matched, vec!["kind"]);

        let (hits, _) = run_against("catalog", CATALOG, &["mri"]);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "ruby");
        assert_eq!(hits[0].matched, vec!["implementation"]);

        let (hits, _) = run_against("catalog", CATALOG, &["1.16.8"]);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "metanorma");
        assert_eq!(hits[0].matched, vec!["version"]);

        // An entrypoint that differs from the payload name still hits.
        let doc = "schema_version: 1\npayloads:\n  - name: metanorma-cli\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {ref: tfs:github:o/m:1.0}\n        entrypoints: [metanorma]\n";
        let (hits, _) = run_against("catalog", doc, &["metanorma"]);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "metanorma-cli");
        assert!(hits[0].matched.contains(&"name") || hits[0].matched.contains(&"entrypoint"));
    }

    #[test]
    fn every_term_must_match_somewhere_on_the_row() {
        let (hits, _) = run_against("catalog", CATALOG, &["metanorma", "1.16.9"]);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].name, "metanorma");
        assert_eq!(hits[0].matched, vec!["name", "version"]);

        let (hits, _) = run_against("catalog", CATALOG, &["metanorma", "zzz"]);
        assert!(hits.is_empty(), "{hits:?}");
    }

    #[test]
    fn catalog_rows_are_separate_from_payload_rows() {
        let (hits, catalog) = run_against("index", CATALOG, &["inkscape"]);
        assert!(hits.is_empty(), "{hits:?}");
        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog[0].registry, "tfs:github:tebako-packages/inkscape");
        assert_eq!(catalog[0].kind.as_deref(), Some("toolkit"));

        // The summary is a matchable field.
        let (_, catalog) = run_against("index", CATALOG, &["vector"]);
        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog[0].matched, vec!["summary"]);
    }

    #[test]
    fn human_output_names_the_source_and_the_next_step() {
        let registry = Registry::from_yaml(CATALOG).unwrap();
        let mut hits = Vec::new();
        let mut catalog = Vec::new();
        collect(
            "official",
            &registry,
            &terms(&["metanorma"]),
            &mut hits,
            &mut catalog,
        );
        let out = human_doc(&terms(&["metanorma"]), &[], &hits, &catalog, 1);
        assert!(
            out.contains("metanorma (app): versions 1.16.9, 1.16.8 [default 1.16.9]  <- official"),
            "{out}"
        );
        assert!(
            out.contains("next: tebako install <name>@<version>"),
            "{out}"
        );
    }

    #[test]
    fn the_human_line_caps_long_lists() {
        let items: Vec<String> = (0..9).map(|i| format!("v{i}")).collect();
        assert_eq!(capped(&items, 6), "v0, v1, v2, v3, v4, v5, … (+3 more)");
        assert_eq!(capped(&items[..3], 6), "v0, v1, v2");
    }

    #[test]
    fn a_miss_is_reported_not_silent() {
        let out = human_doc(&terms(&["nope"]), &[], &[], &[], 2);
        assert!(
            out.contains("no payload matches 'nope' in 2 catalog source(s)"),
            "{out}"
        );
    }

    #[test]
    fn json_document_is_search_schema_1() {
        let registry = Registry::from_yaml(CATALOG).unwrap();
        let mut hits = Vec::new();
        let mut catalog = Vec::new();
        collect(
            "official",
            &registry,
            &terms(&["inkscape"]),
            &mut hits,
            &mut catalog,
        );
        let doc = json_doc(
            &terms(&["inkscape"]),
            &["official".to_string()],
            &[Warning {
                source: "broken".to_string(),
                reason: "cannot read".to_string(),
            }],
            &hits,
            &catalog,
        );
        let parsed = tebako_json::parse(&doc).expect("valid JSON");
        assert_eq!(
            parsed.find("search_schema").and_then(|v| v.as_u64()),
            Some(1)
        );
        let terms_field = parsed.find("terms").expect("terms");
        assert!(format!("{terms_field:?}").contains("inkscape"));
        let catalog = parsed.find("catalog").expect("catalog");
        assert!(format!("{catalog:?}").contains("tfs:github:tebako-packages/inkscape"));
        let warnings = parsed.find("warnings").expect("warnings");
        assert!(format!("{warnings:?}").contains("broken"));
        assert!(format!("{:?}", parsed.find("results").expect("results")).contains("Array([])"));
    }

    #[test]
    fn run_reads_a_local_catalog_document_and_is_deterministic() {
        let dir = std::env::temp_dir().join(format!("tebako-search-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let home = dir.join("home");
        let doc = dir.join("catalog.yaml");
        std::fs::write(&doc, CATALOG).unwrap();

        let (first, code) = run(
            &home,
            &terms(&["metanorma"]),
            &[doc.display().to_string()],
            false,
        )
        .unwrap();
        assert_eq!(code, 0);
        assert!(first.contains("metanorma (app):"), "{first}");
        let (again, _) = run(
            &home,
            &terms(&["metanorma"]),
            &[doc.display().to_string()],
            false,
        )
        .unwrap();
        assert_eq!(first, again, "search output is deterministic");

        let (json, _) = run(
            &home,
            &terms(&["metanorma"]),
            &[doc.display().to_string()],
            true,
        )
        .unwrap();
        assert!(
            json.starts_with('{') && json.trim_end().ends_with('}'),
            "{json}"
        );
        let doc = tebako_json::parse(&json).expect("valid JSON");
        assert_eq!(doc.find("search_schema").and_then(|v| v.as_u64()), Some(1));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_source_is_named_and_an_empty_book_is_an_error() {
        let dir = std::env::temp_dir().join(format!("tebako-search-miss-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let home = dir.join("home");

        // A single bogus source: every source failed → the named error.
        let e = run(
            &home,
            &terms(&["x"]),
            &[dir.join("absent.yaml").display().to_string()],
            false,
        )
        .unwrap_err();
        assert!(
            e.message.contains("could not read any registry source"),
            "{e:?}"
        );

        // No source at all and an empty book → the setup steer.
        let e = run(&home, &terms(&["x"]), &[], false).unwrap_err();
        assert_eq!(e.code, EX_TEBAKO_UNAVAILABLE);
        assert!(e.message.contains("tebako setup"), "{e:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn one_broken_source_warns_while_the_others_answer() {
        let dir = std::env::temp_dir().join(format!("tebako-search-warn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let home = dir.join("home");
        let doc = dir.join("catalog.yaml");
        std::fs::write(&doc, CATALOG).unwrap();

        let (out, code) = run(
            &home,
            &terms(&["hello"]),
            &[
                dir.join("absent.yaml").display().to_string(),
                doc.display().to_string(),
            ],
            false,
        )
        .unwrap();
        assert_eq!(code, 0);
        assert!(out.starts_with("warning: "), "{out}");
        assert!(out.contains("absent.yaml"), "{out}");
        assert!(out.contains("hello (toolkit):"), "{out}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_term_is_a_usage_error() {
        let home = std::env::temp_dir().join("tebako-search-empty");
        let e = run(&home, &[], &[], false).unwrap_err();
        assert_eq!(e.code, EX_USAGE);
        let e = run(&home, &terms(&["  "]), &[], false).unwrap_err();
        assert_eq!(e.code, EX_USAGE);
        assert!(e.message.contains("empty"), "{e:?}");
    }
}
