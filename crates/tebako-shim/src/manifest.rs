//! The installed payload's manifest mirror (spec 03 §4 tier 3 — the
//! dispatcher resolves without opening every image):
//! `~/.tebako/payloads/<name>/<version>.manifest.yaml`.
//!
//! The mirror IS the unified payload manifest — [`tpkg::PayloadManifest`]
//! (spec 03, `schema/tpkg-manifest-v1.schema.json`), never a parallel
//! model: the installer (`tebako install`) writes the image's embedded
//! manifest verbatim-tier here (or synthesizes one from the registry's
//! tier-3 fields when the image carries none), and the dispatcher reads
//! exactly the fields spec 07 dispatch needs — `identity.name` /
//! `identity.version`, the app PROVIDES `entrypoints[]` (each with its
//! own `runtime_requirement`; `None` = zero-runtime native entrypoint,
//! spec 03 §2.2), and the DEPENDS `requires[]` edges. Constraint parsing
//! is the manifest model's (tpkg's [`tpkg::Constraint`] validates at
//! parse); the dispatcher only EVALUATES constraints ([`crate::versions`]).

use tpkg::{Entrypoint, PayloadKind, PayloadManifest, Provides, Requirement};

use crate::{ShimError, EX_TEBAKO_MANIFEST};

/// A dispatchable command: the app entrypoint / toolkit executable
/// view the dispatcher and installer consume (owned — the two source
/// shapes unify here).
#[derive(Debug, Clone)]
pub struct Dispatchable {
    pub name: String,
    pub path: String,
    pub args_default: Vec<String>,
    pub runtime_requirement: Option<tpkg::RuntimeRequirements>,
    /// The payload's default PATH exposure (spec 03 §2.2 `active`):
    /// install links only active dispatchables; an inactive one is still
    /// declared — `tebako shim enable <name>` links it on demand.
    pub active: bool,
}

/// One default PATH exposure of a payload (spec 07 §1a): the shim name
/// the payload claims (a bare primary, or the namespaced
/// `<primary>.<secondary>` form of a secondary entrypoint) and the
/// declared entrypoint it dispatches to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExposedCommand {
    /// The shim name registered on PATH (`primary` or
    /// `primary.secondary`).
    pub shim_name: String,
    /// The declared entrypoint/executable name within the payload.
    pub entry: String,
    /// The payload author's default PATH exposure (`active:`).
    pub active: bool,
    /// True for a bare primary exposure; false for a namespaced
    /// secondary.
    pub primary: bool,
}

/// The dispatcher-visible half of an installed payload record: the parsed
/// manifest mirror. Wraps the unified model to keep the shim's named
/// errors (a missing/corrupt mirror points at `tebako-shim doctor`).
#[derive(Debug, Clone)]
pub struct Manifest {
    inner: PayloadManifest,
}

impl Manifest {
    pub fn parse(yaml: &str, source: &std::path::Path) -> Result<Manifest, ShimError> {
        let inner = PayloadManifest::from_yaml(yaml).map_err(|e| {
            ShimError::new(
                EX_TEBAKO_MANIFEST,
                format!(
                    "corrupt payload manifest mirror {} ({e}) — the installed payload record is incomplete or damaged; run `tebako-shim doctor`",
                    source.display()
                ),
            )
        })?;
        Ok(Manifest { inner })
    }

    pub fn entrypoint(&self, name: &str) -> Option<Dispatchable> {
        self.dispatchables().into_iter().find(|d| d.name == name)
    }

    /// The payload's min-runtime floor (spec 03 §2.9, schema_minor 15,
    /// tebako#666), if declared — runtime resolution discards cached
    /// runtimes below it and fetches instead.
    pub fn min_runtime_tebako(&self) -> Option<&str> {
        self.inner.min_runtime_tebako.as_deref()
    }

    /// The payload's runtime env-image profile (spec 03 §2.11, schema
    /// minor 22): the declared `runtime_profile`, else `full`. Read
    /// through the one model (tpkg::PayloadManifest::runtime_profile) —
    /// the dispatcher never re-derives it.
    pub fn runtime_profile(&self) -> crate::runtime::RuntimeProfile {
        self.inner.runtime_profile()
    }

    /// The dispatchable commands of this payload: app PROVIDES
    /// entrypoints ∪ toolkit PROVIDES executables (a toolkit executable
    /// is a native, zero-runtime command — never a runtime_requirement).
    /// Data/runtime kinds provide no commands.
    pub fn dispatchables(&self) -> Vec<Dispatchable> {
        match &self.inner.provides {
            Provides::App(app) => app
                .entrypoints
                .iter()
                .map(|e| Dispatchable {
                    name: e.name.clone(),
                    path: e.path.clone(),
                    args_default: e.args_default.clone(),
                    runtime_requirement: e.runtime_requirement.clone(),
                    active: e.is_active(),
                })
                .collect(),
            Provides::Toolkit(tk) => tk
                .executables
                .iter()
                .map(|e| Dispatchable {
                    name: e.name.clone(),
                    path: e.path.clone(),
                    args_default: Vec::new(),
                    runtime_requirement: None,
                    active: true,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    pub fn load(path: &std::path::Path) -> Result<Manifest, ShimError> {
        let text = std::fs::read_to_string(path).map_err(|_| {
            ShimError::new(
                EX_TEBAKO_MANIFEST,
                format!(
                    "installed payload record is missing its manifest mirror {} — the record is incomplete; run `tebako-shim doctor`",
                    path.display()
                ),
            )
        })?;
        Manifest::parse(&text, path)
    }

    /// Wrap the unified manifest (the installer's half — embedded or
    /// synthesized).
    pub fn from_payload_manifest(inner: PayloadManifest) -> Manifest {
        Manifest { inner }
    }

    /// The unified manifest itself (the registry/publish surfaces need
    /// fields beyond the dispatch minimum).
    pub fn payload_manifest(&self) -> &PayloadManifest {
        &self.inner
    }

    pub fn name(&self) -> &str {
        &self.inner.identity.name
    }

    pub fn version(&self) -> &str {
        &self.inner.identity.version
    }

    pub fn kind(&self) -> PayloadKind {
        self.inner.identity.kind
    }

    /// The app PROVIDES entrypoints (empty for non-app kinds — the
    /// unified command view is [`Manifest::dispatchables`]).
    pub fn entrypoints(&self) -> &[Entrypoint] {
        match &self.inner.provides {
            Provides::App(app) => &app.entrypoints,
            _ => &[],
        }
    }

    /// One app entrypoint's declared parameters (spec 03 §2.2, additive —
    /// schema_minor 22): the ONE declaration of the tool's call surface
    /// the MCP gateway derives its schema and argv binding from (spec 46
    /// §3.5).
    pub fn entrypoint_params(&self, name: &str) -> &[tpkg::EntrypointParam] {
        match &self.inner.provides {
            Provides::App(app) => app
                .entrypoints
                .iter()
                .find(|e| e.name == name)
                .map(|e| e.params.as_slice())
                .unwrap_or(&[]),
            _ => &[],
        }
    }

    /// The payload's primary shim name (spec 07 §1a: the payload's first
    /// entrypoint, `entries[0]`; for a toolkit, its first executable).
    /// `None` for payloads that declare no commands.
    pub fn primary_shim_name(&self) -> Option<String> {
        match &self.inner.provides {
            Provides::App(app) => app.entrypoints.first().map(|e| e.name.clone()),
            Provides::Toolkit(tk) => tk.executables.first().map(|e| e.name.clone()),
            _ => None,
        }
    }

    /// Whether `name` is a declared SECONDARY entrypoint (spec 07 §1a:
    /// an entrypoint after the primary `entries[0]` — the only names a
    /// namespaced `<primary>.<secondary>` form may select).
    pub fn is_secondary_entrypoint(&self, name: &str) -> bool {
        match &self.inner.provides {
            Provides::App(app) => app.entrypoints.iter().skip(1).any(|e| e.name == name),
            Provides::Toolkit(tk) => tk.executables.iter().skip(1).any(|e| e.name == name),
            _ => false,
        }
    }

    /// The payload's own default exposures (spec 07 §1a): the first
    /// entrypoint (or toolkit executable) is exposed bare; every later
    /// entrypoint is exposed exactly once, namespaced
    /// `<primary>.<secondary>`.
    pub fn entry_exposures(&self) -> Vec<ExposedCommand> {
        match &self.inner.provides {
            Provides::App(app) => {
                let Some(primary) = app.entrypoints.first().map(|e| e.name.clone()) else {
                    return Vec::new();
                };
                app.entrypoints
                    .iter()
                    .enumerate()
                    .filter(|(i, ep)| {
                        // spec 07 §1a (consumer compatibility): a legacy
                        // dot-bearing secondary from an older press stays
                        // dispatchable via `tebako run <payload>:<name>`
                        // but never becomes a shim — its name would read
                        // as a namespace split.
                        *i == 0 || tpkg::shim_names::is_valid_component(&ep.name)
                    })
                    .map(|(i, ep)| ExposedCommand {
                        shim_name: if i == 0 {
                            ep.name.clone()
                        } else {
                            format!("{primary}.{}", ep.name)
                        },
                        entry: ep.name.clone(),
                        active: ep.is_active(),
                        primary: i == 0,
                    })
                    .collect()
            }
            Provides::Toolkit(tk) => {
                let Some(primary) = tk.executables.first().map(|e| e.name.clone()) else {
                    return Vec::new();
                };
                tk.executables
                    .iter()
                    .enumerate()
                    .filter(|(i, exe)| *i == 0 || tpkg::shim_names::is_valid_component(&exe.name))
                    .map(|(i, exe)| ExposedCommand {
                        shim_name: if i == 0 {
                            exe.name.clone()
                        } else {
                            format!("{primary}.{}", exe.name)
                        },
                        entry: exe.name.clone(),
                        active: true,
                        primary: i == 0,
                    })
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    /// The spawn-surface exposures this payload declares through its
    /// `requires[].expose` lists (spec 30 §1/§3, spec 32 §1): names in
    /// `expose_primary` are exposed bare; every other exposed name is
    /// namespaced under this payload's primary shim name (or its payload
    /// name when it declares no command of its own). `active` here is
    /// the manifest-level default (the install path refines it from the
    /// provider's entrypoint `active:` flag).
    pub fn expose_exposures(&self) -> Vec<ExposedCommand> {
        let primary = self
            .primary_shim_name()
            .unwrap_or_else(|| self.name().to_string());
        let host = tpkg::Platform::host();
        let mut out = Vec::new();
        for req in self.requires() {
            if !req.covers_host(host) {
                continue;
            }
            let primaries = req.expose_primary_names();
            for name in req.exposed_names() {
                let is_primary = primaries.iter().any(|p| p == name);
                out.push(ExposedCommand {
                    shim_name: if is_primary {
                        name.clone()
                    } else {
                        format!("{primary}.{name}")
                    },
                    entry: name.clone(),
                    active: true,
                    primary: is_primary,
                });
            }
        }
        out
    }

    /// Whether `name` is an author-marked-primary exposed name on a
    /// spawn-carrying edge covering this host (`expose_primary:`, spec
    /// 07 §1a + spec 30 §3).
    pub fn expose_primary_names_for(&self, name: &str) -> bool {
        let host = tpkg::Platform::host();
        self.requires().iter().any(|r| {
            r.covers_host(host)
                && r.exposed_names().iter().any(|e| e == name)
                && r.expose_primary_names().iter().any(|e| e == name)
        })
    }

    /// Every bare name this payload claims in the flat namespace (spec
    /// 07 §1a's collision matrix): its primary shim name plus the
    /// author-marked-primary exposed names (`expose_primary`). Used by
    /// the bare-vs-bare collision check.
    pub fn bare_claim_names(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(primary) = self.primary_shim_name() {
            out.push(primary);
        }
        let host = tpkg::Platform::host();
        for req in self.requires() {
            if !req.covers_host(host) {
                continue;
            }
            for name in req.expose_primary_names() {
                if !out.contains(name) {
                    out.push(name.clone());
                }
            }
        }
        out
    }

    /// Every shim name a payload could hold (defaults, bare opt-ins,
    /// legacy bare secondaries, expose names) — the uninstall sweep.
    pub fn all_shim_name_candidates(&self) -> Vec<String> {
        let mut out = std::collections::BTreeSet::new();
        for d in self.dispatchables() {
            out.insert(d.name.clone());
        }
        for e in self.entry_exposures() {
            out.insert(e.shim_name);
        }
        let primary = self
            .primary_shim_name()
            .unwrap_or_else(|| self.name().to_string());
        for req in self.requires() {
            for name in req.exposed_names() {
                out.insert(name.clone());
                out.insert(format!("{primary}.{name}"));
            }
            for name in req.expose_primary_names() {
                out.insert(name.clone());
            }
        }
        out.into_iter().collect()
    }

    /// The DEPENDS edges (spec 03 §2.3).
    pub fn requires(&self) -> &[Requirement] {
        &self.inner.requires
    }

    /// The home-layout annotation (`identity.annotations.home` — the
    /// runtime-neutral key; the shipped `java_home` spelling reads as
    /// its alias, #548 — spec 03's free-form annotations): a payload
    /// whose root IS a runtime home (a JRE — its bin/java probes
    /// lib/jvm.cfg relative to its own real path) materializes WHOLE at
    /// install; the exec-closure walk only ever sees linked binaries,
    /// never the home's data files (the openjdk jvm.cfg miss,
    /// dogfood-found). Kind-agnostic (spec 22 §6): an
    /// unpatched-interpreter payload whose entries derive sibling paths
    /// from `__dir__` declares it too, the value the mount-relative home
    /// dir.
    pub fn home_layout(&self) -> Option<&str> {
        self.inner
            .identity
            .annotations
            .get("home")
            .or_else(|| self.inner.identity.annotations.get("java_home"))
            .and_then(|v| v.as_str())
    }

    /// The payload's declared host-access request (spec 08 §4 — the app
    /// PROVIDES `capabilities.host`; the dispatcher composes it with the
    /// user's tightening flags, spec 08 §2).
    pub fn host_jail(&self) -> Option<&tpkg::HostJail> {
        match &self.inner.provides {
            Provides::App(app) => app.capabilities.host.as_ref(),
            _ => None,
        }
    }

    /// Write the manifest mirror (the installer's half of the payload
    /// record): tmp + rename, like every cache-managed file. The manifest
    /// is re-validated on the way out (`to_yaml`).
    pub fn save(&self, path: &std::path::Path) -> Result<(), ShimError> {
        let text = self.inner.to_yaml().map_err(|e| {
            ShimError::new(
                EX_TEBAKO_MANIFEST,
                format!("cannot serialize the manifest mirror: {e}"),
            )
        })?;
        let dir = path.parent().ok_or_else(|| {
            ShimError::new(
                crate::EX_TEBAKO_IO,
                format!("{} has no parent directory", path.display()),
            )
        })?;
        std::fs::create_dir_all(dir).map_err(|e| {
            ShimError::new(
                crate::EX_TEBAKO_IO,
                format!("cannot create {}: {e}", dir.display()),
            )
        })?;
        let tmp = dir.join(format!(
            ".{}.{}.tmp",
            path.file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default(),
            std::process::id()
        ));
        std::fs::write(&tmp, text).map_err(|e| {
            ShimError::new(
                crate::EX_TEBAKO_IO,
                format!("cannot write {}: {e}", tmp.display()),
            )
        })?;
        std::fs::rename(&tmp, path).map_err(|e| {
            ShimError::new(
                crate::EX_TEBAKO_IO,
                format!("cannot install {}: {e}", path.display()),
            )
        })
    }
}

/// The name/form of a payload's versioned files inside
/// `~/.tebako/payloads/<name>/`.
#[derive(Debug)]
pub struct PayloadRecord {
    pub image: std::path::PathBuf,
    pub sha_marker: std::path::PathBuf,
    pub manifest_mirror: std::path::PathBuf,
    /// The zero-runtime materialization tree (`<version>.tree/`):
    /// install-time extraction of native entrypoints + their exec
    /// closure (spec 07 §2 — a run never materializes).
    pub tree: std::path::PathBuf,
}

pub fn payload_record(home: &std::path::Path, name: &str, version: &str) -> PayloadRecord {
    // The path grammar is tpkg::payload_store's (the SSOT — invariant 10).
    PayloadRecord {
        image: tpkg::payload_store::image_path(home, name, version),
        sha_marker: tpkg::payload_store::sha_marker_path(home, name, version),
        manifest_mirror: tpkg::payload_store::manifest_mirror_path(home, name, version),
        tree: tpkg::payload_store::tree_path(home, name, version),
    }
}

impl PayloadRecord {
    pub fn installed(&self) -> bool {
        self.image.is_file()
    }
}

/// Reject names/versions that would escape the cache layout (they become
/// path components). The grammar is `tpkg::payload_store`'s (the SSOT).
pub fn check_path_component(what: &str, value: &str) -> Result<(), ShimError> {
    tpkg::payload_store::check_component(what, value)
        .map_err(|e| ShimError::new(EX_TEBAKO_MANIFEST, e))
}
