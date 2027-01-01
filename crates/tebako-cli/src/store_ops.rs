//! `tebako cache evict | verify | export | import` — the store's own
//! operations (spec 05 §3.2/§4, tebako#1449):
//!
//! - **The budget** (`store.max_size` in `~/.tebako/config.yaml`):
//!   least-recently-used eviction over `runtimes/` + `payloads/` that
//!   NEVER evicts a pinned version (config `runtimes:`/`defaults:` pins,
//!   exact `.disabled.yaml` `payload@version` selectors) or a name's
//!   newest version (the roll-forward floor), nor an entry that is still
//!   seeding (spec 39 LAZY_SEEDING). The plan is always printed;
//!   `--dry-run` stops before the first removal.
//! - **The integrity re-check** (`cache verify [--quick]`): every cached
//!   entry's anchor (`sha256` / `<file>.sha256`) against the bytes it
//!   names. A finding is NAMED (entry + file + what is wrong) and the
//!   verb exits 70.
//! - **The content-addressed carrier** (`cache export <tar>` /
//!   `cache import <tar>`): the cached subset travels as one tar with a
//!   `tebako-cache.yaml` manifest pinning every file's sha256; import
//!   verifies every digest BEFORE a byte reaches the store and refuses
//!   by name on a mismatch, a missing digest, or a store conflict.
//!
//! Exit codes ride the cache-verb namespace the seal verb already uses:
//! 64 usage, 65 a malformed bundle manifest, 69 an unavailable entry,
//! 70 an integrity finding (a flipped byte, a missing/malformed anchor),
//! 74 store IO.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::TebakoError;
use crate::resolve::Resolver;

const EX_TEBAKO_MANIFEST: i32 = 65;
const EX_TEBAKO_UNAVAILABLE: i32 = 69;
const EX_TEBAKO_SHA: i32 = 70;
const EX_TEBAKO_IO: i32 = 74;

/// The bundle manifest's schema name and MAJOR (the `tebako-cache.yaml`
/// document inside an exported tar).
pub const CACHE_BUNDLE_SCHEMA: &str = "tebako-cache-bundle";
pub const CACHE_BUNDLE_SCHEMA_VERSION: u32 = 1;
const BUNDLE_MANIFEST: &str = "tebako-cache.yaml";

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message.into(), code)
}

// ---------------------------------------------------------------------
// the store inventory
// ---------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StoreKind {
    Runtime,
    Payload,
}

/// One entry of the machine store: a runtime entry directory
/// (`runtimes/<lang>-<lv>-<ver>-<triplet>/`) or a cached payload record
/// (`payloads/<name>/<version>.tfs` + its markers).
#[derive(Debug, Clone)]
pub struct StoreItem {
    pub kind: StoreKind,
    /// Runtime: the entry directory name. Payload: the payload name.
    pub name: String,
    /// Payload version; `None` for a runtime entry.
    pub version: Option<String>,
    /// Runtime: the entry directory. Payload: `payloads/<name>/`.
    pub path: PathBuf,
    pub bytes: u64,
    /// The entry's newest artifact modification time — the store records
    /// no per-run access, so touching an entry marks it used (LRU).
    pub last_used: SystemTime,
    /// A LAZY_SEEDING runtime entry (spec 39): mid-seed, never evicted.
    pub lazy: bool,
}

impl StoreItem {
    /// The `name` / `name@version` spelling every report and journal
    /// line uses.
    pub fn label(&self) -> String {
        match (&self.kind, &self.version) {
            (StoreKind::Payload, Some(version)) => format!("{}@{version}", self.name),
            _ => self.name.clone(),
        }
    }

    fn key(&self) -> (StoreKind, String) {
        (self.kind, self.label())
    }
}

/// A runtime entry name → its `(engine, lang_version, tebako_version,
/// platform)` identity: the spec 05 §3 layout name, split at the LAST
/// three dashes of the head (`<lang>-<lv>-<ver>-<triplet>`, the triplet
/// owning every remaining dash).
fn parse_runtime_entry_name(name: &str) -> Option<(String, String, String, String)> {
    let mut parts = name.splitn(4, '-');
    let engine = parts.next()?.to_string();
    let lv = parts.next()?.to_string();
    let ver = parts.next()?.to_string();
    let platform = parts.next()?.to_string();
    if engine.is_empty() || lv.is_empty() || ver.is_empty() || platform.is_empty() {
        return None;
    }
    Some((engine, lv, ver, platform))
}

fn newest_mtime(path: &Path) -> SystemTime {
    let mut newest = fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(UNIX_EPOCH);
    if let Ok(rd) = fs::read_dir(path) {
        for entry in rd.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let nested = newest_mtime(&path);
                if nested > newest {
                    newest = nested;
                }
            } else if let Ok(meta) = fs::metadata(&path) {
                if let Ok(m) = meta.modified() {
                    if m > newest {
                        newest = m;
                    }
                }
            }
        }
    }
    newest
}

/// A runtime entry is LAZY_SEEDING when a seed descriptor is present and
/// its image is not (spec 39 §4) — the seed is in flight, so the budget
/// never evicts it.
fn lazy_seeding(entry_dir: &Path) -> bool {
    let Ok(rd) = fs::read_dir(entry_dir) else {
        return false;
    };
    for f in rd.flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        let Some(image_base) = name.strip_suffix(".lazy.json") else {
            continue;
        };
        if !entry_dir.join(image_base).is_file() {
            return true;
        }
    }
    false
}

/// Every evictable entry of the store at `home`, runtimes first then
/// payloads, each in name order.
fn collect_items(home: &Path) -> Vec<StoreItem> {
    let mut items = Vec::new();
    let resolver = resolver_at(home);
    for entry in resolver.entries() {
        items.push(StoreItem {
            kind: StoreKind::Runtime,
            name: entry.name.clone(),
            version: None,
            path: entry.path.clone(),
            bytes: entry.size_bytes,
            last_used: newest_mtime(&entry.path),
            lazy: lazy_seeding(&entry.path),
        });
    }
    let cache = tebako_resolve::PayloadCache::with_root(home);
    for entry in cache.list() {
        let path = entry.path.parent().unwrap_or(home).to_path_buf();
        let size = fs::metadata(&entry.path).map(|m| m.len()).unwrap_or(0);
        items.push(StoreItem {
            kind: StoreKind::Payload,
            name: entry.name.clone(),
            version: Some(entry.version.clone()),
            path,
            bytes: size,
            last_used: fs::metadata(&entry.path)
                .and_then(|m| m.modified())
                .unwrap_or(UNIX_EPOCH),
            lazy: false,
        });
    }
    items
}

fn resolver_at(home: &Path) -> Resolver {
    Resolver {
        cache_root: home.to_path_buf(),
        mirror: String::new(),
        lock_timeout: std::time::Duration::from_secs(120),
    }
}

// ---------------------------------------------------------------------
// the protection set
// ---------------------------------------------------------------------

/// What the budget may never evict.
#[derive(Debug, Default)]
pub struct StoreProtection {
    /// Runtime entry dir names a pin names (config `runtimes:`).
    pub runtimes: BTreeSet<String>,
    /// Payload `(name, version)` pairs — the exact set `cache prune`
    /// applies (config `defaults:` pins, exact `.disabled.yaml`
    /// selectors, each name's newest installed version).
    pub payloads: tebako_resolve::ProtectedSet,
    /// Notes the caller prints (a bare default naming nothing exact).
    pub notes: Vec<String>,
}

impl StoreProtection {
    fn protects(&self, item: &StoreItem) -> bool {
        if item.lazy {
            return true;
        }
        match &item.kind {
            StoreKind::Runtime => self.runtimes.contains(&item.name),
            StoreKind::Payload => self
                .payloads
                .contains(&(item.name.clone(), item.version.clone().unwrap_or_default())),
        }
    }
}

/// Build the protected set for the store at `home`: the prune protected
/// set for payloads (the ONE builder, [`crate::protected_payload_versions`])
/// plus the runtime pins — a config `runtimes:` preference protects the
/// entry it names, and each engine's newest cached runtime is the
/// roll-forward floor.
fn build_protection(home: &Path, items: &[StoreItem]) -> Result<StoreProtection, TebakoError> {
    let (payloads, notes) = crate::protected_payload_versions(home)?;
    let mut protection = StoreProtection {
        runtimes: BTreeSet::new(),
        payloads,
        notes,
    };
    let cfg = tebako_shim::config::load_config(home)
        .map_err(|e| TebakoError::new(e.message, i32::from(e.code)))?;
    let mut by_engine: BTreeMap<String, Vec<(String, String, String)>> = BTreeMap::new();
    for item in items.iter().filter(|i| i.kind == StoreKind::Runtime) {
        let Some((engine, lv, ver, _platform)) = parse_runtime_entry_name(&item.name) else {
            continue;
        };
        by_engine
            .entry(engine)
            .or_default()
            .push((lv, ver, item.name.clone()));
    }
    // A config `runtimes:` preference pins its runtime (spec 07 §4's
    // `tebako-shim use --runtime <engine>@<langver>[:<tebako>]`): the
    // entry matching the engine + language version (+ the tebako line
    // when the preference names one) is never evicted.
    for (engine, pref) in &cfg.runtimes {
        for (lv, ver, name) in by_engine.get(engine).into_iter().flatten() {
            if *lv == pref.version && (pref.tebako.is_empty() || *ver == pref.tebako) {
                protection.runtimes.insert(name.clone());
            }
        }
    }
    // The runtime roll-forward floor: each engine's newest cached
    // language version (every entry of it) is never evicted.
    for entries in by_engine.values() {
        let versions: Vec<String> = entries.iter().map(|(lv, _, _)| lv.clone()).collect();
        if let Some(newest) = tpkg::versions::newest(versions.iter()) {
            for (lv, _, name) in entries {
                if *lv == newest {
                    protection.runtimes.insert(name.clone());
                }
            }
        }
    }
    Ok(protection)
}

// ---------------------------------------------------------------------
// the budget plan (pure)
// ---------------------------------------------------------------------

/// The eviction plan for one store listing under one budget.
#[derive(Debug, Clone)]
pub struct EvictionPlan {
    pub budget: u64,
    /// The store's total bytes before eviction.
    pub total: u64,
    /// The victims, least recently used first.
    pub victims: Vec<StoreItem>,
    /// Bytes held by protected entries (pins, newest floors, seeding).
    pub protected_bytes: u64,
    /// The bytes the victims release.
    pub freed: u64,
    /// Bytes still over budget once every unprotected victim is gone
    /// (non-zero only when the protected entries alone exceed it).
    pub over_after: u64,
    /// Entries the protection set kept out of contention.
    pub protected: Vec<StoreItem>,
}

/// Order candidates oldest-first and evict until the store fits the
/// budget. Protected entries are never candidates; the plan is reported
/// whole so `--dry-run` can print it.
pub fn plan_eviction(
    items: &[StoreItem],
    protection: &StoreProtection,
    budget: u64,
) -> EvictionPlan {
    let total: u64 = items.iter().map(|i| i.bytes).sum();
    let protected: Vec<StoreItem> = items
        .iter()
        .filter(|i| protection.protects(i))
        .cloned()
        .collect();
    let protected_bytes: u64 = protected.iter().map(|i| i.bytes).sum();
    let mut candidates: Vec<StoreItem> = items
        .iter()
        .filter(|i| !protection.protects(i))
        .cloned()
        .collect();
    // Least recently used first; ties break on the label for a stable
    // plan (the same store always plans the same victims).
    candidates.sort_by(|a, b| {
        a.last_used
            .cmp(&b.last_used)
            .then_with(|| a.label().cmp(&b.label()))
    });
    let mut victims = Vec::new();
    let mut remaining = total;
    for candidate in candidates {
        if remaining <= budget {
            break;
        }
        remaining -= candidate.bytes.min(remaining);
        victims.push(candidate);
    }
    let freed = victims.iter().map(|i| i.bytes).sum();
    EvictionPlan {
        budget,
        total,
        victims,
        protected_bytes,
        freed,
        over_after: total.saturating_sub(freed).saturating_sub(budget),
        protected,
    }
}

// ---------------------------------------------------------------------
// `tebako cache evict [--dry-run]`
// ---------------------------------------------------------------------

/// `tebako cache evict [--dry-run]`: enforce `store.max_size` now. The
/// plan is always printed (what would be evicted, why it is the victim,
/// how many bytes come back); `--dry-run` stops before the first
/// removal and touches nothing — no removal, no journal line.
pub fn cache_evict(dry_run: bool) -> Result<(), TebakoError> {
    let home = Resolver::new().cache_root;
    evict_at(&home, dry_run, false)
}

/// The automatic pass after a store write (a runtime install, a payload
/// install): enforce the budget best-effort — a store operation never
/// fails because the budget pass could not run.
pub fn auto_evict(home: &Path) {
    if let Err(e) = evict_at(home, false, true) {
        eprintln!(
            "tebako: warning: the store budget pass did not complete: {}",
            e.message
        );
    }
}

fn evict_at(home: &Path, dry_run: bool, quiet: bool) -> Result<(), TebakoError> {
    let cfg = tebako_shim::config::load_config(home)
        .map_err(|e| TebakoError::new(e.message, i32::from(e.code)))?;
    let Some(budget) = cfg.store.max_size.and_then(|v| v.bytes()) else {
        if !quiet {
            println!(
                "no store budget configured — set `store: {{max_size: <size>}}` in {} (`tebako cache list` shows the store)",
                home.join("config.yaml").display()
            );
        }
        return Ok(());
    };
    let items = collect_items(home);
    let protection = build_protection(home, &items)?;
    if !quiet {
        for note in &protection.notes {
            println!("{note}");
        }
    }
    let plan = plan_eviction(&items, &protection, budget);
    if !quiet {
        println!(
            "Store budget: {} — the store holds {} across {} entries",
            crate::human_size(plan.budget),
            crate::human_size(plan.total),
            items.len()
        );
    }
    if plan.victims.is_empty() {
        if !quiet {
            if plan.total <= plan.budget {
                println!("Within budget — nothing to evict");
            } else {
                println!(
                    "Nothing evictable — {} is protected (pins, newest versions, seeding entries)",
                    crate::human_size(plan.protected_bytes)
                );
            }
        }
        return Ok(());
    }
    let verb = if dry_run { "Would evict" } else { "Evicted" };
    for victim in &plan.victims {
        let line = format!(
            "{verb} {} {} — {} (last used {})",
            kind_noun(victim.kind),
            victim.label(),
            crate::human_size(victim.bytes),
            crate::human_age(victim.last_used)
        );
        if !quiet {
            println!("{line}");
        }
    }
    if dry_run {
        println!(
            "dry run — nothing removed ({} victim(s), {} would be freed)",
            plan.victims.len(),
            crate::human_size(plan.freed)
        );
        return Ok(());
    }
    apply_plan(home, &items, &plan)?;
    if !quiet {
        println!(
            "{} evicted, {} freed — the store now holds {} (budget {})",
            plan.victims.len(),
            crate::human_size(plan.freed),
            crate::human_size(plan.total.saturating_sub(plan.freed)),
            crate::human_size(plan.budget)
        );
    }
    if plan.over_after > 0 {
        println!(
            "note: protected entries alone exceed the budget by {} — pinned, newest and seeding entries are never evicted; raise `store.max_size` or unpin",
            crate::human_size(plan.over_after)
        );
    }
    Ok(())
}

fn kind_noun(kind: StoreKind) -> &'static str {
    match kind {
        StoreKind::Runtime => "runtime",
        StoreKind::Payload => "payload",
    }
}

/// Execute a plan: payload victims through the payload cache's own
/// removal (the record + pool GC), runtime victims through the
/// resolver's entry removal. Every removal is journaled.
fn apply_plan(home: &Path, items: &[StoreItem], plan: &EvictionPlan) -> Result<(), TebakoError> {
    let victims: BTreeSet<(StoreKind, String)> = plan.victims.iter().map(|v| v.key()).collect();
    let runtime_names: Vec<String> = plan
        .victims
        .iter()
        .filter(|v| v.kind == StoreKind::Runtime)
        .map(|v| v.name.clone())
        .collect();
    let removed_runtimes = resolver_at(home).prune_entries(&runtime_names);

    // The payload arm rides `PayloadCache::prune` with the KEEP set = every
    // cached payload that is not a victim (the removal path is the one
    // owner of the record's whole removal, pool GC included).
    let mut keep = tebako_resolve::ProtectedSet::new();
    let mut payload_victims = false;
    for item in items.iter().filter(|i| i.kind == StoreKind::Payload) {
        if victims.contains(&item.key()) {
            payload_victims = true;
        } else if let Some(version) = &item.version {
            keep.insert((item.name.clone(), version.clone()));
        }
    }
    let mut removed_payloads = Vec::new();
    if payload_victims {
        let cache = tebako_resolve::PayloadCache::with_root(home);
        removed_payloads = cache
            .prune(true, None, &keep)
            .map_err(crate::install::map_resolve)?;
    }

    for name in &removed_runtimes {
        if let Some(victim) = plan
            .victims
            .iter()
            .find(|v| v.kind == StoreKind::Runtime && &v.name == name)
        {
            journal_eviction(home, plan, victim);
        }
    }
    for (name, version) in &removed_payloads {
        if let Some(victim) = plan.victims.iter().find(|v| {
            v.kind == StoreKind::Payload
                && &v.name == name
                && v.version.as_deref() == Some(version.as_str())
        }) {
            journal_eviction(home, plan, victim);
        }
    }
    crate::install::journal(
        home,
        &format!(
            "event=store-evict budget={} total={} freed={} victims={}",
            plan.budget,
            plan.total,
            plan.freed,
            plan.victims.len()
        ),
    );
    Ok(())
}

fn journal_eviction(home: &Path, plan: &EvictionPlan, victim: &StoreItem) {
    crate::install::journal(
        home,
        &format!(
            "event=store-evict-entry kind={} name={} bytes={} budget={} total={}",
            kind_noun(victim.kind),
            victim.label(),
            victim.bytes,
            plan.budget,
            plan.total
        ),
    );
}

// ---------------------------------------------------------------------
// `tebako cache verify [--quick]`
// ---------------------------------------------------------------------

/// One named integrity finding: what entry, what file, what is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// `runtime:<entry>` or `payload:<name>@<version>`.
    pub label: String,
    /// The file the finding names (relative to the entry).
    pub file: String,
    /// `corrupt` / `missing-anchor` / `malformed-anchor` /
    /// `missing-artifact` / `malformed-entry`.
    pub kind: &'static str,
    pub detail: String,
}

impl Finding {
    fn line(&self) -> String {
        format!(
            "FINDING {} {}: {} — {}",
            self.label, self.kind, self.file, self.detail
        )
    }
}

/// What one verify pass saw.
#[derive(Debug, Default)]
pub struct VerifyReport {
    pub entries: usize,
    pub files: usize,
    pub findings: Vec<Finding>,
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    use sha2::Digest as _;
    let mut file = fs::File::open(path)?;
    let mut hasher = sha2::Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// A `.sha256` anchor's digest: the first token, lowercased; `None`
/// when it is not a 64-hex digest.
fn parse_anchor(text: &str) -> Option<String> {
    let digest = text.split_whitespace().next()?.to_ascii_lowercase();
    if digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(digest)
    } else {
        None
    }
}

/// Verify one anchored file: the anchor's digest against the file.
#[allow(clippy::too_many_arguments)]
fn verify_anchored(
    label: &str,
    dir: &Path,
    file: &str,
    anchor_text: Option<String>,
    quick: bool,
    report: &mut VerifyReport,
) {
    let anchor_name = format!("{file}.sha256");
    let Some(anchor_text) = anchor_text else {
        report.findings.push(Finding {
            label: label.to_string(),
            file: anchor_name.clone(),
            kind: "missing-anchor",
            detail: format!("no trust anchor for {file} — the entry is unverifiable"),
        });
        return;
    };
    let Some(expected) = parse_anchor(&anchor_text) else {
        report.findings.push(Finding {
            label: label.to_string(),
            file: anchor_name,
            kind: "malformed-anchor",
            detail: format!("anchor is not a sha256 digest: {:?}", anchor_text.trim()),
        });
        return;
    };
    let path = dir.join(file);
    let meta = match fs::metadata(&path) {
        Ok(meta) if meta.is_file() => meta,
        Ok(_) => {
            report.findings.push(Finding {
                label: label.to_string(),
                file: file.to_string(),
                kind: "missing-artifact",
                detail: "the anchored path is not a regular file".to_string(),
            });
            return;
        }
        Err(e) => {
            report.findings.push(Finding {
                label: label.to_string(),
                file: file.to_string(),
                kind: "missing-artifact",
                detail: format!("the anchored artifact is missing ({e})"),
            });
            return;
        }
    };
    report.files += 1;
    if quick {
        if meta.len() == 0 {
            report.findings.push(Finding {
                label: label.to_string(),
                file: file.to_string(),
                kind: "corrupt",
                detail: "the artifact is empty".to_string(),
            });
        }
        return;
    }
    let actual = match sha256_file(&path) {
        Ok(actual) => actual,
        Err(e) => {
            report.findings.push(Finding {
                label: label.to_string(),
                file: file.to_string(),
                kind: "corrupt",
                detail: format!("cannot read the artifact: {e}"),
            });
            return;
        }
    };
    if actual != expected {
        report.findings.push(Finding {
            label: label.to_string(),
            file: file.to_string(),
            kind: "corrupt",
            detail: format!("sha256 mismatch: anchor {expected}, computed {actual}"),
        });
    }
}

/// `tebako cache verify [--quick]`: re-hash every cached entry against
/// its trust anchors (the `.sha256` markers — the store's anchors, never
/// re-checked per run elsewhere). `--quick` checks anchor presence,
/// anchor grammar and the artifacts' stat only (no hashing).
pub fn cache_verify(quick: bool) -> Result<i32, TebakoError> {
    let home = Resolver::new().cache_root;
    let report = verify_store(&home, quick)?;
    for finding in &report.findings {
        println!("{}", finding.line());
    }
    let scope = if quick {
        "stat + anchor presence (--quick)"
    } else {
        "re-hashed against their anchors"
    };
    println!(
        "verified {} entries ({scope}), {} file(s) — {} finding(s)",
        report.entries,
        report.files,
        report.findings.len()
    );
    Ok(if report.findings.is_empty() {
        0
    } else {
        EX_TEBAKO_SHA
    })
}

/// The verify pass over the store at `home` (the CLI verb's engine; the
/// tests call it directly).
pub fn verify_store(home: &Path, quick: bool) -> Result<VerifyReport, TebakoError> {
    let mut report = VerifyReport::default();
    let runtimes = home.join("runtimes");
    let mut entry_names: Vec<String> = fs::read_dir(&runtimes)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_dir())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    entry_names.sort();
    for name in entry_names {
        let dir = runtimes.join(&name);
        let label = format!("runtime:{name}");
        report.entries += 1;
        let Some((engine, lv, ver, platform)) = parse_runtime_entry_name(&name) else {
            report.findings.push(Finding {
                label,
                file: String::new(),
                kind: "malformed-entry",
                detail: "the entry directory name is not <engine>-<lv>-<ver>-<triplet>".to_string(),
            });
            continue;
        };
        // A lean row's directory carries the `-lean` suffix (spec 05 §3):
        // the suffix names the profile, the identity triple parses as the
        // full row's (spec 13 §2a).
        let (platform, profile) =
            match platform.strip_suffix(tpkg::runtime_store::LEAN_ENTRY_SUFFIX) {
                Some(base) => (base.to_string(), tpkg::runtime_store::RuntimeProfile::Lean),
                None => (platform, tpkg::runtime_store::RuntimeProfile::Full),
            };
        let (exe_name, _image_base) =
            tpkg::runtime_store::entry_asset_names(&dir, &engine, &lv, &ver, &platform, profile);
        let entry_anchor = fs::read_to_string(dir.join("sha256")).ok();
        verify_anchored(&label, &dir, &exe_name, entry_anchor, quick, &mut report);

        // Every facet anchor beside its artifact (`<file>.sha256` with
        // `<file>` a top-level regular file of the entry) — the env
        // image and the windows dll ride this rule.
        let mut facets: Vec<String> = fs::read_dir(&dir)
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| {
                        let name = e.file_name().to_string_lossy().into_owned();
                        let file = name.strip_suffix(".sha256")?.to_string();
                        if e.path().is_file() && dir.join(&file).exists() {
                            Some(file)
                        } else {
                            None
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        facets.sort();
        for file in facets {
            if file == exe_name {
                continue;
            }
            let anchor = fs::read_to_string(dir.join(format!("{file}.sha256"))).ok();
            verify_anchored(&label, &dir, &file, anchor, quick, &mut report);
        }
    }

    let payloads = home.join("payloads");
    let mut names: Vec<String> = fs::read_dir(&payloads)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_dir())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    for name in names {
        let dir = payloads.join(&name);
        let mut files: Vec<String> = fs::read_dir(&dir)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        // Every payload artifact (`<version>.tfs`) plus any orphan anchor
        // (`<version>.tfs.sha256` with no artifact beside it).
        let mut versions: BTreeSet<String> = BTreeSet::new();
        for file in &files {
            if let Some(version) = file.strip_suffix(".tfs") {
                versions.insert(version.to_string());
            } else if let Some(stem) = file.strip_suffix(".sha256") {
                if let Some(version) = stem.strip_suffix(".tfs") {
                    versions.insert(version.to_string());
                }
            }
        }
        for version in versions {
            let label = format!("payload:{name}@{version}");
            report.entries += 1;
            let artifact = format!("{version}.tfs");
            let anchor = fs::read_to_string(dir.join(format!("{artifact}.sha256"))).ok();
            if !dir.join(&artifact).exists() && anchor.is_none() {
                continue;
            }
            verify_anchored(&label, &dir, &artifact, anchor, quick, &mut report);
        }
    }
    Ok(report)
}

// ---------------------------------------------------------------------
// `tebako cache export <tar>` / `tebako cache import <tar>`
// ---------------------------------------------------------------------

/// What `cache export` selects: empty sets = the whole cached store.
#[derive(Debug, Default)]
pub struct ExportSelection {
    /// Runtime entry directory names (`--runtime <entry>`).
    pub runtimes: BTreeSet<String>,
    /// `name@version` payload selectors (`--payload <name>@<version>`).
    pub payloads: BTreeSet<String>,
}

impl ExportSelection {
    /// No selector at all: the whole cached store travels.
    pub fn is_empty(&self) -> bool {
        self.runtimes.is_empty() && self.payloads.is_empty()
    }

    fn is_all(&self) -> bool {
        self.is_empty()
    }

    fn wants(&self, item: &StoreItem) -> bool {
        if self.is_all() {
            return true;
        }
        match item.kind {
            StoreKind::Runtime => self.runtimes.contains(&item.name),
            StoreKind::Payload => self.payloads.contains(&item.label()),
        }
    }
}

/// The bundle manifest (`tebako-cache.yaml` inside the tar): the export's
/// content-addressing table.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheBundle {
    pub schema: String,
    pub schema_version: u32,
    pub entries: Vec<BundleEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundleEntry {
    /// `runtime` or `payload`.
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The entry's trust-anchor digest (the exe's `sha256` marker for a
    /// runtime, the image's for a payload). Import refuses the entry
    /// without it.
    #[serde(default)]
    pub sha256: Option<String>,
    /// Every file the entry carries, with its own pinned digest.
    pub files: Vec<BundleFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundleFile {
    /// Path relative to the store root (`runtimes/<entry>/<file>` or
    /// `payloads/<name>/<version>.tfs`).
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

/// The files of one runtime entry the carrier travels: the top-level
/// regular files (the exe, the env image, the markers, the cached index,
/// the lazy descriptor + its group directory). The derived `layout/`
/// extraction and the install lock are local state, never carried.
fn runtime_entry_files(dir: &Path) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    let Ok(rd) = fs::read_dir(dir) else {
        return files;
    };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(".install") || name.ends_with(".lock") {
            continue;
        }
        let path = entry.path();
        if path.is_file() {
            files.push(name);
        } else if path.is_dir() && name.ends_with(".blocks") {
            // LAZY_SEEDING group files: verified groups of a seed in
            // flight — carried so a restored store resumes the seal.
            if let Ok(groups) = fs::read_dir(&path) {
                let mut group_names: Vec<String> = groups
                    .flatten()
                    .filter(|g| g.path().is_file())
                    .map(|g| g.file_name().to_string_lossy().into_owned())
                    .collect();
                group_names.sort();
                for group in group_names {
                    files.push(format!("{name}/{group}"));
                }
            }
        }
    }
    files.sort();
    files
}

/// The files of one payload record: the artifact, its anchors and its
/// manifest mirror.
fn payload_record_files(home: &Path, name: &str, version: &str) -> Vec<String> {
    let dir = home.join("payloads").join(name);
    let candidates = [
        format!("{version}.tfs"),
        format!("{version}.tfs.sha256"),
        format!("{version}.tfs.origin"),
        format!("{version}.tfs.registry"),
        format!("{version}.manifest.yaml"),
    ];
    candidates
        .into_iter()
        .filter(|f| dir.join(f).is_file())
        .collect()
}

/// `tebako cache export <tar> [--runtime <entry>]... [--payload
/// <name>@<version>]...`: write the content-addressed carrier (one
/// deterministic tar: every entry under its store-relative path plus the
/// `tebako-cache.yaml` manifest pinning every file's sha256) and its
/// `.sha256` sidecar. With no selector, the whole cached store travels.
pub fn cache_export(tar_path: &Path, selection: &ExportSelection) -> Result<(), TebakoError> {
    let home = Resolver::new().cache_root;
    let items = collect_items(&home);
    let selected: Vec<StoreItem> = items
        .iter()
        .filter(|i| selection.wants(i))
        .cloned()
        .collect();
    if !selection.is_all() {
        for wanted in &selection.runtimes {
            if !items
                .iter()
                .any(|i| i.kind == StoreKind::Runtime && &i.name == wanted)
            {
                return Err(err(
                    EX_TEBAKO_UNAVAILABLE,
                    format!("no cached runtime entry named '{wanted}' to export (`tebako cache list` shows the entries)"),
                ));
            }
        }
        for wanted in &selection.payloads {
            if !items
                .iter()
                .any(|i| i.kind == StoreKind::Payload && &i.label() == wanted)
            {
                return Err(err(
                    EX_TEBAKO_UNAVAILABLE,
                    format!("no cached payload '{wanted}' to export (`tebako cache list` shows the entries)"),
                ));
            }
        }
    }
    if selected.is_empty() {
        return Err(err(
            EX_TEBAKO_UNAVAILABLE,
            "the store holds nothing to export — nothing is cached",
        ));
    }

    let mut entries: Vec<BundleEntry> = Vec::new();
    // tar entries in a deterministic order: the manifest first, then
    // every store-relative file path sorted.
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut total_bytes = 0u64;
    for item in &selected {
        let (kind, version, anchored) = match item.kind {
            StoreKind::Runtime => {
                let anchor = fs::read_to_string(item.path.join("sha256")).ok();
                let sha = anchor.as_deref().and_then(parse_anchor);
                ("runtime", None, (sha, runtime_entry_files(&item.path)))
            }
            StoreKind::Payload => {
                let version = item.version.clone().unwrap_or_default();
                let anchor =
                    fs::read_to_string(item.path.join(format!("{version}.tfs.sha256"))).ok();
                let sha = anchor.as_deref().and_then(parse_anchor);
                (
                    "payload",
                    Some(version.clone()),
                    (sha, payload_record_files(&home, &item.name, &version)),
                )
            }
        };
        let (anchor, file_names) = anchored;
        let Some(anchor) = anchor else {
            return Err(err(
                EX_TEBAKO_SHA,
                format!(
                    "refusing to export {} — its trust anchor is missing or malformed",
                    item.label()
                ),
            ));
        };
        // The carrier's paths are forward-slash store-relative spelling on
        // every platform (the manifest pins them; a Windows backslash from
        // `Path::display()` used to break `cache import` — tebako#1480).
        let root = match item.kind {
            StoreKind::Runtime => format!("runtimes/{}", item.name),
            StoreKind::Payload => format!("payloads/{}", item.name),
        };
        let mut bundle_files = Vec::new();
        for file in &file_names {
            let rel = format!("{root}/{file}");
            let abs = home.join(&rel);
            let bytes = fs::read(&abs).map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot read {} for export: {e}", abs.display()),
                )
            })?;
            let digest = sha256_hex(&bytes);
            total_bytes += bytes.len() as u64;
            bundle_files.push(BundleFile {
                path: rel.clone(),
                sha256: digest,
                size: bytes.len() as u64,
            });
            files.insert(rel, bytes);
        }
        entries.push(BundleEntry {
            kind: kind.to_string(),
            name: item.name.clone(),
            version,
            sha256: Some(anchor),
            files: bundle_files,
        });
    }
    let bundle = CacheBundle {
        schema: CACHE_BUNDLE_SCHEMA.to_string(),
        schema_version: CACHE_BUNDLE_SCHEMA_VERSION,
        entries,
    };
    let manifest = serde_norway::to_string(&bundle).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot render the bundle manifest: {e}"),
        )
    })?;

    if let Some(parent) = tar_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot create {}: {e}", parent.display()),
                )
            })?;
        }
    }
    // tmp + rename: a partial export is invisible (the store's commit law).
    let staging = tar_path.with_extension(format!("tar.{}.part", std::process::id()));
    let staging_file = fs::File::create(&staging).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot create {}: {e}", staging.display()),
        )
    })?;
    let mut builder = tar::Builder::new(std::io::BufWriter::new(staging_file));
    builder.mode(tar::HeaderMode::Deterministic);
    append_tar_entry(&mut builder, BUNDLE_MANIFEST, manifest.as_bytes())?;
    for (rel, bytes) in &files {
        append_tar_entry(&mut builder, rel, bytes)?;
    }
    let mut writer = builder.into_inner().map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot finish {}: {e}", staging.display()),
        )
    })?;
    use std::io::Write as _;
    writer.flush().map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot finish {}: {e}", staging.display()),
        )
    })?;
    drop(writer);
    fs::rename(&staging, tar_path).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot land {}: {e}", tar_path.display()),
        )
    })?;

    let tar_bytes = fs::read(tar_path).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot read back {}: {e}", tar_path.display()),
        )
    })?;
    let digest = sha256_hex(&tar_bytes);
    let sidecar = format!("{}.sha256", tar_path.display());
    let file_name = tar_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "store.tar".to_string());
    fs::write(&sidecar, format!("{digest}  {file_name}\n"))
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot write {sidecar}: {e}")))?;

    println!(
        "exported {} entries ({} files, {}) to {} — sha256 {digest}",
        bundle.entries.len(),
        bundle.entries.iter().map(|e| e.files.len()).sum::<usize>(),
        crate::human_size(total_bytes),
        tar_path.display()
    );
    Ok(())
}

fn append_tar_entry<W: std::io::Write>(
    builder: &mut tar::Builder<W>,
    path: &str,
    bytes: &[u8],
) -> Result<(), TebakoError> {
    let mut header = tar::Header::new_gnu();
    header.set_size(bytes.len() as u64);
    header.set_mode(0o644);
    header.set_mtime(0);
    header.set_uid(0);
    header.set_gid(0);
    header.set_entry_type(tar::EntryType::Regular);
    header.set_cksum();
    builder.append_data(&mut header, path, bytes).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot write {path} into the carrier: {e}"),
        )
    })
}

fn sha256_hex(bytes: &[u8]) -> String {
    crate::replay::sha256_hex(bytes)
}

/// A verified entry ready to land: its manifest entry plus the files it
/// carries, each as `(store-relative path, bytes)`.
type VerifiedBundle = (BundleEntry, Vec<(String, Vec<u8>)>);

/// `tebako cache import <tar>`: restore a carrier exported by `cache
/// export`. Every file's digest is verified against the bundle manifest
/// BEFORE a byte reaches the store; the entry's trust-anchor digest is
/// required; a mismatch, a missing digest, or a store entry holding
/// different bytes is a NAMED refusal. Entries already present with the
/// same anchor are kept (idempotent restore).
pub fn cache_import(tar_path: &Path) -> Result<(), TebakoError> {
    let home = Resolver::new().cache_root;
    import_into(&home, tar_path)
}

/// The import engine at an explicit store root (the tests' door).
pub fn import_into(home: &Path, tar_path: &Path) -> Result<(), TebakoError> {
    let file = fs::File::open(tar_path).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot open {}: {e}", tar_path.display()),
        )
    })?;
    let mut archive = tar::Archive::new(std::io::BufReader::new(file));
    let mut contents: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let iter = archive
        .entries()
        .map_err(|e| err(EX_TEBAKO_MANIFEST, format!("{}: {e}", tar_path.display())))?;
    for entry in iter {
        let mut entry =
            entry.map_err(|e| err(EX_TEBAKO_MANIFEST, format!("{}: {e}", tar_path.display())))?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        // The carrier's paths are forward-slash store-relative spelling on
        // every platform; Windows' `Entry::path()` may hand back native
        // separators — normalize so the manifest lookups hold (tebako#1480).
        let path = entry
            .path()
            .map_err(|e| err(EX_TEBAKO_MANIFEST, format!("{}: {e}", tar_path.display())))?
            .to_string_lossy()
            .replace('\\', "/");
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .map_err(|e| err(EX_TEBAKO_IO, format!("{}: {e}", tar_path.display())))?;
        contents.insert(path, bytes);
    }
    let Some(manifest) = contents.remove(BUNDLE_MANIFEST) else {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{} carries no {BUNDLE_MANIFEST} manifest — it is not a tebako cache bundle",
                tar_path.display()
            ),
        ));
    };
    let manifest = String::from_utf8(manifest).map_err(|_| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("{BUNDLE_MANIFEST} is not UTF-8"),
        )
    })?;
    let bundle: CacheBundle = serde_norway::from_str(&manifest).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("{BUNDLE_MANIFEST} does not parse: {e}"),
        )
    })?;
    if bundle.schema != CACHE_BUNDLE_SCHEMA || bundle.schema_version != CACHE_BUNDLE_SCHEMA_VERSION
    {
        return Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "{BUNDLE_MANIFEST} is {} v{} — this tool speaks {CACHE_BUNDLE_SCHEMA} v{CACHE_BUNDLE_SCHEMA_VERSION}",
                bundle.schema, bundle.schema_version
            ),
        ));
    }

    // Verify EVERY digest before the first byte lands.
    let mut verified: Vec<VerifiedBundle> = Vec::new();
    for entry in &bundle.entries {
        let label = match (&entry.version, entry.kind.as_str()) {
            (Some(v), "payload") => format!("{}@{v}", entry.name),
            _ => entry.name.clone(),
        };
        let Some(anchor) = entry.sha256.as_deref().and_then(parse_anchor) else {
            return Err(err(
                EX_TEBAKO_SHA,
                format!(
                    "refusing to import {label}: the bundle carries no sha256 digest for it — nothing is imported"
                ),
            ));
        };
        if entry.kind != "runtime" && entry.kind != "payload" {
            return Err(err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "refusing to import {label}: unknown entry kind '{}'",
                    entry.kind
                ),
            ));
        }
        let mut payload = Vec::new();
        for file in &entry.files {
            let Some(bytes) = contents.get(&file.path) else {
                return Err(err(
                    EX_TEBAKO_UNAVAILABLE,
                    format!(
                        "refusing to import {label}: {} is named by the manifest but absent from the carrier — nothing is imported",
                        file.path
                    ),
                ));
            };
            let Some(pinned) = parse_anchor(&file.sha256) else {
                return Err(err(
                    EX_TEBAKO_SHA,
                    format!(
                        "refusing to import {label}: {} carries no sha256 digest in the manifest — nothing is imported",
                        file.path
                    ),
                ));
            };
            let actual = sha256_hex(bytes);
            if actual != pinned {
                return Err(err(
                    EX_TEBAKO_SHA,
                    format!(
                        "refusing to import {label}: {} digest {actual} does not match the bundle's pinned {pinned} — nothing is imported",
                        file.path
                    ),
                ));
            }
            payload.push((file.path.clone(), bytes.clone()));
        }
        let anchor_file = match (entry.kind.as_str(), &entry.version) {
            ("payload", Some(version)) => format!("payloads/{}/{version}.tfs", entry.name),
            _ => format!("runtimes/{}/sha256", entry.name),
        };
        let anchor_bytes = if entry.kind == "payload" {
            payload
                .iter()
                .find(|(p, _)| p == &anchor_file)
                .map(|(_, b)| sha256_hex(b))
        } else {
            payload
                .iter()
                .find(|(p, _)| p == &anchor_file)
                .and_then(|(_, b)| parse_anchor(&String::from_utf8_lossy(b)))
        };
        if anchor_bytes.as_deref() != Some(anchor.as_str()) {
            return Err(err(
                EX_TEBAKO_SHA,
                format!(
                    "refusing to import {label}: the carried artifact's digest does not match the entry's pinned anchor {anchor} — nothing is imported"
                ),
            ));
        }
        verified.push((entry.clone(), payload));
    }

    // The store-conflict check before the first write: an existing entry
    // with DIFFERENT bytes is never overwritten (the store holds registry
    // bytes); the same anchor is an idempotent skip.
    let mut to_land: Vec<VerifiedBundle> = Vec::new();
    let mut kept = 0usize;
    for (entry, payload) in verified {
        let label = match (&entry.version, entry.kind.as_str()) {
            (Some(v), "payload") => format!("{}@{v}", entry.name),
            _ => entry.name.clone(),
        };
        let anchor = entry.sha256.clone().unwrap_or_default();
        let existing = match (entry.kind.as_str(), &entry.version) {
            ("payload", Some(version)) => {
                match tebako_resolve::PayloadCache::with_root(home).get(&entry.name, version) {
                    Ok(found) => found.map(|e| e.sha256.to_ascii_lowercase()),
                    Err(e) => return Err(err(EX_TEBAKO_IO, e.to_string())),
                }
            }
            _ => existing_runtime_anchor(home, &entry.name),
        };
        match existing {
            Some(current) if current == anchor => {
                kept += 1;
                continue;
            }
            Some(current) => {
                return Err(err(
                    EX_TEBAKO_SHA,
                    format!(
                        "refusing to import {label}: the store already holds different bytes for it (anchor {current}, bundle {anchor}) — an existing entry is never overwritten; remove it first (`tebako cache prune`)"
                    ),
                ));
            }
            None => to_land.push((entry, payload)),
        }
    }

    let mut landed = 0usize;
    for (entry, payload) in &to_land {
        for (rel, bytes) in payload {
            let dest = home.join(rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|e| {
                    err(
                        EX_TEBAKO_IO,
                        format!("cannot create {}: {e}", parent.display()),
                    )
                })?;
            }
            // tmp + rename: a partial import is invisible. The read-only
            // bit is set on the artifacts after the rename (markers stay
            // writable).
            let tmp = dest.with_extension(format!("{}.part", std::process::id()));
            fs::write(&tmp, bytes).map_err(|e| {
                err(
                    EX_TEBAKO_IO,
                    format!("cannot stage {}: {e}", dest.display()),
                )
            })?;
            let is_marker = rel.ends_with(".sha256")
                || rel.ends_with(".origin")
                || rel.ends_with(".registry")
                || rel.ends_with(".yaml")
                || rel.ends_with(".json");
            if !is_marker {
                make_readonly(&tmp);
            }
            fs::rename(&tmp, &dest)
                .map_err(|e| err(EX_TEBAKO_IO, format!("cannot land {}: {e}", dest.display())))?;
        }
        landed += 1;
        let label = match (&entry.version, entry.kind.as_str()) {
            (Some(v), "payload") => format!("{}@{v}", entry.name),
            _ => entry.name.clone(),
        };
        println!(
            "imported {} {} ({})",
            entry.kind,
            label,
            entry.sha256.clone().unwrap_or_default()
        );
    }
    let bytes: u64 = to_land
        .iter()
        .flat_map(|(_, payload)| payload.iter())
        .map(|(_, b)| b.len() as u64)
        .sum();
    println!(
        "imported {landed} entries ({}), kept {kept} already present — store {}",
        crate::human_size(bytes),
        home.display()
    );
    Ok(())
}

fn existing_runtime_anchor(home: &Path, entry: &str) -> Option<String> {
    let dir = home.join("runtimes").join(entry);
    let text = fs::read_to_string(dir.join("sha256")).ok()?;
    parse_anchor(&text)
}

#[cfg(unix)]
fn make_readonly(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = fs::metadata(path) {
        let mut perms = meta.permissions();
        perms.set_mode(0o444);
        let _ = fs::set_permissions(path, perms);
    }
}

#[cfg(not(unix))]
fn make_readonly(_path: &Path) {}

// ---------------------------------------------------------------------
// unit tests (the planner is pure)
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn item(
        kind: StoreKind,
        name: &str,
        version: Option<&str>,
        bytes: u64,
        age_secs: u64,
    ) -> StoreItem {
        StoreItem {
            kind,
            name: name.to_string(),
            version: version.map(str::to_string),
            path: PathBuf::from(format!("/store/{name}")),
            bytes,
            last_used: UNIX_EPOCH + Duration::from_secs(10_000 - age_secs),
            lazy: false,
        }
    }

    #[test]
    fn within_budget_evicts_nothing() {
        let items = vec![item(StoreKind::Payload, "tool", Some("1.0"), 100, 0)];
        let plan = plan_eviction(&items, &StoreProtection::default(), 100);
        assert!(plan.victims.is_empty());
        assert_eq!(plan.over_after, 0);
    }

    #[test]
    fn lru_order_evicts_the_oldest_first_until_fit() {
        let items = vec![
            item(StoreKind::Payload, "a", Some("1.0"), 100, 300),
            item(StoreKind::Payload, "b", Some("1.0"), 100, 100),
            item(StoreKind::Payload, "c", Some("1.0"), 100, 200),
        ];
        let plan = plan_eviction(&items, &StoreProtection::default(), 150);
        let labels: Vec<String> = plan.victims.iter().map(|v| v.label()).collect();
        assert_eq!(labels, vec!["a@1.0", "c@1.0"]);
        assert_eq!(plan.freed, 200);
        assert_eq!(plan.over_after, 0);
    }

    #[test]
    fn a_pin_is_never_evicted_even_when_it_is_the_oldest() {
        let items = vec![
            item(StoreKind::Payload, "a", Some("1.0"), 100, 900),
            item(StoreKind::Payload, "a", Some("2.0"), 100, 100),
        ];
        let mut protection = StoreProtection::default();
        protection
            .payloads
            .insert(("a".to_string(), "1.0".to_string()));
        protection
            .payloads
            .insert(("a".to_string(), "2.0".to_string()));
        let plan = plan_eviction(&items, &protection, 10);
        assert!(plan.victims.is_empty());
        assert_eq!(plan.over_after, 190);
    }

    #[test]
    fn a_lazy_seeding_runtime_is_never_evicted() {
        let mut runtime = item(
            StoreKind::Runtime,
            "ruby-3.3.6-0.20.0-aarch64-darwin",
            None,
            500,
            900,
        );
        runtime.lazy = true;
        let items = vec![
            runtime,
            item(
                StoreKind::Runtime,
                "ruby-4.0.0-0.20.0-aarch64-darwin",
                None,
                500,
                10,
            ),
        ];
        let plan = plan_eviction(&items, &StoreProtection::default(), 500);
        let labels: Vec<String> = plan.victims.iter().map(|v| v.label()).collect();
        assert_eq!(labels, vec!["ruby-4.0.0-0.20.0-aarch64-darwin"]);
        assert_eq!(plan.freed, 500);
    }

    #[test]
    fn runtime_entry_names_parse_through_a_multi_dash_triplet() {
        assert_eq!(
            parse_runtime_entry_name("ruby-3.3.6-0.20.0-aarch64-darwin"),
            Some((
                "ruby".to_string(),
                "3.3.6".to_string(),
                "0.20.0".to_string(),
                "aarch64-darwin".to_string()
            ))
        );
        assert!(parse_runtime_entry_name("nonsense").is_none());
    }
}
