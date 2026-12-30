//! `tebako bundle` (spec 16 §6,/83): compose an OFFLINE
//! application bundle from the canonical published artifacts — a
//! pre-seeded store tree (payloads + the whole runtime closure +
//! registry caches + a rendered config.yaml) plus the platform's CLI
//! tool set, laid out for an installer (MSI/pkg/SCCM/zip) to drop onto a
//! machine that may never see the network.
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
    staged_anchor_path, staged_ca_path, staged_file_path, ResolvedProfile, PROFILE_STAGED_PATH,
};
use tebako_verify::bundle::{
    identity_of, read_descriptor, read_integrity_manifest, sha256_file as verify_sha256_file,
    sorted_entries, validate_rel_path, walk_tree, write_integrity_manifest, IntegrityEntry,
    ProfileAnchorEntry, ProfileCaEntry, ProfileFileEntry, ProfileManifestEntry, TreeKind,
    DESCRIPTOR_FILE, MANIFEST_FILE,
};

/// Shared with `crate::completion` (spec 48 §3).
pub(crate) use tebako_verify::bundle::{stage_source, Verified};

/// The bundle verification + diff entry points (the ONE implementation,
/// owned by `tebako-verify` and shared with the standalone verifier).
pub use tebako_verify::bundle::{
    BundleDiff, BundleIdentity, ProfileReport, RuntimeChange, VerifyReport,
};

/// The CLI's profile checker: the complete fail-closed profile validator
/// (`crate::profile`) over the shared bundle verification rules.
struct CliProfileChecker;

impl tebako_verify::bundle::ProfileChecker for CliProfileChecker {
    fn parse_profile_document(
        &self,
        raw: &[u8],
        path: &Path,
    ) -> Result<tebako_verify::bundle::ProfileFacts, String> {
        let doc = crate::profile::parse_profile_document(raw, path).map_err(|e| e.message)?;
        Ok(tebako_verify::bundle::ProfileFacts {
            id: doc.id,
            files: doc.files.iter().map(|f| f.path.clone()).collect(),
            environment: doc.environment,
            jail: doc.jail,
        })
    }

    fn staged_config(&self, home: &Path) -> Result<tebako_verify::bundle::ConfigFacts, String> {
        let cfg = config::load_config(home).map_err(|e| e.message)?;
        Ok(tebako_verify::bundle::ConfigFacts {
            profile: cfg.profile.map(|p| tebako_verify::bundle::ProfileIdentity {
                id: p.id,
                sha256: p.sha256,
            }),
            environment: cfg.environment,
            jail: cfg.jail,
        })
    }
}

fn usage_error(message: impl Into<String>) -> TebakoError {
    TebakoError::from(tebako_verify::bundle::usage_error(message))
}
fn io_error(message: impl Into<String>) -> TebakoError {
    TebakoError::from(tebako_verify::bundle::io_error(message))
}
fn sha256_file(path: &Path) -> Result<String, TebakoError> {
    verify_sha256_file(path).map_err(TebakoError::from)
}

pub(crate) fn verify_root(root: &Path) -> Result<Verified, TebakoError> {
    tebako_verify::bundle::verify_root(root, &CliProfileChecker).map_err(TebakoError::from)
}

/// `tebako bundle verify <dir-or-archive.tar.gz>` — offline (the CLI's
/// profile checker over the shared verification rules).
pub fn verify(source: &Path) -> Result<VerifyReport, TebakoError> {
    tebako_verify::bundle::verify(source, &CliProfileChecker).map_err(TebakoError::from)
}

/// `tebako bundle diff <old> <new>`.
pub fn diff(old: &Path, new: &Path) -> Result<BundleDiff, TebakoError> {
    tebako_verify::bundle::diff(old, new, &CliProfileChecker).map_err(TebakoError::from)
}

/// Usage/authoring failures (malformed overlay, occupied output, …).
const EX_TEBAKO_USAGE: i32 = 65;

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
pub fn upgrade_bundle(target: &Path, bundle: &Path) -> Result<UpgradeOutcome, TebakoError> {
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
    let (prefix_layout, old_identity, old_manifest) = if target.join(DESCRIPTOR_FILE).is_file() {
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
        (true, Some(identity), Some(manifest))
    } else if target.join("config.yaml").is_file()
        || target.join("payloads").is_dir()
        || target.join("runtimes").is_dir()
        || target.join("shims").is_dir()
    {
        (false, None, None)
    } else {
        return Err(usage_error(format!(
                "bundle upgrade target {} is not an installed bundle layout (no {DESCRIPTOR_FILE} for an installed prefix and no TEBAKO_HOME store grammar: config.yaml, payloads/, runtimes/, shims/)",
                target.display()
            )));
    };
    let installed_home = if prefix_layout {
        target.join("home")
    } else {
        target.to_path_buf()
    };
    if !installed_home.is_dir() {
        return Err(usage_error(format!(
            "bundle upgrade target {} is not a complete installed bundle layout: {} is not a directory",
            target.display(),
            installed_home.display()
        )));
    }

    let staged_new = stage_source(bundle)?;
    let verified = verify_root(&staged_new.root)?;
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

    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let upgrade_staging = fresh_staging_dir(parent, "upgrade-staging")?;
    let files_dir = upgrade_staging.join("files");
    std::fs::create_dir_all(&files_dir)
        .map_err(|e| io_error(format!("cannot create {}: {e}", files_dir.display())))?;

    let mut notes = Vec::new();
    let mut planned: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut added = 0usize;
    let mut changed = 0usize;
    let mut unchanged = 0usize;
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
                    let staged =
                        stage_manifest_entry(&staged_new.root, entry, &files_dir, planned.len())?;
                    planned.push((staged, dest));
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
            let staged = stage_manifest_entry(&staged_new.root, entry, &files_dir, planned.len())?;
            planned.push((staged, dest));
        }
        Ok(())
    })();
    if let Err(e) = prepare {
        let _ = std::fs::remove_dir_all(&upgrade_staging);
        return Err(e);
    }

    let mut removed = Vec::new();
    let mut removals: Vec<PathBuf> = Vec::new();
    if prefix_layout {
        if let Some(old) = &old_manifest {
            for old_entry in &old.files {
                if new_paths.contains(old_entry.path.as_str()) {
                    continue;
                }
                if !(old_entry.path.starts_with("bin/") || old_entry.path.starts_with("home/")) {
                    continue;
                }
                if old_entry.path == "home/journal.log" {
                    continue;
                }
                let dest = target.join(&old_entry.path);
                if let Ok(meta) = std::fs::symlink_metadata(&dest) {
                    if meta.file_type().is_symlink() || meta.is_file() {
                        removals.push(dest);
                        removed.push(old_entry.path.clone());
                    }
                }
            }
        }
    }

    let apply = (|| -> Result<(), TebakoError> {
        for (staged, dest) in &planned {
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| io_error(format!("cannot create {}: {e}", parent.display())))?;
            }
            if let Ok(meta) = std::fs::symlink_metadata(dest) {
                if meta.is_dir() && !meta.file_type().is_symlink() {
                    return Err(usage_error(format!(
                        "bundle upgrade refuses to replace directory {} — remove it manually and retry",
                        dest.display()
                    )));
                }
                remove_existing(dest)?;
            }
            std::fs::rename(staged, dest)
                .map_err(|e| io_error(format!("cannot install {}: {e}", dest.display())))?;
        }
        if prefix_layout {
            let manifest_src = staged_new.root.join(&manifest_rel);
            let manifest_dst = target.join(&manifest_rel);
            let tmp = target.join(format!(".{manifest_rel}.{}.tmp", std::process::id()));
            std::fs::copy(&manifest_src, &tmp)
                .map_err(|e| io_error(format!("cannot stage {}: {e}", tmp.display())))?;
            std::fs::rename(&tmp, &manifest_dst)
                .map_err(|e| io_error(format!("cannot update {}: {e}", manifest_dst.display())))?;
        }
        for dest in &removals {
            let _ = std::fs::remove_file(dest);
        }
        journal(
            &installed_home,
            &format!(
                "event=bundle-upgraded name={} version={} mode={} added={added} changed={changed} unchanged={unchanged} removed={} source={}",
                verified.descriptor.payload,
                verified.descriptor.version,
                if prefix_layout { "prefix" } else { "home" },
                removed.len(),
                bundle.display()
            ),
        );
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&upgrade_staging);
    apply?;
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
fn journal(home: &Path, line: &str) {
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
        let err = tebako_verify::archive::extract_tar_gz_safely(
            &archive,
            &dest,
            tebako_verify::archive::Symlinks::Allow,
        )
        .unwrap_err();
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
        let err = tebako_verify::archive::extract_tar_gz_safely(
            &archive,
            &dest,
            tebako_verify::archive::Symlinks::Allow,
        )
        .unwrap_err();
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
        let err = tebako_verify::archive::extract_tar_gz_safely(
            &archive,
            &dest,
            tebako_verify::archive::Symlinks::Allow,
        )
        .unwrap_err();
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
        let err = tebako_verify::archive::extract_tar_gz_safely(
            &archive,
            &dest,
            tebako_verify::archive::Symlinks::Allow,
        )
        .unwrap_err();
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
        tebako_verify::archive::extract_tar_gz_safely(
            &archive,
            &dest,
            tebako_verify::archive::Symlinks::Allow,
        )
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
