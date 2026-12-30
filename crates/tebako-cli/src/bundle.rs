//! `tebako bundle` (spec 16 §6,/83): compose an OFFLINE
//! application bundle from the canonical published artifacts — a
//! pre-seeded store tree (payloads + the whole runtime closure +
//! registry caches + a rendered config.yaml) plus the platform's CLI
//! tool set, laid out for an installer (MSI/pkg/SCCM/zip) to drop onto a
//! machine that may never see the network.
//!
//! The offline update lane (spec 50) lives here too: `bundle delta` (a
//! content-addressed, dual-signed delta between two verified bundles),
//! `bundle upgrade` (which applies a delta or a full bundle through the
//! one staged/snapshotted/swapped engine) and `bundle rollback` (which
//! restores the snapshot the last upgrade recorded).
//!
//! The hard constraints (owner 2026-09-10/12):
//! - the bundle is composed of the CANONICAL published artifacts —
//!   payloads and runtimes byte-identical with what the registries
//!   published (the store's own sha256/signature verification at stage
//!   time is the proof), merely PRE-POSITIONED. Nothing is rebuilt.
//! - configurability lives in the bundle's rendered `config.yaml`
//!   (the `--config` org overlay: the spec 04 `network:` block, runtime
//!   preferences, defaults), NEVER in rebuilt bytes.
//!
//! Layout:
//!
//! ```text
//! <out>/bin/          the platform's CLI tools (tebako, tebako-shim,
//!                     tfs, tebako-pkg — the dispatch/run machinery)
//! <out>/home/         the staged TEBAKO_HOME, verbatim store grammar
//!                     (payloads/, runtimes/, registries/, shims/,
//!                     config.yaml, journal.log, …)
//! <out>/BUNDLE.yaml   the descriptor: what was bundled, pinned, and the
//!                     commands the installer materializes onto PATH
//! ```
//!
//! The store tree is self-consistent: the rendered config.yaml pins
//! every staged runtime by its exact (engine, version, tebako-line)
//! identity, the registry caches let a cold machine resolve with zero
//! fetches (spec 05 §4's stale-serve covers day 2 with the cable out),
//! and the shim symlinks (unix) are RELATIVE so the tree relocates as
//! one piece. v1 builds for the HOST platform only — a cross-target
//! bundle rides the per-platform CI leg.
//!
//! `--also <name[@ver]>` (repeatable) stages an EXTENSION SLICE (spec 03
//! §2.8) into the same staging home through the same install path as the
//! target, and pins the target in the rendered config in spec 07 §4's
//! map form (`defaults: {<tool>: {version, slices: [name@ver, …]}}`, in
//! CLI order — the pin order is the dispatch mount order).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use tebako_resolve::{Fetcher, Transport};
use tebako_shim::config::{self, UserConfig};

use crate::error::TebakoError;
use crate::install;
use crate::profile::{
    staged_anchor_path, staged_ca_path, staged_file_path, ProfileDoc, ResolvedProfile,
    PROFILE_STAGED_PATH,
};

/// Usage/authoring failures (malformed overlay, occupied output, …).
const EX_TEBAKO_USAGE: i32 = 65;
/// Integrity failures: a digest/size mismatch, a missing or extra file,
/// a broken trust anchor (the CLI's sha256 class).
const EX_TEBAKO_INTEGRITY: i32 = 70;
/// Filesystem I/O failures on the install/upgrade paths.
const EX_TEBAKO_IO: i32 = 74;

/// The bundle descriptor's file name.
const DESCRIPTOR_FILE: &str = "BUNDLE.yaml";
/// The per-file integrity manifest's file name (YAML, schema 1).
const MANIFEST_FILE: &str = "BUNDLE.files.yaml";
/// The integrity manifest's schema version.
const MANIFEST_SCHEMA_VERSION: u32 = 1;

/// The four CLI tools a bundle carries (the platform's set, exe suffix
/// per the host).
pub(crate) const TOOLS: [&str; 4] = ["tebako", "tebako-shim", "tfs", "tebako-pkg"];

/// The optional packed form of the bundle directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    TarGz,
    Zip,
}

impl ArchiveFormat {
    pub fn parse(s: &str) -> Result<Self, TebakoError> {
        match s {
            "tar.gz" | "tgz" => Ok(Self::TarGz),
            "zip" => Ok(Self::Zip),
            other => Err(TebakoError::new(
                format!("unknown --archive format \"{other}\" — expected `tar.gz` or `zip`"),
                EX_TEBAKO_USAGE,
            )),
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::TarGz => "tar.gz",
            Self::Zip => "zip",
        }
    }
}

/// What a bundle run produced (the installer-facing report).
#[derive(Debug)]
pub struct BundleOutcome {
    /// The bundle directory.
    pub dir: PathBuf,
    /// The packed archive, when `--archive` was given.
    pub archive: Option<PathBuf>,
    /// The primary payload (name, version).
    pub payload: (String, String),
    /// The staged extension slices as (name, version), in `--also`
    /// order.
    pub slices: Vec<(String, String)>,
    /// Every staged runtime as (engine, language version, tebako line).
    pub runtimes: Vec<(String, String, String)>,
    /// The commands the bundle's shims materialize onto PATH.
    pub commands: Vec<String>,
    /// The applied configuration profile's (id, sha256), when `--profile`
    /// was given (spec 48 §1, tebako#1392).
    pub profile: Option<(String, String)>,
}

/// The inputs of one bundle run (grouped — the parameter list outgrew
/// the clippy budget at the env injection).
#[derive(Debug)]
pub struct BundleRequest<'a> {
    /// The operator's own TEBAKO_HOME (its registry registrations and
    /// runtime preferences seed the staging home).
    pub builder_home: &'a Path,
    /// The directory holding the platform's CLI binaries (the current
    /// exe's directory in production).
    pub tools_dir: &'a Path,
    /// The bundle target: `<ref | name[@ver]>`.
    pub target: &'a str,
    /// Extension slices to stage beside the target and pin on it
    /// (`--also`, repeatable, `<name[@ver]>` each; spec 16 §6, spec 07
    /// §4). Empty when no `--also` was given.
    pub also: &'a [String],
    /// The output directory (created; must not exist).
    pub output: &'a Path,
    /// The `--config` org overlay (a config.yaml fragment).
    pub overlay: Option<&'a Path>,
    /// The declarative configuration profile (`--profile`, spec 48 §1,
    /// tebako#1392): validated, staged under `home/profile/`, and its
    /// defaults rendered into the bundle's `config.yaml`.
    pub profile: Option<&'a Path>,
    /// A local evidence directory staged under `home/evidence/` (spec 48
    /// §2, tebako#1393): the attestation inputs (SBOM, VEX/advisory
    /// snapshot, provenance, reproducibility verdict, license list)
    /// ride the bundle's integrity manifest.
    pub evidence: Option<&'a Path>,
    /// The optional packed form.
    pub archive: Option<ArchiveFormat>,
    /// The effective environment for the staging resolution
    /// (TEBAKO_RUNTIME_MIRROR and friends) — injected so tests never
    /// touch the process environment.
    pub env: &'a BTreeMap<String, String>,
}

/// `tebako bundle <ref | name[@ver]> --output <dir> [--also <name[@ver]>]...
/// [--config org.yaml] [--archive tar.gz|zip]`.
pub fn bundle_with<T: Transport + Sync>(
    req: &BundleRequest,
    fetcher: &Fetcher<T>,
) -> Result<BundleOutcome, TebakoError> {
    let output = req.output;
    if output.exists() {
        return Err(TebakoError::new(
            format!(
                "bundle output {} already exists — choose an empty path (a bundle never overwrites)",
                output.display()
            ),
            EX_TEBAKO_USAGE,
        ));
    }
    let parent = output.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(|e| {
        TebakoError::new(
            format!("cannot create {}: {e}", parent.display()),
            EX_TEBAKO_USAGE,
        )
    })?;
    let tmp = parent.join(format!(".bundle-staging-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| {
        TebakoError::new(
            format!("cannot create the staging dir {}: {e}", tmp.display()),
            EX_TEBAKO_USAGE,
        )
    })?;
    let result = stage(req, &tmp, fetcher);
    match result {
        Ok(mut outcome) => {
            if let Err(e) = std::fs::rename(&tmp, output) {
                let _ = std::fs::remove_dir_all(&tmp);
                return Err(TebakoError::new(
                    format!(
                        "cannot move the staged bundle into {}: {e}",
                        output.display()
                    ),
                    EX_TEBAKO_USAGE,
                ));
            }
            outcome.dir = output.to_path_buf();
            outcome.archive = match req.archive {
                Some(fmt) => {
                    let base = format!("{}-{}", outcome.payload.0, outcome.payload.1);
                    Some(pack(output, fmt, &base)?)
                }
                None => None,
            };
            Ok(outcome)
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&tmp);
            Err(e)
        }
    }
}

/// The production entry (real transport, real network).
pub fn bundle(req: &BundleRequest) -> Result<BundleOutcome, TebakoError> {
    bundle_with(req, &Fetcher::new())
}

/// The staging pipeline: tools → config → registries → install (the
/// payload closure + the spawned runtimes, spec 30/32) → the primary
/// runtime warm → pin-from-reality → relocatable shims → the descriptor.
/// Everything happens inside `tmp` (renamed to the output by the caller
/// on success — a failed bundle never leaves a half-tree behind).
fn stage<T: Transport + Sync>(
    req: &BundleRequest,
    tmp: &Path,
    fetcher: &Fetcher<T>,
) -> Result<BundleOutcome, TebakoError> {
    let bin = tmp.join("bin");
    let home = tmp.join("home");
    std::fs::create_dir_all(&bin)
        .and_then(|_| std::fs::create_dir_all(&home))
        .map_err(|e| {
            TebakoError::new(
                format!("cannot lay out the bundle tree: {e}"),
                EX_TEBAKO_USAGE,
            )
        })?;

    stage_tools(req.tools_dir, &bin)?;
    // Stamp the staging store's layout version deterministically (the
    // process-memoized `check_once` would skip a reused staging path).
    tebako_resolve::store::ensure_layout(&home).map_err(|e| {
        TebakoError::new(
            format!("cannot stamp the bundle store layout: {e}"),
            EX_TEBAKO_USAGE,
        )
    })?;
    // The configuration profile validates fail-closed BEFORE anything is
    // staged (spec 48 §1, tebako#1392): a malformed profile never leaves
    // a half-tree.
    let profile = match req.profile {
        Some(path) => Some(ResolvedProfile::load(path)?),
        None => None,
    };
    stage_config(req.builder_home, &home, req.overlay, profile.as_ref())?;

    // The builder's registries register INTO the staging home: nickname
    // resolution needs them now, and the cached registry files are the
    // bundle's offline day-1 resolution surface.
    let registries = config::load_config(&home).map_err(map_shim)?.registries;
    for reg in &registries {
        install::add_registry_with(&home, reg.reference(), fetcher)?;
    }

    let shim_binary = bin.join(shim_tool_name());
    let outcome = install::install_with_env(
        &home,
        req.target,
        None,
        Some(&shim_binary),
        fetcher,
        req.env,
    )?;

    // `--also` slices: the SAME install path as the main target, into
    // the same staging home — registry resolution, sha256/signature
    // verification, the dependency closure. An unresolvable slice is
    // install's named error, never skipped.
    let mut slices: Vec<(String, String)> = Vec::new();
    for also in req.also {
        let o = install::install_with_env(&home, also, None, Some(&shim_binary), fetcher, req.env)?;
        slices.push((o.name, o.version));
    }
    if !slices.is_empty() {
        pin_also_slices(&home, &outcome.name, &outcome.version, &slices)?;
    }
    normalize_synthesized_manifests(&home);

    let runtimes = pin_runtimes_from_reality(&home)?;
    relativize_shims(&home, tmp)?;
    // Stage the profile's payload surface (verbatim document, declared
    // files, operator CA PEMs, pinned trust anchors) into the bundle's
    // home and record its integrity manifest block.
    let profile_manifest = match &profile {
        Some(p) => Some(stage_profile_files(p, &home)?),
        None => None,
    };
    if let Some(evidence) = req.evidence {
        stage_evidence(evidence, &home)?;
    }
    let profile_identity = profile.as_ref().map(|p| (p.id.clone(), p.sha256.clone()));
    let descriptor = Descriptor {
        name: outcome.name.clone(),
        version: outcome.version.clone(),
        platform: tpkg::Platform::host().to_string(),
        tebako_version: env!("CARGO_PKG_VERSION").to_string(),
        commands: outcome.commands.clone(),
        runtimes: runtimes.clone(),
        manifest: MANIFEST_FILE.to_string(),
        profile: profile_identity.clone(),
    };
    write_descriptor(tmp, &descriptor)?;

    journal(
        &home,
        &format!(
            "event=bundle-staged name={} version={} runtimes={} commands={} slices={} profile={}",
            outcome.name,
            outcome.version,
            runtimes.len(),
            outcome.commands.len(),
            slices.len(),
            profile_identity
                .as_ref()
                .map(|(id, _)| id.as_str())
                .unwrap_or("none")
        ),
    );
    // The integrity manifest hashes the FINAL tree bytes, and the staged
    // journal's build stamps are normalized so two builds from identical
    // inputs produce byte-identical archives (reproducible packaging).
    normalize_journal(&home);
    write_integrity_manifest(tmp, profile_manifest)?;

    Ok(BundleOutcome {
        dir: tmp.to_path_buf(),
        archive: None,
        payload: (outcome.name, outcome.version),
        slices,
        runtimes,
        commands: outcome.commands,
        profile: profile_identity,
    })
}

/// Copy the platform's CLI tool set into `bin/` — every tool of the
/// dispatch/run surface, a named error when one is missing (a partial
/// tool set makes a bundle that cannot maintain itself).
fn stage_tools(tools_dir: &Path, bin: &Path) -> Result<(), TebakoError> {
    let suffix = exe_suffix();
    for tool in TOOLS {
        let src = tools_dir.join(format!("{tool}{suffix}"));
        if !src.is_file() {
            return Err(TebakoError::new(
                format!(
                    "the tool set beside the tebako exe is incomplete: {} not found — run the bundle verb from a full CLI installation (all four tools ship together)",
                    src.display()
                ),
                EX_TEBAKO_USAGE,
            ));
        }
        std::fs::copy(&src, bin.join(format!("{tool}{suffix}"))).map_err(|e| {
            TebakoError::new(
                format!("cannot stage {}: {e}", src.display()),
                EX_TEBAKO_USAGE,
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dst = bin.join(format!("{tool}{suffix}"));
            let mut perms = std::fs::metadata(&dst)
                .map_err(|e| {
                    TebakoError::new(format!("stat {}: {e}", dst.display()), EX_TEBAKO_USAGE)
                })?
                .permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&dst, perms).map_err(|e| {
                TebakoError::new(format!("chmod {}: {e}", dst.display()), EX_TEBAKO_USAGE)
            })?;
        }
    }
    Ok(())
}

/// The profile-applied config sections the renderer emits alongside the
/// builder/overlay sections (store-config schema minor 8, tebako#1392).
#[derive(Debug, Default, Clone)]
struct ConfigExtras {
    environment: BTreeMap<String, String>,
    jail: Option<tpkg::jail::HostJail>,
    profile: Option<tebako_shim::config::ProfileIdentity>,
}

fn extras_of(cfg: &UserConfig) -> ConfigExtras {
    ConfigExtras {
        environment: cfg.environment.clone(),
        jail: cfg.jail.clone(),
        profile: cfg.profile.clone(),
    }
}

/// Render the staging home's config.yaml: the builder's registry
/// registrations and runtime preferences seed it, the org overlay
/// (`--config`) overrides per section — the `network:` block (spec 04,
/// the 81 trust bridge), per-engine runtime prefs, per-tool defaults; the
/// declarative configuration profile (`--profile`, spec 48 §1) is the
/// authoritative air-gap policy layer: its environment defaults, jail
/// default, registries and runtime prefs are rendered into the bundle's
/// config alongside its `profile: {id, sha256}` identity.
/// The bundle re-pins `runtimes:` from the staged reality after the
/// warm, so the shipped config can never name a runtime the bundle does
/// not carry.
fn stage_config(
    builder_home: &Path,
    home: &Path,
    overlay: Option<&Path>,
    profile: Option<&ResolvedProfile>,
) -> Result<(), TebakoError> {
    let builder = config::load_config(builder_home).map_err(map_shim)?;
    let overlay: Option<UserConfig> = match overlay {
        Some(path) => {
            let text = std::fs::read_to_string(path).map_err(|e| {
                TebakoError::new(
                    format!("cannot read the org config overlay {}: {e}", path.display()),
                    EX_TEBAKO_USAGE,
                )
            })?;
            let parsed: UserConfig = serde_norway::from_str(&text).map_err(|e| {
                TebakoError::new(
                    format!(
                        "cannot parse the org config overlay {} ({e}) — the overlay is a config.yaml fragment (network:, runtimes:, defaults:, registries:)",
                        path.display()
                    ),
                    EX_TEBAKO_USAGE,
                )
            })?;
            Some(parsed)
        }
        None => None,
    };
    let mut registries = builder.registries.clone();
    if let Some(ov) = &overlay {
        for r in &ov.registries {
            if !registries.iter().any(|e| e.reference() == r.reference()) {
                registries.push(r.clone());
            }
        }
    }
    let mut runtimes = builder.runtimes.clone();
    let mut defaults = builder.defaults.clone();
    let mut auto_slices = builder.auto_slices;
    let mut extras = extras_of(&builder);
    let mut network = builder.network;
    if let Some(ov) = overlay.as_ref() {
        for (engine, pref) in &ov.runtimes {
            runtimes.insert(engine.clone(), pref.clone());
        }
        for (tool, pin) in &ov.defaults {
            defaults.insert(tool.clone(), pin.clone());
        }
        if ov.auto_slices.is_some() {
            auto_slices = ov.auto_slices;
        }
        if ov.network.proxy.is_some()
            || ov.network.tls_roots.is_some()
            || !ov.network.extra_ca.is_empty()
        {
            network = ov.network.clone();
        }
        for (k, v) in &ov.environment {
            extras.environment.insert(k.clone(), v.clone());
        }
        if ov.jail.is_some() {
            extras.jail = ov.jail.clone();
        }
    }
    if let Some(p) = profile {
        for r in &p.registries {
            if !registries.iter().any(|e| e.reference() == r.reference()) {
                registries.push(r.clone());
            }
        }
        for (engine, pref) in &p.runtime {
            runtimes.insert(engine.clone(), pref.clone());
        }
        // The profile is the authoritative air-gap policy layer: its
        // declared environment/jail replace the lower layers wholesale
        // (never a silent merge that could keep a builder default the
        // operator's profile did not declare).
        if !p.environment.is_empty() {
            extras.environment = p.environment.clone();
        }
        if p.jail.is_some() {
            extras.jail = p.jail.clone();
        }
        extras.profile = Some(tebako_shim::config::ProfileIdentity {
            id: p.id.clone(),
            sha256: p.sha256.clone(),
        });
    }
    write_config(
        home,
        &registries,
        &runtimes,
        &defaults,
        auto_slices,
        &network,
        &extras,
    )
}

/// Serialize a config.yaml — YAML by hand (the store grammar's rule:
/// YAML for all authored config, and the renderer escapes nothing that
/// the grammar admits — every value here is a plain scalar or path
/// string; a value that would break the plain-scalar shape is a named
/// error, never a silently quoted guess).
#[allow(clippy::too_many_arguments)]
fn write_config(
    home: &Path,
    registries: &[config::RegistryBookEntry],
    runtimes: &BTreeMap<String, config::RuntimePref>,
    defaults: &BTreeMap<String, config::DefaultPin>,
    auto_slices: Option<bool>,
    network: &config::NetworkSection,
    extras: &ConfigExtras,
) -> Result<(), TebakoError> {
    let mut out = String::new();
    if !defaults.is_empty() {
        out.push_str("defaults:\n");
        for (tool, pin) in defaults {
            match pin {
                config::DefaultPin::Version(ver) => {
                    out.push_str(&format!("  {}: {}\n", scalar(tool)?, scalar(ver)?));
                }
                config::DefaultPin::Full {
                    version,
                    slices,
                    registry: None,
                } if slices.is_empty() => {
                    // No slices or scope ride along — collapse to the bare form.
                    if let Some(ver) = version {
                        out.push_str(&format!("  {}: {}\n", scalar(tool)?, scalar(ver)?));
                    }
                }
                config::DefaultPin::Full {
                    version,
                    slices,
                    registry,
                } => {
                    // The spec 07 §4 map form (+ spec 37 §3's scope key).
                    out.push_str(&format!("  {}:\n", scalar(tool)?));
                    if let Some(ver) = version {
                        out.push_str(&format!("    version: {}\n", scalar(ver)?));
                    }
                    if let Some(reg) = registry {
                        out.push_str(&format!("    registry: {}\n", scalar(reg)?));
                    }
                    if !slices.is_empty() {
                        out.push_str("    slices:\n");
                        for s in slices {
                            out.push_str(&format!("      - {}\n", scalar(s)?));
                        }
                    }
                }
            }
        }
    }
    if let Some(auto) = auto_slices {
        out.push_str(&format!("auto_slices: {auto}\n"));
    }
    if !registries.is_empty() {
        out.push_str("registries:\n");
        for r in registries {
            if r.is_bare() {
                out.push_str(&format!("  - {}\n", scalar(r.reference())?));
            } else {
                // The book map form (spec 37 §2) — only the set keys.
                out.push_str(&format!("  - ref: {}\n", scalar(r.reference())?));
                if let Some(name) = &r.name {
                    out.push_str(&format!("    name: {}\n", scalar(name)?));
                }
                if r.default {
                    out.push_str("    default: true\n");
                }
                if r.require_signed {
                    out.push_str("    require_signed: true\n");
                }
            }
        }
    }
    if !runtimes.is_empty() {
        out.push_str("runtimes:\n");
        for (engine, pref) in runtimes {
            out.push_str(&format!("  {}:\n", scalar(engine)?));
            out.push_str(&format!("    version: {}\n", scalar(&pref.version)?));
            if !pref.tebako.is_empty() {
                out.push_str(&format!("    tebako: {}\n", scalar(&pref.tebako)?));
            }
            if let Some(source) = &pref.source {
                out.push_str(&format!("    source: {}\n", scalar(source)?));
            }
        }
    }
    if network.proxy.is_some() || network.tls_roots.is_some() || !network.extra_ca.is_empty() {
        out.push_str("network:\n");
        if let Some(proxy) = &network.proxy {
            out.push_str(&format!("  proxy: {}\n", scalar(proxy)?));
        }
        if let Some(roots) = &network.tls_roots {
            out.push_str(&format!("  tls_roots: {}\n", scalar(roots)?));
        }
        if !network.extra_ca.is_empty() {
            out.push_str("  extra_ca:\n");
            for ca in &network.extra_ca {
                out.push_str(&format!("    - {}\n", scalar(&ca.display().to_string())?));
            }
        }
    }
    if let Some(profile) = &extras.profile {
        out.push_str("profile:\n");
        out.push_str(&format!("  id: {}\n", scalar(&profile.id)?));
        out.push_str(&format!("  sha256: {}\n", scalar(&profile.sha256)?));
    }
    if !extras.environment.is_empty() {
        out.push_str("environment:\n");
        for (k, v) in &extras.environment {
            out.push_str(&format!("  {k}: {}\n", yaml_string(v)));
        }
    }
    if let Some(jail) = &extras.jail {
        let rendered = jail
            .to_yaml()
            .map_err(|e| usage_error(format!("cannot render the profile jail default: {e}")))?;
        out.push_str("jail:\n");
        for line in rendered.lines() {
            if line == "---" || line.trim().is_empty() {
                continue;
            }
            out.push_str("  ");
            out.push_str(line);
            out.push('\n');
        }
    }
    std::fs::write(config::config_path(home), out).map_err(|e| {
        TebakoError::new(
            format!("cannot write the bundle config.yaml: {e}"),
            EX_TEBAKO_USAGE,
        )
    })
}

/// Render an arbitrary single-line string as a YAML scalar: the plain
/// style when the plain scalar round-trips as a string, double-quoted
/// with escapes otherwise (environment values may carry spaces, commas
/// and punctuation the `scalar()` charset refuses).
fn yaml_string(v: &str) -> String {
    let plain_safe = !v.is_empty()
        && !v.starts_with('-')
        && v.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(
                    c,
                    '.' | '-' | '_' | '/' | ':' | '+' | '@' | '~' | '=' | '?' | ','
                )
        })
        && v.parse::<i64>().is_err()
        && v.parse::<f64>().is_err()
        && !matches!(
            v,
            "true" | "false" | "True" | "False" | "TRUE" | "FALSE" | "null" | "Null" | "NULL" | "~"
        );
    if plain_safe {
        return v.to_string();
    }
    let mut out = String::from("\"");
    for c in v.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A config/descriptor value renders as a YAML plain scalar only when
/// the plain style ROUND-TRIPS IT AS A STRING — a value the core schema
/// would re-type (int/float/bool/null: `1.0`, `3.13`, `true`) renders
/// double-quoted instead (the admitted charset never needs an escape
/// inside quotes). A value outside the charset is a named error, never
/// a guessed encoding.
fn scalar(v: &str) -> Result<std::borrow::Cow<'_, str>, TebakoError> {
    let safe = !v.is_empty()
        && v.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '.' | '-' | '_' | '/' | ':' | '+' | '@' | '~' | '=' | '?')
        })
        && !v.starts_with('-');
    if !safe {
        return Err(TebakoError::new(
            format!("config value {v:?} is not a YAML plain scalar — simplify it"),
            EX_TEBAKO_USAGE,
        ));
    }
    let mistyped = v.parse::<i64>().is_ok()
        || v.parse::<f64>().is_ok()
        || matches!(
            v,
            "true" | "false" | "True" | "False" | "TRUE" | "FALSE" | "null" | "Null" | "NULL" | "~"
        );
    Ok(if mistyped {
        format!("\"{v}\"").into()
    } else {
        v.into()
    })
}

/// Pin the `--also` slices on the MAIN target's `defaults:` entry (spec
/// 07 §4's map form): the resolved main version plus one `name@version`
/// per staged slice, in CLI order — the pin order is the dispatch mount
/// order. The pin always carries RESOLVED versions (a bare `--also`
/// name resolved to the registry default at install), never bare names;
/// it replaces any builder/overlay pin for the same tool (the bundle
/// pins what it staged) and rides the config the runtime re-pin pass
/// re-renders, so it survives to the shipped tree.
fn pin_also_slices(
    home: &Path,
    name: &str,
    version: &str,
    slices: &[(String, String)],
) -> Result<(), TebakoError> {
    let mut cfg = config::load_config(home).map_err(map_shim)?;
    // A `registry:` scope authored on the pin (spec 37 §3) survives the
    // re-pin — only version + slices are rewritten from staged reality.
    let registry = cfg
        .defaults
        .get(name)
        .and_then(|p| p.registry().map(str::to_string));
    cfg.defaults.insert(
        name.to_string(),
        config::DefaultPin::Full {
            version: Some(version.to_string()),
            slices: slices.iter().map(|(n, v)| format!("{n}@{v}")).collect(),
            registry,
        },
    );
    let extras = extras_of(&cfg);
    write_config(
        home,
        &cfg.registries,
        &cfg.runtimes,
        &cfg.defaults,
        cfg.auto_slices,
        &cfg.network,
        &extras,
    )
}

/// Re-pin the staging config's `runtimes:` from the staged reality
/// (scan the staged store, one pin per engine — the newest staged when
/// several lines coexist; the dispatch-time resolver still serves every
/// staged line cache-first, the pin is the bundle's own consistency
/// record and the day-2 download fallback). A pref for an engine the
/// bundle did not stage survives verbatim (the operator pinned it for
/// runtimes the payload resolves later).
fn pin_runtimes_from_reality(home: &Path) -> Result<Vec<(String, String, String)>, TebakoError> {
    let staged = tpkg::runtime_store::scan_all_cached(home);
    let mut cfg = config::load_config(home).map_err(map_shim)?;
    let mut pins: Vec<(String, String, String)> = Vec::new();
    let mut engines: Vec<&str> = staged.iter().map(|r| r.engine.as_str()).collect();
    engines.sort();
    engines.dedup();
    for engine in engines {
        let entries: Vec<_> = staged.iter().filter(|r| r.engine == engine).collect();
        let pick = entries
            .iter()
            .max_by(|a, b| {
                tpkg::versions::compare(&a.lang_version, &b.lang_version)
                    .then_with(|| tpkg::versions::compare(&a.tebako_version, &b.tebako_version))
            })
            .expect("engines derives from staged");
        cfg.runtimes.insert(
            engine.to_string(),
            config::RuntimePref {
                version: pick.lang_version.clone(),
                tebako: pick.tebako_version.clone(),
                source: cfg.runtimes.get(engine).and_then(|p| p.source.clone()),
            },
        );
        pins.push((
            engine.to_string(),
            pick.lang_version.clone(),
            pick.tebako_version.clone(),
        ));
    }
    let path = config::config_path(home);
    // Re-render with the SAME shape stage_config produced (pins merged
    // over the overlay), preserving registries/defaults/network.
    let extras = extras_of(&cfg);
    write_config(
        home,
        &cfg.registries,
        &cfg.runtimes,
        &cfg.defaults,
        cfg.auto_slices,
        &cfg.network,
        &extras,
    )
    .map_err(|e| {
        TebakoError::new(
            format!("cannot re-pin {}: {e}", path.display()),
            EX_TEBAKO_USAGE,
        )
    })?;
    Ok(pins)
}

/// Make the shims relocatable: install links them against the bundle's
/// staged dispatcher (an ABSOLUTE path into the build location) — unix
/// links are rewritten to the bundle-relative `../../bin/tebako-shim`;
/// windows shims are byte copies/hardlinks and self-contained already.
fn relativize_shims(home: &Path, bundle_root: &Path) -> Result<(), TebakoError> {
    let dir = home.join("shims");
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Ok(());
    };
    for entry in rd.flatten() {
        let link = entry.path();
        #[cfg(unix)]
        {
            let Ok(target) = std::fs::read_link(&link) else {
                continue;
            };
            if !target.is_absolute() {
                continue;
            }
            if !target.starts_with(bundle_root) {
                continue;
            }
            let file = link
                .file_name()
                .and_then(|f| f.to_str())
                .unwrap_or_default()
                .to_string();
            let tool = if file.ends_with(".exe") {
                "tebako-shim.exe"
            } else {
                "tebako-shim"
            };
            let rel = Path::new("..").join("..").join("bin").join(tool);
            std::fs::remove_file(&link)
                .and_then(|_| std::os::unix::fs::symlink(&rel, &link))
                .map_err(|e| {
                    TebakoError::new(
                        format!("cannot relativize the shim {}: {e}", link.display()),
                        EX_TEBAKO_USAGE,
                    )
                })?;
        }
        #[cfg(not(unix))]
        {
            let _ = (link, bundle_root);
        }
    }
    Ok(())
}

/// Stage the resolved profile's payload surface into the bundle's home:
/// the verbatim profile document (`home/profile/profile.yaml`), the
/// declared files (`home/profile/files/<path>`), the operator CA PEMs
/// (`home/trust/ca/<name>.pem`) and the pinned trust anchors
/// (`home/trust/<FINGERPRINT>.pub`). Returns the manifest block; every
/// staged byte is also hashed by the integrity manifest.
fn stage_profile_files(
    profile: &ResolvedProfile,
    home: &Path,
) -> Result<ProfileManifestEntry, TebakoError> {
    let write = |bundle_rel: &str, bytes: &[u8]| -> Result<(), TebakoError> {
        let rel = bundle_rel.strip_prefix("home/").ok_or_else(|| {
            usage_error(format!(
                "profile staged path {bundle_rel} is not under home/"
            ))
        })?;
        let path = home.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                usage_error(format!(
                    "cannot create the profile staging directory {}: {e}",
                    parent.display()
                ))
            })?;
        }
        std::fs::write(&path, bytes).map_err(|e| {
            usage_error(format!(
                "cannot stage the profile file {}: {e}",
                path.display()
            ))
        })
    };
    write(PROFILE_STAGED_PATH, &profile.raw)?;
    let mut files = Vec::new();
    for f in &profile.files {
        let staged = staged_file_path(&f.path);
        write(&staged, &f.bytes)?;
        files.push(ProfileFileEntry {
            path: f.path.clone(),
            staged,
            sha256: f.sha256.clone(),
            size: f.size,
            mode: f.mode_text.clone(),
            owner: f.owner.clone(),
        });
    }
    let mut ca = Vec::new();
    for c in &profile.cas {
        let staged = staged_ca_path(&c.name);
        write(&staged, &c.bytes)?;
        ca.push(ProfileCaEntry {
            name: c.name.clone(),
            staged,
            sha256: c.sha256.clone(),
        });
    }
    let mut anchors = Vec::new();
    for a in &profile.anchors {
        let staged = staged_anchor_path(&a.fingerprint);
        write(&staged, &a.bytes)?;
        anchors.push(ProfileAnchorEntry {
            fingerprint: a.fingerprint.clone(),
            staged,
            sha256: a.sha256.clone(),
        });
    }
    Ok(ProfileManifestEntry {
        id: profile.id.clone(),
        sha256: profile.sha256.clone(),
        path: PROFILE_STAGED_PATH.to_string(),
        files,
        ca,
        anchors,
    })
}

/// Apply the profile's declared file modes (and the read-only store
/// modes for the staged CA/anchor files) to a bundle-root tree — the
/// install-time materialization step (unix mode bits; the bundle's
/// deterministic tar pack carries 0644 for non-`bin/` files, so the
/// declared modes must be re-applied on the installed copy).
fn apply_profile_modes(home: &Path, profile: &ProfileManifestEntry) -> Result<(), TebakoError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let set = |bundle_rel: &str, mode: u32| -> Result<(), TebakoError> {
            let rel = bundle_rel.strip_prefix("home/").unwrap_or(bundle_rel);
            let path = home.join(rel);
            let mut perms = std::fs::metadata(&path)
                .map_err(|e| io_error(format!("cannot stat {}: {e}", path.display())))?
                .permissions();
            perms.set_mode(mode);
            std::fs::set_permissions(&path, perms)
                .map_err(|e| io_error(format!("cannot chmod {}: {e}", path.display())))
        };
        for f in &profile.files {
            let mode = u32::from_str_radix(&f.mode, 8).map_err(|_| {
                usage_error(format!(
                    "profile file {} carries a malformed mode \"{}\"",
                    f.staged, f.mode
                ))
            })?;
            set(&f.staged, mode)?;
        }
        for c in &profile.ca {
            set(&c.staged, 0o444)?;
        }
        for a in &profile.anchors {
            set(&a.staged, 0o444)?;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (home, profile);
    }
    Ok(())
}

/// Stage a local evidence directory under `home/evidence/` (regular
/// files only, sorted relative paths, no traversal, no symlinks) so the
/// bundle's integrity manifest pins every attestation input.
fn stage_evidence(source: &Path, home: &Path) -> Result<(), TebakoError> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<(), TebakoError> {
        let mut children: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| {
                io_error(format!(
                    "cannot read evidence directory {}: {e}",
                    dir.display()
                ))
            })?
            .flatten()
            .collect();
        children.sort_by_key(|e| e.file_name());
        for child in children {
            child
                .file_name()
                .into_string()
                .map_err(|n| usage_error(format!("evidence path {:?} is not UTF-8", n)))?;
            let path = child.path();
            let rel = path.strip_prefix(base).map_err(|_| {
                usage_error(format!("evidence path {} escapes its root", path.display()))
            })?;
            let rel_text = rel.to_string_lossy().replace('\\', "/");
            validate_rel_path("evidence path", &rel_text, EX_TEBAKO_USAGE)?;
            let meta = std::fs::symlink_metadata(&path)
                .map_err(|e| io_error(format!("cannot stat {}: {e}", path.display())))?;
            if meta.file_type().is_symlink() {
                return Err(usage_error(format!(
                    "evidence path {} is a symlink — the evidence directory carries regular files only",
                    rel_text
                )));
            }
            if meta.is_dir() {
                walk(base, &path, out)?;
            } else if meta.is_file() {
                out.push((rel_text, path));
            } else {
                return Err(usage_error(format!(
                    "evidence path {} is not a regular file or directory",
                    rel_text
                )));
            }
        }
        Ok(())
    }
    if !source.is_dir() {
        return Err(usage_error(format!(
            "bundle --evidence {} is not a directory",
            source.display()
        )));
    }
    let mut files = Vec::new();
    walk(source, source, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let dest_root = home.join("evidence");
    for (rel, path) in files {
        let dest = dest_root.join(&rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| usage_error(format!("cannot create {}: {e}", parent.display())))?;
        }
        let bytes = std::fs::read(&path)
            .map_err(|e| io_error(format!("cannot read {}: {e}", path.display())))?;
        std::fs::write(&dest, bytes)
            .map_err(|e| io_error(format!("cannot stage {}: {e}", dest.display())))?;
    }
    Ok(())
}

/// The bundle descriptor (BUNDLE.yaml): the installer's manifest of
/// what the tree carries — the payload identity, the staged runtimes,
/// and the command list whose shims land on PATH.
struct Descriptor {
    name: String,
    version: String,
    platform: String,
    tebako_version: String,
    commands: Vec<String>,
    runtimes: Vec<(String, String, String)>,
    manifest: String,
    profile: Option<(String, String)>,
}

fn write_descriptor(root: &Path, d: &Descriptor) -> Result<(), TebakoError> {
    let mut out = String::from("schema_version: 1\n");
    out.push_str(&format!("payload: {}\n", scalar(&d.name)?));
    out.push_str(&format!("version: {}\n", scalar(&d.version)?));
    out.push_str(&format!("platform: {}\n", scalar(&d.platform)?));
    out.push_str(&format!("tebako: {}\n", scalar(&d.tebako_version)?));
    out.push_str(&format!("manifest: {}\n", scalar(&d.manifest)?));
    if !d.runtimes.is_empty() {
        out.push_str("runtimes:\n");
        for (engine, lv, tv) in &d.runtimes {
            out.push_str(&format!(
                "  - {{engine: {}, version: {}, tebako: {}}}\n",
                scalar(engine)?,
                scalar(lv)?,
                scalar(tv)?
            ));
        }
    }
    if !d.commands.is_empty() {
        out.push_str("commands:\n");
        for c in &d.commands {
            out.push_str(&format!("  - {}\n", scalar(c)?));
        }
    }
    if let Some((id, sha256)) = &d.profile {
        out.push_str(&format!(
            "profile: {{id: {}, sha256: {}}}\n",
            scalar(id)?,
            scalar(sha256)?
        ));
    }
    std::fs::write(root.join("BUNDLE.yaml"), out)
        .map_err(|e| TebakoError::new(format!("cannot write BUNDLE.yaml: {e}"), EX_TEBAKO_USAGE))
}

// ---------------------------------------------------------------------
// The integrity manifest (BUNDLE.files.yaml)
// ---------------------------------------------------------------------

/// The per-file integrity manifest: every regular file and symlink under
/// the bundle root (relative path + sha256 + size, or the symlink's
/// target), excluding the manifest itself.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct IntegrityManifest {
    pub(crate) schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) profile: Option<ProfileManifestEntry>,
    pub(crate) files: Vec<IntegrityEntry>,
}

/// The integrity manifest's profile block (spec 48 §1, tebako#1392):
/// the applied configuration profile's identity plus the staged
/// profile-staged surfaces (declared files with their modes/owners, the
/// operator CA store files, the pinned trust anchors). `sha256` pins the
/// verbatim `home/profile/profile.yaml` bytes; every staged path is also
/// listed in `files`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ProfileManifestEntry {
    pub(crate) id: String,
    pub(crate) sha256: String,
    pub(crate) path: String,
    #[serde(default)]
    pub(crate) files: Vec<ProfileFileEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) ca: Vec<ProfileCaEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) anchors: Vec<ProfileAnchorEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ProfileFileEntry {
    pub(crate) path: String,
    pub(crate) staged: String,
    pub(crate) sha256: String,
    pub(crate) size: u64,
    pub(crate) mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) owner: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ProfileCaEntry {
    pub(crate) name: String,
    pub(crate) staged: String,
    pub(crate) sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct ProfileAnchorEntry {
    pub(crate) fingerprint: String,
    pub(crate) staged: String,
    pub(crate) sha256: String,
}

/// One manifest row: a file's digest + size, or a symlink's link target.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct IntegrityEntry {
    pub(crate) path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) symlink: Option<String>,
}

/// One walked tree node.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TreeKind {
    Dir,
    File { sha256: String, size: u64 },
    Symlink { target: String },
}

fn usage_error(message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, EX_TEBAKO_USAGE)
}

fn integrity_error(message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, EX_TEBAKO_INTEGRITY)
}

fn io_error(message: impl Into<String>) -> TebakoError {
    TebakoError::new(message, EX_TEBAKO_IO)
}

fn sha256_file(path: &Path) -> Result<String, TebakoError> {
    use sha2::Digest as _;
    let mut f = std::fs::File::open(path)
        .map_err(|e| io_error(format!("cannot open {}: {e}", path.display())))?;
    let mut h = sha2::Sha256::new();
    std::io::copy(&mut f, &mut h)
        .map_err(|e| io_error(format!("cannot hash {}: {e}", path.display())))?;
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Normalize the staged journal's build-time stamps so two bundles built
/// from identical inputs hash (and pack) byte-identically.
/// Normalize the wall-clock `created:` stamp of SYNTHESIZED manifest
/// mirrors (producer `tebako-cli`) so two bundles from identical inputs
/// pack byte-identically; canonical (embedded) manifests are untouched.
fn normalize_synthesized_manifests(home: &Path) {
    let Ok(payloads) = std::fs::read_dir(home.join("payloads")) else {
        return;
    };
    for payload in payloads.flatten() {
        let dir = payload.path();
        if !dir.is_dir() {
            continue;
        }
        let Ok(manifests) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in manifests.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.ends_with(".manifest.yaml") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            // The producer is a flow mapping
            // (`producer: {tool: tebako-cli, tool_version: ...}`), so match
            // the field anywhere in the document, not as a bare line.
            if !text.contains("tool: tebako-cli") {
                continue;
            }
            let mut out = String::new();
            for line in text.lines() {
                if line.trim_start().starts_with("created:") {
                    out.push_str("  created: \"1970-01-01T00:00:00Z\"\n");
                } else {
                    out.push_str(line);
                    out.push('\n');
                }
            }
            let _ = std::fs::write(&path, out);
        }
    }
}

fn normalize_journal(home: &Path) {
    let path = home.join("journal.log");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let mut out = String::new();
    for line in text.lines() {
        let mut parts = line.splitn(2, ' ');
        match (parts.next(), parts.next()) {
            (Some(ts), Some(rest)) if !ts.is_empty() && ts.chars().all(|c| c.is_ascii_digit()) => {
                out.push_str("0 ");
                out.push_str(rest);
                out.push('\n');
            }
            _ => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    let _ = std::fs::write(path, out);
}

/// Walk a tree without following symlinks, entries sorted by relative
/// path (forward-slash spelling). `skip` excludes one root-relative path
/// (the integrity manifest itself during manifest construction).
fn walk_tree(root: &Path, skip: Option<&str>) -> Result<Vec<(String, TreeKind)>, TebakoError> {
    let mut out = Vec::new();
    walk_dir(root, "", skip, &mut out)?;
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn walk_dir(
    root: &Path,
    prefix: &str,
    skip: Option<&str>,
    out: &mut Vec<(String, TreeKind)>,
) -> Result<(), TebakoError> {
    let dir = if prefix.is_empty() {
        root.to_path_buf()
    } else {
        root.join(prefix)
    };
    let mut children: Vec<_> = std::fs::read_dir(&dir)
        .map_err(|e| io_error(format!("cannot read {}: {e}", dir.display())))?
        .flatten()
        .collect();
    children.sort_by_key(|e| e.file_name());
    for child in children {
        let name = child
            .file_name()
            .into_string()
            .map_err(|n| usage_error(format!("bundle path {:?} is not UTF-8", n)))?;
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if skip == Some(rel.as_str()) {
            continue;
        }
        let path = child.path();
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|e| io_error(format!("cannot stat {}: {e}", path.display())))?;
        if meta.file_type().is_symlink() {
            let target = std::fs::read_link(&path)
                .map_err(|e| io_error(format!("cannot read link {}: {e}", path.display())))?;
            let target = target
                .into_os_string()
                .into_string()
                .map_err(|t| usage_error(format!("symlink target {:?} is not UTF-8", t)))?;
            out.push((rel, TreeKind::Symlink { target }));
        } else if meta.is_dir() {
            out.push((rel.clone(), TreeKind::Dir));
            walk_dir(root, &rel, skip, out)?;
        } else if meta.is_file() {
            let sha256 = sha256_file(&path)?;
            out.push((
                rel,
                TreeKind::File {
                    sha256,
                    size: meta.len(),
                },
            ));
        } else {
            return Err(usage_error(format!(
                "bundle path {} is not a regular file, directory, or symlink",
                path.display()
            )));
        }
    }
    Ok(())
}

/// Compute + write the integrity manifest over the FINAL tree bytes.
fn write_integrity_manifest(
    root: &Path,
    profile: Option<ProfileManifestEntry>,
) -> Result<usize, TebakoError> {
    let walked = walk_tree(root, Some(MANIFEST_FILE))?;
    let mut files = Vec::new();
    for (path, kind) in walked {
        match kind {
            TreeKind::Dir => {}
            TreeKind::File { sha256, size } => files.push(IntegrityEntry {
                path,
                sha256: Some(sha256),
                size: Some(size),
                symlink: None,
            }),
            TreeKind::Symlink { target } => files.push(IntegrityEntry {
                path,
                sha256: None,
                size: None,
                symlink: Some(target),
            }),
        }
    }
    let manifest = IntegrityManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        profile,
        files,
    };
    let text = serde_norway::to_string(&manifest)
        .map_err(|e| usage_error(format!("cannot render {MANIFEST_FILE}: {e}")))?;
    std::fs::write(root.join(MANIFEST_FILE), text).map_err(|e| {
        io_error(format!(
            "cannot write {}: {e}",
            root.join(MANIFEST_FILE).display()
        ))
    })?;
    Ok(manifest.files.len())
}

/// Reject a path that could escape the bundle root.
fn validate_rel_path(what: &str, path: &str, code: i32) -> Result<(), TebakoError> {
    let unsafe_path = path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path
            .split('/')
            .any(|c| c.is_empty() || c == "." || c == ".." || c.contains(':') || c.contains('\0'));
    if unsafe_path {
        return Err(TebakoError::new(
            format!("{what} \"{path}\" is not a safe bundle-relative path"),
            code,
        ));
    }
    Ok(())
}

/// Parse + validate an integrity manifest from its text; `label` names
/// the manifest in errors (a file path, or a delta's blob reference) and
/// `self_name` is the manifest's own root-relative path.
fn parse_integrity_manifest_text(
    text: &str,
    label: &str,
    self_name: &str,
) -> Result<IntegrityManifest, TebakoError> {
    let manifest: IntegrityManifest = serde_norway::from_str(text).map_err(|e| {
        usage_error(format!(
            "bundle integrity manifest {label} does not parse: {e}"
        ))
    })?;
    if manifest.schema_version != MANIFEST_SCHEMA_VERSION {
        return Err(usage_error(format!(
            "bundle integrity manifest {label} carries schema_version {} — this tebako reads {MANIFEST_SCHEMA_VERSION}",
            manifest.schema_version
        )));
    }
    let mut seen = BTreeSet::new();
    for entry in &manifest.files {
        validate_rel_path("integrity manifest path", &entry.path, EX_TEBAKO_USAGE)?;
        if entry.path == self_name {
            return Err(usage_error(format!(
                "integrity manifest {label} lists itself ({self_name})"
            )));
        }
        if !seen.insert(entry.path.clone()) {
            return Err(usage_error(format!(
                "integrity manifest {label} lists {} twice",
                entry.path
            )));
        }
        match (&entry.sha256, &entry.symlink) {
            (Some(sha), None) => {
                if !(sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit())) {
                    return Err(usage_error(format!(
                        "integrity manifest {label} entry {} carries no 64-hex sha256",
                        entry.path
                    )));
                }
                if entry.size.is_none() {
                    return Err(usage_error(format!(
                        "integrity manifest {label} entry {} carries no size",
                        entry.path
                    )));
                }
            }
            (None, Some(target)) => {
                if target.is_empty() {
                    return Err(usage_error(format!(
                        "integrity manifest {label} entry {} carries an empty symlink target",
                        entry.path
                    )));
                }
                if entry.size.is_some() {
                    return Err(usage_error(format!(
                        "integrity manifest {label} symlink entry {} must not carry a size",
                        entry.path
                    )));
                }
            }
            _ => {
                return Err(usage_error(format!(
                    "integrity manifest {label} entry {} must carry exactly one of sha256 or symlink",
                    entry.path
                )));
            }
        }
    }
    Ok(manifest)
}

/// Parse + validate a manifest file under `root`.
fn read_integrity_manifest(root: &Path, rel: &str) -> Result<IntegrityManifest, TebakoError> {
    let path = root.join(rel);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        integrity_error(format!(
            "bundle integrity manifest {} is unreadable: {e}",
            path.display()
        ))
    })?;
    parse_integrity_manifest_text(&text, &path.display().to_string(), rel)
}

// ---------------------------------------------------------------------
// Deterministic archive packing
// ---------------------------------------------------------------------

/// Pack the bundle directory next to itself (`<out>.tar.gz` /
/// `<out>.zip`) with deterministic entry order and normalized metadata
/// (mtime 0, uid/gid 0, files 0644 except the `bin/` tools at 0755).
fn pack(dir: &Path, fmt: ArchiveFormat, base: &str) -> Result<PathBuf, TebakoError> {
    let archive = dir.with_extension(fmt.extension());
    match fmt {
        ArchiveFormat::TarGz => {
            let walk = walk_tree(dir, None)?;
            let file = std::fs::File::create(&archive).map_err(|e| {
                TebakoError::new(
                    format!("cannot create {}: {e}", archive.display()),
                    EX_TEBAKO_USAGE,
                )
            })?;
            let enc = omnizip::archive_core::formats::gzip::GzipWriter::new(
                file,
                &omnizip::archive_core::formats::gzip::GzipOptions::default(),
            );
            let mut builder = tar::Builder::new(enc);
            // Symlinks must survive the pack (the relocatable shim links
            // ARE the bundle's dispatch surface) — follow_links off.
            builder.follow_symlinks(false);

            let mut dir_header = tar::Header::new_gnu();
            dir_header.set_entry_type(tar::EntryType::Directory);
            dir_header.set_size(0);
            dir_header.set_mode(0o755);
            dir_header.set_uid(0);
            dir_header.set_gid(0);
            dir_header.set_mtime(0);
            builder
                .append_data(&mut dir_header, Path::new(base), std::io::empty())
                .map_err(|e| pack_error(dir, &e))?;

            for (rel, kind) in &walk {
                let tar_path = PathBuf::from(format!("{base}/{rel}"));
                match kind {
                    TreeKind::Dir => {
                        let mut header = tar::Header::new_gnu();
                        header.set_entry_type(tar::EntryType::Directory);
                        header.set_size(0);
                        header.set_mode(0o755);
                        header.set_uid(0);
                        header.set_gid(0);
                        header.set_mtime(0);
                        builder
                            .append_data(&mut header, &tar_path, std::io::empty())
                            .map_err(|e| pack_error(dir, &e))?;
                    }
                    TreeKind::File { size, .. } => {
                        let source = dir.join(rel);
                        let mut header = tar::Header::new_gnu();
                        header.set_entry_type(tar::EntryType::Regular);
                        header.set_size(*size);
                        header.set_mode(if rel.starts_with("bin/") {
                            0o755
                        } else {
                            0o644
                        });
                        header.set_uid(0);
                        header.set_gid(0);
                        header.set_mtime(0);
                        let mut f =
                            std::fs::File::open(&source).map_err(|e| pack_error(dir, &e))?;
                        builder
                            .append_data(&mut header, &tar_path, &mut f)
                            .map_err(|e| pack_error(dir, &e))?;
                    }
                    TreeKind::Symlink { target } => {
                        let mut header = tar::Header::new_gnu();
                        header.set_entry_type(tar::EntryType::Symlink);
                        header.set_size(0);
                        header.set_mode(0o777);
                        header.set_uid(0);
                        header.set_gid(0);
                        header.set_mtime(0);
                        builder
                            .append_link(&mut header, &tar_path, target)
                            .map_err(|e| pack_error(dir, &e))?;
                    }
                }
            }
            builder
                .into_inner()
                .and_then(|enc| enc.finish())
                .map_err(|e| {
                    TebakoError::new(
                        format!("cannot finish {}: {e}", archive.display()),
                        EX_TEBAKO_USAGE,
                    )
                })?;
        }
        ArchiveFormat::Zip => {
            return Err(TebakoError::new(
                "the zip bundle leg is not written yet — tar.gz covers the POSIX legs today; zip lands with the windows installer templates",
                EX_TEBAKO_USAGE,
            ));
        }
    }
    Ok(archive)
}

fn pack_error(dir: &Path, e: &std::io::Error) -> TebakoError {
    TebakoError::new(
        format!("cannot pack {}: {e}", dir.display()),
        EX_TEBAKO_USAGE,
    )
}

// ---------------------------------------------------------------------
// The descriptor + identity model
// ---------------------------------------------------------------------

/// One runtime identity triple (engine, language version, tebako line).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RuntimeIdentity {
    pub(crate) engine: String,
    pub(crate) version: String,
    pub(crate) tebako: String,
}

/// The installed bundle's identity (descriptor fields).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleIdentity {
    pub payload: String,
    pub version: String,
    pub platform: String,
    pub tebako: String,
    pub runtimes: Vec<(String, String, String)>,
    pub commands: Vec<String>,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub(crate) struct DescriptorDoc {
    pub(crate) schema_version: u32,
    pub(crate) payload: String,
    pub(crate) version: String,
    pub(crate) platform: String,
    pub(crate) tebako: String,
    #[serde(default)]
    pub(crate) manifest: Option<String>,
    #[serde(default)]
    pub(crate) runtimes: Vec<RuntimeIdentity>,
    #[serde(default)]
    pub(crate) commands: Vec<String>,
    #[serde(default)]
    pub(crate) profile: Option<tebako_shim::config::ProfileIdentity>,
}

fn identity_of(doc: &DescriptorDoc) -> BundleIdentity {
    BundleIdentity {
        payload: doc.payload.clone(),
        version: doc.version.clone(),
        platform: doc.platform.clone(),
        tebako: doc.tebako.clone(),
        runtimes: doc
            .runtimes
            .iter()
            .map(|r| (r.engine.clone(), r.version.clone(), r.tebako.clone()))
            .collect(),
        commands: doc.commands.clone(),
    }
}

fn read_descriptor(root: &Path) -> Result<DescriptorDoc, TebakoError> {
    let path = root.join(DESCRIPTOR_FILE);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        usage_error(format!(
            "bundle descriptor {} is unreadable: {e}",
            path.display()
        ))
    })?;
    let doc: DescriptorDoc = serde_norway::from_str(&text).map_err(|e| {
        usage_error(format!(
            "bundle descriptor {} does not parse: {e}",
            path.display()
        ))
    })?;
    if doc.schema_version != 1 {
        return Err(usage_error(format!(
            "bundle descriptor {} carries schema_version {} — this tebako reads 1",
            path.display(),
            doc.schema_version
        )));
    }
    if doc.payload.is_empty() || doc.version.is_empty() {
        return Err(usage_error(format!(
            "bundle descriptor {} carries an empty payload name or version",
            path.display()
        )));
    }
    Ok(doc)
}

// ---------------------------------------------------------------------
// Bundle verify (offline, no fetch path at all)
// ---------------------------------------------------------------------

/// The success report of `tebako bundle verify`.
#[derive(Debug, Clone)]
pub struct VerifyReport {
    pub files: usize,
    pub payload: String,
    pub version: String,
    pub platform: String,
    pub tebako: String,
    pub runtimes: usize,
    pub commands: Vec<String>,
    pub runtime_ids: Vec<(String, String, String)>,
    /// The verified configuration profile, when the bundle carries one
    /// (spec 48 §1, tebako#1392).
    pub profile: Option<ProfileReport>,
}

/// What `bundle verify` validated about the applied configuration profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileReport {
    pub id: String,
    pub sha256: String,
    pub files: Vec<String>,
    pub ca: Vec<String>,
    pub anchors: Vec<String>,
    pub environment: Vec<String>,
    pub jail: bool,
}

impl VerifyReport {
    pub fn summary(&self) -> String {
        let profile = match &self.profile {
            Some(p) => format!(
                ", profile {} (sha256 {})",
                p.id,
                &p.sha256[..p.sha256.len().min(12)]
            ),
            None => String::new(),
        };
        format!(
            "tebako bundle verify: OK — {} files, payload {} {}, runtimes {}{profile}",
            self.files, self.payload, self.version, self.runtimes
        )
    }

    /// The profile-report lines (`--profile-report`): what the profile
    /// applied — env defaults, jail policy, staged files, CAs, anchors.
    pub fn profile_lines(&self) -> Vec<String> {
        let Some(p) = &self.profile else {
            return vec!["profile: none applied".to_string()];
        };
        let mut out = vec![
            format!("profile: {} (sha256 {})", p.id, p.sha256),
            format!(
                "  environment: {} default(s) [{}]",
                p.environment.len(),
                p.environment.join(", ")
            ),
            format!(
                "  jail default: {}",
                if p.jail { "declared" } else { "absent" }
            ),
            format!("  files: {} [{}]", p.files.len(), p.files.join(", ")),
            format!("  ca: {} [{}]", p.ca.len(), p.ca.join(", ")),
            format!("  anchors: {} [{}]", p.anchors.len(), p.anchors.join(", ")),
        ];
        if out.len() == 1 {
            out.push("  (empty profile)".to_string());
        }
        out
    }

    /// The `bundle_verify_schema: 1` JSON document (`verify --json`).
    pub fn to_json(&self) -> tebako_json::Value {
        use tebako_json::Value;
        let s = |v: &str| Value::String(v.to_string());
        let profile = match &self.profile {
            Some(p) => Value::Object(vec![
                ("id".into(), s(&p.id)),
                ("sha256".into(), s(&p.sha256)),
                (
                    "environment".into(),
                    Value::Array(p.environment.iter().map(|e| s(e)).collect()),
                ),
                ("jail".into(), Value::Bool(p.jail)),
                (
                    "files".into(),
                    Value::Array(p.files.iter().map(|f| s(f)).collect()),
                ),
                (
                    "ca".into(),
                    Value::Array(p.ca.iter().map(|c| s(c)).collect()),
                ),
                (
                    "anchors".into(),
                    Value::Array(p.anchors.iter().map(|a| s(a)).collect()),
                ),
            ]),
            None => Value::Null,
        };
        Value::Object(vec![
            ("bundle_verify_schema".into(), Value::Number("1".into())),
            ("ok".into(), Value::Bool(true)),
            ("files".into(), Value::Number(self.files.to_string())),
            ("payload".into(), s(&self.payload)),
            ("version".into(), s(&self.version)),
            ("platform".into(), s(&self.platform)),
            ("tebako".into(), s(&self.tebako)),
            ("runtimes".into(), Value::Number(self.runtimes.to_string())),
            (
                "commands".into(),
                Value::Array(self.commands.iter().map(|c| s(c)).collect()),
            ),
            ("profile".into(), profile),
        ])
    }
}

/// A verified bundle tree: the parsed descriptor, manifest, and report.
pub(crate) struct Verified {
    pub(crate) descriptor: DescriptorDoc,
    pub(crate) manifest: IntegrityManifest,
    pub(crate) report: VerifyReport,
}

/// A bundle source materialized in a directory: the directory itself, or
/// an archive extracted to a temp dir that lives as long as this guard.
pub(crate) struct StagedSource {
    pub(crate) root: PathBuf,
    _temp: Option<tempfile::TempDir>,
}

fn sidecar_hex(text: &str) -> Option<&str> {
    let first = text.lines().next()?.trim();
    let hex = first.split_whitespace().next()?;
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hex)
}

fn sorted_entries(dir: &Path) -> Result<Vec<(String, PathBuf)>, TebakoError> {
    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    let rd = std::fs::read_dir(dir).map_err(|e| {
        integrity_error(format!(
            "cannot read bundle directory {}: {e}",
            dir.display()
        ))
    })?;
    for child in rd.flatten() {
        let name = child
            .file_name()
            .into_string()
            .map_err(|n| usage_error(format!("bundle path {:?} is not UTF-8", n)))?;
        entries.push((name, child.path()));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(entries)
}

fn sorted_dirs(dir: &Path) -> Result<Vec<(String, PathBuf)>, TebakoError> {
    let mut out = Vec::new();
    for (name, path) in sorted_entries(dir)? {
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|e| io_error(format!("cannot stat {}: {e}", path.display())))?;
        if meta.is_dir() && !meta.file_type().is_symlink() {
            out.push((name, path));
        }
    }
    Ok(out)
}

fn archive_entry_rel_path(raw: &Path) -> Result<PathBuf, TebakoError> {
    let mut rel = PathBuf::new();
    for comp in raw.components() {
        match comp {
            std::path::Component::Normal(part) => {
                if part.to_str().is_none() || part.to_string_lossy().contains('\\') {
                    return Err(usage_error(format!(
                        "bundle archive entry {} is not a safe relative path",
                        raw.display()
                    )));
                }
                rel.push(part);
            }
            std::path::Component::CurDir => {}
            _ => {
                return Err(usage_error(format!(
                    "bundle archive entry {} is not a safe relative path (absolute, parent, or prefixed)",
                    raw.display()
                )));
            }
        }
    }
    if rel.as_os_str().is_empty() {
        return Err(usage_error("bundle archive carries an empty entry path"));
    }
    Ok(rel)
}

fn validate_symlink_target(rel: &Path, target: &str) -> Result<(), TebakoError> {
    if target.is_empty() || target.starts_with('/') || target.contains('\\') {
        return Err(usage_error(format!(
            "bundle archive symlink {} has an unsafe target {target:?}",
            rel.display()
        )));
    }
    let mut stack: Vec<String> = Vec::new();
    if let Some(parent) = rel.parent() {
        for comp in parent.components() {
            if let std::path::Component::Normal(part) = comp {
                stack.push(part.to_string_lossy().into_owned());
            }
        }
    }
    for comp in Path::new(target).components() {
        match comp {
            std::path::Component::Normal(part) => {
                stack.push(part.to_string_lossy().into_owned());
            }
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if stack.pop().is_none() {
                    return Err(usage_error(format!(
                        "bundle archive symlink {} escapes the extraction root (target {target:?})",
                        rel.display()
                    )));
                }
            }
            _ => {
                return Err(usage_error(format!(
                    "bundle archive symlink {} has an absolute target {target:?}",
                    rel.display()
                )));
            }
        }
    }
    Ok(())
}

/// Ensure no existing ancestor of `dest.join(rel)` is a symlink or a
/// non-directory (the archive must never write through a link).
fn ensure_safe_parent(dest: &Path, rel: &Path) -> Result<(), TebakoError> {
    let mut accum = dest.to_path_buf();
    let total = rel.components().count();
    for (idx, comp) in rel.components().enumerate() {
        if idx + 1 == total {
            break;
        }
        accum.push(comp);
        match std::fs::symlink_metadata(&accum) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(usage_error(format!(
                        "bundle archive entry {} would traverse a symlink ({})",
                        rel.display(),
                        accum.display()
                    )));
                }
                if !meta.is_dir() {
                    return Err(usage_error(format!(
                        "bundle archive entry {} traverses a non-directory ({})",
                        rel.display(),
                        accum.display()
                    )));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(io_error(format!("cannot stat {}: {e}", accum.display()))),
        }
    }
    Ok(())
}

/// Extract a bundle tar.gz into `dest`, rejecting path traversals,
/// absolute entries, symlink escapes, and non-file/dir/symlink entries.
fn extract_archive_safely(archive: &Path, dest: &Path) -> Result<(), TebakoError> {
    let file = std::fs::File::open(archive).map_err(|e| {
        usage_error(format!(
            "cannot open bundle archive {}: {e}",
            archive.display()
        ))
    })?;
    let gz = omnizip::archive_core::formats::gzip::gzip_reader(file);
    let mut tar = tar::Archive::new(gz);
    let entries = tar.entries().map_err(|e| {
        usage_error(format!(
            "cannot read bundle archive {}: {e}",
            archive.display()
        ))
    })?;
    let mut count = 0usize;
    for entry in entries {
        let mut entry = entry.map_err(|e| {
            usage_error(format!(
                "cannot read bundle archive {}: {e}",
                archive.display()
            ))
        })?;
        count += 1;
        if count > 1_000_000 {
            return Err(usage_error(format!(
                "bundle archive {} carries an unreasonable entry count",
                archive.display()
            )));
        }
        let raw = entry.path().map_err(|e| {
            usage_error(format!(
                "bundle archive {} carries an unreadable entry path: {e}",
                archive.display()
            ))
        })?;
        let rel = archive_entry_rel_path(&raw)?;
        let out = dest.join(&rel);
        ensure_safe_parent(dest, &rel)?;
        match entry.header().entry_type() {
            tar::EntryType::Directory => {
                if let Ok(meta) = std::fs::symlink_metadata(&out) {
                    if meta.file_type().is_symlink() || !meta.is_dir() {
                        return Err(usage_error(format!(
                            "bundle archive entry {} conflicts with an existing non-directory",
                            rel.display()
                        )));
                    }
                }
                std::fs::create_dir_all(&out)
                    .map_err(|e| io_error(format!("cannot create {}: {e}", out.display())))?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o755));
                }
            }
            tar::EntryType::Regular => {
                if let Ok(meta) = std::fs::symlink_metadata(&out) {
                    if meta.file_type().is_symlink() || !meta.is_file() {
                        return Err(usage_error(format!(
                            "bundle archive entry {} conflicts with an existing non-file",
                            rel.display()
                        )));
                    }
                }
                if let Some(parent) = out.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        io_error(format!("cannot create {}: {e}", parent.display()))
                    })?;
                }
                #[cfg(unix)]
                let mode = entry.header().mode().unwrap_or(0o644);
                let mut f = std::fs::File::create(&out)
                    .map_err(|e| io_error(format!("cannot create {}: {e}", out.display())))?;
                std::io::copy(&mut entry, &mut f)
                    .map_err(|e| io_error(format!("cannot extract {}: {e}", out.display())))?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = if mode & 0o111 != 0 { 0o755 } else { 0o644 };
                    let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode));
                }
            }
            tar::EntryType::Symlink => {
                if std::fs::symlink_metadata(&out).is_ok() {
                    return Err(usage_error(format!(
                        "bundle archive entry {} conflicts with an existing entry",
                        rel.display()
                    )));
                }
                let link = entry.link_name().map_err(|e| {
                    usage_error(format!(
                        "bundle archive symlink {} has an unreadable target: {e}",
                        rel.display()
                    ))
                })?;
                let Some(link) = link else {
                    return Err(usage_error(format!(
                        "bundle archive symlink {} carries no target",
                        rel.display()
                    )));
                };
                let target = link.to_str().ok_or_else(|| {
                    usage_error(format!(
                        "bundle archive symlink {} target is not UTF-8",
                        rel.display()
                    ))
                })?;
                validate_symlink_target(&rel, target)?;
                if let Some(parent) = out.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        io_error(format!("cannot create {}: {e}", parent.display()))
                    })?;
                }
                #[cfg(unix)]
                {
                    std::os::unix::fs::symlink(target, &out).map_err(|e| {
                        io_error(format!("cannot create symlink {}: {e}", out.display()))
                    })?;
                }
                #[cfg(not(unix))]
                {
                    let _ = target;
                    return Err(usage_error(format!(
                        "bundle archive symlink {} cannot be extracted on this platform",
                        rel.display()
                    )));
                }
            }
            other => {
                return Err(usage_error(format!(
                    "bundle archive entry {} has unsupported type {other:?} — bundles carry regular files, directories, and symlinks only",
                    rel.display()
                )));
            }
        }
    }
    Ok(())
}

/// Locate the bundle root inside an extraction directory: either the dir
/// itself or its single top-level directory.
fn locate_extracted_root(temp: &Path, marker: &str, what: &str) -> Result<PathBuf, TebakoError> {
    if temp.join(marker).is_file() {
        return Ok(temp.to_path_buf());
    }
    let mut dirs = Vec::new();
    let mut others = 0usize;
    for (name, path) in sorted_entries(temp)? {
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|e| io_error(format!("cannot stat {}: {e}", path.display())))?;
        if meta.is_dir() && !meta.file_type().is_symlink() {
            dirs.push((name, path));
        } else {
            others += 1;
        }
    }
    if dirs.len() == 1 && others == 0 && dirs[0].1.join(marker).is_file() {
        return Ok(dirs[0].1.clone());
    }
    Err(usage_error(format!(
        "{what} archive does not hold a single {what} directory ({marker} not found)"
    )))
}

/// Materialize a bundle source (directory or `.tar.gz` archive), located
/// by its `BUNDLE.yaml` descriptor.
pub(crate) fn stage_source(source: &Path) -> Result<StagedSource, TebakoError> {
    stage_source_marked(source, DESCRIPTOR_FILE, "bundle")
}

/// Materialize a directory-or-archive source whose root carries `marker`
/// (`BUNDLE.yaml` for a bundle, `DELTA.yaml` for a delta).
pub(crate) fn stage_source_marked(
    source: &Path,
    marker: &str,
    what: &str,
) -> Result<StagedSource, TebakoError> {
    let meta = std::fs::symlink_metadata(source).map_err(|e| {
        usage_error(format!(
            "{what} source {} is not accessible: {e}",
            source.display()
        ))
    })?;
    if meta.is_dir() && !meta.file_type().is_symlink() {
        return Ok(StagedSource {
            root: source.to_path_buf(),
            _temp: None,
        });
    }
    if !meta.is_file() {
        return Err(usage_error(format!(
            "{what} source {} is neither a {what} directory nor a .tar.gz archive",
            source.display()
        )));
    }
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let archive_ok = name.ends_with(".tar.gz") || name.ends_with(".tgz");
    if !archive_ok {
        return Err(usage_error(format!(
            "unsupported {what} archive {} — expected a {what} directory or a .tar.gz archive",
            source.display()
        )));
    }
    let temp = tempfile::Builder::new()
        .prefix("tebako-bundle-")
        .tempdir()
        .map_err(|e| io_error(format!("cannot create a temp dir for the {what}: {e}")))?;
    extract_archive_safely(source, temp.path())?;
    let root = locate_extracted_root(temp.path(), marker, what)?;
    Ok(StagedSource {
        root,
        _temp: Some(temp),
    })
}

fn has_artifact_ext(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".tfs", ".dwarfs", ".dll", ".msi", ".pkg"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn verify_sidecar_anchor(artifact: &Path, sidecar: &Path, label: &str) -> Result<(), TebakoError> {
    let text = std::fs::read_to_string(sidecar).map_err(|e| {
        integrity_error(format!(
            "bundle trust anchor missing for {label}: {} is unreadable ({e}) — the bundle is incomplete",
            sidecar.display()
        ))
    })?;
    let expected = sidecar_hex(&text)
        .ok_or_else(|| {
            integrity_error(format!(
                "bundle trust anchor {} for {label} is not a sha256 sidecar",
                sidecar.display()
            ))
        })?
        .to_string();
    let actual = sha256_file(artifact)?;
    if !actual.eq_ignore_ascii_case(&expected) {
        return Err(integrity_error(format!(
            "bundle trust anchor mismatch for {label}: {} is pinned to {expected}, actual {actual}",
            artifact.display()
        )));
    }
    Ok(())
}

/// Verify the staged store's own trust anchors: every payload image
/// against its `<image>.sha256` sidecar and every runtime artifact (exe,
/// env image, and any `.dll`/`.msi`/`.pkg` facet present) against the
/// `.sha256` marker beside it. Returns the number of runtime entries.
fn verify_trust_anchors(root: &Path) -> Result<usize, TebakoError> {
    let home = root.join("home");
    let payloads = home.join("payloads");
    if payloads.is_dir() {
        for (name, dir) in sorted_dirs(&payloads)? {
            for (file_name, path) in sorted_entries(&dir)? {
                if !file_name.ends_with(".tfs") {
                    continue;
                }
                let meta = std::fs::symlink_metadata(&path)
                    .map_err(|e| io_error(format!("cannot stat {}: {e}", path.display())))?;
                if !meta.is_file() || meta.file_type().is_symlink() {
                    continue;
                }
                let sidecar = dir.join(format!("{file_name}.sha256"));
                verify_sidecar_anchor(&path, &sidecar, &format!("payload {name} ({file_name})"))?;
            }
        }
    }
    let mut runtimes = 0usize;
    let runtimes_dir = home.join("runtimes");
    if runtimes_dir.is_dir() {
        for (entry, dir) in sorted_dirs(&runtimes_dir)? {
            runtimes += 1;
            let mut exe_found = false;
            for (file_name, path) in sorted_entries(&dir)? {
                let meta = std::fs::symlink_metadata(&path)
                    .map_err(|e| io_error(format!("cannot stat {}: {e}", path.display())))?;
                if !meta.is_file() || meta.file_type().is_symlink() {
                    continue;
                }
                if has_artifact_ext(&file_name) {
                    let sidecar = dir.join(format!("{file_name}.sha256"));
                    verify_sidecar_anchor(
                        &path,
                        &sidecar,
                        &format!("runtime {entry} artifact ({file_name})"),
                    )?;
                } else if file_name.starts_with("tebako-runtime-")
                    && !file_name.ends_with(".json")
                    && !file_name.ends_with(".asc")
                    && !file_name.ends_with(".origin")
                    && !file_name.ends_with(".sha256")
                    && !file_name.ends_with(".lock")
                {
                    exe_found = true;
                    let marker = dir.join("sha256");
                    let sidecar = if marker.is_file() {
                        marker
                    } else {
                        dir.join(format!("{file_name}.sha256"))
                    };
                    verify_sidecar_anchor(
                        &path,
                        &sidecar,
                        &format!("runtime {entry} executable ({file_name})"),
                    )?;
                }
            }
            if !exe_found {
                return Err(integrity_error(format!(
                    "bundle runtime {entry} carries no runtime executable — the staged runtime entry is incomplete"
                )));
            }
        }
    }
    Ok(runtimes)
}

/// Verify the bundle's applied configuration profile (spec 48 §1,
/// tebako#1392): the manifest's `profile:` block must agree with the
/// staged `home/profile/profile.yaml` bytes (sha256), its parsed id, the
/// staged file/CA/anchor bytes, the descriptor's profile identity, and
/// the `config.yaml` the profile defaults were rendered into. Any
/// disagreement is a named integrity error (70).
fn verify_profile_block(
    root: &Path,
    manifest: &IntegrityManifest,
    descriptor: &DescriptorDoc,
) -> Result<Option<ProfileReport>, TebakoError> {
    let cfg = config::load_config(&root.join("home")).map_err(|e| {
        integrity_error(format!(
            "bundle integrity: cannot parse the staged config.yaml: {}",
            e.message
        ))
    })?;
    let Some(p) = &manifest.profile else {
        if cfg.profile.is_some() {
            return Err(integrity_error(
                "bundle integrity: staged config.yaml records a profile identity but BUNDLE.files.yaml carries no `profile:` block",
            ));
        }
        if descriptor.profile.is_some() {
            return Err(integrity_error(
                "bundle integrity: BUNDLE.yaml records a profile identity but BUNDLE.files.yaml carries no `profile:` block",
            ));
        }
        return Ok(None);
    };
    validate_rel_path("profile manifest path", &p.path, EX_TEBAKO_USAGE)?;
    if p.path != PROFILE_STAGED_PATH {
        return Err(integrity_error(format!(
            "bundle profile: staged profile path {} is not {PROFILE_STAGED_PATH}",
            p.path
        )));
    }
    if !(p.sha256.len() == 64 && p.sha256.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err(integrity_error(format!(
            "bundle profile: sha256 \"{}\" is not 64 hex characters",
            p.sha256
        )));
    }
    let staged_path = root.join(&p.path);
    let raw = std::fs::read(&staged_path).map_err(|e| {
        integrity_error(format!(
            "bundle profile: cannot read the staged profile {}: {e}",
            staged_path.display()
        ))
    })?;
    let actual = tebako_resolve::sha256_hex(&raw);
    if !actual.eq_ignore_ascii_case(&p.sha256) {
        return Err(integrity_error(format!(
            "bundle profile: sha256 mismatch for {} — manifest {}, actual {actual} (the staged profile was tampered with)",
            p.path, p.sha256
        )));
    }
    let doc: ProfileDoc = crate::profile::parse_profile_document(&raw, Path::new(&p.path))
        .map_err(|e| integrity_error(format!("bundle profile: {}", e.message)))?;
    if doc.id != p.id {
        return Err(integrity_error(format!(
            "bundle profile: manifest id \"{}\" disagrees with the staged profile's id \"{}\"",
            p.id, doc.id
        )));
    }
    // The staged profile surfaces: each declared file/CA/anchor must
    // exist at its canonical staged path with the recorded digest.
    let check = |staged: &str, want_sha: &str, what: &str| -> Result<(), TebakoError> {
        validate_rel_path(what, staged, EX_TEBAKO_USAGE)?;
        let path = root.join(staged);
        let bytes = std::fs::read(&path).map_err(|e| {
            integrity_error(format!("bundle profile: missing {what} {staged}: {e}"))
        })?;
        let actual = tebako_resolve::sha256_hex(&bytes);
        if !actual.eq_ignore_ascii_case(want_sha) {
            return Err(integrity_error(format!(
                "bundle profile: sha256 mismatch for {what} {staged} — manifest {want_sha}, actual {actual}"
            )));
        }
        Ok(())
    };
    for f in &p.files {
        let expected = staged_file_path(&f.path);
        if f.staged != expected {
            return Err(integrity_error(format!(
                "bundle profile: file {} is staged at {} — expected {expected}",
                f.path, f.staged
            )));
        }
        check(&f.staged, &f.sha256, "profile file")?;
        let meta = std::fs::metadata(root.join(&f.staged)).map_err(|e| {
            integrity_error(format!("bundle profile: cannot stat {}: {e}", f.staged))
        })?;
        if meta.len() != f.size {
            return Err(integrity_error(format!(
                "bundle profile: size mismatch for profile file {} — manifest {}, actual {}",
                f.staged,
                f.size,
                meta.len()
            )));
        }
        let in_doc = doc.files.iter().any(|d| d.path == f.path);
        if !in_doc {
            return Err(integrity_error(format!(
                "bundle profile: manifest lists file \"{}\" the staged profile does not declare",
                f.path
            )));
        }
    }
    for d in &doc.files {
        if !p.files.iter().any(|f| f.path == d.path) {
            return Err(integrity_error(format!(
                "bundle profile: staged profile declares file \"{}\" the manifest does not list",
                d.path
            )));
        }
    }
    for c in &p.ca {
        let expected = staged_ca_path(&c.name);
        if c.staged != expected {
            return Err(integrity_error(format!(
                "bundle profile: CA {} is staged at {} — expected {expected}",
                c.name, c.staged
            )));
        }
        check(&c.staged, &c.sha256, "profile CA")?;
    }
    for a in &p.anchors {
        let expected = staged_anchor_path(&a.fingerprint);
        if a.staged != expected {
            return Err(integrity_error(format!(
                "bundle profile: anchor {} is staged at {} — expected {expected}",
                a.fingerprint, a.staged
            )));
        }
        check(&a.staged, &a.sha256, "profile anchor")?;
    }
    // The profile identity must be rendered into config.yaml and, when
    // the descriptor carries one, into BUNDLE.yaml — one identity, every
    // surface.
    let cfg_profile = cfg.profile.as_ref().ok_or_else(|| {
        integrity_error(format!(
            "bundle profile: staged config.yaml carries no profile identity — the profile {} was not applied",
            p.id
        ))
    })?;
    if cfg_profile.id != p.id || !cfg_profile.sha256.eq_ignore_ascii_case(&p.sha256) {
        return Err(integrity_error(format!(
            "bundle profile: staged config.yaml records profile {} ({}), but the manifest pins {} ({})",
            cfg_profile.id, cfg_profile.sha256, p.id, p.sha256
        )));
    }
    if let Some(dp) = &descriptor.profile {
        if dp.id != p.id || !dp.sha256.eq_ignore_ascii_case(&p.sha256) {
            return Err(integrity_error(format!(
                "bundle profile: BUNDLE.yaml records profile {} ({}), but the manifest pins {} ({})",
                dp.id, dp.sha256, p.id, p.sha256
            )));
        }
    }
    if cfg.environment != doc.environment {
        return Err(integrity_error(
            "bundle profile: staged config.yaml environment: defaults disagree with the staged profile's environment: block",
        ));
    }
    if cfg.jail != doc.jail {
        return Err(integrity_error(
            "bundle profile: staged config.yaml jail: default disagrees with the staged profile's jail: block",
        ));
    }
    Ok(Some(ProfileReport {
        id: p.id.clone(),
        sha256: p.sha256.clone(),
        files: p.files.iter().map(|f| f.path.clone()).collect(),
        ca: p.ca.iter().map(|c| c.name.clone()).collect(),
        anchors: p.anchors.iter().map(|a| a.fingerprint.clone()).collect(),
        environment: doc.environment.keys().cloned().collect(),
        jail: doc.jail.is_some(),
    }))
}

/// Verify an already-materialized bundle tree.
pub(crate) fn verify_root(root: &Path) -> Result<Verified, TebakoError> {
    let descriptor = read_descriptor(root)?;
    let manifest_rel = descriptor.manifest.clone().ok_or_else(|| {
        usage_error(format!(
            "bundle descriptor {} carries no `manifest:` pointer — the integrity manifest is required; rebuild the bundle",
            root.join(DESCRIPTOR_FILE).display()
        ))
    })?;
    validate_rel_path("bundle manifest pointer", &manifest_rel, EX_TEBAKO_USAGE)?;
    let manifest = read_integrity_manifest(root, &manifest_rel)?;

    let walked = walk_tree(root, Some(&manifest_rel))?;
    let mut disk: BTreeMap<String, TreeKind> = BTreeMap::new();
    for (path, kind) in walked {
        if !matches!(kind, TreeKind::Dir) {
            disk.insert(path, kind);
        }
    }
    let manifest_paths: BTreeSet<&str> = manifest.files.iter().map(|e| e.path.as_str()).collect();
    for entry in &manifest.files {
        let Some(actual) = disk.get(&entry.path) else {
            return Err(integrity_error(format!(
                "bundle integrity: missing file {} — listed in {manifest_rel}, absent from the bundle",
                entry.path
            )));
        };
        match (&entry.sha256, &entry.symlink) {
            (Some(expected_sha), None) => match actual {
                TreeKind::File { sha256, size } => {
                    let expected_size = entry.size.unwrap_or(0);
                    if *size != expected_size {
                        return Err(integrity_error(format!(
                            "bundle integrity: size mismatch for {} — manifest {expected_size}, actual {size}",
                            entry.path
                        )));
                    }
                    if !sha256.eq_ignore_ascii_case(expected_sha) {
                        return Err(integrity_error(format!(
                            "bundle integrity: sha256 mismatch for {} — manifest {expected_sha}, actual {sha256}",
                            entry.path
                        )));
                    }
                }
                TreeKind::Symlink { .. } | TreeKind::Dir => {
                    return Err(integrity_error(format!(
                        "bundle integrity: {} is listed as a file but is not a regular file",
                        entry.path
                    )));
                }
            },
            (None, Some(expected_target)) => match actual {
                TreeKind::Symlink { target } if target == expected_target => {}
                TreeKind::Symlink { target } => {
                    return Err(integrity_error(format!(
                        "bundle integrity: symlink target mismatch for {} — manifest {expected_target}, actual {target}",
                        entry.path
                    )));
                }
                _ => {
                    return Err(integrity_error(format!(
                        "bundle integrity: {} is listed as a symlink but is not a symlink",
                        entry.path
                    )));
                }
            },
            _ => {}
        }
    }
    for path in disk.keys() {
        if !manifest_paths.contains(path.as_str()) {
            return Err(integrity_error(format!(
                "bundle integrity: unexpected file {path} — not listed in {manifest_rel}"
            )));
        }
    }
    let runtimes = verify_trust_anchors(root)?;
    let profile = verify_profile_block(root, &manifest, &descriptor)?;
    let report = VerifyReport {
        files: manifest.files.len(),
        payload: descriptor.payload.clone(),
        version: descriptor.version.clone(),
        platform: descriptor.platform.clone(),
        tebako: descriptor.tebako.clone(),
        runtimes,
        commands: descriptor.commands.clone(),
        runtime_ids: descriptor
            .runtimes
            .iter()
            .map(|r| (r.engine.clone(), r.version.clone(), r.tebako.clone()))
            .collect(),
        profile,
    };
    Ok(Verified {
        descriptor,
        manifest,
        report,
    })
}

/// `tebako bundle verify <dir-or-archive.tar.gz>` — fully offline: no
/// transport, no fetch call, no network configuration lookup.
pub fn verify(source: &Path) -> Result<VerifyReport, TebakoError> {
    let staged = stage_source(source)?;
    let verified = verify_root(&staged.root)?;
    Ok(verified.report)
}

// ---------------------------------------------------------------------
// Bundle diff
// ---------------------------------------------------------------------

/// One runtime identity that changed between two bundles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeChange {
    pub engine: String,
    pub old: (String, String, String),
    pub new: (String, String, String),
}

/// The comparison of two verified bundles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleDiff {
    pub old: BundleIdentity,
    pub new: BundleIdentity,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<String>,
    pub payload_changed: bool,
    pub platform_changed: bool,
    pub tebako_changed: bool,
    pub runtimes_added: Vec<(String, String, String)>,
    pub runtimes_removed: Vec<(String, String, String)>,
    pub runtimes_changed: Vec<RuntimeChange>,
}

impl BundleDiff {
    /// True when nothing about the two bundles differs.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.removed.is_empty()
            && self.changed.is_empty()
            && !self.payload_changed
            && !self.platform_changed
            && !self.tebako_changed
            && self.runtimes_added.is_empty()
            && self.runtimes_removed.is_empty()
            && self.runtimes_changed.is_empty()
    }

    /// The stable machine-readable JSON document (`--json`).
    pub fn to_json(&self) -> String {
        use tebako_json::Value;
        let strings =
            |items: &[String]| Value::Array(items.iter().cloned().map(Value::String).collect());
        let triples = |items: &[(String, String, String)]| {
            Value::Array(
                items
                    .iter()
                    .map(|(engine, version, tebako)| {
                        Value::Object(vec![
                            ("engine".to_string(), Value::String(engine.clone())),
                            ("version".to_string(), Value::String(version.clone())),
                            ("tebako".to_string(), Value::String(tebako.clone())),
                        ])
                    })
                    .collect(),
            )
        };
        let identity = |i: &BundleIdentity| {
            Value::Object(vec![
                ("payload".to_string(), Value::String(i.payload.clone())),
                ("version".to_string(), Value::String(i.version.clone())),
                ("platform".to_string(), Value::String(i.platform.clone())),
                ("tebako".to_string(), Value::String(i.tebako.clone())),
                ("runtimes".to_string(), triples(&i.runtimes)),
                ("commands".to_string(), strings(&i.commands)),
            ])
        };
        let runtime_changes = Value::Array(
            self.runtimes_changed
                .iter()
                .map(|c| {
                    Value::Object(vec![
                        ("engine".to_string(), Value::String(c.engine.clone())),
                        (
                            "old".to_string(),
                            Value::Object(vec![
                                ("version".to_string(), Value::String(c.old.1.clone())),
                                ("tebako".to_string(), Value::String(c.old.2.clone())),
                            ]),
                        ),
                        (
                            "new".to_string(),
                            Value::Object(vec![
                                ("version".to_string(), Value::String(c.new.1.clone())),
                                ("tebako".to_string(), Value::String(c.new.2.clone())),
                            ]),
                        ),
                    ])
                })
                .collect(),
        );
        let doc = Value::Object(vec![
            ("schema_version".to_string(), Value::Number("1".to_string())),
            ("old".to_string(), identity(&self.old)),
            ("new".to_string(), identity(&self.new)),
            ("added".to_string(), strings(&self.added)),
            ("removed".to_string(), strings(&self.removed)),
            ("changed".to_string(), strings(&self.changed)),
            (
                "identity".to_string(),
                Value::Object(vec![
                    (
                        "payload_changed".to_string(),
                        Value::Bool(self.payload_changed),
                    ),
                    (
                        "platform_changed".to_string(),
                        Value::Bool(self.platform_changed),
                    ),
                    (
                        "tebako_changed".to_string(),
                        Value::Bool(self.tebako_changed),
                    ),
                    ("runtimes_added".to_string(), triples(&self.runtimes_added)),
                    (
                        "runtimes_removed".to_string(),
                        triples(&self.runtimes_removed),
                    ),
                    ("runtimes_changed".to_string(), runtime_changes),
                ]),
            ),
        ]);
        format!("{}\n", tebako_json::to_string(&doc))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum EntryFingerprint {
    File { sha256: String, size: u64 },
    Symlink { target: String },
}

fn fingerprint(entry: &IntegrityEntry) -> EntryFingerprint {
    if let Some(target) = &entry.symlink {
        EntryFingerprint::Symlink {
            target: target.clone(),
        }
    } else {
        EntryFingerprint::File {
            sha256: entry.sha256.clone().unwrap_or_default(),
            size: entry.size.unwrap_or(0),
        }
    }
}

/// `tebako bundle diff <old> <new> [--json]` — compares two verified
/// bundles by their integrity manifests and descriptor identities.
pub fn diff(old: &Path, new: &Path) -> Result<BundleDiff, TebakoError> {
    let old_staged = stage_source(old)?;
    let old_verified = verify_root(&old_staged.root)?;
    let new_staged = stage_source(new)?;
    let new_verified = verify_root(&new_staged.root)?;

    let old_map: BTreeMap<&str, EntryFingerprint> = old_verified
        .manifest
        .files
        .iter()
        .map(|e| (e.path.as_str(), fingerprint(e)))
        .collect();
    let new_map: BTreeMap<&str, EntryFingerprint> = new_verified
        .manifest
        .files
        .iter()
        .map(|e| (e.path.as_str(), fingerprint(e)))
        .collect();
    let mut paths: BTreeSet<&str> = BTreeSet::new();
    paths.extend(old_map.keys().copied());
    paths.extend(new_map.keys().copied());
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut changed = Vec::new();
    for path in paths {
        match (old_map.get(path), new_map.get(path)) {
            (None, Some(_)) => added.push(path.to_string()),
            (Some(_), None) => removed.push(path.to_string()),
            (Some(a), Some(b)) if a != b => changed.push(path.to_string()),
            _ => {}
        }
    }

    let old_id = identity_of(&old_verified.descriptor);
    let new_id = identity_of(&new_verified.descriptor);
    let old_rts: BTreeMap<String, (String, String, String)> = old_id
        .runtimes
        .iter()
        .map(|r| (r.0.clone(), r.clone()))
        .collect();
    let new_rts: BTreeMap<String, (String, String, String)> = new_id
        .runtimes
        .iter()
        .map(|r| (r.0.clone(), r.clone()))
        .collect();
    let mut engines: BTreeSet<&str> = BTreeSet::new();
    engines.extend(old_rts.keys().map(String::as_str));
    engines.extend(new_rts.keys().map(String::as_str));
    let mut runtimes_added = Vec::new();
    let mut runtimes_removed = Vec::new();
    let mut runtimes_changed = Vec::new();
    for engine in engines {
        match (old_rts.get(engine), new_rts.get(engine)) {
            (None, Some(new_rt)) => runtimes_added.push(new_rt.clone()),
            (Some(old_rt), None) => runtimes_removed.push(old_rt.clone()),
            (Some(old_rt), Some(new_rt)) if old_rt != new_rt => {
                runtimes_changed.push(RuntimeChange {
                    engine: engine.to_string(),
                    old: old_rt.clone(),
                    new: new_rt.clone(),
                })
            }
            _ => {}
        }
    }

    Ok(BundleDiff {
        payload_changed: old_id.payload != new_id.payload || old_id.version != new_id.version,
        platform_changed: old_id.platform != new_id.platform,
        tebako_changed: old_id.tebako != new_id.tebako,
        old: old_id,
        new: new_id,
        added,
        removed,
        changed,
        runtimes_added,
        runtimes_removed,
        runtimes_changed,
    })
}

// ---------------------------------------------------------------------
// Tree copy helpers (install / upgrade)
// ---------------------------------------------------------------------

fn remove_existing(path: &Path) -> Result<(), TebakoError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || meta.is_file() {
                std::fs::remove_file(path)
                    .map_err(|e| io_error(format!("cannot remove {}: {e}", path.display())))
            } else if meta.is_dir() {
                std::fs::remove_dir_all(path)
                    .map_err(|e| io_error(format!("cannot remove {}: {e}", path.display())))
            } else {
                Err(usage_error(format!(
                    "cannot replace {}: unsupported file type",
                    path.display()
                )))
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io_error(format!("cannot stat {}: {e}", path.display()))),
    }
}

fn copy_node(src: &Path, dst: &Path) -> Result<(), TebakoError> {
    let meta = std::fs::symlink_metadata(src)
        .map_err(|e| io_error(format!("cannot stat {}: {e}", src.display())))?;
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(src)
            .map_err(|e| io_error(format!("cannot read link {}: {e}", src.display())))?;
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| io_error(format!("cannot create {}: {e}", parent.display())))?;
        }
        remove_existing(dst)?;
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&target, dst)
                .map_err(|e| io_error(format!("cannot link {}: {e}", dst.display())))?;
        }
        #[cfg(not(unix))]
        {
            let _ = target;
            return Err(usage_error(format!(
                "cannot copy symlink {} on this platform",
                src.display()
            )));
        }
    } else if meta.is_dir() {
        std::fs::create_dir_all(dst)
            .map_err(|e| io_error(format!("cannot create {}: {e}", dst.display())))?;
        copy_tree_contents(src, dst)?;
    } else if meta.is_file() {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| io_error(format!("cannot create {}: {e}", parent.display())))?;
        }
        remove_existing(dst)?;
        std::fs::copy(src, dst).map_err(|e| {
            io_error(format!(
                "cannot copy {} to {}: {e}",
                src.display(),
                dst.display()
            ))
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = if src.to_string_lossy().split('/').any(|c| c == "bin") {
                0o755
            } else {
                meta.permissions().mode() & 0o777
            };
            let _ = std::fs::set_permissions(dst, std::fs::Permissions::from_mode(mode));
        }
    } else {
        return Err(usage_error(format!(
            "cannot copy {}: unsupported file type",
            src.display()
        )));
    }
    Ok(())
}

fn copy_tree_contents(src: &Path, dst: &Path) -> Result<(), TebakoError> {
    std::fs::create_dir_all(dst)
        .map_err(|e| io_error(format!("cannot create {}: {e}", dst.display())))?;
    for (name, path) in sorted_entries(src)? {
        copy_node(&path, &dst.join(&name))?;
    }
    Ok(())
}

fn fresh_staging_dir(parent: &Path, tag: &str) -> Result<PathBuf, TebakoError> {
    std::fs::create_dir_all(parent)
        .map_err(|e| io_error(format!("cannot create {}: {e}", parent.display())))?;
    let dir = parent.join(format!(".bundle-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)
        .map_err(|e| io_error(format!("cannot create {}: {e}", dir.display())))?;
    Ok(dir)
}

fn absolutize(path: &Path) -> Result<PathBuf, TebakoError> {
    if path.is_absolute() {
        Ok(path.to_path_buf())
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .map_err(|e| io_error(format!("cannot resolve {}: {e}", path.display())))
    }
}

// ---------------------------------------------------------------------
// Bundle install (offline)
// ---------------------------------------------------------------------

/// The inputs of `tebako bundle install` (env injected so tests never
/// mutate the process environment).
pub struct InstallRequest<'a> {
    pub source: &'a Path,
    pub prefix: Option<&'a Path>,
    pub home: Option<&'a Path>,
    pub shim_bin: Option<&'a Path>,
    pub env: &'a BTreeMap<String, String>,
}

/// What an offline install placed.
#[derive(Debug)]
pub struct InstallOutcome {
    pub payload: (String, String),
    pub prefix: Option<PathBuf>,
    pub home: Option<PathBuf>,
    pub files: usize,
    pub shims: Vec<String>,
    pub notes: Vec<String>,
    /// The applied profile (id, sha256), when the bundle carries one.
    pub profile: Option<(String, String)>,
}

fn install_prefix(
    bundle_root: &Path,
    prefix: &Path,
    verified: &Verified,
    source: &Path,
    files: usize,
) -> Result<(Vec<String>, Vec<String>), TebakoError> {
    match std::fs::symlink_metadata(prefix) {
        Ok(_) => {
            return Err(usage_error(format!(
                "bundle install target {} already exists — a bundle install never overwrites; remove it or choose a new path",
                prefix.display()
            )));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io_error(format!("cannot stat {}: {e}", prefix.display()))),
    }
    let parent = prefix.parent().unwrap_or_else(|| Path::new("."));
    let staging = fresh_staging_dir(parent, "install-staging")?;
    let result = (|| -> Result<(), TebakoError> {
        copy_tree_contents(bundle_root, &staging)?;
        if let Some(p) = &verified.manifest.profile {
            apply_profile_modes(&staging.join("home"), p)?;
            journal(
                &staging.join("home"),
                &format!(
                    "event=profile-applied id={} sha256={} files={} ca={} anchors={}",
                    p.id,
                    p.sha256,
                    p.files.len(),
                    p.ca.len(),
                    p.anchors.len()
                ),
            );
        }
        journal(
            &staging.join("home"),
            &format!(
                "event=bundle-installed name={} version={} mode=prefix files={files} source={}",
                verified.descriptor.payload,
                verified.descriptor.version,
                source.display()
            ),
        );
        std::fs::rename(&staging, prefix).map_err(|e| {
            io_error(format!(
                "cannot move the staged bundle into {}: {e}",
                prefix.display()
            ))
        })
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    let shims = sorted_entries(&prefix.join("home/shims"))
        .map(|entries| entries.into_iter().map(|(name, _)| name).collect())
        .unwrap_or_default();
    Ok((shims, Vec::new()))
}

fn install_home(
    bundle_root: &Path,
    home: &Path,
    shim_target: Option<&Path>,
    verified: &Verified,
    source: &Path,
    files: usize,
) -> Result<(Vec<String>, Vec<String>), TebakoError> {
    let mut notes = Vec::new();
    let mut shims = Vec::new();
    let exists = match std::fs::symlink_metadata(home) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(usage_error(format!(
                    "bundle install --home {} is not a directory",
                    home.display()
                )));
            }
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(io_error(format!("cannot stat {}: {e}", home.display()))),
    };
    let parent = home.parent().unwrap_or_else(|| Path::new("."));
    let staging = fresh_staging_dir(parent, "home-staging")?;
    let result = (|| -> Result<(), TebakoError> {
        if exists {
            copy_tree_contents(home, &staging)?;
        }
        let bundle_home = bundle_root.join("home");
        if bundle_home.is_dir() {
            let shims_src = bundle_home.join("shims");
            for (name, src) in sorted_entries(&bundle_home)? {
                if name == "shims" {
                    continue;
                }
                copy_node(&src, &staging.join(&name))?;
            }
            if shims_src.is_dir() {
                let shim_entries = sorted_entries(&shims_src)?;
                let shim_count = shim_entries
                    .iter()
                    .filter(|(name, src)| {
                        let is_link = std::fs::symlink_metadata(src)
                            .map(|m| m.file_type().is_symlink())
                            .unwrap_or(false);
                        is_link || (!cfg!(unix) && !name.starts_with('.'))
                    })
                    .count();
                if let Some(target) = shim_target {
                    let shims_dir = staging.join("shims");
                    std::fs::create_dir_all(&shims_dir).map_err(|e| {
                        io_error(format!("cannot create {}: {e}", shims_dir.display()))
                    })?;
                    for (name, src) in shim_entries {
                        let meta = std::fs::symlink_metadata(&src)
                            .map_err(|e| io_error(format!("cannot stat {}: {e}", src.display())))?;
                        if meta.is_dir() && !meta.file_type().is_symlink() {
                            continue;
                        }
                        let dest = shims_dir.join(&name);
                        if !meta.file_type().is_symlink() {
                            // Shim bookkeeping (`.link-owners.yaml`) and
                            // self-contained windows shim copies carry their
                            // own bytes.
                            copy_node(&src, &dest)?;
                            if !cfg!(unix) && !name.starts_with('.') {
                                shims.push(name);
                            }
                            continue;
                        }
                        remove_existing(&dest)?;
                        #[cfg(unix)]
                        {
                            let _ = &src;
                            let _ = target;
                            std::os::unix::fs::symlink(target, &dest).map_err(|e| {
                                io_error(format!("cannot link shim {}: {e}", dest.display()))
                            })?;
                        }
                        #[cfg(not(unix))]
                        {
                            let _ = (&src, target);
                        }
                        shims.push(name);
                    }
                } else if shim_count > 0 {
                    notes.push(format!(
                        "shims were not installed ({shim_count} in the bundle) — pass --shim-bin <path> (or --prefix <dir>) so the shim links point at a tebako-shim"
                    ));
                }
            }
        }
        if let Some(p) = &verified.manifest.profile {
            apply_profile_modes(&staging, p)?;
            journal(
                &staging,
                &format!(
                    "event=profile-applied id={} sha256={} files={} ca={} anchors={}",
                    p.id,
                    p.sha256,
                    p.files.len(),
                    p.ca.len(),
                    p.anchors.len()
                ),
            );
        }
        journal(
            &staging,
            &format!(
                "event=bundle-installed name={} version={} mode=home files={files} source={}",
                verified.descriptor.payload,
                verified.descriptor.version,
                source.display()
            ),
        );
        // The home layout carries no integrity manifest in its tree: the
        // state record is the installed bundle digest a delta's base
        // check (and rollback) reads.
        write_bundle_state(
            &staging,
            &BundleState {
                schema_version: 1,
                bundle_digest: bundle_digest_of(&verified.manifest),
                payload: verified.descriptor.payload.clone(),
                version: verified.descriptor.version.clone(),
                installed_at: now_unix(),
                source: Some(source.display().to_string()),
            },
        )?;
        if exists {
            let backup = parent.join(format!(".bundle-home-backup-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&backup);
            std::fs::rename(home, &backup)
                .map_err(|e| io_error(format!("cannot move {} aside: {e}", home.display())))?;
            if let Err(e) = std::fs::rename(&staging, home) {
                let _ = std::fs::rename(&backup, home);
                return Err(io_error(format!(
                    "cannot move the staged home into {}: {e}",
                    home.display()
                )));
            }
            let _ = std::fs::remove_dir_all(&backup);
        } else {
            std::fs::rename(&staging, home).map_err(|e| {
                io_error(format!(
                    "cannot move the staged home into {}: {e}",
                    home.display()
                ))
            })?;
        }
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    Ok((shims, notes))
}

/// `tebako bundle install <dir-or-archive.tar.gz> [--prefix <dir>]
/// [--home <dir>] [--shim-bin <path>]` — verifies the bundle FIRST and
/// installs only after verify passes, atomically, never touching the
/// network.
pub fn install_bundle(req: &InstallRequest) -> Result<InstallOutcome, TebakoError> {
    let mut home_opt = req.home.map(Path::to_path_buf);
    if req.prefix.is_none() && home_opt.is_none() {
        match req
            .env
            .get("TEBAKO_HOME")
            .map(String::as_str)
            .filter(|s| !s.is_empty())
        {
            Some(home) => home_opt = Some(PathBuf::from(home)),
            None => {
                return Err(usage_error(
                    "bundle install needs a target: pass --prefix <dir>, pass --home <dir>, or set TEBAKO_HOME",
                ));
            }
        }
    }
    if let Some(shim_bin) = req.shim_bin {
        if !shim_bin.is_file() {
            return Err(usage_error(format!(
                "bundle install --shim-bin {} does not point at an existing tebako-shim binary",
                shim_bin.display()
            )));
        }
    }
    let staged = stage_source(req.source)?;
    let verified = verify_root(&staged.root)?;
    let files = verified.report.files;
    let mut outcome = InstallOutcome {
        payload: (
            verified.descriptor.payload.clone(),
            verified.descriptor.version.clone(),
        ),
        prefix: None,
        home: None,
        files,
        shims: Vec::new(),
        notes: Vec::new(),
        profile: verified
            .manifest
            .profile
            .as_ref()
            .map(|p| (p.id.clone(), p.sha256.clone())),
    };
    if let Some(prefix) = req.prefix {
        let (shims, notes) = install_prefix(&staged.root, prefix, &verified, req.source, files)?;
        outcome.prefix = Some(prefix.to_path_buf());
        outcome.shims.extend(shims);
        outcome.notes.extend(notes);
    }
    if let Some(home) = home_opt {
        let same_as_prefix_home = req.prefix.map(|p| p.join("home") == home).unwrap_or(false);
        if same_as_prefix_home {
            outcome.home = Some(home);
            outcome.notes.push(
                "--home matches <prefix>/home — the prefix install already populated it"
                    .to_string(),
            );
        } else {
            let shim_target = match (req.shim_bin, req.prefix) {
                (Some(bin), _) => Some(absolutize(bin)?),
                (None, Some(prefix)) => {
                    Some(absolutize(prefix)?.join("bin").join(shim_tool_name()))
                }
                (None, None) => None,
            };
            let (shims, notes) = install_home(
                &staged.root,
                &home,
                shim_target.as_deref(),
                &verified,
                req.source,
                files,
            )?;
            outcome.home = Some(home);
            outcome.shims.extend(shims);
            outcome.notes.extend(notes);
        }
    }
    Ok(outcome)
}

// ---------------------------------------------------------------------
// Bundle upgrade (offline, content-addressed, incremental)
// ---------------------------------------------------------------------

/// What an upgrade replaced or added on the installed target.
#[derive(Debug)]
pub struct UpgradeOutcome {
    /// "prefix" (an installed `<prefix>/{bin,home}` bundle) or "home"
    /// (a TEBAKO_HOME store).
    pub layout: &'static str,
    pub target: PathBuf,
    pub home: PathBuf,
    pub payload: (String, String),
    pub added: usize,
    pub changed: usize,
    pub unchanged: usize,
    pub removed: Vec<String>,
    pub old_identity: Option<BundleIdentity>,
    pub new_identity: BundleIdentity,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryStatus {
    Same,
    Missing,
    Different,
}

fn compare_installed_entry(
    dest: &Path,
    entry: &IntegrityEntry,
) -> Result<EntryStatus, TebakoError> {
    let meta = match std::fs::symlink_metadata(dest) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(EntryStatus::Missing),
        Err(e) => return Err(io_error(format!("cannot stat {}: {e}", dest.display()))),
    };
    if let Some(target) = &entry.symlink {
        if meta.file_type().is_symlink() {
            let actual = std::fs::read_link(dest)
                .map_err(|e| io_error(format!("cannot read link {}: {e}", dest.display())))?;
            if actual.to_str() == Some(target.as_str()) {
                return Ok(EntryStatus::Same);
            }
            return Ok(EntryStatus::Different);
        }
        return Ok(EntryStatus::Different);
    }
    if !meta.is_file() || meta.file_type().is_symlink() {
        return Err(usage_error(format!(
            "bundle upgrade refuses to replace non-file {} — remove it manually and retry",
            dest.display()
        )));
    }
    if let Some(expected_size) = entry.size {
        if meta.len() != expected_size {
            return Ok(EntryStatus::Different);
        }
    }
    if let Some(expected_sha) = &entry.sha256 {
        let actual = sha256_file(dest)?;
        if actual.eq_ignore_ascii_case(expected_sha) {
            return Ok(EntryStatus::Same);
        }
    }
    Ok(EntryStatus::Different)
}

fn stage_manifest_entry(
    bundle_root: &Path,
    entry: &IntegrityEntry,
    files_dir: &Path,
    index: usize,
) -> Result<PathBuf, TebakoError> {
    let src = bundle_root.join(&entry.path);
    let staged = files_dir.join(format!("{index:06}"));
    if let Some(target) = &entry.symlink {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, &staged)
                .map_err(|e| io_error(format!("cannot stage symlink {}: {e}", entry.path)))?;
        }
        #[cfg(not(unix))]
        {
            let _ = target;
            return Err(usage_error(format!(
                "cannot stage symlink {} on this platform",
                entry.path
            )));
        }
    } else {
        std::fs::copy(&src, &staged)
            .map_err(|e| io_error(format!("cannot stage {}: {e}", src.display())))?;
    }
    Ok(staged)
}

/// `tebako bundle upgrade <installed-prefix-or-home> <new-bundle>` —
/// verifies the new bundle, compares content-addressed against the
/// installed target, and installs only missing/changed artifacts
/// atomically, preserving unchanged files. A target that is neither an
/// installed bundle prefix ({BUNDLE.yaml} + manifest) nor a TEBAKO_HOME
/// store is a named usage error.
/// Detect the installed layout of an upgrade target: an installed bundle
/// prefix (`BUNDLE.yaml` + integrity manifest) or a TEBAKO_HOME store
/// (`config.yaml` / `payloads/` / `runtimes/` / `shims/`).
struct InstalledLayout {
    prefix: bool,
    identity: Option<BundleIdentity>,
    manifest: Option<IntegrityManifest>,
    home: PathBuf,
}

fn detect_installed(target: &Path) -> Result<InstalledLayout, TebakoError> {
    let meta = std::fs::symlink_metadata(target).map_err(|e| {
        usage_error(format!(
            "bundle upgrade target {} is not accessible: {e}",
            target.display()
        ))
    })?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(usage_error(format!(
            "bundle upgrade target {} is not a directory",
            target.display()
        )));
    }
    if target.join(DESCRIPTOR_FILE).is_file() {
        let doc = read_descriptor(target)?;
        let identity = identity_of(&doc);
        let manifest_rel = doc
            .manifest
            .clone()
            .unwrap_or_else(|| MANIFEST_FILE.to_string());
        validate_rel_path("bundle manifest pointer", &manifest_rel, EX_TEBAKO_USAGE)?;
        if !target.join(&manifest_rel).is_file() {
            return Err(usage_error(format!(
                "bundle upgrade target {} is not a complete installed bundle layout: {} is missing",
                target.display(),
                manifest_rel
            )));
        }
        let manifest = read_integrity_manifest(target, &manifest_rel)?;
        return Ok(InstalledLayout {
            prefix: true,
            identity: Some(identity),
            manifest: Some(manifest),
            home: target.join("home"),
        });
    }
    if target.join("config.yaml").is_file()
        || target.join("payloads").is_dir()
        || target.join("runtimes").is_dir()
        || target.join("shims").is_dir()
    {
        return Ok(InstalledLayout {
            prefix: false,
            identity: None,
            manifest: None,
            home: target.to_path_buf(),
        });
    }
    Err(usage_error(format!(
        "bundle upgrade target {} is not an installed bundle layout (no {DESCRIPTOR_FILE} for an installed prefix and no TEBAKO_HOME store grammar: config.yaml, payloads/, runtimes/, shims/)",
        target.display()
    )))
}

fn require_installed_home(target: &Path, layout: &InstalledLayout) -> Result<(), TebakoError> {
    if !layout.home.is_dir() {
        return Err(usage_error(format!(
            "bundle upgrade target {} is not a complete installed bundle layout: {} is not a directory",
            target.display(),
            layout.home.display()
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------
// Bundle digest + the installed state record
// ---------------------------------------------------------------------

/// The content-addressed digest of a verified bundle: sha256 over the
/// canonical rendering of its integrity manifest entries (sorted by
/// path). Two bundles whose trees are byte-identical share it; the delta
/// binds the base and target digests.
pub(crate) fn bundle_digest_of(manifest: &IntegrityManifest) -> String {
    let mut entries: Vec<&IntegrityEntry> = manifest.files.iter().collect();
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    let mut canonical = String::from("tebako-bundle-digest-v1\n");
    for entry in entries {
        match (&entry.sha256, &entry.symlink) {
            (Some(sha), None) => canonical.push_str(&format!(
                "{}\tfile\t{}\t{}\n",
                entry.path,
                sha,
                entry.size.unwrap_or(0)
            )),
            (None, Some(link)) => canonical.push_str(&format!("{}\tlink\t{}\n", entry.path, link)),
            _ => {}
        }
    }
    format!(
        "sha256:{}",
        tebako_resolve::sha256_hex(canonical.as_bytes())
    )
}

/// The home-layout install state record: the bundle digest of what is
/// installed (a prefix carries its integrity manifest instead).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BundleState {
    pub schema_version: u32,
    pub bundle_digest: String,
    pub payload: String,
    pub version: String,
    pub installed_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

fn read_bundle_state(home: &Path) -> Result<Option<BundleState>, TebakoError> {
    let path = home.join(BUNDLE_STATE_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(usage_error(format!(
                "bundle state record {} is unreadable: {e}",
                path.display()
            )))
        }
    };
    let state: BundleState = serde_norway::from_str(&text).map_err(|e| {
        usage_error(format!(
            "bundle state record {} does not parse: {e}",
            path.display()
        ))
    })?;
    if state.schema_version != 1 {
        return Err(usage_error(format!(
            "bundle state record {} carries schema_version {} — this tebako reads 1",
            path.display(),
            state.schema_version
        )));
    }
    Ok(Some(state))
}

fn write_bundle_state(home: &Path, state: &BundleState) -> Result<(), TebakoError> {
    let path = home.join(BUNDLE_STATE_FILE);
    let text = serde_norway::to_string(state)
        .map_err(|e| io_error(format!("cannot render {}: {e}", path.display())))?;
    let tmp = home.join(format!("{BUNDLE_STATE_FILE}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, text)
        .map_err(|e| io_error(format!("cannot write {}: {e}", tmp.display())))?;
    std::fs::rename(&tmp, &path)
        .map_err(|e| io_error(format!("cannot write {}: {e}", path.display())))
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The delta manifest's file name (YAML, schema 1).
pub const DELTA_FILE: &str = "DELTA.yaml";
/// The delta manifest's schema version.
pub const DELTA_SCHEMA_VERSION: u32 = 1;
/// The home-layout install state record's file name.
pub const BUNDLE_STATE_FILE: &str = "bundle-state.yaml";
/// The rollback snapshot state's file name (inside the rollback dir).
const ROLLBACK_STATE_FILE: &str = "state.yaml";
/// The signature-failure class (spec 06 §4).
const EX_TEBAKO_SIGNATURE: i32 = 71;

// ---------------------------------------------------------------------
// Delta bundles (offline, content-addressed, dual-signed)
// ---------------------------------------------------------------------

/// One endpoint identity a delta binds (the base or the target).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct DeltaEndpoint {
    bundle_digest: String,
    payload: String,
    version: String,
}

/// The endpoint as recorded in a rollback snapshot — any field may be
/// absent (a home-layout install that predates the state record).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct SnapshotEndpoint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bundle_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    payload: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<String>,
}

impl From<&DeltaEndpoint> for SnapshotEndpoint {
    fn from(endpoint: &DeltaEndpoint) -> Self {
        SnapshotEndpoint {
            bundle_digest: Some(endpoint.bundle_digest.clone()),
            payload: Some(endpoint.payload.clone()),
            version: Some(endpoint.version.clone()),
        }
    }
}

/// One delta row: an added/changed file (content-addressed blob) or a
/// removed path (or an added/changed symlink, with its link target).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct DeltaEntry {
    path: String,
    op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    symlink: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    blob: Option<String>,
}

/// A content-addressed blob reference inside the delta.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct DeltaBlobRef {
    path: String,
    sha256: String,
    size: u64,
    blob: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct DeltaGenerator {
    name: String,
    version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct SignerDoc {
    keyid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pqc_keyid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct ArmDoc {
    path: String,
    arm: String,
    keyid: String,
    covers: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct DeltaSignatures {
    arms: Vec<ArmDoc>,
}

/// The delta manifest (`DELTA.yaml`, schema 1).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct DeltaDoc {
    delta_bundle_schema: u32,
    generated_at: String,
    generator: DeltaGenerator,
    base: DeltaEndpoint,
    target: DeltaEndpoint,
    entries: Vec<DeltaEntry>,
    unchanged: u64,
    manifest: DeltaBlobRef,
    signed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    signer: Option<SignerDoc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    signatures: Option<DeltaSignatures>,
}

/// The inputs of one `tebako bundle delta` run.
pub struct DeltaRequest<'a> {
    pub old: &'a Path,
    pub new: &'a Path,
    /// The output path: a directory, or a `.tar.gz` / `.tgz` archive file.
    pub output: &'a Path,
    /// The signing key flags (both arms are required for a delta).
    pub keys: &'a crate::compliance::SigningKeys,
}

/// What a delta run produced.
#[derive(Debug, Clone)]
pub struct DeltaOutcome {
    pub dir: Option<PathBuf>,
    pub archive: Option<PathBuf>,
    pub base_digest: String,
    pub target_digest: String,
    pub base: (String, String),
    pub target: (String, String),
    pub added: usize,
    pub changed: usize,
    pub removed: usize,
    pub unchanged: usize,
    pub keyid: String,
    pub pqc_keyid: String,
}

pub(crate) fn is_archive_path(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    name.ends_with(".tar.gz") || name.ends_with(".tgz")
}

/// The stable archive top-level directory name for a `.tar.gz` output.
pub(crate) fn archive_base(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "bundle".to_string());
    name.trim_end_matches(".tar.gz")
        .trim_end_matches(".tgz")
        .to_string()
}

/// Pack a directory (regular files and directories only — the delta and
/// advisory bundles carry no symlinks) to `archive` with deterministic
/// metadata: sorted entries, mtime 0, uid/gid 0, gzip mtime 0.
pub(crate) fn pack_dir_deterministic(
    dir: &Path,
    archive: &Path,
    base: &str,
    exec_paths: &[&str],
) -> Result<(), TebakoError> {
    fn collect(
        dir: &Path,
        prefix: &str,
        out: &mut Vec<(String, PathBuf, bool)>,
    ) -> Result<(), TebakoError> {
        let mut children: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| io_error(format!("cannot list {}: {e}", dir.display())))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| io_error(format!("cannot list {}: {e}", dir.display())))?;
        children.sort_by_key(|entry| entry.file_name());
        for child in children {
            let path = child.path();
            let name = child
                .file_name()
                .into_string()
                .map_err(|n| usage_error(format!("bundle path {:?} is not UTF-8", n)))?;
            let rel = format!("{prefix}/{name}");
            let file_type = child
                .file_type()
                .map_err(|e| io_error(format!("cannot stat {}: {e}", path.display())))?;
            if file_type.is_dir() {
                out.push((rel.clone(), path.clone(), true));
                collect(&path, &rel, out)?;
            } else if file_type.is_file() {
                out.push((rel, path, false));
            } else {
                return Err(usage_error(format!(
                    "cannot pack {}: only regular files and directories are allowed",
                    path.display()
                )));
            }
        }
        Ok(())
    }
    if let Some(parent) = archive.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| io_error(format!("cannot create {}: {e}", parent.display())))?;
        }
    }
    let file = std::fs::File::create(archive)
        .map_err(|e| io_error(format!("cannot create {}: {e}", archive.display())))?;
    let enc = omnizip::archive_core::formats::gzip::GzipWriter::new(
        file,
        &omnizip::archive_core::formats::gzip::GzipOptions::default(),
    );
    let mut builder = tar::Builder::new(enc);
    let mut entries: Vec<(String, PathBuf, bool)> =
        vec![(base.to_string(), dir.to_path_buf(), true)];
    collect(dir, base, &mut entries)?;
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, path, is_dir) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_mtime(0);
        header.set_uid(0);
        header.set_gid(0);
        if is_dir {
            header.set_entry_type(tar::EntryType::Directory);
            header.set_size(0);
            header.set_mode(0o755);
            let dir_name = format!("{name}/");
            builder
                .append_data(&mut header, &dir_name, std::io::empty())
                .map_err(|e| io_error(format!("cannot pack {dir_name}: {e}")))?;
        } else {
            let bytes = std::fs::read(&path)
                .map_err(|e| io_error(format!("cannot read {}: {e}", path.display())))?;
            header.set_entry_type(tar::EntryType::Regular);
            header.set_size(bytes.len() as u64);
            header.set_mode(if exec_paths.contains(&name.as_str()) {
                0o755
            } else {
                0o644
            });
            builder
                .append_data(&mut header, &name, bytes.as_slice())
                .map_err(|e| io_error(format!("cannot pack {name}: {e}")))?;
        }
    }
    let enc = builder
        .into_inner()
        .map_err(|e| io_error(format!("cannot finish {}: {e}", archive.display())))?;
    enc.finish()
        .map_err(|e| io_error(format!("cannot finish {}: {e}", archive.display())))?;
    Ok(())
}

fn write_delta_doc(path: &Path, doc: &DeltaDoc) -> Result<(), TebakoError> {
    let text = serde_norway::to_string(doc)
        .map_err(|e| usage_error(format!("cannot render {}: {e}", path.display())))?;
    std::fs::write(path, text)
        .map_err(|e| io_error(format!("cannot write {}: {e}", path.display())))
}

fn delta_entry_for(
    new_root: &Path,
    blobs_dir: &Path,
    entry: &IntegrityEntry,
    op: &str,
) -> Result<DeltaEntry, TebakoError> {
    if let Some(link) = &entry.symlink {
        return Ok(DeltaEntry {
            path: entry.path.clone(),
            op: op.to_string(),
            sha256: None,
            size: None,
            symlink: Some(link.clone()),
            blob: None,
        });
    }
    let source = new_root.join(&entry.path);
    let bytes = std::fs::read(&source)
        .map_err(|e| io_error(format!("cannot read {}: {e}", source.display())))?;
    let sha = tebako_resolve::sha256_hex(&bytes);
    let expected = entry.sha256.clone().unwrap_or_default();
    if !sha.eq_ignore_ascii_case(&expected) {
        return Err(integrity_error(format!(
            "bundle delta: {} hashes to {sha} but its integrity manifest pins {expected} — rebuild the bundle",
            entry.path
        )));
    }
    std::fs::create_dir_all(blobs_dir)
        .map_err(|e| io_error(format!("cannot create {}: {e}", blobs_dir.display())))?;
    let blob = blobs_dir.join(&sha);
    if !blob.is_file() {
        std::fs::write(&blob, &bytes)
            .map_err(|e| io_error(format!("cannot write {}: {e}", blob.display())))?;
    }
    Ok(DeltaEntry {
        path: entry.path.clone(),
        op: op.to_string(),
        sha256: Some(sha.clone()),
        size: Some(bytes.len() as u64),
        symlink: None,
        blob: Some(format!("blobs/sha256/{sha}")),
    })
}

/// `tebako bundle delta <old> <new> --output <dir|archive>` — a
/// content-addressed delta between two verified bundles: only added and
/// changed files are carried (under `blobs/sha256/<sha>`), untouched
/// entries are named by count and never copied, the manifest binds the
/// old and new bundle digests, and the delta is signed with BOTH
/// signature arms (classical `.asc` + PQC `.pqc.asc`).
pub fn delta(req: &DeltaRequest, home: &Path) -> Result<DeltaOutcome, TebakoError> {
    use crate::compliance;
    if !req.keys.classical_requested() {
        return Err(usage_error(
            "bundle delta must be signed with both arms (classical + PQC): pass --key <keyid> or --key-file <path> with a dual-mode (PQC-capable) key, or --pqc-key/--pqc-key-file",
        ));
    }
    let output = req.output;
    let archive_mode = is_archive_path(output);
    if output.exists() {
        return Err(usage_error(format!(
            "delta output {} already exists — choose an empty path (a delta never overwrites)",
            output.display()
        )));
    }
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .map_err(|e| usage_error(format!("cannot create {}: {e}", parent.display())))?;
    let staging = fresh_staging_dir(parent, "delta-staging")?;
    let result = (|| -> Result<DeltaOutcome, TebakoError> {
        let old_staged = stage_source(req.old)?;
        let old_verified = verify_root(&old_staged.root)?;
        let new_staged = stage_source(req.new)?;
        let new_verified = verify_root(&new_staged.root)?;

        let base_digest = bundle_digest_of(&old_verified.manifest);
        let target_digest = bundle_digest_of(&new_verified.manifest);
        let old_identity = identity_of(&old_verified.descriptor);
        let new_identity = identity_of(&new_verified.descriptor);

        let old_map: BTreeMap<&str, &IntegrityEntry> = old_verified
            .manifest
            .files
            .iter()
            .map(|e| (e.path.as_str(), e))
            .collect();
        let new_map: BTreeMap<&str, &IntegrityEntry> = new_verified
            .manifest
            .files
            .iter()
            .map(|e| (e.path.as_str(), e))
            .collect();
        let mut paths: BTreeSet<&str> = BTreeSet::new();
        paths.extend(old_map.keys().copied());
        paths.extend(new_map.keys().copied());
        let blobs_dir = staging.join("blobs/sha256");
        let mut entries: Vec<DeltaEntry> = Vec::new();
        let mut added = 0usize;
        let mut changed = 0usize;
        let mut removed = 0usize;
        let mut unchanged = 0usize;
        for path in paths {
            validate_rel_path("delta path", path, EX_TEBAKO_USAGE)?;
            match (old_map.get(path), new_map.get(path)) {
                (None, Some(entry)) => {
                    entries.push(delta_entry_for(&new_staged.root, &blobs_dir, entry, "add")?);
                    added += 1;
                }
                (Some(_), None) => {
                    entries.push(DeltaEntry {
                        path: path.to_string(),
                        op: "remove".to_string(),
                        sha256: None,
                        size: None,
                        symlink: None,
                        blob: None,
                    });
                    removed += 1;
                }
                (Some(old_entry), Some(new_entry))
                    if fingerprint(old_entry) != fingerprint(new_entry) =>
                {
                    entries.push(delta_entry_for(
                        &new_staged.root,
                        &blobs_dir,
                        new_entry,
                        "change",
                    )?);
                    changed += 1;
                }
                _ => unchanged += 1,
            }
        }

        // -- the target integrity manifest travels as a blob: the delta
        //    pins the end state, never only the per-file changes.
        let manifest_rel = new_verified
            .descriptor
            .manifest
            .clone()
            .unwrap_or_else(|| MANIFEST_FILE.to_string());
        validate_rel_path("bundle manifest pointer", &manifest_rel, EX_TEBAKO_USAGE)?;
        let manifest_bytes = std::fs::read(new_staged.root.join(&manifest_rel)).map_err(|e| {
            io_error(format!(
                "cannot read {}: {e}",
                new_staged.root.join(&manifest_rel).display()
            ))
        })?;
        let manifest_sha = tebako_resolve::sha256_hex(&manifest_bytes);
        std::fs::create_dir_all(&blobs_dir)
            .map_err(|e| io_error(format!("cannot create {}: {e}", blobs_dir.display())))?;
        std::fs::write(blobs_dir.join(&manifest_sha), &manifest_bytes)
            .map_err(|e| io_error(format!("cannot write the manifest blob: {e}")))?;
        let manifest_ref = DeltaBlobRef {
            path: manifest_rel.clone(),
            sha256: manifest_sha.clone(),
            size: manifest_bytes.len() as u64,
            blob: format!("blobs/sha256/{manifest_sha}"),
        };

        let mut doc = DeltaDoc {
            delta_bundle_schema: DELTA_SCHEMA_VERSION,
            generated_at: crate::reproducible_stamp(),
            generator: DeltaGenerator {
                name: "tebako".to_string(),
                version: env!("CARGO_PKG_VERSION").to_string(),
            },
            base: DeltaEndpoint {
                bundle_digest: base_digest.clone(),
                payload: old_identity.payload.clone(),
                version: old_identity.version.clone(),
            },
            target: DeltaEndpoint {
                bundle_digest: target_digest.clone(),
                payload: new_identity.payload.clone(),
                version: new_identity.version.clone(),
            },
            entries,
            unchanged: unchanged as u64,
            manifest: manifest_ref,
            signed: true,
            signer: None,
            signatures: None,
        };
        let manifest_path = staging.join(DELTA_FILE);
        write_delta_doc(&manifest_path, &doc)?;
        // Pass 1 learns the signer keyids; pass 2 signs the final bytes
        // (the manifest records its own arms).
        let first =
            compliance::sign_paths_with(home, req.keys, std::slice::from_ref(&manifest_path))?;
        let Some(pqc_keyid) = first.pqc_keyid.clone() else {
            let _ = std::fs::remove_file(manifest_path.with_file_name(format!("{DELTA_FILE}.asc")));
            return Err(TebakoError::new(
                format!(
                    "bundle delta must be signed with both arms (classical + PQC): the signing key {} carries no PQC arm — use a dual-mode key or pass --pqc-key/--pqc-key-file",
                    first.keyid
                ),
                EX_TEBAKO_SIGNATURE,
            ));
        };
        let arms = vec![
            ArmDoc {
                path: compliance::signature_path_for(DELTA_FILE, false),
                arm: "classical".to_string(),
                keyid: first.keyid.clone(),
                covers: DELTA_FILE.to_string(),
            },
            ArmDoc {
                path: compliance::signature_path_for(DELTA_FILE, true),
                arm: "pqc".to_string(),
                keyid: pqc_keyid.clone(),
                covers: DELTA_FILE.to_string(),
            },
        ];
        doc.signer = Some(SignerDoc {
            keyid: first.keyid.clone(),
            pqc_keyid: Some(pqc_keyid.clone()),
        });
        doc.signatures = Some(DeltaSignatures { arms });
        write_delta_doc(&manifest_path, &doc)?;
        let second =
            compliance::sign_paths_with(home, req.keys, std::slice::from_ref(&manifest_path))?;
        if second.keyid != first.keyid || second.pqc_keyid.as_deref() != Some(pqc_keyid.as_str()) {
            return Err(TebakoError::new(
                "bundle delta: the signing key resolved differently on the second signing pass — refusing to emit",
                EX_TEBAKO_SIGNATURE,
            ));
        }
        compliance::move_signature_pair(&staging, DELTA_FILE, true)?;
        Ok(DeltaOutcome {
            dir: None,
            archive: None,
            base_digest,
            target_digest,
            base: (old_identity.payload, old_identity.version),
            target: (new_identity.payload, new_identity.version),
            added,
            changed,
            removed,
            unchanged,
            keyid: first.keyid,
            pqc_keyid,
        })
    })();
    let mut outcome = match result {
        Ok(outcome) => outcome,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e);
        }
    };
    if archive_mode {
        let base = archive_base(output);
        let packed = pack_dir_deterministic(&staging, output, &base, &[]);
        let _ = std::fs::remove_dir_all(&staging);
        packed?;
        outcome.archive = Some(output.to_path_buf());
    } else {
        if let Err(e) = std::fs::rename(&staging, output) {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(usage_error(format!(
                "cannot move the staged delta into {}: {e}",
                output.display()
            )));
        }
        outcome.dir = Some(output.to_path_buf());
    }
    Ok(outcome)
}

// ---------------------------------------------------------------------
// Rollback snapshots + the atomic apply engine
// ---------------------------------------------------------------------

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct RollbackEntry {
    path: String,
    existed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mode: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    symlink: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    blob: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct RollbackState {
    schema_version: u32,
    layout: String,
    from: SnapshotEndpoint,
    to: SnapshotEndpoint,
    created_at: u64,
    entries: Vec<RollbackEntry>,
}

/// One planned change against an installed target.
struct PlannedOp {
    /// The bundle-root-relative path (`home/...`, `bin/...`,
    /// `BUNDLE.files.yaml`, ...).
    rel: String,
    /// The installed destination.
    dest: PathBuf,
    /// The staged replacement (a regular file or a symlink) awaiting its
    /// rename; `None` for a removal.
    staged: Option<PathBuf>,
    /// Remove the destination (no replacement).
    remove: bool,
}

/// The rollback snapshot directory: a hidden sibling of the installed
/// target (outside the installed tree, so the bundle integrity manifest
/// never sees it).
fn rollback_state_dir(target: &Path) -> PathBuf {
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "bundle".to_string());
    parent.join(format!(".tebako-bundle-rollback-{name}"))
}

/// The permission bits of an existing installed file, recorded in the
/// rollback snapshot so a restore reproduces the exact mode (a profile's
/// read-only CA files, an executable tool).
fn file_mode(meta: &std::fs::Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        Some(meta.permissions().mode() & 0o777)
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

#[cfg(unix)]
fn set_file_mode(path: &Path, mode: u32) -> Result<(), TebakoError> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|e| io_error(format!("cannot chmod {}: {e}", path.display())))
}

#[cfg(not(unix))]
fn set_file_mode(path: &Path, mode: u32) -> Result<(), TebakoError> {
    let _ = (path, mode);
    Ok(())
}

fn snapshot_installed(
    dest: &Path,
    rel: &str,
    blob_dir: &Path,
) -> Result<RollbackEntry, TebakoError> {
    match std::fs::symlink_metadata(dest) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(RollbackEntry {
            path: rel.to_string(),
            existed: false,
            sha256: None,
            size: None,
            mode: None,
            symlink: None,
            blob: None,
        }),
        Err(e) => Err(io_error(format!("cannot stat {}: {e}", dest.display()))),
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                let target = std::fs::read_link(dest)
                    .map_err(|e| io_error(format!("cannot read link {}: {e}", dest.display())))?
                    .to_string_lossy()
                    .into_owned();
                Ok(RollbackEntry {
                    path: rel.to_string(),
                    existed: true,
                    sha256: None,
                    size: None,
                    mode: None,
                    symlink: Some(target),
                    blob: None,
                })
            } else if meta.is_file() {
                let bytes = std::fs::read(dest)
                    .map_err(|e| io_error(format!("cannot read {}: {e}", dest.display())))?;
                let sha = tebako_resolve::sha256_hex(&bytes);
                std::fs::create_dir_all(blob_dir)
                    .map_err(|e| io_error(format!("cannot create {}: {e}", blob_dir.display())))?;
                std::fs::write(blob_dir.join(&sha), &bytes)
                    .map_err(|e| io_error(format!("cannot snapshot {}: {e}", dest.display())))?;
                Ok(RollbackEntry {
                    path: rel.to_string(),
                    existed: true,
                    sha256: Some(sha.clone()),
                    size: Some(bytes.len() as u64),
                    mode: file_mode(&meta),
                    symlink: None,
                    blob: Some(format!("blobs/{sha}")),
                })
            } else {
                Err(usage_error(format!(
                    "bundle upgrade refuses to replace directory {} — remove it manually and retry",
                    dest.display()
                )))
            }
        }
    }
}

/// Apply a planned change set atomically: every replaced/removed file is
/// snapshotted into the rollback state FIRST (the state file committed
/// before any destination is touched), every new byte is already staged
/// beside the target, and each destination swaps by rename — a failure
/// before the first rename leaves the installed tree untouched; a failure
/// mid-apply leaves a complete rollback snapshot.
fn apply_ops(
    target: &Path,
    layout: &str,
    from: SnapshotEndpoint,
    to: SnapshotEndpoint,
    ops: &[PlannedOp],
) -> Result<(), TebakoError> {
    let state_dir = rollback_state_dir(target);
    let blob_dir = state_dir.join("blobs");
    let _ = std::fs::remove_dir_all(&state_dir);
    std::fs::create_dir_all(&blob_dir)
        .map_err(|e| io_error(format!("cannot create {}: {e}", blob_dir.display())))?;
    let prepare = (|| -> Result<(), TebakoError> {
        let mut entries = Vec::with_capacity(ops.len());
        for op in ops {
            entries.push(snapshot_installed(&op.dest, &op.rel, &blob_dir)?);
        }
        let state = RollbackState {
            schema_version: 1,
            layout: layout.to_string(),
            from: from.clone(),
            to: to.clone(),
            created_at: now_unix(),
            entries,
        };
        let text = serde_norway::to_string(&state)
            .map_err(|e| io_error(format!("cannot render the rollback state: {e}")))?;
        let tmp = state_dir.join(format!("{ROLLBACK_STATE_FILE}.tmp"));
        std::fs::write(&tmp, text)
            .map_err(|e| io_error(format!("cannot write {}: {e}", tmp.display())))?;
        std::fs::rename(&tmp, state_dir.join(ROLLBACK_STATE_FILE)).map_err(|e| {
            io_error(format!(
                "cannot commit the rollback state in {}: {e}",
                state_dir.display()
            ))
        })
    })();
    if let Err(e) = prepare {
        let _ = std::fs::remove_dir_all(&state_dir);
        return Err(e);
    }
    for op in ops {
        if op.remove {
            if std::fs::symlink_metadata(&op.dest).is_ok() {
                remove_existing(&op.dest)?;
            }
            continue;
        }
        let Some(staged) = &op.staged else {
            continue;
        };
        if let Some(parent) = op.dest.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| io_error(format!("cannot create {}: {e}", parent.display())))?;
        }
        if let Ok(meta) = std::fs::symlink_metadata(&op.dest) {
            if meta.is_dir() && !meta.file_type().is_symlink() {
                return Err(usage_error(format!(
                    "bundle upgrade refuses to replace directory {} — remove it manually and retry",
                    op.dest.display()
                )));
            }
            remove_existing(&op.dest)?;
        }
        std::fs::rename(staged, &op.dest)
            .map_err(|e| io_error(format!("cannot install {}: {e}", op.dest.display())))?;
    }
    Ok(())
}

/// The installed destination for one bundle-root-relative path, per
/// layout: a prefix install mirrors the whole tree; a home install maps
/// only `home/...` entries (and `home/bundle-state.yaml`) into the store.
fn installed_dest(target: &Path, prefix: bool, rel: &str) -> Option<PathBuf> {
    if prefix {
        Some(target.join(rel))
    } else {
        rel.strip_prefix("home/").map(|rest| target.join(rest))
    }
}

/// The currently installed bundle digest: the prefix's integrity manifest
/// digest, or the home's state record.
fn installed_digest(layout: &InstalledLayout) -> Result<Option<String>, TebakoError> {
    if layout.prefix {
        Ok(layout.manifest.as_ref().map(bundle_digest_of))
    } else {
        Ok(read_bundle_state(&layout.home)?.map(|state| state.bundle_digest))
    }
}

// ---------------------------------------------------------------------
// Bundle upgrade (offline, content-addressed, incremental; bundle or
// delta source — spec 16 §6, spec 50)
// ---------------------------------------------------------------------

/// `tebako bundle upgrade <installed-prefix-or-home> <delta|bundle>` —
/// resolves the signing keyring from `$TEBAKO_HOME` (the delta path
/// verifies both signature arms).
pub fn upgrade_bundle(target: &Path, source: &Path) -> Result<UpgradeOutcome, TebakoError> {
    let env: BTreeMap<String, String> = std::env::vars().collect();
    let home = tebako_shim::tebako_home(&env)
        .map_err(|e| io_error(format!("cannot resolve $TEBAKO_HOME: {}", e.message)))?;
    upgrade_bundle_in(target, source, &home)
}

/// The injected-home form of [`upgrade_bundle`]: `home` is the trusted
/// keyring's host for a delta source.
pub fn upgrade_bundle_in(
    target: &Path,
    source: &Path,
    home: &Path,
) -> Result<UpgradeOutcome, TebakoError> {
    let staged = stage_upgrade_source(source)?;
    if staged.root.join(DELTA_FILE).is_file() {
        return apply_delta(target, source, &staged.root, home);
    }
    upgrade_from_bundle(target, source, &staged.root)
}

/// Materialize an upgrade source: a bundle (`BUNDLE.yaml`) or a delta
/// (`DELTA.yaml`), as a directory or a `.tar.gz` archive.
fn stage_upgrade_source(source: &Path) -> Result<StagedSource, TebakoError> {
    let meta = std::fs::symlink_metadata(source).map_err(|e| {
        usage_error(format!(
            "bundle source {} is not accessible: {e}",
            source.display()
        ))
    })?;
    if meta.is_dir() && !meta.file_type().is_symlink() {
        return Ok(StagedSource {
            root: source.to_path_buf(),
            _temp: None,
        });
    }
    if !meta.is_file() {
        return Err(usage_error(format!(
            "bundle source {} is neither a bundle (or delta) directory nor a .tar.gz archive",
            source.display()
        )));
    }
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    if !(name.ends_with(".tar.gz") || name.ends_with(".tgz")) {
        return Err(usage_error(format!(
            "unsupported bundle archive {} — expected a bundle (or delta) directory or a .tar.gz archive",
            source.display()
        )));
    }
    let temp = tempfile::Builder::new()
        .prefix("tebako-bundle-")
        .tempdir()
        .map_err(|e| io_error(format!("cannot create a temp dir for the bundle: {e}")))?;
    extract_archive_safely(source, temp.path())?;
    let markers = [DESCRIPTOR_FILE, DELTA_FILE];
    let root = if markers.iter().any(|m| temp.path().join(m).is_file()) {
        temp.path().to_path_buf()
    } else {
        let dirs: Vec<(String, PathBuf)> = sorted_entries(temp.path())?
            .into_iter()
            .filter(|(_, path)| {
                std::fs::symlink_metadata(path)
                    .map(|meta| meta.is_dir() && !meta.file_type().is_symlink())
                    .unwrap_or(false)
            })
            .collect();
        match dirs.as_slice() {
            [(_, dir)] if markers.iter().any(|m| dir.join(m).is_file()) => dir.clone(),
            _ => {
                return Err(usage_error(format!(
                    "bundle archive does not hold a single bundle or delta directory ({} / {} not found)",
                    DESCRIPTOR_FILE, DELTA_FILE
                )))
            }
        }
    };
    Ok(StagedSource {
        root,
        _temp: Some(temp),
    })
}

/// `tebako bundle upgrade <installed> <new-bundle>` — verifies the new
/// bundle, compares content-addressed against the installed target, and
/// installs only missing/changed artifacts atomically, preserving
/// unchanged files and recording the rollback snapshot.
fn upgrade_from_bundle(
    target: &Path,
    source: &Path,
    new_root: &Path,
) -> Result<UpgradeOutcome, TebakoError> {
    let layout = detect_installed(target)?;
    require_installed_home(target, &layout)?;
    let prefix_layout = layout.prefix;
    let installed_home = layout.home.clone();
    let old_identity = layout.identity.clone();
    let old_manifest = layout.manifest.clone();
    let old_state = if prefix_layout {
        None
    } else {
        read_bundle_state(&installed_home)?
    };
    let from_endpoint = if prefix_layout {
        SnapshotEndpoint {
            bundle_digest: old_manifest.as_ref().map(bundle_digest_of),
            payload: old_identity.as_ref().map(|i| i.payload.clone()),
            version: old_identity.as_ref().map(|i| i.version.clone()),
        }
    } else {
        match &old_state {
            Some(state) => SnapshotEndpoint {
                bundle_digest: Some(state.bundle_digest.clone()),
                payload: Some(state.payload.clone()),
                version: Some(state.version.clone()),
            },
            None => SnapshotEndpoint::default(),
        }
    };

    let verified = verify_root(new_root)?;
    let to_endpoint = SnapshotEndpoint {
        bundle_digest: Some(bundle_digest_of(&verified.manifest)),
        payload: Some(verified.descriptor.payload.clone()),
        version: Some(verified.descriptor.version.clone()),
    };
    let new_identity = identity_of(&verified.descriptor);
    let manifest_rel = verified
        .descriptor
        .manifest
        .clone()
        .unwrap_or_else(|| MANIFEST_FILE.to_string());
    let new_paths: BTreeSet<&str> = verified
        .manifest
        .files
        .iter()
        .map(|e| e.path.as_str())
        .collect();

    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let upgrade_staging = fresh_staging_dir(parent, "upgrade-staging")?;
    let files_dir = upgrade_staging.join("files");
    std::fs::create_dir_all(&files_dir)
        .map_err(|e| io_error(format!("cannot create {}: {e}", files_dir.display())))?;

    let mut notes = Vec::new();
    let mut ops: Vec<PlannedOp> = Vec::new();
    let mut added = 0usize;
    let mut changed = 0usize;
    let mut unchanged = 0usize;
    let mut removed: Vec<String> = Vec::new();
    let prepare = (|| -> Result<(), TebakoError> {
        for entry in &verified.manifest.files {
            let dest = if let Some(rest) = entry.path.strip_prefix("home/") {
                installed_home.join(rest)
            } else if prefix_layout
                && (entry.path.starts_with("bin/") || entry.path == DESCRIPTOR_FILE)
            {
                target.join(&entry.path)
            } else {
                continue;
            };
            if entry.path == "home/journal.log" {
                if std::fs::symlink_metadata(&dest).is_ok() {
                    unchanged += 1;
                    notes.push(
                        "the installed journal.log was preserved (upgrade appends an audit line)"
                            .to_string(),
                    );
                } else {
                    let staged = stage_manifest_entry(new_root, entry, &files_dir, ops.len())?;
                    ops.push(PlannedOp {
                        rel: entry.path.clone(),
                        dest,
                        staged: Some(staged),
                        remove: false,
                    });
                    added += 1;
                }
                continue;
            }
            let is_shim = entry.path.starts_with("home/shims/");
            if is_shim && !prefix_layout {
                if std::fs::symlink_metadata(&dest).is_ok() {
                    unchanged += 1;
                } else {
                    notes.push(format!(
                        "home layout: shim {} is missing — relink shims with `tebako bundle install --home <dir> --shim-bin <path>`",
                        entry.path
                    ));
                }
                continue;
            }
            match compare_installed_entry(&dest, entry)? {
                EntryStatus::Same => {
                    unchanged += 1;
                    continue;
                }
                EntryStatus::Missing => added += 1,
                EntryStatus::Different => changed += 1,
            }
            let staged = stage_manifest_entry(new_root, entry, &files_dir, ops.len())?;
            ops.push(PlannedOp {
                rel: entry.path.clone(),
                dest,
                staged: Some(staged),
                remove: false,
            });
        }
        if prefix_layout {
            if let Some(old) = &old_manifest {
                for old_entry in &old.files {
                    if new_paths.contains(old_entry.path.as_str()) {
                        continue;
                    }
                    if !(old_entry.path.starts_with("bin/") || old_entry.path.starts_with("home/"))
                    {
                        continue;
                    }
                    if old_entry.path == "home/journal.log" {
                        continue;
                    }
                    let dest = target.join(&old_entry.path);
                    if let Ok(meta) = std::fs::symlink_metadata(&dest) {
                        if meta.file_type().is_symlink() || meta.is_file() {
                            ops.push(PlannedOp {
                                rel: old_entry.path.clone(),
                                dest,
                                staged: None,
                                remove: true,
                            });
                            removed.push(old_entry.path.clone());
                        }
                    }
                }
            }
            // The new integrity manifest is the prefix's end state.
            let staged = files_dir.join(format!("{:06}", ops.len()));
            std::fs::copy(new_root.join(&manifest_rel), &staged).map_err(|e| {
                io_error(format!(
                    "cannot stage {}: {e}",
                    new_root.join(&manifest_rel).display()
                ))
            })?;
            ops.push(PlannedOp {
                rel: manifest_rel.clone(),
                dest: target.join(&manifest_rel),
                staged: Some(staged),
                remove: false,
            });
        } else {
            let state = BundleState {
                schema_version: 1,
                bundle_digest: to_endpoint.bundle_digest.clone().unwrap_or_default(),
                payload: verified.descriptor.payload.clone(),
                version: verified.descriptor.version.clone(),
                installed_at: now_unix(),
                source: Some(source.display().to_string()),
            };
            let staged = files_dir.join(format!("{:06}", ops.len()));
            let text = serde_norway::to_string(&state)
                .map_err(|e| io_error(format!("cannot render the bundle state: {e}")))?;
            std::fs::write(&staged, text)
                .map_err(|e| io_error(format!("cannot stage the bundle state: {e}")))?;
            ops.push(PlannedOp {
                rel: format!("home/{BUNDLE_STATE_FILE}"),
                dest: installed_home.join(BUNDLE_STATE_FILE),
                staged: Some(staged),
                remove: false,
            });
        }
        Ok(())
    })();
    if let Err(e) = prepare {
        let _ = std::fs::remove_dir_all(&upgrade_staging);
        return Err(e);
    }
    let applied = apply_ops(
        target,
        if prefix_layout { "prefix" } else { "home" },
        from_endpoint,
        to_endpoint,
        &ops,
    );
    let _ = std::fs::remove_dir_all(&upgrade_staging);
    applied?;
    if let Some(p) = &verified.manifest.profile {
        apply_profile_modes(&installed_home, p)?;
        journal(
            &installed_home,
            &format!(
                "event=profile-applied id={} sha256={} files={} ca={} anchors={}",
                p.id,
                p.sha256,
                p.files.len(),
                p.ca.len(),
                p.anchors.len()
            ),
        );
    }
    journal(
        &installed_home,
        &format!(
            "event=bundle-upgrade name={} version={} mode={} via=bundle added={added} changed={changed} unchanged={unchanged} removed={} source={}",
            verified.descriptor.payload,
            verified.descriptor.version,
            if prefix_layout { "prefix" } else { "home" },
            removed.len(),
            source.display()
        ),
    );
    if let Some(old) = &old_identity {
        if old.version != new_identity.version {
            notes.push(format!(
                "payload version {} -> {}",
                old.version, new_identity.version
            ));
        }
    }
    Ok(UpgradeOutcome {
        layout: if prefix_layout { "prefix" } else { "home" },
        target: target.to_path_buf(),
        home: installed_home,
        payload: (
            verified.descriptor.payload.clone(),
            verified.descriptor.version.clone(),
        ),
        added,
        changed,
        unchanged,
        removed,
        old_identity,
        new_identity,
        notes,
    })
}

fn read_delta_doc(delta_root: &Path) -> Result<DeltaDoc, TebakoError> {
    let path = delta_root.join(DELTA_FILE);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        usage_error(format!(
            "delta manifest {} is unreadable: {e}",
            path.display()
        ))
    })?;
    let doc: DeltaDoc = serde_norway::from_str(&text).map_err(|e| {
        usage_error(format!(
            "delta manifest {} does not parse: {e}",
            path.display()
        ))
    })?;
    if doc.delta_bundle_schema != DELTA_SCHEMA_VERSION {
        return Err(usage_error(format!(
            "delta manifest {} carries delta_bundle_schema {} — this tebako reads {DELTA_SCHEMA_VERSION}",
            path.display(),
            doc.delta_bundle_schema
        )));
    }
    Ok(doc)
}

/// Verify the delta's signature arms (both arms required) against the
/// trusted keyring.
fn verify_delta_signatures(
    delta_root: &Path,
    doc: &DeltaDoc,
    home: &Path,
) -> Result<usize, TebakoError> {
    let Some(signer) = &doc.signer else {
        return Err(TebakoError::new(
            "delta manifest claims signed but records no signer — refusing an unverifiable delta",
            EX_TEBAKO_SIGNATURE,
        ));
    };
    let Some(signatures) = &doc.signatures else {
        return Err(TebakoError::new(
            "delta manifest claims signed but declares no signature arms — refusing an unverifiable delta",
            EX_TEBAKO_SIGNATURE,
        ));
    };
    if !doc.signed {
        return Err(TebakoError::new(
            format!(
                "delta manifest {} is UNSIGNED — a delta bundle must carry the classical and PQC signature arms",
                delta_root.join(DELTA_FILE).display()
            ),
            EX_TEBAKO_SIGNATURE,
        ));
    }
    for arm in ["classical", "pqc"] {
        let present = signatures
            .arms
            .iter()
            .any(|a| a.arm == arm && a.covers == DELTA_FILE);
        if !present {
            return Err(TebakoError::new(
                format!(
                    "delta manifest declares no {arm} signature arm over {DELTA_FILE} — a delta bundle must be signed with both arms (classical + PQC)"
                ),
                EX_TEBAKO_SIGNATURE,
            ));
        }
    }
    let keyring = crate::compliance::load_keyring(home)?;
    let mut verified = 0usize;
    for arm in &signatures.arms {
        validate_rel_path("delta signature path", &arm.path, EX_TEBAKO_USAGE)?;
        if arm.covers != DELTA_FILE {
            return Err(TebakoError::new(
                format!(
                    "delta signature arm '{}' covers '{}' — a delta arm must cover {DELTA_FILE}",
                    arm.path, arm.covers
                ),
                EX_TEBAKO_SIGNATURE,
            ));
        }
        let expected_keyid = if arm.arm == "classical" {
            Some(signer.keyid.as_str())
        } else if arm.arm == "pqc" {
            signer.pqc_keyid.as_deref()
        } else {
            return Err(TebakoError::new(
                format!(
                    "delta signature arm '{}' declares unknown arm '{}' (expected classical or pqc)",
                    arm.path, arm.arm
                ),
                EX_TEBAKO_USAGE,
            ));
        };
        match expected_keyid {
            Some(keyid) if arm.keyid.eq_ignore_ascii_case(keyid) => {}
            Some(keyid) => {
                return Err(TebakoError::new(
                    format!(
                        "delta signature arm '{}' declares keyid {} but the {} signer is {keyid}",
                        arm.path, arm.keyid, arm.arm
                    ),
                    EX_TEBAKO_SIGNATURE,
                ))
            }
            None => {
                return Err(TebakoError::new(
                    format!(
                    "delta signature arm '{}' is a {} arm but the manifest records no such signer",
                    arm.path, arm.arm
                ),
                    EX_TEBAKO_SIGNATURE,
                ))
            }
        }
        if !delta_root.join(&arm.path).is_file() {
            return Err(TebakoError::new(
                format!(
                    "delta manifest declares signature arm '{}' but the file is missing",
                    arm.path
                ),
                EX_TEBAKO_SIGNATURE,
            ));
        }
        crate::compliance::verify_arm_file(&keyring, delta_root, &arm.covers, &arm.path)?;
        verified += 1;
    }
    Ok(verified)
}

/// Verify every blob the delta carries against its content address.
fn verify_delta_blobs(delta_root: &Path, doc: &DeltaDoc) -> Result<(), TebakoError> {
    let check_blob = |expected_sha: &str,
                      expected_size: u64,
                      blob: &str,
                      what: &str|
     -> Result<(), TebakoError> {
        validate_rel_path("delta blob path", blob, EX_TEBAKO_USAGE)?;
        let expected_blob = format!("blobs/sha256/{expected_sha}");
        if blob != expected_blob {
            return Err(integrity_error(format!(
                "delta {what}: blob '{blob}' is not content-addressed at '{expected_blob}'"
            )));
        }
        let path = delta_root.join(blob);
        let bytes = std::fs::read(&path).map_err(|e| {
            integrity_error(format!(
                "delta blob {} is missing or unreadable: {e}",
                path.display()
            ))
        })?;
        let actual = tebako_resolve::sha256_hex(&bytes);
        if !actual.eq_ignore_ascii_case(expected_sha) {
            return Err(integrity_error(format!(
                "delta blob {blob} hashes to {actual} but the manifest pins {expected_sha} — the delta is tampered or incomplete"
            )));
        }
        if bytes.len() as u64 != expected_size {
            return Err(integrity_error(format!(
                "delta blob {blob} is {} bytes but the manifest pins {expected_size}",
                bytes.len()
            )));
        }
        Ok(())
    };
    for entry in &doc.entries {
        match entry.op.as_str() {
            "add" | "change" => {
                if let Some(link) = &entry.symlink {
                    if entry.blob.is_some() || entry.sha256.is_some() {
                        return Err(usage_error(format!(
                            "delta entry {} is a symlink and must not carry a blob or sha256",
                            entry.path
                        )));
                    }
                    let _ = link;
                } else {
                    let sha = entry.sha256.as_deref().ok_or_else(|| {
                        usage_error(format!(
                            "delta entry {} (op {}) carries no sha256",
                            entry.path, entry.op
                        ))
                    })?;
                    if !(sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit())) {
                        return Err(usage_error(format!(
                            "delta entry {} carries a malformed sha256 '{sha}'",
                            entry.path
                        )));
                    }
                    let size = entry.size.ok_or_else(|| {
                        usage_error(format!(
                            "delta entry {} (op {}) carries no size",
                            entry.path, entry.op
                        ))
                    })?;
                    let blob = entry.blob.as_deref().ok_or_else(|| {
                        usage_error(format!(
                            "delta entry {} (op {}) carries no blob",
                            entry.path, entry.op
                        ))
                    })?;
                    check_blob(sha, size, blob, &entry.path)?;
                }
            }
            "remove" => {
                if entry.blob.is_some() || entry.sha256.is_some() || entry.symlink.is_some() {
                    return Err(usage_error(format!(
                        "delta entry {} is a removal and must not carry content",
                        entry.path
                    )));
                }
            }
            other => {
                return Err(usage_error(format!(
                    "delta entry {} carries unknown op '{other}' (expected add, change, or remove)",
                    entry.path
                )))
            }
        }
    }
    check_blob(
        &doc.manifest.sha256,
        doc.manifest.size,
        &doc.manifest.blob,
        &doc.manifest.path,
    )?;
    Ok(())
}

/// The delta root may hold only the manifest, the declared signature
/// arms and the blobs the manifest references — an unexpected file or a
/// symlink fails closed.
fn verify_delta_completeness(delta_root: &Path, doc: &DeltaDoc) -> Result<(), TebakoError> {
    let mut allowed: BTreeSet<String> = BTreeSet::new();
    allowed.insert(DELTA_FILE.to_string());
    for entry in &doc.entries {
        if let Some(blob) = &entry.blob {
            allowed.insert(blob.clone());
        }
    }
    allowed.insert(doc.manifest.blob.clone());
    if let Some(signatures) = &doc.signatures {
        for arm in &signatures.arms {
            allowed.insert(arm.path.clone());
        }
    }
    for (path, kind) in walk_tree(delta_root, None)? {
        match kind {
            TreeKind::Dir => {}
            TreeKind::File { .. } => {
                if !allowed.contains(&path) {
                    return Err(usage_error(format!(
                        "unexpected file '{path}' in the delta bundle"
                    )));
                }
            }
            TreeKind::Symlink { .. } => {
                return Err(usage_error(format!(
                    "delta bundle carries symlink '{path}' — only regular files are allowed"
                )))
            }
        }
    }
    Ok(())
}

/// Apply a verified delta to an installed target (spec 50).
fn apply_delta(
    target: &Path,
    delta_path: &Path,
    delta_root: &Path,
    home: &Path,
) -> Result<UpgradeOutcome, TebakoError> {
    let layout = detect_installed(target)?;
    require_installed_home(target, &layout)?;
    let prefix_layout = layout.prefix;
    let installed_home = layout.home.clone();

    let doc = read_delta_doc(delta_root)?;
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for entry in &doc.entries {
        validate_rel_path("delta path", &entry.path, EX_TEBAKO_USAGE)?;
        if !seen.insert(entry.path.as_str()) {
            return Err(usage_error(format!(
                "delta manifest lists {} twice",
                entry.path
            )));
        }
    }
    // Every check happens BEFORE the installed tree is touched: the
    // signatures, the blob digests, the manifest's target digest, the
    // installed base digest.
    verify_delta_signatures(delta_root, &doc, home)?;
    verify_delta_blobs(delta_root, &doc)?;
    verify_delta_completeness(delta_root, &doc)?;

    let manifest_bytes = std::fs::read(delta_root.join(&doc.manifest.blob)).map_err(|e| {
        integrity_error(format!(
            "delta manifest blob {} is unreadable: {e}",
            doc.manifest.blob
        ))
    })?;
    let manifest_text = std::str::from_utf8(&manifest_bytes).map_err(|_| {
        usage_error(format!(
            "delta manifest blob {} is not UTF-8",
            doc.manifest.blob
        ))
    })?;
    let target_manifest = parse_integrity_manifest_text(
        manifest_text,
        &format!("delta blob {}", doc.manifest.blob),
        &doc.manifest.path,
    )?;
    let target_digest = bundle_digest_of(&target_manifest);
    if target_digest != doc.target.bundle_digest {
        return Err(integrity_error(format!(
            "delta manifest {:?} disagrees with the target bundle digest: the pinned manifest hashes to {target_digest}, the delta names {} — refusing to apply",
            delta_path.display(),
            doc.target.bundle_digest
        )));
    }

    let current_digest = installed_digest(&layout)?;
    let Some(current_digest) = current_digest else {
        return Err(usage_error(format!(
            "bundle upgrade cannot determine the installed bundle digest: {} is missing — install the base bundle with `tebako bundle install --home` (or upgrade from a full bundle) first",
            installed_home.join(BUNDLE_STATE_FILE).display()
        )));
    };
    if current_digest != doc.base.bundle_digest {
        return Err(integrity_error(format!(
            "bundle delta base digest mismatch: the installed bundle is {current_digest}, this delta was built for {} (payload {} {}) — fetch the delta built for the installed bundle",
            doc.base.bundle_digest, doc.base.payload, doc.base.version
        )));
    }

    let old_identity = layout.identity.clone().or_else(|| {
        if prefix_layout {
            None
        } else {
            read_bundle_state(&installed_home)
                .ok()
                .flatten()
                .map(|state| BundleIdentity {
                    payload: state.payload,
                    version: state.version,
                    platform: String::new(),
                    tebako: String::new(),
                    runtimes: Vec::new(),
                    commands: Vec::new(),
                })
        }
    });

    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let upgrade_staging = fresh_staging_dir(parent, "upgrade-staging")?;
    let files_dir = upgrade_staging.join("files");
    std::fs::create_dir_all(&files_dir)
        .map_err(|e| io_error(format!("cannot create {}: {e}", files_dir.display())))?;
    let mut notes: Vec<String> = Vec::new();
    let mut ops: Vec<PlannedOp> = Vec::new();
    let mut added = 0usize;
    let mut changed = 0usize;
    let mut removed: Vec<String> = Vec::new();
    let unchanged = doc.unchanged as usize;
    let prepare = (|| -> Result<(), TebakoError> {
        for entry in &doc.entries {
            let Some(dest) = installed_dest(target, prefix_layout, &entry.path) else {
                notes.push(format!(
                    "home layout: {} is not a TEBAKO_HOME path — skipped",
                    entry.path
                ));
                continue;
            };
            if entry.path == "home/journal.log" {
                notes.push(
                    "the installed journal.log was preserved (upgrade appends an audit line)"
                        .to_string(),
                );
                continue;
            }
            if !prefix_layout && entry.path.starts_with("home/shims/") {
                notes.push(format!(
                    "home layout: shim {} is managed by the store — relink with `tebako bundle install --home <dir> --shim-bin <path>`",
                    entry.path
                ));
                continue;
            }
            if entry.op == "remove" {
                if std::fs::symlink_metadata(&dest).is_ok() {
                    ops.push(PlannedOp {
                        rel: entry.path.clone(),
                        dest,
                        staged: None,
                        remove: true,
                    });
                    removed.push(entry.path.clone());
                }
                continue;
            }
            let staged = files_dir.join(format!("{:06}", ops.len()));
            if let Some(link) = &entry.symlink {
                #[cfg(unix)]
                {
                    std::os::unix::fs::symlink(link, &staged).map_err(|e| {
                        io_error(format!("cannot stage symlink {}: {e}", entry.path))
                    })?;
                }
                #[cfg(not(unix))]
                {
                    let _ = link;
                    return Err(usage_error(format!(
                        "cannot stage symlink {} on this platform",
                        entry.path
                    )));
                }
            } else {
                let blob = delta_root.join(entry.blob.as_deref().unwrap_or_default());
                std::fs::copy(&blob, &staged)
                    .map_err(|e| io_error(format!("cannot stage {}: {e}", entry.path)))?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = if entry.path.starts_with("bin/") {
                        0o755
                    } else {
                        0o644
                    };
                    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(mode))
                        .map_err(|e| {
                            io_error(format!("cannot set permissions on {}: {e}", entry.path))
                        })?;
                }
            }
            let existed = std::fs::symlink_metadata(&dest).is_ok();
            if entry.op == "add" && !existed {
                added += 1;
            } else {
                changed += 1;
            }
            ops.push(PlannedOp {
                rel: entry.path.clone(),
                dest,
                staged: Some(staged),
                remove: false,
            });
        }
        if prefix_layout {
            let staged = files_dir.join(format!("{:06}", ops.len()));
            std::fs::copy(delta_root.join(&doc.manifest.blob), &staged)
                .map_err(|e| io_error(format!("cannot stage {}: {e}", doc.manifest.path)))?;
            ops.push(PlannedOp {
                rel: doc.manifest.path.clone(),
                dest: target.join(&doc.manifest.path),
                staged: Some(staged),
                remove: false,
            });
        } else {
            let state = BundleState {
                schema_version: 1,
                bundle_digest: doc.target.bundle_digest.clone(),
                payload: doc.target.payload.clone(),
                version: doc.target.version.clone(),
                installed_at: now_unix(),
                source: Some(delta_path.display().to_string()),
            };
            let staged = files_dir.join(format!("{:06}", ops.len()));
            let text = serde_norway::to_string(&state)
                .map_err(|e| io_error(format!("cannot render the bundle state: {e}")))?;
            std::fs::write(&staged, text)
                .map_err(|e| io_error(format!("cannot stage the bundle state: {e}")))?;
            ops.push(PlannedOp {
                rel: format!("home/{BUNDLE_STATE_FILE}"),
                dest: installed_home.join(BUNDLE_STATE_FILE),
                staged: Some(staged),
                remove: false,
            });
        }
        Ok(())
    })();
    if let Err(e) = prepare {
        let _ = std::fs::remove_dir_all(&upgrade_staging);
        return Err(e);
    }
    let applied = apply_ops(
        target,
        if prefix_layout { "prefix" } else { "home" },
        SnapshotEndpoint {
            bundle_digest: Some(current_digest.clone()),
            payload: old_identity.as_ref().map(|i| i.payload.clone()),
            version: old_identity.as_ref().map(|i| i.version.clone()),
        },
        SnapshotEndpoint::from(&doc.target),
        &ops,
    );
    let _ = std::fs::remove_dir_all(&upgrade_staging);
    applied?;
    if let Some(p) = &target_manifest.profile {
        apply_profile_modes(&installed_home, p)?;
        journal(
            &installed_home,
            &format!(
                "event=profile-applied id={} sha256={} files={} ca={} anchors={}",
                p.id,
                p.sha256,
                p.files.len(),
                p.ca.len(),
                p.anchors.len()
            ),
        );
    }
    journal(
        &installed_home,
        &format!(
            "event=bundle-upgrade name={} version={} mode={} via=delta added={added} changed={changed} unchanged={unchanged} removed={} base={} source={}",
            doc.target.payload,
            doc.target.version,
            if prefix_layout { "prefix" } else { "home" },
            removed.len(),
            doc.base.bundle_digest,
            delta_path.display()
        ),
    );
    if let Some(old) = &old_identity {
        if old.version != doc.target.version {
            notes.push(format!(
                "payload version {} -> {}",
                old.version, doc.target.version
            ));
        }
    }
    Ok(UpgradeOutcome {
        layout: if prefix_layout { "prefix" } else { "home" },
        target: target.to_path_buf(),
        home: installed_home,
        payload: (doc.target.payload.clone(), doc.target.version.clone()),
        added,
        changed,
        unchanged,
        removed,
        old_identity,
        new_identity: BundleIdentity {
            payload: doc.target.payload.clone(),
            version: doc.target.version.clone(),
            platform: String::new(),
            tebako: String::new(),
            runtimes: Vec::new(),
            commands: Vec::new(),
        },
        notes,
    })
}

// ---------------------------------------------------------------------
// Bundle rollback (spec 50)
// ---------------------------------------------------------------------

/// What a rollback restored.
#[derive(Debug, Clone)]
pub struct RollbackOutcome {
    pub layout: &'static str,
    pub target: PathBuf,
    pub home: PathBuf,
    pub payload: String,
    pub version: String,
    pub restored: usize,
    pub removed: usize,
}

/// `tebako bundle rollback <installed-prefix-or-home>` — restores the
/// previous snapshot the last upgrade recorded, atomically per file and
/// journaled. No recorded snapshot is a named usage error; a snapshot
/// recorded for a different installed bundle is a named integrity error.
pub fn rollback_bundle(target: &Path) -> Result<RollbackOutcome, TebakoError> {
    let layout = detect_installed(target)?;
    require_installed_home(target, &layout)?;
    let state_dir = rollback_state_dir(target);
    let state_path = state_dir.join(ROLLBACK_STATE_FILE);
    if !state_path.is_file() {
        return Err(usage_error(format!(
            "bundle rollback: no recorded previous snapshot for {} — an upgrade records one (`tebako bundle upgrade <installed> <delta|bundle>`) and a rollback consumes it once",
            target.display()
        )));
    }
    let text = std::fs::read_to_string(&state_path)
        .map_err(|e| io_error(format!("cannot read {}: {e}", state_path.display())))?;
    let state: RollbackState = serde_norway::from_str(&text).map_err(|e| {
        usage_error(format!(
            "bundle rollback state {} does not parse: {e}",
            state_path.display()
        ))
    })?;
    if state.schema_version != 1 {
        return Err(usage_error(format!(
            "bundle rollback state {} carries schema_version {} — this tebako reads 1",
            state_path.display(),
            state.schema_version
        )));
    }
    if let Some(expected) = &state.to.bundle_digest {
        let current = installed_digest(&layout)?;
        if current.as_deref() != Some(expected.as_str()) {
            return Err(integrity_error(format!(
                "bundle rollback refused: the installed bundle digest {} does not match the recorded upgrade target {expected} — the installed tree changed since the snapshot was recorded",
                current.unwrap_or_else(|| "<unknown>".to_string())
            )));
        }
    }
    let prefix_layout = layout.prefix;
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let staging = fresh_staging_dir(parent, "rollback-staging")?;
    let result = (|| -> Result<(usize, usize), TebakoError> {
        let mut restores: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
        for (index, entry) in state.entries.iter().enumerate() {
            validate_rel_path("rollback state path", &entry.path, EX_TEBAKO_USAGE)?;
            let Some(dest) = installed_dest(target, prefix_layout, &entry.path) else {
                continue;
            };
            if !entry.existed {
                restores.push((dest, None));
                continue;
            }
            let staged = staging.join(format!("{index:06}"));
            if let Some(link) = &entry.symlink {
                #[cfg(unix)]
                {
                    std::os::unix::fs::symlink(link, &staged).map_err(|e| {
                        io_error(format!("cannot stage symlink {}: {e}", entry.path))
                    })?;
                }
                #[cfg(not(unix))]
                {
                    let _ = link;
                    return Err(usage_error(format!(
                        "cannot restore symlink {} on this platform",
                        entry.path
                    )));
                }
            } else {
                let blob = entry.blob.as_ref().ok_or_else(|| {
                    integrity_error(format!(
                        "bundle rollback state entry {} carries no snapshot blob",
                        entry.path
                    ))
                })?;
                let blob_path = state_dir.join(blob);
                let bytes = std::fs::read(&blob_path).map_err(|e| {
                    integrity_error(format!(
                        "bundle rollback snapshot blob {} is missing or unreadable: {e}",
                        blob_path.display()
                    ))
                })?;
                let sha = tebako_resolve::sha256_hex(&bytes);
                if entry.sha256.as_deref() != Some(sha.as_str()) {
                    return Err(integrity_error(format!(
                        "bundle rollback snapshot blob for {} does not match its recorded digest (recorded {}, actual {sha})",
                        entry.path,
                        entry.sha256.as_deref().unwrap_or("-")
                    )));
                }
                std::fs::write(&staged, &bytes)
                    .map_err(|e| io_error(format!("cannot stage {}: {e}", entry.path)))?;
                let mode = entry.mode.unwrap_or(if entry.path.starts_with("bin/") {
                    0o755
                } else {
                    0o644
                });
                set_file_mode(&staged, mode)?;
            }
            restores.push((dest, Some(staged)));
        }
        let mut restored = 0usize;
        let mut removed = 0usize;
        for (dest, staged) in &restores {
            match staged {
                Some(staged) => {
                    if let Some(parent) = dest.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| {
                            io_error(format!("cannot create {}: {e}", parent.display()))
                        })?;
                    }
                    if std::fs::symlink_metadata(dest).is_ok() {
                        remove_existing(dest)?;
                    }
                    std::fs::rename(staged, dest)
                        .map_err(|e| io_error(format!("cannot restore {}: {e}", dest.display())))?;
                    restored += 1;
                }
                None => {
                    if std::fs::symlink_metadata(dest).is_ok() {
                        remove_existing(dest)?;
                        removed += 1;
                    }
                }
            }
        }
        Ok((restored, removed))
    })();
    let (restored, removed) = match result {
        Ok(counts) => {
            let _ = std::fs::remove_dir_all(&staging);
            counts
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(e);
        }
    };
    let payload = state.from.payload.clone().unwrap_or_default();
    let version = state.from.version.clone().unwrap_or_default();
    journal(
        &layout.home,
        &format!(
            "event=bundle-rollback name={} version={} mode={} restored={restored} removed={removed} target={}",
            if payload.is_empty() { "-" } else { &payload },
            if version.is_empty() { "-" } else { &version },
            if prefix_layout { "prefix" } else { "home" },
            target.display()
        ),
    );
    let _ = std::fs::remove_dir_all(&state_dir);
    Ok(RollbackOutcome {
        layout: if prefix_layout { "prefix" } else { "home" },
        target: target.to_path_buf(),
        home: layout.home.clone(),
        payload,
        version,
        restored,
        removed,
    })
}

/// The dispatcher tool's file name on this platform.
fn shim_tool_name() -> String {
    format!("tebako-shim{}", exe_suffix())
}

fn exe_suffix() -> &'static str {
    if cfg!(windows) {
        ".exe"
    } else {
        ""
    }
}

fn map_shim(e: tebako_shim::ShimError) -> TebakoError {
    TebakoError::new(e.message, i32::from(e.code))
}

/// Append one line to the staging home's audit journal — the shim's
/// journal line grammar (unix-secs + line), mirrored here because the
/// shim's own `journal` is crate-private. Best-effort, like every
/// journal write: the bundle never fails on the record.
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

/// `tebako bundle`'s exit-code surface: install failures keep the
/// install code; bundle authoring failures are usage-class.
pub fn exit_code(err: &TebakoError) -> i32 {
    err.code
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tebako-cli-bundle-unit-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    type FixtureWriter =
        tar::Builder<omnizip::archive_core::formats::gzip::GzipWriter<std::fs::File>>;

    fn write_archive(path: &Path, build: impl FnOnce(&mut FixtureWriter)) {
        let file = std::fs::File::create(path).unwrap();
        let enc = omnizip::archive_core::formats::gzip::GzipWriter::new(
            file,
            &omnizip::archive_core::formats::gzip::GzipOptions::default(),
        );
        let mut builder = tar::Builder::new(enc);
        build(&mut builder);
        builder.into_inner().unwrap().finish().unwrap();
    }

    fn regular(builder: &mut FixtureWriter, name: &str, bytes: &[u8]) {
        // Write the header name directly: the builder's path setter
        // refuses the traversal/absolute names these tests deliberately
        // construct.
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Regular);
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(0);
        let raw = name.as_bytes();
        assert!(raw.len() < 100);
        let gnu = header.as_gnu_mut().unwrap();
        gnu.name[..raw.len()].copy_from_slice(raw);
        header.set_cksum();
        builder.append(&header, bytes).unwrap();
    }

    fn symlink_entry(builder: &mut FixtureWriter, name: &str, target: &str) {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_mtime(0);
        builder.append_link(&mut header, name, target).unwrap();
    }

    #[test]
    fn extract_rejects_path_traversal() {
        let dir = scratch("traversal");
        let archive = dir.join("evil.tar.gz");
        write_archive(&archive, |b| regular(b, "../escape.txt", b"x"));
        let dest = dir.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let err = extract_archive_safely(&archive, &dest).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_USAGE, "{err:?}");
        assert!(err.message.contains("safe relative path"), "{err:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_rejects_absolute_entries() {
        let dir = scratch("absolute");
        let archive = dir.join("evil.tar.gz");
        write_archive(&archive, |b| regular(b, "/tmp/abs.txt", b"x"));
        let dest = dir.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let err = extract_archive_safely(&archive, &dest).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_USAGE, "{err:?}");
        assert!(err.message.contains("safe relative path"), "{err:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn extract_rejects_symlink_escapes() {
        let dir = scratch("symlink");
        let archive = dir.join("evil.tar.gz");
        write_archive(&archive, |b| {
            symlink_entry(b, "base/link", "../../outside");
        });
        let dest = dir.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let err = extract_archive_safely(&archive, &dest).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_USAGE, "{err:?}");
        assert!(
            err.message.contains("escapes the extraction root"),
            "{err:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn extract_refuses_to_write_through_a_symlink() {
        let dir = scratch("through-link");
        let archive = dir.join("evil.tar.gz");
        write_archive(&archive, |b| {
            symlink_entry(b, "base/inside", "somewhere");
            regular(b, "base/inside/file.txt", b"x");
        });
        let dest = dir.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let err = extract_archive_safely(&archive, &dest).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_USAGE, "{err:?}");
        assert!(err.message.contains("traverse a symlink"), "{err:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_accepts_a_relative_in_bundle_symlink() {
        let dir = scratch("ok-link");
        let archive = dir.join("ok.tar.gz");
        write_archive(&archive, |b| {
            if cfg!(unix) {
                symlink_entry(b, "base/home/shims/app", "../../bin/tebako-shim");
            }
        });
        let dest = dir.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        extract_archive_safely(&archive, &dest).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
