//! Extension slices at dispatch (spec 03 §2.8's reverse edge + spec 07
//! §2 step 3a's scan, §4's pins, §7's named errors).
//!
//! When the resolved base payload declares `provides.extension_points`,
//! the dispatcher attaches EXTENSION SLICES — content-only payloads whose
//! top-level `augments:` edge names the base — as extra `--tebako-image`
//! triples appended AFTER the app's own mounts (spec 17's multi-mount),
//! each at `<point.mount>/<slice.name>`.
//!
//! Two sources; per slice NAME a pin wins over auto discovery (spec 07
//! §4):
//!
//! - PINS — `TEBAKO_<TOOL>_SLICES` (a comma list, PREPENDED), then the
//!   nearest project file's `slices:`, then the user config's
//!   `defaults.<tool>.slices`. A pin fetches on a store miss (parity with
//!   the runtime fetch: registry → verify → cache) and fails HARD — a
//!   pinned slice that fails a check is SliceIncompatible (exit 65)
//!   naming the slice, the pin's source, and the failed check.
//! - AUTO DISCOVERY — the store-local scan (`payloads/*/*.manifest.yaml`
//!   for an `augments[].payload` naming the base; never the network): the
//!   newest COMPATIBLE installed version per slice name attaches, and a
//!   candidate failing a check is a LOUD skip (journal
//!   `event=slice-skip`, a stderr note when no version of the name
//!   attaches), never an error. `auto_slices: false` kills this scan —
//!   never the pins.
//!
//! The named errors (spec 07 §7): SliceIncompatible (65) for a pinned
//! slice failing a check; NestedAugment (65) when the ROOT payload's own
//! manifest carries `augments:` (a slice dispatched as the root), or one
//! attached slice's mount nests under another's.

use std::collections::BTreeMap;
use std::path::Path;

use tebako_resolve::plan::{
    execute_plan, resolve_fetch_jobs, CommitReport, FetchItem, FetchPlan, OciClass, StagedArtifact,
    FETCH_JOBS_ENV,
};
use tebako_resolve::registry::{PlatformSelection, SignaturePin};
use tebako_resolve::{FetchedPayload, Fetcher, HttpTransport, Reference, ResolveError, Transport};
use tebako_signer::pqc::{Arm, ArmVerdict};
use tebako_term::set::ProgressSet;

use crate::config;
use crate::dispatch::MountSpec;
use crate::resolve::{self, Resolution, SlicePin};
use crate::runtime::RuntimeResolution;
use crate::{
    fail, Ctx, ShimError, EX_TEBAKO_IO, EX_TEBAKO_MANIFEST, EX_TEBAKO_SHA, EX_TEBAKO_SIGNATURE,
    EX_TEBAKO_TRUST, EX_TEBAKO_UNAVAILABLE,
};

/// One slice attaching to the dispatch: its image, its mount (below the
/// base's declared point), and its gem inventory (the overlap journal's
/// input).
struct Attach {
    name: String,
    version: String,
    image: std::path::PathBuf,
    mount: String,
    gems: Vec<tpkg::GemVersion>,
}

/// Why one candidate does not attach (spec 07 §2 step 3a's checks). The
/// token rides the journal's `reason=`; the detail is the human clause
/// (stderr for auto skips, the SliceIncompatible body for pins).
struct Reject {
    token: &'static str,
    detail: String,
}

impl Reject {
    fn new(token: &'static str, detail: String) -> Reject {
        Reject { token, detail }
    }
}

/// NestedAugment (spec 07 §7): the ROOT payload's own manifest carries
/// `augments:` — a slice dispatched as the root. Hard error on every
/// dispatch arm (exposed, zero-runtime, …): slices attach through the
/// base's dispatch, never head one. Hoisted out of [`attach`] so it fires
/// before the entrypoint lookup (a data-kind root has none and would
/// otherwise fail with the wrong named error).
pub fn refuse_root_augments(res: &Resolution) -> Result<(), ShimError> {
    if !res.manifest.payload_manifest().augments.is_empty() {
        return fail(
            EX_TEBAKO_MANIFEST,
            format!(
                "payload \"{}\" {} declares `augments:` — an extension slice cannot be the ROOT of a dispatch (NestedAugment)\n  slices attach through the base's dispatch: run the base command, and the slice mounts below the base's declared extension point",
                res.payload_name, res.version
            ),
        );
    }
    Ok(())
}

/// The dispatcher's slice pass (spec 07 §2 step 3a): the mounts to append
/// after the app's own, in pin order then store-scan order.
pub fn attach(
    res: &Resolution,
    runtime: &RuntimeResolution,
    allow_download: bool,
    ctx: &Ctx,
) -> Result<Vec<MountSpec>, ShimError> {
    let base = res.manifest.payload_manifest();

    let points: &[tpkg::ExtensionPoint] = match &base.provides {
        tpkg::Provides::App(p) => &p.extension_points,
        _ => &[],
    };
    let base_gems: &[tpkg::GemVersion] = match &base.provides {
        tpkg::Provides::App(p) => p.gems.as_deref().unwrap_or(&[]),
        tpkg::Provides::Data(p) => p.gems.as_deref().unwrap_or(&[]),
        _ => &[],
    };
    let cfg = config::load_config(&ctx.home)?;
    let pins = resolve::slice_pins(&res.chain_tool, ctx, &cfg)?;
    let auto = resolve::auto_slices_enabled(ctx, &cfg)?;

    // Zero-runtime dispatch: no driver, no VFS — slices cannot attach
    // (either form). Loud once (journal + stderr), never an error: the
    // base runs exactly as unextended.
    let RuntimeResolution::Ready(rt) = runtime else {
        if !points.is_empty() || !pins.is_empty() {
            crate::runtime::journal(
                &ctx.home,
                &format!(
                    "event=slice-skip base={} reason=zero-runtime",
                    res.payload_name
                ),
            );
            eprintln!(
                "tebako-shim: note: \"{}\" {} has extension surface (declared points or pins), but this dispatch has no runtime (no VFS) — extension slices do not attach",
                res.payload_name, res.version
            );
        }
        return Ok(Vec::new());
    };

    let mut attached: Vec<Attach> = Vec::new();

    // The payload form (spec 07 §2 step 3a), gated as always: without
    // declared points the auto scan never runs; pins then fail their
    // known-point check one by one (SliceIncompatible).
    if !points.is_empty() || !pins.is_empty() {
        // Pins first — the pin contract is fail-hard (spec 07 §7).
        for pin in &pins {
            attached.push(attach_pin(res, points, rt, pin, allow_download, &cfg, ctx)?);
        }

        // Then auto discovery (the store scan), skipping names a pin owns.
        if auto && !points.is_empty() {
            let pinned: std::collections::BTreeSet<&str> =
                pins.iter().map(|p| p.name.as_str()).collect();
            auto_scan(res, points, rt, &pinned, &mut attached, ctx);
        }
    }

    // The runtime form (spec 03 §2.8's layout grants): the store scan
    // for slices augmenting the resolved runtime's declared roles. The
    // pin path covers pins (attach_pin's MECE branch); the scan skips
    // names a pin or the payload form already owns.
    {
        let mut owned: std::collections::BTreeSet<String> =
            pins.iter().map(|p| p.name.clone()).collect();
        owned.extend(attached.iter().map(|a| a.name.clone()));
        attached.extend(attach_runtime_form(res, rt, &owned, ctx)?);
    }

    // The overlap journal (spec 07 §2 step 3a): base and slice both
    // carrying the same gem name is informational, never an error.
    for a in &attached {
        for gem in &a.gems {
            if base_gems.iter().any(|g| g.name == gem.name) {
                crate::runtime::journal(
                    &ctx.home,
                    &format!(
                        "event=slice-overlap slice={}@{} gem={}",
                        a.name, a.version, gem.name
                    ),
                );
            }
        }
    }

    // NestedAugment (spec 07 §7): no attached slice's mount nests under
    // another's. (Nesting under the APP's mounts — the app's `/` — is
    // the multi-mount design, not this error.) Role-form mounts carry no
    // path yet (the driver resolves them below the grant's slices_at,
    // named per slice — siblings by construction); they are exempt here.
    for (i, a) in attached
        .iter()
        .enumerate()
        .filter(|(_, a)| !a.mount.starts_with(tpkg::AUGMENT_ROLE_PREFIX))
    {
        for b in attached
            .iter()
            .skip(i + 1)
            .filter(|b| !b.mount.starts_with(tpkg::AUGMENT_ROLE_PREFIX))
        {
            let nested = format!("{}/", a.mount);
            let nestee = format!("{}/", b.mount);
            if b.mount.starts_with(&nested) || a.mount.starts_with(&nestee) {
                return fail(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "extension slice \"{}\" mounts at {}, which nests under slice \"{}\" at {} (NestedAugment) — slices mount side by side below the base's points; re-mount one at its own point",
                        b.name, b.mount, a.name, a.mount
                    ),
                );
            }
        }
    }

    for a in &attached {
        crate::runtime::journal(
            &ctx.home,
            &format!(
                "event=slice-augment slice={}@{} base={} mount={}",
                a.name, a.version, res.payload_name, a.mount
            ),
        );
    }

    Ok(attached
        .into_iter()
        .map(|a| MountSpec {
            image: a.image,
            slot: 0,
            mount: a.mount,
        })
        .collect())
}

/// The §2 step-3a checks against ONE candidate slice manifest, in check
/// order: an `augments:` edge naming the base → the base DECLARES the
/// named point → the edge's constraint vs the base's RESOLVED version →
/// the slice's language edges vs the RESOLVED runtime. EVERY edge naming
/// the base gets the point+constraint check and the candidate attaches
/// on the first match — the suffixed-line family (spec 03 §2.8) ships
/// ONE slice with one exact-pin edge per family row, so a first edge's
/// miss never vetoes a later edge's hit (single-edge slices behave
/// exactly as before). The language-edge check is slice-level and runs
/// once, after an edge matches. `Ok` carries the point (the mount root).
fn check_candidate(
    base_name: &str,
    base_version: &str,
    points: &[tpkg::ExtensionPoint],
    rt: &tpkg::runtime_store::CachedRuntime,
    slice: &tpkg::PayloadManifest,
) -> Result<tpkg::ExtensionPoint, Reject> {
    let mut first_reject: Option<Reject> = None;
    let mut named = false;
    for edge in slice.augments.iter().filter_map(|e| match e {
        tpkg::AugmentsEdge::Payload(p) if p.payload == base_name => Some(p),
        _ => None,
    }) {
        named = true;
        let Some(point) = points.iter().find(|p| p.name == edge.extension_point) else {
            first_reject.get_or_insert_with(|| {
                Reject::new(
                    "unknown-point",
                    format!(
                        "names extension point \"{}\", which \"{base_name}\" does not declare",
                        edge.extension_point
                    ),
                )
            });
            continue;
        };
        if !tpkg::versions::from_validated(&edge.constraint).matches(base_version) {
            first_reject.get_or_insert_with(|| {
                Reject::new(
                    "base-version",
                    format!(
                        "constraint \"{}\" does not match the resolved {base_name} {base_version}",
                        edge.constraint.as_str()
                    ),
                )
            });
            continue;
        }
        for req in &slice.requires {
            if let tpkg::Requirement::Language {
                engine, constraint, ..
            } = req
            {
                if engine != &rt.engine {
                    return Err(Reject::new(
                        "runtime",
                        format!(
                            "language edge engine \"{engine}\" ≠ the resolved runtime's \"{}\"",
                            rt.engine
                        ),
                    ));
                }
                // The language edge vs the RESOLVED runtime (spec 07 §2 step
                // 3a) — entry_matches owns the version-line rule (and the abi
                // line, when both sides carry one).
                let check = tpkg::RuntimeRequirement {
                    engine: engine.clone(),
                    constraint: constraint.clone(),
                    implementation: None,
                    abi: None,
                };
                if !tpkg::runtime_store::entry_matches(rt, &check) {
                    return Err(Reject::new(
                        "runtime",
                        format!(
                            "language edge \"{engine} {}\" is not satisfied by the resolved runtime {} {}",
                            constraint.as_str(),
                            rt.engine,
                            rt.lang_version
                        ),
                    ));
                }
            }
        }
        return Ok(point.clone());
    }
    if !named {
        return Err(Reject::new(
            "no-edge",
            format!("declares no `augments:` edge naming \"{base_name}\""),
        ));
    }
    Err(first_reject.expect("an edge that named the base but never matched left a reject"))
}

/// The slice's language `requires` edges against the RESOLVED runtime
/// (spec 07 §2 step 3a's slice-level rule, shared by both augments
/// forms): engine match + the version-line rule (entry_matches owns the
/// abi line when both sides carry one).
fn language_edges_ok(
    rt: &tpkg::runtime_store::CachedRuntime,
    slice: &tpkg::PayloadManifest,
) -> Result<(), Reject> {
    for req in &slice.requires {
        if let tpkg::Requirement::Language {
            engine, constraint, ..
        } = req
        {
            if engine != &rt.engine {
                return Err(Reject::new(
                    "runtime",
                    format!(
                        "language edge engine \"{engine}\" ≠ the resolved runtime's \"{}\"",
                        rt.engine
                    ),
                ));
            }
            let check = tpkg::RuntimeRequirement {
                engine: engine.clone(),
                constraint: constraint.clone(),
                implementation: None,
                abi: None,
            };
            if !tpkg::runtime_store::entry_matches(rt, &check) {
                return Err(Reject::new(
                    "runtime",
                    format!(
                        "language edge \"{engine} {}\" is not satisfied by the resolved runtime {} {}",
                        constraint.as_str(),
                        rt.engine,
                        rt.lang_version
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// The first runtime-form augments edge naming this composition's engine
/// (a slice may carry several, e.g. one per runtime line family).
fn runtime_edge_for<'a>(
    slice: &'a tpkg::PayloadManifest,
    engine: &str,
) -> Option<&'a tpkg::AugmentsRuntimeEdge> {
    slice.augments.iter().find_map(|e| match e {
        tpkg::AugmentsEdge::Runtime(r) if r.runtime == engine => Some(r),
        _ => None,
    })
}

/// The runtime-form scan (spec 03 §2.8's layout grants): the store's
/// slices whose `augments:` carries a runtime edge naming THIS
/// composition's engine, each mounting the role form (the driver
/// resolves role → path against the env image's declared grants and
/// extends the grant's `search_env`). Skips loud (journal), never an
/// error — auto discovery is observational; the PIN path is fail-hard
/// and lives in attach_pin.
fn attach_runtime_form(
    res: &Resolution,
    rt: &tpkg::runtime_store::CachedRuntime,
    owned: &std::collections::BTreeSet<String>,
    ctx: &Ctx,
) -> Result<Vec<Attach>, ShimError> {
    let _ = res;
    let mut out: Vec<Attach> = Vec::new();
    let cfg = config::load_config(&ctx.home)?;
    if !resolve::auto_slices_enabled(ctx, &cfg)? {
        return Ok(out);
    }
    let mut winners: std::collections::BTreeMap<String, (String, tpkg::PayloadManifest, String)> =
        std::collections::BTreeMap::new();
    let payloads_dir = ctx.home.join("payloads");
    let Ok(rd) = std::fs::read_dir(&payloads_dir) else {
        return Ok(out); // no store: no candidates
    };
    for entry in rd.flatten() {
        if !entry.path().is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if owned.contains(&name) {
            continue; // a pin or the payload form owns this name
        }
        let versions = match tpkg::payload_store::installed_versions(&ctx.home, &name) {
            Ok(v) => v,
            Err(_) => continue,
        };
        for version in versions {
            // A partial record (image without trust anchor) is invisible
            // (spec 05 §3).
            if !tpkg::payload_store::sha_marker_path(&ctx.home, &name, &version).is_file() {
                continue;
            }
            let mirror = tpkg::payload_store::manifest_mirror_path(&ctx.home, &name, &version);
            let Ok(text) = std::fs::read_to_string(&mirror) else {
                continue;
            };
            let Ok(slice) = tpkg::PayloadManifest::from_yaml(&text) else {
                continue;
            };
            let Some(edge) = runtime_edge_for(&slice, &rt.engine) else {
                continue;
            };
            // Detach from the manifest borrow before the move into `winners`.
            let (edge_runtime, edge_constraint, edge_role) = (
                edge.runtime.clone(),
                edge.constraint.clone(),
                edge.role.clone(),
            );
            let check = tpkg::RuntimeRequirement {
                engine: edge_runtime,
                constraint: edge_constraint.clone(),
                implementation: None,
                abi: None,
            };
            if !tpkg::runtime_store::entry_matches(rt, &check) {
                crate::runtime::journal(
                    &ctx.home,
                    &format!(
                        "event=slice-skip slice={name}@{version} reason=runtime-version detail=\"{}\" does not match the resolved {} {}",
                        edge_constraint.as_str(), rt.engine, rt.lang_version
                    ),
                );
                continue;
            }
            if let Err(reject) = language_edges_ok(rt, &slice) {
                crate::runtime::journal(
                    &ctx.home,
                    &format!(
                        "event=slice-skip slice={name}@{version} reason={} detail={}",
                        reject.token, reject.detail
                    ),
                );
                continue;
            }
            let replace = match winners.get(&name) {
                None => true,
                Some((have, _, _)) => {
                    tpkg::versions::compare(&version, have) == std::cmp::Ordering::Greater
                }
            };
            if replace {
                winners.insert(name.clone(), (version, slice, edge_role));
            }
        }
    }
    for (name, (version, slice, role)) in winners {
        out.push(Attach {
            mount: format!("{}{}", tpkg::AUGMENT_ROLE_PREFIX, role),
            image: tpkg::payload_store::image_path(&ctx.home, &name, &version),
            gems: slice_gems(&slice),
            name,
            version,
        });
    }
    Ok(out)
}

/// A slice manifest's gem inventory, whichever provides kind carries it.
fn slice_gems(m: &tpkg::PayloadManifest) -> Vec<tpkg::GemVersion> {
    match &m.provides {
        tpkg::Provides::App(p) => p.gems.clone().unwrap_or_default(),
        tpkg::Provides::Data(p) => p.gems.clone().unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// The mount one attached slice takes: BELOW the base's declared point
/// (spec 03 §2.8 — `<mount>/<slice.name>`).
fn slice_mount(point: &tpkg::ExtensionPoint, slice_name: &str) -> String {
    format!("{}/{}", point.mount.trim_end_matches('/'), slice_name)
}

/// The pin path (spec 07 §4/§7): a pin names `<slice>@<version>`
/// EXACTLY — a different installed version never substitutes. Store miss
/// fetches (parity with the runtime fetch) when downloads are allowed;
/// every check failure is SliceIncompatible naming the slice, the pin's
/// source, and the failed check.
fn attach_pin(
    res: &Resolution,
    points: &[tpkg::ExtensionPoint],
    rt: &tpkg::runtime_store::CachedRuntime,
    pin: &SlicePin,
    allow_download: bool,
    cfg: &config::UserConfig,
    ctx: &Ctx,
) -> Result<Attach, ShimError> {
    let incompatible = |reason: &Reject| {
        ShimError::new(
            EX_TEBAKO_MANIFEST,
            format!(
                "extension slice {}@{} (pinned in {}) is incompatible with {} {}: {} (SliceIncompatible)",
                pin.name, pin.version, pin.source, res.payload_name, res.version, reason.detail
            ),
        )
    };

    let cached = match tpkg::payload_store::get(&ctx.home, &pin.name, &pin.version) {
        Ok(Some(cached)) => cached,
        Ok(None) => {
            // TEBAKO_OFFLINE=1 = cache-or-named-error (spec 05's shape),
            // regardless of the caller's download allowance.
            if !allow_download || crate::runtime::offline_mode(ctx) {
                return fail(
                    EX_TEBAKO_UNAVAILABLE,
                    format!(
                        "pinned slice {}@{} (from {}) is not cached and this dispatch may not download (TEBAKO_OFFLINE)\n  install it first: `tebako install {}@{}`",
                        pin.name, pin.version, pin.source, pin.name, pin.version
                    ),
                );
            }
            fetch_slice(&ctx.home, cfg, pin, ctx)?;
            match tpkg::payload_store::get(&ctx.home, &pin.name, &pin.version) {
                Ok(Some(cached)) => cached,
                Ok(None) => {
                    return fail(
                        EX_TEBAKO_UNAVAILABLE,
                        format!(
                            "the fetch of pinned slice {}@{} did not produce a cache record — nothing was installed",
                            pin.name, pin.version
                        ),
                    )
                }
                Err(e) => return Err(mirror_error(&ctx.home, pin, &e)),
            }
        }
        Err(e) => return Err(mirror_error(&ctx.home, pin, &e)),
    };

    // The MECE pin branch (spec 03 §2.8's layout grants): a pin whose
    // slice carries NO payload edge for this base but a runtime edge for
    // this composition's engine attaches by role — the driver resolves
    // the grant. (A pin carrying neither errors as before, through the
    // payload form's no-edge check.)
    let has_payload_edge = cached
        .manifest
        .augments
        .iter()
        .any(|e| matches!(e, tpkg::AugmentsEdge::Payload(p) if p.payload == res.payload_name));
    if !has_payload_edge {
        if let Some(edge) = runtime_edge_for(&cached.manifest, &rt.engine) {
            let check = tpkg::RuntimeRequirement {
                engine: edge.runtime.clone(),
                constraint: edge.constraint.clone(),
                implementation: None,
                abi: None,
            };
            if !tpkg::runtime_store::entry_matches(rt, &check) {
                return fail(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "extension slice {}@{} (pinned in {}) augments {} by role {:?}, whose constraint \"{}\" the resolved runtime {} {} does not satisfy (SliceIncompatible)",
                        pin.name, pin.version, pin.source, edge.runtime, edge.role, edge.constraint.as_str(), rt.engine, rt.lang_version
                    ),
                );
            }
            if let Err(reject) = language_edges_ok(rt, &cached.manifest) {
                return Err(incompatible(&reject));
            }
            return Ok(Attach {
                name: pin.name.clone(),
                version: pin.version.clone(),
                image: cached.image,
                mount: format!("{}{}", tpkg::AUGMENT_ROLE_PREFIX, edge.role),
                gems: slice_gems(&cached.manifest),
            });
        }
    }

    match check_candidate(
        &res.payload_name,
        &res.version,
        points,
        rt,
        &cached.manifest,
    ) {
        Ok(point) => Ok(Attach {
            name: pin.name.clone(),
            version: pin.version.clone(),
            image: cached.image,
            mount: slice_mount(&point, &pin.name),
            gems: slice_gems(&cached.manifest),
        }),
        Err(reason) => Err(incompatible(&reason)),
    }
}

/// The record's manifest mirror is unreadable (spec 07 §7's pin path):
/// missing → the record came from a fetch path that writes no mirror
/// (exit 69, the remedy named); damaged → the record fails closed (65).
fn mirror_error(home: &Path, pin: &SlicePin, detail: &str) -> ShimError {
    let mirror = tpkg::payload_store::manifest_mirror_path(home, &pin.name, &pin.version);
    if mirror.is_file() {
        ShimError::new(EX_TEBAKO_MANIFEST, detail.to_string())
    } else {
        ShimError::new(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "pinned slice {}@{} (from {}) is cached but has no manifest mirror ({}) — the dispatch-time checks need it\n  repair the record with `tebako install {}@{}` (the install path writes the mirror)",
                pin.name,
                pin.version,
                pin.source,
                mirror.display(),
                pin.name,
                pin.version
            ),
        )
    }
}

/// The §2 step-3a store scan: every installed payload version whose
/// manifest mirror carries an `augments:` edge naming the base is a
/// candidate; per slice NAME the newest compatible version attaches. All
/// failures are SOFT (journal `event=slice-skip`; a stderr note when no
/// version of a name attaches) — auto discovery never fails a dispatch
/// (spec 07 §7).
fn auto_scan(
    res: &Resolution,
    points: &[tpkg::ExtensionPoint],
    rt: &tpkg::runtime_store::CachedRuntime,
    pinned: &std::collections::BTreeSet<&str>,
    attached: &mut Vec<Attach>,
    ctx: &Ctx,
) {
    let payloads_dir = ctx.home.join("payloads");
    let Ok(rd) = std::fs::read_dir(&payloads_dir) else {
        return; // no store: no candidates
    };
    // name → the newest attaching candidate (and whether any candidate
    // failed, for the stderr note).
    let mut winners: BTreeMap<String, (String, tpkg::PayloadManifest, tpkg::ExtensionPoint)> =
        BTreeMap::new();
    let mut failed: BTreeMap<String, (String, String)> = BTreeMap::new(); // name → (version, detail)
    for entry in rd.flatten() {
        if !entry.path().is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if pinned.contains(name.as_str()) {
            continue; // a pin owns this name (spec 07 §4)
        }
        let versions = match tpkg::payload_store::installed_versions(&ctx.home, &name) {
            Ok(v) => v,
            Err(e) => {
                crate::runtime::journal(
                    &ctx.home,
                    &format!("event=slice-skip slice={name} reason=store-unreadable detail={e}"),
                );
                continue;
            }
        };
        for version in versions {
            // A partial record (image without trust anchor) is invisible
            // (spec 05 §3).
            if !tpkg::payload_store::sha_marker_path(&ctx.home, &name, &version).is_file() {
                continue;
            }
            let mirror = tpkg::payload_store::manifest_mirror_path(&ctx.home, &name, &version);
            // No mirror: nothing declares this record a slice — not a
            // candidate, no noise (fetch-only records carry no mirror).
            let Ok(text) = std::fs::read_to_string(&mirror) else {
                continue;
            };
            let slice = match tpkg::PayloadManifest::from_yaml(&text) {
                Ok(m) => m,
                Err(e) => {
                    crate::runtime::journal(
                        &ctx.home,
                        &format!(
                            "event=slice-skip slice={name}@{version} reason=corrupt-mirror detail={e}"
                        ),
                    );
                    continue;
                }
            };
            if !slice.augments.iter().any(
                |e| matches!(e, tpkg::AugmentsEdge::Payload(p) if p.payload == res.payload_name),
            ) {
                continue; // not a slice of this base — the common case
            }
            match check_candidate(&res.payload_name, &res.version, points, rt, &slice) {
                Ok(point) => {
                    let replace = match winners.get(&name) {
                        None => true,
                        Some((have, _, _)) => {
                            tpkg::versions::compare(&version, have) == std::cmp::Ordering::Greater
                        }
                    };
                    if replace {
                        winners.insert(name.clone(), (version, slice, point));
                    }
                }
                Err(reject) => {
                    crate::runtime::journal(
                        &ctx.home,
                        &format!(
                            "event=slice-skip slice={name}@{version} reason={} detail={}",
                            reject.token, reject.detail
                        ),
                    );
                    failed.insert(name.clone(), (version, reject.detail));
                }
            }
        }
    }
    for (name, (_, detail)) in &failed {
        if !winners.contains_key(name) {
            eprintln!(
                "tebako-shim: note: extension slice \"{name}\" does not attach to {} {} — {detail}",
                res.payload_name, res.version
            );
        }
    }
    for (name, (version, slice, point)) in winners {
        attached.push(Attach {
            mount: slice_mount(&point, &name),
            image: tpkg::payload_store::image_path(&ctx.home, &name, &version),
            gems: slice_gems(&slice),
            name,
            version,
        });
    }
}

/// The pin's fetch-on-miss (spec 07 §4 — parity with the runtime fetch):
/// the pinned `<slice>@<version>` resolves through the registered
/// registries (first hit wins, the ambiguity named; a miss in a
/// registry carrying `packages:` rows runs the spec 04 §2a chase —
/// tebako#1100), fetches, verifies
/// (the registry's sha256 pin through the cache install + the optional
/// OpenPGP signature BEFORE the bytes land), and installs. Offline was
/// refused by the caller; a registry that does not list the pin is the
/// named not-listed error.
fn fetch_slice(
    home: &Path,
    cfg: &config::UserConfig,
    pin: &SlicePin,
    ctx: &Ctx,
) -> Result<(), ShimError> {
    let bound = tebako_resolve::PayloadCache::with_root(home).bound_registries(&pin.name);
    let mut hits = Vec::new();
    let mut chased: Vec<String> = Vec::new();
    for entry in &cfg.registries {
        let reg_ref = entry.reference();
        // Spec 37 §7's origin binding: a slice name already bound by an
        // installed version resolves through its origin registry only.
        if !bound.is_empty() && !bound.iter().any(|b| b == reg_ref) {
            continue;
        }
        let registry = crate::regcache::registry_for(home, reg_ref, ctx)?;
        // registry MINOR 13: a signed registry's status declarations
        // verify against the head key the book pins — fail closed.
        crate::registry_status::verify_registry_status_signatures(
            &registry,
            entry.signing_fingerprint.as_deref(),
        )
        .map_err(crate::registry_status::map_registry_error)?;
        if let Some(payload) = registry.payload(&pin.name) {
            if let Some(entry) = payload.versions.iter().find(|v| v.version == pin.version) {
                hits.push((
                    reg_ref.to_string(),
                    None,
                    payload.default_variant.clone(),
                    entry.clone(),
                ));
            }
            continue;
        }
        // tebako#1100 (spec 04 §2a): a miss in a registry carrying
        // packages: rows chases one bounded hop. The hit records the
        // REGISTERED registry's ref (the origin binding rides the
        // registered channel) plus the row it came through.
        if registry.packages.is_empty() {
            continue;
        }
        let report = crate::regcache::chase(home, reg_ref, &registry, &pin.name, ctx)?;
        chased.extend(report.chased_listing().lines().map(str::to_string));
        for (chased_ref, payload) in report.hits() {
            if let Some(entry) = payload.versions.iter().find(|v| v.version == pin.version) {
                hits.push((
                    reg_ref.to_string(),
                    Some(chased_ref.to_string()),
                    payload.default_variant.clone(),
                    entry.clone(),
                ));
            }
        }
    }
    let (reg_ref, _, default_variant, entry) = match hits.len() {
        0 => {
            let chased = if chased.is_empty() {
                String::new()
            } else {
                format!("\n  chased registries:\n{}", chased.join("\n"))
            };
            return fail(
                EX_TEBAKO_MANIFEST,
                format!(
                    "pinned slice {}@{} (from {}): no registered registry lists it{chased}\n  add the registry (`tebako add-registry <ref>`), or install the slice explicitly: `tebako install {}@{}`",
                    pin.name, pin.version, pin.source, pin.name, pin.version
                ),
            );
        }
        1 => hits.remove(0),
        n => {
            return fail(
                EX_TEBAKO_MANIFEST,
                format!(
                    "pinned slice {}@{} (from {}) is listed by {n} registered registries (AmbiguousRegistries):\n{}\n  install it explicitly first: `tebako install {}@{}`",
                    pin.name,
                    pin.version,
                    pin.source,
                    hits.iter()
                        .map(|(r, via, _, _)| match via {
                            Some(chased) => format!("    - {r} (via {chased})"),
                            None => format!("    - {r}"),
                        })
                        .collect::<Vec<_>>()
                        .join("\n"),
                    pin.name,
                    pin.version
                ),
            )
        }
    };
    // spec 04 §2 (MINOR 13): the pinned row's state. Withdrawn keeps its
    // named refusal (tombstone law); yanked/quarantined refuse by name
    // with the reason/advisories/replacement unless the forensic
    // override admits the row.
    let allow_yanked = crate::registry_status::allow_yanked_map(&ctx.env)
        .map_err(crate::registry_status::map_registry_error)?;
    match entry.row_status() {
        tebako_resolve::RowStatus::Active => {}
        tebako_resolve::RowStatus::Withdrawn => {
            for line in crate::registry_status::refusal_lines(&reg_ref, &pin.name, &entry) {
                crate::runtime::journal(&ctx.home, &line);
            }
            return fail(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "pinned slice {}@{} is withdrawn in its registry — the release was yanked; pick another version",
                    pin.name, pin.version
                ),
            );
        }
        tebako_resolve::RowStatus::Yanked | tebako_resolve::RowStatus::Quarantined => {
            if allow_yanked {
                eprintln!(
                    "{}",
                    crate::registry_status::bypass_warning(&pin.name, &entry)
                );
                crate::runtime::journal(
                    &ctx.home,
                    &crate::registry_status::bypass_line(&reg_ref, &pin.name, &entry),
                );
            } else {
                for line in crate::registry_status::refusal_lines(&reg_ref, &pin.name, &entry) {
                    crate::runtime::journal(&ctx.home, &line);
                }
                return Err(crate::registry_status::map_registry_error(
                    entry
                        .refusal_error(&pin.name)
                        .expect("a blocked row carries a refusal"),
                ));
            }
        }
    }

    let mut reference = Reference::parse(&entry.release.r#ref).map_err(|e| {
        ShimError::new(
            EX_TEBAKO_MANIFEST,
            format!("registry release ref for {}@{}: {e}", pin.name, pin.version),
        )
    })?;
    // The no-selector variant pick (spec 28 §4 rule 1) scopes the host
    // selection.
    let view = entry
        .resolve_variant(default_variant.as_deref())
        .map_err(|e| {
            ShimError::new(
                EX_TEBAKO_MANIFEST,
                format!("registry row for {}@{}: {e}", pin.name, pin.version),
            )
        })?;
    let expected_sha256 = match view.select(tpkg::Platform::host()) {
        Some(PlatformSelection::Universal) => None,
        Some(PlatformSelection::Selected {
            artifact,
            sha256,
            release: row_release,
            ..
        }) => {
            // tebako#711 (registry MINOR 6): the row's additive
            // `release.ref` names the shard tag carrying THIS row's
            // bytes — it wins over the version-level ref.
            if let Some(row_ref) = row_release {
                reference = Reference::parse(row_ref).map_err(|e| {
                    ShimError::new(
                        EX_TEBAKO_MANIFEST,
                        format!(
                            "registry row release ref for {}@{} [{}]: {e}",
                            pin.name,
                            pin.version,
                            tpkg::Platform::host()
                        ),
                    )
                })?;
            }
            match &mut reference {
                Reference::Service { artifact: slot, .. } => {
                    *slot = Some(artifact.to_string());
                }
                // spec 38 §3: the per-triplet OCI tag derives —
                // <version>-<triplet> (the registry's declarative
                // selection; the ref itself names the bare repo).
                Reference::Oci { tag, digest, .. } => {
                    *tag = Some(tebako_resolve::payload_tag(
                        &pin.version,
                        Some(tpkg::Platform::host().as_triplet()),
                    ));
                    *digest = None;
                }
                _ => {}
            }
            Some(sha256.to_string())
        }
        None => {
            return fail(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "slice {}@{} is not published for the host triplet {}",
                    pin.name,
                    pin.version,
                    tpkg::Platform::host()
                ),
            )
        }
    };

    let fetcher = Fetcher::new();
    // The fetch pipeline (spec 05 §6): the slice streams to the store's
    // tmp with its sha256 computed inline; the commit verifies the
    // declared signature against the staged bytes FIRST (spec 09 §4's
    // order) and lands through the cache's staged install (the pin
    // re-checks there).
    let cache = tebako_resolve::PayloadCache::with_root(home);
    let sink = SliceSink::default();
    let item = FetchItem {
        display: format!("{}@{}", pin.name, pin.version),
        reference: reference.clone(),
        sha256_pin: None,
        resume: None,
        size_hint: None,
        tmp_dir: home.join("tmp"),
        registry_alias: None,
        oci_class: OciClass::Payload,
        lazy: false,
        commit: Box::new(|staged: &StagedArtifact| {
            if let Err(e) = verify_slice_signature_staged(
                ctx,
                &fetcher,
                staged,
                &reference,
                entry.signature.as_ref(),
                entry.pqc_signature.as_ref(),
            ) {
                return Err(sink.fail(e));
            }
            match cache.install_staged(
                &pin.name,
                &pin.version,
                expected_sha256.as_deref(),
                staged.tmp,
                staged.sha256,
                staged.origin,
            ) {
                Ok((entry, _)) => {
                    sink.add_entry(entry);
                    Ok(CommitReport { line: None })
                }
                Err(e) => Err(sink.fail(map_fetch(e))),
            }
        }),
    };
    let jobs = resolve_fetch_jobs(
        ctx.env_get(FETCH_JOBS_ENV).map(str::to_string),
        cfg.fetch_jobs,
    )
    .map_err(|e| ShimError::new(EX_TEBAKO_MANIFEST, e.to_string()))?;
    let transport = HttpTransport;
    let progress = ProgressSet::stderr();
    let result = execute_plan(
        &transport,
        FetchPlan::new(format!("slice {}@{}", pin.name, pin.version), vec![item]),
        jobs,
        Some(&progress),
    );
    if let Some(e) = sink.take_error() {
        return Err(e);
    }
    result.map_err(map_fetch)?;
    let entry = sink.take_entry().ok_or_else(|| {
        ShimError::new(EX_TEBAKO_IO, "the slice fetch plan ended without a commit")
    })?;
    // Spec 37 §7's origin binding: the freshly landed slice binds to the
    // registry that resolved it. Confinement above makes a differing
    // prior binding reachable only when the name is bound to SEVERAL
    // registries across versions and the row moved between them — the
    // version follows the confinement set, and the journal records it.
    if let Some(previous) = cache
        .mark_registry(&pin.name, &pin.version, &reg_ref)
        .map_err(map_fetch)?
    {
        crate::runtime::journal(
            home,
            &format!(
                "event=origin-rebind name={} version={} from={previous} to={reg_ref}",
                pin.name, pin.version
            ),
        );
    }
    crate::runtime::journal(
        home,
        &format!(
            "event=payload-installed name={} version={} sha256={} origin={}",
            pin.name,
            pin.version,
            entry.sha256,
            entry.origin.as_deref().unwrap_or("")
        ),
    );
    Ok(())
}

/// The slice plan commit's report channel (the closure runs on the
/// pipeline's worker thread): the installed entry and the FIRST precise
/// named error — the pipeline's own [`ResolveError`] is only the cancel
/// marker; this error's exit code rides back verbatim.
#[derive(Default)]
struct SliceSink {
    entry: std::sync::Mutex<Option<tebako_resolve::CacheEntry>>,
    error: std::sync::Mutex<Option<ShimError>>,
}

impl SliceSink {
    fn add_entry(&self, entry: tebako_resolve::CacheEntry) {
        *self.entry.lock().unwrap_or_else(|e| e.into_inner()) = Some(entry);
    }

    fn fail(&self, e: ShimError) -> ResolveError {
        let mut slot = self.error.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some(e);
        }
        drop(slot);
        ResolveError::Commit {
            reason: "the slice's install commit failed".to_string(),
        }
    }

    fn take_error(&self) -> Option<ShimError> {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    fn take_entry(&self) -> Option<tebako_resolve::CacheEntry> {
        self.entry.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

/// [`verify_slice_signature`] over the pipeline's staged tmp file
/// (spec 05 §6): the bytes streamed to disk with the sha256 computed
/// inline; the signature pass reads the staged file once — never after
/// the rename. An unsigned entry reads nothing.
fn verify_slice_signature_staged<T: Transport>(
    ctx: &Ctx,
    fetcher: &Fetcher<T>,
    staged: &StagedArtifact,
    reference: &Reference,
    signature: Option<&SignaturePin>,
    pqc_signature: Option<&SignaturePin>,
) -> Result<(), ShimError> {
    let bytes = if signature.is_some() || pqc_signature.is_some() {
        std::fs::read(staged.tmp).map_err(|e| {
            ShimError::new(
                EX_TEBAKO_IO,
                format!(
                    "cannot read the staged {} for the signature check: {e}",
                    staged.tmp.display()
                ),
            )
        })?
    } else {
        Vec::new()
    };
    let fetched = FetchedPayload {
        bytes,
        origin: staged.origin.to_string(),
        sha256: staged.sha256.to_string(),
    };
    verify_slice_signature(ctx, fetcher, &fetched, reference, signature, pqc_signature)
}

/// The fetch-time signature rule for a pinned slice — the install path's
/// consumer policy mirrored (spec 09 §4), in the hybrid form of spec 09
/// §5b: an entry declaring no arm is the v1-legacy rule (loud warn +
/// audit line; `TEBAKO_REQUIRE_SIGNED=1` hard-fails, 71); declared arms
/// verify strict per the declared-arms rule (Invalid → 71 naming the
/// arm, Untrusted → 72, a signer-keyid change → 72).
fn verify_slice_signature<T: Transport>(
    ctx: &Ctx,
    fetcher: &Fetcher<T>,
    fetched: &FetchedPayload,
    reference: &Reference,
    signature: Option<&SignaturePin>,
    pqc_signature: Option<&SignaturePin>,
) -> Result<(), ShimError> {
    use tebako_signer::pqc::{self, Capability, DeclaredArms, HybridOutcome};
    let declared = DeclaredArms {
        classical: signature.is_some(),
        pqc: pqc_signature.is_some(),
    };
    if !declared.classical && !declared.pqc {
        if crate::runtime::require_signed(ctx) {
            return fail(
                EX_TEBAKO_SIGNATURE,
                format!(
                    "{} is unsigned and TEBAKO_REQUIRE_SIGNED=1 is set — refusing to install",
                    fetched.origin
                ),
            );
        }
        eprintln!(
            "tebako-shim: WARNING: {} is unsigned\n  — accepted for compatibility (the registry entry carries no signature); ask the publisher to sign the release",
            fetched.origin
        );
        crate::runtime::journal(
            &ctx.home,
            &format!("event=legacy-unsigned-accepted origin={}", fetched.origin),
        );
        return Ok(());
    }

    let capability = pqc::capability();
    let mut keyring = shim_verification_keyring(ctx)?;
    // Verify every declared arm (spec 09 §5b's declared-arms rule; a
    // declared PQC arm verifies only when the capability is enabled — a
    // capability-missing arm is the UNVERIFIED class, never a silent
    // skip).
    let classical_verdict = if declared.classical {
        Some(verify_arm(
            ctx,
            fetcher,
            fetched,
            reference,
            signature.unwrap(),
            Arm::Classical,
            &mut keyring,
        )?)
    } else {
        None
    };
    let pqc_verdict = if declared.pqc && matches!(capability, Capability::Enabled) {
        Some(verify_arm(
            ctx,
            fetcher,
            fetched,
            reference,
            pqc_signature.unwrap(),
            Arm::Pqc,
            &mut keyring,
        )?)
    } else {
        None
    };
    let outcome = pqc::adjudicate(&declared, &(classical_verdict, pqc_verdict), capability);
    match outcome {
        HybridOutcome::AuthenticatedClassical {
            keyid,
            pqc_arm_unverified,
        } => {
            if pqc_arm_unverified {
                eprintln!(
                    "tebako-shim: WARNING: {} declares a pqc signature but this build cannot verify it (pqc capability missing) — the classical arm authenticated it",
                    fetched.origin
                );
                crate::runtime::journal(
                    &ctx.home,
                    &format!("event=pqc-arm-unverified origin={}", fetched.origin),
                );
            }
            crate::runtime::journal(
                &ctx.home,
                &format!("event=payload-signature-trusted origin={} signer={keyid}", fetched.origin),
            );
            Ok(())
        }
        HybridOutcome::AuthenticatedHybrid { keyid }
        | HybridOutcome::AuthenticatedPqc { keyid } => {
            crate::runtime::journal(
                &ctx.home,
                &format!("event=payload-signature-trusted origin={} signer={keyid}", fetched.origin),
            );
            Ok(())
        }
        HybridOutcome::InvalidArm { arm, keyid } => fail(
            EX_TEBAKO_SIGNATURE,
            format!(
                "signature verification failed for {} ({} arm, signer {}) — the payload or its signature is corrupt; nothing was cached",
                fetched.origin,
                arm.name(),
                keyid.unwrap_or_else(|| "unknown".to_string())
            ),
        ),
        HybridOutcome::UntrustedSigner { keyid } => fail(
            EX_TEBAKO_TRUST,
            tebako_signer::untrusted_signer_message(&fetched.origin, &keyid),
        ),
        HybridOutcome::UnverifiedPqcCapabilityMissing => {
            if crate::runtime::require_signed(ctx) {
                return fail(
                    EX_TEBAKO_SIGNATURE,
                    format!(
                        "{} declares only a pqc signature and this build cannot verify it — refusing under TEBAKO_REQUIRE_SIGNED=1",
                        fetched.origin
                    ),
                );
            }
            eprintln!(
                "tebako-shim: WARNING: {} declares only a pqc signature, which this build cannot verify (pqc capability missing)\n  — accepted for compatibility (sha256 integrity only); a pqc-capable toolchain verifies the arm",
                fetched.origin
            );
            crate::runtime::journal(
                &ctx.home,
                &format!("event=pqc-unverified-capability origin={}", fetched.origin),
            );
            Ok(())
        }
        HybridOutcome::UnsignedArtifact => unreachable!("at least one arm is declared"),
    }
}

/// Verify one declared arm (spec 09 §5b) against the staged bytes: fetch
/// the arm's `.asc` locator, verify strict, and check the registry pin
/// against the verified issuer (the primary-vs-subkey rule). A pin
/// mismatch is the SignerKeyChanged trust class (72) on the spot; the
/// Trusted/Untrusted/Invalid verdict is data for the declared-arms
/// adjudication.
fn verify_arm<T: Transport>(
    ctx: &Ctx,
    fetcher: &Fetcher<T>,
    fetched: &FetchedPayload,
    reference: &Reference,
    sig: &SignaturePin,
    arm: Arm,
    keyring: &mut Vec<u8>,
) -> Result<ArmVerdict, ShimError> {
    let asc_ref = signature_reference(sig, reference, &fetched.sha256, arm)?;
    let asc = fetcher.fetch(&asc_ref).map_err(map_fetch)?;
    let mut retrieved = false;
    let issuer = loop {
        let outcome = tebako_signer::verify_detached_full(keyring, &fetched.bytes, &asc.bytes)
            .map_err(|e| {
                ShimError::new(
                    EX_TEBAKO_SIGNATURE,
                    format!("cannot verify the signature on {}: {e}", fetched.origin),
                )
            })?;
        match outcome {
            tebako_signer::VerifyOutcome::Trusted(keyid) => break keyid,
            tebako_signer::VerifyOutcome::Untrusted(keyid) if !retrieved => {
                retrieved = true;
                // spec 09 §10: a signer ON THE TAMATEBAKO ROOT CHAIN is
                // retrieved from the trust-anchor channel and admitted
                // through the chain (never TOFU) — then the verification
                // re-runs against the widened keyring.
                match retrieve_slice_signer(ctx, sig)? {
                    Some(retrieval) => {
                        crate::runtime::journal(
                            &ctx.home,
                            &format!(
                                "event=key-retrieval keyid={} fingerprint={} source={} basis={}",
                                retrieval.keyid,
                                retrieval.fingerprint,
                                retrieval.source_url,
                                retrieval.basis.journal_label()
                            ),
                        );
                        *keyring = shim_verification_keyring(ctx)?;
                    }
                    None => return Ok(ArmVerdict::Untrusted(keyid)),
                }
            }
            tebako_signer::VerifyOutcome::Untrusted(keyid) => {
                return Ok(ArmVerdict::Untrusted(keyid))
            }
            tebako_signer::VerifyOutcome::Invalid(keyid) => return Ok(ArmVerdict::Invalid(keyid)),
        }
    };
    // The registry pin names the signing key's PRIMARY keyid (spec 09
    // §9): a signature issuing from a signing subkey resolves to its
    // primary through the keyring before the compare.
    let issuer = issuer.to_ascii_lowercase();
    let pin = sig.keyid.to_ascii_lowercase();
    let primary = tebako_signer::primary_keyid_of(keyring, &issuer)
        .map_err(|e| ShimError::new(EX_TEBAKO_SIGNATURE, e.to_string()))?;
    if issuer != pin && primary.as_deref() != Some(pin.as_str()) {
        let primary_note = primary
            .as_deref()
            .map_or_else(String::new, |p| format!(" (primary {p})"));
        return fail(
            EX_TEBAKO_TRUST,
            format!(
                "{} is signed by {issuer}{primary_note} but the registry pins {pin} — the signer key changed (SignerKeyChanged); refusing to install; nothing was cached",
                fetched.origin
            ),
        );
    }
    Ok(ArmVerdict::Trusted(issuer))
}

/// The zero-interaction keyring (spec 09 §9) — the single owner's
/// ([`tebako_signer::verification_keyring`]): the user's trusted
/// keyring + the TOFU pin store + the embedded tamatebako root + the
/// TEBAKO_TRUSTED_ROOT dev override. A trust-store failure is the trust
/// class (72); a plain read failure is io (74).
fn shim_verification_keyring(ctx: &Ctx) -> Result<Vec<u8>, ShimError> {
    tebako_signer::verification_keyring(&ctx.home).map_err(|e| {
        let code = match e {
            tebako_signer::SignerError::Trust(_) => EX_TEBAKO_TRUST,
            _ => EX_TEBAKO_IO,
        };
        ShimError::new(code, format!("cannot read the trusted keyring: {e}"))
    })
}

/// The spec 09 §10 ceremony for a slice's pinned signer: fetch the key
/// from the trust-anchor channel, admit it ONLY through the tamatebako
/// root chain (never TOFU), and register it into the trusted keyring.
/// `Ok(None)` = offline (the pre-ceremony untrusted outcome stands);
/// the named `KeyRetrieval` failure journals
/// `event=key-retrieval-failed` and exits 72 (the trust class).
fn retrieve_slice_signer(
    ctx: &Ctx,
    sig: &SignaturePin,
) -> Result<Option<tebako_signer::KeyRetrieval>, ShimError> {
    let offline = crate::runtime::offline_mode(ctx);
    let fetch = |url: &str| tebako_http::get(url).map_err(|e| e.to_string());
    match tebako_signer::retrieve_signer_key(&ctx.home, &sig.keyid, offline, &fetch) {
        Ok(retrieval) => Ok(retrieval),
        Err(e) => {
            crate::runtime::journal(
                &ctx.home,
                &format!("event=key-retrieval-failed keyid={} reason={e}", sig.keyid),
            );
            Err(ShimError::new(EX_TEBAKO_TRUST, e.to_string()))
        }
    }
}

/// The `.asc` of a signature pin: a full reference, or an asset name
/// within the same release (`<artifact>.asc` by convention — the asc
/// follows the SELECTED artifact, the install path's rule). On a
/// `tfs+oci:` release there is no authored asc: the locator DERIVES from
/// the signed blob's digest (spec 38 §3's `sha256-<hex>.asc` sibling tag).
fn signature_reference(
    sig: &SignaturePin,
    release: &Reference,
    signed_blob_sha256: &str,
    arm: Arm,
) -> Result<Reference, ShimError> {
    if let Reference::Oci { host, repo, .. } = release {
        let tag = match arm {
            Arm::Classical => tebako_resolve::signature_tag(signed_blob_sha256),
            Arm::Pqc => tebako_resolve::pqc_signature_tag(signed_blob_sha256),
        };
        return Ok(Reference::Oci {
            host: host.clone(),
            repo: repo.clone(),
            tag: Some(tag),
            digest: None,
            sha256: None,
        });
    }
    let Some(asc) = &sig.asc else {
        return fail(
            EX_TEBAKO_MANIFEST,
            "signature.asc is absent on a non-OCI release ref — the registry row is malformed (validation refuses this shape)",
        );
    };
    if looks_like_reference(asc) {
        return Reference::parse(asc).map_err(|e| {
            ShimError::new(
                EX_TEBAKO_MANIFEST,
                format!("signature.asc does not parse: {e}"),
            )
        });
    }
    let mut reference = release.clone();
    match &mut reference {
        Reference::Service {
            artifact, sha256, ..
        } => {
            // The payload's own pin must not leak onto the signature asset.
            *sha256 = None;
            *artifact = Some(match artifact {
                Some(selected) => format!("{selected}.asc"),
                None => asc.clone(),
            });
            Ok(reference)
        }
        _ => fail(
            EX_TEBAKO_MANIFEST,
            format!(
                "signature.asc '{asc}' is an asset name but the release is not a service release — name a full reference instead"
            ),
        ),
    }
}

/// The reference-shape test (`tfs:` scheme or any `://` URL), the install
/// path's rule.
fn looks_like_reference(target: &str) -> bool {
    target.contains("://") || target.starts_with("tfs:")
}

/// A fetch/install failure of a pinned slice: the shim's code table (the
/// regcache mapping's twin).
fn map_fetch(e: ResolveError) -> ShimError {
    let code = match &e {
        ResolveError::Sha256Mismatch { .. } => EX_TEBAKO_SHA,
        ResolveError::LockTimeout { .. } | ResolveError::CacheIo { .. } => EX_TEBAKO_IO,
        ResolveError::Registry(_)
        | ResolveError::Reference(_)
        | ResolveError::OciInsecureTransport { .. }
        | ResolveError::OciLoopbackSchemeInvalid { .. }
        | ResolveError::DockerConfigMalformed { .. }
        | ResolveError::DockerCredentialHelperUnsupported { .. } => EX_TEBAKO_MANIFEST,
        _ => EX_TEBAKO_UNAVAILABLE,
    };
    ShimError::new(code, format!("cannot fetch the pinned slice: {e}"))
}
