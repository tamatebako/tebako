//! `tebako x <name>[@<version>] [--] [args...]` — the zero-install
//! ephemeral runner (spec 16 §3.7, spec 04 §3b; tebako#1453).
//!
//! The everday "run this published tool now" path (the uvx/npx shape)
//! without the install ceremony: resolve the payload from the REGISTERED
//! registries through the same resolver `tebako install` uses
//! (`install::find_in_registries` + `install::plan_from_registry_entry` —
//! the chase, the status/yank rules, the signed-row policy, the index
//! mirror), fetch the verified bytes into the store's EPHEMERAL area
//! (`<home>/ephemeral/payloads/<name>/<version>.tfs`) with a TTL, and
//! dispatch through the shim/driver plan (`tebako_shim::dispatch::plan` —
//! the runtime resolution, the mount set, the launcher ABI v1 argv).
//!
//! What it never does: register a shim, write a `payloads/` installed
//! record, or claim an argv0 name. The ephemeral area is not the
//! installed store: `tebako uninstall` / `tebako info payloads` ignore
//! it, and `tebako cache prune` removes its expired entries (the TTL
//! default is 7 days).
//!
//! `tbx` is NOT claimed: the name is taken on RubyGems, npm and PyPI. An
//! argv0 alias (`tbx` or any user-chosen name) is installed only on the
//! explicit `tebako x --install-alias <name>` — a user-local link under
//! `<home>/bin/` plus the alias record this module's argv0 rewrite reads
//! (`rewrite_argv0`).
//!
//! `TEBAKO_OFFLINE=1` (and the air-gap mode): an unexpired ephemeral
//! entry runs; a miss is the named refusal (exit 69) before any registry
//! read. `--json` is the tooling form: it resolves, places and emits the
//! `x_schema: 1` document (the plan the run would exec) without
//! executing the payload.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tebako_resolve::plan::{
    execute_plan, CommitReport, FetchItem, FetchPlan, OciClass, StagedArtifact,
};
use tebako_resolve::{CacheEntry, Fetcher, InstallStatus, PayloadCache, Reference, Transport};
use tebako_shim::dispatch::{self, ExecPlan, JailFlags};
use tebako_shim::manifest::{Manifest, PayloadRecord};
use tebako_shim::resolve::{ProviderKind, Resolution, VersionSource};
use tebako_term::set::ProgressSet;

use crate::error::TebakoError;
use crate::install;

const EX_USAGE: i32 = 64;
const EX_TEBAKO_MANIFEST: i32 = 65;
const EX_TEBAKO_UNAVAILABLE: i32 = 69;
const EX_TEBAKO_IO: i32 = 74;

/// The ephemeral entry TTL: an entry placed by `tebako x` is reused
/// within this window and pruned after it (`tebako cache prune`).
pub const TTL_DAYS: u64 = 7;

const USAGE: &str = "usage: tebako x <name>[@<version>] [--json] [--] [<args>...] | tebako x --list [--json] | tebako x --install-alias <name> | tebako x --uninstall-alias <name>";

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, code)
}

fn map_shim(e: tebako_shim::ShimError) -> TebakoError {
    TebakoError::new(e.message, i32::from(e.code))
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The store's ephemeral area: payload images the `tebako x` verb placed
/// (TTL-bound, never a shim or an installed record). Same `payloads/`
/// grammar as the installed store so the cache machinery (locks, tmp +
/// rename placement, trust anchors, pool) is the one `PayloadCache`
/// implementation.
pub fn ephemeral_root(home: &Path) -> PathBuf {
    home.join("ephemeral")
}

fn record_path(eph: &Path, name: &str, version: &str) -> PathBuf {
    eph.join("payloads")
        .join(name)
        .join(format!("{version}.ephemeral.yaml"))
}

fn mirror_path(eph: &Path, name: &str, version: &str) -> PathBuf {
    eph.join("payloads")
        .join(name)
        .join(format!("{version}.manifest.yaml"))
}

fn targets_path(eph: &Path) -> PathBuf {
    eph.join("targets.yaml")
}

fn aliases_path(eph: &Path) -> PathBuf {
    eph.join("aliases.yaml")
}

fn schema_v1() -> u32 {
    1
}

/// One placed ephemeral entry (`<version>.ephemeral.yaml`): the TTL
/// record beside the image. `created_at`/`expires_at` are unix seconds.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct EphemeralRecord {
    #[serde(default = "schema_v1")]
    schema_version: u32,
    name: String,
    version: String,
    sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    registry: Option<String>,
    created_at: u64,
    expires_at: u64,
    ttl_days: u64,
}

/// The resolved-target record (`targets.yaml`): the payload a target
/// spelling resolved to, so an offline re-run of the same target is a
/// cache hit without a registry read. `expires_at` rides the entry's.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct TargetRecord {
    target: String,
    name: String,
    version: String,
    expires_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TargetsFile {
    #[serde(default = "schema_v1")]
    schema_version: u32,
    #[serde(default)]
    targets: Vec<TargetRecord>,
}

impl Default for TargetsFile {
    fn default() -> Self {
        TargetsFile {
            schema_version: 1,
            targets: Vec::new(),
        }
    }
}

/// One `tebako x` argv0 alias (`aliases.yaml`): the linked name and the
/// verb it dispatches (`x`).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct AliasRecord {
    name: String,
    verb: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AliasesFile {
    #[serde(default = "schema_v1")]
    schema_version: u32,
    #[serde(default)]
    aliases: Vec<AliasRecord>,
}

impl Default for AliasesFile {
    fn default() -> Self {
        AliasesFile {
            schema_version: 1,
            aliases: Vec::new(),
        }
    }
}

/// How the invocation found its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceStatus {
    /// An unexpired ephemeral entry answered — nothing was fetched.
    Hit,
    /// The bytes were fetched (and verified) into the ephemeral area now.
    Fetched,
}

impl PlaceStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            PlaceStatus::Hit => "hit",
            PlaceStatus::Fetched => "fetched",
        }
    }
}

/// One ephemeral payload entry, as the dispatch and the listings see it.
#[derive(Debug, Clone)]
pub struct EphemeralEntry {
    pub name: String,
    pub version: String,
    pub image: PathBuf,
    pub manifest_mirror: PathBuf,
    pub sha_marker: PathBuf,
    pub tree: PathBuf,
    pub sha256: String,
    pub registry: Option<String>,
    pub created_at: u64,
    pub expires_at: u64,
    pub ttl_days: u64,
    pub status: PlaceStatus,
}

impl EphemeralEntry {
    fn from_record(eph: &Path, rec: &EphemeralRecord, sha256: String, status: PlaceStatus) -> Self {
        EphemeralEntry {
            name: rec.name.clone(),
            version: rec.version.clone(),
            image: tpkg::payload_store::image_path(eph, &rec.name, &rec.version),
            manifest_mirror: mirror_path(eph, &rec.name, &rec.version),
            sha_marker: tpkg::payload_store::sha_marker_path(eph, &rec.name, &rec.version),
            tree: tpkg::payload_store::tree_path(eph, &rec.name, &rec.version),
            sha256,
            registry: rec.registry.clone(),
            created_at: rec.created_at,
            expires_at: rec.expires_at,
            ttl_days: rec.ttl_days,
            status,
        }
    }
}

// ---------------------------------------------------------------------
// the parsed argv
// ---------------------------------------------------------------------

#[derive(Debug, Default, PartialEq, Eq)]
struct Invocation {
    target: Option<String>,
    payload_args: Vec<String>,
    json: bool,
    list: bool,
    install_alias: Option<String>,
    uninstall_alias: Option<String>,
}

/// Parse the `tebako x` argv. Flags before the target token are this
/// verb's; the first positional target ends the flag scan and everything
/// after it is the payload's argv verbatim (`--` is the explicit
/// separator). A usage error names the offending token.
fn parse_args(args: &[String]) -> Result<Invocation, TebakoError> {
    let mut inv = Invocation::default();
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "--json" => inv.json = true,
            "--list" => inv.list = true,
            "--install-alias" => {
                i += 1;
                let Some(value) = args.get(i) else {
                    return Err(err(
                        EX_USAGE,
                        format!("--install-alias needs a name ({USAGE})"),
                    ));
                };
                inv.install_alias = Some(value.clone());
            }
            "--uninstall-alias" => {
                i += 1;
                let Some(value) = args.get(i) else {
                    return Err(err(
                        EX_USAGE,
                        format!("--uninstall-alias needs a name ({USAGE})"),
                    ));
                };
                inv.uninstall_alias = Some(value.clone());
            }
            "--" => {
                i += 1;
                if inv.target.is_none() && i < args.len() {
                    inv.target = Some(args[i].clone());
                    i += 1;
                }
                inv.payload_args = args[i..].to_vec();
                break;
            }
            other if other.starts_with('-') => {
                return Err(err(
                    EX_USAGE,
                    format!("unknown x option '{other}' ({USAGE})"),
                ));
            }
            other => {
                inv.target = Some(other.to_string());
                inv.payload_args = args[i + 1..].to_vec();
                break;
            }
        }
        i += 1;
    }
    let actions = [
        inv.list,
        inv.install_alias.is_some(),
        inv.uninstall_alias.is_some(),
    ]
    .iter()
    .filter(|b| **b)
    .count();
    if actions > 1 {
        return Err(err(
            EX_USAGE,
            format!("--list, --install-alias and --uninstall-alias are separate actions — pick one ({USAGE})"),
        ));
    }
    if actions == 1 {
        if inv.target.is_some() || !inv.payload_args.is_empty() {
            return Err(err(
                EX_USAGE,
                format!("--list/--install-alias/--uninstall-alias take no target or payload args ({USAGE})"),
            ));
        }
        return Ok(inv);
    }
    if inv.target.is_none() {
        return Err(err(EX_USAGE, USAGE.to_string()));
    }
    Ok(inv)
}

/// Does this `tebako x` argv ask for the `--json` machine document? Only
/// the leading flags (before the target token / `--`) count — a `--json`
/// after the target is the payload's own argument.
pub fn wants_json(args: &[String]) -> bool {
    for arg in args {
        match arg.as_str() {
            "--json" => return true,
            "--list" => {}
            "--install-alias" | "--uninstall-alias" => {}
            "--" => return false,
            other if other.starts_with('-') => {}
            _ => return false,
        }
    }
    false
}

// ---------------------------------------------------------------------
// the verb
// ---------------------------------------------------------------------

/// `tebako x …` — the verb's whole surface. `Ok(code)` for the
/// non-executing forms (`--list`, `--install-alias`, `--json`); the run
/// form execs the payload (replacing the process) and returns `Err` only
/// on failure.
pub fn run(home: &Path, args: &[String]) -> Result<i32, TebakoError> {
    let inv = parse_args(args)?;
    if let Some(name) = &inv.install_alias {
        println!("{}", install_alias(home, name)?);
        return Ok(0);
    }
    if let Some(name) = &inv.uninstall_alias {
        println!("{}", uninstall_alias(home, name)?);
        return Ok(0);
    }
    let now = now_unix();
    if inv.list {
        print!("{}", list_entries(home, inv.json, now)?);
        return Ok(0);
    }
    let target = inv
        .target
        .as_deref()
        .ok_or_else(|| err(EX_USAGE, USAGE.to_string()))?;
    let entry = place(home, target, now)?;
    let ctx = Ctx::for_home(home);
    let (command, plan) = compose_plan(&entry, &inv.payload_args, &ctx)?;
    if inv.json {
        println!(
            "{}",
            render_run_json(target, &entry, &inv.payload_args, &command, &plan)
        );
        return Ok(0);
    }
    let failure = dispatch::exec(&plan);
    Err(map_shim(failure))
}

struct Ctx {
    inner: tebako_shim::Ctx,
}

impl Ctx {
    fn for_home(home: &Path) -> Ctx {
        Ctx {
            inner: tebako_shim::Ctx {
                home: home.to_path_buf(),
                // A deleted cwd must not kill the dispatch (the shim rule).
                cwd: std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")),
                env: std::env::vars().collect(),
            },
        }
    }
}

// ---------------------------------------------------------------------
// resolution + placement
// ---------------------------------------------------------------------

/// The payload's command: the primary entry of its manifest's exposure
/// set (`<name>` for a single-command payload).
struct Command {
    tool: String,
    entry: String,
    path: String,
}

fn resolve_command(manifest: &Manifest, name: &str, version: &str) -> Result<Command, TebakoError> {
    if let Some(ex) = manifest.entry_exposures().into_iter().find(|e| e.primary) {
        let path = manifest
            .entrypoint(&ex.entry)
            .map(|d| d.path)
            .unwrap_or_default();
        return Ok(Command {
            tool: ex.shim_name,
            entry: ex.entry,
            path,
        });
    }
    Err(err(
        EX_TEBAKO_MANIFEST,
        format!(
            "payload \"{name}\" {version} declares no entrypoint — `tebako x` runs a payload's executable command; a data slice is mounted or extracted (`tfs exec`) and a runtime is reached through `tebako run <engine>`"
        ),
    ))
}

/// Resolve a target to an unexpired ephemeral entry: a recorded target
/// resolution → an explicit `@version` cache probe → the registered
/// registries (miss, offline = named refusal) → fetch into the
/// ephemeral cache.
fn place(home: &Path, target: &str, now: u64) -> Result<EphemeralEntry, TebakoError> {
    let eph = ephemeral_root(home);
    let cache = PayloadCache::with_root(&eph);
    let (scope, name, version_req) = install::parse_nickname(target)?;
    // 1. A recorded resolution of this exact target spelling within its
    //    TTL answers without a registry read (the offline re-run).
    let recorded =
        target_lookup(&eph, target)?.filter(|rec| rec.expires_at > now && rec.name == name);
    let seen = recorded
        .map(|rec| live_entry(&eph, &cache, &rec.name, &rec.version, now))
        .transpose()?
        .flatten();
    if let Some(entry) = seen {
        return Ok(entry);
    }
    // 2. An explicit `@version` names its own cache key: the ephemeral
    //    entry answers without a registry read.
    let explicit = match &version_req {
        Some(version) => live_entry(&eph, &cache, &name, version, now)?,
        None => None,
    };
    if let Some(entry) = explicit {
        record_target(&eph, target, &entry);
        return Ok(entry);
    }
    // 3. A miss: offline is the named refusal before any registry read
    //    (the ephemeral cache is cache-only when offline).
    if tebako_resolve::cache::offline() {
        return Err(err(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "TEBAKO_OFFLINE=1: the ephemeral cache holds no unexpired entry for '{target}' ({})\n  `tebako x` is cache-only when offline — run `tebako x {target}` online once to place it, or `tebako x --list` to see the ephemeral entries",
                eph.join("payloads").display()
            ),
        ));
    }
    // 4. Resolve through the registered registries (the install resolver:
    //    the chase, the row status rules, the signed policy, the mirror
    //    index — one resolver, no second reading of a registry).
    let env: BTreeMap<String, String> = std::env::vars().collect();
    let fetcher = Fetcher::new();
    let plan = resolve_plan(home, &fetcher, &scope, &name, version_req.as_deref(), &env)?;
    // 5. Materialise the verified bytes into the ephemeral cache.
    let entry = fetch_into_ephemeral(home, &fetcher, &plan, now)?;
    record_target(&eph, target, &entry);
    Ok(entry)
}

/// The ephemeral entry for `(name, version)` when its record is present,
/// unexpired, and its image + trust anchor are in place.
fn live_entry(
    eph: &Path,
    cache: &PayloadCache,
    name: &str,
    version: &str,
    now: u64,
) -> Result<Option<EphemeralEntry>, TebakoError> {
    let Some(rec) = load_record(eph, name, version)? else {
        return Ok(None);
    };
    if rec.expires_at <= now {
        return Ok(None);
    }
    let Some(entry) = cache.get(name, version).map_err(install::map_resolve)? else {
        return Ok(None);
    };
    Ok(Some(EphemeralEntry::from_record(
        eph,
        &rec,
        entry.sha256,
        PlaceStatus::Hit,
    )))
}

/// Nickname → `InstallPlan` through the registered registries. The
/// registry walk, the version selection, the host row and the anchor are
/// the install resolver's own (`find_in_registries` +
/// `plan_from_registry_entry`); the miss/ambiguity shapes name the same
/// facts `tebako install` does, with `tebako x`'s remedies.
fn resolve_plan<T: Transport>(
    home: &Path,
    fetcher: &Fetcher<T>,
    scope: &Option<String>,
    name: &str,
    version_req: Option<&str>,
    env: &BTreeMap<String, String>,
) -> Result<install::InstallPlan, TebakoError> {
    let (mut found, chases) = install::find_in_registries(home, fetcher, name, scope.as_deref())?;
    match found.len() {
        0 => {
            let registries = install::registered_registries_listing(home)?;
            let chased = install::chased_listing(&chases);
            let chased = if chased.is_empty() {
                chased
            } else {
                format!("\n{chased}")
            };
            Err(err(
                EX_TEBAKO_MANIFEST,
                match scope {
                    Some(alias) => format!(
                        "registry '{alias}' carries no payload named '{name}'\n  registered registries:\n{registries}{chased}"
                    ),
                    None => format!(
                        "no registered registry carries a payload named '{name}'\n  registered registries:\n{registries}{chased}\n  register one with: tebako add-registry <ref>"
                    ),
                },
            ))
        }
        1 => {
            let hit = found.pop().expect("len == 1 checked");
            install::plan_from_registry_entry(&hit, version_req, None, home, env)
        }
        n => Err(err(
            EX_TEBAKO_MANIFEST,
            format!(
                "payload '{name}' is listed by {n} registered registries (AmbiguousRegistries):\n{}\n  disambiguate with the registry alias: tebako x <alias>/{name}[@<version>] (`tebako list-registries` shows the aliases)",
                found
                    .iter()
                    .map(install::hit_listing)
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
        )),
    }
}

/// Fetch the planned payload into the ephemeral cache under install's
/// trust discipline: the declared signature arms verify BEFORE the sha
/// pin (spec 09 §4), the identity gate runs BEFORE placement
/// (tebako#872), and the bytes commit through `PayloadCache::install_staged`
/// (flock, tmp + rename, the `.sha256` anchor). An image already in the
/// ephemeral cache (its anchor stood) answers without a fetch — the TTL
/// record is renewed. The manifest mirror (`<version>.manifest.yaml`,
/// spec 05 §3.0a) and the TTL record are written after the commit.
fn fetch_into_ephemeral<T: Transport + Sync>(
    home: &Path,
    fetcher: &Fetcher<T>,
    plan: &install::InstallPlan,
    now: u64,
) -> Result<EphemeralEntry, TebakoError> {
    let eph = ephemeral_root(home);
    let cache = PayloadCache::with_root(&eph);
    if let Some(entry) = cache
        .get(&plan.name, &plan.version)
        .map_err(install::map_resolve)?
    {
        let rec = write_record(&eph, &entry, plan.origin_registry.clone(), now)?;
        return Ok(EphemeralEntry::from_record(
            &eph,
            &rec,
            entry.sha256,
            PlaceStatus::Hit,
        ));
    }
    let mut attempts: Vec<Reference> = Vec::with_capacity(1 + plan.mirrors.len());
    attempts.push(plan.reference.clone());
    attempts.extend(plan.mirrors.iter().cloned());
    let total = attempts.len();
    let anchor: Option<String> = plan
        .expected_sha256
        .clone()
        .or_else(|| plan.reference.sha256().map(str::to_string));
    let jobs = crate::resolve::fetch_jobs(home)?;
    let progress = ProgressSet::stderr();
    let title = format!("payload {}@{}", plan.name, plan.version);
    let mut failures: Vec<(i32, String)> = Vec::new();
    let mut landed: Option<(CacheEntry, InstallStatus)> = None;
    for reference in &attempts {
        let sink = install::InstallSink::default();
        let item = FetchItem {
            display: title.clone(),
            reference: reference.clone(),
            sha256_pin: anchor.clone(),
            resume: None,
            size_hint: None,
            tmp_dir: cache.root().join("tmp"),
            registry_alias: plan.registry_alias.clone(),
            oci_class: OciClass::Payload,
            lazy: false,
            commit: Box::new(|staged: &StagedArtifact| {
                match install::verify_signature_staged(home, fetcher, staged, plan, reference) {
                    Ok(Some(signer)) => sink.add_signer(signer),
                    Ok(None) => {}
                    Err(e) => return Err(sink.fail(e)),
                }
                let embedded = match install::staged_embedded_manifest(
                    &plan.name,
                    &plan.version,
                    staged.tmp,
                ) {
                    Ok(m) => m,
                    Err(e) => return Err(sink.fail(e)),
                };
                if let Err(e) = install::check_identity_gate(staged.tmp, plan, embedded.as_ref()) {
                    return Err(sink.fail(e));
                }
                // The store identity: the manifest's when the image
                // carries one (embedded wins — spec 03 §1), the plan's
                // otherwise.
                let (store_name, store_version) = match &embedded {
                    Some(m) => (m.identity.name.clone(), m.identity.version.clone()),
                    None => (plan.name.clone(), plan.version.clone()),
                };
                match cache.install_staged(
                    &store_name,
                    &store_version,
                    anchor.as_deref(),
                    staged.tmp,
                    staged.sha256,
                    staged.origin,
                ) {
                    Ok(installed) => {
                        sink.add_entry(installed);
                        Ok(CommitReport {
                            line: (reference != &plan.reference).then(|| {
                                format!(
                                    "placed {} ({} B) — served by mirror {reference}",
                                    staged.display, staged.size
                                )
                            }),
                        })
                    }
                    Err(e) => Err(sink.fail(install::map_resolve(e))),
                }
            }),
        };
        let result = execute_plan(
            fetcher.transport(),
            FetchPlan::new(title.clone(), vec![item]),
            jobs,
            Some(&progress),
        );
        if let Some(e) = sink.take_error() {
            failures.push((e.code, format!("{reference}: {e}")));
            continue;
        }
        if let Err(e) = result {
            let e = install::map_resolve(e);
            failures.push((e.code, format!("{reference}: {e}")));
            continue;
        }
        let entry = sink
            .take_entry()
            .ok_or_else(|| err(EX_TEBAKO_IO, "the fetch plan ended without a commit"))?;
        landed = Some((entry.0, entry.1));
        break;
    }
    let Some((mut entry, _status)) = landed else {
        if failures.len() == 1 {
            let (code, line) = &failures[0];
            return Err(err(*code, line.clone()));
        }
        let code = failures
            .iter()
            .map(|(c, _)| *c)
            .find(|c| *c != EX_TEBAKO_UNAVAILABLE)
            .unwrap_or(EX_TEBAKO_UNAVAILABLE);
        let lines = failures
            .iter()
            .map(|(_, line)| format!("    - {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        return Err(err(
            code,
            format!(
                "{} {} could not be fetched from any of its {total} locators (the primary and its mirrors):\n{lines}",
                plan.name, plan.version
            ),
        ));
    };
    if let Some(registry) = &plan.origin_registry {
        if entry.registry.as_deref() != Some(registry.as_str()) {
            cache
                .mark_registry(&entry.name, &entry.version, registry)
                .map_err(install::map_resolve)?;
        }
        entry.registry = Some(registry.clone());
    }
    let mut notes = Vec::new();
    let mirror = install::build_mirror(&entry, plan, &mut notes)?;
    for note in &notes {
        eprintln!("tebako x: note: {note}");
    }
    mirror
        .save(&mirror_path(&eph, &entry.name, &entry.version))
        .map_err(map_shim)?;
    let rec = write_record(&eph, &entry, plan.origin_registry.clone(), now)?;
    install::journal(
        home,
        &format!(
            "event=ephemeral-fetch name={} version={} registry={} expires_at={}",
            rec.name,
            rec.version,
            rec.registry.as_deref().unwrap_or("-"),
            rec.expires_at
        ),
    );
    Ok(EphemeralEntry::from_record(
        &eph,
        &rec,
        entry.sha256,
        PlaceStatus::Fetched,
    ))
}

// ---------------------------------------------------------------------
// the ephemeral records
// ---------------------------------------------------------------------

fn write_yaml<T: Serialize>(path: &Path, value: &T) -> Result<(), TebakoError> {
    let text = serde_norway::to_string(value).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot serialize {}: {e}", path.display()),
        )
    })?;
    let dir = path.parent().ok_or_else(|| {
        err(
            EX_TEBAKO_IO,
            format!("{} has no parent directory", path.display()),
        )
    })?;
    std::fs::create_dir_all(dir).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot create {}: {e}", dir.display()),
        )
    })?;
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "ephemeral".to_string());
    let tmp = dir.join(format!(".{file_name}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, text)
        .map_err(|e| err(EX_TEBAKO_IO, format!("cannot write {}: {e}", tmp.display())))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot install {}: {e}", path.display()),
        )
    })?;
    Ok(())
}

fn load_record(
    eph: &Path,
    name: &str,
    version: &str,
) -> Result<Option<EphemeralRecord>, TebakoError> {
    let path = record_path(eph, name, version);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(err(
                EX_TEBAKO_IO,
                format!("cannot read the ephemeral record {}: {e}", path.display()),
            ))
        }
    };
    serde_norway::from_str::<EphemeralRecord>(&text)
        .map(Some)
        .map_err(|e| {
            err(
                EX_TEBAKO_MANIFEST,
                format!(
                    "the ephemeral record {} does not parse: {e} — remove it (or run `tebako x --list` for the rest) and re-run",
                    path.display()
                ),
            )
        })
}

/// Write the TTL record for a placed image: `created_at = now`,
/// `expires_at = now + TTL_DAYS`.
fn write_record(
    eph: &Path,
    entry: &CacheEntry,
    registry: Option<String>,
    now: u64,
) -> Result<EphemeralRecord, TebakoError> {
    let rec = EphemeralRecord {
        schema_version: 1,
        name: entry.name.clone(),
        version: entry.version.clone(),
        sha256: entry.sha256.clone(),
        registry,
        created_at: now,
        expires_at: now + TTL_DAYS * 86_400,
        ttl_days: TTL_DAYS,
    };
    write_yaml(&record_path(eph, &entry.name, &entry.version), &rec)?;
    Ok(rec)
}

fn load_targets(eph: &Path) -> Result<TargetsFile, TebakoError> {
    let path = targets_path(eph);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(TargetsFile::default()),
        Err(e) => {
            return Err(err(
                EX_TEBAKO_IO,
                format!("cannot read {}: {e}", path.display()),
            ))
        }
    };
    serde_norway::from_str::<TargetsFile>(&text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("{} does not parse: {e}", path.display()),
        )
    })
}

fn target_lookup(eph: &Path, target: &str) -> Result<Option<TargetRecord>, TebakoError> {
    Ok(load_targets(eph)?
        .targets
        .into_iter()
        .find(|t| t.target == target))
}

/// Record the resolved target (the offline re-run link). Best effort: a
/// failed record write notes on stderr, never fails a run that resolved.
fn record_target(eph: &Path, target: &str, entry: &EphemeralEntry) {
    let mut file = load_targets(eph).unwrap_or_default();
    file.schema_version = 1;
    file.targets.retain(|t| t.target != target);
    file.targets.push(TargetRecord {
        target: target.to_string(),
        name: entry.name.clone(),
        version: entry.version.clone(),
        expires_at: entry.expires_at,
    });
    if let Err(e) = write_yaml(&targets_path(eph), &file) {
        eprintln!(
            "tebako x: note: the resolved-target record was not written: {}",
            e.message
        );
    }
}

// ---------------------------------------------------------------------
// the dispatch plan
// ---------------------------------------------------------------------

/// The ephemeral entry's dispatch plan: the shim's own `plan` (runtime
/// resolution — cache first, lazy download on a miss, the launcher ABI
/// v1 argv, the mount set) composed with the same jail environment a
/// shim dispatch exports (the payload's host request ∩ the profile's
/// jail, the air-gap token) and the trust bridge.
fn compose_plan(
    entry: &EphemeralEntry,
    args: &[String],
    ctx: &Ctx,
) -> Result<(Command, ExecPlan), TebakoError> {
    let manifest = Manifest::load(&entry.manifest_mirror).map_err(map_shim)?;
    let command = resolve_command(&manifest, &entry.name, &entry.version)?;
    let res = Resolution {
        tool: command.tool.clone(),
        chain_tool: command.tool.clone(),
        entrypoint_name: command.entry.clone(),
        alias_of: None,
        payload_name: entry.name.clone(),
        version: entry.version.clone(),
        source: VersionSource::RegistryDefault(
            entry
                .registry
                .clone()
                .unwrap_or_else(|| "the ephemeral cache".to_string()),
        ),
        provider: ProviderKind::Own,
        record: PayloadRecord {
            image: entry.image.clone(),
            sha_marker: entry.sha_marker.clone(),
            manifest_mirror: entry.manifest_mirror.clone(),
            tree: entry.tree.clone(),
        },
        manifest,
        exposed: None,
    };
    let jail_env = dispatch::compose_jail_env(&res, &JailFlags::default(), args, &ctx.inner)
        .map_err(map_shim)?;
    let mut plan = dispatch::plan(&res, args, &ctx.inner, true, jail_env).map_err(map_shim)?;
    tebako_shim::trust::apply(&mut plan, &ctx.inner).map_err(map_shim)?;
    Ok((command, plan))
}

fn json_str(v: Option<&str>) -> tebako_json::Value {
    match v {
        Some(text) => tebako_json::Value::String(text.to_string()),
        None => tebako_json::Value::Null,
    }
}

fn json_num(v: u64) -> tebako_json::Value {
    tebako_json::Value::Number(v.to_string())
}

fn json_obj(members: Vec<(&str, tebako_json::Value)>) -> tebako_json::Value {
    tebako_json::Value::Object(
        members
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

/// The `x_schema: 1` document of one resolved run: the ephemeral
/// placement, the entry, the runtime and the exact argv the run executes.
fn render_run_json(
    target: &str,
    entry: &EphemeralEntry,
    payload_args: &[String],
    command: &Command,
    plan: &ExecPlan,
) -> String {
    let (program, runtime_image) = match &plan.runtime {
        tebako_shim::runtime::RuntimeResolution::Ready(rt) => (
            rt.exe.display().to_string(),
            rt.image.as_ref().map(|p| p.display().to_string()),
        ),
        tebako_shim::runtime::RuntimeResolution::Zero => (plan.program.display().to_string(), None),
    };
    let doc = json_obj(vec![
        ("x_schema", json_num(1)),
        ("target", json_str(Some(target))),
        ("name", json_str(Some(&entry.name))),
        ("version", json_str(Some(&entry.version))),
        ("status", json_str(Some(entry.status.as_str()))),
        ("registry", json_str(entry.registry.as_deref())),
        ("entrypoint", json_str(Some(&command.entry))),
        ("entry_path", json_str(Some(&command.path))),
        (
            "ephemeral",
            json_obj(vec![
                ("image", json_str(Some(&entry.image.display().to_string()))),
                (
                    "manifest",
                    json_str(Some(&entry.manifest_mirror.display().to_string())),
                ),
                ("sha256", json_str(Some(&entry.sha256))),
                ("ttl_days", json_num(entry.ttl_days)),
                ("created_at_unix", json_num(entry.created_at)),
                ("expires_at_unix", json_num(entry.expires_at)),
            ]),
        ),
        (
            "runtime",
            json_obj(vec![
                ("program", json_str(Some(&program))),
                ("image", json_str(runtime_image.as_deref())),
            ]),
        ),
        (
            "argv",
            tebako_json::Value::Array(
                plan.argv
                    .iter()
                    .map(|a| tebako_json::Value::String(a.clone()))
                    .collect(),
            ),
        ),
        (
            "args",
            tebako_json::Value::Array(
                payload_args
                    .iter()
                    .map(|a| tebako_json::Value::String(a.clone()))
                    .collect(),
            ),
        ),
        (
            "mounts",
            tebako_json::Value::Array(
                plan.mounts
                    .iter()
                    .map(|m| tebako_json::Value::String(m.triple()))
                    .collect(),
            ),
        ),
    ]);
    tebako_json::to_string(&doc)
}

// ---------------------------------------------------------------------
// --list
// ---------------------------------------------------------------------

fn remaining(expires_at: u64, now: u64) -> String {
    if expires_at <= now {
        let ago = now - expires_at;
        if ago < 3600 {
            format!("expired {}m ago", ago / 60)
        } else if ago < 86_400 {
            format!("expired {}h ago", ago / 3600)
        } else {
            format!("expired {}d ago", ago / 86_400)
        }
    } else {
        let left = expires_at - now;
        if left < 3600 {
            format!("expires in {}m", left / 60)
        } else if left < 86_400 {
            format!("expires in {}h", left / 3600)
        } else {
            format!("expires in {}d", left / 86_400)
        }
    }
}

fn size_human(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// `tebako x --list [--json]` — the ephemeral entries on disk (expired
/// ones included, marked until `tebako cache prune` removes them).
fn list_entries(home: &Path, json: bool, now: u64) -> Result<String, TebakoError> {
    let eph = ephemeral_root(home);
    let cache = PayloadCache::with_root(&eph);
    let mut entries: Vec<(CacheEntry, Option<EphemeralRecord>, u64)> = Vec::new();
    let mut total = 0u64;
    for entry in cache.list() {
        let rec = load_record(&eph, &entry.name, &entry.version)?;
        let size = std::fs::metadata(&entry.path).map(|m| m.len()).unwrap_or(0);
        total += size;
        entries.push((entry, rec, size));
    }
    if json {
        let items: Vec<tebako_json::Value> = entries
            .iter()
            .map(|(entry, rec, size)| {
                let created_at = match rec {
                    Some(r) => json_num(r.created_at),
                    None => tebako_json::Value::Null,
                };
                let expires_at = match rec {
                    Some(r) => json_num(r.expires_at),
                    None => tebako_json::Value::Null,
                };
                let live = rec.as_ref().is_some_and(|r| r.expires_at > now);
                json_obj(vec![
                    ("name", json_str(Some(&entry.name))),
                    ("version", json_str(Some(&entry.version))),
                    ("path", json_str(Some(&entry.path.display().to_string()))),
                    ("sha256", json_str(Some(&entry.sha256))),
                    ("size_bytes", json_num(*size)),
                    (
                        "registry",
                        json_str(
                            rec.as_ref()
                                .and_then(|r| r.registry.as_deref())
                                .or(entry.registry.as_deref()),
                        ),
                    ),
                    ("created_at_unix", created_at),
                    ("expires_at_unix", expires_at),
                    ("expired", tebako_json::Value::Bool(!live)),
                ])
            })
            .collect();
        let doc = json_obj(vec![
            ("x_schema", json_num(1)),
            ("ephemeral_root", json_str(Some(&eph.display().to_string()))),
            ("entries", tebako_json::Value::Array(items)),
            ("total_bytes", json_num(total)),
        ]);
        return Ok(format!("{}\n", tebako_json::to_string(&doc)));
    }
    let mut out = String::new();
    if entries.is_empty() {
        out.push_str(&format!(
            "No ephemeral entries ({})\n  `tebako x <name>[@<version>]` places one for its TTL ({} days)\n",
            eph.join("payloads").display(),
            TTL_DAYS
        ));
        return Ok(out);
    }
    out.push_str(&format!(
        "Ephemeral entries ({}):\n",
        eph.join("payloads").display()
    ));
    for (entry, rec, size) in &entries {
        let ttl = match rec {
            Some(r) => remaining(r.expires_at, now),
            None => "expired (no record)".to_string(),
        };
        out.push_str(&format!(
            "  {:<36} {:>9}  {}{}\n",
            format!("{}@{}", entry.name, entry.version),
            size_human(*size),
            ttl,
            rec.as_ref()
                .and_then(|r| r.registry.as_deref())
                .map(|r| format!("  ({r})"))
                .unwrap_or_default()
        ));
    }
    out.push_str(&format!(
        "Total ({} ephemeral entry(ies))  {}\n",
        entries.len(),
        size_human(total)
    ));
    out.push_str("`tebako cache prune` removes the expired entries\n");
    Ok(out)
}

// ---------------------------------------------------------------------
// pruning (`tebako cache prune`'s ephemeral arm)
// ---------------------------------------------------------------------

/// Remove the expired ephemeral entries (and, with `all`, every ephemeral
/// entry); the live entries stay. Their TTL records and the resolved-
/// target rows pointing at them go with them. Returns the removed
/// `(name, version)` pairs.
pub fn prune_ephemeral(home: &Path, all: bool) -> Result<Vec<(String, String)>, TebakoError> {
    let eph = ephemeral_root(home);
    if !eph.join("payloads").is_dir() {
        return Ok(Vec::new());
    }
    let cache = PayloadCache::with_root(&eph);
    let now = now_unix();
    let mut keep = tebako_resolve::ProtectedSet::new();
    for entry in cache.list() {
        let live =
            load_record(&eph, &entry.name, &entry.version)?.is_some_and(|r| r.expires_at > now);
        if live && !all {
            keep.insert((entry.name.clone(), entry.version.clone()));
        }
    }
    let removed = cache
        .prune(true, None, &keep)
        .map_err(install::map_resolve)?;
    for (name, version) in &removed {
        let _ = std::fs::remove_file(record_path(&eph, name, version));
        // Only succeeds when the name's payloads dir is now empty.
        let _ = std::fs::remove_dir(eph.join("payloads").join(name));
    }
    if !removed.is_empty() {
        drop_pruned_targets(&eph, &removed);
    }
    Ok(removed)
}

/// Drop the resolved-target rows of the pruned entries.
fn drop_pruned_targets(eph: &Path, removed: &[(String, String)]) {
    let Ok(mut targets) = load_targets(eph) else {
        return;
    };
    targets
        .targets
        .retain(|t| !removed.iter().any(|(n, v)| t.name == *n && t.version == *v));
    let _ = write_yaml(&targets_path(eph), &targets);
}

// ---------------------------------------------------------------------
// the argv0 alias (explicit only; `tbx` is never claimed by default)
// ---------------------------------------------------------------------

/// The names an alias may never take: the toolchain's own binaries.
const RESERVED_ALIASES: [&str; 5] = [
    "tebako",
    "tebako-shim",
    "tebako-pkg",
    "tfs",
    "tebako-bootstrap",
];

fn load_aliases(eph: &Path) -> Result<AliasesFile, TebakoError> {
    let path = aliases_path(eph);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(AliasesFile::default()),
        Err(e) => {
            return Err(err(
                EX_TEBAKO_IO,
                format!("cannot read {}: {e}", path.display()),
            ))
        }
    };
    serde_norway::from_str::<AliasesFile>(&text).map_err(|e| {
        err(
            EX_TEBAKO_MANIFEST,
            format!("{} does not parse: {e}", path.display()),
        )
    })
}

fn valid_alias_name(name: &str) -> Result<(), TebakoError> {
    tpkg::payload_store::check_component("alias name", name).map_err(|e| err(EX_USAGE, e))?;
    if RESERVED_ALIASES.contains(&name) {
        return Err(err(
            EX_USAGE,
            format!(
                "the alias '{name}' would collide with the toolchain's own binary — pick another name (the alias is a user-local link under <TEBAKO_HOME>/bin)"
            ),
        ));
    }
    Ok(())
}

fn alias_link(home: &Path, name: &str) -> PathBuf {
    home.join("bin")
        .join(tebako_shim::manage::shim_file_name(name))
}

/// `tebako x --install-alias <name>` — the explicit, user-local argv0
/// alias for `tebako x` (spec 16 §3.7: `tbx` is never installed by
/// default and never claimed as a shipped command). Creates a link to
/// this `tebako` binary under `<TEBAKO_HOME>/bin/` and records the name;
/// the binary's argv0 rewrite (`rewrite_argv0`) maps it to `tebako x`.
fn install_alias(home: &Path, name: &str) -> Result<String, TebakoError> {
    valid_alias_name(name)?;
    let exe = std::env::current_exe().map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot resolve the running tebako binary: {e}"),
        )
    })?;
    let link = alias_link(home, name);
    if let Some(parent) = link.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot create {}: {e}", parent.display()),
            )
        })?;
    }
    let standing = std::fs::symlink_metadata(&link).is_ok();
    if standing && !is_our_link(&link, &exe) {
        return Err(err(
            EX_USAGE,
            format!(
                "refusing to overwrite {} — it is not this tebako's alias link; remove it yourself first",
                link.display()
            ),
        ));
    }
    if standing {
        let _ = std::fs::remove_file(&link);
    }
    link_binary(&exe, &link)?;
    let eph = ephemeral_root(home);
    let mut file = load_aliases(&eph)?;
    file.schema_version = 1;
    file.aliases.retain(|a| a.name != name);
    file.aliases.push(AliasRecord {
        name: name.to_string(),
        verb: "x".to_string(),
    });
    write_yaml(&aliases_path(&eph), &file)?;
    install::journal(
        home,
        &format!(
            "event=x-alias-install name={name} verb=x link={}",
            link.display()
        ),
    );
    let bin_dir = home.join("bin");
    Ok(format!(
        "installed the `tebako x` alias \"{name}\" -> {}\n  user-local: add {} to PATH yourself (e.g. export PATH=\"{}:$PATH\") — tebako installs no PATH entry for it; remove with `tebako x --uninstall-alias {name}`",
        exe.display(),
        bin_dir.display(),
        bin_dir.display()
    ))
}

fn uninstall_alias(home: &Path, name: &str) -> Result<String, TebakoError> {
    valid_alias_name(name)?;
    let eph = ephemeral_root(home);
    let link = alias_link(home, name);
    let link_present = std::fs::symlink_metadata(&link).is_ok();
    let ours = std::env::current_exe()
        .ok()
        .is_some_and(|exe| is_our_link(&link, &exe));
    if link_present && !ours {
        return Err(err(
            EX_USAGE,
            format!(
                "{} is not this tebako's alias link — refusing to remove it",
                link.display()
            ),
        ));
    }
    let mut file = load_aliases(&eph)?;
    let had_record = file.aliases.iter().any(|a| a.name == name);
    file.aliases.retain(|a| a.name != name);
    if !link_present && !had_record {
        return Err(err(
            EX_USAGE,
            format!(
                "no `tebako x` alias named \"{name}\" is installed (see the recorded names in {})",
                aliases_path(&eph).display()
            ),
        ));
    }
    if link_present {
        std::fs::remove_file(&link).map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot remove {}: {e}", link.display()),
            )
        })?;
    }
    write_yaml(&aliases_path(&eph), &file)?;
    install::journal(home, &format!("event=x-alias-uninstall name={name}"));
    Ok(format!(
        "removed the `tebako x` alias \"{name}\" ({})",
        link.display()
    ))
}

#[cfg(unix)]
fn link_binary(exe: &Path, link: &Path) -> Result<(), TebakoError> {
    std::os::unix::fs::symlink(exe, link).map_err(|e| {
        err(
            EX_TEBAKO_IO,
            format!("cannot link {} -> {}: {e}", link.display(), exe.display()),
        )
    })
}

#[cfg(windows)]
fn link_binary(exe: &Path, link: &Path) -> Result<(), TebakoError> {
    std::fs::hard_link(exe, link)
        .or_else(|_| std::fs::copy(exe, link).map(|_| ()))
        .map_err(|e| {
            err(
                EX_TEBAKO_IO,
                format!("cannot link {} -> {}: {e}", link.display(), exe.display()),
            )
        })
}

#[cfg(unix)]
fn is_our_link(link: &Path, exe: &Path) -> bool {
    std::fs::read_link(link)
        .map(|target| target == exe)
        .unwrap_or(false)
}

#[cfg(windows)]
fn is_our_link(link: &Path, exe: &Path) -> bool {
    let same = |a: &Path, b: &Path| {
        std::fs::canonicalize(a)
            .ok()
            .zip(std::fs::canonicalize(b).ok())
            .is_some_and(|(a, b)| a == b)
    };
    same(link, exe)
}

/// The `tebako` binary's argv0 dispatch (spec 16 §3.7): invoked through
/// an alias link the user installed with `tebako x --install-alias
/// <name>`, argv is rewritten to `tebako <verb> …`. Any other argv0 is
/// the ordinary invocation (argv minus the program).
pub fn rewrite_argv0(argv: &[String]) -> Vec<String> {
    let args: Vec<String> = argv.iter().skip(1).cloned().collect();
    let Some(program) = argv.first() else {
        return args;
    };
    let base = Path::new(program)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("tebako");
    let base = base.strip_suffix(".exe").unwrap_or(base);
    if base.is_empty() || base == "tebako" {
        return args;
    }
    let Ok(home) = tpkg::runtime_store::tebako_home(|k| std::env::var(k).ok()) else {
        return args;
    };
    let Ok(file) = load_aliases(&ephemeral_root(&home)) else {
        return args;
    };
    match file.aliases.into_iter().find(|a| a.name == base) {
        Some(record) => {
            let mut out = Vec::with_capacity(args.len() + 1);
            out.push(record.verb);
            out.extend(args);
            out
        }
        None => args,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parse_splits_the_target_from_payload_args() {
        let inv = parse_args(&words(&["metanorma@1.20.0", "doc.adoc", "--verbose"])).unwrap();
        assert_eq!(inv.target.as_deref(), Some("metanorma@1.20.0"));
        assert_eq!(inv.payload_args, words(&["doc.adoc", "--verbose"]));
        assert!(!inv.json);
    }

    #[test]
    fn parse_accepts_json_before_the_target_and_the_double_dash() {
        let inv = parse_args(&words(&["--json", "--", "metanorma", "--json"])).unwrap();
        assert!(inv.json);
        assert_eq!(inv.target.as_deref(), Some("metanorma"));
        assert_eq!(inv.payload_args, words(&["--json"]));
    }

    #[test]
    fn json_after_the_target_is_the_payloads() {
        assert!(!wants_json(&words(&["metanorma", "--json"])));
        assert!(wants_json(&words(&["--json", "metanorma"])));
        assert!(wants_json(&words(&["--list", "--json"])));
    }

    #[test]
    fn unknown_option_and_empty_argv_are_named_usage_errors() {
        let e = parse_args(&words(&["--nope"])).unwrap_err();
        assert_eq!(e.code, 64);
        assert!(
            e.message.contains("unknown x option '--nope'"),
            "{}",
            e.message
        );
        let e = parse_args(&words(&[])).unwrap_err();
        assert_eq!(e.code, 64);
        assert!(e.message.contains("tebako x <name>"), "{}", e.message);
        let e = parse_args(&words(&["--list", "--install-alias", "tbx"])).unwrap_err();
        assert_eq!(e.code, 64);
    }

    #[test]
    fn alias_actions_take_no_target() {
        let inv = parse_args(&words(&["--install-alias", "tbx"])).unwrap();
        assert_eq!(inv.install_alias.as_deref(), Some("tbx"));
        let e = parse_args(&words(&["--install-alias", "tbx", "metanorma"])).unwrap_err();
        assert_eq!(e.code, 64);
        let e = parse_args(&words(&["--install-alias"])).unwrap_err();
        assert_eq!(e.code, 64);
        assert!(
            e.message.contains("--install-alias needs a name"),
            "{}",
            e.message
        );
    }

    #[test]
    fn reserved_alias_names_are_refused() {
        for name in RESERVED_ALIASES {
            let e = valid_alias_name(name).unwrap_err();
            assert_eq!(e.code, 64);
            assert!(e.message.contains(name), "{}", e.message);
        }
        assert!(valid_alias_name("tbx").is_ok());
        assert!(valid_alias_name("a/b").is_err());
    }

    #[test]
    fn ttl_remaining_renders_days_hours_and_expiry() {
        let now = 1_000_000u64;
        assert_eq!(remaining(now + 3 * 86_400, now), "expires in 3d");
        assert_eq!(remaining(now + 5 * 3600, now), "expires in 5h");
        assert_eq!(remaining(now - 10 * 86_400, now), "expired 10d ago");
    }
}
