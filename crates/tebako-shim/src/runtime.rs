//! Runtime resolution (spec 07 §2.2 + spec 05 §5):
//!
//! the entrypoint's `runtime_requirement` → newest COMPATIBLE runtime
//! already cached (no download) → else download the newest compatible →
//! verify → cache. Zero-runtime entrypoints (no `runtime_requirement`)
//! skip this module entirely. The newest compatible to DOWNLOAD is the
//! release index's pick, not only the config pin's (spec 13 §2a): the
//! newest interpreter version satisfying the constraint AND released for
//! this platform — a readable index with nothing satisfiable is the
//! named platform-availability error (never a bare asset 404); an
//! unreadable or availability-keyless index leaves the pin the target.
//!
//! The download path mirrors tebako-bootstrap's semantics — per-entry
//! flock (120 s), tmp + rename install, `sha256`/`origin` trust markers,
//! read-only image, the spec 18 C2 release-card gate (pre-download
//! contract refusal; tebako-resolve::contract owns the reader),
//! spec 05 §2's shard-first index order (the per-package
//! `<stem>.manifest.json` shard, then the manifest.json monolith, then
//! the SHA256SUMS line index — the fallbacks stay forever, invariant 7;
//! the shard's stem probes dual-era, new-era spelling first — tebako#716's
//! era law rule 3),
//! `TEBAKO_RUNTIME_MIRROR` / `TEBAKO_OFFLINE` — reimplemented
//! here rather than linked from the bootstrap crate. The download path
//! serializes per engine on `locks/resolve-<engine>.lock` held across
//! probe + download, re-scanning the cache under it (tebako#1147): a
//! scan that misses by a breath against a concurrent installer's commit
//! serves the committed entry without a network read.
//!
//! Two extensions over the bootstrap's path live here:
//!
//! - **The per-engine download source chain** (spec 05 §2, tebako#567):
//!   config `runtimes: {<engine>: {source:}}` → `TEBAKO_RUNTIME_MIRROR` →
//!   the registered registries' `kind: runtime` entries (the release.ref
//!   derives the base AND the tag) → the product default (ruby only —
//!   a non-ruby engine no channel answers is the named error enumerating
//!   the channels).
//! - **Fetch-time OpenPGP verification** (spec 09 §4,'s G1):
//!   the consumed index form's detached `.asc` verifies BEFORE its
//!   digests are trusted; every artifact whose entry DECLARES
//!   `signature:` (spec 13 §2a) verifies against it. Strict: invalid →
//!   71, untrusted signer / pin mismatch → 72; an unsigned release is
//!   first-class (loud + journaled) except under
//!   `TEBAKO_REQUIRE_SIGNED=1` (71).

use std::path::Path;
use std::sync::Mutex;

use tebako_resolve::plan::{
    execute_plan, resolve_fetch_jobs, CommitReport, FetchItem, FetchPlan, OciClass, ResumeAnchor,
    StagedArtifact, FETCH_JOBS_ENV,
};
use tebako_resolve::{HttpTransport, Reference, ResolveError, Transport};
use tebako_term::set::ProgressSet;
use tpkg::{RuntimeRequirement, RuntimeRequirements};

use crate::config::{self, RuntimePref};
use crate::runtime_bundle;
use crate::versions;
use crate::{
    fail, Ctx, ShimError, EX_TEBAKO_CONTRACT, EX_TEBAKO_IO, EX_TEBAKO_MANIFEST, EX_TEBAKO_SHA,
    EX_TEBAKO_SIGNATURE, EX_TEBAKO_TRUST, EX_TEBAKO_UNAVAILABLE,
};

const DEFAULT_RELEASES_BASE: &str =
    "https://github.com/tamatebako/tebako-runtime-ruby/releases/download";
const LOCK_TIMEOUT_MS: u64 = 120_000;
const LOCK_POLL_MS: u64 = 200;

// The store grammar, the cache scan, and the version machinery moved to
// tpkg (spec 00 §10 — one owner, every consumer flows): the shim's
// resolution/download layers below build on these re-exports.
use tpkg::runtime_store::{
    cached_lazy, entry_asset_names, entry_blksum, entry_bundle, entry_capabilities,
    entry_dll_from_index, entry_filename, entry_matches, entry_meta, entry_per_file_assets,
    entry_signature, entry_startup, newest_compatible_any, release_index_entry, EntryBundle,
    EntrySignature,
};
pub use tpkg::runtime_store::{
    exe_suffix, newest_compatible, platform_string, scan_all_cached, scan_cached, CachedRuntime,
    RuntimeProfile,
};

// ---------------------------------------------------------------------
// resolution
// ---------------------------------------------------------------------

#[derive(Debug, Clone)]
pub enum RuntimeResolution {
    /// The entrypoint declares no `runtime_requirement` (native /
    /// self-contained): zero runtime payloads mounted.
    Zero,
    // Boxed: `CachedRuntime` is 216 bytes on Windows (Wtf8Buf's extra
    // flag word inflates every PathBuf past clippy's
    // large_enum_variant threshold against the data-less `Zero`).
    Ready(Box<CachedRuntime>),
}

pub fn resolve_runtime(
    requirement: Option<&RuntimeRequirements>,
    min_runtime_tebako: Option<&str>,
    allow_download: bool,
    ctx: &Ctx,
) -> Result<RuntimeResolution, ShimError> {
    resolve_runtime_profiled(
        requirement,
        min_runtime_tebako,
        RuntimeProfile::Full,
        allow_download,
        ctx,
    )
}

/// [`resolve_runtime`] on one runtime env-image profile (spec 05 §5,
/// spec 03 §2.11): the payload manifest's `runtime_profile` selects the
/// row. `full` (the unprofiled default) resolves cached full rows and
/// downloads as before; `lean` resolves ONLY a cached lean row — a full
/// row is never substituted for it, and a missing lean row is the named
/// refusal (spec 13 §2a: the factories publish the lean env image as the
/// additive `image_lean` facet beside the full one; the lean fetch lands
/// with the factory work).
pub fn resolve_runtime_profiled(
    requirement: Option<&RuntimeRequirements>,
    min_runtime_tebako: Option<&str>,
    profile: RuntimeProfile,
    allow_download: bool,
    ctx: &Ctx,
) -> Result<RuntimeResolution, ShimError> {
    resolve_runtime_scoped(
        &HttpTransport,
        requirement,
        None,
        min_runtime_tebako,
        profile,
        allow_download,
        ctx,
    )
}

/// The cache-first probe of [`resolve_runtime_scoped`]: the scan, the
/// min_runtime_tebako floor partition (spec 03 §2.9, tebako#666 — cached
/// runtimes below the floor are discarded BEFORE the compatible pick and
/// named in the miss note, never silently preferred), and the newest
/// compatible pick. Runs twice — once before the download decision and
/// again under the per-engine resolve lock (see [`acquire_resolve_lock`]).
/// Returns the eligible entries and the stale note for diagnostics plus
/// the pick.
fn scan_eligible(
    home: &Path,
    reqs: &RuntimeRequirements,
    floor: Option<&str>,
    profile: RuntimeProfile,
) -> (Vec<CachedRuntime>, String, Option<CachedRuntime>) {
    // spec 05 §5: the profile axis is an ELIGIBILITY filter, never a
    // tie-break — a full-pinned payload never resolves a lean row, and a
    // lean-pinned payload never sees the full one.
    let cached: Vec<CachedRuntime> = scan_cached(home, reqs.engine())
        .into_iter()
        .filter(|c| c.profile == profile)
        .collect();
    let (eligible, stale_note) = match floor {
        Some(floor) => {
            let (eligible, stale): (Vec<CachedRuntime>, Vec<CachedRuntime>) = cached
                .into_iter()
                .partition(|c| !tpkg::versions::below_floor(&c.tebako_version, floor));
            let note = if stale.is_empty() {
                String::new()
            } else {
                format!(
                    "; {} cached runtime(s) below the payload's min_runtime_tebako {floor} were skipped ({})",
                    stale.len(),
                    stale
                        .iter()
                        .map(|c| format!("{} (tebako {})", c.lang_version, c.tebako_version))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            (eligible, note)
        }
        None => (cached, String::new()),
    };
    let hit = newest_compatible_any(&eligible, reqs);
    (eligible, stale_note, hit)
}

/// [`resolve_runtime`] with the spec 37 §3 edge scope: `scope` is the
/// DEPENDS edge's optional `registry:` alias — it narrows the
/// download-source chain's registry walk (channel 3) to the one book
/// entry; an unknown alias is the named `UnknownRegistryAlias`. The
/// operator's own channels (the config `source:` pin, the mirror env)
/// are not registry resolution and stay unscoped; a scoped edge never
/// falls to the product default.
///
/// `min_runtime_tebako` is the payload manifest's min-runtime floor
/// (spec 03 §2.9, tebako#666): cached runtimes below it are STALE for
/// this payload — never picked (the download path runs instead) and
/// named in the miss errors; a downloaded runtime below the floor is
/// the named stale-runtime refusal.
///
/// The transport is the fetch seam: production rides [`HttpTransport`],
/// the OCI-lane tests (spec 38 §5.4) answer with a mock distribution
/// endpoint — the same discipline tebako-resolve keeps.
fn resolve_runtime_scoped<T: Transport + Sync>(
    transport: &T,
    requirement: Option<&RuntimeRequirements>,
    scope: Option<&str>,
    min_runtime_tebako: Option<&str>,
    profile: RuntimeProfile,
    allow_download: bool,
    ctx: &Ctx,
) -> Result<RuntimeResolution, ShimError> {
    let Some(reqs) = requirement else {
        return Ok(RuntimeResolution::Zero);
    };
    // The constraints were validated at manifest parse (tpkg::Constraint) —
    // the dispatcher only evaluates them against cached/offered versions.
    // spec 28 §8: a LIST requirement is `any_of` — the newest cache entry
    // matching ANY entry wins (an implementation-narrowed entry matches
    // the runtime's own version line; a language-level entry matches the
    // runtime's `language_version`, falling back to its version on
    // pre-field shards — see tpkg::runtime_store::entry_matches).
    let (_, _, hit) = scan_eligible(&ctx.home, reqs, min_runtime_tebako, profile);
    if let Some(hit) = hit {
        return Ok(RuntimeResolution::Ready(Box::new(hit)));
    }
    // tebako#1147 (packed-metanorma#1341): a scan that misses by a
    // breath races a concurrent installer's commit — the pkg installer's
    // detached seed scanned a breath before the authenticated pass's
    // runtime commit landed, then probed api.github.com anonymously for
    // a runtime that was already cached, and the throttle sleep read as
    // a 60-minute hang. Serialize the download path per engine and
    // RE-SCAN under the lock: the race's loser re-reads the store after
    // the winner's commit and serves the cache hit without a network
    // read. The offline / no-download refusal paths take no lock — a
    // lockless re-scan is read-only; the lock guards the network fetch.
    // The guard lives to the function's end (the drop is the release),
    // covering every refusal below.
    let _resolve_lock = if allow_download && !offline_mode(ctx) {
        Some(acquire_resolve_lock(&ctx.home, reqs.engine())?)
    } else {
        None
    };
    let (cached, stale_note, hit) = scan_eligible(&ctx.home, reqs, min_runtime_tebako, profile);
    if let Some(hit) = hit {
        return Ok(RuntimeResolution::Ready(Box::new(hit)));
    }
    // The abi line (spec 05 §5): a native-extension payload matches only
    // runtimes carrying ITS platform string. A runtime whose release
    // predates the field (abi: None) stays eligible — the compat window,
    // never a match failure of its own. (The validator forbids `abi` on
    // the list form, so at most one entry carries one.)
    let want_abi = reqs.entries().iter().find_map(|r| r.abi.as_deref());
    let abi_note = match want_abi {
        Some(want)
            if cached
                .iter()
                .any(|c| c.abi.as_ref().is_some_and(|have| have != want)) =>
        {
            format!(
                "; the cached abi line(s) ({}) do not match the payload's \"{want}\"",
                cached
                    .iter()
                    .filter_map(|c| c.abi.as_deref())
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
        _ => String::new(),
    };
    let described = reqs.to_string();

    // No compatible cached runtime. The download target: the release
    // index's pick on the configured preference's line (config.yaml
    // `runtimes:`, spec 07 §4 "runtime preferences") — or, with no
    // preference configured, on the product default line
    // (tebako-resolve::DEFAULT_TEBAKO_VERSION).
    let cfg = config::load_config(&ctx.home)?;
    let pref = cfg.runtimes.get(reqs.engine());
    let cached_note = if cached.is_empty() {
        match min_runtime_tebako {
            // Every cached entry fell below the floor — say so; "no
            // cached runtimes" would send the operator chasing the
            // wrong axis (tebako#666).
            Some(floor) => format!(
                "no cached {} runtimes at or above the payload's min_runtime_tebako {floor} for this platform{stale_note}",
                reqs.engine()
            ),
            None => format!("no cached {} runtimes for this platform", reqs.engine()),
        }
    } else {
        format!(
            "cached {} runtimes ({}) do not satisfy \"{}\"{}{}{}",
            reqs.engine(),
            cached
                .iter()
                .map(|c| c.lang_version.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            described,
            if reqs
                .entries()
                .iter()
                .any(|r| r.constraint.as_str().contains("~>"))
            {
                " — a native-extension payload locks to its ABI line; a newer line needs a new payload build"
            } else {
                ""
            },
            abi_note,
            stale_note
        )
    };
    // spec 05 §5: the lean profile is served from the cache ONLY — the
    // lean env image is a DISTINCT runtime row the factories publish
    // beside the full one (spec 13 §2a's additive `image_lean` facet).
    // Absent that row the refusal is NAMED: a lean-pinned payload never
    // falls back to the full env image.
    if profile == RuntimeProfile::Lean {
        return fail(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "no cached {} runtime with a lean env image satisfies \"{}\": {cached_note}\n  the lean profile is a DISTINCT runtime row (runtimes/<engine>-<lv>-<ver>-<triplet>-lean/ — spec 05 §3), never a silent swap of the full env image; the runtime factory publishes it as the additive image_lean facet (spec 13 §2a), and this build resolves a lean row from the cache only — install it, or re-pin the payload to the full profile",
                reqs.engine(),
                described
            ),
        );
    }
    // The download line: the config pin's when one is configured, else
    // the product default (tebako-resolve::DEFAULT_TEBAKO_VERSION — the
    // single owner). A bare `tebako install` never strands on a missing
    // pin: the release index on the default line picks the newest
    // interpreter satisfying the constraint for this platform.
    let (pref_owned, prefless) = match pref {
        Some(p) => {
            let mut p = p.clone();
            if p.tebako.is_empty() {
                // `tebako-shim use --runtime <engine>@<langver>` without
                // `:<tebako>` pins the language version and follows the
                // product default line (config.rs RuntimePref::tebako).
                p.tebako = tebako_resolve::DEFAULT_TEBAKO_VERSION.to_string();
            }
            (p, false)
        }
        None => (
            RuntimePref {
                version: String::new(),
                tebako: tebako_resolve::DEFAULT_TEBAKO_VERSION.to_string(),
                source: None,
            },
            true,
        ),
    };
    let pref = &pref_owned;
    // The pin names the runtime's OWN version line (it names the release
    // asset): satisfied when ANY entry's constraint matches it (spec 28
    // §8 — a payload admitting an implementation carries that
    // implementation's own-line entry alongside any language-level one).
    if !prefless
        && !reqs
            .entries()
            .iter()
            .any(|r| versions::from_validated(&r.constraint).matches(&pref.version))
    {
        return fail(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "runtime preference {}@{} does not satisfy \"{}\": {cached_note}\n  re-pin the preference (`tebako use --runtime {}@<version>`) or rebuild the payload against a newer ABI line",
                reqs.engine(),
                pref.version,
                described,
                reqs.engine()
            ),
        );
    }
    if !allow_download {
        if prefless {
            return fail(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "no compatible runtime for {} \"{}\": {cached_note}\n  and no runtime preference is configured — set `runtimes: {{{}: {{version: …, tebako: …}}}}` in ~/.tebako/config.yaml, or pre-seed the cache",
                    reqs.engine(),
                    described,
                    reqs.engine()
                ),
            );
        }
        return fail(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "no compatible cached runtime for {} \"{}\" (would download {}@{}): {cached_note}",
                reqs.engine(),
                described,
                reqs.engine(),
                pref.version
            ),
        );
    }
    // tebako#666 proposal 2: with the floor in force, the OFFLINE
    // refusal names it — the download path's own bare offline error
    // would hide WHY the compatible cache entries were skipped.
    if !stale_note.is_empty() && offline_mode(ctx) {
        return fail(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "no compatible cached runtime for {} \"{}\" at or above the payload's min_runtime_tebako {}{}\n  and TEBAKO_OFFLINE is set — unset it (or set TEBAKO_RUNTIME_MIRROR to a reachable mirror) to fetch a newer runtime",
                reqs.engine(),
                described,
                min_runtime_tebako.unwrap_or_default(),
                stale_note
            ),
        );
    }
    // The download target is the release index's pick, not only the
    // config pin's: the newest interpreter version that both satisfies
    // the constraint and is released for THIS platform. A readable index
    // with nothing satisfiable fails here with the named
    // platform-availability error; anything unreadable leaves the pin
    // the target (all pin-path behaviors unchanged).
    // The per-engine download source (spec 05 §2's four-channel chain,
    // tebako#567) — computed once per download, threaded through the
    // index probe and the fetch. Every download journals the base and the
    // channel that supplied it.
    let source = runtime_source(reqs, (!prefless).then_some(pref), &cfg, ctx, scope)?;
    // The pick may REDIRECT the source: the registry-first enumeration
    // (spec 05 §2,) names each version's own release (base +
    // tag + signature pin ride the picked row).
    let mut notes = SourceNotes::default();
    let (target, source) = match index_selected_target(reqs, pref, &source, ctx, &mut notes)? {
        Some(pick) => pick,
        None if !prefless => (pref.clone(), source),
        None => {
            // Under TEBAKO_OFFLINE the probe never ran — name the offline
            // rule (the spec 05 cache-or-error shape), never claim the
            // index "did not read" when the read was forbidden.
            let why = if offline_mode(ctx) {
                "and TEBAKO_OFFLINE is set — no source is consulted offline".to_string()
            } else {
                no_source_why(&notes)
            };
            return fail(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "no compatible runtime for {} \"{}\": {cached_note}\n  {why} — set `runtimes: {{{}: {{version: …, tebako: …}}}}` in ~/.tebako/config.yaml, or pre-seed the cache",
                    reqs.engine(),
                    described,
                    reqs.engine()
                ),
            );
        }
    };
    let rt = download_runtime(transport, reqs.engine(), &target, &source, &cfg, ctx)?;
    // The downloaded runtime's abi line must satisfy the payload too —
    // the release index carries it (abi: None is the compat window).
    // The single-entry native shape keeps its exact named error.
    if let [req] = reqs.entries() {
        if let (Some(want), Some(have)) = (&req.abi, &rt.abi) {
            if want != have {
                return fail(
                    EX_TEBAKO_UNAVAILABLE,
                    format!(
                        "downloaded runtime {}@{} carries abi \"{have}\" but the payload requires \"{want}\" — the payload was built against a different platform line; rebuild the payload or pin a matching runtime",
                        reqs.engine(), target.version
                    ),
                );
            }
        }
    }
    // spec 03 §2.9 (tebako#666): the floor gates the download too — the
    // configured/default line may serve a runtime older than what the
    // payload declares (a pinned stale line is the classic case).
    if let Some(floor) = min_runtime_tebako {
        if tpkg::versions::below_floor(&rt.tebako_version, floor) {
            return fail(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "downloaded runtime {}@{} is tebako {} — below the payload's min_runtime_tebako {floor}: the runtime line serving this machine is too old for the payload; pin a newer line (`tebako use --runtime {}@<version>:<tebako-version>`) or re-pin the payload to a version built for older tooling",
                    reqs.engine(),
                    target.version,
                    rt.tebako_version,
                    reqs.engine()
                ),
            );
        }
    }
    // spec 28 §8: SOME entry must match the downloaded shard on the
    // shard's own keys — the index's availability row is advisory; a
    // disagreement (implementation / language_version) is the release
    // lying, named, never a guessed boot.
    if !reqs.entries().iter().any(|r| entry_matches(&rt, r)) {
        return fail(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "downloaded runtime {}@{} matches no entry of the requirement \"{}\" — the release index's availability row disagrees with the shard's own keys; report the release",
                reqs.engine(),
                target.version,
                described
            ),
        );
    }
    Ok(RuntimeResolution::Ready(Box::new(rt)))
}

/// A spawned-runtime dependency edge's dispatch-time pick (spec 30 §4):
/// engine + the optional implementation axis + constraint against the
/// store, the env image REQUIRED (the spawned boot mounts it — a pre-era
/// or partial entry can never serve a spawn). Cache first; on a miss the
/// download rides the primary runtime's machinery (the engine's config
/// preference / the default line), and the edge's own filters re-assert
/// on the downloaded pick — a mismatch is a named error, never a guess.
/// `registry_scope` is the edge's optional `registry:` pin (spec 37 §3):
/// the registry walk narrows to the one book entry the alias names — an
/// unknown alias is the named `UnknownRegistryAlias`.
/// `min_runtime_tebako` is the floor of the manifest owning the edge
/// (spec 03 §2.9, tebako#666): a cache hit below it is a miss (the
/// download path runs), and the offline note names it.
pub fn resolve_runtime_edge(
    engine: &str,
    implementation: Option<&str>,
    constraint: &tpkg::Constraint,
    registry_scope: Option<&str>,
    min_runtime_tebako: Option<&str>,
    allow_download: bool,
    ctx: &Ctx,
) -> Result<CachedRuntime, ShimError> {
    resolve_runtime_edge_profiled(
        engine,
        implementation,
        constraint,
        registry_scope,
        min_runtime_tebako,
        RuntimeProfile::Full,
        allow_download,
        ctx,
    )
}

/// [`resolve_runtime_edge`] on one runtime env-image profile (spec 05
/// §5): the owning manifest's `runtime_profile` rides the spawned edge
/// too, so a full-pinned payload never spawns a lean row and a
/// lean-pinned one never falls back to the full env image.
#[allow(clippy::too_many_arguments)]
pub fn resolve_runtime_edge_profiled(
    engine: &str,
    implementation: Option<&str>,
    constraint: &tpkg::Constraint,
    registry_scope: Option<&str>,
    min_runtime_tebako: Option<&str>,
    profile: RuntimeProfile,
    allow_download: bool,
    ctx: &Ctx,
) -> Result<CachedRuntime, ShimError> {
    resolve_runtime_edge_with_profiled(
        &HttpTransport,
        engine,
        implementation,
        constraint,
        registry_scope,
        min_runtime_tebako,
        profile,
        allow_download,
        ctx,
    )
}

/// [`resolve_runtime_edge`] with the fetch seam explicit (production
/// rides [`HttpTransport`]; the OCI-lane tests answer with a mock
/// distribution endpoint). Public for the integration-level composition
/// e2e (tests/dispatch.rs's cross-registry arm) — the same seam law as
/// [`crate::regcache::registry_for_with`].
#[allow(clippy::too_many_arguments)]
pub fn resolve_runtime_edge_with<T: Transport + Sync>(
    transport: &T,
    engine: &str,
    implementation: Option<&str>,
    constraint: &tpkg::Constraint,
    registry_scope: Option<&str>,
    min_runtime_tebako: Option<&str>,
    allow_download: bool,
    ctx: &Ctx,
) -> Result<CachedRuntime, ShimError> {
    resolve_runtime_edge_with_profiled(
        transport,
        engine,
        implementation,
        constraint,
        registry_scope,
        min_runtime_tebako,
        RuntimeProfile::Full,
        allow_download,
        ctx,
    )
}

/// [`resolve_runtime_edge_with`] with the env-image profile explicit
/// (spec 05 §5) — the fetch seam for the profile-scoped edge pick.
#[allow(clippy::too_many_arguments)]
pub fn resolve_runtime_edge_with_profiled<T: Transport + Sync>(
    transport: &T,
    engine: &str,
    implementation: Option<&str>,
    constraint: &tpkg::Constraint,
    registry_scope: Option<&str>,
    min_runtime_tebako: Option<&str>,
    profile: RuntimeProfile,
    allow_download: bool,
    ctx: &Ctx,
) -> Result<CachedRuntime, ShimError> {
    let evaluable = versions::from_validated(constraint);
    if let Some(hit) = tpkg::runtime_store::resolve_spawned_profiled(
        &ctx.home,
        engine,
        implementation,
        &evaluable,
        profile,
    ) {
        let stale = min_runtime_tebako
            .is_some_and(|floor| tpkg::versions::below_floor(&hit.tebako_version, floor));
        if !stale {
            return Ok(hit);
        }
    }
    if !allow_download {
        // Name WHY the version-matching cache entries are ineligible —
        // "do not satisfy the constraint" would send the operator chasing
        // the wrong axis (tebako's named-error law).
        let version_ok: Vec<CachedRuntime> = scan_cached(&ctx.home, engine)
            .into_iter()
            .filter(|c| evaluable.matches(&c.lang_version))
            .collect();
        if !version_ok.is_empty() {
            let reasons = version_ok
                .iter()
                .map(|c| {
                    let mut why = Vec::new();
                    if !c.has_env_image() {
                        why.push("no verified env image".to_string());
                    }
                    if !tpkg::runtime_store::implementation_matches(c, implementation) {
                        why.push("implementation mismatch".to_string());
                    }
                    if let Some(floor) = min_runtime_tebako {
                        if tpkg::versions::below_floor(&c.tebako_version, floor) {
                            why.push(format!("below the payload's min_runtime_tebako {floor}"));
                        }
                    }
                    format!(
                        "{} (tebako {}): {}",
                        c.lang_version,
                        c.tebako_version,
                        why.join(", ")
                    )
                })
                .collect::<Vec<_>>()
                .join("; ");
            return fail(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "no cached {engine} runtime can serve the spawned edge \"{}\": version-matching entries are ineligible — {reasons}\n  install a satisfying runtime, or loosen the edge",
                    evaluable.source()
                ),
            );
        }
    }
    let req = RuntimeRequirement {
        engine: engine.to_string(),
        constraint: constraint.clone(),
        implementation: implementation.map(str::to_string),
        abi: None,
    };
    let RuntimeResolution::Ready(rt) = resolve_runtime_scoped(
        transport,
        Some(&RuntimeRequirements::one(req)),
        registry_scope,
        min_runtime_tebako,
        profile,
        allow_download,
        ctx,
    )?
    else {
        unreachable!("a requirement was passed — never Zero");
    };
    if !rt.has_env_image() {
        return fail(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "the resolved {engine} runtime {} (tebako {}) carries no verified env image — a spawned runtime needs the image pair; re-install it with `tebako install`",
                rt.lang_version, rt.tebako_version
            ),
        );
    }
    if let (Some(want), Some(have)) = (implementation, rt.implementation.as_deref()) {
        if have != want {
            return fail(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "the resolved {engine} runtime {} (tebako {}) is implementation \"{have}\" but the payload requires \"{want}\" — pin a {want} runtime or rebuild the payload",
                    rt.lang_version, rt.tebako_version
                ),
            );
        }
    }
    Ok(*rt)
}

/// spec 33 §4: the on_runtime composition's OWNER pick — the depending
/// runtime's shard-mirrored edge (spec 33 §1) resolved through the
/// spawned-edge machinery (a primary-class resolution: cache-first; a
/// miss rides the primary download machinery; the implementation axis
/// re-asserts), then TWO fail-closed gates of the exit-75 class: the
/// owner's launcher line must implement spec 33's entry rule (tebako
/// 2.5.0 or later) and its declared contract must satisfy the depending
/// runtime's owner_contract — never a guessed-around boot.
pub fn resolve_owner(
    mirror: &tpkg::runtime_store::OnRuntimeMirror,
    allow_download: bool,
    ctx: &Ctx,
) -> Result<CachedRuntime, ShimError> {
    let owner = resolve_runtime_edge(
        &mirror.engine,
        mirror.implementation.as_deref(),
        &mirror.constraint,
        None,
        // spec 33's owner gate below is the composition's own version
        // discipline; no payload-manifest floor applies here.
        None,
        allow_download,
        ctx,
    )?;
    let exe_name = owner
        .exe
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // spec 33 §4's first fail-closed gate: the owner must sit on a
    // launcher line implementing spec 33's entry rule (tebako >= 2.5.0)
    // — an older line mis-joins the entry onto the depending runtime's
    // env image. The shard index entry's own tebako_version meta wins
    // when the release declares it; otherwise the shard's recorded
    // tebako version IS the line.
    let line = tpkg::runtime_store::entry_meta(&owner.dir, &exe_name, "tebako_version")
        .unwrap_or_else(|| owner.tebako_version.clone());
    if versions::compare(&line, "2.5.0") == std::cmp::Ordering::Less {
        return fail(
            EX_TEBAKO_CONTRACT,
            format!(
                "the resolved {} runtime {} (tebako {}) cannot own this composition: launcher line {line} predates tebako 2.5.0, the first line implementing the runtime-composition entry rule — the composition would mis-join the entry onto the depending runtime's env image\n  install a {} runtime on tebako >= 2.5.0",
                mirror.engine, owner.lang_version, owner.tebako_version, mirror.engine
            ),
        );
    }
    let declared = tpkg::runtime_store::entry_contract_version(&owner.dir, &exe_name);
    let want = mirror.owner_contract();
    let satisfied = declared
        .as_deref()
        .is_some_and(|v| versions::from_validated(&want).matches(v));
    if satisfied {
        return Ok(owner);
    }
    fail(
        EX_TEBAKO_CONTRACT,
        format!(
            "the resolved {} runtime {} (tebako {}) cannot own this composition: it declares {} but the depending runtime requires owner_contract \"{}\"\n  install a {} runtime whose release declares a satisfying contract_version",
            mirror.engine,
            owner.lang_version,
            owner.tebako_version,
            match &declared {
                Some(v) => format!("contract_version {v}"),
                None => "no contract_version (a pre-era release)".to_string(),
            },
            want.as_str(),
            mirror.engine,
        ),
    )
}

/// One availability row of the release index (spec 13 §2a — the locked
/// entry shape declares `{engine}_version` + `platform` +
/// `tebako_version`; spec 28 §8 adds the optional `language_version` /
/// `implementation` keys — absent on indices that predate them, the
/// compat window).
struct ReleasedEntry {
    lang_version: String,
    tebako_version: Option<String>,
    language_version: Option<String>,
    implementation: Option<String>,
}

/// The release index's availability facet for `platform` (spec 13 §2a):
/// every entry released for this platform. `None` when NO entry declares
/// the availability keys at all — an index that predates them is
/// uninformative (the config pin stays the target), never an
/// availability verdict.
fn released_versions(text: &str, engine: &str, platform: &str) -> Option<Vec<ReleasedEntry>> {
    let parsed = tebako_json::parse(text).ok()?;
    let tebako_json::Value::Array(entries) = &parsed else {
        return None;
    };
    let lang_key = format!("{engine}_version");
    let mut keyed = false;
    let mut released = Vec::new();
    for entry in entries {
        let (Some(lang_version), Some(entry_platform)) = (
            entry.find(&lang_key).and_then(|v| v.as_string()),
            entry.find("platform").and_then(|v| v.as_string()),
        ) else {
            continue;
        };
        keyed = true;
        if entry_platform == platform {
            released.push(ReleasedEntry {
                lang_version,
                tebako_version: entry.find("tebako_version").and_then(|v| v.as_string()),
                language_version: entry.find("language_version").and_then(|v| v.as_string()),
                implementation: entry.find("implementation").and_then(|v| v.as_string()),
            });
        }
    }
    keyed.then_some(released)
}

/// The per-source read outcomes behind a "no readable source" refusal
/// (tebako#281): the factory-registry walk and the release-index probe
/// fail independently, and the refusal enumerates each one's own reason
/// (throttled-with-retry-after, not-found, unreachable) — never a bare
/// "did not read".
#[derive(Default)]
struct SourceNotes {
    /// The factory-registry walk's failure, when it failed to read.
    registry: Option<String>,
    /// The default-line release-index probe's failure.
    index: Option<String>,
}

/// The download-target selection on a cache miss (spec 05 §2's order,
///): the factory's in-repo L3 registry first (range
/// enumeration flows through it, never through a release monolith —
/// post-2026-09-12 release lines ship no monolith at all), then the
/// immutable pre-85 fallback: the release index of the pin's tebako line
/// (`v{pref.tebako}/manifest.json`). Both pick the newest interpreter
/// version that satisfies the requirement and is released for this
/// platform; a registry pick redirects the source to the picked row's
/// own release (base + tag + signature pin ride the row, spec 05 §2).
/// spec 28 §8: a row matches when ANY entry of the `any_of` list matches
/// it — the monolith facet applies the row's `implementation` /
/// `language_version` keys; the registry facet's `runtime_entries` call
/// already filtered the implementation axis, so its row versions match
/// directly. Three outcomes:
///
/// - `Ok(None)` — neither facet was informative (unreadable registry AND
///   an unreadable or availability-keyless index; always in offline
///   mode, which never fetches): the config pin stays the target and
///   every pin-path behavior is unchanged;
/// - `Ok(Some((target, source)))` — the pick (the registry row's own
///   release, or the monolith's pick with the entry's own
///   `tebako_version` when declared, else the pin's line);
/// - `Err` — a facet read fine and NOTHING it releases for this platform
///   satisfies the constraint: the named platform-availability error
///   naming the platform, the constraint, and what IS released (the
///   registry's list carries `(withdrawn)` marks) — or the selected
///   registry row is withdrawn: the named WithdrawnPayload refusal
///   (spec 04 §2, never a silent skip).
fn index_selected_target(
    reqs: &RuntimeRequirements,
    pref: &RuntimePref,
    source: &RuntimeSource,
    ctx: &Ctx,
    notes: &mut SourceNotes,
) -> Result<Option<(RuntimePref, RuntimeSource)>, ShimError> {
    if offline_mode(ctx) {
        return Ok(None);
    }
    if let Some(pick) = registry_selected_target_noted(reqs, source, ctx, notes)? {
        return Ok(Some(pick));
    }
    if source.oci.is_some() {
        // spec 38 §5.4: an OCI source's target refinement IS the
        // registry walk above — the bundle manifest's shard annotation
        // is the only index form over OCI; there is no release-index
        // HTTP probe to run.
        return Ok(None);
    }
    let platform = platform_string();
    let base = skip_file_scheme(&source.base).to_string();
    let local = base_is_local(&source.base);
    // The release-tag candidates: the channel-3 registry pin verbatim
    // (its release.ref names the serving shard — the openjdk v2.5.1
    // shape), else the era-ordered shard-tag probes (tebako-runtime-ruby
    // #464: v<ver>-ruby<line>-<platform> -> v<ver>-ruby<line> -> v<ver>).
    let dir_urls = release_dir_urls(
        &base,
        source.tag.as_deref(),
        source.asset_infix,
        reqs.engine(),
        &pref.tebako,
        &pref.version,
    );
    let probe = ctx
        .home
        .join("tmp")
        .join(format!("index-probe.{}", std::process::id()));
    if std::fs::create_dir_all(&probe).is_err() {
        // Uninformative, not fatal: the download path re-creates the
        // store dirs under the install lock and names the IO failure.
        return Ok(None);
    }
    let mut text = None;
    let mut reasons: Vec<String> = Vec::new();
    for dir_url in &dir_urls {
        match fetch_manifest_text(dir_url, local, &probe) {
            Ok(t) => {
                text = Some(t);
                break;
            }
            Err(reason) => reasons.push(reason),
        }
    }
    let _ = std::fs::remove_dir_all(&probe);
    if text.is_none() {
        notes.index = Some(reasons.join("; "));
    }
    let Some(text) = text else {
        // A registry-pinned tag (channel 3) has no fallback line: the
        // registry named THIS release — an unreadable index there is the
        // named error, never a silent drop to the preference's line.
        if let Some(tag) = &source.tag {
            return fail(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "the registry-derived {} runtime release {} carries no readable release index at {}/{}/manifest.json\n  the registry named this release for \"{}\" — fix the registry entry or pin `runtimes: {{{}: {{source: …}}}}` to override it",
                    reqs.engine(),
                    tag,
                    source.base,
                    tag,
                    reqs,
                    reqs.engine()
                ),
            );
        }
        return Ok(None);
    };
    let Some(released) = released_versions(&text, reqs.engine(), platform) else {
        return Ok(None);
    };
    let row_matches = |e: &ReleasedEntry| {
        reqs.entries().iter().any(|r| {
            let impl_ok = match &r.implementation {
                None => true,
                Some(want) => e.implementation.as_deref().is_none_or(|have| have == want),
            };
            if !impl_ok {
                return false;
            }
            let line = if r.implementation.is_some() {
                &e.lang_version
            } else {
                e.language_version.as_ref().unwrap_or(&e.lang_version)
            };
            versions::from_validated(&r.constraint).matches(line)
        })
    };
    if let Some(pick) = released.iter().filter(|e| row_matches(e)).max_by(|a, b| {
        versions::compare(&a.lang_version, &b.lang_version).then_with(|| {
            versions::compare(
                a.tebako_version.as_deref().unwrap_or(""),
                b.tebako_version.as_deref().unwrap_or(""),
            )
        })
    }) {
        return Ok(Some((
            RuntimePref {
                version: pick.lang_version.clone(),
                tebako: pick
                    .tebako_version
                    .clone()
                    .unwrap_or_else(|| pref.tebako.clone()),
                source: None,
            },
            source.clone(),
        )));
    }
    let mut known: Vec<&str> = released.iter().map(|e| e.lang_version.as_str()).collect();
    known.sort_by(|a, b| versions::compare(a, b));
    known.dedup();
    let known = if known.is_empty() {
        "nothing".to_string()
    } else {
        known.join(", ")
    };
    fail(
        EX_TEBAKO_UNAVAILABLE,
        format!(
            "no released {} runtime for {platform} satisfies \"{reqs}\"\n  released for {platform}: {known}\n  this payload needs a newer {} than this platform provides yet",
            reqs.engine(),
            reqs.engine()
        ),
    )
}

/// The none-read refusal's per-source enumeration (tebako#281): each
/// channel names its own failure — a throttled read carries the ambient
/// token hint (TEBAKO_GITHUB_TOKEN / GITHUB_TOKEN / GH_TOKEN raise the
/// api.github.com budget), a read that answered carries its reason, a
/// read that answered cleanly but held nothing says so.
fn no_source_why(notes: &SourceNotes) -> String {
    let mut why = "and no runtime preference is configured;".to_string();
    match &notes.registry {
        Some(reason) => {
            why.push_str(&format!("\n  - factory registry: {reason}"));
            if reason.contains("throttled") {
                why.push_str(
                    " (an ambient TEBAKO_GITHUB_TOKEN or GITHUB_TOKEN / GH_TOKEN raises the api.github.com budget)",
                );
            }
        }
        None => why.push_str("\n  - factory registry: read, but no runtime rows match this engine"),
    }
    match &notes.index {
        Some(reason) => why.push_str(&format!("\n  - default-line release index: {reason}")),
        None => why.push_str("\n  - default-line release index: read, but no satisfiable row"),
    }
    why
}

/// `https://github.com/<owner>/<repo>/releases/download` →
/// `(owner, repo)` — the base shape a factory registry ref derives from
/// (spec 05 §2: the in-repo L3 registry of the SAME project the download
/// base names). Any other base shape cannot name a registry: None.
fn github_owner_repo(base: &str) -> Option<(String, String)> {
    let rest = base.strip_prefix("https://github.com/")?;
    let rest = rest.strip_suffix("/releases/download")?;
    let (owner, repo) = rest.split_once('/')?;
    if owner.is_empty() || repo.is_empty() || repo.contains('/') {
        return None;
    }
    Some((owner.to_string(), repo.to_string()))
}

/// The asset-URL directory a source composes (spec 37 §8): every release
/// artifact — index cards, sidecars, the runtime facets — lives below
/// `{base}/{tag}{asset_infix}`. The infix is the locator's (never munged
/// into base or tag): "" for the GitHub shape, "/downloads" for GitLab.
fn release_dir_url(base: &str, tag: &str, asset_infix: &str) -> String {
    format!("{base}/{tag}{asset_infix}")
}

/// The release-directory candidates for a non-registry source (spec 36
/// §6 + tebako-runtime-ruby#464): a multi-line runtime factory shards
/// per (line x platform) because the dual-signature asset set (`.asc` +
/// `.pqc.asc`) crosses GitHub's 1000-asset release cap (v0.17.25 lives
/// only under `v0.17.25-ruby4.0-<platform>`). Same era-ordered candidate
/// list the CLI (`resolve.rs::release_urls`) and the bootstrap
/// (`release_bases`) already probe: shard tag → line tag → monolithic
/// for the sharded era, monolithic first pre-0.17. A registry-pinned
/// tag (channel 3) stays ONE pinned directory.
fn release_dir_urls(
    base: &str,
    source_tag: Option<&str>,
    asset_infix: &str,
    engine: &str,
    tebako_version: &str,
    lang_version: &str,
) -> Vec<String> {
    if let Some(tag) = source_tag {
        return vec![release_dir_url(base, tag, asset_infix)];
    }
    let ver = tebako_version.strip_prefix('v').unwrap_or(tebako_version);
    let line = version_line(lang_version);
    let line_tag = format!("v{ver}-{engine}{line}");
    let monolithic = format!("v{ver}");
    if tpkg::versions::sharded_release_era(ver) {
        let shard_tag = tpkg::shard_tag_append(&line_tag, tpkg::Platform::host());
        vec![
            release_dir_url(base, &shard_tag, asset_infix),
            release_dir_url(base, &line_tag, asset_infix),
            release_dir_url(base, &monolithic, asset_infix),
        ]
    } else {
        vec![
            release_dir_url(base, &monolithic, asset_infix),
            release_dir_url(base, &line_tag, asset_infix),
        ]
    }
}

/// The distribution line of a version (`4.0.10` -> `4.0`): the `<line>`
/// segment of the spec 36 §6 shard tag.
fn version_line(version: &str) -> &str {
    let mut parts = version.splitn(3, '.');
    let major = parts.next().unwrap_or(version);
    match parts.next() {
        Some(minor) => &version[..major.len() + 1 + minor.len()],
        None => major,
    }
}

/// Derive a registry row's download coordinates from its `release.ref`
/// (spec 37 §8) — the ONE call both runtime-registry sites make; the
/// per-service shapes are tebako-resolve's locator's (github.com, GHE,
/// GitLab SaaS/self-hosted — the spec 37 §4 federation grammar's service
/// classes). A ref class with no release-asset semantics (`tfs+git:`,
/// `tfs+https:`, `file:`, Bitbucket) is journaled and skipped, never
/// guessed — the skip text predates §8 and is unchanged. `event` is the
/// caller's journal event name (the two sites' differ).
fn row_download_locator(
    home: &Path,
    event: &str,
    engine: &str,
    reg_ref: &str,
    entry: &str,
    version: &str,
    ref_str: &str,
) -> Option<tebako_resolve::ReleaseDownloadLocator> {
    match tebako_resolve::Reference::parse(ref_str) {
        Ok(reference) => match tebako_resolve::release_download_locator(&reference) {
            Some(locator) => Some(locator),
            None => {
                journal(
                    home,
                    &format!(
                        "event={event} engine={engine} registry={reg_ref} entry={entry} version={version} reason=release-ref-class-{}-not-a-download-base",
                        match &reference {
                            tebako_resolve::Reference::Service { service, .. } => service.name(),
                            tebako_resolve::Reference::Git { .. } => "git",
                            tebako_resolve::Reference::Https { .. } => "https",
                            tebako_resolve::Reference::File { .. } => "file",
                            tebako_resolve::Reference::Oci { .. } => "oci",
                        }
                    ),
                );
                None
            }
        },
        Err(e) => {
            journal(
                home,
                &format!(
                    "event={event} engine={engine} registry={reg_ref} entry={entry} version={version} reason=bad-release-ref error={e}"
                ),
            );
            None
        }
    }
}

/// A picked runtime row's resolved fetch coordinates: the git-host
/// release shape or the spec 38 §5.4 OCI bundle coordinates.
#[derive(Debug, Clone)]
enum RowLocator {
    Release {
        base: String,
        tag: String,
        asset_infix: &'static str,
    },
    Oci(OciRuntimeSource),
}

/// The registry-row fallback's read of the tebako line off the serving
/// tag (the factory convention `v<tebako>` — the artifact stem is the
/// primary witness): a spec 13 §4a serial tag (`v<tebako>-<N>`,
/// tebako#1248) reduces to its LINE, so the serial never enters the
/// pick's line and the store id stays line-keyed; an off-grammar tag
/// passes through verbatim, byte-identical with the pre-grammar read.
/// `None` for a locator with no tag to read (a selector-less OCI ref).
fn row_tag_line(locator: &RowLocator) -> Option<String> {
    match locator {
        RowLocator::Release { tag, .. } => Some(tpkg::versions::release_tag_line(tag).to_string()),
        RowLocator::Oci(oci) => oci
            .tag
            .as_deref()
            .map(|t| tpkg::versions::release_tag_line(t).to_string()),
    }
}

impl From<tebako_resolve::ReleaseDownloadLocator> for RowLocator {
    fn from(locator: tebako_resolve::ReleaseDownloadLocator) -> RowLocator {
        match locator {
            tebako_resolve::ReleaseDownloadLocator::Release {
                base,
                tag,
                asset_infix,
            } => RowLocator::Release {
                base,
                tag,
                asset_infix,
            },
            tebako_resolve::ReleaseDownloadLocator::Oci {
                host,
                repo,
                tag,
                digest,
                sha256,
            } => RowLocator::Oci(OciRuntimeSource {
                host,
                repo,
                tag,
                digest,
                sha256,
            }),
        }
    }
}

/// The picked row's RuntimeSource: the locator's own coordinates, the
/// channel-3 bookkeeping, the row's signature pin, and the book entry's
/// require_signed policy. On the OCI arm `base` is the locator's
/// display spelling (journal/error text only — the fetch rides `oci`).
fn picked_row_source(
    locator: RowLocator,
    channel: &'static str,
    booked: Option<RegistryBooked>,
    signer_pin: Option<String>,
    require_signed: Option<String>,
    artifact_stem: Option<String>,
) -> RuntimeSource {
    match locator {
        RowLocator::Release {
            base,
            tag,
            asset_infix,
        } => RuntimeSource {
            base,
            // spec 36 §6: the registry's version-level ref names any one
            // published shard of the version (`…-<platform>`) — the
            // host's own platform segment substitutes. A tag outside the
            // shard vocabulary (opaque, line-level, monolithic) rides
            // verbatim.
            tag: Some(tpkg::shard_tag_substitute(&tag, tpkg::Platform::host()).unwrap_or(tag)),
            asset_infix,
            channel,
            signer_pin,
            require_signed,
            registry: booked,
            oci: None,
            artifact_stem,
        },
        RowLocator::Oci(oci) => RuntimeSource {
            base: format!("tfs+oci://{}/{}", oci.host, oci.repo),
            tag: None,
            asset_infix: "",
            channel,
            signer_pin,
            require_signed,
            registry: booked,
            oci: Some(oci),
            artifact_stem,
        },
    }
}

/// spec 38 §11's runtime-row arm: under a `channel: oci` book entry the
/// row's per-triplet `oci:` mirror field is THE locator — resolved
/// fail-closed exactly like the payload lane (a universal row, a
/// host-covered row lacking the mirror, or an unparsable one is a named
/// error naming the registry and the row; never a fallback to the
/// primary `release.ref`). `Ok(None)` = the row is not published for
/// the host triplet (the caller skips it; the availability error's
/// listing names it downstream).
fn row_oci_mirror_locator(
    reg_ref: &str,
    entry_name: &str,
    version: &tebako_resolve::RegistryVersion,
    default_variant: Option<&str>,
    host: tpkg::Platform,
) -> Result<Option<OciRuntimeSource>, ShimError> {
    let view = version.resolve_variant(default_variant).map_err(|e| {
        ShimError::new(
            EX_TEBAKO_MANIFEST,
            format!(
                "registry {reg_ref}'s row for {entry_name} {}: {e}",
                version.version
            ),
        )
    })?;
    let Some(selection) = view.select(host) else {
        return Ok(None);
    };
    let row = &version.version;
    match selection {
        tebako_resolve::PlatformSelection::Universal => fail(
            EX_TEBAKO_MANIFEST,
            format!(
                "registry {reg_ref} declares channel: oci but its row for {entry_name} {row} is universal — the `oci:` mirror exists per-triplet only (spec 38 §7); the channel declaration cannot resolve this row"
            ),
        ),
        tebako_resolve::PlatformSelection::Selected { oci, .. } => {
            let Some(locator) = oci else {
                return fail(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "registry {reg_ref} declares channel: oci but its row for {entry_name} {row} [{host}] carries no `oci:` locator (spec 38 §11) — publish the row's mirror field or drop the channel declaration; never a silent fallback to release.ref"
                    ),
                );
            };
            match tebako_resolve::Reference::parse(locator) {
                Ok(tebako_resolve::Reference::Oci {
                    host,
                    repo,
                    tag,
                    digest,
                    sha256,
                }) => Ok(Some(OciRuntimeSource {
                    host,
                    repo,
                    tag,
                    digest,
                    sha256,
                })),
                Ok(_) => fail(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "registry {reg_ref}'s row for {entry_name} {row} carries an `oci:` locator that is not a tfs+oci: reference"
                    ),
                ),
                Err(e) => fail(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "registry {reg_ref}'s row for {entry_name} {row} carries an `oci:` locator that does not parse: {e}"
                    ),
                ),
            }
        }
    }
}

/// The spec 37 §2.2 policy refusal for the runtime chain (§8): the row
/// that would supply the runtime is unsigned (no `signature:` block) but
/// the resolving book entry carries `require_signed: true` — the named
/// `UnsignedRegistryPayload` (exit 70), never a download.
fn unsigned_registry_runtime(engine: &str, name: &str, version: &str, registry: &str) -> ShimError {
    ShimError::new(
        EX_TEBAKO_SHA,
        format!(
            "the {engine} runtime {name} {version} is unsigned but registry '{registry}' requires signed rows (UnsignedRegistryPayload) — refusing to download; nothing was cached"
        ),
    )
}

/// A registry row's declared artifact reduced to the witnessed stem
/// `tebako-runtime-<tebako>-<lang>-<platform>`: strip the era suffix —
/// `.tfs` (the image-era payload spelling) or `.tar.gz` (the bundle-era
/// spelling, spec 36 §5: bundle rows name the bundle). Every other
/// suffix (or none — the per-file-era bare exe spelling) passes through.
fn registry_artifact_stem(artifact: &str) -> &str {
    artifact
        .strip_suffix(".tar.gz")
        .or_else(|| artifact.strip_suffix(".tfs"))
        .unwrap_or(artifact)
}

/// The row's tebako line from its declared artifact's stem (spec 05 §2
/// SSOT — the factory's asset spelling is flowed, never re-derived
/// elsewhere): strip the `tebako-runtime-` prefix, the era suffix, and
/// the language/platform tail; what remains is the line. The tail is
/// dual-era (tebako#716's era law): the new-era
/// `-<lang-segment>-<lang>-<release-asset-platform>` strip is tried
/// first, then the immutable old-era `-<lang>-<release-asset-platform>`
/// (the ≤ v0.16.32 lines keep the segment-less spelling forever). The
/// new-era segment is the runtime's DISTRIBUTION IDENTITY — the row's
/// `implementation` when the factory ships flavors (openjdk's
/// temurin/graalvm), else the engine; the caller computes it per row.
/// The stripped line is accepted only when non-empty AND dash-free — the
/// pollution guard: a tebako line never carries '-', so a wrong-identity
/// new-era stem the old-era strip would reduce to garbage
/// (`0.16.33-ruby`) is no line at all. `None` when the artifact does
/// not carry the spelling (the caller falls back to the release tag).
fn tebako_line_from_artifact(
    artifact: &str,
    lang_seg: &str,
    lang_version: &str,
    host: tpkg::Platform,
) -> Option<String> {
    let stem = registry_artifact_stem(artifact);
    let rest = stem.strip_prefix("tebako-runtime-")?;
    let platform = host.release_asset_name();
    let new_era = format!("-{lang_seg}-{lang_version}-{platform}");
    let old_era = format!("-{lang_version}-{platform}");
    let line = rest
        .strip_suffix(&new_era)
        .or_else(|| rest.strip_suffix(&old_era))?;
    (!line.is_empty() && !line.contains('-')).then(|| line.to_string())
}

/// A composite line-id row's split into (lang_version, tebako line),
/// cross-validated against the row's declared artifact. Factory
/// registries key runtime rows EITHER by the bare language version
/// (openjdk: `21.0.12`) OR by the composite line id `<lang>-<tebako>`
/// (ruby: `4.0.6-0.16.23` — the same interpreter version ships on
/// several tebako lines, and registry versions are unique per payload,
/// so the line id is the only collision-free key). The artifact stem is
/// the SSOT witness (spec 05 §2): the row parses as a composite exactly
/// when ONE dash-split of the row version spells the stem — EITHER the
/// old-era `tebako-runtime-<tebako>-<lang>-<platform>` OR the new-era
/// `tebako-runtime-<tebako>-<lang-segment>-<lang>-<platform>`
/// (tebako#716's dual-era grammar — both eras witness identically; the
/// segment is the row's distribution identity, `lang_seg`). Zero
/// matching splits (a bare-version row) or several (a genuinely
/// ambiguous id, counted across the union of both spellings) are both
/// `None`, and the caller keeps the bare-row behavior.
fn split_line_id(
    artifact: &str,
    row_version: &str,
    lang_seg: &str,
    host: tpkg::Platform,
) -> Option<(String, String)> {
    let stem = registry_artifact_stem(artifact);
    let platform = host.release_asset_name();
    let mut found = None;
    for (i, _) in row_version.match_indices('-') {
        let (lang, tebako) = (&row_version[..i], &row_version[i + 1..]);
        if lang.is_empty() || tebako.is_empty() {
            continue;
        }
        if stem == format!("tebako-runtime-{tebako}-{lang_seg}-{lang}-{platform}")
            || stem == format!("tebako-runtime-{tebako}-{lang}-{platform}")
        {
            if found.is_some() {
                return None;
            }
            found = Some((lang.to_string(), tebako.to_string()));
        }
    }
    found
}

/// spec 05 §2's registry facet of the download-target selection
///: derive the factory's in-repo L3 registry
/// (`tfs:github:<owner>/<repo>`) from the download base — every channel,
/// uniform — and enumerate its `kind: runtime` entries for the engine.
/// An unreadable registry is journaled and uninformative (`Ok(None)` —
/// the monolith probe decides, invariant 7's fallback); a registry with
/// no runtime entries for the engine is uninformative the same way. A
/// READABLE, informative registry is authoritative: host-covered rows
/// (`platforms:` selects this host) matching any constraint entry
/// compete newest-first on (version, tebako line); a selected withdrawn
/// row is the named WithdrawnPayload refusal; nothing satisfying is the
/// named platform-availability error listing the host-covered rows with
/// their `(withdrawn)` marks.
/// The test-facing shape: production rides the noted variant (the refusal
/// enumerates each source's own reason, tebako#281); the pick tests assert
/// the pick itself.
#[cfg(test)]
fn registry_selected_target(
    reqs: &RuntimeRequirements,
    source: &RuntimeSource,
    ctx: &Ctx,
) -> Result<Option<(RuntimePref, RuntimeSource)>, ShimError> {
    registry_selected_target_noted(reqs, source, ctx, &mut SourceNotes::default())
}

fn registry_selected_target_noted(
    reqs: &RuntimeRequirements,
    source: &RuntimeSource,
    ctx: &Ctx,
    notes: &mut SourceNotes,
) -> Result<Option<(RuntimePref, RuntimeSource)>, ShimError> {
    // The registry the row refinement walks: the in-repo L3 of the
    // project the download base names (spec 05 §2) when the base names
    // one; an OCI-served row names no download base — the supplying
    // book entry's own reference (channel 3's bookkeeping) names the
    // registry its rows came from.
    let reg_ref = match github_owner_repo(&source.base) {
        Some((owner, repo)) => format!("tfs:github:{owner}/{repo}"),
        None => match &source.registry {
            Some(booked) => booked.reg_ref.clone(),
            None => return Ok(None),
        },
    };
    let engine = reqs.engine();
    let registry = match crate::regcache::registry_for(&ctx.home, &reg_ref, ctx) {
        Ok(r) => r,
        Err(e) => {
            journal(
                &ctx.home,
                &format!(
                    "event=runtime-index-registry-error engine={engine} registry={reg_ref} error={e:?}"
                ),
            );
            // tebako#281: the refusal downstream enumerates this reason —
            // the journal alone never reached the user.
            notes.registry = Some(format!("registry {reg_ref}: {}", e.message));
            return Ok(None);
        }
    };
    // registry MINOR 13: a signed registry's status declarations verify
    // against the head key the book pins — fail closed.
    crate::registry_status::verify_registry_status_signatures(
        &registry,
        source
            .registry
            .as_ref()
            .and_then(|b| b.signing_fingerprint.as_deref()),
    )
    .map_err(crate::registry_status::map_registry_error)?;
    let allow_yanked = crate::registry_status::allow_yanked_map(&ctx.env)
        .map_err(crate::registry_status::map_registry_error)?;
    let implementation = reqs
        .entries()
        .iter()
        .find_map(|r| r.implementation.as_deref());
    let entries = registry.runtime_entries(engine, implementation);
    if entries.is_empty() {
        return Ok(None);
    }
    // tebako#1047 (registry MINOR 11, spec 05 §5): a native-extension
    // payload's abi line excludes candidate rows BEFORE any byte moves —
    // a per-triplet platform entry carrying a non-matching `abi:` is out
    // of the competition. An entry without the key is pre-MINOR-11 —
    // unknown, never excluded (the post-download check stays the
    // backstop); a `platforms: universal` row has no per-triplet entries,
    // so the filter cannot evaluate there either.
    let want_abi = reqs.entries().iter().find_map(|r| r.abi.as_deref());
    let host = tpkg::Platform::host();
    let platform = platform_string();
    // spec 38 §11: the book entry's declared channel rides the source —
    // rows resolve through their per-triplet `oci:` mirror field,
    // fail-closed.
    let channel_oci = source.registry.as_ref().is_some_and(|b| b.channel_oci);
    /// One host-covered, constraint-satisfying registry row.
    struct Candidate {
        payload: String,
        lang_version: String,
        tebako: String,
        /// The row's resolved fetch coordinates — None only on a
        /// withdrawn row (the pick's WithdrawnPayload refusal fires
        /// before any use).
        locator: Option<RowLocator>,
        signer_pin: Option<String>,
        /// The registry row itself (status, reason, advisories,
        /// replacement, version) — the status-aware pick and its named
        /// refusal read it (spec 04 §2, MINOR 13).
        row: tebako_resolve::RegistryVersion,
        /// The row's declared artifact reduced to its stem — the shard /
        /// OCI-tag probe's SSOT witness, flowed to the download verbatim
        /// (tebako#716: the name segment is the factory's distribution
        /// identity; consumers never recompose it). None for universal
        /// rows (no artifact string to flow).
        artifact_stem: Option<String>,
    }
    let mut candidates: Vec<Candidate> = Vec::new();
    // Every host-covered row, satisfying or not — the availability
    // error's "released for <platform>" listing (non-active rows marked
    // with their status verbatim).
    let mut declared: Vec<(String, Option<String>)> = Vec::new();
    // Rows excluded by the payload's abi line (tebako#1047) — the
    // availability refusal names them on their own axis, never blurred
    // into "nothing satisfies".
    let mut abi_excluded: Vec<(String, String)> = Vec::new();
    for entry in entries {
        for row in &entry.versions {
            // The no-selector variant pick (spec 28 §4 rule 1) scopes the
            // host coverage read; a row the pick cannot resolve (a
            // default_variant that names no variant of THIS row's
            // version) is out of the competition, never a guessed arm.
            let Ok(view) = row.resolve_variant(entry.default_variant.as_deref()) else {
                continue;
            };
            let Some(selection) = view.select(host) else {
                continue;
            };
            declared.push((
                row.version.clone(),
                (row.row_status() != tebako_resolve::RowStatus::Active)
                    .then(|| row.status_display().to_string()),
            ));
            // tebako#842: the row version is the factory's composite
            // `<lang>[-<flavor>]-<wrapper>`, and the plain-wins rule
            // ranks it BELOW its plain language version — so a pin
            // anchored at a published language version must be matched
            // against the derived language part, never the composite.
            let line = versions::language_part(&row.version);
            let satisfied = reqs
                .entries()
                .iter()
                .any(|r| versions::from_validated(&r.constraint).matches(line));
            if !satisfied {
                continue;
            }
            // The pre-download abi exclusion (tebako#1047): the row
            // satisfies the version constraint but its platform entry
            // declares a different platform line — out of the
            // competition, named in the refusal. Absence of the key is
            // the compat window, never an exclusion.
            if let Some(want) = want_abi {
                if let tebako_resolve::registry::PlatformSelection::Selected {
                    abi: Some(have),
                    ..
                } = &selection
                {
                    if *have != want {
                        journal(
                            &ctx.home,
                            &format!(
                                "event=runtime-index-registry-skip engine={engine} registry={reg_ref} entry={} version={} reason=abi-mismatch have={have} want={want}",
                                entry.name, row.version
                            ),
                        );
                        abi_excluded.push((row.version.clone(), (*have).to_string()));
                        continue;
                    }
                }
            }
            // The row's fetch coordinates. The primary path derives
            // them from the row's release.ref — spec 37 §8's federated
            // derivation (github.com, GHE, GitLab SaaS/self-hosted, and
            // spec 38 §5.4's OCI arm); classes with no release semantics
            // are journaled and skipped, never guessed. A `channel:
            // oci` book declaration routes the row through its
            // per-triplet `oci:` mirror instead — fail-closed (spec 38
            // §11). A withdrawn row carries none: the pick's
            // WithdrawnPayload refusal fires before any use, and a
            // non-selected withdrawn row must never fail the walk.
            // tebako#711 (registry MINOR 6): the row's additive
            // `release.ref` names the shard tag carrying THIS row's
            // bytes — when spelled it wins over the version-level ref
            // (the pick's `shard_tag_substitute` re-derives the host's
            // own platform segment, identity on a matching shard tag).
            let row_ref_str = match &selection {
                tebako_resolve::registry::PlatformSelection::Selected {
                    release: Some(r), ..
                } => *r,
                _ => row.release.r#ref.as_str(),
            };
            let locator: Option<RowLocator> = if row.is_withdrawn() {
                None
            } else if channel_oci {
                row_oci_mirror_locator(
                    &reg_ref,
                    &entry.name,
                    row,
                    entry.default_variant.as_deref(),
                    host,
                )?
                .map(RowLocator::Oci)
            } else {
                row_download_locator(
                    &ctx.home,
                    "runtime-index-registry-skip",
                    engine,
                    &reg_ref,
                    &entry.name,
                    &row.version,
                    row_ref_str,
                )
                .map(RowLocator::from)
            };
            // A healthy row whose coordinates don't resolve is out of the
            // competition (journaled upstream). A withdrawn row stays in
            // with no locator — spec 04 §2's named refusal fires at the
            // pick, before any use; skipping it here would silently drop
            // the selection to an older row.
            if locator.is_none() && !row.is_withdrawn() {
                continue;
            }
            // The row's tebako line: the declared artifact's stem (the
            // openjdk v2.5.1 shape — tag v2.5.1, rows riding tebako
            // 2.5.0), else the serving tag's read (the factory
            // convention `v<tebako>`; row_tag_line strips a spec 13 §4a
            // serial, so the store id stays line-keyed). A COMPOSITE
            // row version
            // (`<lang>-<tebako>`, the ruby factory's collision-free key)
            // splits against the artifact witness first — the pick's
            // pref names the bare language version or every downstream
            // spelling double-suffixes
            // (`tebako-runtime-0.16.23-4.0.6-0.16.23-…`). A row whose
            // line no spelling carries is journaled and skipped (an OCI
            // selector-less universal row has no line witness at all; a
            // withdrawn row derives from its artifact witness alone) —
            // never a guessed line.
            let from_tag = locator.as_ref().and_then(row_tag_line);
            // tebako#716: the new-era name segment is the runtime's
            // distribution identity — the implementation when the factory
            // ships flavors (openjdk's temurin/graalvm), else the engine.
            // A factory may DECLARE `implementation:` truthfully (ruby's
            // `mri`) yet spell the ENGINE segment in its artifact names —
            // the witnesses probe the implementation first, then the
            // engine, or a declaring entry's whole ≥ 0.17 era degrades to
            // unsplit composites (prereleases) and silently loses every
            // pick to the older line.
            let mut lang_segs: Vec<&str> = Vec::new();
            if let Some(implementation) = entry
                .implementation
                .as_deref()
                .or(row.implementation.as_deref())
            {
                lang_segs.push(implementation);
            }
            if !lang_segs.contains(&engine) {
                lang_segs.push(engine);
            }
            let line_pair = match &selection {
                tebako_resolve::registry::PlatformSelection::Selected { artifact, .. } => lang_segs
                    .iter()
                    .find_map(|seg| {
                        split_line_id(artifact, &row.version, seg, host).or_else(|| {
                            tebako_line_from_artifact(artifact, seg, &row.version, host)
                                .map(|line| (row.version.clone(), line))
                        })
                    })
                    .or_else(|| from_tag.map(|line| (row.version.clone(), line))),
                tebako_resolve::registry::PlatformSelection::Universal => {
                    from_tag.map(|line| (row.version.clone(), line))
                }
            };
            let Some((lang_version, tebako)) = line_pair else {
                journal(
                    &ctx.home,
                    &format!(
                        "event=runtime-index-registry-skip engine={engine} registry={reg_ref} entry={} version={} reason=tebako-line-underivable",
                        entry.name, row.version
                    ),
                );
                continue;
            };
            candidates.push(Candidate {
                payload: entry.name.clone(),
                lang_version,
                tebako,
                locator,
                signer_pin: row.signature.as_ref().map(|s| s.keyid.clone()),
                row: row.clone(),
                artifact_stem: match &selection {
                    tebako_resolve::registry::PlatformSelection::Selected { artifact, .. } => {
                        Some(registry_artifact_stem(artifact).to_string())
                    }
                    tebako_resolve::registry::PlatformSelection::Universal => None,
                },
            });
        }
    }
    let candidate_cmp = |a: &&Candidate, b: &&Candidate| {
        versions::compare(&a.lang_version, &b.lang_version)
            .then_with(|| versions::compare(&a.tebako, &b.tebako))
    };
    let best = candidates.iter().max_by(candidate_cmp);
    let Some(best) = best else {
        declared.sort_by(|a, b| versions::compare(&a.0, &b.0));
        declared.dedup();
        let known = if declared.is_empty() {
            "nothing".to_string()
        } else {
            declared
                .iter()
                .map(|(v, status)| match status {
                    Some(status) => format!("{v} ({status})"),
                    None => v.clone(),
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        // tebako#1047: rows excluded by the payload's abi line are named
        // on their own axis — "nothing satisfies" alone would send the
        // operator chasing the version axis when the platform LINE is
        // what moved.
        abi_excluded.sort_by(|a, b| a.0.cmp(&b.0));
        abi_excluded.dedup();
        let abi_note = match (want_abi, abi_excluded.is_empty()) {
            (Some(want), false) => format!(
                "\n  excluded by the payload's abi line \"{want}\": {}",
                abi_excluded
                    .iter()
                    .map(|(v, have)| format!("{v} (abi \"{have}\")"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            _ => String::new(),
        };
        return fail(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "no released {engine} runtime for {platform} satisfies \"{reqs}\"\n  released for {platform}: {known}{abi_note}\n  this payload needs a newer {engine} than this platform provides yet"
            ),
        );
    };
    // spec 04 §2 (MINOR 13): the status-aware pick.
    // - the newest candidate is withdrawn: the named WithdrawnPayload
    //   refusal (never skipped — the tombstone law);
    // - the newest candidate is yanked/quarantined: a healthy active
    //   candidate is preferred (journaled skip + note), the only-blocked
    //   case refuses by name (or is admitted by TEBAKO_ALLOW_YANKED);
    // - an active candidate wins outright.
    let pick: &Candidate = match best.row.row_status() {
        tebako_resolve::RowStatus::Active => best,
        tebako_resolve::RowStatus::Withdrawn => {
            for line in crate::registry_status::refusal_lines(&reg_ref, &best.payload, &best.row) {
                journal(&ctx.home, &line);
            }
            return fail(
                EX_TEBAKO_UNAVAILABLE,
                tebako_resolve::RegistryError::Withdrawn {
                    payload: best.payload.clone(),
                    version: best.row.version.clone(),
                }
                .to_string(),
            );
        }
        tebako_resolve::RowStatus::Yanked | tebako_resolve::RowStatus::Quarantined => {
            let healthy = candidates
                .iter()
                .filter(|c| c.row.row_status() == tebako_resolve::RowStatus::Active)
                .max_by(candidate_cmp);
            if let Some(healthy) = healthy {
                for skipped in candidates.iter().filter(|c| c.row.is_blocked()) {
                    eprintln!(
                        "{}",
                        crate::registry_status::skip_note(
                            &skipped.payload,
                            &skipped.row,
                            &healthy.lang_version
                        )
                    );
                    for line in crate::registry_status::skip_lines(
                        &reg_ref,
                        &skipped.payload,
                        &[&skipped.row],
                    ) {
                        journal(&ctx.home, &line);
                    }
                }
                healthy
            } else if allow_yanked {
                eprintln!(
                    "{}",
                    crate::registry_status::bypass_warning(&best.payload, &best.row)
                );
                journal(
                    &ctx.home,
                    &crate::registry_status::bypass_line(&reg_ref, &best.payload, &best.row),
                );
                best
            } else {
                for line in
                    crate::registry_status::refusal_lines(&reg_ref, &best.payload, &best.row)
                {
                    journal(&ctx.home, &line);
                }
                return Err(crate::registry_status::map_registry_error(
                    best.row
                        .refusal_error(&best.payload)
                        .expect("a blocked row carries a refusal"),
                ));
            }
        }
    };
    // spec 37 §2.2 (§8's runtime widening): the source rides the book
    // entry's require_signed policy from channel 3 — an unsigned pick is
    // the named UnsignedRegistryPayload, never a download.
    if let Some(registry) = &source.require_signed {
        if pick.signer_pin.is_none() {
            return Err(unsigned_registry_runtime(
                engine,
                &pick.payload,
                &pick.row.version,
                registry,
            ));
        }
    }
    let locator = pick
        .locator
        .clone()
        .expect("a non-withdrawn candidate carries its resolved locator");
    Ok(Some((
        RuntimePref {
            version: pick.lang_version.clone(),
            tebako: pick.tebako.clone(),
            source: None,
        },
        picked_row_source(
            locator,
            source.channel,
            source.registry.clone(),
            pick.signer_pin.clone(),
            source.require_signed.clone(),
            pick.artifact_stem.clone(),
        ),
    )))
}

// ---------------------------------------------------------------------
// download — the bootstrap discipline, reimplemented (see module docs)
// ---------------------------------------------------------------------

pub(crate) fn offline_mode(ctx: &Ctx) -> bool {
    let offline = ctx
        .env_get("TEBAKO_OFFLINE")
        .is_some_and(|v| !v.is_empty() && v != "0");
    let airgap =
        tpkg::jail::airgap_from_env(|k| ctx.env_get(k).map(str::to_string)).unwrap_or(false);
    offline || airgap
}

/// The per-engine download source (spec 05 §2's chain — tebako#567): the
/// release download base, the tag the URLs ride, the chain channel that
/// supplied them (journaled per fetch), and — channel 3 only — the
/// registry entry's signature pin (spec 09 §9) and the book entry's
/// `require_signed` policy (spec 37 §2.2, widened to runtime rows by §8).
#[derive(Debug, Clone)]
struct RuntimeSource {
    /// The release download base (`{base}/{tag}{asset_infix}/<asset>`
    /// URLs). On an OCI source it is the locator's display spelling
    /// (`tfs+oci://<host>/<repo>`) — journal and error text only; the
    /// fetch rides `oci`.
    base: String,
    /// The pinned release tag. `None` = `v<tebako>` of the line being
    /// read (the factory convention: the probed line for the index, the
    /// pick's own line for the assets). `Some` pins ONE tag for every
    /// fetch — channel 3's registry-derived form, where the registry
    /// names the release and a row's `tebako_version` stays the identity
    /// line (the openjdk v2.5.1 shape: tag v2.5.1, rows on tebako 2.5.0).
    tag: Option<String>,
    /// The per-service infix between the tag and the asset name (spec 37
    /// §8 — the locator's, never string-munged into base or tag): ""
    /// for the GitHub shape (`…/releases/download/<tag>/<asset>`),
    /// "/downloads" for the GitLab shape
    /// (`…/-/releases/<tag>/downloads/<asset>`). Empty on channels
    /// 1/2/4 (their bases are the GitHub shape by convention).
    asset_infix: &'static str,
    /// The chain channel that supplied this source (spec 05 §2's journal
    /// requirement): `config-source` / `mirror-env` / `registry` /
    /// `default`.
    channel: &'static str,
    /// Channel 3's registry signature pin (spec 09 §9): the PRIMARY keyid
    /// the verified signer of the index/artifacts must resolve to.
    signer_pin: Option<String>,
    /// Channel 3's book policy (spec 37 §2.2): the resolving book entry
    /// carries `require_signed: true` — an unsigned pick is the named
    /// `UnsignedRegistryPayload` (exit 70), never a download. The value
    /// is the name the policy errors render (the alias when the entry
    /// has one, else the reference).
    require_signed: Option<String>,
    /// Channel 3's supplying book entry: the registry reference (the
    /// per-row target refinement re-walks it when the download base
    /// names no in-repo registry — spec 37 §8's OCI rows), the computed
    /// alias (the OCI credential chain's tier-1 key, spec 38 §6), and
    /// the declared resolution channel (spec 38 §11). None on channels
    /// 1/2/4.
    registry: Option<RegistryBooked>,
    /// spec 38 §5.4: the picked row resolves to an OCI-served runtime
    /// bundle — the fetch coordinates (the authored selector verbatim;
    /// `tag: None` tags the bundle STEM at fetch time, spec 38 §3's
    /// rule). Channel 3 only (a `tfs+oci:` release.ref, or the row's
    /// `oci:` mirror under a `channel: oci` book entry); `base`/`tag`/
    /// `asset_infix` are display-only then.
    oci: Option<OciRuntimeSource>,
    /// Channel 3's flowed name witness (tebako#716): the picked row's
    /// declared artifact reduced to its stem — the shard / OCI-tag probe
    /// uses it VERBATIM (the new-era name segment is the factory's
    /// distribution identity — the row's `implementation` when the
    /// factory ships flavors, else the engine — which a consumer never
    /// recomposes). None on channels 1/2/4, where the probe synthesizes
    /// dual-era with the engine segment instead (era law rule 3).
    artifact_stem: Option<String>,
}

/// The channel-3 book bookkeeping a source carries (see
/// [`RuntimeSource::registry`]).
#[derive(Debug, Clone)]
struct RegistryBooked {
    /// The book entry's registry reference (any location form — the OCI
    /// rows' supplying registry names no download base to re-derive one
    /// from, so the row refinement rides this ref verbatim).
    reg_ref: String,
    /// The book entry's computed alias — the OCI credential chain's
    /// tier-1 confinement key (spec 38 §6).
    alias: Option<String>,
    /// The book entry declares `channel: oci` (spec 38 §11): rows
    /// resolve through their per-triplet `oci:` mirror field —
    /// fail-closed, never a fallback to the primary `release.ref`.
    channel_oci: bool,
    /// The book entry's pinned head signing fingerprint (spec 09 §9.1):
    /// status signatures (spec 04 §2, MINOR 13) verify against the head
    /// key the book pins.
    signing_fingerprint: Option<String>,
}

/// The OCI fetch coordinates of a picked runtime row (spec 38 §5.4).
#[derive(Debug, Clone)]
struct OciRuntimeSource {
    host: String,
    repo: String,
    /// The authored tag. None = the bundle STEM tags at fetch time
    /// (spec 38 §3's runtime-bundle tag rule).
    tag: Option<String>,
    /// The authored manifest-digest pin (the 64-hex half).
    digest: Option<String>,
    /// The authored `?sha256=` byte pin (the layer digest — checked
    /// fail-fast against the descriptor before a byte streams).
    sha256: Option<String>,
}

impl RuntimeSource {
    /// The tag a fetch on tebako line `tebako_line` rides.
    fn tag_for(&self, tebako_line: &str) -> String {
        self.tag
            .clone()
            .unwrap_or_else(|| format!("v{tebako_line}"))
    }
}

/// Append one line to the audit journal (`~/.tebako/journal.log`) —
/// best-effort, like every journal write: the answer never depends on
/// the record.
pub(crate) fn journal(home: &Path, line: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(home.join("journal.log"))
    {
        use std::io::Write as _;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let _ = f.write_all(format!("{now} {line}\n").as_bytes());
    }
}

/// `TEBAKO_REQUIRE_SIGNED=1` (spec 09 §4): set, non-empty, not "0".
pub(crate) fn require_signed(ctx: &Ctx) -> bool {
    ctx.env_get("TEBAKO_REQUIRE_SIGNED")
        .is_some_and(|v| !v.is_empty() && v != "0")
}

/// The per-engine download-source chain (spec 05 §2, tebako#567) — first
/// hit wins:
///
/// 1. the config pin's `source:` (a differing `TEBAKO_RUNTIME_MIRROR` is
///    shadowed — loud + journaled);
/// 2. `TEBAKO_RUNTIME_MIRROR` (the operator's global override);
/// 3. the registered registries' `kind: runtime` entries whose `engine`
///    (+ `implementation` when the edge names one) matches, with a
///    version satisfying the edge — the base AND the tag derive from
///    that version's `release.ref` (the zero-config path). `scope`
///    (spec 37 §3 — the edge's `registry:` pin) narrows the walk to the
///    one book entry the alias names; an unknown alias is the named
///    `UnknownRegistryAlias`. A `require_signed` book entry's policy
///    rides the derived source (spec 37 §2.2/§8).
/// 4. the product default — the ruby factory, RUBY ONLY, and never under
///    a scope (a scoped edge resolves through ITS registry or fails
///    named): a non-ruby engine no channel answers is the named error
///    enumerating the channels (the #567 closeout).
fn runtime_source(
    reqs: &RuntimeRequirements,
    config_pref: Option<&RuntimePref>,
    cfg: &config::UserConfig,
    ctx: &Ctx,
    scope: Option<&str>,
) -> Result<RuntimeSource, ShimError> {
    let engine = reqs.engine();
    let mirror = ctx
        .env_get("TEBAKO_RUNTIME_MIRROR")
        .filter(|v| !v.is_empty());
    // Channel 1: the config pin's declared source.
    if let Some(base) = config_pref.and_then(|p| p.source.as_deref()) {
        if let Some(mirror) = mirror.filter(|m| *m != base) {
            // The pin shadows the operator's mirror for this engine —
            // never silently (spec 05 §2).
            eprintln!(
                "tebako-shim: warning: the {engine} runtime source: pin ({base}) shadows TEBAKO_RUNTIME_MIRROR ({mirror}) for this engine"
            );
            journal(
                &ctx.home,
                &format!(
                    "event=runtime-source-shadow engine={engine} source={base} shadowed_mirror={mirror}"
                ),
            );
        }
        return Ok(RuntimeSource {
            base: base.to_string(),
            tag: None,
            asset_infix: "",
            channel: "config-source",
            signer_pin: None,
            require_signed: None,
            registry: None,
            oci: None,
            artifact_stem: None,
        });
    }
    // Channel 2: the operator's global mirror.
    if let Some(mirror) = mirror {
        return Ok(RuntimeSource {
            base: mirror.to_string(),
            tag: None,
            asset_infix: "",
            channel: "mirror-env",
            signer_pin: None,
            require_signed: None,
            registry: None,
            oci: None,
            artifact_stem: None,
        });
    }
    // Channel 3: the registered registries (the zero-config path).
    if let Some(source) = registry_derived_source(reqs, cfg, ctx, scope)? {
        return Ok(source);
    }
    // Channel 4: the product default — the ruby factory hosts ruby only.
    if engine == "ruby" && scope.is_none() {
        return Ok(RuntimeSource {
            base: DEFAULT_RELEASES_BASE.to_string(),
            tag: None,
            asset_infix: "",
            channel: "default",
            signer_pin: None,
            require_signed: None,
            registry: None,
            oci: None,
            artifact_stem: None,
        });
    }
    let scoped_note = match scope {
        Some(alias) => {
            format!(" (scoped to the '{alias}' book entry by the edge's `registry:` pin)")
        }
        None => String::new(),
    };
    fail(
        EX_TEBAKO_UNAVAILABLE,
        format!(
            "no download source for {engine} runtimes{scoped_note} — every channel of the per-engine chain came up empty:\n  1. config.yaml `runtimes: {{{engine}: {{source: …}}}}` — not set\n  2. TEBAKO_RUNTIME_MIRROR — not set\n  3. the registered registries{scoped_note} — none lists a `kind: runtime` entry for engine \"{engine}\" with a version satisfying \"{reqs}\"\n  4. the product default — hosts ruby runtimes only\n  register the registry that publishes the {engine} runtime (`tebako add-registry`), or pin a source"
        ),
    )
}

/// Channel 3: the registry-derived source. Scans the configured
/// registries IN ORDER (or the ONE book entry `scope` names — spec 37
/// §3's edge `registry:` pin; an unknown alias is the named
/// `UnknownRegistryAlias`, never a silent fall back to the whole book);
/// the first `kind: runtime` entry matching the engine (+ the edge's
/// implementation when named) with a version satisfying the requirement
/// answers — the base + tag + per-service asset infix derive from that
/// version's `release.ref` through spec 37 §8's federated locator
/// (github.com, GHE, GitLab SaaS/self-hosted, and spec 38 §5.4's OCI
/// arm: a `tfs+oci:` ref derives the bundle's coordinates, the authored
/// selector verbatim); ref classes with no release semantics skip with
/// a journal note. A book entry declaring `channel: oci` (spec 38 §11)
/// routes the picked row through its per-triplet `oci:` mirror field
/// instead — fail-closed, exactly like the payload lane. A registry
/// that does not resolve is journaled and skipped — it cannot answer,
/// and a later channel still can (the failure is named in the
/// no-channel error's enumeration).
/// spec 04 §2: the pick is status-blind — a SELECTED withdrawn row is
/// the named WithdrawnPayload refusal, never a silent skip.
/// spec 37 §2.2 (§8's runtime widening): the supplying book entry's
/// `require_signed: true` makes an unsigned pick the named
/// `UnsignedRegistryPayload` (exit 70), never a download; the policy
/// rides the derived source so the index-selection facet re-asserts it
/// on a redirected pick.
fn registry_derived_source(
    reqs: &RuntimeRequirements,
    cfg: &config::UserConfig,
    ctx: &Ctx,
    scope: Option<&str>,
) -> Result<Option<RuntimeSource>, ShimError> {
    let engine = reqs.engine();
    let implementation = reqs
        .entries()
        .iter()
        .find_map(|r| r.implementation.as_deref());
    // spec 04 §2 (MINOR 13): TEBAKO_ALLOW_YANKED parsed once — a
    // malformed value fails closed before any row is considered.
    let allow_yanked = crate::registry_status::allow_yanked_map(&ctx.env)
        .map_err(crate::registry_status::map_registry_error)?;
    for row in cfg.registry_book_scoped(scope)? {
        let reg_ref = row.entry.reference();
        let registry = match crate::regcache::registry_for(&ctx.home, reg_ref, ctx) {
            Ok(r) => r,
            Err(e) => {
                journal(
                    &ctx.home,
                    &format!(
                        "event=runtime-source-registry-error engine={engine} registry={reg_ref} error={e:?}"
                    ),
                );
                continue;
            }
        };
        // registry MINOR 13: a signed registry's status declarations
        // verify against the head key the book pins — fail closed.
        crate::registry_status::verify_registry_status_signatures(
            &registry,
            row.entry.signing_fingerprint.as_deref(),
        )
        .map_err(crate::registry_status::map_registry_error)?;
        // §2.2's policy rides the row: the name the refusal renders (the
        // alias when the entry has one, else the reference).
        let require_signed = row
            .entry
            .require_signed
            .then(|| row.alias.clone().unwrap_or_else(|| reg_ref.to_string()));
        for entry in registry.runtime_entries(engine, implementation) {
            // The newest registry version satisfying ANY entry of the
            // `any_of` requirement answers where this engine lives. The
            // row version is the factory composite (`<lang>[-<flavor>]-
            // <wrapper>`), matched by its derived language part —
            // tebako#842, the same rule as the target pick above.
            // registry MINOR 13: status-aware selection — a yanked or
            // quarantined row is skipped when a healthy alternative
            // satisfies; the only matching blocked row refuses by name
            // (unless TEBAKO_ALLOW_YANKED).
            let selection = entry.select_satisfying(|version| {
                let line = versions::language_part(version);
                reqs.entries()
                    .iter()
                    .any(|r| versions::from_validated(&r.constraint).matches(line))
            });
            let version = match selection.outcome {
                tebako_resolve::registry::SelectionOutcome::None => continue,
                tebako_resolve::registry::SelectionOutcome::Healthy(row) => row,
                tebako_resolve::registry::SelectionOutcome::Withdrawn(row) => {
                    for line in crate::registry_status::refusal_lines(reg_ref, &entry.name, row) {
                        journal(&ctx.home, &line);
                    }
                    return fail(
                        EX_TEBAKO_UNAVAILABLE,
                        tebako_resolve::RegistryError::Withdrawn {
                            payload: entry.name.clone(),
                            version: row.version.clone(),
                        }
                        .to_string(),
                    );
                }
                tebako_resolve::registry::SelectionOutcome::Blocked(row) => {
                    if allow_yanked {
                        eprintln!(
                            "{}",
                            crate::registry_status::bypass_warning(&entry.name, row)
                        );
                        journal(
                            &ctx.home,
                            &crate::registry_status::bypass_line(reg_ref, &entry.name, row),
                        );
                        row
                    } else {
                        for line in crate::registry_status::refusal_lines(reg_ref, &entry.name, row)
                        {
                            journal(&ctx.home, &line);
                        }
                        return Err(crate::registry_status::map_registry_error(
                            row.refusal_error(&entry.name)
                                .expect("a blocked row carries a refusal"),
                        ));
                    }
                }
            };
            for skipped in &selection.skipped {
                eprintln!(
                    "{}",
                    crate::registry_status::skip_note(&entry.name, skipped, &version.version)
                );
                for line in crate::registry_status::skip_lines(reg_ref, &entry.name, &[skipped]) {
                    journal(&ctx.home, &line);
                }
            }
            let channel_oci = matches!(row.entry.channel, Some(config::BookChannel::Oci));
            let booked = RegistryBooked {
                reg_ref: reg_ref.to_string(),
                alias: row.alias.clone(),
                channel_oci,
                signing_fingerprint: row.entry.signing_fingerprint.clone(),
            };
            let locator = if channel_oci {
                // spec 38 §11's runtime arm: the row's per-triplet
                // `oci:` mirror is THE locator — fail-closed; a row
                // this host is not published for skips with a journal
                // note (another version or channel may answer).
                match row_oci_mirror_locator(
                    reg_ref,
                    &entry.name,
                    version,
                    entry.default_variant.as_deref(),
                    tpkg::Platform::host(),
                )? {
                    Some(oci) => RowLocator::Oci(oci),
                    None => {
                        journal(
                            &ctx.home,
                            &format!(
                                "event=runtime-source-registry-skip engine={engine} registry={reg_ref} entry={} version={} reason=not-published-for-host-triplet",
                                entry.name, version.version
                            ),
                        );
                        continue;
                    }
                }
            } else {
                // The row's release.ref names where THIS version lives —
                // spec 37 §8's federated derivation (github.com, GHE,
                // GitLab SaaS/self-hosted, and spec 38 §5.4's OCI arm);
                // classes with no release semantics are journaled and
                // skipped, never guessed.
                match row_download_locator(
                    &ctx.home,
                    "runtime-source-registry-skip",
                    engine,
                    reg_ref,
                    &entry.name,
                    &version.version,
                    &version.release.r#ref,
                ) {
                    Some(locator) => RowLocator::from(locator),
                    None => continue,
                }
            };
            // §2.2 fail-closed at the fetch boundary: the locator
            // answered, so this row WOULD supply the runtime — an
            // unsigned row under a require_signed book entry refuses
            // here, never a download.
            if let Some(registry) = &require_signed {
                if version.signature.is_none() {
                    return Err(unsigned_registry_runtime(
                        engine,
                        &entry.name,
                        &version.version,
                        registry,
                    ));
                }
            }
            // tebako#716: the shard/OCI-tag probe flows the row's
            // declared artifact stem verbatim — the factory's
            // distribution identity is never recomposed consumer-side.
            let artifact_stem = match version.resolve_variant(entry.default_variant.as_deref()) {
                Ok(view) => match view.select(tpkg::Platform::host()) {
                    Some(tebako_resolve::registry::PlatformSelection::Selected {
                        artifact,
                        ..
                    }) => Some(registry_artifact_stem(artifact).to_string()),
                    _ => None,
                },
                Err(_) => None,
            };
            // The success-path sibling of the `-skip`/`-error` lines:
            // the pick's registry is provenance — the composition proof
            // (spec 37 §7) reads which registry answered, never a merged
            // blur across the book.
            journal(
                &ctx.home,
                &format!(
                    "event=runtime-source-registry engine={engine} registry={reg_ref} entry={} version={}",
                    entry.name, version.version
                ),
            );
            return Ok(Some(picked_row_source(
                locator,
                "registry",
                Some(booked),
                version.signature.as_ref().map(|s| s.keyid.clone()),
                require_signed.clone(),
                artifact_stem,
            )));
        }
    }
    Ok(None)
}

fn base_is_local(base: &str) -> bool {
    !(base.starts_with("http://") || base.starts_with("https://"))
}

fn skip_file_scheme(base: &str) -> &str {
    // RFC 8089 drive recovery included: `file:///C:/x` strips to `/C:/x`,
    // which is not a windows path — file_path_from_url hands back `C:/x`.
    // Unix remainders pass through unchanged.
    tebako_http::file_path_from_url(base.strip_prefix("file://").unwrap_or(base))
}

fn file_exists(path: &Path) -> bool {
    path.exists()
}

fn make_executable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
    }
    #[cfg(not(unix))]
    let _ = path;
}

fn make_readonly(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o444));
    }
    #[cfg(not(unix))]
    let _ = path;
}

// -- per-entry install lock (mirrors the bootstrap's flock discipline) --

struct EntryLock(std::fs::File);

#[cfg(unix)]
fn flock_acquire(path: &Path, timeout_ms: u64) -> std::io::Result<EntryLock> {
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
    let fd = std::os::unix::io::AsRawFd::as_raw_fd(&f);
    loop {
        let rc = unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            return Ok(EntryLock(f));
        }
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EWOULDBLOCK)
            && err.kind() != std::io::ErrorKind::Interrupted
        {
            return Err(err);
        }
        if err.kind() != std::io::ErrorKind::Interrupted && std::time::Instant::now() >= deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "lock timeout",
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(LOCK_POLL_MS));
    }
}

/// Windows: LockFileEx on one byte at offset 0 of the lock file — the
/// same semantics as the unix flock (exclusive, non-blocking attempts on
/// a poll until the timeout; the kernel releases a crashed holder's lock
/// when the handle dies). The shape the bootstrap's platform.rs and
/// tebako-resolve's cache.rs already use.
#[cfg(windows)]
fn flock_acquire(path: &Path, timeout_ms: u64) -> std::io::Result<EntryLock> {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Foundation::{ERROR_IO_PENDING, ERROR_LOCK_VIOLATION};
    use windows_sys::Win32::Storage::FileSystem::{
        LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;

    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
    loop {
        let mut ov = OVERLAPPED::default();
        let ok = unsafe {
            LockFileEx(
                f.as_raw_handle(),
                LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                0,
                1,
                0,
                &mut ov,
            )
        };
        if ok != 0 {
            return Ok(EntryLock(f));
        }
        let err = std::io::Error::last_os_error();
        let raw = err.raw_os_error().unwrap_or(0);
        if raw != ERROR_LOCK_VIOLATION as i32 && raw != ERROR_IO_PENDING as i32 {
            return Err(err);
        }
        if std::time::Instant::now() >= deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "lock timeout",
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(LOCK_POLL_MS));
    }
}

fn lock_release(lock: EntryLock) {
    #[cfg(unix)]
    {
        let fd = std::os::unix::io::AsRawFd::as_raw_fd(&lock.0);
        unsafe {
            libc::flock(fd, libc::LOCK_UN);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle as _;
        use windows_sys::Win32::Storage::FileSystem::UnlockFileEx;
        use windows_sys::Win32::System::IO::OVERLAPPED;
        let mut ov = OVERLAPPED::default();
        unsafe {
            UnlockFileEx(lock.0.as_raw_handle(), 0, 1, 0, &mut ov);
        }
        // dropping the file closes the handle, releasing the lock regardless
    }
}

/// The per-engine resolve lock's guard (tebako#1147 /
/// packed-metanorma#1341): [`crate::runtime::resolve_runtime`] holds it
/// across the download path (probe + download + commit) so a cache scan
/// that misses by a breath re-reads the store AFTER a concurrent
/// installer's commit instead of probing the network for bytes the
/// winner already landed. Held as a guard — the drop is the release, so
/// every refusal return of the download path is covered without a
/// manual release pair that would rot against later early returns.
struct ResolveLockGuard(Option<EntryLock>);

impl ResolveLockGuard {
    fn release(&mut self) {
        if let Some(lock) = self.0.take() {
            lock_release(lock);
        }
    }
}

impl Drop for ResolveLockGuard {
    fn drop(&mut self) {
        self.release();
    }
}

/// Acquire the per-engine resolve lock (`locks/resolve-<engine>.lock`),
/// the same 120 s timeout + stale-lock hint as the per-entry install
/// lock. The loser of the scan-vs-commit race parks here and cache-hits
/// on its re-scan without a network read — the pkg seed's anonymous
/// api.github.com budget never burns on a needless probe.
fn acquire_resolve_lock(home: &Path, engine: &str) -> Result<ResolveLockGuard, ShimError> {
    let locks = home.join("locks");
    std::fs::create_dir_all(&locks).map_err(|e| {
        ShimError::new(
            EX_TEBAKO_IO,
            format!(
                "cannot create tebako cache directories under {}: {e}",
                locks.display()
            ),
        )
    })?;
    let lock_path = locks.join(format!("resolve-{engine}.lock"));
    flock_acquire(&lock_path, LOCK_TIMEOUT_MS)
        .map(|lock| ResolveLockGuard(Some(lock)))
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::TimedOut {
                ShimError::new(
                    EX_TEBAKO_UNAVAILABLE,
                    format!(
                        "timed out after {}s waiting for another tebako process to finish resolving the {engine} runtime\n  lock: {}\n  if no other tebako process is running, remove the stale lock file",
                        LOCK_TIMEOUT_MS / 1000,
                        lock_path.display()
                    ),
                )
            } else {
                ShimError::new(
                    EX_TEBAKO_IO,
                    format!("cannot acquire resolve lock {}: {e}", lock_path.display()),
                )
            }
        })
}

/// Fetch one URL (in-process HTTP; `file://`/local mirrors are copies).
/// curl --retry 3 parity: transient failures get three attempts.
#[allow(clippy::result_unit_err)]
fn fetch_url(url: &str, local: bool, out: &Path) -> Result<(), ()> {
    fetch_url_detailed(url, local, out).map_err(|_| ())
}

/// The reason-carrying half of [`fetch_url`]: the same retry rounds, but
/// the terminal failure surfaces its FetchError (throttled-with-retry-after,
/// not-found, transport) instead of collapsing to `()` — the resolution
/// refusals enumerate it per source (tebako#281).
fn fetch_url_detailed(url: &str, local: bool, out: &Path) -> Result<(), tebako_http::FetchError> {
    if local {
        return std::fs::copy(Path::new(url), out).map(|_| ()).map_err(|e| {
            tebako_http::FetchError::DownloadFailed(format!("local copy of {url} failed: {e}"))
        });
    }
    let mut attempts = 0;
    let mut throttles = 0;
    loop {
        match tebako_http::get(url) {
            Ok(bytes) => {
                return std::fs::write(out, bytes).map_err(|e| {
                    tebako_http::FetchError::DownloadFailed(format!("write to {out:?} failed: {e}"))
                })
            }
            Err(tebako_http::FetchError::IndexUnavailable(_)) => {
                return Err(tebako_http::FetchError::IndexUnavailable(url.to_string()))
            }
            Err(e @ tebako_http::FetchError::Throttled { .. }) => {
                throttles += 1;
                if throttles >= tebako_http::THROTTLE_ROUNDS {
                    return Err(e);
                }
                let tebako_http::FetchError::Throttled { retry_after, .. } = e else {
                    unreachable!()
                };
                let wait = tebako_http::throttle_backoff(throttles, retry_after);
                eprintln!(
                    "{}",
                    tebako_http::throttle_wait_message(url, wait, throttles)
                );
                std::thread::sleep(wait);
            }
            Err(e) => {
                attempts += 1;
                if attempts >= 3 {
                    eprintln!("tebako-shim: download failed: {e}");
                    return Err(e);
                }
            }
        }
    }
}

/// The expected sha256 of `asset` in a release manifest (spec 13's
/// machine-readable index — the additive image-era `image` key
/// included): a per-entry lookup — the entry's `filename` answers its
/// `sha256`; the nested `image.filename` answers the image's own
/// `sha256`. An absent asset is no answer (the SHA256SUMS fallback
/// decides; the v1-era image rule needs the miss).
#[allow(clippy::result_unit_err)]
fn sha_from_manifest(text: &str, asset: &str) -> Result<String, ()> {
    let parsed = tebako_json::parse(text).map_err(|_| ())?;
    let tebako_json::Value::Array(entries) = &parsed else {
        return Err(());
    };
    for entry in entries {
        if entry
            .find("filename")
            .and_then(|f| f.as_string())
            .as_deref()
            == Some(asset)
        {
            return entry.find("sha256").and_then(|s| s.as_string()).ok_or(());
        }
        if let Some(image) = entry.find("image") {
            if image
                .find("filename")
                .and_then(|f| f.as_string())
                .as_deref()
                == Some(asset)
            {
                return image.find("sha256").and_then(|s| s.as_string()).ok_or(());
            }
        }
    }
    Err(())
}

// The release manifest's ruby DLL facet (tebako-runtime-ruby#40 — the
// additive `dll` key, windows packages only) is parsed in tpkg
// (`runtime_store::entry_dll_from_index`, the single grammar owner): the
// shim reads it at download, the press's spawned-row walk from the
// cached index. The PE name (`install_as`) exists only in the manifest,
// never derived (the factory's RubyVersion#msys_dll_name is its single
// owner).

/// SHA256SUMS.txt fallback: "<64hex><spaces>[*]<filename>" per line.
#[allow(clippy::result_unit_err)]
fn sha_from_sums(text: &str, asset: &str) -> Result<String, ()> {
    for line in text.lines() {
        let line = line.trim_end_matches(['\r', ' ', '\t']);
        if line.len() > 66 && line[..64].bytes().all(|b| b.is_ascii_hexdigit()) {
            let name = line[64..].trim_start_matches([' ', '\t']);
            let name = name.strip_prefix('*').unwrap_or(name);
            let name = name.trim_end_matches([' ', '\t']);
            if name == asset {
                return Ok(line[..64].to_string());
            }
        }
    }
    Err(())
}

/// Fetch the release index (`manifest.json`) below the asset-URL
/// directory into the tmp staging dir and return its text. `None` when
/// it does not exist or does not read — the caller decides what that
/// means (spec 18: the pre-era signal).
/// The release-index probe's read. The Err arm is the user-facing reason
/// the refusal enumerates (tebako#281) — never a bare "did not read".
fn fetch_manifest_text(dir_url: &str, local: bool, tmp_dir: &Path) -> Result<String, String> {
    let manifest_tmp = tmp_dir.join("manifest.json");
    let url = format!("{dir_url}/manifest.json");
    fetch_url_detailed(&url, local, &manifest_tmp).map_err(|e| format!("{url}: {e}"))?;
    std::fs::read_to_string(&manifest_tmp)
        .map_err(|e| format!("{url}: downloaded but unreadable ({e})"))
}

/// spec 18 C2 pre-download gate (S11/S12): the release manifest's entry
/// for the runtime exe must declare its contract set — tebako-resolve's
/// reader owns the semantics (the shim links it); the refusal is exit 75
/// with both sides named. An entry-less asset is undeclared by
/// definition (no old-path readers) — the refusal names the identity
/// triple alongside the asset spelling tried (spec 05 §2; tebako#456).
#[allow(clippy::too_many_arguments)]
fn contract_gate(
    runtime_ref: &str,
    manifest_text: &str,
    asset: &str,
    engine: &str,
    lang_version: &str,
    tebako_version: &str,
    platform: &str,
) -> Result<(), ShimError> {
    match tebako_resolve::contract::gate(manifest_text, asset) {
        Ok(Some(_)) => Ok(()),
        Ok(None) => fail(
            EX_TEBAKO_CONTRACT,
            format!(
                "runtime \"{runtime_ref}\" is pre-era — its release manifest entry declares no contract set (no entry for tebako_version={tebako_version} {engine}_version={lang_version} platform={platform} (asset spelling {asset})) — refusing to install or execute\n  the release was built by a pre-contract factory; rebuild it with the current tebako-runtime-ruby, or pin a runtime that declares its contract"
            ),
        ),
        Err(e) => fail(
            EX_TEBAKO_CONTRACT,
            format!("runtime \"{runtime_ref}\": {e}"),
        ),
    }
}

/// Which release-index form the G1 verification (spec 09 §4) trusted for
/// this fetch — the digests come from THAT form and no other (an
/// unverified form's digests are never consulted once a form verified).
enum IndexTrust {
    /// No form carried a verifiable signature — the pre-signing
    /// keep-forever line: manifest primary, SHA256SUMS fallback (the
    /// behavior that predates G1), the unsigned rule applies.
    Unverified,
    /// manifest.json verified (the signer's resolved PRIMARY keyid).
    VerifiedManifest(String),
    /// Only SHA256SUMS.txt verified — digests from it; the contract card
    /// has no trusted carrier (the caller refuses 75).
    VerifiedSums {
        text: String,
        #[allow(dead_code)]
        signer: String,
    },
}

impl IndexTrust {
    /// The verified signer (resolved PRIMARY keyid), when any form
    /// verified.
    fn signer(&self) -> Option<&str> {
        match self {
            IndexTrust::Unverified => None,
            IndexTrust::VerifiedManifest(signer) => Some(signer),
            IndexTrust::VerifiedSums { signer, .. } => Some(signer),
        }
    }
}

/// The fetch coordinates an expected-checksum lookup serves: the
/// asset-in-release identity plus the already-acquired index card and
/// its trust verdict.
struct ChecksumQuery<'a> {
    /// The asset-URL directory (`{base}/{tag}{infix}` — spec 37 §8).
    dir_url: &'a str,
    local: bool,
    asset: &'a str,
    tmp_dir: &'a Path,
    index_text: &'a str,
    /// Marks which card slot the diagnostics report against.
    from_shard: bool,
    trust: &'a IndexTrust,
}

/// The lookup's answer: the optional sha plus the three diagnostic
/// indices (shard, manifest, sums) so the caller names the failure
/// itself — an absent entry is data, not an error (the v1-era image
/// rule needs it).
struct ChecksumAnswer {
    sha: Option<String>,
    diags: (usize, usize, usize),
}

/// The expected checksum for an asset: the VERIFIED index form's digests
/// when a form verified (spec 09 §4 — never an unverified fallback);
/// otherwise the consumed release card (shard or monolith — already in
/// hand from the acquisition) primary, SHA256SUMS.txt fallback (the
/// bootstrap's exact order).
fn expected_checksum(q: &ChecksumQuery) -> Result<ChecksumAnswer, ShimError> {
    // The verified chains read the consumed form's digests and nothing
    // else — an unverified form is never consulted once a form verified.
    match q.trust {
        IndexTrust::VerifiedManifest(_) => {
            let expected = sha_from_manifest(q.index_text, q.asset).ok();
            let diag = if expected.is_some() { 4 } else { 3 };
            return Ok(ChecksumAnswer {
                sha: expected,
                diags: if q.from_shard {
                    (diag, 0, 0)
                } else {
                    (0, diag, 0)
                },
            });
        }
        IndexTrust::VerifiedSums { text, .. } => {
            let expected = sha_from_sums(text, q.asset).ok();
            let diag = if expected.is_some() { 4 } else { 3 };
            return Ok(ChecksumAnswer {
                sha: expected,
                diags: (0, 0, diag),
            });
        }
        IndexTrust::Unverified => {}
    }
    let mut expected = sha_from_manifest(q.index_text, q.asset).ok();
    let diag_card = if expected.is_some() { 4 } else { 3 };
    let (diag_shard, diag_manifest) = if q.from_shard {
        (diag_card, 0)
    } else {
        (0, diag_card)
    };
    let mut diag_sums = 0;
    if expected.is_none() {
        diag_sums = 1;
        let sums_tmp = q.tmp_dir.join("SHA256SUMS.txt");
        if fetch_url(&format!("{}/SHA256SUMS.txt", q.dir_url), q.local, &sums_tmp).is_ok() {
            diag_sums = 2;
            if let Ok(text) = std::fs::read_to_string(&sums_tmp) {
                diag_sums = 3;
                if let Ok(sha) = sha_from_sums(&text, q.asset) {
                    diag_sums = 4;
                    expected = Some(sha);
                }
            }
        }
    }
    Ok(ChecksumAnswer {
        sha: expected,
        diags: (diag_shard, diag_manifest, diag_sums),
    })
}

/// The G1 fetch-time verification keyring (spec 09 §4) — the single
/// owner's ([`tebako_signer::verification_keyring`]): the user's trusted
/// keyring + the TOFU pin store + the embedded first-party root + the
/// `TEBAKO_TRUSTED_ROOT` dev override. A trust-store failure is the
/// trust class (72); a plain read failure is io (74).
fn fetch_keyring(ctx: &Ctx) -> Result<Vec<u8>, ShimError> {
    tebako_signer::verification_keyring(&ctx.home).map_err(|e| {
        let code = match e {
            tebako_signer::SignerError::Trust(_) => EX_TEBAKO_TRUST,
            _ => EX_TEBAKO_IO,
        };
        ShimError::new(code, format!("cannot read the trusted keyring: {e}"))
    })
}

/// The named untrusted-signer refusal (exit 72) — spec 09 §4's shape;
/// the wording is the signer's single owner (the payload-install and
/// slice-fetch sites print the same remediation).
fn untrusted_signer(what: &str, keyid: &str) -> ShimError {
    ShimError::new(
        EX_TEBAKO_TRUST,
        tebako_signer::untrusted_signer_message(what, keyid),
    )
}

/// The keyid the retrieval ceremony asks the anchor for (spec 09 §10):
/// the entry's declared keyid, else the registry pin, else the
/// signature's issuer — the first matching the keyid grammar (16 hex).
fn pinned_keyid(issuer: &str, declared: Option<&str>, pin: Option<&str>) -> String {
    let grammar = |k: &str| k.len() == 16 && k.bytes().all(|b| b.is_ascii_hexdigit());
    [declared, pin, Some(issuer)]
        .into_iter()
        .flatten()
        .find(|k| grammar(k))
        .unwrap_or(issuer)
        .to_string()
}

/// The spec 09 §10 ceremony for a runtime fetch: fetch the pinned
/// signer's key from the trust-anchor channel, admit it ONLY through
/// the tamatebako root chain (never TOFU), and register it into the
/// trusted keyring. `Ok(None)` = offline (the pre-ceremony untrusted
/// outcome stands); the named `KeyRetrieval` failure journals
/// `event=key-retrieval-failed` and exits 72 (the trust class).
fn retrieve_runtime_signer(
    ctx: &Ctx,
    pinned_keyid: &str,
) -> Result<Option<tebako_signer::KeyRetrieval>, ShimError> {
    let base = ctx
        .env_get(tebako_signer::ANCHOR_BASE_ENV)
        .map(|v| v.trim().trim_end_matches('/').to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| tebako_signer::ANCHOR_BASE.to_string());
    let offline = offline_mode(ctx);
    let fetch = |url: &str| tebako_http::get(url).map_err(|e| e.to_string());
    match tebako_signer::retrieve_signer_key_with_base(
        &ctx.home,
        &base,
        pinned_keyid,
        offline,
        &fetch,
    ) {
        Ok(retrieval) => Ok(retrieval),
        Err(e) => {
            journal(
                &ctx.home,
                &format!("event=key-retrieval-failed keyid={pinned_keyid} reason={e}"),
            );
            fail(EX_TEBAKO_TRUST, e.to_string())
        }
    }
}

/// The G1 fetch-time verification context (spec 09 §4): the keyring this
/// fetch verifies against ([`fetch_keyring`]) plus the channel-3
/// registry signature pin (spec 09 §9) when the source came from a
/// registry. The keyring is interior-mutable: a spec 09 §10 retrieval
/// (possibly a fetch-plan worker thread, mid-plan) widens it in place
/// for the plan's remaining verifications.
struct FetchTrust {
    keyring: Mutex<Vec<u8>>,
    signer_pin: Option<String>,
}

impl FetchTrust {
    fn build(source: &RuntimeSource, ctx: &Ctx) -> Result<FetchTrust, ShimError> {
        Ok(FetchTrust {
            keyring: Mutex::new(fetch_keyring(ctx)?),
            signer_pin: source.signer_pin.clone(),
        })
    }

    /// Verify one detached-signature pair (spec 09 §4's strict rule +
    /// spec 09 §10's retrieval ceremony): Invalid → 71; an UNTRUSTED
    /// signer first tries the trust-anchor channel (the pinned identity
    /// leads — the entry's declared `signature.keyid`, else the registry
    /// pin, else the signature's issuer — admitted ONLY through the root
    /// chain, never TOFU) and re-verifies against the widened keyring; a
    /// still-untrusted signer → 72. Trusted → the declared keyid (the
    /// PRIMARY per spec 13 §2a) and the channel-3 registry pin re-assert
    /// — a mismatch is SignerKeyChanged, 72. Returns the resolved
    /// PRIMARY keyid of the verified signer.
    fn verify_detached(
        &self,
        ctx: &Ctx,
        what: &str,
        bytes: &[u8],
        asc: &[u8],
        declared_keyid: Option<&str>,
    ) -> Result<String, ShimError> {
        let mut retrieved = false;
        let issuer = loop {
            let outcome = {
                let keyring = self.keyring.lock().unwrap_or_else(|e| e.into_inner());
                tebako_signer::verify_detached_full(&keyring, bytes, asc).map_err(|e| {
                    ShimError::new(
                        EX_TEBAKO_SIGNATURE,
                        format!("cannot verify the signature on {what}: {e}"),
                    )
                })?
            };
            match outcome {
                tebako_signer::VerifyOutcome::Trusted(keyid) => break keyid,
                tebako_signer::VerifyOutcome::Untrusted(keyid) if !retrieved => {
                    retrieved = true;
                    match retrieve_runtime_signer(
                        ctx,
                        &pinned_keyid(&keyid, declared_keyid, self.signer_pin.as_deref()),
                    )? {
                        Some(retrieval) => {
                            journal(
                                &ctx.home,
                                &format!(
                                    "event=key-retrieval keyid={} fingerprint={} source={} basis={}",
                                    retrieval.keyid,
                                    retrieval.fingerprint,
                                    retrieval.source_url,
                                    retrieval.basis.journal_label()
                                ),
                            );
                            let mut slot = self.keyring.lock().unwrap_or_else(|e| e.into_inner());
                            *slot = fetch_keyring(ctx)?;
                        }
                        // Offline: the pre-ceremony outcome stands.
                        None => return Err(untrusted_signer(what, &keyid)),
                    }
                }
                tebako_signer::VerifyOutcome::Untrusted(keyid) => {
                    return Err(untrusted_signer(what, &keyid));
                }
                tebako_signer::VerifyOutcome::Invalid(keyid) => {
                    return fail(
                        EX_TEBAKO_SIGNATURE,
                        format!(
                            "invalid signature on {what}{} — refusing to install or execute\n  the download was deleted; the cache was not touched",
                            keyid.map(|k| format!(" (issuer {k})")).unwrap_or_default()
                        ),
                    );
                }
            }
        };
        let primary = {
            let keyring = self.keyring.lock().unwrap_or_else(|e| e.into_inner());
            tebako_signer::primary_keyid_of(&keyring, &issuer)
                .map_err(|e| {
                    ShimError::new(
                        EX_TEBAKO_SIGNATURE,
                        format!("cannot resolve the signer of {what}: {e}"),
                    )
                })?
                .unwrap_or_else(|| issuer.clone())
        };
        // The entry pin (spec 13 §2a) and the channel-3 registry pin
        // (spec 09 §9) both name PRIMARY keyids; a signature issuing
        // from a signing SUBKEY resolves to its primary before the
        // compare.
        for (pin, origin) in [
            (declared_keyid, "the release index entry declares"),
            (self.signer_pin.as_deref(), "the registry pins"),
        ] {
            if let Some(want) = pin {
                let want = want.to_lowercase();
                if issuer != want && primary != want {
                    return fail(
                        EX_TEBAKO_TRUST,
                        format!(
                            "{what} is signed by {primary}, but {origin} {want} — the signer key changed; refusing to install or execute"
                        ),
                    );
                }
            }
        }
        Ok(primary)
    }

    /// The per-artifact leg (spec 09 §4): fetch the declared `.asc` (a
    /// DECLARED asc that does not fetch → 71) and verify the downloaded
    /// bytes BEFORE the sha256 check. Returns the verified signer's
    /// resolved PRIMARY keyid.
    // The params are the leg's distinct inputs (source, layout, names,
    // the declared signature) — a params struct would only relabel them
    // at the two call sites (the driver's spawn.rs carries the same
    // allow for the same reason).
    #[allow(clippy::too_many_arguments)]
    fn verify_asset(
        &self,
        ctx: &Ctx,
        dir_url: &str,
        local: bool,
        tmp_dir: &Path,
        asset_path: &Path,
        asset: &str,
        declared: &EntrySignature,
    ) -> Result<String, ShimError> {
        // The asc names an exact asset within the same release — a bare
        // file name, never a path (spec 13 §2a).
        if declared.asc.contains('/') || declared.asc.contains('\\') {
            return fail(
                EX_TEBAKO_MANIFEST,
                format!(
                    "the release index's signature.asc for {asset} (\"{}\") is not a bare asset name — the release is malformed",
                    declared.asc
                ),
            );
        }
        let asc_url = format!("{dir_url}/{}", declared.asc);
        let asc_tmp = tmp_dir.join(&declared.asc);
        if fetch_url(&asc_url, local, &asc_tmp).is_err() {
            return fail(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "the release index declares signature \"{}\" for {asset} but it did not fetch from {asc_url} — a declared signature that does not fetch is refused",
                    declared.asc
                ),
            );
        }
        let asc = std::fs::read(&asc_tmp).map_err(|e| {
            ShimError::new(
                EX_TEBAKO_IO,
                format!(
                    "cannot read the fetched signature {}: {e}",
                    asc_tmp.display()
                ),
            )
        })?;
        let bytes = std::fs::read(asset_path).map_err(|e| {
            ShimError::new(
                EX_TEBAKO_IO,
                format!("cannot read the downloaded {}: {e}", asset_path.display()),
            )
        })?;
        self.verify_detached(ctx, asset, &bytes, &asc, Some(&declared.keyid))
    }
}

/// What the shard-first index acquisition (spec 05 §2,)
/// consumed: the release-card text (a consumed shard NORMALIZED to the
/// one-entry array shape every card reader speaks — the store's cached
/// `manifest.json`, `release_index_entry`, `sha_from_manifest`), the
/// trust verdict of the consumed form, and which form served.
struct AcquiredIndex {
    text: String,
    trust: IndexTrust,
    from_shard: bool,
    /// The release directory the index form was actually read from (the
    /// candidate that won the sharded-tag probe); every later asset and
    /// sidecar URL rides THIS directory. `None` on the OCI arm (the
    /// fetch rides the OCI endpoints, not a release directory).
    dir_url: Option<String>,
}

/// The index-trust resolution + acquisition (spec 09 §4 + spec 05 §2's
/// shard-first order): the trust scan probes each form's detached `.asc`
/// in preference order — `<stem>.manifest.json` (per stem, new-era
/// first) → `manifest.json` → `SHA256SUMS.txt` — and the FIRST form
/// whose asc verifies over its served bytes is the consumed form, its
/// digests alone trusted from that point (strict: Invalid → 71, an
/// untrusted signer → 72). The shard's stem is dual-era (tebako#716's
/// era law, rule 3): the remote release's grammar era is unknowable
/// before the card is read, so `stems` carries the new-era spelling
/// first and the immutable old-era spelling second, each probed in turn.
/// An asc whose own body does not fetch skips the form; a verified but
/// triple-mismatched shard falls through to the next form with its URL
/// recorded for the failure message. With no verifiable form the
/// unsigned chain consumes a shard when it reads AND names the
/// requested identity triple, else the monolith; no readable card form
/// at all is the spec 18 C2 pre-era refusal (75) naming every URL tried.
#[allow(clippy::too_many_arguments)]
fn acquire_index(
    trust: &FetchTrust,
    ctx: &Ctx,
    dir_urls: &[String],
    local: bool,
    stems: &[String],
    engine: &str,
    lang_version: &str,
    tebako_version: &str,
    platform: &str,
    runtime_ref: &str,
    tmp_dir: &Path,
) -> Result<AcquiredIndex, ShimError> {
    // The shard serves only when it names the requested identity triple
    // (spec 05 §2: a triple-mismatched shard is not this package's card).
    // The consumed text normalizes to the array shape at the boundary.
    let shard_card = |body: &[u8]| -> Option<String> {
        let body = String::from_utf8(body.to_vec()).ok()?;
        let card = format!("[{}]", body.trim_end());
        let parsed = tebako_json::parse(&card).ok()?;
        release_index_entry(&parsed, engine, lang_version, tebako_version, platform)?;
        Some(card)
    };
    // Why each probed shard was not consumed (recorded for the failure
    // message): a shard whose own asc proved it is not this package's
    // card is not reconsidered in the unsigned arm.
    let mut shard_notes: Vec<(String, String)> = Vec::new();
    let mut tried_urls: Vec<String> = Vec::new();

    for dir_url in dir_urls {
        let manifest_url = format!("{dir_url}/manifest.json");
        let fetch_opt = |name: &str| -> Option<Vec<u8>> {
            let tmp = tmp_dir.join(name);
            fetch_url(&format!("{dir_url}/{name}"), local, &tmp).ok()?;
            std::fs::read(&tmp).ok()
        };

        // The trust scan — the first TRUSTED form wins. The per-package shard
        // is probed under both era spellings, new-era first (tebako#716).
        for stem in stems {
            let shard_name = format!("{stem}.manifest.json");
            let shard_url = format!("{dir_url}/{shard_name}");
            tried_urls.push(shard_url.clone());
            if let Some(asc) = fetch_opt(&format!("{shard_name}.asc")) {
                match fetch_opt(&shard_name) {
                    Some(body) => {
                        let signer = trust.verify_detached(ctx, &shard_name, &body, &asc, None)?;
                        match shard_card(&body) {
                            Some(card) => {
                                return Ok(AcquiredIndex {
                                    text: card,
                                    trust: IndexTrust::VerifiedManifest(signer),
                                    from_shard: true,
                                    dir_url: Some(dir_url.clone()),
                                });
                            }
                            None => {
                                shard_notes.push((
                                    shard_url.clone(),
                                    format!(
                                        "the shard {shard_url} verified but names another identity triple"
                                    ),
                                ));
                            }
                        }
                    }
                    None => {
                        shard_notes.push((
                            shard_url.clone(),
                            format!("the shard's signature fetched but {shard_url} did not"),
                        ));
                    }
                }
            }
        }
        if let Some(asc) = fetch_opt("manifest.json.asc") {
            // A dangling asc over an unfetchable body is not a verified form
            // — the next form is probed.
            if let Some(body) = fetch_opt("manifest.json") {
                let signer = trust.verify_detached(ctx, "manifest.json", &body, &asc, None)?;
                let text = String::from_utf8(body).map_err(|e| {
                    ShimError::new(
                        EX_TEBAKO_MANIFEST,
                        format!("the verified manifest.json at {manifest_url} is not UTF-8: {e}"),
                    )
                })?;
                return Ok(AcquiredIndex {
                    text,
                    trust: IndexTrust::VerifiedManifest(signer),
                    from_shard: false,
                    dir_url: Some(dir_url.clone()),
                });
            }
        }
        if let Some(asc) = fetch_opt("SHA256SUMS.txt.asc") {
            if let Some(sums) = fetch_opt("SHA256SUMS.txt").and_then(|b| String::from_utf8(b).ok())
            {
                let signer =
                    trust.verify_detached(ctx, "SHA256SUMS.txt", sums.as_bytes(), &asc, None)?;
                return Ok(AcquiredIndex {
                    text: String::new(),
                    trust: IndexTrust::VerifiedSums { text: sums, signer },
                    from_shard: false,
                    dir_url: Some(dir_url.clone()),
                });
            }
        }

        // The unsigned chain (the pre-signing keep-forever line): each
        // stem's shard first (new-era before old-era), the monolith next — a
        // skipped shard (its own asc proved it is not this package's card)
        // is not reconsidered here.
        for stem in stems {
            let shard_name = format!("{stem}.manifest.json");
            let shard_url = format!("{dir_url}/{shard_name}");
            if shard_notes.iter().any(|(url, _)| url == &shard_url) {
                continue;
            }
            if let Some(body) = fetch_opt(&shard_name) {
                match shard_card(&body) {
                    Some(card) => {
                        return Ok(AcquiredIndex {
                            text: card,
                            trust: IndexTrust::Unverified,
                            from_shard: true,
                            dir_url: Some(dir_url.clone()),
                        });
                    }
                    None => {
                        shard_notes.push((
                            shard_url.clone(),
                            format!(
                                "the shard {shard_url} does not name the requested identity triple ({engine}_version={lang_version} tebako_version={tebako_version} platform={platform})"
                            ),
                        ));
                    }
                }
            }
        }
        if let Some(bytes) = fetch_opt("manifest.json") {
            tried_urls.push(manifest_url.clone());
            if let Ok(text) = String::from_utf8(bytes) {
                return Ok(AcquiredIndex {
                    text,
                    trust: IndexTrust::Unverified,
                    from_shard: false,
                    dir_url: Some(dir_url.clone()),
                });
            }
        } else {
            tried_urls.push(manifest_url.clone());
        }
    }
    let tried = tried_urls.join("\n         ");
    let mut msg = format!(
        "runtime \"{runtime_ref}\" is pre-era — no readable release index for it\n  tried: {tried}\n  the release was built by a pre-contract factory; rebuild it with the current tebako-runtime-ruby, or pin a runtime that declares its contract"
    );
    for (_, note) in &shard_notes {
        msg.push_str(&format!("\n  shard: {note}"));
    }
    fail(EX_TEBAKO_CONTRACT, msg)
}
/// The runtime plan commit closures' report channel (the closures run
/// on the pipeline's worker threads): the verified signers (the audit
/// journal's `signer=` list) and the FIRST precise named error — the
/// pipeline's own [`ResolveError`] is only the cancel marker; this
/// error's exit code rides back verbatim.
#[derive(Default)]
struct RuntimePlanSink {
    signers: Mutex<Vec<String>>,
    error: Mutex<Option<ShimError>>,
}

impl RuntimePlanSink {
    fn add_signer(&self, keyid: String) {
        self.signers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(keyid);
    }

    fn fail(&self, e: ShimError) -> ResolveError {
        let mut slot = self.error.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some(e);
        }
        drop(slot);
        ResolveError::Commit {
            reason: "the runtime's install commit failed".to_string(),
        }
    }

    fn take_error(&self) -> Option<ShimError> {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    fn signers(&self) -> Vec<String> {
        self.signers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

/// The fetch plan's transport/integrity failures as the shim's named
/// codes — the sequential download path's exact refusal shapes.
fn map_runtime_plan(e: ResolveError) -> ShimError {
    match e {
        ResolveError::Sha256Mismatch {
            origin,
            expected,
            actual,
        } => ShimError::new(
            EX_TEBAKO_SHA,
            format!(
                "SHA256 mismatch for downloaded runtime {origin} — refusing to install or execute\n  expected: {expected} (from the release index)\n  actual:   {actual}\n  the download was deleted; the cache was not touched"
            ),
        ),
        ResolveError::NotFound { origin } | ResolveError::DownloadFailed { origin, .. } => {
            download_failed(&origin)
        }
        ResolveError::Offline { what } => ShimError::new(
            EX_TEBAKO_UNAVAILABLE,
            format!("cannot download {what}: TEBAKO_OFFLINE is set"),
        ),
        ResolveError::Commit { reason } => ShimError::new(EX_TEBAKO_IO, reason),
        other => ShimError::new(EX_TEBAKO_UNAVAILABLE, other.to_string()),
    }
}

/// The download failure refusal (exit 74) — the sequential path's text.
fn download_failed(url: &str) -> ShimError {
    ShimError::new(
        EX_TEBAKO_UNAVAILABLE,
        format!(
            "runtime download failed\n  url: {url}\n  downloads are in-process (ureq + rustls, webpki-roots) — check the network, or set\n  TEBAKO_RUNTIME_MIRROR to a reachable mirror, or TEBAKO_OFFLINE=1 for cache-only mode"
        ),
    )
}

/// One runtime facet (exe / env image / windows dll) as a fetch-plan
/// item (spec 05 §6): the artifact streams into the entry's staging
/// dir with its sha256 computed inline; the commit — on the worker,
/// overlapped with the plan's remaining streams — verifies the DECLARED
/// signature FIRST (spec 09 §4's order: invalid → 71, untrusted / pin
/// mismatch → 72), then the sha256 against the release index's
/// expectation (70, the sequential path's exact refusal text), then
/// publishes under `install_name` with the facet's permissions and
/// trust markers. The exe additionally writes the entry-level `sha256`
/// / `origin` markers.
#[allow(clippy::too_many_arguments)]
fn runtime_facet_item<'p>(
    dir_url: &'p str,
    local: bool,
    fetch_name: &str,
    install_name: &str,
    expected: &str,
    signature: Option<&'p EntrySignature>,
    trust: &'p FetchTrust,
    sink: &'p RuntimePlanSink,
    ctx: &'p Ctx,
    tmp_dir: &Path,
    resume_dir: &Path,
    executable: bool,
    entry_markers: bool,
    runtime_ref: &str,
) -> Result<FetchItem<'p>, ShimError> {
    let url = format!("{dir_url}/{fetch_name}");
    let reference = if local {
        Reference::File {
            path: url.clone(),
            sha256: None,
        }
    } else {
        Reference::parse(&url).map_err(|e| {
            ShimError::new(
                EX_TEBAKO_UNAVAILABLE,
                format!("runtime asset url {url}: {e}"),
            )
        })?
    };
    let expected = expected.to_lowercase();
    let resume_pin = expected.clone();
    let fetch_name = fetch_name.to_string();
    let display = fetch_name.clone();
    let install_name = install_name.to_string();
    let staging = tmp_dir.to_path_buf();
    let runtime_ref = runtime_ref.to_string();
    let commit = move |staged: &StagedArtifact| {
        if let Some(declared) = signature {
            match trust.verify_asset(
                ctx,
                dir_url,
                local,
                &staging,
                staged.tmp,
                &fetch_name,
                declared,
            ) {
                Ok(signer) => sink.add_signer(signer),
                Err(e) => return Err(sink.fail(e)),
            }
        }
        if expected != staged.sha256 {
            return Err(sink.fail(ShimError::new(
                EX_TEBAKO_SHA,
                format!(
                    "SHA256 mismatch for downloaded runtime {fetch_name} — refusing to install or execute\n  expected: {expected} (from the release index)\n  actual:   {}\n  the download was deleted; the cache was not touched",
                    staged.sha256
                ),
            )));
        }
        let dest = staging.join(&install_name);
        if let Err(e) = std::fs::rename(staged.tmp, &dest) {
            return Err(sink.fail(ShimError::new(
                EX_TEBAKO_IO,
                format!("cannot stage {}: {e}", dest.display()),
            )));
        }
        if executable {
            make_executable(&dest);
        } else {
            make_readonly(&dest);
        }
        // Trust markers (spec 05 §2's store grammar): the exe's are the
        // entry-level `sha256` / `origin`; a facet's name its own.
        let (sha_marker, origin_marker) = if entry_markers {
            (staging.join("sha256"), staging.join("origin"))
        } else {
            (
                staging.join(format!("{install_name}.sha256")),
                staging.join(format!("{install_name}.origin")),
            )
        };
        let _ = std::fs::write(sha_marker, format!("{}  {install_name}\n", staged.sha256));
        let _ = std::fs::write(
            origin_marker,
            format!(
                "runtime_ref={runtime_ref}\nurl={url}\nsha256={}\n",
                staged.sha256
            ),
        );
        Ok(CommitReport { line: None })
    };
    Ok(FetchItem {
        display,
        reference,
        // The sha compare rides the commit (AFTER the signature, spec
        // 09 §4's order) on the inline-computed digest — no item carries
        // the pipeline's pin. The resume anchor names and bounds the part
        // without moving the digest check ahead of the signature.
        sha256_pin: None,
        resume: (!local).then(|| ResumeAnchor {
            pin: resume_pin,
            dir: resume_dir.to_path_buf(),
        }),
        size_hint: None,
        tmp_dir: tmp_dir.to_path_buf(),
        registry_alias: None,
        oci_class: OciClass::Payload,
        lazy: false,
        commit: Box::new(commit),
    })
}

/// One coreutils `<sha256>  <file>` line's pin for `name` (a `*`
/// prefix rides along), None when no line names it.
fn bundle_sidecar_pin(body: &str, name: &str) -> Option<String> {
    for line in body.lines() {
        let mut parts = line.trim().splitn(2, char::is_whitespace);
        let (Some(sha), Some(file)) = (parts.next(), parts.next()) else {
            continue;
        };
        let file = file.trim().trim_start_matches('*');
        if file == name && sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(sha.to_ascii_lowercase());
        }
    }
    None
}

/// The plan item for a bundle-era shard (spec 36 §4): ONE fetch — the
/// `<stem>.tar.gz` — whose commit verifies the declared signature FIRST
/// (spec 09 §4's order), then the per-asset sidecar against the shard's
/// bundle pin, then the bundle's own sha256, then unpacks in-process
/// under the §2 member grammar (the shim's copy lives in
/// `runtime_bundle`, pinned by the same spec section as the cli's and
/// the bootstrap's) and stages the exact store layout the per-file path
/// produces: exe 0755 + the entry-level `sha256`/`origin` markers,
/// image/dll 0444 + their own facet markers. The `.origin` markers name
/// the bundle URL (the truthful source) with the member's own pin in
/// the sha256 line. The publish below is indistinguishable from a
/// per-file install.
#[allow(clippy::too_many_arguments)]
fn runtime_bundle_item<'p>(
    dir_url: &'p str,
    local: bool,
    bundle: &EntryBundle,
    members: Vec<runtime_bundle::ExpectedMember>,
    // (member name, install name, executable, entry-level markers) — one
    // per declared member, in declaration order.
    placements: Vec<(String, String, bool, bool)>,
    signature: Option<&'p EntrySignature>,
    trust: &'p FetchTrust,
    sink: &'p RuntimePlanSink,
    ctx: &'p Ctx,
    tmp_dir: &Path,
    resume_dir: &Path,
    runtime_ref: &str,
) -> Result<FetchItem<'p>, ShimError> {
    let url = format!("{dir_url}/{}", bundle.filename);
    let reference = if local {
        Reference::File {
            path: url.clone(),
            sha256: None,
        }
    } else {
        Reference::parse(&url).map_err(|e| {
            ShimError::new(
                EX_TEBAKO_UNAVAILABLE,
                format!("runtime asset url {url}: {e}"),
            )
        })?
    };
    let expected = bundle.sha256.to_lowercase();
    let resume_pin = expected.clone();
    let bundle_name = bundle.filename.clone();
    let display = bundle_name.clone();
    let size_hint = bundle.size_bytes;
    let staging = tmp_dir.to_path_buf();
    let runtime_ref = runtime_ref.to_string();
    let sidecar_url = format!("{url}.sha256");
    let commit = move |staged: &StagedArtifact| {
        // 1. The declared signature verifies FIRST (spec 09 §4).
        if let Some(declared) = signature {
            match trust.verify_asset(
                ctx,
                dir_url,
                local,
                &staging,
                staged.tmp,
                &bundle_name,
                declared,
            ) {
                Ok(signer) => sink.add_signer(signer),
                Err(e) => return Err(sink.fail(e)),
            }
        }
        // 2. The per-asset sidecar must exist and agree with the shard's
        //    pin (spec 36 §3): missing is the not-found class, a
        //    disagreement the integrity class (the release is
        //    inconsistent), named either way.
        let sidecar_tmp = staging.join(format!("{bundle_name}.sidecar"));
        if fetch_url(&sidecar_url, local, &sidecar_tmp).is_err() {
            return Err(sink.fail(ShimError::new(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "{sidecar_url}: not found — a shard declaring a bundle without its sidecar is an invalid publish; nothing was installed"
                ),
            )));
        }
        let sidecar_body = std::fs::read_to_string(&sidecar_tmp).unwrap_or_default();
        let _ = std::fs::remove_file(&sidecar_tmp);
        match bundle_sidecar_pin(&sidecar_body, &bundle_name) {
            None => {
                return Err(sink.fail(ShimError::new(
                    EX_TEBAKO_UNAVAILABLE,
                    format!(
                        "{sidecar_url} carries no pin for {bundle_name} — the release is incomplete; nothing was installed"
                    ),
                )));
            }
            Some(pin) if pin != expected => {
                return Err(sink.fail(ShimError::new(
                    EX_TEBAKO_SHA,
                    format!(
                        "{bundle_name}: the sidecar pins {pin} but the shard declares {expected} — the release is inconsistent; nothing was installed"
                    ),
                )));
            }
            _ => {}
        }
        // 3. The bundle's own sha256 compares, the unpack runs, and the
        //    members stage — the shared tail (the sha AFTER the
        //    signature, spec 09 §4's order; the item carries no
        //    pipeline pin).
        commit_bundle_tail(
            staged,
            &bundle_name,
            &expected,
            &members,
            &placements,
            &url,
            &runtime_ref,
            &staging,
            sink,
        )
    };
    Ok(FetchItem {
        display,
        reference,
        // The sha compare rides the commit (AFTER the signature, spec
        // 09 §4's order) on the inline-computed digest — no item carries
        // the pipeline's pin. The resume anchor names and bounds the part
        // without moving the digest check ahead of the signature.
        sha256_pin: None,
        resume: (!local).then(|| ResumeAnchor {
            pin: resume_pin,
            dir: resume_dir.to_path_buf(),
        }),
        size_hint,
        tmp_dir: tmp_dir.to_path_buf(),
        registry_alias: None,
        oci_class: OciClass::Payload,
        lazy: false,
        commit: Box::new(commit),
    })
}

/// The bundle commit's shared tail (spec 36 §4 — the git-host lane and
/// the spec 38 §5.4 OCI lane publish the same store entry): the
/// bundle's own sha256 against the shard pin (AFTER the signature —
/// spec 09 §4's order; the item carries no pipeline pin), the
/// in-process unpack under the §2 member grammar (the exact member set,
/// the per-member pins, the closing SHA256SUMS cross-check), and the
/// exact store staging the per-file path produces — exe 0755 + the
/// entry-level `sha256`/`origin` markers, image/dll 0444 + their own
/// facet markers. `origin_url` is the marker's `url=` line: the
/// composed asset URL on the git-host lane, the digest-pinned OCI
/// origin on the spec 38 §5.4 lane.
#[allow(clippy::too_many_arguments)]
fn commit_bundle_tail(
    staged: &StagedArtifact,
    bundle_name: &str,
    expected: &str,
    members: &[runtime_bundle::ExpectedMember],
    placements: &[(String, String, bool, bool)],
    origin_url: &str,
    runtime_ref: &str,
    staging: &Path,
    sink: &RuntimePlanSink,
) -> Result<CommitReport, ResolveError> {
    if expected != staged.sha256 {
        return Err(sink.fail(ShimError::new(
            EX_TEBAKO_SHA,
            format!(
                "SHA256 mismatch for downloaded runtime {bundle_name} — refusing to install or execute\n  expected: {expected} (from the release index)\n  actual:   {}\n  the download was deleted; the cache was not touched",
                staged.sha256
            ),
        )));
    }
    let unpacked = match runtime_bundle::unpack_bundle(staged.tmp, bundle_name, members, staging) {
        Ok(u) => u,
        Err(e) => return Err(sink.fail(e)),
    };
    for (member_name, install_name, executable, entry_markers) in placements {
        let Some(member) = unpacked.iter().find(|m| &m.name == member_name) else {
            continue;
        };
        let dest = staging.join(install_name);
        if let Err(e) = std::fs::rename(&member.path, &dest) {
            return Err(sink.fail(ShimError::new(
                EX_TEBAKO_IO,
                format!("cannot stage {}: {e}", dest.display()),
            )));
        }
        if *executable {
            make_executable(&dest);
        } else {
            make_readonly(&dest);
        }
        let (sha_marker, origin_marker) = if *entry_markers {
            (staging.join("sha256"), staging.join("origin"))
        } else {
            (
                staging.join(format!("{install_name}.sha256")),
                staging.join(format!("{install_name}.origin")),
            )
        };
        let _ = std::fs::write(sha_marker, format!("{}  {install_name}\n", member.sha256));
        let _ = std::fs::write(
            origin_marker,
            format!(
                "runtime_ref={runtime_ref}\nurl={origin_url}\nsha256={}\n",
                member.sha256
            ),
        );
    }
    Ok(CommitReport { line: None })
}

/// The OCI lane's index acquisition (spec 38 §5.4): the per-package
/// shard rides the bundle manifest's `org.tebako.runtime.shard`
/// annotation — one manifest read replaces the shard fetch of spec 36
/// §4 (a selector-less locator tags the bundle STEM, spec 38 §3's
/// rule). The consumed card normalizes to the one-entry array shape
/// every card reader speaks; the trust verdict is UNVERIFIED — no
/// index FORM signs over OCI: the bundle's declared signature (verified
/// against the staged bytes at commit) is the trust anchor, and the
/// unsigned rule (loud + journaled; refused under
/// `TEBAKO_REQUIRE_SIGNED=1`) applies verbatim. Two spec 38 §8
/// equivalences gate here, before a byte streams: the card must name
/// the requested identity triple and declare the bundle block (OCI
/// runtime distribution is bundle-era only — named, never a per-file
/// fallback), and the layer descriptor digest — which IS the bundle's
/// `.sha256` sidecar, spec 38 §3 — must agree with the shard's bundle
/// pin (70-class on a disagreement).
/// Returns the card readers' view plus the resolved bundle card (the
/// plan item's digest pin, size hint, and signature-sibling key).
#[allow(clippy::too_many_arguments)]
fn acquire_index_oci<T: Transport>(
    transport: &T,
    oci: &OciRuntimeSource,
    stem: &str,
    engine: &str,
    lang_version: &str,
    tebako_version: &str,
    platform: &str,
    runtime_ref: &str,
    alias: Option<&str>,
) -> Result<(AcquiredIndex, tebako_resolve::oci::RuntimeBundleCard), ShimError> {
    let tag = oci.tag.clone().unwrap_or_else(|| stem.to_string());
    let reference = Reference::Oci {
        host: oci.host.clone(),
        repo: oci.repo.clone(),
        tag: Some(tag),
        digest: oci.digest.clone(),
        sha256: oci.sha256.clone(),
    };
    let card = tebako_resolve::oci::resolve_runtime_bundle(transport, &reference, alias)
        .map_err(map_runtime_plan)?;
    let text = format!("[{}]", card.shard.trim_end());
    let parsed = tebako_json::parse(&text).map_err(|e| {
        ShimError::new(
            EX_TEBAKO_MANIFEST,
            format!(
                "runtime \"{runtime_ref}\": the OCI bundle manifest's shard annotation at {} is not JSON: {e}",
                card.origin
            ),
        )
    })?;
    let Some(entry) = release_index_entry(&parsed, engine, lang_version, tebako_version, platform)
    else {
        return fail(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "runtime \"{runtime_ref}\": the OCI bundle at {} names a different identity triple (need {engine}_version={lang_version} tebako_version={tebako_version} platform={platform}) — the tag resolved another runtime's publish",
                card.origin
            ),
        );
    };
    let bundle = entry_bundle(entry).ok_or_else(|| {
        ShimError::new(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "runtime \"{runtime_ref}\": the OCI-served shard at {} declares no bundle block — OCI runtime distribution is bundle-era only (spec 38 §5.4); per-file-era lines stay on their git-host releases",
                card.origin
            ),
        )
    })?;
    if !card.layer_sha256.eq_ignore_ascii_case(&bundle.sha256) {
        return fail(
            EX_TEBAKO_SHA,
            format!(
                "{}: the OCI layer descriptor pins {} but the shard declares {} — the release is inconsistent; nothing was installed",
                bundle.filename,
                card.layer_sha256,
                bundle.sha256
            ),
        );
    }
    Ok((
        AcquiredIndex {
            text,
            trust: IndexTrust::Unverified,
            from_shard: true,
            dir_url: None,
        },
        card,
    ))
}

/// The OCI signature fetch's failure as the shim's named codes: a
/// DECLARED signature whose sibling tag resolves nothing is refused 71
/// (spec 09 §4's declared-but-unfetchable rule — the git-host lane's,
/// verbatim); everything else keeps the fetch path's own mapping.
fn oci_signature_failure(bundle_name: &str, e: ResolveError) -> ShimError {
    match e {
        ResolveError::OciManifestNotFound { origin } => ShimError::new(
            EX_TEBAKO_SIGNATURE,
            format!(
                "the release index declares a signature for {bundle_name} but its OCI sibling tag did not resolve ({origin}) — a declared signature that does not fetch is refused"
            ),
        ),
        other => map_runtime_plan(other),
    }
}

/// The plan item for an OCI-served bundle (spec 38 §5.4): ONE stream —
/// the bundle layer — with the plan re-resolving the ALREADY-RESOLVED
/// manifest by digest (the tag's mutability never reaches the stream)
/// under the RuntimeBundle shape law. The commit verifies the declared
/// signature FIRST (spec 09 §4's order — the asc locator DERIVES from
/// the signed blob's digest, the `sha256-<hex>.asc` sibling tag of
/// spec 38 §3, its subject/keyid annotations cross-checked by the
/// adapter; a declared-but-unfetchable signature is refused 71 exactly
/// like the git-host lane), then rides the shared bundle tail — the
/// store entry it stages is indistinguishable from a git-host bundle
/// install, the origin markers excepted (they name the digest-pinned
/// OCI origin, spec 38 §5.5). The `.sha256` sidecar step of the
/// git-host commit has no OCI counterpart: the layer descriptor digest
/// IS the sidecar, cross-checked against the shard pin in
/// [`acquire_index_oci`] before the stream started.
#[allow(clippy::too_many_arguments)]
fn runtime_bundle_item_oci<'p, T: Transport + Sync>(
    transport: &'p T,
    oci: &OciRuntimeSource,
    card: &tebako_resolve::oci::RuntimeBundleCard,
    bundle: &EntryBundle,
    members: Vec<runtime_bundle::ExpectedMember>,
    placements: Vec<(String, String, bool, bool)>,
    signature: Option<&'p EntrySignature>,
    trust: &'p FetchTrust,
    sink: &'p RuntimePlanSink,
    ctx: &'p Ctx,
    tmp_dir: &Path,
    runtime_ref: &str,
    alias: Option<&'p str>,
) -> Result<FetchItem<'p>, ShimError> {
    let reference = Reference::Oci {
        host: oci.host.clone(),
        repo: oci.repo.clone(),
        tag: None,
        digest: Some(card.manifest_digest.clone()),
        sha256: None,
    };
    let expected = bundle.sha256.to_lowercase();
    let bundle_name = bundle.filename.clone();
    let display = bundle_name.clone();
    let size_hint = Some(card.layer_size);
    let staging = tmp_dir.to_path_buf();
    let runtime_ref = runtime_ref.to_string();
    let host = oci.host.clone();
    let repo = oci.repo.clone();
    let layer_hex = card.layer_sha256.clone();
    let commit = move |staged: &StagedArtifact| {
        // 1. The declared signature verifies FIRST (spec 09 §4's order).
        if let Some(declared) = signature {
            match tebako_resolve::oci::fetch_signature(
                transport,
                &host,
                &repo,
                &layer_hex,
                Some(&declared.keyid),
                alias,
            ) {
                Ok((asc, _sig_origin)) => {
                    let bytes = match std::fs::read(staged.tmp) {
                        Ok(bytes) => bytes,
                        Err(e) => {
                            return Err(sink.fail(ShimError::new(
                                EX_TEBAKO_IO,
                                format!("cannot read the downloaded {}: {e}", staged.tmp.display()),
                            )))
                        }
                    };
                    match trust.verify_detached(
                        ctx,
                        &bundle_name,
                        &bytes,
                        &asc,
                        Some(&declared.keyid),
                    ) {
                        Ok(signer) => sink.add_signer(signer),
                        Err(e) => return Err(sink.fail(e)),
                    }
                }
                Err(e) => return Err(sink.fail(oci_signature_failure(&bundle_name, e))),
            }
        }
        // 2. The sidecar equivalence ran before the stream (the layer
        //    descriptor digest IS the `.sha256` sidecar, spec 38 §3);
        //    the shared tail compares, unpacks, and stages.
        commit_bundle_tail(
            staged,
            &bundle_name,
            &expected,
            &members,
            &placements,
            staged.origin,
            &runtime_ref,
            &staging,
            sink,
        )
    };
    Ok(FetchItem {
        display,
        reference,
        // The sha compare rides the commit (AFTER the signature, spec
        // 09 §4's order) on the inline-computed digest — no item carries
        // the pipeline's pin.
        sha256_pin: None,
        resume: None,
        size_hint,
        tmp_dir: tmp_dir.to_path_buf(),
        registry_alias: alias.map(str::to_string),
        oci_class: OciClass::RuntimeBundle,
        lazy: false,
        commit: Box::new(commit),
    })
}

/// What the staging step produced: a fresh install (the staged names)
/// or the discovery that another installer published the entry under
/// the flowed spelling while the index was being fetched (use the
/// cache as-is).
enum StageOutcome {
    Raced {
        asset: String,
        image_asset: String,
    },
    Installed {
        has_image: bool,
        asset: String,
        image_asset: String,
    },
}

// ---------------------------------------------------------------------
// the LAZY_SEEDING install (spec 39 §7)
// ---------------------------------------------------------------------

/// The blksum sidecar fetch's three answers (spec 39 §7): the
/// document, the loud-eager-fallback signal (404 / no such file), or
/// the named transport failure (69 — never a fallback).
enum SidecarAnswer {
    Document(Vec<u8>),
    Missing,
    Failed(String),
}

/// Fetch the blksum sidecar with fetch_url's retry discipline, the
/// classes kept apart (a 404 is not a transport failure).
fn fetch_sidecar(url: &str, local: bool) -> SidecarAnswer {
    if local {
        return match std::fs::read(Path::new(url)) {
            Ok(bytes) => SidecarAnswer::Document(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => SidecarAnswer::Missing,
            Err(e) => SidecarAnswer::Failed(format!("{url}: {e}")),
        };
    }
    let mut attempts = 0;
    let mut throttles = 0;
    loop {
        match tebako_http::get(url) {
            Ok(bytes) => return SidecarAnswer::Document(bytes),
            Err(tebako_http::FetchError::IndexUnavailable(_)) => return SidecarAnswer::Missing,
            Err(tebako_http::FetchError::Throttled { retry_after, .. }) => {
                throttles += 1;
                if throttles >= tebako_http::THROTTLE_ROUNDS {
                    return SidecarAnswer::Failed(format!(
                        "{url}: still throttled after {} backoff rounds",
                        tebako_http::THROTTLE_ROUNDS
                    ));
                }
                let wait = tebako_http::throttle_backoff(throttles, retry_after);
                eprintln!(
                    "{}",
                    tebako_http::throttle_wait_message(url, wait, throttles)
                );
                std::thread::sleep(wait);
            }
            Err(e) => {
                attempts += 1;
                if attempts >= 3 {
                    return SidecarAnswer::Failed(format!("{url}: {e}"));
                }
            }
        }
    }
}

/// The lazy install's plan decision.
enum LazyPlan {
    /// No lazy install (the lazy mode is off, the release declares no
    /// image, or the bundle era carries the bytes — a bundle-declaring
    /// shard WITHOUT the co-publish witness `per_file_assets: true`
    /// stays eager by construction, spec 39 §7 / spec 36 §3).
    Eager,
    /// The lazy mode is on but the release cannot serve it — the LOUD
    /// eager fallback (spec 39 §7): the image item reverts to the
    /// ordinary facet fetch — on a bundle-era line, to the BUNDLE fetch
    /// (the eager default on bundle-era lines stays the bundle fetch);
    /// the journal carries the reason.
    Fallback(&'static str),
    /// Install lazily: the plan item writes this seed descriptor and
    /// the already-fetched, already-pinned blksum sidecar (the cache
    /// the mount-open would otherwise GET inside the exec — spec 39
    /// §3's cached-blksum arm).
    Lazy(Box<tpkg::lazy::LazySeed>, Vec<u8>),
}

impl LazyPlan {
    /// The ENGAGED arm (spec 39 §7): the seed-descriptor install. Eager
    /// and the loud Fallback both leave the era's default fetch in place
    /// — on bundle-era lines that default IS the bundle fetch.
    fn engaged(&self) -> bool {
        matches!(self, LazyPlan::Lazy(..))
    }
}

/// The bundle-era lazy gate (spec 39 §7, the co-publish witness of spec
/// 36 §3 — runtime-manifest MINOR 2): the lazy arm evaluates BEFORE the
/// spec 36 §4 era branch. The arm engages on the opt-in AND — on a
/// bundle-declaring shard — ONLY when the shard also carries the witness
/// (the exe/image/dll are then served standalone by construction); a
/// bundle-declaring shard without the witness stays eager by
/// construction (its one tar fetch IS the runtime).
fn lazy_arm_engages(lazy_opt_in: bool, bundle_declared: bool, per_file_assets: bool) -> bool {
    lazy_opt_in && (!bundle_declared || per_file_assets)
}

/// The LAZY_SEEDING plan item (spec 39 §7/§9): no image bytes stream —
/// the commit writes the prefetched, pin-verified blksum sidecar cache
/// and then the seed descriptor (the descriptor's rename into the entry
/// is the lazy install's commit point, the exe install's flock covering
/// it — the cache lands FIRST so the commit point never names a seed
/// whose sidecar is missing). The progress line is spec 39 §7's
/// verbatim.
fn runtime_lazy_image_item(
    image_asset: &str,
    seed: &tpkg::lazy::LazySeed,
    sidecar: &[u8],
    tmp_dir: &Path,
) -> FetchItem<'static> {
    let staging = tmp_dir.to_path_buf();
    let image_base = image_asset.to_string();
    let display = image_base.clone();
    let line = format!(
        "runtime env image {image_asset} ({}) — lazy: seeding on demand, sealing in background",
        tebako_term::human_bytes(seed.size_bytes)
    );
    let descriptor = seed.clone();
    let blksum = sidecar.to_vec();
    let reference = Reference::parse(&seed.source).unwrap_or_else(|_| Reference::File {
        path: seed.source.clone(),
        sha256: None,
    });
    let commit = move |_staged: &StagedArtifact| {
        tpkg::lazy::write_blksum_cache(&staging, &image_base, &blksum).map_err(|e| {
            ResolveError::Commit {
                reason: format!("cannot stage the blksum cache for {image_base}: {e}"),
            }
        })?;
        tpkg::lazy::write_descriptor(&staging, &image_base, &descriptor).map_err(|e| {
            ResolveError::Commit {
                reason: format!("cannot stage the lazy seed descriptor for {image_base}: {e}"),
            }
        })?;
        Ok(CommitReport { line: Some(line) })
    };
    FetchItem {
        display,
        reference,
        sha256_pin: Some(seed.sha256.clone()),
        resume: None,
        size_hint: Some(seed.size_bytes),
        tmp_dir: tmp_dir.to_path_buf(),
        registry_alias: None,
        oci_class: OciClass::Payload,
        lazy: true,
        commit: Box::new(commit),
    }
}

/// Download the preferred runtime into the shared cache with the
/// bootstrap's install discipline: per-entry flock (120 s), re-check
/// under the lock, tmp staging, sha256-verified, tmp + rename publish,
/// trust markers, read-only image. The transport is the fetch seam (the
/// OCI lane's manifest/blob GETs ride it; the git-host lane's buffered
/// reads stay tebako-http's, unchanged).
fn download_runtime<T: Transport + Sync>(
    transport: &T,
    engine: &str,
    pref: &RuntimePref,
    source: &RuntimeSource,
    cfg: &config::UserConfig,
    ctx: &Ctx,
) -> Result<CachedRuntime, ShimError> {
    let platform = platform_string();
    let entry = format!("{engine}-{}-{}-{platform}", pref.version, pref.tebako);
    let runtime_ref = format!("{engine}@{};tebako={};image", pref.version, pref.tebako);
    let root = ctx.home.clone();
    let entry_dir = root.join("runtimes").join(&entry);
    // The entry's own cached release index flows the asset spellings
    // verbatim when it names this identity (spec 05 §2 SSOT; tebako#456
    // — the factory publishes windows exe assets SUFFIX-LESS); the
    // pre-identity fallback synthesizes `{name}.exe` / `{name}.tfs`.
    // The fetch lands the FULL row only (spec 05 §5): a lean-pinned
    // payload refuses before this path (the lean env image is its own
    // runtime row the factories publish beside the full one; fetching it
    // lands with the factory work).
    let (asset, image_asset) = entry_asset_names(
        &entry_dir,
        engine,
        &pref.version,
        &pref.tebako,
        platform,
        RuntimeProfile::Full,
    );
    let exe_path = entry_dir.join(&asset);

    if file_exists(&exe_path) {
        // Raced with another installer; use the cache.
        return Ok(CachedRuntime {
            engine: engine.to_string(),
            lang_version: pref.version.clone(),
            tebako_version: pref.tebako.clone(),
            dir: entry_dir.clone(),
            exe: exe_path,
            image: entry_dir
                .join(&image_asset)
                .is_file()
                .then(|| entry_dir.join(&image_asset)),
            lazy: cached_lazy(&entry_dir, &image_asset),
            abi: entry_meta(&entry_dir, &asset, "abi"),
            implementation: entry_meta(&entry_dir, &asset, "implementation"),
            language_version: entry_meta(&entry_dir, &asset, "language_version"),
            capabilities: entry_capabilities(&entry_dir, &asset),
            profile: RuntimeProfile::Full,
        });
    }

    let base = skip_file_scheme(&source.base).to_string();
    // An OCI source never rides the local-file fast paths (its display
    // base carries no http prefix by construction — the guard is what
    // keeps that truthful).
    let local = source.oci.is_none() && base_is_local(&source.base);
    // The release tag every fetch of this download rides (spec 05 §2):
    // channel 3 pins the registry-named tag; the other channels ride the
    // pick's own tebako line (the factory's `v<tebako>` convention).
    let tag = source.tag_for(&pref.tebako);
    // The asset-URL directory (spec 37 §8): the per-service infix rides
    // the source — GitLab's `/-/releases/<tag>/downloads/<asset>` shape
    // composes exactly here, never by string-munging base or tag. An
    // OCI source names no asset directory — the locator's display
    // spelling stands in for the diagnostics that compose below it
    // (the OCI fetch rides the manifest/blob endpoints, never this).
    let dir_url = match &source.oci {
        Some(oci) => format!("tfs+oci://{}/{}", oci.host, oci.repo),
        None => release_dir_url(&base, &tag, source.asset_infix),
    };
    // The era-ordered release directories (tebako-runtime-ruby#464): a
    // sharded factory has no assets under the monolithic tag. The index
    // acquisition probes them in order and returns the winning one; the
    // OCI arm keeps its single display spelling.
    let candidate_urls = if source.oci.is_some() {
        vec![dir_url.clone()]
    } else {
        release_dir_urls(
            &base,
            source.tag.as_deref(),
            source.asset_infix,
            engine,
            &pref.tebako,
            &pref.version,
        )
    };

    if offline_mode(ctx) {
        return fail(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "cannot resolve runtime \"{runtime_ref}\": not present in the cache and TEBAKO_OFFLINE is set\n  cache entry: {}\n  unset TEBAKO_OFFLINE, or set TEBAKO_RUNTIME_MIRROR to a reachable mirror",
                entry_dir.display()
            ),
        );
    }

    let locks = root.join("locks");
    for dir in [&locks, &root.join("tmp"), &root.join("runtimes")] {
        std::fs::create_dir_all(dir).map_err(|e| {
            ShimError::new(
                EX_TEBAKO_IO,
                format!(
                    "cannot create tebako cache directories under {}: {e}",
                    dir.display()
                ),
            )
        })?;
    }
    let lock_path = locks.join(format!("{entry}.lock"));
    let lock = flock_acquire(&lock_path, LOCK_TIMEOUT_MS).map_err(|e| {
        if e.kind() == std::io::ErrorKind::TimedOut {
            ShimError::new(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "timed out after {}s waiting for another tebako process to finish installing \"{runtime_ref}\"\n  lock: {}\n  if no other tebako process is running, remove the stale lock file",
                    LOCK_TIMEOUT_MS / 1000,
                    lock_path.display()
                ),
            )
        } else {
            ShimError::new(
                EX_TEBAKO_IO,
                format!("cannot acquire install lock {}: {e}", lock_path.display()),
            )
        }
    })?;

    // re-check under the lock: another process may have installed it.
    if file_exists(&exe_path) {
        lock_release(lock);
        return Ok(CachedRuntime {
            engine: engine.to_string(),
            lang_version: pref.version.clone(),
            tebako_version: pref.tebako.clone(),
            dir: entry_dir.clone(),
            exe: exe_path,
            image: entry_dir
                .join(&image_asset)
                .is_file()
                .then(|| entry_dir.join(&image_asset)),
            lazy: cached_lazy(&entry_dir, &image_asset),
            abi: entry_meta(&entry_dir, &asset, "abi"),
            implementation: entry_meta(&entry_dir, &asset, "implementation"),
            language_version: entry_meta(&entry_dir, &asset, "language_version"),
            capabilities: entry_capabilities(&entry_dir, &asset),
            profile: RuntimeProfile::Full,
        });
    }

    let tmp_dir = root
        .join("tmp")
        .join(format!("{entry}.{}", std::process::id()));
    // The resume parts live outside the per-process staging dir (which
    // is dropped on failure and renamed into the entry on success), so
    // an interrupted download's bytes survive to the next run.
    let resume_dir = root.join("tmp").join(format!("{entry}.resume"));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    let result = std::fs::create_dir(&tmp_dir).map_err(|e| {
        ShimError::new(
            EX_TEBAKO_IO,
            format!("cannot create {}: {e}", tmp_dir.display()),
        )
    });
    let fallback_asset = asset.clone();
    let fallback_image = image_asset.clone();
    let result: Result<StageOutcome, ShimError> = result.and_then(|()| {
        // spec 18 C2: the release card gates BEFORE any asset download —
        // a contract refusal never downloads a byte of the runtime. The
        // card's acquisition is spec 05 §2's shard-first order (roadmap
        // 85): the per-package shard `<stem>.manifest.json`, then the
        // manifest.json monolith — the trust scan (G1, spec 09 §4)
        // verifies each form's detached asc BEFORE its bytes are
        // consumed, and no readable card form is the pre-era signal (75)
        // stem: a registry pick FLOWS the row's declared artifact stem
        // verbatim (tebako#716 — the name segment is the factory's
        // distribution identity: its `implementation` when it ships
        // flavors, else the engine; consumers never recompose it, so the
        // probe is exact in either era). The registry-less channels
        // synthesize dual-era (era law rule 3): the remote release's
        // grammar era is unknowable before the card is read, so the
        // new-era spelling probes first and the immutable old-era
        // spelling follows; the segment is the engine there — right by
        // construction on the ruby default base, and the loud tried-URLs
        // error diagnoses a non-ruby engine pinned registry-less.
        let stems: Vec<String> = match source
            .artifact_stem
            .as_ref()
            .filter(|s| s.starts_with("tebako-runtime-"))
        {
            Some(stem) => vec![stem.clone()],
            None => vec![
                format!("tebako-runtime-{}-{engine}-{}-{platform}", pref.tebako, pref.version),
                format!("tebako-runtime-{}-{}-{platform}", pref.tebako, pref.version),
            ],
        };
        let trust = FetchTrust::build(source, ctx)?;
        // spec 38 §5.4: an OCI source's index is the bundle manifest's
        // shard annotation — one manifest read (gated by the identity
        // triple, the bundle-era rule, and the sidecar-equivalence)
        // replaces the shard/sidecar fetches; everything downstream of
        // the card rides spec 36 §4 VERBATIM. The OCI lane opened after
        // the tebako#716 grammar change (spec 38 §7: pre-#716 lines never
        // publish to OCI) — the selector-less default tag composes the
        // NEW-era stem only.
        let (acquired, oci_card) = match &source.oci {
            Some(oci) => {
                let (acquired, card) = acquire_index_oci(
                    transport,
                    oci,
                    &stems[0],
                    engine,
                    &pref.version,
                    &pref.tebako,
                    platform,
                    &runtime_ref,
                    source.registry.as_ref().and_then(|b| b.alias.as_deref()),
                )?;
                (acquired, Some(card))
            }
            None => (
                acquire_index(
                    &trust,
                    ctx,
                    &candidate_urls,
                    local,
                    &stems,
                    engine,
                    &pref.version,
                    &pref.tebako,
                    platform,
                    &runtime_ref,
                    &tmp_dir,
                )?,
                None,
            ),
        };
        // Every later asset / sidecar / signature URL rides the directory
        // whose index form actually verified.
        let dir_url = acquired.dir_url.clone().unwrap_or_else(|| dir_url.clone());
        let from_shard = acquired.from_shard;
        let index_trust = acquired.trust;
        let manifest_text = acquired.text;
        if from_shard {
            // The store's cached card keeps the array shape every card
            // reader speaks (entry_asset_names / entry_meta / the
            // contract re-reads parse manifest.json as an array); the
            // raw shard file is not part of the store entry.
            let _ = std::fs::write(tmp_dir.join("manifest.json"), &manifest_text);
            for stem in &stems {
                let _ = std::fs::remove_file(tmp_dir.join(format!("{stem}.manifest.json")));
            }
        }
        // The entry's `filename` is the ONLY authoritative asset
        // spelling (spec 05 §2 SSOT; tebako#456): match the identity
        // triple (`tebako_version` + `{engine}_version` + `platform`)
        // and flow `filename` / `image.filename` verbatim; the
        // pre-identity fallback keeps the synthesized spelling.
        let parsed = tebako_json::parse(&manifest_text).ok();
        let entry_match = parsed
            .as_ref()
            .and_then(|m| release_index_entry(m, engine, &pref.version, &pref.tebako, platform));
        let asset = entry_match
            .and_then(|e| entry_filename(e, None))
            .unwrap_or(fallback_asset);
        let image_asset = entry_match
            .and_then(|e| entry_filename(e, Some("image")))
            .unwrap_or(fallback_image);
        // Late re-check under the flowed spelling: another installer may
        // have published the entry while the index was being fetched.
        if file_exists(&entry_dir.join(&asset)) {
            return Ok(StageOutcome::Raced { asset, image_asset });
        }

        // The declared per-artifact signatures (spec 13 §2a): a PRESENT
        // but torn block is the named error — never a silent downgrade
        // to the unsigned rule.
        let declared_sig = |facet: Option<&str>| -> Result<Option<EntrySignature>, ShimError> {
            entry_match
                .map(|e| entry_signature(e, facet))
                .transpose()
                .map(Option::flatten)
                .map_err(|m| {
                    ShimError::new(
                        EX_TEBAKO_MANIFEST,
                        format!("runtime \"{runtime_ref}\": the release index's {m}"),
                    )
                })
        };
        let exe_sig = declared_sig(None)?;
        let image_sig = declared_sig(Some("image"))?;
        let dll_sig = declared_sig(Some("dll"))?;
        let bundle_sig = declared_sig(Some("bundle"))?;
        // The additive `bundle` block (spec 36 §3): present ⇒ the ONE
        // `<stem>.tar.gz` fetch below; absent ⇒ the per-file path,
        // forever. A torn block reads as absent (the facet rule) — the
        // per-file path then fails loud on a bundle-era release.
        let bundle = entry_match.and_then(entry_bundle);

        // The unsigned rule (spec 09 §4): no verified index form AND no
        // declared per-artifact signature — the pre-signing keep-forever
        // line. Loud + journaled on EVERY fetch; refused (71) under
        // TEBAKO_REQUIRE_SIGNED=1 — before a byte of the runtime moves.
        let any_declared =
            exe_sig.is_some() || image_sig.is_some() || dll_sig.is_some() || bundle_sig.is_some();
        if index_trust.signer().is_none() && !any_declared {
            if require_signed(ctx) {
                return fail(
                    EX_TEBAKO_SIGNATURE,
                    format!(
                        "runtime \"{runtime_ref}\" is unsigned — no signed release index form and no declared per-artifact signature — and TEBAKO_REQUIRE_SIGNED=1 is set: refusing to install or execute\n  unset TEBAKO_REQUIRE_SIGNED to accept the unsigned fetch (it is journaled), or pin a signed runtime release"
                    ),
                );
            }
            eprintln!(
                "tebako-shim: warning: runtime \"{runtime_ref}\" is unsigned — no verifiable signature on the release; the sha256 digest is the only integrity anchor"
            );
            journal(
                &ctx.home,
                &format!(
                    "event=unsigned-runtime-fetch runtime_ref={runtime_ref} base={} channel={}",
                    source.base, source.channel
                ),
            );
        }

        // The contract card rides the CONSUMED index form: a sums-only
        // verified fetch has no trusted card carrier — the spec 18 C2
        // refusal (75), never a card read from an unverified manifest.
        if matches!(index_trust, IndexTrust::VerifiedSums { .. }) {
            return fail(
                EX_TEBAKO_CONTRACT,
                format!(
                    "runtime \"{runtime_ref}\": only SHA256SUMS.txt verified — manifest.json is unsigned, so no trusted release contract card exists — refusing to install or execute\n  a conformant factory signs every index form; report the release"
                ),
            );
        }
        contract_gate(
            &runtime_ref,
            &manifest_text,
            &asset,
            engine,
            &pref.version,
            &pref.tebako,
            platform,
        )?;

        // executable
        let exe = expected_checksum(&ChecksumQuery {
            dir_url: &dir_url,
            local,
            asset: &asset,
            tmp_dir: &tmp_dir,
            index_text: &manifest_text,
            from_shard,
            trust: &index_trust,
        })?;
        let (diag_sh, diag_m, diag_s) = exe.diags;
        const DIAG: [&str; 5] = [
            "not tried",
            "download failed",
            "read failed",
            "no matching entry",
            "ok",
        ];
        let expected = exe.sha.ok_or_else(|| {
            // The shard diagnostic names BOTH era spellings (tebako#716 —
            // the acquisition probed new-era first, then old-era).
            let shard_tried = stems
                .iter()
                .map(|stem| format!("{dir_url}/{stem}.manifest.json ({})", DIAG[diag_sh]))
                .collect::<Vec<_>>()
                .join("\n         ");
            ShimError::new(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "no checksum for {asset} in the release\n  tried: {shard_tried}\n         {dir_url}/manifest.json ({})\n         {dir_url}/SHA256SUMS.txt ({})",
                    DIAG[diag_m], DIAG[diag_s]
                ),
            )
        })?;
        let mut signers: Vec<String> = index_trust
            .signer()
            .map(str::to_string)
            .into_iter()
            .collect();
        // image-era runtime image: same mirror/offline/verify rules —
        // when the release index carries it. The image is optional only
        // in an otherwise contract-complete release (an entry with the
        // contract set but no `image` key: the exe's embedded image
        // serves and it installs alone — the s14 sums-fallback shape).
        // The contract gate is the same one (the exe entry governs its
        // additive image too) — it ran above, before any download.
        let image = expected_checksum(&ChecksumQuery {
            dir_url: &dir_url,
            local,
            asset: &image_asset,
            tmp_dir: &tmp_dir,
            index_text: &manifest_text,
            from_shard,
            trust: &index_trust,
        })?;
        // windows dll-era runtimes (tebako-runtime-ruby#40): the exe
        // imports the ruby core DLL — the release manifest's additive
        // `dll` key names the asset and the PE name (`install_as`) it
        // installs under next to the exe (never the asset name: assets
        // are unique per leg, two same-ABI legs share the PE name). Same
        // mirror/offline/verify rules as the image, the same contract
        // gate (the exe entry governs its additive facets); a
        // contract-complete entry with no `dll` key installs the exe
        // alone (every POSIX release). The traversal check gates BEFORE
        // any download.
        let dll = entry_dll_from_index(&manifest_text, &asset);
        if let Some(facet) = &dll {
            if facet.install_as.contains('/') || facet.install_as.contains('\\') {
                return fail(
                    EX_TEBAKO_UNAVAILABLE,
                    format!(
                        "release manifest dll facet for {asset} carries an unusable install_as (\"{}\") — the PE name must be a bare file name — refusing to install or execute",
                        facet.install_as
                    ),
                );
            }
        }

        // The fetch pipeline (spec 05 §6): the runtime's artifacts stream
        // CONCURRENTLY into the entry's staging dir, each sha256 computed
        // inline; each artifact's commit (its worker, overlapped with the
        // remaining streams) verifies the DECLARED signature FIRST (spec
        // 09 §4's order), then the sha256 against the index's
        // expectation, then stages the bytes under the install name with
        // the facet's permissions and trust markers. Any failure cancels
        // the plan; the caller drops the staging dir — a partial install
        // never publishes.
        let sink = RuntimePlanSink::default();
        // The LAZY_SEEDING install (spec 39 §7): the mount-mode
        // resolution (TEBAKO_RUNTIME_LAZY over config `runtime_lazy` —
        // env wins per key, a malformed value is the named 65, the
        // default ON since §10's flip), the lazy arm
        // gated BEFORE the spec 36 §4 era branch — on a bundle-declaring
        // shard the arm engages ONLY with the shard's co-publish witness
        // (`per_file_assets: true`, spec 36 §3, runtime-manifest MINOR
        // 2: the exe/image/dll are then served standalone by
        // construction); a bundle-declaring shard without the witness
        // stays eager by construction (its one tar fetch IS the
        // runtime); the image declared, and the release index's
        // additive `image.blksum` row field anchoring the sidecar. A
        // missing row field or a missing sidecar is the LOUD eager
        // fallback (stderr + the journal) — on a bundle-era line it
        // lands on the BUNDLE fetch, never a per-file image fetch (the
        // eager default on bundle-era lines stays the bundle fetch); a
        // torn row field is the named error; a sidecar transport
        // failure is 69; a sidecar off its pin or off the image's
        // index sha is 70.
        let lazy_opt_in = tpkg::settings::resolve_runtime_lazy(
            ctx.env_get(
                tpkg::settings::RUNTIME_LAZY
                    .env
                    .expect("the RUNTIME_LAZY setting declares its env spelling"),
            )
            .map(str::to_string),
            cfg.runtime_lazy,
        )
        .map_err(|e| ShimError::new(EX_TEBAKO_MANIFEST, e.to_string()))?;
        let per_file_assets = entry_match.map(entry_per_file_assets).unwrap_or(false);
        let lazy_plan = if source.oci.is_some() {
            // spec 38 §5.4 is bundle-era only: OCI never serves the
            // per-file assets the lazy arm seeds from (no blksum
            // sidecar, no standalone image) — an opt-in falls back
            // loud, landing on the bundle fetch, exactly like a
            // blksum-less release (spec 39 §7). This cause is
            // host-independent, so it is named before the host gate.
            if lazy_opt_in {
                LazyPlan::Fallback("oci-bundle-era-only")
            } else {
                LazyPlan::Eager
            }
        } else if !tpkg::lazy::host_boot_reads_lazy() {
            // tebako#853: the fetch planner must not choose a wire this
            // host's boot tier cannot read. The windows materialize tier
            // extracts a host tree from the image FILE; a seeded entry
            // has none until a seal commits — so the opt-in degrades to
            // the loud eager fallback here, and the first run works.
            if lazy_opt_in {
                LazyPlan::Fallback("windows-materialize-tier")
            } else {
                LazyPlan::Eager
            }
        } else if lazy_arm_engages(lazy_opt_in, bundle.is_some(), per_file_assets) {
            match &image.sha {
                None => LazyPlan::Eager,
                Some(image_expected) => {
                    let blksum_row = entry_match
                        .map(entry_blksum)
                        .transpose()
                        .map_err(|m| {
                            ShimError::new(
                                EX_TEBAKO_MANIFEST,
                                format!("runtime \"{runtime_ref}\": the release index's {m}"),
                            )
                        })?
                        .flatten();
                    match blksum_row {
                        None => LazyPlan::Fallback("blksum-missing"),
                        Some(pin) => {
                            let sidecar_url = format!("{dir_url}/{}", pin.filename);
                            match fetch_sidecar(&sidecar_url, local) {
                                SidecarAnswer::Missing => LazyPlan::Fallback("blksum-missing"),
                                SidecarAnswer::Failed(why) => {
                                    return fail(
                                        EX_TEBAKO_UNAVAILABLE,
                                        format!(
                                            "cannot fetch the blksum sidecar for the lazy install of runtime \"{runtime_ref}\": {why}"
                                        ),
                                    );
                                }
                                SidecarAnswer::Document(bytes) => {
                                    let actual = tpkg::lazy::sha256_hex(&bytes);
                                    let pinned = pin.sha256.to_lowercase();
                                    if actual != pinned {
                                        return fail(
                                            EX_TEBAKO_SHA,
                                            format!(
                                                "{sidecar_url} hashes {actual} but the release index pins {pinned} — the release is inconsistent; nothing was installed"
                                            ),
                                        );
                                    }
                                    let text = std::str::from_utf8(&bytes).map_err(|_| {
                                        ShimError::new(
                                            EX_TEBAKO_MANIFEST,
                                            format!("{sidecar_url}: the blksum sidecar is not UTF-8"),
                                        )
                                    })?;
                                    let sum = tpkg::lazy::Blksum::parse(text).map_err(|e| {
                                        ShimError::new(
                                            e.exit_code() as u8,
                                            format!("{sidecar_url}: {e}"),
                                        )
                                    })?;
                                    let expected = image_expected.to_lowercase();
                                    if sum.sha256 != expected {
                                        return fail(
                                            EX_TEBAKO_SHA,
                                            format!(
                                                "{sidecar_url} pins the whole image at {} but the release index pins {expected} — the release is inconsistent; nothing was installed",
                                                sum.sha256
                                            ),
                                        );
                                    }
                                    LazyPlan::Lazy(
                                        Box::new(tpkg::lazy::LazySeed {
                                            // A local mirror composes a
                                            // bare path here; the seal's
                                            // fetcher speaks URLs (https,
                                            // loopback http, file://) —
                                            // spell the local source
                                            // file://, or the seal dies
                                            // on the grammar (never the
                                            // network).
                                            source: match std::path::Path::new(&format!(
                                                "{dir_url}/{image_asset}"
                                            ))
                                            .canonicalize()
                                            {
                                                Ok(p) if local => tebako_http::file_url(&p),
                                                _ => format!("{dir_url}/{image_asset}"),
                                            },
                                            sha256: sum.sha256.clone(),
                                            blksum_sha256: pinned,
                                            size_bytes: sum.size_bytes,
                                            group_count: sum.group_count(),
                                            // spec 39 §4: the release
                                            // card's boot set rides
                                            // into the descriptor so
                                            // the mount open prefetches
                                            // it from the store entry.
                                            startup: entry_match
                                                .map(entry_startup)
                                                .unwrap_or_default(),
                                        }),
                                        bytes,
                                    )
                                }
                            }
                        }
                    }
                }
            }
        } else {
            LazyPlan::Eager
        };
        if let LazyPlan::Fallback(reason) = &lazy_plan {
            // The eager default on bundle-era lines stays the bundle
            // fetch (spec 39 §7) — the loud line names what streams.
            if source.oci.is_some() {
                eprintln!(
                    "tebako-shim: warning: runtime \"{runtime_ref}\" cannot install lazily — OCI runtime distribution serves the bundle whole; fetching the release bundle whole (the loud eager fallback)"
                );
            } else {
                let eager = if bundle.is_some() {
                    "fetching the release bundle whole"
                } else {
                    "fetching the env image whole"
                };
                // tebako#853: the host-tier refusal names its own cause —
                // the release DOES serve the lazy wire here; this boot
                // tier just cannot read a seeded entry.
                let cause = if *reason == "windows-materialize-tier" {
                    "this host's boot tier extracts a host tree from the env image file, which a seeded entry does not have until it seals"
                } else {
                    "the release carries no blksum sidecar"
                };
                eprintln!(
                    "tebako-shim: warning: runtime \"{runtime_ref}\" cannot install lazily — {cause}; {eager} (the loud eager fallback)"
                );
            }
            journal(
                &ctx.home,
                &format!("event=lazy-fallback runtime_ref={runtime_ref} reason={reason}"),
            );
        }
        let has_image =
            image.sha.is_some() && !matches!(lazy_plan, LazyPlan::Lazy(..));
        // The era branch DOWNSTREAM of the lazy gate (spec 36 §4 / spec
        // 39 §7): the ONE bundle fetch proceeds exactly when the shard
        // declares a bundle AND the lazy arm did not engage — Eager
        // (the opt-in off, or the witness absent) or the loud Fallback
        // (the eager default on bundle-era lines stays the bundle
        // fetch). An ENGAGED arm takes the per-file path below on a
        // witnessed bundle line: the exe (+ the windows dll) fetch by
        // the shard's per-file pins and the image installs as the seed
        // descriptor — the bundle is never fetched.
        let items = if let Some(bundle) = bundle.as_ref().filter(|_| !lazy_plan.engaged()) {
            // The bundle era (spec 36 §4): ONE fetch — the
            // `<stem>.tar.gz` — carries the leg's bytes; its commit
            // verifies + unpacks + stages exactly the store layout the
            // per-file path produces. The expected member set flows from
            // the shard's own declarations (the per-member sha fields
            // pin the UNPACKED bytes, spec 36 §3).
            let mut members = vec![runtime_bundle::ExpectedMember {
                name: asset.clone(),
                sha256: expected.clone(),
            }];
            // (member name, install name, executable, entry-level markers)
            let mut placements = vec![(asset.clone(), asset.clone(), true, true)];
            if let Some(image_expected) = &image.sha {
                members.push(runtime_bundle::ExpectedMember {
                    name: image_asset.clone(),
                    sha256: image_expected.clone(),
                });
                placements.push((image_asset.clone(), image_asset.clone(), false, false));
            }
            if let Some(facet) = &dll {
                members.push(runtime_bundle::ExpectedMember {
                    name: facet.filename.clone(),
                    sha256: facet.sha256.clone(),
                });
                placements.push((facet.filename.clone(), facet.install_as.clone(), false, false));
            }
            vec![match (&source.oci, &oci_card) {
                (Some(oci), Some(card)) => runtime_bundle_item_oci(
                    transport,
                    oci,
                    card,
                    bundle,
                    members,
                    placements,
                    bundle_sig.as_ref(),
                    &trust,
                    &sink,
                    ctx,
                    &tmp_dir,
                    &runtime_ref,
                    source.registry.as_ref().and_then(|b| b.alias.as_deref()),
                )?,
                _ => runtime_bundle_item(
                    &dir_url,
                    local,
                    bundle,
                    members,
                    placements,
                    bundle_sig.as_ref(),
                    &trust,
                    &sink,
                    ctx,
                    &tmp_dir,
                    &resume_dir,
                    &runtime_ref,
                )?,
            }]
        } else {
            let mut items = vec![runtime_facet_item(
                &dir_url,
                local,
                &asset,
                &asset,
                &expected,
                exe_sig.as_ref(),
                &trust,
                &sink,
                ctx,
                &tmp_dir,
                &resume_dir,
                true,
                true,
                &runtime_ref,
            )?];
            if let Some(image_expected) = &image.sha {
                match &lazy_plan {
                    // The LAZY_SEEDING item: no image bytes stream —
                    // the commit writes the prefetched blksum cache and
                    // the seed descriptor (spec 39 §7).
                    LazyPlan::Lazy(seed, sidecar) => items.push(runtime_lazy_image_item(
                        &image_asset,
                        seed,
                        sidecar,
                        &tmp_dir,
                    )),
                    _ => items.push(runtime_facet_item(
                        &dir_url,
                        local,
                        &image_asset,
                        &image_asset,
                        image_expected,
                        image_sig.as_ref(),
                        &trust,
                        &sink,
                        ctx,
                        &tmp_dir,
                        &resume_dir,
                        false,
                        false,
                        &runtime_ref,
                    )?),
                }
            }
            if let Some(facet) = &dll {
                items.push(runtime_facet_item(
                    &dir_url,
                    local,
                    &facet.filename,
                    &facet.install_as,
                    &facet.sha256,
                    dll_sig.as_ref(),
                    &trust,
                    &sink,
                    ctx,
                    &tmp_dir,
                    &resume_dir,
                    false,
                    false,
                    &runtime_ref,
                )?);
            }
            items
        };
        let jobs = resolve_fetch_jobs(
            ctx.env_get(FETCH_JOBS_ENV).map(str::to_string),
            cfg.fetch_jobs,
        )
        .map_err(|e| ShimError::new(EX_TEBAKO_MANIFEST, e.to_string()))?;
        let progress = ProgressSet::stderr();
        let plan = execute_plan(
            transport,
            FetchPlan::new(format!("runtime {runtime_ref}"), items),
            jobs,
            Some(&progress),
        );
        // The commit's precise named error beats the plan's cancel
        // marker (its exit code is the refusal's own).
        if let Some(e) = sink.take_error() {
            return Err(e);
        }
        plan.map_err(map_runtime_plan)?;
        signers.extend(sink.signers());
        // spec 05 §2's journal rule: every download records the base, the
        // channel that supplied it, and the verification strength.
        if !signers.is_empty() {
            signers.sort();
            signers.dedup();
            journal(
                &ctx.home,
                &format!(
                    "event=runtime-fetch-verified runtime_ref={runtime_ref} base={} channel={} signer={}",
                    source.base,
                    source.channel,
                    signers.join(",")
                ),
            );
        }
        Ok(StageOutcome::Installed {
            has_image,
            asset,
            image_asset,
        })
    });

    match result {
        Ok(StageOutcome::Raced { asset, image_asset }) => {
            let _ = std::fs::remove_dir_all(&tmp_dir);
            let _ = std::fs::remove_dir_all(&resume_dir);
            lock_release(lock);
            Ok(CachedRuntime {
                engine: engine.to_string(),
                lang_version: pref.version.clone(),
                tebako_version: pref.tebako.clone(),
                exe: entry_dir.join(&asset),
                image: entry_dir
                    .join(&image_asset)
                    .is_file()
                    .then(|| entry_dir.join(&image_asset)),
                lazy: cached_lazy(&entry_dir, &image_asset),
                abi: entry_meta(&entry_dir, &asset, "abi"),
                implementation: entry_meta(&entry_dir, &asset, "implementation"),
                language_version: entry_meta(&entry_dir, &asset, "language_version"),
                capabilities: entry_capabilities(&entry_dir, &asset),
                profile: RuntimeProfile::Full,
                dir: entry_dir,
            })
        }
        Ok(StageOutcome::Installed {
            has_image,
            asset,
            image_asset,
        }) => {
            if file_exists(&entry_dir) {
                let _ = std::fs::remove_dir_all(&tmp_dir);
                lock_release(lock);
                return fail(
                    EX_TEBAKO_IO,
                    format!(
                        "cache entry {} exists but is incomplete (missing {asset})\n  remove that directory and run again",
                        entry_dir.display()
                    ),
                );
            }
            if let Err(e) = std::fs::rename(&tmp_dir, &entry_dir) {
                let _ = std::fs::remove_dir_all(&tmp_dir);
                lock_release(lock);
                return fail(
                    EX_TEBAKO_IO,
                    format!(
                        "cannot install runtime into the cache ({} -> {}): {e}",
                        tmp_dir.display(),
                        entry_dir.display()
                    ),
                );
            }
            let _ = std::fs::remove_dir_all(&resume_dir);
            lock_release(lock);
            Ok(CachedRuntime {
                engine: engine.to_string(),
                lang_version: pref.version.clone(),
                tebako_version: pref.tebako.clone(),
                exe: entry_dir.join(&asset),
                image: has_image.then(|| entry_dir.join(&image_asset)),
                lazy: cached_lazy(&entry_dir, &image_asset),
                abi: entry_meta(&entry_dir, &asset, "abi"),
                implementation: entry_meta(&entry_dir, &asset, "implementation"),
                language_version: entry_meta(&entry_dir, &asset, "language_version"),
                capabilities: entry_capabilities(&entry_dir, &asset),
                profile: RuntimeProfile::Full,
                dir: entry_dir,
            })
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&tmp_dir);
            lock_release(lock);
            Err(e)
        }
    }
}

// ---------------------------------------------------------------------
// unit tests: the per-engine download-source chain (spec 05 §2, #567)
// ---------------------------------------------------------------------

/// tebako#460 (spec 05 §4a + 04 §3a): run-time payload resolution by the
/// locked digest — the dep-mount arm of the composition spectrum.
///
/// The edge's `registry:` pin is a book ALIAS (spec 37 §3): the config
/// book resolves it to the one entry's reference (an unknown alias is the
/// named `UnknownRegistryAlias`), whose cached read names the rows. The
/// newest constraint-satisfying version's row carries the sha256 lock pin
/// and the release reference; the fetch rides `resolve_locked_slice`
/// (verify, then tmp+rename into the payload cache). OFFLINE answers
/// None — the caller keeps its cache-only refusal;
/// nothing-published-satisfies answers None likewise.
pub fn fetch_payload_by_lock(
    name: &str,
    constraint: &crate::versions::Constraint,
    registry_alias: &str,
    ctx: &Ctx,
) -> Result<Option<std::path::PathBuf>, ShimError> {
    use tebako_resolve::registry::PlatformSelection;
    if crate::regcache::offline(ctx) {
        return Ok(None);
    }
    let cfg = config::load_config(&ctx.home)?;
    let rows = cfg.registry_book_scoped(Some(registry_alias))?;
    let registry_reference = rows[0].entry.reference().to_string();
    let registry = crate::regcache::registry_for(&ctx.home, &registry_reference, ctx)?;
    let payload = match registry.payload(name) {
        Some(payload) => payload.clone(),
        None => {
            // tebako#1100 (spec 04 §2a): a miss in a registry carrying
            // packages: rows chases one bounded hop through the dispatch
            // cache; a chase miss keeps the caller's cache-only refusal.
            if registry.packages.is_empty() {
                return Ok(None);
            }
            let report =
                crate::regcache::chase(&ctx.home, &registry_reference, &registry, name, ctx)?;
            let hit = match report.hits().next() {
                Some((_, payload)) => payload.clone(),
                None => return Ok(None),
            };
            hit
        }
    };
    let host = tpkg::Platform::host();
    let _ = constraint;
    // The newest satisfying version whose platforms row COVERS the host
    // and carries a sha256 pin (the digest that decides — spec 04 §3a).
    let mut best: Option<(&str, String, String)> = None;
    for row in &payload.versions {
        if !constraint.matches(&row.version) || row.is_withdrawn() {
            continue;
        }
        let Ok(view) = row.resolve_variant(None) else {
            continue;
        };
        let Some(sel) = view.select(host) else {
            continue;
        };
        let (pin, release_ref) = match sel {
            PlatformSelection::Selected {
                sha256, release, ..
            } => (
                sha256.to_ascii_lowercase(),
                release.unwrap_or(row.release.r#ref.as_str()).to_string(),
            ),
            // Universal: pinned only when the release ref carries the
            // query pin; an unpinned universal answers None (no digest
            // to decide by — the cache-only refusal stays honest).
            PlatformSelection::Universal => match Reference::parse(&row.release.r#ref) {
                Ok(r) if r.sha256().is_some() => {
                    let p = r.sha256().unwrap();
                    (p.to_ascii_lowercase(), row.release.r#ref.clone())
                }
                _ => continue,
            },
        };
        let better = best
            .as_ref()
            .map(|(v, _, _)| {
                tpkg::versions::compare(&row.version, v) == std::cmp::Ordering::Greater
            })
            .unwrap_or(true);
        if better {
            best = Some((row.version.as_str(), pin, release_ref));
        }
    }
    let Some((version, pin, release_ref)) = best else {
        return Ok(None);
    };
    let cache = tebako_resolve::PayloadCache::with_root(&ctx.home);
    let reference = Reference::parse(&release_ref).map_err(|e| {
        ShimError::new(
            crate::EX_TEBAKO_MANIFEST,
            format!("registry row for {name} {version} does not parse: {e}"),
        )
    })?;
    let entry = tebako_resolve::resolve_locked_slice(&cache, name, version, &pin, &reference)
        .map_err(|e| {
            // A digest mismatch is a TRUST failure (the spec 18 S63
            // class), never an availability blur.
            let code = match &e {
                ResolveError::Sha256Mismatch { .. } => crate::EX_TEBAKO_SHA,
                _ => crate::EX_TEBAKO_UNAVAILABLE,
            };
            ShimError::new(
                code,
                format!("resolving {name} {version} by its locked digest: {e}"),
            )
        })?;
    // The dep-fetch half of the store's provenance (spec 37 §7): the
    // locked install names its source — the registry the alias resolved
    // to AND the artifact's origin — the same vocabulary the install
    // paths journal.
    journal(
        &ctx.home,
        &format!(
            "event=payload-installed name={name} version={version} sha256={} origin={} registry={registry_reference}",
            entry.sha256,
            entry.origin.as_deref().unwrap_or(""),
        ),
    );
    let image = ctx
        .home
        .join("payloads")
        .join(name)
        .join(format!("{version}.tfs"));
    let _ = entry;
    Ok(Some(image))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::UserConfig;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_home(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tebako-shim-runtime-test-{tag}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn test_ctx(home: &Path) -> Ctx {
        Ctx {
            home: home.to_path_buf(),
            cwd: home.to_path_buf(),
            env: std::collections::BTreeMap::new(),
        }
    }

    fn reqs(engine: &str, constraint: &str) -> RuntimeRequirements {
        RuntimeRequirements::one(RuntimeRequirement {
            engine: engine.to_string(),
            constraint: tpkg::Constraint::new(constraint).unwrap(),
            implementation: None,
            abi: None,
        })
    }

    /// A native-extension requirement (spec 05 §5): the abi line in
    /// force requires the implementation axis (the manifest validator's
    /// rule — the walk reads the mirror as authored).
    fn reqs_abi(
        engine: &str,
        constraint: &str,
        implementation: &str,
        abi: &str,
    ) -> RuntimeRequirements {
        RuntimeRequirements::one(RuntimeRequirement {
            engine: engine.to_string(),
            constraint: tpkg::Constraint::new(constraint).unwrap(),
            implementation: Some(implementation.to_string()),
            abi: Some(abi.to_string()),
        })
    }

    fn pref(version: &str, tebako: &str, source: Option<&str>) -> RuntimePref {
        RuntimePref {
            version: version.to_string(),
            tebako: tebako.to_string(),
            source: source.map(str::to_string),
        }
    }

    /// A committed runtime entry as a concurrent installer leaves it
    /// (exe + env image + the image's trust anchor — scan_entry's
    /// well-formedness rule).
    fn commit_fake_entry(home: &Path, engine: &str, lv: &str, tv: &str) {
        let platform = platform_string();
        let dir = home
            .join("runtimes")
            .join(format!("{engine}-{lv}-{tv}-{platform}"));
        std::fs::create_dir_all(&dir).unwrap();
        let (exe, image) = entry_asset_names(&dir, engine, lv, tv, platform, RuntimeProfile::Full);
        std::fs::write(dir.join(exe), b"fake exe").unwrap();
        std::fs::write(dir.join(&image), b"fake image").unwrap();
        std::fs::write(dir.join(format!("{image}.sha256")), "00  fake\n").unwrap();
    }

    /// tebako#1147 (packed-metanorma#1341): a resolve whose cache scan
    /// misses by a breath against a concurrent installer's commit must
    /// re-scan under the resolve lock and serve the committed entry —
    /// never probe the network for bytes that landed after the first
    /// scan. The loser parks on the resolve lock, the winner's commit
    /// lands, the lock releases, and the loser cache-hits without a
    /// single transport read.
    #[test]
    fn the_resolve_re_scan_under_lock_serves_the_concurrent_commit() {
        let home = temp_home("resolve-race-1147");
        let winner = acquire_resolve_lock(&home, "ruby").unwrap();
        let loser_reqs = reqs("ruby", ">= 3.3");
        let loser_ctx = test_ctx(&home);
        let loser = std::thread::spawn(move || {
            let mock = OciDistMock::new();
            let out = resolve_runtime_scoped(
                &mock,
                Some(&loser_reqs),
                None,
                None,
                RuntimeProfile::Full,
                true,
                &loser_ctx,
            );
            (out, mock.seen_len())
        });
        std::thread::sleep(std::time::Duration::from_millis(500));
        commit_fake_entry(&home, "ruby", "3.4.7", "2.8.86");
        drop(winner);
        let (out, seen) = loser.join().unwrap();
        assert_eq!(
            seen, 0,
            "the re-scan under the lock must serve without a network read"
        );
        match out {
            Ok(RuntimeResolution::Ready(rt)) => {
                assert_eq!(rt.lang_version, "3.4.7");
                assert_eq!(rt.tebako_version, "2.8.86");
            }
            other => panic!("expected the re-scan to cache-hit, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Write a registry file and return its `file://` ref.
    fn registry_ref(home: &Path, name: &str, yaml: &str) -> String {
        let path = home.join(name);
        std::fs::write(&path, yaml).unwrap();
        tebako_http::file_url(&path)
    }

    const OPENJDK_REGISTRY: &str = r#"
schema_version: 1
payloads:
  - name: tebako-runtime-openjdk
    kind: runtime
    engine: java
    implementation: temurin
    versions:
      - version: '21.0.11'
        platforms: universal
        release: {ref: 'tfs:github:tamatebako/tebako-runtime-openjdk:v2.5.0'}
      - version: '21.0.12'
        platforms: universal
        release: {ref: 'tfs:github:tamatebako/tebako-runtime-openjdk:v2.5.1'}
        signature: {keyid: 'efc3c250f7862a48', asc: 'openjdk-21.0.12-universal.tfs.asc'}
"#;

    #[test]
    fn config_source_wins_and_shadows_a_differing_mirror() {
        let home = temp_home("chain-source");
        let mut ctx = test_ctx(&home);
        ctx.env.insert(
            "TEBAKO_RUNTIME_MIRROR".to_string(),
            "https://mirror.invalid/releases".to_string(),
        );
        let p = pref(
            "21.0.12",
            "2.5.0",
            Some("https://pinned.example.com/releases"),
        );
        let cfg = UserConfig::default();
        let source = runtime_source(&reqs("java", ">= 21"), Some(&p), &cfg, &ctx, None).unwrap();
        assert_eq!(source.base, "https://pinned.example.com/releases");
        assert_eq!(source.channel, "config-source");
        assert_eq!(source.tag, None, "a bare base pin rides the tebako line");
        let journal = std::fs::read_to_string(home.join("journal.log")).unwrap();
        assert!(
            journal.contains("event=runtime-source-shadow engine=java"),
            "{journal}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_mirror_env_is_channel_2() {
        let home = temp_home("chain-mirror");
        let mut ctx = test_ctx(&home);
        ctx.env.insert(
            "TEBAKO_RUNTIME_MIRROR".to_string(),
            "https://mirror.invalid/releases".to_string(),
        );
        let p = pref("21.0.12", "2.5.0", None);
        let cfg = UserConfig::default();
        let source = runtime_source(&reqs("java", ">= 21"), Some(&p), &cfg, &ctx, None).unwrap();
        assert_eq!(source.base, "https://mirror.invalid/releases");
        assert_eq!(source.channel, "mirror-env");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_registry_channel_derives_base_tag_and_pin() {
        // The golden openjdk v2.5.1 shape: the registry version's
        // release.ref names the TAG (v2.5.1) while the rows ride their
        // own tebako line (2.5.0) — the tag is decoupled from the
        // identity line.
        let home = temp_home("chain-registry");
        let ctx = test_ctx(&home);
        let reg = registry_ref(&home, "tpkg-registry.yaml", OPENJDK_REGISTRY);
        let cfg = UserConfig {
            registries: vec![crate::config::RegistryBookEntry::bare(reg)],
            ..UserConfig::default()
        };
        let source = runtime_source(&reqs("java", ">= 21"), None, &cfg, &ctx, None).unwrap();
        assert_eq!(source.channel, "registry");
        assert_eq!(
            source.base,
            "https://github.com/tamatebako/tebako-runtime-openjdk/releases/download"
        );
        assert_eq!(
            source.tag.as_deref(),
            Some("v2.5.1"),
            "the newest SATISFYING version's tag"
        );
        assert_eq!(source.signer_pin.as_deref(), Some("efc3c250f7862a48"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_registry_channel_matches_the_constraint_and_the_implementation() {
        let home = temp_home("chain-registry-match");
        let ctx = test_ctx(&home);
        let reg = registry_ref(&home, "tpkg-registry.yaml", OPENJDK_REGISTRY);
        let cfg = UserConfig {
            registries: vec![crate::config::RegistryBookEntry::bare(reg)],
            ..UserConfig::default()
        };
        // A constraint no registry version satisfies: the channel does
        // not answer (the named no-channel error for a non-ruby engine).
        let err = runtime_source(&reqs("java", ">= 25"), None, &cfg, &ctx, None).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_UNAVAILABLE);
        assert!(err.message.contains("no download source"), "{err:?}");
        // An implementation the registry entry does not carry: same.
        let req = RuntimeRequirements::one(RuntimeRequirement {
            engine: "java".to_string(),
            constraint: tpkg::Constraint::new(">= 21").unwrap(),
            implementation: Some("graalvm".to_string()),
            abi: None,
        });
        let err = runtime_source(&req, None, &cfg, &ctx, None).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_UNAVAILABLE);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_engine_less_runtime_entry_stays_invisible_to_the_chain() {
        // The openjdk golden gap: a `kind: runtime` entry without the
        // payload-level `engine:` key is pre-discovery legacy — resolvable
        // by name, never an edge answer.
        let home = temp_home("chain-engineless");
        let ctx = test_ctx(&home);
        let reg = registry_ref(
            &home,
            "tpkg-registry.yaml",
            r#"
schema_version: 1
payloads:
  - name: tebako-runtime-openjdk
    kind: runtime
    versions:
      - version: '21.0.12'
        platforms: universal
        release: {ref: 'tfs:github:tamatebako/tebako-runtime-openjdk:v2.5.1'}
"#,
        );
        let cfg = UserConfig {
            registries: vec![crate::config::RegistryBookEntry::bare(reg)],
            ..UserConfig::default()
        };
        let err = runtime_source(&reqs("java", ">= 21"), None, &cfg, &ctx, None).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_UNAVAILABLE);
        assert!(err.message.contains("kind: runtime"), "{err:?}");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_gitlab_release_ref_derives_the_gitlab_download_shape() {
        let home = temp_home("chain-gitlab");
        let ctx = test_ctx(&home);
        let reg = registry_ref(
            &home,
            "tpkg-registry.yaml",
            r#"
schema_version: 1
payloads:
  - name: tebako-runtime-python
    kind: runtime
    engine: python
    versions:
      - version: '3.13.5'
        platforms: universal
        release: {ref: 'tfs:gitlab:acme/tebako-runtime-python:v0.3.0'}
"#,
        );
        let cfg = UserConfig {
            registries: vec![crate::config::RegistryBookEntry::bare(reg)],
            ..UserConfig::default()
        };
        let source = runtime_source(&reqs("python", ">= 3.13"), None, &cfg, &ctx, None).unwrap();
        assert_eq!(source.channel, "registry");
        assert_eq!(
            source.base,
            "https://gitlab.com/acme/tebako-runtime-python/-/releases"
        );
        assert_eq!(source.tag.as_deref(), Some("v0.3.0"));
        assert_eq!(source.asset_infix, "/downloads");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_non_download_release_ref_is_journaled_and_skipped() {
        let home = temp_home("chain-nondownload");
        let ctx = test_ctx(&home);
        let reg = registry_ref(
            &home,
            "tpkg-registry.yaml",
            r#"
schema_version: 1
payloads:
  - name: tebako-runtime-python
    kind: runtime
    engine: python
    versions:
      - version: '3.13.5'
        platforms: universal
        release: {ref: 'tfs+git://git.example.com/acme/tebako-runtime-python.git'}
"#,
        );
        let cfg = UserConfig {
            registries: vec![crate::config::RegistryBookEntry::bare(reg)],
            ..UserConfig::default()
        };
        let err = runtime_source(&reqs("python", ">= 3.13"), None, &cfg, &ctx, None).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_UNAVAILABLE);
        let journal = std::fs::read_to_string(home.join("journal.log")).unwrap();
        assert!(
            journal.contains("event=runtime-source-registry-skip engine=python"),
            "{journal}"
        );
        assert!(journal.contains("git"), "{journal}");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_ghe_release_ref_derives_the_enterprise_download_base() {
        // spec 37 §8: the explicit-host github form (GHE/Gitea/Forgejo)
        // derives the same asset shape at that host.
        let home = temp_home("chain-ghe");
        let ctx = test_ctx(&home);
        let reg = registry_ref(
            &home,
            "tpkg-registry.yaml",
            r#"
schema_version: 1
payloads:
  - name: tebako-runtime-python
    kind: runtime
    engine: python
    versions:
      - version: '3.13.5'
        platforms: universal
        release: {ref: 'tfs+github://ghe.corp.example:8443/acme/tebako-runtime-python:v0.3.0'}
"#,
        );
        let cfg = UserConfig {
            registries: vec![crate::config::RegistryBookEntry::bare(reg)],
            ..UserConfig::default()
        };
        let source = runtime_source(&reqs("python", ">= 3.13"), None, &cfg, &ctx, None).unwrap();
        assert_eq!(source.channel, "registry");
        assert_eq!(
            source.base,
            "https://ghe.corp.example:8443/acme/tebako-runtime-python/releases/download"
        );
        assert_eq!(source.tag.as_deref(), Some("v0.3.0"));
        assert_eq!(source.asset_infix, "");
        let _ = std::fs::remove_dir_all(&home);
    }

    const SCOPED_REGISTRY: &str = r#"
schema_version: 1
payloads:
  - name: tebako-runtime-python
    kind: runtime
    engine: python
    versions:
      - version: '3.13.5'
        platforms: universal
        release: {ref: 'tfs:gitlab:acme/tebako-runtime-python:v0.3.0'}
"#;

    fn scoped_book(home: &Path) -> UserConfig {
        let empty = registry_ref(home, "empty.yaml", "schema_version: 1\npayloads: []\n");
        let full = registry_ref(home, "tpkg-registry.yaml", SCOPED_REGISTRY);
        UserConfig {
            registries: vec![
                crate::config::RegistryBookEntry {
                    reference: empty,
                    name: Some("one".to_string()),
                    default: false,
                    require_signed: false,
                    channel: None,
                    signing_fingerprint: None,
                    mirror_index: None,
                },
                crate::config::RegistryBookEntry {
                    reference: full,
                    name: Some("two".to_string()),
                    default: false,
                    require_signed: false,
                    channel: None,
                    signing_fingerprint: None,
                    mirror_index: None,
                },
            ],
            ..UserConfig::default()
        }
    }

    #[test]
    fn the_registry_pin_scopes_the_walk_to_the_named_book_entry() {
        // spec 37 §3/§8: the edge's `registry:` pin narrows channel 3's
        // walk — the answer comes from the named entry only.
        let home = temp_home("chain-scoped");
        let ctx = test_ctx(&home);
        let cfg = scoped_book(&home);
        let source =
            runtime_source(&reqs("python", ">= 3.13"), None, &cfg, &ctx, Some("two")).unwrap();
        assert_eq!(source.channel, "registry");
        assert_eq!(
            source.base,
            "https://gitlab.com/acme/tebako-runtime-python/-/releases"
        );
        // Scoped to the entry that does NOT carry the engine: the named
        // no-channel error, annotated with the scope — never a fall back
        // to the whole book, and channel 4 stays out of reach.
        let err =
            runtime_source(&reqs("python", ">= 3.13"), None, &cfg, &ctx, Some("one")).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_UNAVAILABLE);
        assert!(err.message.contains("no download source"), "{err:?}");
        assert!(
            err.message.contains("scoped to the 'one' book entry"),
            "{err:?}"
        );
        // A scoped ruby edge does NOT reach the product default either.
        let err =
            runtime_source(&reqs("ruby", ">= 3.3"), None, &cfg, &ctx, Some("two")).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_UNAVAILABLE);
        assert!(
            err.message.contains("scoped to the 'two' book entry"),
            "{err:?}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_unknown_registry_pin_is_the_named_error() {
        // spec 37 §3: a pin no book entry carries is UnknownRegistryAlias
        // (exit 65), never a silent whole-book walk.
        let home = temp_home("chain-nosuch-alias");
        let ctx = test_ctx(&home);
        let cfg = scoped_book(&home);
        let err = runtime_source(&reqs("python", ">= 3.13"), None, &cfg, &ctx, Some("nosuch"))
            .unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST);
        assert!(err.message.contains("UnknownRegistryAlias"), "{err:?}");
        assert!(err.message.contains("nosuch"), "{err:?}");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_require_signed_book_entry_refuses_an_unsigned_runtime_row() {
        // spec 37 §2.2 widened to the runtime chain (§8): the supplying
        // entry's policy refuses an unsigned pick (exit 70), never a
        // download.
        let home = temp_home("chain-require-signed");
        let ctx = test_ctx(&home);
        let reg = registry_ref(&home, "tpkg-registry.yaml", SCOPED_REGISTRY);
        let cfg = UserConfig {
            registries: vec![crate::config::RegistryBookEntry {
                reference: reg,
                name: Some("signed-only".to_string()),
                default: false,
                require_signed: true,
                channel: None,
                signing_fingerprint: None,
                mirror_index: None,
            }],
            ..UserConfig::default()
        };
        let err = runtime_source(&reqs("python", ">= 3.13"), None, &cfg, &ctx, None).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_SHA);
        assert!(err.message.contains("UnsignedRegistryPayload"), "{err:?}");
        assert!(
            err.message
                .contains("registry 'signed-only' requires signed rows"),
            "{err:?}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_signed_row_resolves_with_the_policy_riding_the_source() {
        // …and a signed row under the same policy answers — the policy
        // name rides the source so the index-selection facet re-asserts
        // it on a redirected pick.
        let home = temp_home("chain-signed-ok");
        let ctx = test_ctx(&home);
        let reg = registry_ref(
            &home,
            "tpkg-registry.yaml",
            r#"
schema_version: 1
payloads:
  - name: tebako-runtime-python
    kind: runtime
    engine: python
    versions:
      - version: '3.13.5'
        platforms: universal
        release: {ref: 'tfs:gitlab:acme/tebako-runtime-python:v0.3.0'}
        signature: {keyid: 'efc3c250f7862a48', asc: 'python-3.13.5-universal.tfs.asc'}
"#,
        );
        let cfg = UserConfig {
            registries: vec![crate::config::RegistryBookEntry {
                reference: reg,
                name: Some("signed-only".to_string()),
                default: false,
                require_signed: true,
                channel: None,
                signing_fingerprint: None,
                mirror_index: None,
            }],
            ..UserConfig::default()
        };
        let source = runtime_source(&reqs("python", ">= 3.13"), None, &cfg, &ctx, None).unwrap();
        assert_eq!(source.channel, "registry");
        assert_eq!(source.require_signed.as_deref(), Some("signed-only"));
        assert_eq!(source.signer_pin.as_deref(), Some("efc3c250f7862a48"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_default_channel_serves_ruby_only() {
        let home = temp_home("chain-default");
        let ctx = test_ctx(&home);
        let cfg = UserConfig::default();
        let source = runtime_source(&reqs("ruby", ">= 3.3"), None, &cfg, &ctx, None).unwrap();
        assert_eq!(source.channel, "default");
        assert_eq!(source.base, DEFAULT_RELEASES_BASE);
        assert_eq!(source.tag, None);
        let err = runtime_source(&reqs("java", ">= 21"), None, &cfg, &ctx, None).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_UNAVAILABLE);
        for channel in [
            "source:",
            "TEBAKO_RUNTIME_MIRROR",
            "kind: runtime",
            "hosts ruby runtimes only",
        ] {
            assert!(err.message.contains(channel), "{channel} — {err:?}");
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn tag_for_rides_the_line_unless_pinned() {
        let unpinned = RuntimeSource {
            base: "https://x".to_string(),
            tag: None,
            channel: "default",
            signer_pin: None,
            asset_infix: "",
            require_signed: None,
            registry: None,
            oci: None,
            artifact_stem: None,
        };
        assert_eq!(unpinned.tag_for("0.16.22"), "v0.16.22");
        let pinned = RuntimeSource {
            base: "https://x".to_string(),
            tag: Some("v2.5.1".to_string()),
            channel: "registry",
            signer_pin: None,
            asset_infix: "",
            require_signed: None,
            registry: None,
            oci: None,
            artifact_stem: None,
        };
        assert_eq!(pinned.tag_for("2.5.0"), "v2.5.1");
        // spec 13 §4a (tebako#1248): a pinned serial tag is the FULL tag
        // — the line-keyed pref resolves through it verbatim.
        let serial_pinned = RuntimeSource {
            tag: Some("v2.8.103-2".to_string()),
            ..pinned
        };
        assert_eq!(serial_pinned.tag_for("2.8.103"), "v2.8.103-2");
    }

    #[test]
    fn a_picked_rows_shard_tag_substitutes_the_host_platform() {
        // spec 36 §6: the registry's version-level ref names any one
        // published shard of the version — the host's segment replaces
        // the publishing platform's.
        let locator = RowLocator::Release {
            base: "https://x/download".to_string(),
            tag: "v0.17.1-ruby3.3-windows".to_string(),
            asset_infix: "",
        };
        let source = picked_row_source(locator, "registry", None, None, None, None);
        let want = format!(
            "v0.17.1-ruby3.3-{}",
            tpkg::Platform::host().shard_tag_segment()
        );
        assert_eq!(source.tag.as_deref(), Some(want.as_str()));
        // the two-segment linux forms substitute whole
        let locator = RowLocator::Release {
            base: "https://x/download".to_string(),
            tag: "v0.17.1-ruby3.3-linux-musl".to_string(),
            asset_infix: "",
        };
        let source = picked_row_source(locator, "registry", None, None, None, None);
        assert_eq!(source.tag.as_deref(), Some(want.as_str()));
        // a tag outside the shard vocabulary rides verbatim
        let locator = RowLocator::Release {
            base: "https://x/download".to_string(),
            tag: "v2.5.1".to_string(),
            asset_infix: "",
        };
        let source = picked_row_source(locator, "registry", None, None, None, None);
        assert_eq!(source.tag.as_deref(), Some("v2.5.1"));
        // spec 13 §4a (tebako#1248): a serial serving tag is opaque to
        // shard substitution — the pinned FULL tag rides verbatim, while
        // the line read (`row_tag_line`) stays line-keyed for the store.
        let locator = RowLocator::Release {
            base: "https://x/download".to_string(),
            tag: "v2.8.103-2".to_string(),
            asset_infix: "",
        };
        let line = row_tag_line(&locator);
        assert_eq!(line.as_deref(), Some("2.8.103"));
        let source = picked_row_source(locator, "registry", None, None, None, None);
        assert_eq!(source.tag.as_deref(), Some("v2.8.103-2"));
    }

    #[test]
    fn release_dir_urls_probe_the_sharded_tag_grammar_era_ordered() {
        // tebako-runtime-ruby#464: a multi-line factory shards per (line
        // x platform); the default/mirror channels must probe the same
        // candidate list the CLI and bootstrap do.
        let seg = tpkg::Platform::host().shard_tag_segment();
        let urls = release_dir_urls(
            "https://example/download",
            None,
            "",
            "ruby",
            "0.17.25",
            "4.0.10",
        );
        assert_eq!(
            urls,
            vec![
                format!("https://example/download/v0.17.25-ruby4.0-{seg}"),
                "https://example/download/v0.17.25-ruby4.0".to_string(),
                "https://example/download/v0.17.25".to_string(),
            ]
        );
        // Pre-0.17 era: monolithic first, then the line tag.
        let old = release_dir_urls(
            "https://example/download",
            None,
            "",
            "ruby",
            "0.16.32",
            "4.0.7",
        );
        assert_eq!(old[0], "https://example/download/v0.16.32");
        assert_eq!(old[1], "https://example/download/v0.16.32-ruby4.0");
        // A registry-pinned tag (channel 3) stays ONE directory, verbatim.
        let pinned = release_dir_urls(
            "https://example/download",
            Some("v0.17.25-ruby4.0-linux-musl"),
            "",
            "ruby",
            "0.17.25",
            "4.0.10",
        );
        assert_eq!(
            pinned,
            vec!["https://example/download/v0.17.25-ruby4.0-linux-musl".to_string()]
        );
    }

    #[test]
    fn acquire_index_probes_candidate_directories_and_returns_the_winner() {
        let home = temp_home("acquire-candidates");
        let ctx = test_ctx(&home);
        let shard_dir = home.join("v0.17.25-ruby4.0-macos");
        let root_dir = home.join("v0.17.25");
        std::fs::create_dir_all(&shard_dir).unwrap();
        std::fs::create_dir_all(&root_dir).unwrap();
        // The root carries the aggregate index; the shard dir does not
        // (its per-package cards are identity-keyed). The probe falls to
        // the root and reports it as the winning directory.
        std::fs::write(root_dir.join("manifest.json"), "[]\n").unwrap();
        let source = RuntimeSource {
            base: home.to_string_lossy().into_owned(),
            tag: None,
            channel: "test",
            signer_pin: None,
            asset_infix: "",
            require_signed: None,
            registry: None,
            oci: None,
            artifact_stem: None,
        };
        let trust = FetchTrust::build(&source, &ctx).unwrap();
        let tmp = home.join("tmp");
        std::fs::create_dir_all(&tmp).unwrap();
        let dirs = vec![
            shard_dir.to_string_lossy().into_owned(),
            root_dir.to_string_lossy().into_owned(),
        ];
        let stems = vec!["tebako-runtime-0.17.25-ruby-4.0.10-macos-arm64".to_string()];
        let acquired = acquire_index(
            &trust,
            &ctx,
            &dirs,
            true,
            &stems,
            "ruby",
            "4.0.10",
            "0.17.25",
            "macos-arm64",
            "ruby@4.0.10;tebako=0.17.25;image",
            &tmp,
        )
        .unwrap();
        assert_eq!(acquired.text, "[]\n");
        assert_eq!(
            acquired.dir_url.as_deref(),
            Some(root_dir.to_string_lossy().as_ref())
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    // ---- the registry facet of the index selection (spec 05 §2,) ----

    fn sha64(c: char) -> String {
        c.to_string().repeat(64)
    }

    /// A shard-era factory registry (the openjdk shape): two versions
    /// riding tebako line 2.5.0, the newer published under release tag
    /// v2.5.1 (the tag is NOT the rows' tebako line), host-covered
    /// per-triplet rows; `withdraw_newer` yanks 21.0.12.
    fn shard_era_registry(withdraw_newer: bool) -> String {
        let host = tpkg::Platform::host();
        let triplet = host.as_triplet();
        let asset = host.release_asset_name();
        let status = if withdraw_newer {
            "        status: withdrawn\n"
        } else {
            ""
        };
        format!(
            "schema_version: 1\npayloads:\n  - name: tebako-runtime-openjdk\n    kind: runtime\n    engine: java\n    implementation: temurin\n    versions:\n      - version: '21.0.11'\n        platforms:\n          {triplet}: {{artifact: tebako-runtime-2.5.0-21.0.11-{asset}.tfs, sha256: '{}'}}\n        release: {{ref: 'tfs:github:acme/tebako-runtime-openjdk:v2.5.0'}}\n      - version: '21.0.12'\n{status}        platforms:\n          {triplet}: {{artifact: tebako-runtime-2.5.0-21.0.12-{asset}.tfs, sha256: '{}'}}\n        release: {{ref: 'tfs:github:acme/tebako-runtime-openjdk:v2.5.1'}}\n        signature: {{keyid: 'efc3c250f7862a48', asc: 'tebako-runtime-2.5.0-21.0.12-{asset}.tfs.asc'}}\n",
            sha64('a'),
            sha64('b'),
        )
    }

    fn github_source() -> RuntimeSource {
        RuntimeSource {
            base: "https://github.com/acme/tebako-runtime-openjdk/releases/download".to_string(),
            tag: Some("v2.5.1".to_string()),
            channel: "registry",
            signer_pin: None,
            asset_infix: "",
            require_signed: None,
            registry: None,
            oci: None,
            artifact_stem: None,
        }
    }

    #[test]
    fn github_owner_repo_parses_only_the_release_download_base() {
        assert_eq!(
            github_owner_repo("https://github.com/acme/tebako-runtime-openjdk/releases/download"),
            Some(("acme".to_string(), "tebako-runtime-openjdk".to_string()))
        );
        assert_eq!(github_owner_repo("https://mirror.invalid/releases"), None);
        assert_eq!(github_owner_repo("https://github.com/acme/repo"), None);
        assert_eq!(
            github_owner_repo("https://github.com/a/b/c/releases/download"),
            None
        );
        assert_eq!(github_owner_repo("file:///tmp/mirror"), None);
    }

    #[test]
    fn row_tag_line_strips_a_serial_tag_to_its_line() {
        // spec 13 §4a (tebako#1248): the fallback's read of the serving
        // tag reduces a serial tag to its LINE — the serial never
        // enters the pick's line, so the store id stays line-keyed.
        let release = |tag: &str| RowLocator::Release {
            base: "https://github.com/acme/tebako-runtime-x/releases/download".to_string(),
            tag: tag.to_string(),
            asset_infix: "",
        };
        assert_eq!(
            row_tag_line(&release("v2.8.103")),
            Some("2.8.103".to_string())
        );
        assert_eq!(
            row_tag_line(&release("v2.8.103-2")),
            Some("2.8.103".to_string())
        );
        // an off-grammar tag passes through verbatim, byte-identical
        // with the pre-grammar read
        assert_eq!(
            row_tag_line(&release("v0.17.0-rc1")),
            Some("0.17.0-rc1".to_string())
        );
        // the OCI arm reads an authored tag the same way, and a
        // selector-less ref carries no line witness at all
        let oci = |tag: Option<&str>| {
            RowLocator::Oci(OciRuntimeSource {
                host: "registry.example".to_string(),
                repo: "acme/runtime".to_string(),
                tag: tag.map(str::to_string),
                digest: None,
                sha256: None,
            })
        };
        assert_eq!(
            row_tag_line(&oci(Some("v2.8.103-3"))),
            Some("2.8.103".to_string())
        );
        assert_eq!(row_tag_line(&oci(None)), None);
    }

    #[test]
    fn tebako_line_from_artifact_reads_the_stem() {
        let host = tpkg::Platform::host();
        let asset = host.release_asset_name();
        assert_eq!(
            tebako_line_from_artifact(
                &format!("tebako-runtime-2.5.0-21.0.12-{asset}.tfs"),
                "openjdk",
                "21.0.12",
                host
            ),
            Some("2.5.0".to_string())
        );
        // a non-factory spelling carries no line
        assert_eq!(
            tebako_line_from_artifact("openjdk-21.tar.gz", "openjdk", "21.0.12", host),
            None
        );
        // the bundle-era spelling (spec 36 §5: the row names the bundle)
        // witnesses the line the same way
        assert_eq!(
            tebako_line_from_artifact(
                &format!("tebako-runtime-0.16.29-3.3.12-{asset}.tar.gz"),
                "ruby",
                "3.3.12",
                host
            ),
            Some("0.16.29".to_string())
        );
        // tebako#716: the new-era stem (the engine segment in place)
        // parses the same line
        assert_eq!(
            tebako_line_from_artifact(
                &format!("tebako-runtime-0.16.33-ruby-4.0.7-{asset}.tfs"),
                "ruby",
                "4.0.7",
                host
            ),
            Some("0.16.33".to_string())
        );
        // the new-era bundle spelling witnesses identically
        assert_eq!(
            tebako_line_from_artifact(
                &format!("tebako-runtime-0.16.33-ruby-4.0.7-{asset}.tar.gz"),
                "ruby",
                "4.0.7",
                host
            ),
            Some("0.16.33".to_string())
        );
        // tebako#716's identity law: a flavored factory's segment is the
        // IMPLEMENTATION, not the engine — openjdk's temurin row spells
        // `-temurin-` where the engine is `java`
        assert_eq!(
            tebako_line_from_artifact(
                &format!("tebako-runtime-2.9.0-temurin-21.0.12-{asset}.tfs"),
                "temurin",
                "21.0.12",
                host
            ),
            Some("2.9.0".to_string())
        );
        // the same stem witnessed against the ENGINE is pollution — the
        // old-era strip would reduce it to the dashed `2.9.0-temurin`
        assert_eq!(
            tebako_line_from_artifact(
                &format!("tebako-runtime-2.9.0-temurin-21.0.12-{asset}.tfs"),
                "java",
                "21.0.12",
                host
            ),
            None
        );
        // the pollution guard: a wrong-engine new-era stem would strip
        // old-era to a dashed garbage remainder (`0.16.33-ruby`) — a
        // tebako line never carries '-', so this is no line at all
        assert_eq!(
            tebako_line_from_artifact(
                &format!("tebako-runtime-0.16.33-ruby-4.0.7-{asset}.tfs"),
                "openjdk",
                "4.0.7",
                host
            ),
            None
        );
        assert_eq!(
            tebako_line_from_artifact(
                &format!("tebako-runtime-0.16.33-ruby-4.0.7-{asset}"),
                "python",
                "4.0.7",
                host
            ),
            None
        );
    }

    #[test]
    fn the_registry_facet_picks_the_newest_satisfying_row() {
        let home = temp_home("regfacet-pick");
        let ctx = test_ctx(&home);
        let asset = tpkg::Platform::host().release_asset_name();
        crate::regcache::prime(
            &home,
            "tfs:github:acme/tebako-runtime-openjdk",
            shard_era_registry(false).as_bytes(),
        )
        .unwrap();
        let (pref, source) =
            registry_selected_target(&reqs("java", ">= 21"), &github_source(), &ctx)
                .unwrap()
                .expect("an informative registry picks");
        assert_eq!(pref.version, "21.0.12");
        // the tebako line flows from the artifact stem — NOT the tag
        // (the openjdk v2.5.1 shape: tag v2.5.1, rows on tebako 2.5.0)
        assert_eq!(pref.tebako, "2.5.0");
        assert_eq!(
            source.base,
            "https://github.com/acme/tebako-runtime-openjdk/releases/download"
        );
        assert_eq!(source.tag.as_deref(), Some("v2.5.1"));
        assert_eq!(source.signer_pin.as_deref(), Some("efc3c250f7862a48"));
        assert_eq!(source.channel, "registry");
        // tebako#716: the pick FLOWS the row's declared artifact stem —
        // the shard probe's exact, era-agnostic witness
        assert_eq!(
            source.artifact_stem.as_deref(),
            Some(format!("tebako-runtime-2.5.0-21.0.12-{asset}").as_str())
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_unreadable_factory_registry_names_its_reason_in_the_notes() {
        // tebako#281: a failed registry read must reach the refusal's
        // enumeration — the journal alone never told the user WHY. A
        // primed-but-malformed cache fails the read without network.
        let home = temp_home("regnote");
        let ctx = test_ctx(&home);
        crate::regcache::prime(
            &home,
            "tfs:github:acme/tebako-runtime-openjdk",
            b"not: [valid",
        )
        .unwrap();
        let mut notes = SourceNotes::default();
        let pick = registry_selected_target_noted(
            &reqs("java", ">= 21"),
            &github_source(),
            &ctx,
            &mut notes,
        )
        .unwrap();
        assert!(pick.is_none());
        let note = notes.registry.expect("the failed read is noted");
        assert!(
            note.contains("registry tfs:github:acme/tebako-runtime-openjdk"),
            "{note}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_no_source_refusal_enumerates_each_channels_reason() {
        let why = no_source_why(&SourceNotes {
            registry: Some(
                "registry tfs:github:acme/r: throttled (403, retry after 42s)".to_string(),
            ),
            index: Some("https://example.test/x/manifest.json: not found".to_string()),
        });
        assert!(why.contains("throttled (403, retry after 42s)"), "{why}");
        // The throttled arm carries the ambient-token hint (the budget fix).
        assert!(why.contains("TEBAKO_GITHUB_TOKEN"), "{why}");
        assert!(
            why.contains("https://example.test/x/manifest.json"),
            "{why}"
        );
    }

    #[test]
    fn the_no_source_refusal_names_the_clean_but_empty_reads() {
        let why = no_source_why(&SourceNotes::default());
        assert!(
            why.contains("factory registry: read, but no runtime rows"),
            "{why}"
        );
        assert!(
            why.contains("release index: read, but no satisfiable row"),
            "{why}"
        );
        assert!(!why.contains("TEBAKO_GITHUB_TOKEN"), "{why}");
    }

    #[test]
    fn the_registry_facet_prefers_a_rows_own_release_ref() {
        // tebako#711 (registry MINOR 6): the row's additive release.ref
        // names the shard tag serving THAT row's bytes — it wins over the
        // version-level ref. The tag here is outside the shard vocabulary
        // (`-row` is no platform segment), so spec 36 §6's substitution
        // leaves it verbatim and the assertion names the exact ref the
        // download path consumed.
        let home = temp_home("regfacet-rowref");
        let ctx = test_ctx(&home);
        let host = tpkg::Platform::host();
        let triplet = host.as_triplet();
        let asset = host.release_asset_name();
        let registry = format!(
            "schema_version: 1\npayloads:\n  - name: tebako-runtime-openjdk\n    kind: runtime\n    engine: java\n    implementation: temurin\n    versions:\n      - version: '21.0.12'\n        platforms:\n          {triplet}: {{artifact: tebako-runtime-2.5.0-21.0.12-{asset}.tfs, sha256: '{}', release: {{ref: 'tfs:github:acme/tebako-runtime-openjdk:v2.5.1-row'}}}}\n        release: {{ref: 'tfs:github:acme/tebako-runtime-openjdk:v2.5.1'}}\n",
            sha64('b')
        );
        crate::regcache::prime(
            &home,
            "tfs:github:acme/tebako-runtime-openjdk",
            registry.as_bytes(),
        )
        .unwrap();
        let (pref, source) =
            registry_selected_target(&reqs("java", ">= 21"), &github_source(), &ctx)
                .unwrap()
                .expect("a row carrying its own release.ref still picks");
        assert_eq!(pref.version, "21.0.12");
        assert_eq!(source.tag.as_deref(), Some("v2.5.1-row"));
        assert_eq!(
            source.base,
            "https://github.com/acme/tebako-runtime-openjdk/releases/download"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn split_line_id_parses_only_the_witnessed_composite() {
        let host = tpkg::Platform::host();
        let asset = host.release_asset_name();
        // the ruby factory shape: composite row version, artifact stem
        // witnesses the (lang, tebako) split
        assert_eq!(
            split_line_id(
                &format!("tebako-runtime-0.16.23-4.0.6-{asset}.tfs"),
                "4.0.6-0.16.23",
                "ruby",
                host
            ),
            Some(("4.0.6".to_string(), "0.16.23".to_string()))
        );
        // a bare row version never splits (the openjdk shape)
        assert_eq!(
            split_line_id(
                &format!("tebako-runtime-2.5.0-21.0.12-{asset}.tfs"),
                "21.0.12",
                "openjdk",
                host
            ),
            None
        );
        // a composite claim the artifact does not witness never splits
        assert_eq!(
            split_line_id(
                &format!("tebako-runtime-0.16.23-4.0.6-{asset}.tfs"),
                "4.0.6-0.16.22",
                "ruby",
                host
            ),
            None
        );
        // a single-dash version splits uniquely when the stem witnesses it
        assert_eq!(
            split_line_id(
                &format!("tebako-runtime-2-1-{asset}.tfs"),
                "1-2",
                "ruby",
                host
            ),
            Some(("1".to_string(), "2".to_string()))
        );
        // the bundle-era spelling (spec 36 §5: the row names the bundle)
        // witnesses the same split — without it the composite row version
        // survives whole and loses the pick to a per-file-era row
        // (release > prerelease), tebako#669's silent 0.16.28 resolution
        assert_eq!(
            split_line_id(
                &format!("tebako-runtime-0.16.29-3.3.12-{asset}.tar.gz"),
                "3.3.12-0.16.29",
                "ruby",
                host
            ),
            Some(("3.3.12".to_string(), "0.16.29".to_string()))
        );
        // tebako#716: the new-era stem witnesses the composite the same
        // way (the engine segment rides between the line and the lv)
        assert_eq!(
            split_line_id(
                &format!("tebako-runtime-0.16.33-ruby-4.0.7-{asset}.tfs"),
                "4.0.7-0.16.33",
                "ruby",
                host
            ),
            Some(("4.0.7".to_string(), "0.16.33".to_string()))
        );
        // the wrong engine witnesses nothing (the new-era stem's engine
        // segment must BE the row's engine)
        assert_eq!(
            split_line_id(
                &format!("tebako-runtime-0.16.33-ruby-4.0.7-{asset}.tfs"),
                "4.0.7-0.16.33",
                "openjdk",
                host
            ),
            None
        );
        // the identity law at the split: a temurin-witnessed composite
        // splits under the implementation segment, never under the engine
        assert_eq!(
            split_line_id(
                &format!("tebako-runtime-2.9.0-temurin-21.0.12-{asset}.tfs"),
                "21.0.12-2.9.0",
                "temurin",
                host
            ),
            Some(("21.0.12".to_string(), "2.9.0".to_string()))
        );
        assert_eq!(
            split_line_id(
                &format!("tebako-runtime-2.9.0-temurin-21.0.12-{asset}.tfs"),
                "21.0.12-2.9.0",
                "java",
                host
            ),
            None
        );
    }

    /// The ruby factory's registry shape (composite line-id rows) — the
    /// pick must name the BARE language version in the pref, or the
    /// download recomposes a double-suffixed asset spelling and the
    /// contract gate answers pre-era (hello-runtimes dogfood, 2026-09-14).
    fn line_id_registry() -> String {
        let host = tpkg::Platform::host();
        let triplet = host.as_triplet();
        let asset = host.release_asset_name();
        format!(
            "schema_version: 1\npayloads:\n  - name: ruby\n    kind: runtime\n    engine: ruby\n    versions:\n      - version: '3.3.12-0.16.23'\n        platforms:\n          {triplet}: {{artifact: tebako-runtime-0.16.23-3.3.12-{asset}, sha256: '{}'}}\n        release: {{ref: 'tfs:github:acme/tebako-runtime-ruby:v0.16.23'}}\n      - version: '4.0.6-0.16.23'\n        platforms:\n          {triplet}: {{artifact: tebako-runtime-0.16.23-4.0.6-{asset}, sha256: '{}'}}\n        release: {{ref: 'tfs:github:acme/tebako-runtime-ruby:v0.16.23'}}\n",
            sha64('c'),
            sha64('d'),
        )
    }

    #[test]
    fn the_registry_facet_splits_a_composite_line_id_row() {
        let home = temp_home("regfacet-lineid");
        let ctx = test_ctx(&home);
        crate::regcache::prime(
            &home,
            "tfs:github:acme/tebako-runtime-ruby",
            line_id_registry().as_bytes(),
        )
        .unwrap();
        let source = RuntimeSource {
            base: "https://github.com/acme/tebako-runtime-ruby/releases/download".to_string(),
            tag: None,
            channel: "default",
            signer_pin: None,
            asset_infix: "",
            require_signed: None,
            registry: None,
            oci: None,
            artifact_stem: None,
        };
        let (pref, source) =
            registry_selected_target(&reqs("ruby", ">= 3.3, < 5.0"), &source, &ctx)
                .unwrap()
                .expect("an informative registry picks");
        // the bare language version + the line — the download composes
        // tebako-runtime-0.16.23-4.0.6-<platform> from these
        assert_eq!(pref.version, "4.0.6");
        assert_eq!(pref.tebako, "0.16.23");
        assert_eq!(source.tag.as_deref(), Some("v0.16.23"));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// tebako#1047's fixture: one factory, two satisfying rows — the
    /// NEWER on a different platform line (`abi:` on the platform entry),
    /// plus one pre-MINOR-11 row (no abi key — the compat window).
    fn abi_line_registry() -> String {
        let host = tpkg::Platform::host();
        let triplet = host.as_triplet();
        let asset = host.release_asset_name();
        format!(
            "schema_version: 1\npayloads:\n  - name: ruby\n    kind: runtime\n    engine: ruby\n    implementation: mri\n    versions:\n      - version: '4.0.6-0.16.23'\n        platforms:\n          {triplet}: {{artifact: tebako-runtime-0.16.23-4.0.6-{asset}, sha256: '{}'}}\n        release: {{ref: 'tfs:github:acme/tebako-runtime-ruby:v0.16.23'}}\n      - version: '4.0.7-0.17.13'\n        platforms:\n          {triplet}: {{artifact: tebako-runtime-0.17.13-4.0.7-{asset}, sha256: '{}', abi: arm64-darwin-99}}\n        release: {{ref: 'tfs:github:acme/tebako-runtime-ruby:v0.17.13'}}\n      - version: '4.0.8-0.17.13'\n        platforms:\n          {triplet}: {{artifact: tebako-runtime-0.17.13-4.0.8-{asset}, sha256: '{}', abi: arm64-darwin-24}}\n        release: {{ref: 'tfs:github:acme/tebako-runtime-ruby:v0.17.13'}}\n",
            sha64('c'),
            sha64('d'),
            sha64('e'),
        )
    }

    #[test]
    fn the_registry_facet_excludes_an_abi_mismatched_row_pre_download() {
        // tebako#1047 (registry MINOR 11, spec 05 §5): the payload's abi
        // line filters the download pick BEFORE any byte moves — the
        // newest satisfying row on a DIFFERENT platform line (4.0.7, abi
        // arm64-darwin-99) is out of the competition; the matching 4.0.8
        // wins; the keyless 4.0.6 row stays eligible (the compat window)
        // and loses only on version order.
        let home = temp_home("regfacet-abi");
        let ctx = test_ctx(&home);
        crate::regcache::prime(
            &home,
            "tfs:github:acme/tebako-runtime-ruby",
            abi_line_registry().as_bytes(),
        )
        .unwrap();
        let source = RuntimeSource {
            base: "https://github.com/acme/tebako-runtime-ruby/releases/download".to_string(),
            tag: None,
            channel: "default",
            signer_pin: None,
            asset_infix: "",
            require_signed: None,
            registry: None,
            oci: None,
            artifact_stem: None,
        };
        let (pref, source) = registry_selected_target(
            &reqs_abi("ruby", ">= 3.3, < 5.0", "mri", "arm64-darwin-24"),
            &source,
            &ctx,
        )
        .unwrap()
        .expect("a matching-abi row picks");
        assert_eq!(pref.version, "4.0.8");
        assert_eq!(pref.tebako, "0.17.13");
        assert_eq!(source.tag.as_deref(), Some("v0.17.13"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_registry_facet_names_the_abi_exclusions_when_nothing_remains() {
        // tebako#1047: with only a mismatched row released, the refusal
        // names the exclusion on its OWN axis — "nothing satisfies" alone
        // would send the operator chasing the version axis.
        let home = temp_home("regfacet-abi-refusal");
        let ctx = test_ctx(&home);
        let host = tpkg::Platform::host();
        let triplet = host.as_triplet();
        let asset = host.release_asset_name();
        let yaml = format!(
            "schema_version: 1\npayloads:\n  - name: ruby\n    kind: runtime\n    engine: ruby\n    implementation: mri\n    versions:\n      - version: '4.0.7-0.17.13'\n        platforms:\n          {triplet}: {{artifact: tebako-runtime-0.17.13-4.0.7-{asset}, sha256: '{}', abi: arm64-darwin-99}}\n        release: {{ref: 'tfs:github:acme/tebako-runtime-ruby:v0.17.13'}}\n",
            sha64('f'),
        );
        crate::regcache::prime(
            &home,
            "tfs:github:acme/tebako-runtime-ruby",
            yaml.as_bytes(),
        )
        .unwrap();
        let source = RuntimeSource {
            base: "https://github.com/acme/tebako-runtime-ruby/releases/download".to_string(),
            tag: None,
            channel: "default",
            signer_pin: None,
            asset_infix: "",
            require_signed: None,
            registry: None,
            oci: None,
            artifact_stem: None,
        };
        let err = registry_selected_target(
            &reqs_abi("ruby", ">= 3.3, < 5.0", "mri", "arm64-darwin-24"),
            &source,
            &ctx,
        )
        .unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_UNAVAILABLE);
        let text = err.message;
        assert!(
            text.contains("excluded by the payload's abi line \"arm64-darwin-24\""),
            "{text}"
        );
        assert!(
            text.contains("4.0.7-0.17.13 (abi \"arm64-darwin-99\")"),
            "{text}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_registry_facet_prefers_a_bundle_era_row_over_a_per_file_era_row() {
        // tebako#669: the bundle-era row's artifact names the bundle
        // (`<stem>.tar.gz`, spec 36 §5). An unsplit composite row version
        // compares as a PRERELEASE of the language version (release >
        // prerelease), so without the `.tar.gz` witness the per-file-era
        // row on the OLDER line silently wins the pick.
        let host = tpkg::Platform::host();
        let triplet = host.as_triplet();
        let asset = host.release_asset_name();
        let registry = format!(
            "schema_version: 1\npayloads:\n  - name: ruby\n    kind: runtime\n    engine: ruby\n    versions:\n      - version: '3.3.12-0.16.28'\n        platforms:\n          {triplet}: {{artifact: tebako-runtime-0.16.28-3.3.12-{asset}, sha256: '{}'}}\n        release: {{ref: 'tfs:github:acme/tebako-runtime-ruby:v0.16.28'}}\n      - version: '3.3.12-0.16.29'\n        platforms:\n          {triplet}: {{artifact: tebako-runtime-0.16.29-3.3.12-{asset}.tar.gz, sha256: '{}'}}\n        release: {{ref: 'tfs:github:acme/tebako-runtime-ruby:v0.16.29'}}\n",
            sha64('e'),
            sha64('f'),
        );
        let home = temp_home("regfacet-bundle-era");
        let ctx = test_ctx(&home);
        crate::regcache::prime(
            &home,
            "tfs:github:acme/tebako-runtime-ruby",
            registry.as_bytes(),
        )
        .unwrap();
        let source = RuntimeSource {
            base: "https://github.com/acme/tebako-runtime-ruby/releases/download".to_string(),
            tag: None,
            channel: "default",
            signer_pin: None,
            asset_infix: "",
            require_signed: None,
            registry: None,
            oci: None,
            artifact_stem: None,
        };
        let (pref, source) =
            registry_selected_target(&reqs("ruby", ">= 3.3, < 5.0"), &source, &ctx)
                .unwrap()
                .expect("an informative registry picks");
        assert_eq!(pref.version, "3.3.12");
        assert_eq!(pref.tebako, "0.16.29");
        assert_eq!(source.tag.as_deref(), Some("v0.16.29"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_registry_facet_splits_a_new_era_row_spelling_the_engine_segment() {
        // The live ruby factory's shape: the entry DECLARES
        // `implementation: mri` while its ≥ 0.17 artifacts spell the
        // ENGINE segment (`-ruby-`). The implementation witness misses;
        // without the engine retry the row degrades to the unsplit
        // composite (a prerelease of the language version) and the OLD
        // line silently wins every pick — the registry's newest era
        // never dispatches (the managed path kept serving 0.16.32).
        let host = tpkg::Platform::host();
        let triplet = host.as_triplet();
        let asset = host.release_asset_name();
        let registry = format!(
            "schema_version: 1\npayloads:\n  - name: ruby\n    kind: runtime\n    engine: ruby\n    versions:\n      - version: '4.0.7-0.16.32'\n        platforms:\n          {triplet}: {{artifact: tebako-runtime-0.16.32-4.0.7-{asset}, sha256: '{}'}}\n        release: {{ref: 'tfs:github:acme/tebako-runtime-ruby:v0.16.32'}}\n      - version: '4.0.7-0.17.0'\n        platforms:\n          {triplet}: {{artifact: tebako-runtime-0.17.0-ruby-4.0.7-{asset}, sha256: '{}'}}\n        release: {{ref: 'tfs:github:acme/tebako-runtime-ruby:v0.17.0-ruby4.0'}}\n    implementation: mri\n",
            sha64('a'),
            sha64('b'),
        );
        let home = temp_home("regfacet-engine-segment");
        let ctx = test_ctx(&home);
        crate::regcache::prime(
            &home,
            "tfs:github:acme/tebako-runtime-ruby",
            registry.as_bytes(),
        )
        .unwrap();
        let source = RuntimeSource {
            base: "https://github.com/acme/tebako-runtime-ruby/releases/download".to_string(),
            tag: None,
            channel: "default",
            signer_pin: None,
            asset_infix: "",
            require_signed: None,
            registry: None,
            oci: None,
            artifact_stem: None,
        };
        let (pref, source) =
            registry_selected_target(&reqs("ruby", ">= 3.3, < 5.0"), &source, &ctx)
                .unwrap()
                .expect("the new-era row competes with its true split");
        assert_eq!(pref.version, "4.0.7");
        assert_eq!(pref.tebako, "0.17.0");
        assert_eq!(source.tag.as_deref(), Some("v0.17.0-ruby4.0"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_registry_facet_matches_composite_rows_against_the_constraint() {
        // the constraint math rides the COMPOSITE row key: ">= 4.0"
        // satisfies 4.0.6-0.16.23 but not 3.3.12-0.16.23
        let home = temp_home("regfacet-lineid-range");
        let ctx = test_ctx(&home);
        crate::regcache::prime(
            &home,
            "tfs:github:acme/tebako-runtime-ruby",
            line_id_registry().as_bytes(),
        )
        .unwrap();
        let source = RuntimeSource {
            base: "https://github.com/acme/tebako-runtime-ruby/releases/download".to_string(),
            tag: None,
            channel: "default",
            signer_pin: None,
            asset_infix: "",
            require_signed: None,
            registry: None,
            oci: None,
            artifact_stem: None,
        };
        let (pref, _) = registry_selected_target(&reqs("ruby", ">= 4.0"), &source, &ctx)
            .unwrap()
            .expect("4.0.6-0.16.23 satisfies >= 4.0");
        assert_eq!(pref.version, "4.0.6");
        let err = registry_selected_target(&reqs("ruby", ">= 5.0"), &source, &ctx).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_UNAVAILABLE);
        assert!(err.message.contains("4.0.6-0.16.23"), "{err:?}");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_registry_facet_refuses_a_withdrawn_pick_by_name() {
        let home = temp_home("regfacet-withdrawn");
        let ctx = test_ctx(&home);
        crate::regcache::prime(
            &home,
            "tfs:github:acme/tebako-runtime-openjdk",
            shard_era_registry(true).as_bytes(),
        )
        .unwrap();
        let err =
            registry_selected_target(&reqs("java", ">= 21"), &github_source(), &ctx).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_UNAVAILABLE);
        assert!(err.message.contains("WithdrawnPayload"), "{err:?}");
        assert!(err.message.contains("21.0.12"), "{err:?}");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A registry whose 21.0.12 row carries `status` (yanked or
    /// quarantined; spec 04 §2 MINOR 13). `with_healthy` adds the active
    /// 21.0.11 row as the healthy alternative.
    fn blocked_registry(status: &str, with_healthy: bool) -> String {
        let host = tpkg::Platform::host();
        let triplet = host.as_triplet();
        let asset = host.release_asset_name();
        let status_fields = match status {
            "yanked" => {
                "        status: yanked\n        reason: malicious build\n        advisories: [CVE-2026-77777]\n"
            }
            _ => {
                "        status: quarantined\n        reason: under investigation\n        advisories: [CVE-2026-88888]\n"
            }
        };
        let healthy = if with_healthy {
            format!(
                "      - version: '21.0.11'\n        platforms:\n          {triplet}: {{artifact: tebako-runtime-2.5.0-21.0.11-{asset}.tfs, sha256: '{}'}}\n        release: {{ref: 'tfs:github:acme/tebako-runtime-openjdk:v2.5.0'}}\n",
                sha64('a')
            )
        } else {
            String::new()
        };
        format!(
            "schema_version: 1\npayloads:\n  - name: tebako-runtime-openjdk\n    kind: runtime\n    engine: java\n    implementation: temurin\n    versions:\n{healthy}      - version: '21.0.12'\n{status_fields}        platforms:\n          {triplet}: {{artifact: tebako-runtime-2.5.0-21.0.12-{asset}.tfs, sha256: '{}'}}\n        release: {{ref: 'tfs:github:acme/tebako-runtime-openjdk:v2.5.1'}}\n",
            sha64('b')
        )
    }

    #[test]
    fn cache_only_dispatch_skips_a_blocked_row_for_a_healthy_alternative() {
        for status in ["yanked", "quarantined"] {
            let home = temp_home(&format!("regfacet-skip-{status}"));
            let ctx = test_ctx(&home);
            crate::regcache::prime(
                &home,
                "tfs:github:acme/tebako-runtime-openjdk",
                blocked_registry(status, true).as_bytes(),
            )
            .unwrap();
            let (pref, _) =
                registry_selected_target(&reqs("java", ">= 21"), &github_source(), &ctx)
                    .unwrap()
                    .expect("the healthy 21.0.11 row picks");
            assert_eq!(pref.version, "21.0.11");
            let journal = std::fs::read_to_string(home.join("journal.log")).unwrap();
            assert!(
                journal.contains("event=yank-skip")
                    && journal.contains("version=21.0.12")
                    && journal.contains(&format!("status={status}")),
                "{journal}"
            );
            let _ = std::fs::remove_dir_all(&home);
        }
    }

    #[test]
    fn cache_only_dispatch_refuses_a_blocked_only_pick_and_the_override_bypasses() {
        let home = temp_home("regfacet-blocked-only");
        crate::regcache::prime(
            &home,
            "tfs:github:acme/tebako-runtime-openjdk",
            blocked_registry("yanked", false).as_bytes(),
        )
        .unwrap();
        let ctx = test_ctx(&home);
        let err =
            registry_selected_target(&reqs("java", ">= 21"), &github_source(), &ctx).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_UNAVAILABLE);
        assert!(err.message.contains("YankedPayload"), "{err:?}");
        assert!(err.message.contains("CVE-2026-77777"), "{err:?}");
        assert!(err.message.contains("malicious build"), "{err:?}");
        let journal = std::fs::read_to_string(home.join("journal.log")).unwrap();
        assert!(
            journal.contains("event=yank-refused") && journal.contains("version=21.0.12"),
            "{journal}"
        );

        // a malformed override fails closed (usage class)
        let mut bad_ctx = test_ctx(&home);
        bad_ctx
            .env
            .insert("TEBAKO_ALLOW_YANKED".to_string(), "perhaps".to_string());
        let err = registry_selected_target(&reqs("java", ">= 21"), &github_source(), &bad_ctx)
            .unwrap_err();
        assert_eq!(err.code, crate::EX_USAGE);
        assert!(err.message.contains("InvalidOverride"), "{err:?}");

        // TEBAKO_ALLOW_YANKED=1 admits the yanked row, journaled
        let mut allow_ctx = test_ctx(&home);
        allow_ctx
            .env
            .insert("TEBAKO_ALLOW_YANKED".to_string(), "1".to_string());
        let (pref, _) =
            registry_selected_target(&reqs("java", ">= 21"), &github_source(), &allow_ctx)
                .unwrap()
                .expect("the override admits 21.0.12");
        assert_eq!(pref.version, "21.0.12");
        let journal = std::fs::read_to_string(home.join("journal.log")).unwrap();
        assert!(
            journal.contains("event=yank-bypass")
                && journal.contains("version=21.0.12")
                && journal.contains("override=TEBAKO_ALLOW_YANKED"),
            "{journal}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_registry_channel_refuses_a_quarantined_only_row_by_name() {
        let home = temp_home("chain-quarantined");
        let ctx = test_ctx(&home);
        let reg = registry_ref(
            &home,
            "tpkg-registry.yaml",
            &blocked_registry("quarantined", false),
        );
        let cfg = UserConfig {
            registries: vec![crate::config::RegistryBookEntry::bare(reg)],
            ..UserConfig::default()
        };
        let err = runtime_source(&reqs("java", ">= 21"), None, &cfg, &ctx, None).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_UNAVAILABLE);
        assert!(err.message.contains("QuarantinedPayload"), "{err:?}");
        assert!(err.message.contains("under investigation"), "{err:?}");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_withdrawn_non_selected_row_is_inert() {
        let home = temp_home("regfacet-inert");
        let ctx = test_ctx(&home);
        crate::regcache::prime(
            &home,
            "tfs:github:acme/tebako-runtime-openjdk",
            shard_era_registry(true).as_bytes(),
        )
        .unwrap();
        // the constraint excludes the withdrawn 21.0.12 — the healthy
        // 21.0.11 picks without a murmur
        let (pref, _) =
            registry_selected_target(&reqs("java", ">= 21, < 21.0.12"), &github_source(), &ctx)
                .unwrap()
                .expect("the healthy row picks");
        assert_eq!(pref.version, "21.0.11");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_registry_facet_availability_error_marks_withdrawn_rows() {
        let home = temp_home("regfacet-avail");
        let ctx = test_ctx(&home);
        crate::regcache::prime(
            &home,
            "tfs:github:acme/tebako-runtime-openjdk",
            shard_era_registry(true).as_bytes(),
        )
        .unwrap();
        let err =
            registry_selected_target(&reqs("java", ">= 25"), &github_source(), &ctx).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_UNAVAILABLE);
        let platform = platform_string();
        assert!(
            err.message.contains(&format!(
                "no released java runtime for {platform} satisfies"
            )),
            "{err:?}"
        );
        assert!(
            err.message.contains(&format!(
                "released for {platform}: 21.0.11, 21.0.12 (withdrawn)"
            )),
            "{err:?}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_registry_facet_is_uninformative_without_runtime_entries() {
        let home = temp_home("regfacet-empty");
        let ctx = test_ctx(&home);
        crate::regcache::prime(
            &home,
            "tfs:github:acme/tebako-runtime-openjdk",
            b"schema_version: 1\npayloads: []\n",
        )
        .unwrap();
        assert!(
            registry_selected_target(&reqs("java", ">= 21"), &github_source(), &ctx)
                .unwrap()
                .is_none()
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_registry_facet_ignores_a_non_github_base() {
        let home = temp_home("regfacet-nongh");
        let ctx = test_ctx(&home);
        let source = RuntimeSource {
            base: "https://mirror.invalid/releases".to_string(),
            tag: None,
            channel: "mirror-env",
            signer_pin: None,
            asset_infix: "",
            require_signed: None,
            registry: None,
            oci: None,
            artifact_stem: None,
        };
        assert!(
            registry_selected_target(&reqs("java", ">= 21"), &source, &ctx)
                .unwrap()
                .is_none()
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_unreadable_registry_is_journaled_and_uninformative() {
        let home = temp_home("regfacet-unreadable");
        let mut ctx = test_ctx(&home);
        // nothing primed + offline: the registry cannot read
        ctx.env
            .insert("TEBAKO_OFFLINE".to_string(), "1".to_string());
        assert!(
            registry_selected_target(&reqs("java", ">= 21"), &github_source(), &ctx)
                .unwrap()
                .is_none()
        );
        let journal = std::fs::read_to_string(home.join("journal.log")).unwrap();
        assert!(
            journal.contains("event=runtime-index-registry-error engine=java"),
            "{journal}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn channel_3_refuses_a_withdrawn_pick_by_name() {
        let home = temp_home("chain-registry-withdrawn");
        let ctx = test_ctx(&home);
        let reg = registry_ref(&home, "tpkg-registry.yaml", &shard_era_registry(true));
        let cfg = UserConfig {
            registries: vec![crate::config::RegistryBookEntry::bare(reg)],
            ..UserConfig::default()
        };
        let err = runtime_source(&reqs("java", ">= 21"), None, &cfg, &ctx, None).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_UNAVAILABLE);
        assert!(err.message.contains("WithdrawnPayload"), "{err:?}");
        assert!(err.message.contains("21.0.12"), "{err:?}");
        let _ = std::fs::remove_dir_all(&home);
    }

    // -----------------------------------------------------------------
    // the bundle-era fetch commit (spec 36 §4)
    // -----------------------------------------------------------------

    use runtime_bundle::{sha256_hex, write_bundle, ExpectedMember};

    /// A local "release" dir in the bundle era's shape: the
    /// `<stem>.tar.gz` (exe + image + dll members) plus its sidecar —
    /// no per-file assets at all.
    struct BundleFixture {
        release: PathBuf,
        bundle: EntryBundle,
        members: Vec<ExpectedMember>,
        placements: Vec<(String, String, bool, bool)>,
    }

    fn bundle_fixture(tag: &str, with_sidecar: bool) -> (PathBuf, BundleFixture) {
        let home = temp_home(tag);
        let release = home.join("release");
        std::fs::create_dir_all(&release).unwrap();
        let stem = "tebako-runtime-9.9.9-3.4.2-windows-ucrt64";
        let bundle_name = format!("{stem}.tar.gz");
        let exe = b"the interpreter";
        let img = b"the env image";
        let dll = b"the ruby core dll";
        write_bundle(
            &release.join(&bundle_name),
            &[
                (stem, exe, 0o755),
                ("tebako-runtime-9.9.9-3.4.2-windows-ucrt64.tfs", img, 0o444),
                ("tebako-runtime-9.9.9-3.4.2-windows-ucrt64.dll", dll, 0o644),
            ],
            None,
        );
        let bundle_sha = sha256_hex(&std::fs::read(release.join(&bundle_name)).unwrap());
        if with_sidecar {
            std::fs::write(
                release.join(format!("{bundle_name}.sha256")),
                format!("{bundle_sha}  {bundle_name}\n"),
            )
            .unwrap();
        }
        let image_name = format!("{stem}.tfs");
        let dll_name = format!("{stem}.dll");
        let fixture = BundleFixture {
            release,
            bundle: EntryBundle {
                filename: bundle_name,
                sha256: bundle_sha,
                size_bytes: None,
            },
            members: vec![
                ExpectedMember {
                    name: stem.to_string(),
                    sha256: sha256_hex(exe),
                },
                ExpectedMember {
                    name: image_name.clone(),
                    sha256: sha256_hex(img),
                },
                ExpectedMember {
                    name: dll_name.clone(),
                    sha256: sha256_hex(dll),
                },
            ],
            placements: vec![
                (stem.to_string(), stem.to_string(), true, true),
                (image_name.clone(), image_name, false, false),
                (dll_name, "x64-ucrt-ruby342.dll".to_string(), false, false),
            ],
        };
        (home, fixture)
    }

    /// Run the bundle item's commit as the plan would after streaming
    /// the bundle into staging (the transport is not under test here).
    fn run_bundle_commit(
        fixture: &BundleFixture,
        home: &Path,
        ctx: &Ctx,
    ) -> (Result<(), ResolveError>, Option<ShimError>) {
        let source = RuntimeSource {
            base: fixture.release.to_string_lossy().into_owned(),
            tag: None,
            channel: "test",
            signer_pin: None,
            asset_infix: "",
            require_signed: None,
            registry: None,
            oci: None,
            artifact_stem: None,
        };
        let trust = FetchTrust::build(&source, ctx).unwrap();
        let sink = RuntimePlanSink::default();
        let tmp = home.join("tmp").join("entry.test");
        std::fs::create_dir_all(&tmp).unwrap();
        let dir_url = fixture.release.to_string_lossy().into_owned();
        let item = runtime_bundle_item(
            &dir_url,
            true,
            &fixture.bundle,
            fixture.members.clone(),
            fixture.placements.clone(),
            None,
            &trust,
            &sink,
            ctx,
            &tmp,
            &tmp.join("resume"),
            "ruby@3.4.2;tebako=9.9.9;image",
        )
        .unwrap();
        let url = format!("{dir_url}/{}", fixture.bundle.filename);
        let staged_tmp = tmp.join("staged-bundle");
        std::fs::copy(fixture.release.join(&fixture.bundle.filename), &staged_tmp).unwrap();
        let staged = StagedArtifact {
            display: &item.display,
            reference: &item.reference,
            tmp: &staged_tmp,
            sha256: &fixture.bundle.sha256,
            origin: &url,
            size: std::fs::metadata(&staged_tmp).unwrap().len(),
        };
        let outcome = (item.commit)(&staged).map(|_| ());
        (outcome, sink.take_error())
    }

    #[test]
    fn the_bundle_commit_stages_the_exact_store_layout() {
        let (home, fixture) = bundle_fixture("commit-ok", true);
        let ctx = test_ctx(&home);
        let (outcome, refusal) = run_bundle_commit(&fixture, &home, &ctx);
        assert!(refusal.is_none(), "{refusal:?}");
        outcome.unwrap();
        let tmp = home.join("tmp").join("entry.test");
        let stem = "tebako-runtime-9.9.9-3.4.2-windows-ucrt64";
        // exe 0755 + the entry-level markers; image/dll 0444 + facet
        // markers; the dll installs under its PE name.
        let exe = tmp.join(stem);
        assert_eq!(std::fs::read(&exe).unwrap(), b"the interpreter");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                std::fs::metadata(&exe).unwrap().permissions().mode() & 0o777,
                0o755
            );
            let img = tmp.join(format!("{stem}.tfs"));
            assert_eq!(
                std::fs::metadata(&img).unwrap().permissions().mode() & 0o777,
                0o444
            );
            assert!(tmp.join("x64-ucrt-ruby342.dll").is_file());
        }
        let sha_marker = std::fs::read_to_string(tmp.join("sha256")).unwrap();
        assert_eq!(
            sha_marker,
            format!("{}  {stem}\n", sha256_hex(b"the interpreter"))
        );
        let origin = std::fs::read_to_string(tmp.join("origin")).unwrap();
        assert!(origin.contains(&fixture.bundle.filename), "{origin}");
        assert!(origin.contains(&sha256_hex(b"the interpreter")), "{origin}");
        let facet_origin = std::fs::read_to_string(tmp.join(format!("{stem}.tfs.origin"))).unwrap();
        assert!(
            facet_origin.contains(&fixture.bundle.filename),
            "{facet_origin}"
        );
        // The bundle's staged bytes + scratch are gone — only the
        // store-layout names remain.
        assert!(!tmp.join(&fixture.bundle.filename).exists());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_bundle_commit_refuses_a_missing_sidecar_by_name() {
        let (home, fixture) = bundle_fixture("commit-nosidecar", false);
        let ctx = test_ctx(&home);
        let (outcome, refusal) = run_bundle_commit(&fixture, &home, &ctx);
        assert!(outcome.is_err());
        let refusal = refusal.expect("the sink carries the precise named refusal");
        assert_eq!(refusal.code, EX_TEBAKO_UNAVAILABLE, "{refusal:?}");
        assert!(refusal.message.contains("not found"), "{refusal:?}");
        // Nothing staged: the tmp dir holds no store-layout names.
        let tmp = home.join("tmp").join("entry.test");
        assert!(!tmp
            .join("tebako-runtime-9.9.9-3.4.2-windows-ucrt64")
            .exists());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_bundle_commit_refuses_a_sidecar_disagreement_as_inconsistent() {
        let (home, fixture) = bundle_fixture("commit-badsidecar", true);
        let ctx = test_ctx(&home);
        // Re-pin the sidecar to a stranger: the release is inconsistent.
        std::fs::write(
            fixture
                .release
                .join(format!("{}.sha256", fixture.bundle.filename)),
            format!("{}  {}\n", sha64('f'), fixture.bundle.filename),
        )
        .unwrap();
        let (outcome, refusal) = run_bundle_commit(&fixture, &home, &ctx);
        assert!(outcome.is_err());
        let refusal = refusal.expect("the sink carries the precise named refusal");
        assert_eq!(refusal.code, EX_TEBAKO_SHA, "{refusal:?}");
        assert!(refusal.message.contains("inconsistent"), "{refusal:?}");
        let _ = std::fs::remove_dir_all(&home);
    }

    // -----------------------------------------------------------------
    // runtime facet resume (spec 05 §6's resume law)
    // -----------------------------------------------------------------

    /// TEBAKO_RESUME is process-global: the two resume tests serialize on
    /// this lock so neither clears the opt-in mid-run of the other.
    static FACET_RESUME_ENV_LOCK: Mutex<()> = Mutex::new(());

    /// A runtime facet's item carries the release index's digest as its
    /// RESUME ANCHOR — the pipeline pin stays unset so the commit still
    /// verifies the declared signature BEFORE the sha256 (spec 09 §4) —
    /// and the part survives the per-process staging dir's drop, so an
    /// interrupted runtime download resumes from its tail.
    #[test]
    fn a_runtime_facet_resumes_from_its_anchor_across_the_staging_drop() {
        let _guard = FACET_RESUME_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::env::set_var("TEBAKO_RESUME", "1");
        let home = temp_home("facet-resume");
        let ctx = test_ctx(&home);
        let source = RuntimeSource {
            base: "https://mirror.test/releases".to_string(),
            tag: Some("v1.0.0".to_string()),
            asset_infix: "",
            channel: "test",
            signer_pin: None,
            require_signed: None,
            registry: None,
            oci: None,
            artifact_stem: None,
        };
        let trust = FetchTrust::build(&source, &ctx).unwrap();
        let dir_url = "https://mirror.test/releases/v1.0.0";
        let asset = "tebako-runtime-1.0.0-ruby-3.3.7-test";
        let display = asset.to_string();
        let staging = home.join("staging");
        let resume_dir = home.join("resume");
        let whole: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
        let pin = tebako_resolve::sha256_hex(&whole);
        let fail_after = 950_000u64;
        let url = format!("{dir_url}/{asset}");

        // Run 1: the stream dies after 95% of the bytes.
        struct KillAt {
            whole: Vec<u8>,
            fail_after: u64,
        }
        impl Transport for KillAt {
            fn get(&self, _url: &str) -> Result<Vec<u8>, tebako_http::FetchError> {
                Ok(self.whole.clone())
            }
            fn stream(
                &self,
                _url: &str,
                writer: &mut dyn std::io::Write,
                _on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
            ) -> Result<u64, tebako_http::FetchError> {
                writer
                    .write_all(&self.whole[..self.fail_after as usize])
                    .unwrap();
                Err(tebako_http::FetchError::Cancelled("killed".to_string()))
            }
        }
        {
            let sink = RuntimePlanSink::default();
            let item = runtime_facet_item(
                dir_url,
                false,
                asset,
                asset,
                &pin,
                None,
                &trust,
                &sink,
                &ctx,
                &staging,
                &resume_dir,
                true,
                true,
                "ruby@3.3.7;tebako=1.0.0;image",
            )
            .unwrap();
            assert!(
                item.sha256_pin.is_none(),
                "no pipeline pin before the signature"
            );
            let anchor = item
                .resume
                .as_ref()
                .expect("the facet carries a resume anchor");
            assert_eq!(anchor.pin, pin);
            assert_eq!(anchor.dir, resume_dir);
            let progress = ProgressSet::new(Vec::new(), false);
            execute_plan(
                &KillAt {
                    whole: whole.clone(),
                    fail_after,
                },
                FetchPlan::new("runtime facet", vec![item]),
                1,
                Some(&progress),
            )
            .unwrap();
            assert!(sink.take_error().is_none());
        }
        let part = tebako_resolve::resume::part_path(&resume_dir, &display, &pin);
        assert_eq!(
            std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0),
            fail_after,
            "the killed attempt's bytes survived in the resume dir"
        );
        // download_runtime drops its per-process staging dir on failure:
        // the part is outside it and survives.
        let _ = std::fs::remove_dir_all(&staging);

        // Run 2: the resumed leg moves only the tail and the commit
        // verifies the sha (signature absent in this fixture, so the
        // commit's sha check is what lands the bytes).
        struct TailOnly {
            whole: Vec<u8>,
            served: std::sync::Arc<std::sync::atomic::AtomicU64>,
            seen_offset: std::sync::Arc<std::sync::atomic::AtomicU64>,
        }
        impl Transport for TailOnly {
            fn get(&self, _url: &str) -> Result<Vec<u8>, tebako_http::FetchError> {
                panic!("the whole object must not be fetched on a resumed run");
            }
            fn stream(
                &self,
                _url: &str,
                _writer: &mut dyn std::io::Write,
                _on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
            ) -> Result<u64, tebako_http::FetchError> {
                panic!("the whole stream must not run on a resumed run");
            }
            fn stream_range_to(
                &self,
                _url: &str,
                _header: Option<(&str, &str)>,
                have: u64,
                path: &Path,
                on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
            ) -> Result<tebako_resolve::transport::RangeStream, tebako_http::FetchError>
            {
                use std::io::Write as _;
                self.seen_offset
                    .store(have, std::sync::atomic::Ordering::SeqCst);
                let tail = &self.whole[have as usize..];
                let mut file = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .unwrap();
                file.write_all(tail).unwrap();
                self.served
                    .fetch_add(tail.len() as u64, std::sync::atomic::Ordering::SeqCst);
                if let Some(cb) = on_progress {
                    cb(tail.len() as u64, Some(self.whole.len() as u64));
                }
                Ok(tebako_resolve::transport::RangeStream::Partial {
                    written: tail.len() as u64,
                })
            }
        }
        let served = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let seen_offset = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        {
            let sink = RuntimePlanSink::default();
            let item = runtime_facet_item(
                dir_url,
                false,
                asset,
                asset,
                &pin,
                None,
                &trust,
                &sink,
                &ctx,
                &staging,
                &resume_dir,
                true,
                true,
                "ruby@3.3.7;tebako=1.0.0;image",
            )
            .unwrap();
            let progress = ProgressSet::new(Vec::new(), false);
            execute_plan(
                &TailOnly {
                    whole: whole.clone(),
                    served: std::sync::Arc::clone(&served),
                    seen_offset: std::sync::Arc::clone(&seen_offset),
                },
                FetchPlan::new("runtime facet", vec![item]),
                1,
                Some(&progress),
            )
            .unwrap();
            std::env::remove_var("TEBAKO_RESUME");
            assert!(sink.take_error().is_none());
        }
        let total = whole.len() as u64;
        let moved = served.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            seen_offset.load(std::sync::atomic::Ordering::SeqCst),
            fail_after,
            "the range asked for the remainder"
        );
        assert_eq!(moved, total - fail_after);
        assert!(
            moved * 10 < total,
            "the resumed leg moved {moved} of {total}"
        );
        assert_eq!(std::fs::read(staging.join(asset)).unwrap(), whole);
        let marker = std::fs::read_to_string(staging.join("sha256")).unwrap();
        assert!(marker.contains(&pin), "{marker}");
        let origin = std::fs::read_to_string(staging.join("origin")).unwrap();
        assert!(origin.contains(&url), "{origin}");
        assert!(!part.exists(), "the part is consumed by the commit");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A runtime facet commit refusal (the signature or sha check) drops
    /// the anchored part — the refused bytes never wedge the next run.
    #[test]
    fn a_runtime_facet_commit_refusal_discards_the_anchor_part() {
        let _guard = FACET_RESUME_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::env::set_var("TEBAKO_RESUME", "1");
        let home = temp_home("facet-refuse");
        let ctx = test_ctx(&home);
        let source = RuntimeSource {
            base: "https://mirror.test/releases".to_string(),
            tag: Some("v1.0.0".to_string()),
            asset_infix: "",
            channel: "test",
            signer_pin: None,
            require_signed: None,
            registry: None,
            oci: None,
            artifact_stem: None,
        };
        let trust = FetchTrust::build(&source, &ctx).unwrap();
        let dir_url = "https://mirror.test/releases/v1.0.0";
        let asset = "tebako-runtime-1.0.0-ruby-3.3.7-test";
        let display = asset.to_string();
        let staging = home.join("staging");
        let resume_dir = home.join("resume");
        let whole = b"0123456789abcdef".to_vec();

        // The release index pins a DIFFERENT digest: the stream resumes
        // to the full object and the commit's sha compare refuses it.
        let wrong_pin = "f".repeat(64);
        let run_part = tebako_resolve::resume::part_path(&resume_dir, &display, &wrong_pin);
        std::fs::create_dir_all(&resume_dir).unwrap();
        std::fs::write(&run_part, &whole[..6]).unwrap();
        let sink = RuntimePlanSink::default();
        let item = runtime_facet_item(
            dir_url,
            false,
            asset,
            asset,
            &wrong_pin,
            None,
            &trust,
            &sink,
            &ctx,
            &staging,
            &resume_dir,
            true,
            true,
            "ruby@3.3.7;tebako=1.0.0;image",
        )
        .unwrap();
        struct RangeTail {
            whole: Vec<u8>,
        }
        impl Transport for RangeTail {
            fn get(&self, _url: &str) -> Result<Vec<u8>, tebako_http::FetchError> {
                Ok(self.whole.clone())
            }
            fn stream(
                &self,
                _url: &str,
                _writer: &mut dyn std::io::Write,
                _on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
            ) -> Result<u64, tebako_http::FetchError> {
                panic!("the part must be continued, not restarted");
            }
            fn stream_range_to(
                &self,
                _url: &str,
                _header: Option<(&str, &str)>,
                have: u64,
                path: &Path,
                _on_progress: Option<&mut dyn FnMut(u64, Option<u64>) -> bool>,
            ) -> Result<tebako_resolve::transport::RangeStream, tebako_http::FetchError>
            {
                use std::io::Write as _;
                let tail = &self.whole[have as usize..];
                let mut file = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .unwrap();
                file.write_all(tail).unwrap();
                Ok(tebako_resolve::transport::RangeStream::Partial {
                    written: tail.len() as u64,
                })
            }
        }
        let progress = ProgressSet::new(Vec::new(), false);
        let err = execute_plan(
            &RangeTail {
                whole: whole.clone(),
            },
            FetchPlan::new("runtime facet", vec![item]),
            1,
            Some(&progress),
        )
        .unwrap_err();
        std::env::remove_var("TEBAKO_RESUME");
        assert!(matches!(err, ResolveError::Commit { .. }), "{err:?}");
        let refusal = sink.take_error().expect("the commit's precise refusal");
        assert_eq!(refusal.code, EX_TEBAKO_SHA);
        assert!(
            !run_part.exists(),
            "the refused bytes must not survive as a part"
        );
        assert!(!staging.join(asset).exists());
        let _ = std::fs::remove_dir_all(&home);
    }

    // -----------------------------------------------------------------
    // the bundle-era lazy gate (spec 39 §7, the witness of spec 36 §3)
    // -----------------------------------------------------------------

    #[test]
    fn the_lazy_arm_gates_on_the_co_publish_witness() {
        // The per-file era: the opt-in alone engages the arm (unchanged).
        assert!(lazy_arm_engages(true, false, false));
        assert!(lazy_arm_engages(true, false, true));
        // A bundle-declaring shard engages the arm ONLY when it also
        // carries the co-publish witness — without it the shard stays
        // eager by construction (its one tar fetch IS the runtime).
        assert!(lazy_arm_engages(true, true, true));
        assert!(!lazy_arm_engages(true, true, false));
        // The witness never substitutes for the opt-in.
        assert!(!lazy_arm_engages(false, true, true));
        assert!(!lazy_arm_engages(false, false, true));
    }

    #[test]
    fn the_lazy_item_commit_writes_the_cache_then_the_descriptor() {
        let dir = temp_home("lazy-item");
        let seed = tpkg::lazy::LazySeed {
            source: "file:///fixture/image.tfs".to_string(),
            sha256: "a".repeat(64),
            blksum_sha256: "b".repeat(64),
            size_bytes: 14,
            group_count: 1,
            startup: Vec::new(),
        };
        let sidecar = b"{\"schema_version\":1}".to_vec();
        let item = runtime_lazy_image_item("image.tfs", &seed, &sidecar, &dir);
        // The executor's lazy arm hands the commit a synthesized staged
        // artifact whose tmp never exists — the commit must not touch it.
        let reference = Reference::parse(&seed.source).unwrap();
        let tmp = dir.join("never-created.bin");
        let sha = seed.sha256.clone();
        let origin = seed.source.clone();
        let staged = StagedArtifact {
            display: "image.tfs",
            reference: &reference,
            tmp: &tmp,
            sha256: &sha,
            origin: &origin,
            size: 14,
        };
        (item.commit)(&staged).expect("the commit lands");
        // The sidecar cache landed byte-for-byte…
        assert_eq!(
            std::fs::read(tpkg::lazy::blksum_cache_path(&dir, "image.tfs")).unwrap(),
            sidecar
        );
        // …and the descriptor commit point names the seed.
        assert_eq!(
            tpkg::lazy::read_descriptor(&dir, "image.tfs").unwrap(),
            Some(seed)
        );
        assert!(!tmp.exists(), "the synthesized tmp stays untouched");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_engaged_arm_alone_supersedes_the_bundle_fetch() {
        // The plan-commit side of the gate: only the ENGAGED arm drops
        // the bundle from the fetch plan; Eager and the loud Fallback
        // both keep it (the eager default on bundle-era lines stays the
        // bundle fetch, spec 39 §7).
        let seed = LazyPlan::Lazy(
            Box::new(tpkg::lazy::LazySeed {
                source: "file:///fixture/image.tfs".to_string(),
                sha256: "a".repeat(64),
                blksum_sha256: "b".repeat(64),
                size_bytes: 14,
                group_count: 1,
                startup: Vec::new(),
            }),
            b"{}".to_vec(),
        );
        assert!(seed.engaged());
        assert!(!LazyPlan::Eager.engaged());
        assert!(!LazyPlan::Fallback("blksum-missing").engaged());
    }

    #[test]
    fn the_witness_scopes_to_the_matched_entry() {
        // A multi-entry monolith: one leg's witness never arms another
        // leg's gate — the witness is the SHARD's top-level key (spec 36
        // §3), read off the identity-matched entry.
        let index = tebako_json::parse(
            r#"[
            {"tebako_version": "0.17.0", "ruby_version": "4.0.7", "platform": "macos-arm64",
                "filename": "exe-mac", "per_file_assets": true,
                "bundle": {"filename": "mac.tar.gz", "sha256": "cc"}},
            {"tebako_version": "0.17.0", "ruby_version": "4.0.7", "platform": "linux-x86_64",
                "filename": "exe-linux",
                "bundle": {"filename": "linux.tar.gz", "sha256": "dd"}}
        ]"#,
        )
        .unwrap();
        let mac = release_index_entry(&index, "ruby", "4.0.7", "0.17.0", "macos-arm64")
            .expect("the macos entry matches");
        let linux = release_index_entry(&index, "ruby", "4.0.7", "0.17.0", "linux-x86_64")
            .expect("the linux entry matches");
        assert!(lazy_arm_engages(
            true,
            entry_bundle(mac).is_some(),
            entry_per_file_assets(mac)
        ));
        assert!(!lazy_arm_engages(
            true,
            entry_bundle(linux).is_some(),
            entry_per_file_assets(linux)
        ));
    }

    // -----------------------------------------------------------------
    // the OCI runtime lane (spec 38 §5.4)
    // -----------------------------------------------------------------

    /// The OCI credential chain's tier 3 reads `$DOCKER_CONFIG/config.json`
    /// (else `~/.docker/…`) — the developer machine's own config must not
    /// leak into these tests. One shared empty dir, so the parallel set
    /// is benign (tebako-resolve's OCI tests keep the same discipline).
    fn isolate_docker_config() {
        let dir = std::env::temp_dir().join(format!(
            "tebako-shim-oci-docker-config-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("DOCKER_CONFIG", &dir);
    }

    /// One canned distribution answer.
    #[derive(Clone)]
    struct OciAnswer {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    /// The mock distribution endpoint: URL-keyed answers, every request
    /// logged (the never-fetch assertions read the log). Unknown URLs
    /// answer 404 with a distribution error body — the same
    /// classification input a real registry serves.
    struct OciDistMock {
        answers: std::collections::HashMap<String, OciAnswer>,
        seen: Mutex<Vec<String>>,
    }

    impl OciDistMock {
        fn new() -> Self {
            OciDistMock {
                answers: std::collections::HashMap::new(),
                seen: Mutex::new(Vec::new()),
            }
        }

        fn ok(mut self, url: &str, headers: &[(&str, String)], body: &[u8]) -> Self {
            self.answers.insert(
                url.to_string(),
                OciAnswer {
                    status: 200,
                    headers: headers
                        .iter()
                        .map(|(k, v)| (k.to_string(), v.clone()))
                        .collect(),
                    body: body.to_vec(),
                },
            );
            self
        }

        fn requested(&self, needle: &str) -> bool {
            self.seen.lock().unwrap().iter().any(|u| u.contains(needle))
        }

        fn seen_len(&self) -> usize {
            self.seen.lock().unwrap().len()
        }
    }

    impl Transport for OciDistMock {
        fn get(&self, url: &str) -> Result<Vec<u8>, tebako_http::FetchError> {
            // The plan pipeline's OCI stream rides `stream_distribution`,
            // whose Transport default buffers through `get`.
            self.seen.lock().unwrap().push(url.to_string());
            match self.answers.get(url) {
                Some(a) if a.status == 200 => Ok(a.body.clone()),
                _ => Err(tebako_http::FetchError::IndexUnavailable(format!(
                    "{url} (the OCI mock serves mapped 200 answers only)"
                ))),
            }
        }

        fn get_raw(
            &self,
            url: &str,
            _accept: Option<&str>,
            _header: Option<(&str, &str)>,
        ) -> Result<tebako_http::RawResponse, tebako_http::FetchError> {
            self.seen.lock().unwrap().push(url.to_string());
            match self.answers.get(url) {
                Some(a) => Ok(tebako_http::RawResponse::new(
                    a.status,
                    a.headers.clone(),
                    a.body.clone(),
                )),
                None => Ok(tebako_http::RawResponse::new(
                    404,
                    Vec::new(),
                    br#"{"errors":[{"code":"MANIFEST_UNKNOWN","message":"mock: unknown url"}]}"#
                        .to_vec(),
                )),
            }
        }
    }

    /// The OCI wire constants (spec 38 §3 — the fixtures pin the exact
    /// wire shape the adapter parses).
    const OCI_MANIFEST_MT: &str = "application/vnd.oci.image.manifest.v1+json";
    const OCI_EMPTY_CONFIG_MT: &str = "application/vnd.oci.empty.v1+json";
    const OCI_EMPTY_CONFIG_DIGEST: &str =
        "sha256:44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a";
    const OCI_ANNOTATION_TITLE: &str = "org.opencontainers.image.title";
    const OCI_ANNOTATION_SHARD: &str = "org.tebako.runtime.shard";
    const OCI_ANNOTATION_SIG_SUBJECT: &str = "org.tebako.signature.subject";
    const OCI_ANNOTATION_SIG_KEYID: &str = "org.tebako.signature.keyid";

    fn oci_json_escape(s: &str) -> String {
        s.replace('\\', "\\\\").replace('"', "\\\"")
    }

    /// One OCI manifest body (spec 38 §3's shape): the canonical empty
    /// config, exactly one layer, the title + extra annotations.
    fn oci_manifest(
        class: tebako_resolve::ArtifactClass,
        title: &str,
        blob: &[u8],
        extra: &[(&str, &str)],
    ) -> (Vec<u8>, String) {
        let layer_hex = sha256_hex(blob);
        let extras = extra
            .iter()
            .map(|(k, v)| format!(r#", "{k}": "{}""#, oci_json_escape(v)))
            .collect::<String>();
        let body = format!(
            r#"{{"schemaVersion": 2, "mediaType": "{OCI_MANIFEST_MT}",
  "artifactType": "{}",
  "config": {{"mediaType": "{OCI_EMPTY_CONFIG_MT}", "digest": "{OCI_EMPTY_CONFIG_DIGEST}", "size": 2}},
  "layers": [{{"mediaType": "{}", "digest": "sha256:{layer_hex}", "size": {}}}],
  "annotations": {{"{OCI_ANNOTATION_TITLE}": "{title}"{extras}}}}}"#,
            class.artifact_type(),
            class.layer_media_type(),
            blob.len(),
        );
        let hex = sha256_hex(body.as_bytes());
        (body.into_bytes(), hex)
    }

    /// A spec 38 §5.4 publish over the mock distribution endpoint.
    struct OciPublish {
        mock: OciDistMock,
        stem: String,
        manifest_hex: String,
        bundle_hex: String,
        exe: Vec<u8>,
        image: Vec<u8>,
    }

    /// Build the bundle bytes (exe + image members) and serve the whole
    /// publish: the stem-tag RuntimeBundle manifest (its shard annotation
    /// carrying the spec 36 §3 shard), the digest re-resolve, the blob —
    /// and, when `sign` names a key, the shard's declared bundle
    /// signature plus (when `serve_signature`) the signature sibling
    /// publish. `shard_bundle_pin` tampers the shard's bundle pin away
    /// from the layer digest (the 70-class leg).
    /// The stem spells the NEW-era grammar (tebako#716, era law rule 6):
    /// the OCI lane opened after the grammar change, so the selector-less
    /// default tag composes `tebako-runtime-<ver>-<engine>-<lv>-<platform>`
    /// only — pre-#716 lines never publish to OCI (spec 38 §7).
    fn oci_publish(
        tag: &str,
        sign: Option<&tebako_signer::PressKey>,
        serve_signature: bool,
        shard_bundle_pin: Option<String>,
    ) -> OciPublish {
        let stem = format!("tebako-runtime-2.5.0-temurin-21.0.12-{}", platform_string());
        let bundle_name = format!("{stem}.tar.gz");
        let image_name = format!("{stem}.tfs");
        let exe = b"the OCI interpreter\n".to_vec();
        let image = b"the OCI env image\n".to_vec();
        let scratch = temp_home(tag);
        let bundle_path = scratch.join(&bundle_name);
        write_bundle(
            &bundle_path,
            &[
                (stem.as_str(), exe.as_slice(), 0o755),
                (image_name.as_str(), image.as_slice(), 0o444),
            ],
            None,
        );
        let bundle = std::fs::read(&bundle_path).unwrap();
        let _ = std::fs::remove_dir_all(&scratch);
        let bundle_hex = sha256_hex(&bundle);
        // The shard the manifest's annotation carries (spec 36 §3): the
        // identity triple, the per-member pins, the bundle block — the
        // declared signature inside the bundle block (tpkg's facet
        // grammar), its asc naming the derived sibling tag.
        let sig_block = sign
            .map(|k| {
                format!(
                    r#", "signature": {{"keyid": "{}", "asc": "{}"}}"#,
                    k.keyid_hex(),
                    tebako_resolve::signature_tag(&bundle_hex)
                )
            })
            .unwrap_or_default();
        let shard = format!(
            r#"{{"tebako_version": "2.5.0", "contract_era": 2, "contract_version": 2, "mount_root": "/__tfs__", "implementation": "temurin", "java_version": "21.0.12", "platform": "{}", "filename": "{stem}", "sha256": "{}", "image": {{"filename": "{image_name}", "sha256": "{}"}}, "bundle": {{"filename": "{bundle_name}", "sha256": "{}"{sig_block}}}}}"#,
            platform_string(),
            sha256_hex(&exe),
            sha256_hex(&image),
            shard_bundle_pin.unwrap_or_else(|| bundle_hex.clone()),
        );
        let (manifest, manifest_hex) = oci_manifest(
            tebako_resolve::ArtifactClass::RuntimeBundle,
            &bundle_name,
            &bundle,
            &[(OCI_ANNOTATION_SHARD, &shard)],
        );
        let mut mock = OciDistMock::new()
            .ok(
                &format!("https://reg.example/v2/runtimes/openjdk/manifests/{stem}"),
                &[("Docker-Content-Digest", format!("sha256:{manifest_hex}"))],
                &manifest,
            )
            .ok(
                &format!("https://reg.example/v2/runtimes/openjdk/manifests/sha256:{manifest_hex}"),
                &[("Docker-Content-Digest", format!("sha256:{manifest_hex}"))],
                &manifest,
            )
            .ok(
                &format!("https://reg.example/v2/runtimes/openjdk/blobs/sha256:{bundle_hex}"),
                &[],
                &bundle,
            );
        if let (Some(key), true) = (sign, serve_signature) {
            let asc = tebako_signer::sign_detached(&bundle, &key.secret_key, &key.fingerprint)
                .expect("sign the fixture bundle");
            let asc_hex = sha256_hex(&asc);
            let sig_tag = tebako_resolve::signature_tag(&bundle_hex);
            let subject = format!("sha256:{bundle_hex}");
            let keyid = key.keyid_hex();
            let (sig_manifest, sig_hex) = oci_manifest(
                tebako_resolve::ArtifactClass::Signature,
                &sig_tag,
                &asc,
                &[
                    (OCI_ANNOTATION_SIG_SUBJECT, subject.as_str()),
                    (OCI_ANNOTATION_SIG_KEYID, keyid.as_str()),
                ],
            );
            mock = mock
                .ok(
                    &format!("https://reg.example/v2/runtimes/openjdk/manifests/{sig_tag}"),
                    &[("Docker-Content-Digest", format!("sha256:{sig_hex}"))],
                    &sig_manifest,
                )
                .ok(
                    &format!("https://reg.example/v2/runtimes/openjdk/blobs/sha256:{asc_hex}"),
                    &[],
                    &asc,
                );
        }
        OciPublish {
            mock,
            stem,
            manifest_hex,
            bundle_hex,
            exe,
            image,
        }
    }

    /// The OCI-rows registry (the §5.4 shape): per-triplet bundle-era
    /// rows riding a SELECTOR-LESS `tfs+oci:` release.ref (the bundle
    /// stem tags at fetch time); `signed_row` pins the newer row's
    /// signature keyid (asc-less — derived over OCI, spec 38 §3). The
    /// artifact spellings are the NEW-era grammar (tebako#716, era law
    /// rule 6 — pre-#716 lines never publish to OCI), witnessing the
    /// tebako line with the engine segment in place.
    fn oci_release_ref_registry(signed_row: bool) -> String {
        let host = tpkg::Platform::host();
        let triplet = host.as_triplet();
        let asset = host.release_asset_name();
        let signature = if signed_row {
            "        signature: {keyid: 'efc3c250f7862a48'}\n"
        } else {
            ""
        };
        format!(
            "schema_version: 1\npayloads:\n  - name: tebako-runtime-openjdk\n    kind: runtime\n    engine: java\n    implementation: temurin\n    versions:\n      - version: '21.0.11'\n        platforms:\n          {triplet}: {{artifact: tebako-runtime-2.5.0-temurin-21.0.11-{asset}.tar.gz, sha256: '{}'}}\n        release: {{ref: 'tfs+oci://reg.example/runtimes/openjdk'}}\n      - version: '21.0.12'\n        platforms:\n          {triplet}: {{artifact: tebako-runtime-2.5.0-temurin-21.0.12-{asset}.tar.gz, sha256: '{}'}}\n        release: {{ref: 'tfs+oci://reg.example/runtimes/openjdk'}}\n{signature}",
            sha64('a'),
            sha64('b'),
        )
    }

    /// The temp home wired for an OCI edge: the registry file plus
    /// config.yaml's book entry, the credential chain isolated from the
    /// developer machine's docker config.
    fn oci_edge_home(tag: &str, registry_yaml: &str) -> (PathBuf, Ctx) {
        isolate_docker_config();
        let home = temp_home(tag);
        let reg = registry_ref(&home, "tpkg-registry.yaml", registry_yaml);
        std::fs::write(
            home.join("config.yaml"),
            format!("registries:\n  - '{reg}'\n"),
        )
        .unwrap();
        let ctx = test_ctx(&home);
        (home, ctx)
    }

    /// The full dispatch-time edge against the mock distribution
    /// endpoint (production rides HttpTransport — this is its seam).
    fn resolve_oci_edge(mock: &OciDistMock, ctx: &Ctx) -> Result<CachedRuntime, ShimError> {
        resolve_runtime_edge_with(
            mock,
            "java",
            Some("temurin"),
            &tpkg::Constraint::new(">= 21").unwrap(),
            None,
            None,
            true,
            ctx,
        )
    }

    #[test]
    fn channel_3_answers_an_oci_release_ref_row() {
        let home = temp_home("chain-oci-ref");
        let ctx = test_ctx(&home);
        let reg = registry_ref(&home, "tpkg-registry.yaml", &oci_release_ref_registry(true));
        let cfg = UserConfig {
            registries: vec![crate::config::RegistryBookEntry::bare(reg.clone())],
            ..UserConfig::default()
        };
        let source = runtime_source(&reqs("java", ">= 21"), None, &cfg, &ctx, None).unwrap();
        assert_eq!(source.channel, "registry");
        // The display base is the locator's spelling (journal/error text
        // only — the fetch rides `oci`).
        assert_eq!(source.base, "tfs+oci://reg.example/runtimes/openjdk");
        assert_eq!(source.tag, None);
        assert_eq!(source.asset_infix, "");
        let oci = source.oci.as_ref().expect("the OCI arm answered");
        assert_eq!(oci.host, "reg.example");
        assert_eq!(oci.repo, "runtimes/openjdk");
        assert_eq!(oci.tag, None, "selector-less: the stem tags at fetch time");
        assert_eq!(oci.digest, None);
        assert_eq!(oci.sha256, None);
        // the picked row's signature pin + the channel-3 bookkeeping
        assert_eq!(source.signer_pin.as_deref(), Some("efc3c250f7862a48"));
        let booked = source.registry.as_ref().expect("channel-3 bookkeeping");
        assert!(!booked.channel_oci);
        assert_eq!(booked.reg_ref, reg);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// tebako#842's fixture: the rows carry the factory COMPOSITE
    /// (`<lang>-<wrapper>`), as every published runtime registry does;
    /// under the plain-wins rule a composite ranks BELOW its plain
    /// language version, so a pin anchored at the published language
    /// version matches only through the derived language part.
    fn composite_row_registry() -> String {
        let host = tpkg::Platform::host();
        let triplet = host.as_triplet();
        let asset = host.release_asset_name();
        format!(
            "schema_version: 1\npayloads:\n  - name: tebako-runtime-openjdk\n    kind: runtime\n    engine: java\n    implementation: temurin\n    versions:\n      - version: '21.0.11-2.5.0'\n        platforms:\n          {triplet}: {{artifact: tebako-runtime-2.5.0-temurin-21.0.11-{asset}.tar.gz, sha256: '{}'}}\n        release: {{ref: 'tfs+oci://reg.example/runtimes/openjdk'}}\n      - version: '21.0.12-2.5.0'\n        platforms:\n          {triplet}: {{artifact: tebako-runtime-2.5.0-temurin-21.0.12-{asset}.tar.gz, sha256: '{}'}}\n        release: {{ref: 'tfs+oci://reg.example/runtimes/openjdk'}}\n        signature: {{keyid: 'efc3c250f7862a48'}}\n",
            sha64('a'),
            sha64('b'),
        )
    }

    #[test]
    fn a_language_pin_matches_the_composite_registry_row() {
        let home = temp_home("pin-composite-row");
        let ctx = test_ctx(&home);
        let reg = registry_ref(&home, "tpkg-registry.yaml", &composite_row_registry());
        let cfg = UserConfig {
            registries: vec![crate::config::RegistryBookEntry::bare(reg.clone())],
            ..UserConfig::default()
        };
        // The pin anchors AT the row's published language version
        // (`21.0.12-2.5.0`'s language part IS `21.0.12`); before the
        // derivation every row ranked below the pin and no row matched.
        for pin in [">= 21.0.12", "= 21.0.12", "~> 21.0.12"] {
            let source = runtime_source(&reqs("java", pin), None, &cfg, &ctx, None)
                .unwrap_or_else(|e| panic!("{pin}: {}", e.message));
            assert_eq!(source.channel, "registry", "{pin}");
            // The 21.0.12 row's signature pin (absent on the 21.0.11
            // row) witnesses WHICH row the pick landed on.
            assert_eq!(
                source.signer_pin.as_deref(),
                Some("efc3c250f7862a48"),
                "{pin}"
            );
        }
        // Control: a pin above every row finds no registry source, and
        // the chain-empty refusal names the pin it evaluated.
        let err = runtime_source(&reqs("java", ">= 21.0.13"), None, &cfg, &ctx, None).unwrap_err();
        assert!(err.message.contains("\">= 21.0.13\""), "{}", err.message);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The `channel: oci` book fixture: the rows ride a normal git-host
    /// release.ref; the per-triplet `oci:` mirror carries the full OCI
    /// locator (`with_mirror` = false drops the field for the
    /// fail-closed leg).
    fn channel_oci_registry(with_mirror: bool) -> String {
        let host = tpkg::Platform::host();
        let triplet = host.as_triplet();
        let asset = host.release_asset_name();
        let mirror = if with_mirror {
            format!(
                ", oci: 'tfs+oci://ghcr.io/acme/openjdk-runtime:21.0.12-{triplet}?sha256={}'",
                sha64('c')
            )
        } else {
            String::new()
        };
        format!(
            "schema_version: 1\npayloads:\n  - name: tebako-runtime-openjdk\n    kind: runtime\n    engine: java\n    implementation: temurin\n    versions:\n      - version: '21.0.12'\n        platforms:\n          {triplet}: {{artifact: tebako-runtime-2.5.0-21.0.12-{asset}.tar.gz, sha256: '{}'{mirror}}}\n        release: {{ref: 'tfs:github:acme/tebako-runtime-openjdk:v2.5.1'}}\n        signature: {{keyid: 'efc3c250f7862a48', asc: 'tebako-runtime-2.5.0-21.0.12-{asset}.tar.gz.asc'}}\n",
            sha64('b'),
        )
    }

    fn channel_oci_book(reference: String) -> UserConfig {
        UserConfig {
            registries: vec![crate::config::RegistryBookEntry {
                reference,
                name: Some("corp".to_string()),
                default: false,
                require_signed: false,
                channel: Some(crate::config::BookChannel::Oci),
                signing_fingerprint: None,
                mirror_index: None,
            }],
            ..UserConfig::default()
        }
    }

    #[test]
    fn channel_oci_routes_the_row_through_its_mirror_field() {
        let home = temp_home("chain-oci-book");
        let ctx = test_ctx(&home);
        let reg = registry_ref(&home, "tpkg-registry.yaml", &channel_oci_registry(true));
        let cfg = channel_oci_book(reg);
        let source = runtime_source(&reqs("java", ">= 21"), None, &cfg, &ctx, None).unwrap();
        assert_eq!(source.channel, "registry");
        let oci = source.oci.as_ref().expect("the mirror field answered");
        assert_eq!(oci.host, "ghcr.io");
        assert_eq!(oci.repo, "acme/openjdk-runtime");
        // The mirror carries the full locator — used verbatim, never
        // re-derived (spec 38 §11).
        let triplet = tpkg::Platform::host().as_triplet();
        assert_eq!(
            oci.tag.as_deref(),
            Some(format!("21.0.12-{triplet}").as_str())
        );
        assert_eq!(oci.sha256.as_deref(), Some(sha64('c').as_str()));
        let booked = source.registry.as_ref().unwrap();
        assert!(booked.channel_oci);
        assert_eq!(booked.alias.as_deref(), Some("corp"));
        assert_eq!(source.signer_pin.as_deref(), Some("efc3c250f7862a48"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn channel_oci_refuses_a_row_lacking_the_mirror_by_name() {
        let home = temp_home("chain-oci-no-mirror");
        let ctx = test_ctx(&home);
        let reg = registry_ref(&home, "tpkg-registry.yaml", &channel_oci_registry(false));
        let cfg = channel_oci_book(reg);
        let err = runtime_source(&reqs("java", ">= 21"), None, &cfg, &ctx, None).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST);
        assert!(err.message.contains("carries no `oci:` locator"), "{err:?}");
        assert!(err.message.contains("never a silent fallback"), "{err:?}");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn channel_oci_refuses_a_universal_row_by_name() {
        let home = temp_home("chain-oci-universal");
        let ctx = test_ctx(&home);
        let reg = registry_ref(
            &home,
            "tpkg-registry.yaml",
            r#"
schema_version: 1
payloads:
  - name: tebako-runtime-openjdk
    kind: runtime
    engine: java
    implementation: temurin
    versions:
      - version: '21.0.12'
        platforms: universal
        release: {ref: 'tfs:github:acme/tebako-runtime-openjdk:v2.5.1'}
"#,
        );
        let cfg = channel_oci_book(reg);
        let err = runtime_source(&reqs("java", ">= 21"), None, &cfg, &ctx, None).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST);
        assert!(err.message.contains("is universal"), "{err:?}");
        assert!(err.message.contains("per-triplet only"), "{err:?}");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_registry_facet_refines_an_oci_row_to_its_pref() {
        let home = temp_home("regfacet-oci");
        let ctx = test_ctx(&home);
        let reg = registry_ref(
            &home,
            "tpkg-registry.yaml",
            &oci_release_ref_registry(false),
        );
        let cfg = UserConfig {
            registries: vec![crate::config::RegistryBookEntry::bare(reg)],
            ..UserConfig::default()
        };
        let source = runtime_source(&reqs("java", ">= 21"), None, &cfg, &ctx, None).unwrap();
        let (pref, source) = registry_selected_target(&reqs("java", ">= 21"), &source, &ctx)
            .unwrap()
            .expect("an informative registry picks");
        assert_eq!(pref.version, "21.0.12");
        assert_eq!(pref.tebako, "2.5.0", "the artifact stem witnesses the line");
        let oci = source
            .oci
            .as_ref()
            .expect("the OCI arm survives the refinement");
        assert_eq!(oci.tag, None);
        assert_eq!(source.channel, "registry");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_oci_lane_installs_the_store_entry_the_git_host_lane_stages() {
        let publish = oci_publish("oci-e2e-publish", None, false, None);
        let (home, ctx) = oci_edge_home("oci-e2e", &oci_release_ref_registry(false));
        let rt = resolve_oci_edge(&publish.mock, &ctx).unwrap();
        assert_eq!(rt.lang_version, "21.0.12");
        assert_eq!(rt.tebako_version, "2.5.0");
        let entry = home
            .join("runtimes")
            .join(format!("java-21.0.12-2.5.0-{}", platform_string()));
        assert_eq!(rt.dir, entry);
        // The spec 05 §3 store layout — indistinguishable from a git-host
        // bundle install (the shared commit tail): exe 0755 + the
        // entry-level markers, image 0444 + its facet markers, the
        // cached one-entry card.
        let exe = entry.join(&publish.stem);
        assert_eq!(std::fs::read(&exe).unwrap(), publish.exe);
        let image = entry.join(format!("{}.tfs", publish.stem));
        assert_eq!(std::fs::read(&image).unwrap(), publish.image);
        assert_eq!(rt.image.as_deref(), Some(image.as_path()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                std::fs::metadata(&exe).unwrap().permissions().mode() & 0o777,
                0o755
            );
            assert_eq!(
                std::fs::metadata(&image).unwrap().permissions().mode() & 0o777,
                0o444
            );
        }
        let sha_marker = std::fs::read_to_string(entry.join("sha256")).unwrap();
        assert_eq!(
            sha_marker,
            format!("{}  {}\n", sha256_hex(&publish.exe), publish.stem)
        );
        // The origin markers are the one divergence — the digest-pinned
        // OCI origin (spec 38 §5.5).
        let origin = std::fs::read_to_string(entry.join("origin")).unwrap();
        assert!(
            origin.contains(&format!(
                "url=tfs+oci://reg.example/runtimes/openjdk@sha256:{}",
                publish.manifest_hex
            )),
            "{origin}"
        );
        let facet_origin =
            std::fs::read_to_string(entry.join(format!("{}.tfs.origin", publish.stem))).unwrap();
        assert!(facet_origin.contains("url=tfs+oci://"), "{facet_origin}");
        let card = std::fs::read_to_string(entry.join("manifest.json")).unwrap();
        assert!(card.starts_with('['), "{card}");
        assert!(card.contains(r#""tebako_version": "2.5.0""#), "{card}");
        // The wire: the stem tag, the digest re-resolve, the one blob.
        assert!(publish
            .mock
            .requested(&format!("/manifests/{}", publish.stem)));
        assert!(publish
            .mock
            .requested(&format!("/manifests/sha256:{}", publish.manifest_hex)));
        assert!(publish
            .mock
            .requested(&format!("/blobs/sha256:{}", publish.bundle_hex)));
        // The unsigned rule (loud + journaled) applies verbatim — the OCI
        // display base named.
        let journal = std::fs::read_to_string(home.join("journal.log")).unwrap();
        assert!(
            journal.contains("event=unsigned-runtime-fetch"),
            "{journal}"
        );
        assert!(
            journal.contains("base=tfs+oci://reg.example/runtimes/openjdk"),
            "{journal}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_oci_layer_disagreeing_with_the_shard_pin_is_refused_70() {
        let publish = oci_publish("oci-tamper-publish", None, false, Some(sha64('f')));
        let (home, ctx) = oci_edge_home("oci-tamper", &oci_release_ref_registry(false));
        let err = resolve_oci_edge(&publish.mock, &ctx).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_SHA, "{err:?}");
        assert!(
            err.message
                .contains("the release is inconsistent; nothing was installed"),
            "{err:?}"
        );
        let entry = home
            .join("runtimes")
            .join(format!("java-21.0.12-2.5.0-{}", platform_string()));
        assert!(!entry.exists(), "nothing was installed");
        // The equivalence gated before a byte of the bundle streamed.
        assert!(
            !publish.mock.requested("/blobs/"),
            "the blob URL must not be hit on the pin disagreement"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_declared_oci_signature_that_does_not_fetch_is_refused_71() {
        let key_home = temp_home("oci-71-key");
        let key = tebako_signer::press_local_key(&key_home).unwrap();
        // The shard declares the bundle signature but the sibling tag
        // names nothing — spec 09 §4's refusal, the git-host lane's rule
        // verbatim.
        let publish = oci_publish("oci-71-publish", Some(&key), false, None);
        let (home, ctx) = oci_edge_home("oci-71", &oci_release_ref_registry(false));
        let err = resolve_oci_edge(&publish.mock, &ctx).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_SIGNATURE, "{err:?}");
        assert!(
            err.message
                .contains("a declared signature that does not fetch is refused"),
            "{err:?}"
        );
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&key_home);
    }

    #[test]
    fn the_signed_oci_bundle_verifies_at_commit_like_the_git_host_lane() {
        let (home, ctx) = oci_edge_home("oci-signed", &oci_release_ref_registry(false));
        let key = tebako_signer::press_local_key(&home).unwrap();
        tebako_signer::register_trusted(&home, &key.public_key).unwrap();
        let publish = oci_publish("oci-signed-publish", Some(&key), true, None);
        let rt = resolve_oci_edge(&publish.mock, &ctx).unwrap();
        assert_eq!(rt.lang_version, "21.0.12");
        // spec 09 §4's order held at the commit: the signature verified
        // BEFORE the sha compare, the signer journaled; the unsigned
        // rule stayed silent.
        let journal = std::fs::read_to_string(home.join("journal.log")).unwrap();
        assert!(
            journal.contains("event=runtime-fetch-verified"),
            "{journal}"
        );
        assert!(
            journal.contains(&format!("signer={}", key.keyid_hex())),
            "{journal}"
        );
        assert!(
            !journal.contains("event=unsigned-runtime-fetch"),
            "{journal}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_lazy_opt_in_over_oci_is_the_loud_eager_fallback() {
        let publish = oci_publish("oci-lazy-publish", None, false, None);
        let (home, mut ctx) = oci_edge_home("oci-lazy", &oci_release_ref_registry(false));
        ctx.env
            .insert("TEBAKO_RUNTIME_LAZY".to_string(), "1".to_string());
        let rt = resolve_oci_edge(&publish.mock, &ctx).unwrap();
        // OCI runtime distribution serves the bundle whole (spec 38
        // §5.4) — never a per-file arm, never a blksum probe; the opt-in
        // degrades to the loud eager fallback and the install completes.
        assert!(rt.image.is_some());
        assert!(publish
            .mock
            .requested(&format!("/blobs/sha256:{}", publish.bundle_hex)));
        let journal = std::fs::read_to_string(home.join("journal.log")).unwrap();
        assert!(journal.contains("event=lazy-fallback"), "{journal}");
        assert!(journal.contains("reason=oci-bundle-era-only"), "{journal}");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_oci_lane_is_cache_or_named_error_offline() {
        let publish = oci_publish("oci-offline-publish", None, false, None);
        isolate_docker_config();
        let home = temp_home("oci-offline");
        let reg = registry_ref(
            &home,
            "tpkg-registry.yaml",
            &oci_release_ref_registry(false),
        );
        // The pinned preference walks the resolution to the download
        // gate — a prefless offline edge fails earlier at the
        // lane-agnostic no-preference error (the git-host lane's shape).
        std::fs::write(
            home.join("config.yaml"),
            format!(
                "registries:\n  - '{reg}'\nruntimes:\n  java:\n    version: '21.0.12'\n    tebako: '2.5.0'\n"
            ),
        )
        .unwrap();
        let mut ctx = test_ctx(&home);
        ctx.env
            .insert("TEBAKO_OFFLINE".to_string(), "1".to_string());
        let err = resolve_oci_edge(&publish.mock, &ctx).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_UNAVAILABLE, "{err:?}");
        assert!(err.message.contains("TEBAKO_OFFLINE"), "{err:?}");
        assert!(
            !publish.mock.requested("/v2/"),
            "offline: the distribution endpoint was never touched"
        );
        let _ = std::fs::remove_dir_all(&home);
    }
}
