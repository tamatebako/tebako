//! Hand-off (spec 07 §2.3): mount payload + ZERO OR MORE runtime payloads
//! + declared dependency mounts, then exec via launcher ABI v1 (spec 06):
//!
//! ```text
//! <runtime> --tebako-image <image>:<slot>:<mount> ...
//!           --tebako-entry <entrypoint> <args...>
//! ```
//!
//! The registry payload is a bare `.tfs` image (no tpkg trailer), so its
//! slot is always `0` (whole image) and its mount point is `/` of the
//! jail namespace; dependency mounts use the consumer-declared `mount:`
//! (spec 03 §2.3 locked MOUNT RULE). Image-era runtimes additionally
//! receive `TEBAKO_RUNTIME_IMAGE` (spec 06 §2).
//!
//! Zero-runtime entrypoints (no `runtime_requirement`) skip runtime
//! resolution entirely: the payload image itself is the program (the
//! self-launching-image contract — a fused bootstrap speaks the same ABI
//! shape minus the runtime prefix).

use std::path::PathBuf;

use tpkg::Requirement;

use crate::resolve::{self, Resolution};
use crate::runtime::{self, RuntimeProfile, RuntimeResolution};
use crate::versions;
use crate::{fail, Ctx, ShimError, EX_TEBAKO_MANIFEST, EX_TEBAKO_UNAVAILABLE};

/// One `--tebako-image` triple (spec 06 §1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountSpec {
    pub image: PathBuf,
    /// Bare registry images always mount as slot 0 (whole image).
    pub slot: u32,
    pub mount: String,
}

impl MountSpec {
    pub fn triple(&self) -> String {
        format!("{}:{}:{}", self.image.display(), self.slot, self.mount)
    }
}

/// The composed hand-off. `argv[0]` is the program; `env` entries are
/// exported on top of the inherited environment.
#[derive(Debug)]
pub struct ExecPlan {
    pub program: PathBuf,
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
    pub mounts: Vec<MountSpec>,
    pub runtime: RuntimeResolution,
}

/// Compose the mount set: the payload image at `/`, then each declared
/// dependency (spec 03 §2.3) resolved against the payload cache.
/// Public for the spec 26 §2 check engine (tebako-cli): a check run
/// mounts exactly the composition dispatch would.
pub fn compose_mounts(res: &Resolution, ctx: &Ctx) -> Result<Vec<MountSpec>, ShimError> {
    mounts_for(&res.record.image, res.manifest.requires(), &res.tool, ctx)
}

/// The mount set of one payload: its image at `/`, then each declared
/// dependency (spec 03 §2.3) resolved against the payload cache. Shared
/// by dispatch and by the spec 32 §2 child composition (the PROVIDER's
/// mounts in the spawned child's plan).
fn mounts_for(
    image: &std::path::Path,
    requires: &[Requirement],
    tool: &str,
    ctx: &Ctx,
) -> Result<Vec<MountSpec>, ShimError> {
    let mut mounts = vec![MountSpec {
        image: image.to_path_buf(),
        slot: 0,
        mount: "/".to_string(),
    }];
    for req in requires {
        let dep = dependency_mount(req, tool, ctx)?;
        if let Some(dep) = dep {
            mounts.push(dep);
        }
    }
    Ok(mounts)
}

/// A `requires:` edge → a cached payload image at the consumer-declared
/// mount point. `kind: language` edges are the runtime axis (resolved via
/// the entrypoint's `runtime_requirement`) and are never mounted; a
/// `runtime` edge (spec 30) is a SPAWNED dependency — resolved at
/// dispatch into the spawn lock, never co-mounted into this stack; an
/// `executable` edge (spec 03 §8 + spec 32) co-mounts only on its
/// `mount` axis (its `expose` axis is the spawn surface); edges without
/// a `mount` declare no mount in v1.
fn dependency_mount(
    req: &Requirement,
    tool: &str,
    ctx: &Ctx,
) -> Result<Option<MountSpec>, ShimError> {
    // spec 03 §2.3: a platform-skipped edge contributes NO mount — the
    // loud note fires once per dispatch in plan()'s walk, never here.
    if !req.covers_host(tpkg::Platform::host()) {
        return Ok(None);
    }
    let (kind, name, constraint, mount) = match req {
        Requirement::Language { .. } | Requirement::Runtime { .. } => return Ok(None),
        Requirement::Executable {
            name,
            payload,
            constraint,
            mount,
            ..
        } => {
            let Some(mount) = mount else {
                return Ok(None);
            };
            // spec 32 §1: the pin names the provider directly; without it
            // the capability scan answers (DependencyNotFound /
            // AmbiguousProvider). Cache-only — install is the explicit
            // verb (the shim's dep-mount posture).
            let provider =
                resolve_provider_payload(tool, name, payload.as_deref(), constraint, ctx)?;
            tebako_log::log!(
                tebako_log::Level::Debug,
                "shim",
                "dep-mount kind=executable name={} provider={} version={} mount={mount}",
                name,
                provider.name,
                provider.version
            );
            return Ok(Some(MountSpec {
                image: provider.image.clone(),
                slot: 0,
                mount: mount.clone(),
            }));
        }
        Requirement::Toolkit {
            name,
            constraint,
            mount,
            ..
        } => ("toolkit", name, constraint, mount),
        Requirement::Data {
            name,
            constraint,
            mount,
            ..
        } => ("data", name, constraint, mount),
    };
    let Some(mount) = mount else {
        return Ok(None);
    };
    let installed = resolve::installed_versions(&ctx.home, name)?;
    // The constraint was validated at manifest parse (tpkg::Constraint) —
    // the dispatcher only evaluates it.
    let constraint = versions::from_validated(constraint);
    let version = installed
        .iter()
        .filter(|v| constraint.matches(v))
        .max_by(|a, b| versions::compare(a, b));
    let Some(version) = version else {
        // tebako#460 (spec 05 §4a): run-time payload resolution — an
        // edge carrying a registry pin fetches its newest satisfying
        // published version through the locked-digest discipline; a
        // fetch that answers None keeps the honest cache-only refusal.
        if let Some(registry_ref) = req.registry() {
            if let Some(image) =
                crate::runtime::fetch_payload_by_lock(name, &constraint, registry_ref, ctx)?
            {
                tebako_log::log!(
                    tebako_log::Level::Debug,
                    "shim",
                    "dep-lock-fetch kind={kind} name={name} mount={mount}"
                );
                return Ok(Some(MountSpec {
                    image,
                    slot: 0,
                    mount: mount.clone(),
                }));
            }
        }
        return fail(
            EX_TEBAKO_MANIFEST,
            format!(
                "\"{tool}\" requires {kind} {name} but no satisfying version is installed (installed: {})\n  install the dependency, or run `tebako-shim doctor`",
                if installed.is_empty() {
                    "none".to_string()
                } else {
                    installed.join(", ")
                }
            ),
        );
    };
    tebako_log::log!(
        tebako_log::Level::Debug,
        "shim",
        "dep-mount kind={kind} name={name} version={version} mount={mount}"
    );
    Ok(Some(MountSpec {
        image: crate::manifest::payload_record(&ctx.home, name, version).image,
        slot: 0,
        mount: mount.clone(),
    }))
}

/// spec 32 §1/§5: resolve an executable edge's provider payload from the
/// store — CACHE-ONLY at dispatch (install is the explicit verb; the
/// shim's existing dep-mount posture). The `payload:` pin names the
/// provider by name; without it the capability scan answers: zero
/// candidates is `DependencyNotFound`, more than one provider payload is
/// `AmbiguousProvider` (spec 03 §8 — pin with `payload:`). Among one
/// provider's matching versions the newest wins.
fn resolve_provider_payload(
    tool: &str,
    name: &str,
    pin: Option<&str>,
    constraint: &tpkg::Constraint,
    ctx: &Ctx,
) -> Result<tpkg::payload_store::CachedPayload, ShimError> {
    let evaluable = versions::from_validated(constraint);
    let store_err = |e: String| ShimError::new(EX_TEBAKO_MANIFEST, e);
    if let Some(pin) = pin {
        let installed = resolve::installed_versions(&ctx.home, pin)?;
        let version = installed
            .iter()
            .filter(|v| evaluable.matches(v))
            .max_by(|a, b| versions::compare(a, b));
        let Some(version) = version else {
            return fail(
                EX_TEBAKO_MANIFEST,
                format!(
                    "\"{tool}\" requires executable {name} (provider payload {pin}) but no satisfying version is installed (installed: {})\n  install it with `tebako install {pin}`",
                    if installed.is_empty() {
                        "none".to_string()
                    } else {
                        installed.join(", ")
                    }
                ),
            );
        };
        return tpkg::payload_store::get(&ctx.home, pin, version)
            .map_err(store_err)?
            .ok_or_else(|| {
                ShimError::new(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "the installed record of provider payload {pin} {version} is incomplete (image or trust anchor missing)\n  re-install it with `tebako install {pin}`"
                    ),
                )
            });
    }
    let candidates = tpkg::payload_store::find_capability_providers(&ctx.home, name, constraint)
        .map_err(store_err)?;
    let mut names: Vec<String> = candidates.iter().map(|p| p.name.clone()).collect();
    names.sort();
    names.dedup();
    match names.len() {
        0 => fail(
            EX_TEBAKO_MANIFEST,
            format!(
                "\"{tool}\" requires executable {name} but no installed payload provides it (DependencyNotFound)\n  install a provider with `tebako install <payload>`"
            ),
        ),
        1 => {
            let provider_name = names.pop().unwrap_or_default();
            candidates
                .into_iter()
                .filter(|p| p.name == provider_name)
                .max_by(|a, b| versions::compare(&a.version, &b.version))
                .ok_or_else(|| {
                    ShimError::new(
                        EX_TEBAKO_MANIFEST,
                        format!("provider payload {provider_name} vanished mid-resolution"),
                    )
                })
        }
        _ => fail(
            EX_TEBAKO_MANIFEST,
            format!(
                "executable \"{name}\" is provided by more than one installed payload ({}) (AmbiguousProvider)\n  pin the provider with `payload:` on the edge",
                names.join(", ")
            ),
        ),
    }
}

/// The provider's entrypoint an exposed name dispatches to (spec 32 §1):
/// declared in the provider's `provides.entrypoints` and CARRYING
/// `runtime_requirement` — a runtime-less match (a toolkit executable, a
/// native entrypoint) is a named resolution error, never an exec-tier
/// fallback.
fn provider_spawn_entrypoint<'m>(
    provider: &'m tpkg::payload_store::CachedPayload,
    edge_name: &str,
    exposed: &str,
) -> Result<&'m tpkg::Entrypoint, ShimError> {
    let tpkg::Provides::App(app) = &provider.manifest.provides else {
        return fail(
            EX_TEBAKO_MANIFEST,
            format!(
                "executable edge \"{edge_name}\": provider payload {} {} is not an app payload — it declares no entrypoints to spawn",
                provider.name, provider.version
            ),
        );
    };
    let entry = app.entrypoints.iter().find(|e| e.name == exposed);
    let Some(entry) = entry else {
        return fail(
            EX_TEBAKO_MANIFEST,
            format!(
                "executable edge \"{edge_name}\": provider payload {} {} declares no entrypoint \"{exposed}\" — the expose list outruns the provider's declaration",
                provider.name, provider.version
            ),
        );
    };
    if entry.runtime_requirement.is_none() {
        return fail(
            EX_TEBAKO_MANIFEST,
            format!(
                "executable edge \"{edge_name}\": the provider's entrypoint \"{exposed}\" carries no runtime_requirement — a runtime-less entry has no spawn form, its surface is the exec tier",
            ),
        );
    }
    Ok(entry)
}

/// The runtime pair a payload row nests (spec 32 §5/§6): the provider's
/// resolved runtime, driven by the exposed entrypoints' own
/// `runtime_requirement`s. Every exposed name of the edge must resolve
/// to the SAME pair — a disagreement is a named error (split the edges).
fn provider_spawn_pair(
    provider: &tpkg::payload_store::CachedPayload,
    edge_name: &str,
    expose: &[String],
    allow_download: bool,
    ctx: &Ctx,
) -> Result<tpkg::runtime_store::CachedRuntime, ShimError> {
    let mut picked: Option<tpkg::runtime_store::CachedRuntime> = None;
    for exposed in expose {
        let entry = provider_spawn_entrypoint(provider, edge_name, exposed)?;
        let reqs = entry
            .runtime_requirement
            .as_ref()
            .expect("provider_spawn_entrypoint post-asserts runtime_requirement");
        // The PROVIDER manifest's min-runtime floor (spec 03 §2.9,
        // tebako#666) gates this pick — the spawned child is the
        // provider's own dispatch, driven by the provider's runtime.
        let rt = match runtime::resolve_runtime_profiled(
            Some(reqs),
            provider.manifest.min_runtime_tebako.as_deref(),
            provider.manifest.runtime_profile(),
            allow_download,
            ctx,
        )? {
            runtime::RuntimeResolution::Ready(rt) => *rt,
            runtime::RuntimeResolution::Zero => {
                unreachable!("a requirement was passed — never Zero")
            }
        };
        if !rt.has_env_image() {
            return fail(
                EX_TEBAKO_UNAVAILABLE,
                format!(
                    "the resolved {} runtime {} (tebako {}) carries no verified env image — a spawned payload needs the image pair; re-install it with `tebako install`",
                    reqs.engine(), rt.lang_version, rt.tebako_version
                ),
            );
        }
        match &picked {
            None => picked = Some(rt),
            Some(p)
                if p.lang_version == rt.lang_version
                    && p.tebako_version == rt.tebako_version
                    && p.engine == rt.engine => {}
            Some(p) => {
                return fail(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "executable edge \"{edge_name}\": the exposed entries disagree on the runtime pair ({} {} tebako {} vs {} {} tebako {}) — one payload row nests ONE pair; split the edge per runtime",
                        p.engine, p.lang_version, p.tebako_version, rt.engine, rt.lang_version, rt.tebako_version
                    ),
                );
            }
        }
    }
    picked.ok_or_else(|| {
        ShimError::new(
            EX_TEBAKO_MANIFEST,
            format!("executable edge \"{edge_name}\" exposes no entries"),
        )
    })
}

/// spec 30 §4 + spec 32 §5: append the spawn-lock rows of one manifest's
/// spawn edges, TRANSITIVELY — a runtime edge resolves its pair into a
/// runtime row; an expose-carrying executable edge resolves its provider
/// (cache-only) and the provider's runtime pair into a payload row, then
/// recurses into the provider's OWN spawn edges (the spawned child has
/// no loader, so the transitive pins compose here). Identical rows
/// dedupe; `visiting` is the payload-name cycle guard — a cycle through
/// spawn edges is a named error, never a recursion trap.
fn compose_spawn_lock(
    requires: &[Requirement],
    min_runtime_tebako: Option<&str>,
    profile: RuntimeProfile,
    allow_download: bool,
    ctx: &Ctx,
    visiting: &mut Vec<String>,
    rows: &mut Vec<String>,
) -> Result<(), ShimError> {
    for edge in requires {
        // spec 03 §2.3: a platform-skipped edge contributes NO spawn-lock
        // row (the loud note fired in plan()'s own walk for the consumer;
        // provider edges were noted at install).
        if !edge.covers_host(tpkg::Platform::host()) {
            continue;
        }
        match edge {
            Requirement::Runtime {
                engine,
                implementation,
                constraint,
                registry,
                ..
            } => {
                let rt = runtime::resolve_runtime_edge_profiled(
                    engine,
                    implementation.as_deref(),
                    constraint,
                    registry.as_deref(),
                    min_runtime_tebako,
                    profile,
                    allow_download,
                    ctx,
                )?;
                let row = tpkg::runtime_store::spawn_lock_entry(
                    engine,
                    &rt.lang_version,
                    &rt.tebako_version,
                );
                if !rows.contains(&row) {
                    rows.push(row);
                }
            }
            Requirement::Executable {
                name,
                payload,
                constraint,
                expose,
                ..
            } if !expose.is_empty() => {
                let provider =
                    resolve_provider_payload(name, name, payload.as_deref(), constraint, ctx)?;
                if visiting.iter().any(|p| p == &provider.name) {
                    return fail(
                        EX_TEBAKO_MANIFEST,
                        format!(
                            "spawn dependency cycle through provider payload \"{}\" ({}): the executable edges form a cycle — break it",
                            provider.name,
                            visiting.join(" -> ")
                        ),
                    );
                }
                let pair = provider_spawn_pair(&provider, name, expose, allow_download, ctx)?;
                let row = tpkg::runtime_store::spawn_lock_payload_entry(
                    &provider.name,
                    &provider.version,
                    &pair.engine,
                    &pair.lang_version,
                    &pair.tebako_version,
                );
                if !rows.contains(&row) {
                    rows.push(row);
                }
                visiting.push(provider.name.clone());
                compose_spawn_lock(
                    &provider.manifest.requires,
                    provider.manifest.min_runtime_tebako.as_deref(),
                    provider.manifest.runtime_profile(),
                    allow_download,
                    ctx,
                    visiting,
                    rows,
                )?;
                visiting.pop();
            }
            _ => {}
        }
    }
    Ok(())
}

/// The full dispatch (spec 07 §2): resolve payload version → resolve
/// runtime → compose the mount set → the ABI v1 exec plan. The trust
/// bridge (spec 17 §2.3) applies to the composed plan: the resolved
/// netconfig verdict rides the handoff env, and the java plane gets its
/// dispatcher-side append.
pub fn dispatch(tool: &str, user_args: &[String], ctx: &Ctx) -> Result<ExecPlan, ShimError> {
    // spec 07 §10: a runtime-own claim answers when NO payload provides or
    // exposes the name (the collision rule — the payload surface wins).
    if let Some(plan) = crate::runtime_own::maybe_dispatch(tool, user_args, ctx)? {
        return Ok(plan);
    }
    let res = resolve::resolve(tool, ctx)?;
    let (flags, args) = parse_jail_flags(user_args)?;
    let jail_env = compose_jail_env(&res, &flags, &args, ctx)?;
    let mut plan = plan(&res, &args, ctx, true, jail_env)?;
    crate::trust::apply(&mut plan, ctx)?;
    Ok(plan)
}

/// Apply the loader's default interpreter JIT policy (spec 17 §2.2a) to a
/// composed plan: the resolved runtime entry's declared capabilities
/// decide the default JIT when the manifest carries them (spec 13 §2a);
/// a legacy manifest keeps the version heuristic. The JIT is switched on
/// through the process env unless the invocation already made an explicit
/// choice (user env, RUBYOPT, leading interpreter args, or a
/// payload/config `interp_env` declaration). `args` are the visible
/// leading interpreter arguments (empty for a payload dispatch whose argv
/// reaches the script). Unknown capability strings in the entry are
/// ignored with a named diagnostic on stderr.
pub(crate) fn apply_default_jit_env(plan: &mut ExecPlan, ctx: &Ctx, args: &[String]) {
    let crate::runtime::RuntimeResolution::Ready(rt) = &plan.runtime else {
        return;
    };
    let engine = rt.engine.clone();
    let lang_version = rt.lang_version.clone();
    let capabilities = rt.capabilities.clone();
    if let Some(caps) = &capabilities {
        for note in caps.diagnostics() {
            eprintln!("tebako-shim: note: {note} (runtime {engine} {lang_version})");
        }
    }
    let existing = plan.env.clone();
    let get = |name: &str| -> Option<String> {
        ctx.env.get(name).cloned().or_else(|| {
            existing
                .iter()
                .rev()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
        })
    };
    for (k, v) in
        tpkg::jit::handoff_env_with(&engine, &lang_version, capabilities.as_ref(), &get, args)
    {
        if let Some(slot) = plan.env.iter_mut().find(|(pk, _)| *pk == k) {
            slot.1 = v;
        } else {
            plan.env.push((k, v));
        }
    }
}

/// The call-independent core of an [`ExecPlan`] (spec 46 §10): everything
/// [`plan`] composes from the payload, the runtime and the store — the
/// program, the argv prefix, the env rows, the mounts, the runtime
/// resolution — ahead of the two call-dependent inserts: the dispatcher's
/// jail env rows (they ride BETWEEN the plan's own head rows and the
/// interp/profile/JIT tail rows) and the user argv (the tail). A warm
/// worker (spec 46 §10) builds these once per boot and completes a plan
/// per call with [`PlanParts::finish`]; `finish` composes byte-identical
/// argv and env ordering to [`plan`].
#[derive(Debug, Clone)]
pub struct PlanParts {
    pub program: PathBuf,
    pub argv: Vec<String>,
    pub env_head: Vec<(String, String)>,
    pub env_tail: Vec<(String, String)>,
    pub mounts: Vec<MountSpec>,
    pub runtime: RuntimeResolution,
}

impl PlanParts {
    /// Complete the plan with one call's inserts: the dispatcher's jail
    /// env rows and the user argv, in the exact positions [`plan`] places
    /// them — the jail rows ride after the plan's own head rows (the
    /// manifest/host values: the computed jail env wins over every
    /// manifest/host value, spec 08) and ahead of the interp/profile/JIT
    /// tail rows.
    pub fn finish(&self, user_args: &[String], jail_env: Vec<(String, String)>) -> ExecPlan {
        let mut argv = self.argv.clone();
        argv.extend(user_args.iter().cloned());
        let mut env = self.env_head.clone();
        env.extend(jail_env);
        env.extend(self.env_tail.iter().cloned());
        ExecPlan {
            program: self.program.clone(),
            argv,
            env,
            mounts: self.mounts.clone(),
            runtime: self.runtime.clone(),
        }
    }
}

/// Split a plan's composed env at the jail-env insert point: everything
/// ahead of index `head_len` is the head, the rest the tail.
fn split_parts(mut plan: ExecPlan, head_len: usize) -> PlanParts {
    let env_tail = plan.env.split_off(head_len);
    PlanParts {
        program: plan.program,
        argv: plan.argv,
        env_head: plan.env,
        env_tail,
        mounts: plan.mounts,
        runtime: plan.runtime,
    }
}

/// The plan behind [`dispatch`], parameterized so `which` can resolve
/// without downloading (`allow_download = false`).
pub fn plan(
    res: &Resolution,
    user_args: &[String],
    ctx: &Ctx,
    allow_download: bool,
    jail_env: Vec<(String, String)>,
) -> Result<ExecPlan, ShimError> {
    Ok(plan_parts(res, ctx, allow_download)?.finish(user_args, jail_env))
}

/// The ecosystem-hook plan (spec 16 §3.9, tebako#1463): the payload's own
/// dispatch with the entry the hook delegated to. `entry` names either a
/// declared entrypoint of the payload (ruby's lockfile-bound app) or a
/// bare runtime-own tool name (`uv`, `pip`, `npm`, `npx`) the payload
/// does not declare — then the entry token rides BARE and resolves
/// against the runtime's own embedded manifest at boot (spec 17 §1's
/// bare-name rule), under the payload's primary entrypoint's runtime
/// requirement, with the payload's `--tebako-image` stack mounted. A
/// payload-declared entrypoint of the same name always wins (the payload
/// surface wins, spec 07 §10).
pub fn hook_plan(
    res: &Resolution,
    entry: &str,
    user_args: &[String],
    ctx: &Ctx,
    allow_download: bool,
    jail_env: Vec<(String, String)>,
) -> Result<ExecPlan, ShimError> {
    Ok(plan_for(res, Some(entry), ctx, allow_download)?.finish(user_args, jail_env))
}

/// The entry a hook names: the payload's own declared entrypoint when it
/// declares one, else a bare runtime-own tool token under the primary
/// entrypoint's runtime requirement.
fn hook_entrypoint(
    res: &Resolution,
    name: &str,
) -> Result<crate::manifest::Dispatchable, ShimError> {
    if let Some(entry) = res.manifest.entrypoint(name) {
        return Ok(entry);
    }
    let primary = res
        .manifest
        .entrypoints()
        .iter()
        .find(|e| e.is_active())
        .or_else(|| res.manifest.entrypoints().first())
        .ok_or_else(|| {
            ShimError::new(
                EX_TEBAKO_MANIFEST,
                format!(
                    "payload \"{}\" {} declares no entrypoint — an ecosystem hook delegates through the payload's own runtime (the hook needs an app payload with an entrypoint)",
                    res.payload_name, res.version
                ),
            )
        })?;
    Ok(crate::manifest::Dispatchable {
        name: name.to_string(),
        path: name.to_string(),
        args_default: Vec::new(),
        runtime_requirement: primary.runtime_requirement.clone(),
        active: true,
    })
}

/// [`plan`]'s call-independent core ([`PlanParts`]): the same refusal
/// order, the same composition, without the two per-call inserts.
pub fn plan_parts(
    res: &Resolution,
    ctx: &Ctx,
    allow_download: bool,
) -> Result<PlanParts, ShimError> {
    plan_for(res, None, ctx, allow_download)
}

/// [`plan_parts`]'s core parameterized by the ecosystem-hook entry
/// (`Some(name)` — the hook's delegated entry, tebako#1463).
fn plan_for(
    res: &Resolution,
    hook_entry: Option<&str>,
    ctx: &Ctx,
    allow_download: bool,
) -> Result<PlanParts, ShimError> {
    // NestedAugment (spec 07 §7): the ROOT payload's own manifest carries
    // `augments:` — a slice dispatched as the root. First check, every
    // arm (exposed, zero-runtime, …): a slice attaches through the base's
    // dispatch, never heads one.
    crate::slices::refuse_root_augments(res)?;
    // spec 30 §3: an exposed name dispatches the RUNTIME's own boot. The
    // consumer payload is never mounted (nothing of it exists in the
    // child's VFS); the bare entry name resolves against the runtime's
    // own embedded manifest (spec 17 §1's bare-name rule), so its
    // args_default compose child-side.
    if let Some(Requirement::Runtime {
        engine,
        implementation,
        constraint,
        registry,
        ..
    }) = &res.exposed
    {
        let rt = runtime::resolve_runtime_edge_profiled(
            engine,
            implementation.as_deref(),
            constraint,
            registry.as_deref(),
            res.manifest.min_runtime_tebako(),
            res.manifest.runtime_profile(),
            allow_download,
            ctx,
        )?;
        let image = rt
            .image_handoff_path()
            .expect("resolve_runtime_edge post-asserts the env image");
        let argv = vec![
            rt.exe.to_string_lossy().into_owned(),
            "--tebako-entry".to_string(),
            res.entrypoint_name.clone(),
        ];
        let env = vec![(
            "TEBAKO_RUNTIME_IMAGE".to_string(),
            image.to_string_lossy().into_owned(),
        )];
        let head_len = env.len();
        let mut plan = ExecPlan {
            program: rt.exe.clone(),
            argv,
            env,
            mounts: Vec::new(),
            runtime: RuntimeResolution::Ready(Box::new(rt)),
        };
        // The consumer payload's interp_env declares options for exactly
        // this runtime (spec 07 §9.1) — the exposed name IS its engine.
        apply_interp_env(&mut plan, res, ctx)?;
        apply_profile_environment(&mut plan, ctx)?;
        apply_default_jit_env(&mut plan, ctx, &[]);
        return Ok(split_parts(plan, head_len));
    }
    // spec 32 §2/§3: an exposed name of an EXECUTABLE edge dispatches
    // the PROVIDER payload's own managed dispatch as the child — its own
    // runtime pair, its own image co-mounted at / with its own dependency
    // mounts, the entry resolved against the provider image's
    // entrypoints (spec 17 §1's app-payload rule). The consumer payload
    // is never mounted in the child.
    if let Some(Requirement::Executable {
        name,
        payload,
        constraint,
        expose,
        ..
    }) = &res.exposed
    {
        let provider =
            resolve_provider_payload(&res.tool, name, payload.as_deref(), constraint, ctx)?;
        // Validate the exposed entry (named errors for the undeclared /
        // runtime-less classes) before composing around it.
        provider_spawn_entrypoint(&provider, name, &res.entrypoint_name)?;
        let pair = provider_spawn_pair(&provider, name, expose, allow_download, ctx)?;
        let image = pair
            .image_handoff_path()
            .expect("provider_spawn_pair post-asserts the env image");
        let mounts = mounts_for(&provider.image, &provider.manifest.requires, &res.tool, ctx)?;
        let mut argv = vec![pair.exe.to_string_lossy().into_owned()];
        for m in &mounts {
            argv.push("--tebako-image".to_string());
            argv.push(m.triple());
        }
        argv.push("--tebako-entry".to_string());
        argv.push(res.entrypoint_name.clone());
        let mut env = vec![(
            "TEBAKO_RUNTIME_IMAGE".to_string(),
            image.to_string_lossy().into_owned(),
        )];
        // The child's fresh spawn lock (spec 32 §2): the provider's OWN
        // spawn edges, resolved transitively — the parent's lock never
        // leaks (the child's driver strips and rebuilds; here the shim
        // composes the whole child env, so only the fresh rows are set).
        let mut rows = Vec::new();
        let mut visiting = vec![res.payload_name.clone(), provider.name.clone()];
        compose_spawn_lock(
            &provider.manifest.requires,
            provider.manifest.min_runtime_tebako.as_deref(),
            provider.manifest.runtime_profile(),
            allow_download,
            ctx,
            &mut visiting,
            &mut rows,
        )?;
        if !rows.is_empty() {
            env.push((
                tpkg::runtime_store::SPAWN_LOCK_VAR.to_string(),
                rows.join(";"),
            ));
        }
        let head_len = env.len();
        let mut plan = ExecPlan {
            program: pair.exe.clone(),
            argv,
            env,
            mounts,
            runtime: RuntimeResolution::Ready(Box::new(pair)),
        };
        apply_default_jit_env(&mut plan, ctx, &[]);
        return Ok(split_parts(plan, head_len));
    }
    let entry = match hook_entry {
        Some(name) => hook_entrypoint(res, name)?,
        None => res
            .manifest
            .entrypoint(&res.entrypoint_name)
            .ok_or_else(|| {
                ShimError::new(
                    EX_TEBAKO_MANIFEST,
                    format!(
                        "payload \"{}\" {} declares no entrypoint \"{}\"",
                        res.payload_name, res.version, res.entrypoint_name
                    ),
                )
            })?,
    };
    // spec 03 §2.3: the platform-skipped edges of the dispatching payload
    // note themselves LOUDLY once per dispatch (journal + stderr) — the
    // mount and spawn-lock walks below then skip them structurally.
    let host = tpkg::Platform::host();
    for edge in res.manifest.requires() {
        if !edge.covers_host(host) {
            crate::runtime::journal(&ctx.home, &edge.platform_skip_journal(host));
            eprintln!("tebako-shim: note: {}", edge.platform_skip_note(host));
        }
    }
    let mut mounts = compose_mounts(res, ctx)?;
    // spec 03 §2.11 + spec 05 §5: the payload's declared env-image
    // profile rides the runtime pick — a full-pinned payload never
    // resolves a lean row, a lean-pinned payload never the full one.
    let runtime = runtime::resolve_runtime_profiled(
        entry.runtime_requirement.as_ref(),
        res.manifest.min_runtime_tebako(),
        res.manifest.runtime_profile(),
        allow_download,
        ctx,
    )?;
    // Extension slices (spec 03 §2.8 + spec 07 §2 step 3a): the attached
    // slices' triples append AFTER the app's own mounts, ahead of the
    // triple render in both Ready arms below (the Zero arm carries no
    // VFS — attach notes and returns empty there).
    let slice_mounts = crate::slices::attach(res, &runtime, allow_download, ctx)?;
    mounts.extend(slice_mounts);
    tebako_log::log!(
        tebako_log::Level::Debug,
        "shim",
        "dispatch tool={} payload={}@{} source={:?} mounts={} runtime={}",
        res.tool,
        res.payload_name,
        res.version,
        res.source,
        mounts.len(),
        match &runtime {
            RuntimeResolution::Ready(rt) => format!(
                "{} {} (tebako {})",
                rt.engine, rt.lang_version, rt.tebako_version
            ),
            RuntimeResolution::Zero => "zero".to_string(),
        }
    );

    let mut argv: Vec<String> = Vec::new();
    let mut env: Vec<(String, String)> = Vec::new();
    let (program, runtime) = match runtime {
        RuntimeResolution::Ready(rt) => {
            // spec 33 §1/§7: the resolved runtime's cached release-index
            // shard may mirror an on_runtime block — then the OWNER's exe
            // is the program and the depending runtime's env image
            // co-mounts at the declared point as the FIRST triple (the
            // driver-side discovery order), ahead of the payload stack.
            let exe_name = rt
                .exe
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mirror = tpkg::runtime_store::on_runtime_mirror(&rt.dir, &exe_name)
                .map_err(|e| ShimError::new(EX_TEBAKO_MANIFEST, e))?;
            match mirror {
                Some(mirror) => {
                    let Some(dep_image) = rt.image.clone() else {
                        // A LAZY_SEEDING dep cannot co-mount: the
                        // `--tebako-image` triple grammar mounts FILES
                        // (spec 39 changes the env-image handoff only)
                        // — the named refusal points at the seal.
                        if rt.lazy.is_some() {
                            return fail(
                                EX_TEBAKO_UNAVAILABLE,
                                format!(
                                    "the resolved {} runtime {} (tebako {}) declares on_runtime but its env image is LAZY_SEEDING — an on_runtime co-mount needs the sealed image; seal it with `tebako cache seal` or re-install the runtime eagerly",
                                    rt.engine, rt.lang_version, rt.tebako_version
                                ),
                            );
                        }
                        return fail(
                            EX_TEBAKO_UNAVAILABLE,
                            format!(
                                "the resolved {} runtime {} (tebako {}) declares on_runtime but carries no verified env image — the composition needs the image pair; re-install it with `tebako install`",
                                rt.engine, rt.lang_version, rt.tebako_version
                            ),
                        );
                    };
                    let owner = runtime::resolve_owner(&mirror, allow_download, ctx)?;
                    let owner_image = owner
                        .image_handoff_path()
                        .expect("resolve_runtime_edge post-asserts the env image");
                    tebako_log::log!(
                        tebako_log::Level::Debug,
                        "shim",
                        "on_runtime: dep={} {} (tebako {}) owner={} {} (tebako {}) mount={}",
                        rt.engine,
                        rt.lang_version,
                        rt.tebako_version,
                        owner.engine,
                        owner.lang_version,
                        owner.tebako_version,
                        mirror.mount
                    );
                    argv.push(owner.exe.to_string_lossy().into_owned());
                    argv.push("--tebako-image".to_string());
                    argv.push(format!("{}:0:{}", dep_image.display(), mirror.mount));
                    for m in &mounts {
                        argv.push("--tebako-image".to_string());
                        argv.push(m.triple());
                    }
                    argv.push("--tebako-entry".to_string());
                    argv.push(entry.path.clone());
                    env.push((
                        "TEBAKO_RUNTIME_IMAGE".to_string(),
                        owner_image.to_string_lossy().into_owned(),
                    ));
                    mounts.insert(
                        0,
                        MountSpec {
                            image: dep_image,
                            slot: 0,
                            mount: mirror.mount.clone(),
                        },
                    );
                    (owner.exe.clone(), RuntimeResolution::Ready(Box::new(owner)))
                }
                None => {
                    argv.push(rt.exe.to_string_lossy().into_owned());
                    for m in &mounts {
                        argv.push("--tebako-image".to_string());
                        argv.push(m.triple());
                    }
                    argv.push("--tebako-entry".to_string());
                    argv.push(entry.path.clone());
                    if let Some(image) = rt.image_handoff_path() {
                        // spec 06 §2: image-era drivers mount the env image; v1
                        // runtimes ignore it (graceful degradation). A
                        // LAZY_SEEDING entry hands the ABSENT image path —
                        // the driver state-detects against the descriptor
                        // (spec 39 §9).
                        env.push((
                            "TEBAKO_RUNTIME_IMAGE".to_string(),
                            image.to_string_lossy().into_owned(),
                        ));
                    }
                    (rt.exe.clone(), RuntimeResolution::Ready(rt))
                }
            }
        }
        RuntimeResolution::Zero => {
            // Zero-runtime: the install-time materialization is the
            // program (a run never materializes — install is the
            // explicit verb). The child runs from the store tree (host
            // paths) — it needs NO VFS mounts and NO preload shim. The
            // preload shim's env (LD_PRELOAD / DYLD_INSERT_LIBRARIES)
            // would otherwise be inherited from the parent runtime and
            // intercept the child's own IO (the openjdk JVM's boot
            // classpath failure, dogfood-found 2026-08-12).
            let entry_host = res.record.tree.join(entry.path.trim_start_matches('/'));
            if !entry_host.is_file() {
                return fail(
                    EX_TEBAKO_UNAVAILABLE,
                    format!(
                        "zero-runtime entrypoint \"{}\" of \"{}\" {} is not materialized at {}\n  materialize it with `tebako install {}`",
                        res.tool,
                        res.payload_name,
                        res.version,
                        entry_host.display(),
                        res.payload_name,
                    ),
                );
            }
            argv.push(entry_host.to_string_lossy().into_owned());
            // tebako#503: with no runtime there is no driver, so the shim
            // stays the sole composer of the entrypoint's declared
            // `args_default` here — as leading args after the entry host
            // path. The runtime path's driver composes them between the
            // interpreter and the entry instead (spec 17 §1).
            argv.extend(entry.args_default.iter().cloned());
            (entry_host, RuntimeResolution::Zero)
        }
    };

    // spec 30 §4 + spec 32 §5: the payload's spawn edges resolve at
    // dispatch (runtimes download per the caller; provider payloads are
    // cache-only — install is the explicit verb) and pin the driver's
    // spawn-time picks via TEBAKO_SPAWN_LOCK — runtime rows
    // (`engine=lang_version:tebako_version`) and payload rows
    // (`provider@version=engine=lv:tv`), `;`-joined, manifest order,
    // composed TRANSITIVELY (a provider payload's own spawn edges join
    // the one lock — the spawned child has no loader). A payload without
    // spawn edges exports nothing.
    let mut spawn_lock = Vec::new();
    let mut visiting = vec![res.payload_name.clone()];
    compose_spawn_lock(
        res.manifest.requires(),
        res.manifest.min_runtime_tebako(),
        res.manifest.runtime_profile(),
        allow_download,
        ctx,
        &mut visiting,
        &mut spawn_lock,
    )?;
    if !spawn_lock.is_empty() {
        env.push((
            tpkg::runtime_store::SPAWN_LOCK_VAR.to_string(),
            spawn_lock.join(";"),
        ));
    }

    // The dispatcher's computed jail env rows ride BETWEEN this head and
    // the interp/profile/JIT tail ([`PlanParts::finish`]); the caller's
    // argv is the argv tail.
    let head_len = env.len();

    let mut plan = ExecPlan {
        program,
        argv,
        env,
        mounts,
        runtime,
    };
    // spec 07 §9.1 / spec 17 §2.2: the dispatch-time interp_env chain —
    // the winning keys ride the plan's env (the process env's own wins
    // are passive).
    apply_interp_env(&mut plan, res, ctx)?;
    apply_profile_environment(&mut plan, ctx)?;
    apply_default_jit_env(&mut plan, ctx, &[]);
    Ok(split_parts(plan, head_len))
}

/// Apply the configuration profile's `environment:` defaults
/// (store-config minor 8, spec 16 §6.2): every key the operator's own
/// process env does not set (the operator always wins) and no earlier
/// hand-off row already carries (the explicit per-tool interp_env and
/// the computed jail env win) rides the plan's env to the runtime.
pub(crate) fn apply_profile_environment(plan: &mut ExecPlan, ctx: &Ctx) -> Result<(), ShimError> {
    let cfg = crate::config::load_config(&ctx.home)?;
    if cfg.environment.is_empty() {
        return Ok(());
    }
    for (key, value) in &cfg.environment {
        if ctx.env.contains_key(key) {
            continue;
        }
        if plan.env.iter().any(|(k, _)| k == key) {
            continue;
        }
        plan.env.push((key.clone(), value.clone()));
    }
    Ok(())
}

// ---------------------------------------------------------------------
// Jail flags (spec 08 §2 — the dispatcher's tightening surface)
// ---------------------------------------------------------------------

/// The dispatcher's jail flags: `--jail <spec>` (`open` | `deny` |
/// `deny:arg` | a YAML file | the TEBAKO_JAIL env grammar), `--mount
/// <host:mount:ro|rw>` (repeatable), `--no-host`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JailFlags {
    pub jail: Option<String>,
    pub mounts: Vec<String>,
    pub no_host: bool,
    /// `--airgap`: the enforced network-deny mode (tebako#1397).
    pub airgap: bool,
}

/// Split the dispatcher's flags from the payload's argv. Only the exact
/// known tokens are consumed; anything else — unknown flags included —
/// stops the scan and rides to the payload verbatim (a shim's whole job
/// is forwarding argv). `--` ends the scan; everything after it is the
/// payload's (the escape hatch for payload args literally named
/// `--jail`/`--mount`/`--no-host`).
pub fn parse_jail_flags(args: &[String]) -> Result<(JailFlags, Vec<String>), ShimError> {
    let mut flags = JailFlags::default();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (arg.as_str(), None),
        };
        match flag {
            "--" => return Ok((flags, args[i + 1..].to_vec())),
            "--jail" | "--mount" => {
                let value = match inline {
                    Some(v) => v,
                    None => {
                        i += 1;
                        args.get(i).cloned().ok_or_else(|| {
                            ShimError::new(
                                crate::EX_USAGE,
                                format!("option '{flag}' requires a value"),
                            )
                        })?
                    }
                };
                if flag == "--jail" {
                    flags.jail = Some(value);
                } else {
                    flags.mounts.push(value);
                }
            }
            "--no-host" => {
                if inline.is_some() {
                    return fail(crate::EX_USAGE, "option '--no-host' takes no value");
                }
                flags.no_host = true;
            }
            "--airgap" => {
                if inline.is_some() {
                    return fail(crate::EX_USAGE, "option '--airgap' takes no value");
                }
                flags.airgap = true;
            }
            _ => {
                // A non-flag token or an unknown flag: the payload's,
                // verbatim (a shim's whole job is forwarding argv; unknown
                // flags belong to payload CLIs).
                return Ok((flags, args[i..].to_vec()));
            }
        }
        i += 1;
    }
    Ok((flags, Vec::new()))
}

/// Compose the dispatch-time jail env (spec 08 §2/§4): the payload
/// mirror's `capabilities.host` REQUEST ∩ the user's tightening flags =
/// the effective jail, exported as TEBAKO_JAIL with the audit source
/// (TEBAKO_JAIL_SOURCE) and the journal pointer (TEBAKO_JAIL_JOURNAL →
/// this home's journal.log, the bootstrap's convention). With
/// `argument_files: auto-allowed` the payload args naming existing files
/// become read-only grants. Empty when no policy applies (byte-identical
/// legacy dispatch).
pub fn compose_jail_env(
    res: &Resolution,
    flags: &JailFlags,
    args: &[String],
    ctx: &Ctx,
) -> Result<Vec<(String, String)>, ShimError> {
    let request = res.manifest.host_jail();
    let env_airgap = tpkg::jail::airgap_from_env(|k| ctx.env_get(k).map(str::to_string))
        .map_err(|e| ShimError::new(crate::EX_USAGE, e.to_string()))?;
    let airgap = flags.airgap || env_airgap;
    let flag_user = tpkg::HostJail::from_dispatch_flags(
        flags.jail.as_deref(),
        &flags.mounts,
        flags.no_host,
        airgap,
    )
    .map_err(|e| ShimError::new(crate::EX_USAGE, format!("{e}")))?;
    // The configuration profile's `jail:` default (store-config minor 8,
    // spec 16 §6.2) is the user-side policy a dispatch composes against
    // the payload's request; explicit flags tighten it further (spec 08
    // §2's tighten-only law — the profile never loosens, flags never
    // loosen the profile). The air-gap flag/env rides `flag_user` as an
    // airgap token, so intersecting it caps every profile network grant.
    let profile_jail = crate::config::load_config(&ctx.home)?.jail;
    let user = match (profile_jail, flag_user) {
        (Some(base), Some(flag)) => Some(tpkg::jail::intersect(&base, &flag)),
        (Some(base), None) => Some(base),
        (None, Some(flag)) => Some(flag),
        (None, None) => None,
    }
    // A policy indistinguishable from no policy exports nothing (spec 08
    // §2: the no-policy path stays byte-identical).
    .filter(|u| !u.is_trivially_open());
    let mut out = Vec::new();
    if let Some(user) = &user {
        // spec 32 §4 (locked): operator tightening is HEREDITARY — the
        // parent's user directives ride every spawned child as the
        // ceiling over the child's own recomputed union (a spawned child
        // never holds a grant the operator denied the parent). The
        // driver's spawn plan intersects it in; it inherits onward to
        // deeper spawns (the plan's env-op block never strips it).
        out.push((
            tpkg::runtime_store::JAIL_TIGHTENING_VAR.to_string(),
            user.to_env_spec(&[]),
        ));
    }
    let Some((jail, source)) = tpkg::jail::effective(request, user.as_ref()) else {
        return Ok(out);
    };
    if jail.is_trivially_open() {
        return Ok(out);
    }
    let arg_files = if jail.argument_files.auto {
        tpkg::jail::resolve_argument_files(args)
    } else {
        Vec::new()
    };
    out.extend([
        ("TEBAKO_JAIL".to_string(), jail.to_env_spec(&arg_files)),
        ("TEBAKO_JAIL_SOURCE".to_string(), source.to_string()),
        (
            "TEBAKO_JAIL_JOURNAL".to_string(),
            ctx.home.join("journal.log").to_string_lossy().into_owned(),
        ),
    ]);
    if jail.airgap {
        out.push((tpkg::jail::AIRGAP_VAR.to_string(), "1".to_string()));
    }
    Ok(out)
}

/// One key's winning layer in the spec 07 §9.1 interp_env chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterpEnvSource {
    /// The operator's invocation environment (the passive win — the
    /// variable is simply there, never rewritten).
    Env,
    /// `~/.tebako/config.yaml`'s per-tool `env:` map.
    Config,
    /// The package manifest's `entries[].interp_env` (the standalone
    /// form; managed dispatch has no L2 — never emitted here).
    Package,
    /// The payload's L1 `interp_env:` (the slice author's default).
    Payload,
    /// No layer declares the key — the interpreter's own default
    /// stands (the reporting surface's rendering; never an export).
    Builtin,
}

impl InterpEnvSource {
    /// The spec 15 §4 provenance label.
    pub fn label(&self) -> &'static str {
        match self {
            InterpEnvSource::Env => "env",
            InterpEnvSource::Config => "config",
            InterpEnvSource::Package => "package",
            InterpEnvSource::Payload => "payload",
            InterpEnvSource::Builtin => "built-in",
        }
    }
}

/// One effective interp_env entry: the key, the winning value, and the
/// layer that won (spec 15 §4's provenance rendering).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterpEnvEntry {
    pub key: String,
    pub value: Option<String>,
    pub source: InterpEnvSource,
}

/// The spec 07 §9.1 chain, managed mode: per declared key (the union of
/// the config and payload maps), FIRST SET wins — process env (passive),
/// then the per-tool config map, then the payload's L1 declaration. The
/// package-manifest layer exists only in standalone dispatch (the
/// bootstrap composes it from the L2 mirror; there is no L2 here).
pub fn effective_interp_env(
    payload: &std::collections::BTreeMap<String, String>,
    config: Option<&std::collections::BTreeMap<String, String>>,
    process_env: &std::collections::BTreeMap<String, String>,
) -> Vec<InterpEnvEntry> {
    let mut keys: std::collections::BTreeSet<&String> = payload.keys().collect();
    if let Some(config) = config {
        keys.extend(config.keys());
    }
    keys.into_iter()
        .map(|key| {
            if let Some(v) = process_env.get(key) {
                InterpEnvEntry {
                    key: key.clone(),
                    value: Some(v.clone()),
                    source: InterpEnvSource::Env,
                }
            } else if let Some(v) = config.and_then(|c| c.get(key)) {
                InterpEnvEntry {
                    key: key.clone(),
                    value: Some(v.clone()),
                    source: InterpEnvSource::Config,
                }
            } else {
                // The union guarantees the payload declares the key here.
                InterpEnvEntry {
                    key: key.clone(),
                    value: payload.get(key).cloned(),
                    source: InterpEnvSource::Payload,
                }
            }
        })
        .collect()
}

/// The dispatcher-side export (spec 17 §2.2): every winning key NOT
/// already in the process env rides the plan's env to the runtime
/// process. Never scrubs, never rewrites, never synthesizes a value for
/// an unset-declared key. Not applied to an exposed-executable dispatch
/// (spec 32 §2): that child is the PROVIDER's own boot — the consumer's
/// declarations would inherit in as its layer 1, and the provider's own
/// chain is the shim dispatch it was supposed to go through.
fn apply_interp_env(plan: &mut ExecPlan, res: &Resolution, ctx: &Ctx) -> Result<(), ShimError> {
    let payload = &res.manifest.payload_manifest().interp_env;
    let cfg = crate::config::load_config(&ctx.home)?;
    let config = cfg.interp_env_for(&res.chain_tool);
    if payload.is_empty() && config.is_none() {
        return Ok(());
    }
    for entry in effective_interp_env(payload, config, &ctx.env) {
        if entry.source == InterpEnvSource::Env {
            continue; // the passive win — already inherited
        }
        let Some(value) = entry.value else { continue };
        if plan.env.iter().any(|(k, _)| *k == entry.key) {
            continue;
        }
        plan.env.push((entry.key, value));
    }
    Ok(())
}

/// Exec the plan, replacing the process (unix). Never returns on success.
///
/// Zero-runtime dispatches scrub the preload shim's env (`LD_PRELOAD`,
/// `DYLD_INSERT_LIBRARIES`): the child runs from the store tree (host
/// paths), not the VFS, and the inherited shim would intercept its IO
/// (the openjdk JVM's boot classpath failure, dogfood-found 2026-08-12).
#[cfg(unix)]
pub fn exec(plan: &ExecPlan) -> ShimError {
    use std::os::unix::process::CommandExt as _;
    let mut cmd = std::process::Command::new(&plan.program);
    cmd.args(&plan.argv[1..]);
    for (k, v) in &plan.env {
        cmd.env(k, v);
    }
    if matches!(plan.runtime, RuntimeResolution::Zero) {
        cmd.env_remove("LD_PRELOAD");
        cmd.env_remove("DYLD_INSERT_LIBRARIES");
        cmd.env_remove("DYLD_PRINT_LIBRARIES");
        cmd.env_remove("TEBAKO_TFS_MOUNTS");
        cmd.env_remove("TEBAKO_MOUNT");
    }
    let err = cmd.exec();
    ShimError::new(
        crate::EX_TEBAKO_IO,
        format!("cannot execute {}: {err}", plan.program.display()),
    )
}

/// Windows has no execve(2): spawn the child, wait, and exit with its
/// code (the same contract the bootstrap's spawn_handoff implements for
/// the runtime handoff — the user sees the program's own exit code).
/// Never returns on success.
#[cfg(windows)]
pub fn exec(plan: &ExecPlan) -> ShimError {
    install_ctrl_swallow();
    let mut cmd = std::process::Command::new(&plan.program);
    cmd.args(&plan.argv[1..]);
    for (k, v) in &plan.env {
        cmd.env(k, v);
    }
    if matches!(plan.runtime, RuntimeResolution::Zero) {
        cmd.env_remove("LD_PRELOAD");
        cmd.env_remove("DYLD_INSERT_LIBRARIES");
        cmd.env_remove("DYLD_PRINT_LIBRARIES");
        cmd.env_remove("TEBAKO_TFS_MOUNTS");
        cmd.env_remove("TEBAKO_MOUNT");
    }
    match cmd.spawn().and_then(|mut child| child.wait()) {
        Ok(status) => std::process::exit(status.code().unwrap_or(1)),
        Err(e) => ShimError::new(
            crate::EX_TEBAKO_IO,
            format!("cannot execute {}: {e}", plan.program.display()),
        ),
    }
}

/// Console Ctrl handling for the spawn handoff (the bootstrap's rule,
/// same reasoning): the child shares our console process group, so
/// CTRL_C/CTRL_BREAK reach it directly (the payload sees its normal
/// SIGINT); the shim must outlive the child to propagate its exit code,
/// so its own copy of those events is swallowed.
#[cfg(windows)]
unsafe extern "system" fn ctrl_swallow(ctrl_type: u32) -> windows_sys::core::BOOL {
    use windows_sys::Win32::Foundation::{FALSE, TRUE};
    use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT};
    match ctrl_type {
        CTRL_C_EVENT | CTRL_BREAK_EVENT => TRUE,
        // CLOSE/LOGOFF/SHUTDOWN keep the default processing (terminate).
        _ => FALSE,
    }
}

#[cfg(windows)]
fn install_ctrl_swallow() {
    // Best-effort: without the handler a console Ctrl event kills the
    // shim before the child is reaped, but the handoff itself still
    // works — never fail an exec over it.
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
    unsafe {
        SetConsoleCtrlHandler(Some(ctrl_swallow), 1);
    }
}

#[cfg(test)]
mod interp_env_tests {
    use super::*;
    use std::collections::BTreeMap;

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn the_chain_orders_env_over_config_over_payload() {
        let payload = map(&[
            ("RUBY_YJIT_ENABLE", "1"),
            ("RUBY_GC_HEAP_FREE_SLOTS", "500000"),
        ]);
        let config = map(&[("RUBY_YJIT_ENABLE", "0"), ("RUBY_GC_STATS", "1")]);
        let env = map(&[("RUBY_YJIT_ENABLE", "1")]);
        let out = effective_interp_env(&payload, Some(&config), &env);
        let get = |k: &str| out.iter().find(|e| e.key == k).unwrap();
        // Layer 1 wins passively with the PROCESS value, not the
        // config's or payload's.
        assert_eq!(get("RUBY_YJIT_ENABLE").value.as_deref(), Some("1"));
        assert_eq!(get("RUBY_YJIT_ENABLE").source, InterpEnvSource::Env);
        // Layer 2 beats the payload.
        assert_eq!(get("RUBY_GC_STATS").value.as_deref(), Some("1"));
        assert_eq!(get("RUBY_GC_STATS").source, InterpEnvSource::Config);
        // Layer 4 when nothing above declares the key.
        assert_eq!(
            get("RUBY_GC_HEAP_FREE_SLOTS").value.as_deref(),
            Some("500000")
        );
        assert_eq!(
            get("RUBY_GC_HEAP_FREE_SLOTS").source,
            InterpEnvSource::Payload
        );
    }

    #[test]
    fn an_undeclared_key_never_renders_and_nothing_is_synthesized() {
        let out = effective_interp_env(&BTreeMap::new(), None, &map(&[("HOME", "/x")]));
        assert!(out.is_empty());
        // A config-declared key unset in the env exports the config
        // value — never a synthesized "0".
        let out = effective_interp_env(
            &BTreeMap::new(),
            Some(&map(&[("PYTHON_JIT", "1")])),
            &BTreeMap::new(),
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].value.as_deref(), Some("1"));
        assert_eq!(out[0].source, InterpEnvSource::Config);
    }
}
