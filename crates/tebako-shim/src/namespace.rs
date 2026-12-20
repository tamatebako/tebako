//! The namespaced shim grammar and collision matrix (spec 07 §1a).
//!
//! The grammar itself is owned by `tpkg::shim_names` (the single owner,
//! spec 00 invariant 10); this module is the dispatcher's consumer of
//! it: name parsing/validation errors, the bare-namespace ownership scan
//! behind the bare-vs-bare conflict matrix, the payload-qualified
//! conflict policy verbs (`--keep` / `--replace` / `--as <name>`), and
//! the bare-vs-local `command -v` probe (PATH excluding the shim dir).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::config;
use crate::manifest::{self, Manifest};
use crate::{fail, ShimError, EX_TEBAKO_MANIFEST};

pub use tpkg::shim_names::ShimName;

/// How a bare-vs-bare conflict at shim install is resolved (spec 07 §1a).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ConflictPolicy {
    /// Named conflict error naming both origins/versions and the verbs.
    #[default]
    Fail,
    /// The standing shim stays; the newcomer's claim is skipped.
    Keep,
    /// The shim moves to the newcomer (journaled).
    Replace,
    /// The newcomer's primary is exposed under a user-chosen alias name
    /// instead (`--as <name>`).
    As(String),
}

/// Parse a shim name under the spec 07 §1a grammar; a malformed name is
/// the named error (never a guess).
pub fn parse_shim_name<'a>(name: &'a str, what: &str) -> Result<ShimName<'a>, ShimError> {
    tpkg::shim_names::parse(name).ok_or_else(|| {
        ShimError::new(
            EX_TEBAKO_MANIFEST,
            tpkg::shim_names::grammar_error(what, name),
        )
    })
}

/// Validate a bare (dot-free) primary/secondary name.
pub fn validate_bare_name(name: &str, what: &str) -> Result<(), ShimError> {
    if !tpkg::shim_names::is_valid_component(name) {
        return fail(
            EX_TEBAKO_MANIFEST,
            tpkg::shim_names::grammar_error(what, name),
        );
    }
    Ok(())
}

/// Validate a full shim name (primary or namespaced).
pub fn validate_shim_name(name: &str, what: &str) -> Result<(), ShimError> {
    if !tpkg::shim_names::is_valid_shim_name(name) {
        return fail(
            EX_TEBAKO_MANIFEST,
            tpkg::shim_names::grammar_error(what, name),
        );
    }
    Ok(())
}

/// One owner of a bare shim name in the flat namespace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BareOwner {
    /// An installed payload claims the name as its primary (or an
    /// author-marked-primary exposed name); the version is the installed
    /// record's.
    Payload { name: String, version: String },
    /// A user-tier alias holds the name.
    Alias { target: String },
    /// A runtime-own claim (spec 07 §10) holds the name.
    RuntimeOwn { engine: String },
}

impl std::fmt::Display for BareOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BareOwner::Payload { name, version } => write!(f, "payload \"{name}\" {version}"),
            BareOwner::Alias { target } => write!(f, "user alias (target {target})"),
            BareOwner::RuntimeOwn { engine } => write!(f, "runtime-own claim (engine {engine})"),
        }
    }
}

/// Every payload/alias owner of the bare name `name` across the store.
/// `exclude_payload` skips the incoming payload's own prior versions
/// (an upgrade is not a conflict).
pub fn bare_owners(
    home: &Path,
    name: &str,
    exclude_payload: Option<&str>,
) -> Result<Vec<BareOwner>, ShimError> {
    validate_bare_name(name, "shim name")?;
    let mut owners = Vec::new();
    let payloads_dir = home.join("payloads");
    if let Ok(rd) = std::fs::read_dir(&payloads_dir) {
        for entry in rd.flatten() {
            if !entry.path().is_dir() {
                continue;
            }
            let payload = entry.file_name().to_string_lossy().into_owned();
            if exclude_payload == Some(payload.as_str()) {
                continue;
            }
            let versions = crate::resolve::installed_versions(home, &payload).unwrap_or_default();
            for version in versions {
                let record = manifest::payload_record(home, &payload, &version);
                if let Ok(m) = Manifest::load(&record.manifest_mirror) {
                    if m.bare_claim_names().iter().any(|c| c == name) {
                        let owner = BareOwner::Payload {
                            name: payload.clone(),
                            version,
                        };
                        if !owners.contains(&owner) {
                            owners.push(owner);
                        }
                    }
                }
            }
        }
    }
    let aliases = config::load_aliases(home)?;
    if let Some(target) = aliases.get(name) {
        let self_bound = matches!(
            target,
            config::AliasTarget::Payload { payload, .. }
                if exclude_payload == Some(payload.as_str())
        );
        if !self_bound {
            owners.push(BareOwner::Alias {
                target: target.describe(),
            });
        }
    }
    // A recorded link owner (a bare secondary opt-in or a --replace
    // winner) is a bare-namespace claim too.
    if let Some(owner) = config::load_link_owners(home)?.get(name) {
        if exclude_payload != Some(owner.payload.as_str()) {
            let owner = BareOwner::Payload {
                name: owner.payload.clone(),
                version: owner.version.clone(),
            };
            if !owners.contains(&owner) {
                owners.push(owner);
            }
        }
    }
    Ok(owners)
}

/// Whether a runtime-own claim owns the bare name (the payload surface
/// wins such a name by spec 07 §10 — this is the probe for surfaces
/// where a user-tier alias / bare opt-in would collide with it).
pub fn runtime_own_owner(home: &Path, name: &str) -> Result<Option<BareOwner>, ShimError> {
    let claims = crate::runtime_own::load_claims(home)?;
    Ok(claims.get(name).map(|c| BareOwner::RuntimeOwn {
        engine: c.engine.clone(),
    }))
}

/// The named bare-vs-bare conflict message (spec 07 §1a): both payload
/// origins and versions, and the three resolution verbs.
pub fn conflict_message(
    name: &str,
    incoming_payload: &str,
    incoming_version: &str,
    owners: &[BareOwner],
) -> String {
    let standing = owners
        .iter()
        .map(|o| o.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "shim name \"{name}\" is already claimed by {standing} — incoming payload \"{incoming_payload}\" {incoming_version} conflicts in the bare namespace (spec 07 §1a)\n  resolve with: --keep (the standing shim stays), --replace (the shim moves to \"{incoming_payload}\", journaled), or --as <name> (expose the newcomer under a user-chosen name)"
    )
}

/// Where PATH already resolves `command` outside the shims dir, and the
/// order relation to the shims dir (spec 07 §1a's bare-vs-local probe).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostShadow {
    /// The shims dir leads the existing resolution — the new shim wins.
    Shadows(PathBuf),
    /// The existing resolution leads the shims dir — it wins today.
    Trails(PathBuf),
    /// The shims dir is not on PATH at all (install-shell is the fix).
    NotOnPath(PathBuf),
}

impl HostShadow {
    /// The pre-existing host path.
    pub fn existing(&self) -> &Path {
        match self {
            HostShadow::Shadows(p) | HostShadow::Trails(p) | HostShadow::NotOnPath(p) => p,
        }
    }
}

/// `command -v <name>` over `PATH` excluding the shim dir: the first
/// executable resolution outside the shims dir plus its order relation
/// (spec 07 §1a). `None` when no host binary stands.
pub fn host_resolution(
    env: &BTreeMap<String, String>,
    home: &Path,
    command: &str,
) -> Option<HostShadow> {
    let path_var = env
        .get("PATH")
        .or_else(|| env.get("Path"))
        .map(String::as_str)?;
    let shims = home.join("shims");
    let mut shims_rank = None;
    let mut found = None;
    for (rank, dir) in std::env::split_paths(path_var).enumerate() {
        if dir == shims {
            if shims_rank.is_none() {
                shims_rank = Some(rank);
            }
        } else if found.is_none() {
            found = executable_in(&dir, command).map(|exe| (rank, exe));
        }
        if shims_rank.is_some() && found.is_some() {
            break;
        }
    }
    let (rank, existing) = found?;
    Some(match shims_rank {
        Some(s) if s < rank => HostShadow::Shadows(existing),
        Some(_) => HostShadow::Trails(existing),
        None => HostShadow::NotOnPath(existing),
    })
}

/// `dir`'s executable spelling of `command`, when one stands: on POSIX a
/// regular file with any execute bit; on Windows the exact name first,
/// then each PATHEXT extension (the shell's own resolution order).
#[cfg(unix)]
fn executable_in(dir: &Path, command: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let candidate = dir.join(command);
    let meta = std::fs::metadata(&candidate).ok()?;
    (meta.is_file() && meta.permissions().mode() & 0o111 != 0).then_some(candidate)
}

/// Windows form of [`executable_in`].
#[cfg(windows)]
fn executable_in(dir: &Path, command: &str) -> Option<PathBuf> {
    let exact = dir.join(command);
    if exact.is_file() {
        return Some(exact);
    }
    let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
    for ext in exts.split(';').filter(|e| !e.is_empty()) {
        let candidate = dir.join(format!("{command}{}", ext.to_ascii_lowercase()));
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// The bare-vs-local warning body (spec 07 §1a): names the host binary,
/// the opt-out verb (`tebako shim hide <name>`), the namespaced
/// alternative when one exists, and PATH order as the ultimate lever.
pub fn local_shadow_note(
    env: &BTreeMap<String, String>,
    home: &Path,
    name: &str,
    namespaced: Option<&str>,
) -> Option<String> {
    let shadow = host_resolution(env, home, name)?;
    let relation = match &shadow {
        HostShadow::Shadows(_) => "the tebako shim now shadows it",
        HostShadow::Trails(_) => "the host binary still wins (the shims dir trails it on PATH)",
        HostShadow::NotOnPath(_) => {
            "the shims dir is not on PATH (run `tebako shim install-shell`)"
        }
    };
    let alternative = match namespaced {
        Some(ns) => format!("or use the namespaced form `{ns}` instead"),
        None => "or keep the payload's namespaced secondary commands instead".to_string(),
    };
    Some(format!(
        "command \"{name}\" already resolves to {} on your PATH outside the tebako shims dir — {relation}; opt out with `tebako shim hide {name}` (the claim stays dispatchable through `tebako run`), {alternative}, or reorder PATH",
        shadow.existing().display()
    ))
}
