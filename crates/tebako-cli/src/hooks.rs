//! Ecosystem delegation hooks (spec 16 §3.9, tebako#1463): the user's own
//! ecosystem command form, delegated into a payload.
//!
//! A user with an existing Ruby/Python/Node lockfile should not have to
//! learn a new command grammar to run their payload: the hook borrows the
//! ecosystem's own word —
//!
//! ```text
//! tebako bundle exec <payload> [--] [<args>...]   # ruby
//! tebako uv [run] <payload> [--] [<args>...]      # python (uv)
//! tebako pip <payload> [--] [<args>...]           # python (pip)
//! tebako npm <payload> [--] [<args>...]           # node (npm)
//! tebako npx <payload> [--] [<args>...]           # node (npx)
//! ```
//!
//! and the single explicit spelling `tebako exec --bundle|--uv|--pip|--npm|--npx
//! <payload>` is the same engine (the four top-level verbs are aliases).
//!
//! What a hook composes is the payload's own dispatch plan (the shim's
//! plan: runtime pair + payload mounts + spawn lock + jail + interp env —
//! [`tebako_shim::dispatch::hook_plan`]) with ONE delegation overlay:
//!
//! - **bundle** (ruby): the payload's primary entrypoint runs with the
//!   payload's own lockfile bound — `BUNDLE_GEMFILE` and `BUNDLE_PATH`
//!   pinned to the payload's in-image app root (`<mount>/local/Gemfile`,
//!   `<mount>/local/vendor/bundle`), never the host's, and a leading
//!   `exec` word is consumed (`tebako bundle exec app -- rake test` runs
//!   the payload entrypoint with `rake test` as its args).
//! - **uv / pip / npm / npx**: the runtime env image's own tool runs by
//!   its bare runtime-own entry name (spec 17 §1's bare-name rule) with
//!   the payload mounted — the payload's own tool inside its own runtime,
//!   never the host's. Args ride verbatim.
//!
//! The project gate is the press's own detector ([`crate::detect`]): the
//! project directory (`--project`, default cwd) must be the manager's
//! ecosystem and carry the manager's own lockfile. A missing lockfile or a
//! lockfile of a manager this release does not consume is a NAMED refusal
//! (`EX_TEBAKO_HOOK`, 86); the payload's runtime resolution keeps the
//! loader's named codes (a missing runtime is `EX_TEBAKO_UNAVAILABLE`, 69).

use std::path::{Path, PathBuf};

use tebako_shim::dispatch::{self, ExecPlan, JailFlags};
use tebako_shim::resolve;
use tebako_shim::Ctx;

use crate::detect::{self, ProjectKind};
use crate::error::TebakoError;

/// The hook refusal class (spec 06 §4 row 86).
pub const EX_HOOK: i32 = tpkg::EX_TEBAKO_HOOK;
/// The usage-error class (spec 07 §7 — the malformed-reference row).
const EX_USAGE: i32 = 64;

pub const USAGE: &str = "usage: tebako exec (--bundle|--uv|--pip|--npm|--npx) <payload> [--project <dir>] [--jail <spec>] [--mount <host:mount:ro|rw>]... [--no-host] [--plan] [--] [<args>...]\n       tebako bundle exec <payload> [...] | tebako uv run <payload> [...] | tebako pip <payload> [...] | tebako npm <payload> [...] | tebako npx <payload> [...]";

/// The delegated package manager (one per ecosystem command form).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookManager {
    /// ruby: the payload's own entrypoint, its lockfile-bound gems pinned.
    Bundle,
    /// python: the runtime env image's own `uv`.
    Uv,
    /// python: the runtime env image's own `pip`.
    Pip,
    /// node: the runtime env image's own `npm`.
    Npm,
    /// node: the runtime env image's own `npx`.
    Npx,
}

impl HookManager {
    pub fn parse(name: &str) -> Option<HookManager> {
        match name {
            "bundle" => Some(HookManager::Bundle),
            "uv" => Some(HookManager::Uv),
            "pip" => Some(HookManager::Pip),
            "npm" => Some(HookManager::Npm),
            "npx" => Some(HookManager::Npx),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            HookManager::Bundle => "bundle",
            HookManager::Uv => "uv",
            HookManager::Pip => "pip",
            HookManager::Npm => "npm",
            HookManager::Npx => "npx",
        }
    }

    /// The ecosystem the hook's project must be.
    pub fn ecosystem(self) -> ProjectKind {
        match self {
            HookManager::Bundle => ProjectKind::Ruby,
            HookManager::Uv | HookManager::Pip => ProjectKind::Python,
            HookManager::Npm | HookManager::Npx => ProjectKind::Node,
        }
    }

    /// The lockfile the project directory must carry for this manager.
    pub fn lockfile(self) -> &'static str {
        match self {
            HookManager::Bundle => "Gemfile.lock",
            HookManager::Uv => "uv.lock",
            HookManager::Pip => "requirements.txt",
            HookManager::Npm | HookManager::Npx => "package-lock.json",
        }
    }

    /// The delegated command: `None` = the payload's own primary entrypoint
    /// (the ruby lockfile-bound app); `Some(tool)` = the runtime env
    /// image's own tool, addressed by its bare runtime-own name.
    pub fn runtime_tool(self) -> Option<&'static str> {
        match self {
            HookManager::Bundle => None,
            HookManager::Uv => Some("uv"),
            HookManager::Pip => Some("pip"),
            HookManager::Npm => Some("npm"),
            HookManager::Npx => Some("npx"),
        }
    }
}

/// The parsed hook argv.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookArgs {
    pub manager: HookManager,
    /// The installed payload the hook delegates into.
    pub payload: String,
    /// The project directory the lockfile gate reads (`--project`).
    pub project: Option<PathBuf>,
    /// The dispatcher's jail tightening flags (spec 08 §2).
    pub flags: JailFlags,
    /// `--plan`: print the composed plan and exit (no exec).
    pub plan_only: bool,
    /// The delegated command's args, verbatim.
    pub args: Vec<String>,
}

/// Parse a hook argv. `manager` is `Some` for the alias verbs (`tebako pip
/// …`, `tebako bundle exec …`), `None` for `tebako exec --<manager>` (the
/// manager flag is then required). Usage errors name the offending token.
pub fn parse_hook_args(manager: Option<HookManager>, args: &[String]) -> Result<HookArgs, String> {
    let mut manager = manager;
    let mut payload: Option<String> = None;
    let mut project: Option<PathBuf> = None;
    let mut flags = JailFlags::default();
    let mut plan_only = false;
    let mut delegated: Vec<String> = Vec::new();
    let mut i = 0;
    // The alias verbs own their manager word: `tebako uv run …` consumes
    // the `run` subcommand; `tebako bundle exec …` is the manager itself.
    if let Some(m) = manager {
        if m == HookManager::Uv && args.first().map(String::as_str) == Some("run") {
            i = 1;
        }
    }
    while i < args.len() {
        let arg = &args[i];
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (arg.as_str(), None),
        };
        let value_of = |i: &mut usize| -> Result<String, String> {
            if let Some(v) = &inline {
                return Ok(v.clone());
            }
            *i += 1;
            args.get(*i)
                .cloned()
                .ok_or_else(|| format!("option '{flag}' requires a value"))
        };
        match flag {
            "--" => {
                // Everything after `--` is the delegated command's: the
                // first token is the payload when none was named yet.
                let rest = &args[i + 1..];
                if payload.is_none() {
                    let Some(first) = rest.first() else {
                        return Err("the hook needs a payload name".to_string());
                    };
                    payload = Some(first.clone());
                    delegated.extend_from_slice(&rest[1..]);
                } else {
                    delegated.extend_from_slice(rest);
                }
                break;
            }
            "--bundle" | "--uv" | "--pip" | "--npm" | "--npx" => {
                if inline.is_some() {
                    return Err(format!("option '{flag}' takes no value"));
                }
                let picked = HookManager::parse(flag.trim_start_matches("--"))
                    .expect("the match arm names a manager");
                if let Some(existing) = manager {
                    return Err(format!(
                        "options --{} and --{} name two managers — pick one",
                        existing.name(),
                        picked.name()
                    ));
                }
                manager = Some(picked);
            }
            "--project" => project = Some(PathBuf::from(value_of(&mut i)?)),
            "--jail" => flags.jail = Some(value_of(&mut i)?),
            "--mount" => flags.mounts.push(value_of(&mut i)?),
            "--no-host" => {
                if inline.is_some() {
                    return Err("option '--no-host' takes no value".to_string());
                }
                flags.no_host = true;
            }
            "--airgap" => {
                if inline.is_some() {
                    return Err("option '--airgap' takes no value".to_string());
                }
                flags.airgap = true;
            }
            "--plan" => {
                if inline.is_some() {
                    return Err("option '--plan' takes no value".to_string());
                }
                plan_only = true;
            }
            _ if flag.starts_with("--") => {
                return Err(format!(
                    "unknown hook option '{flag}' (hook flags ride before `--`; delegated args ride after `--`)"
                ));
            }
            _ => {
                if payload.is_none() {
                    payload = Some(arg.clone());
                } else {
                    // The second positional starts the delegated command's
                    // args: everything from here rides verbatim.
                    delegated.extend_from_slice(&args[i..]);
                    break;
                }
            }
        }
        i += 1;
    }
    let Some(manager) = manager else {
        return Err("a hook manager is required".to_string());
    };
    let Some(payload) = payload else {
        return Err(format!(
            "tebako exec --{}: the payload name is required",
            manager.name()
        ));
    };
    Ok(HookArgs {
        manager,
        payload,
        project,
        flags,
        plan_only,
        args: delegated,
    })
}

/// The hook's delegation overlay: what the hook adds on top of the
/// payload's dispatch plan. Pure — the tests assert the exact values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delegation {
    /// The delegated entry token: `None` = the payload's primary entrypoint
    /// (ruby); `Some(tool)` = the runtime env image's own tool.
    pub tool: Option<&'static str>,
    /// The args handed to the entry (the `bundle exec` word consumed).
    pub args: Vec<String>,
    /// Env rows the hook pins on top of the plan.
    pub env: Vec<(String, String)>,
}

/// Join a VFS mount point and an in-image relative path (`/` + `local/…`
/// = `/local/…`).
fn mount_path(mount: &str, relative: &str) -> String {
    let base = mount.trim_end_matches('/');
    format!("{base}/{relative}")
}

/// Compose the delegation overlay for `manager` against the payload's
/// first mount (the app payload's mount point).
pub fn delegate(manager: HookManager, payload_mount: &str, args: &[String]) -> Delegation {
    let mut args: Vec<String> = args.to_vec();
    let mut env: Vec<(String, String)> = Vec::new();
    if manager == HookManager::Bundle {
        // `bundle exec <cmd> <args…>` ≡ the payload's entrypoint with
        // `<cmd> <args…>` as its args: the `exec` word is bundler's
        // delegation keyword, never a payload arg.
        if args.first().map(String::as_str) == Some("exec") {
            args.remove(0);
        }
        // The payload's OWN lockfile, never the host's: the press stages
        // the Gemfile project at `<mount>/local` and pins the bundle path
        // beside it (deploy.rs's `vendor/bundle` rule).
        env.push((
            "BUNDLE_GEMFILE".to_string(),
            mount_path(payload_mount, "local/Gemfile"),
        ));
        env.push((
            "BUNDLE_PATH".to_string(),
            mount_path(payload_mount, "local/vendor/bundle"),
        ));
    }
    Delegation {
        tool: manager.runtime_tool(),
        args,
        env,
    }
}

/// The hook's project gate: the project directory must be the manager's
/// ecosystem, locked with the manager's own lockfile. Refusals are named
/// (`EX_TEBAKO_HOOK`): a missing lockfile, an unsupported manager, or a
/// directory that is not the manager's project. Returns the lockfile the
/// project carried.
pub fn validate_project(manager: HookManager, dir: &Path) -> Result<String, TebakoError> {
    let prefix = format!("tebako exec --{}", manager.name());
    let plan =
        detect::detect(dir).map_err(|msg| TebakoError::new(format!("{prefix}: {msg}"), EX_HOOK))?;
    if plan.kind != manager.ecosystem() {
        return Err(TebakoError::new(
            format!(
                "{prefix}: {} is a {} project (marker: {}), not a {} project — the --{} hook delegates into a {} payload (the managers are: bundle for ruby, pip/uv for python, npm/npx for node)",
                dir.display(),
                plan.kind.as_str(),
                marker_of(plan.kind),
                manager.ecosystem().as_str(),
                manager.name(),
                manager.ecosystem().as_str()
            ),
            EX_HOOK,
        ));
    }
    let expected = manager.lockfile();
    match plan.lockfile.as_deref() {
        Some(found) if found == expected => Ok(expected.to_string()),
        Some(found) => {
            let owner = detect::lockfile_manager(found)
                .map(|m| format!(" ({m})"))
                .unwrap_or_default();
            Err(TebakoError::new(
                format!(
                    "{prefix}: {} is locked with {found}{owner}; the --{} hook requires {expected} — the hook binds the payload's lockfile-locked closure, and this release consumes {expected} for the {} press",
                    dir.display(),
                    manager.name(),
                    manager.ecosystem().as_str()
                ),
                EX_HOOK,
            ))
        }
        None => Err(TebakoError::new(
            format!(
                "{prefix}: {} holds no {expected} — the --{} hook binds the payload's lockfile-locked closure; commit {expected} and press again",
                dir.display(),
                manager.name()
            ),
            EX_HOOK,
        )),
    }
}

fn marker_of(kind: ProjectKind) -> &'static str {
    match kind {
        ProjectKind::Ruby => "Gemfile",
        ProjectKind::Node => "package.json",
        ProjectKind::Python => "pyproject.toml",
    }
}

fn map_shim(e: tebako_shim::ShimError) -> TebakoError {
    TebakoError::new(e.message, i32::from(e.code))
}

/// The hook's composed product: the payload's dispatch plan plus the
/// delegation overlay applied.
pub struct HookExecution {
    pub args: HookArgs,
    pub payload_name: String,
    pub version: String,
    pub entry: String,
    pub plan: ExecPlan,
}

impl HookExecution {
    /// The stable `--plan` rendering: `program=…`, `arg=…` per argv element
    /// (index order), `env=KEY=VALUE`.
    pub fn render_plan(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "hook={} payload={}@{}\n",
            self.args.manager.name(),
            self.payload_name,
            self.version
        ));
        out.push_str(&format!("entry={}\n", self.entry));
        out.push_str(&format!("program={}\n", self.plan.program.display()));
        for arg in &self.plan.argv {
            out.push_str(&format!("arg={arg}\n"));
        }
        for (k, v) in &self.plan.env {
            out.push_str(&format!("env={k}={v}\n"));
        }
        out
    }
}

/// Compose the hook's execution plan from `parsed`: the project gate, the
/// payload resolution, the delegation overlay and the payload's own
/// dispatch plan. `allow_download` is `false` for `--plan` (cache-only,
/// the `tebako which` rule).
pub fn compose_hook(
    parsed: &HookArgs,
    ctx: &Ctx,
    allow_download: bool,
) -> Result<HookExecution, TebakoError> {
    let project_dir = parsed.project.clone().unwrap_or_else(|| ctx.cwd.clone());
    validate_project(parsed.manager, &project_dir)?;
    let res = resolve::resolve_payload(&parsed.payload, ctx).map_err(map_shim)?;
    let primary = res
        .manifest
        .entrypoints()
        .iter()
        .find(|e| e.is_active())
        .or_else(|| res.manifest.entrypoints().first())
        .ok_or_else(|| {
            TebakoError::new(
                format!(
                    "tebako exec --{}: payload \"{}\" {} declares no entrypoint — an ecosystem hook delegates through the payload's own runtime",
                    parsed.manager.name(),
                    res.payload_name,
                    res.version
                ),
                EX_HOOK,
            )
        })?;
    if primary.runtime_requirement.is_none() {
        return Err(TebakoError::new(
            format!(
                "tebako exec --{}: payload \"{}\" {} is a zero-runtime payload (its entrypoint \"{}\" declares no runtime_requirement) — the --{} hook delegates into the payload's runtime",
                parsed.manager.name(),
                res.payload_name,
                res.version,
                primary.name,
                parsed.manager.name()
            ),
            EX_HOOK,
        ));
    }
    let mounts = dispatch::compose_mounts(&res, ctx).map_err(map_shim)?;
    let payload_mount = mounts
        .first()
        .map(|m| m.mount.clone())
        .unwrap_or_else(|| "/".to_string());
    let delegation = delegate(parsed.manager, &payload_mount, &parsed.args);
    let jail_env =
        dispatch::compose_jail_env(&res, &parsed.flags, &delegation.args, ctx).map_err(map_shim)?;
    let entry_token = match delegation.tool {
        Some(tool) => tool.to_string(),
        None => primary.name.clone(),
    };
    let mut plan = dispatch::hook_plan(
        &res,
        &entry_token,
        &delegation.args,
        ctx,
        allow_download,
        jail_env,
    )
    .map_err(map_shim)?;
    for (key, value) in delegation.env {
        if let Some(slot) = plan.env.iter_mut().find(|(k, _)| *k == key) {
            slot.1 = value;
        } else {
            plan.env.push((key, value));
        }
    }
    Ok(HookExecution {
        args: parsed.clone(),
        payload_name: res.payload_name,
        version: res.version,
        entry: entry_token,
        plan,
    })
}

/// The CLI entry: parse, compose, and (unless `--plan`) exec the plan.
/// Never returns on success on unix (the runtime replaces the process).
pub fn run(manager: Option<HookManager>, argv: &[String]) -> Result<(), TebakoError> {
    let parsed = parse_hook_args(manager, argv)
        .map_err(|msg| TebakoError::new(format!("{msg}\n{USAGE}"), EX_USAGE))?;
    let ctx = Ctx::from_env().map_err(map_shim)?;
    let execution = compose_hook(&parsed, &ctx, !parsed.plan_only)?;
    if parsed.plan_only {
        print!("{}", execution.render_plan());
        return Ok(());
    }
    crate::install::journal(
        &ctx.home,
        &format!(
            "event=ecosystem-hook manager={} payload={}@{} entry={}",
            parsed.manager.name(),
            execution.payload_name,
            execution.version,
            execution.entry
        ),
    );
    Err(map_shim(dispatch::exec(&execution.plan)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_bundle_hook_binds_the_payloads_own_lockfile_and_consumes_exec() {
        let d = delegate(HookManager::Bundle, "/", &args(&["exec", "rake", "test"]));
        assert_eq!(d.tool, None);
        assert_eq!(d.args, args(&["rake", "test"]));
        assert_eq!(
            d.env,
            vec![
                ("BUNDLE_GEMFILE".to_string(), "/local/Gemfile".to_string()),
                (
                    "BUNDLE_PATH".to_string(),
                    "/local/vendor/bundle".to_string()
                ),
            ]
        );
    }

    #[test]
    fn the_bundle_hook_follows_the_payload_mount_point() {
        let d = delegate(HookManager::Bundle, "/app", &args(&["rake"]));
        assert_eq!(d.args, args(&["rake"]));
        assert_eq!(
            d.env[0],
            (
                "BUNDLE_GEMFILE".to_string(),
                "/app/local/Gemfile".to_string()
            )
        );
        assert_eq!(
            d.env[1],
            (
                "BUNDLE_PATH".to_string(),
                "/app/local/vendor/bundle".to_string()
            )
        );
    }

    #[test]
    fn the_runtime_tool_hooks_delegate_bare_names_with_args_verbatim() {
        for (manager, tool) in [
            (HookManager::Uv, "uv"),
            (HookManager::Pip, "pip"),
            (HookManager::Npm, "npm"),
            (HookManager::Npx, "npx"),
        ] {
            let d = delegate(manager, "/", &args(&["run", "--", "build"]));
            assert_eq!(d.tool, Some(tool), "{}", manager.name());
            assert_eq!(d.args, args(&["run", "--", "build"]));
            assert!(d.env.is_empty(), "{}", manager.name());
        }
    }

    #[test]
    fn exec_parses_the_manager_flag_payload_and_delegated_args() {
        let parsed = parse_hook_args(
            None,
            &args(&[
                "--bundle",
                "myapp",
                "--project",
                "/tmp/p",
                "--jail",
                "deny",
                "--",
                "rake",
                "test",
            ]),
        )
        .unwrap();
        assert_eq!(parsed.manager, HookManager::Bundle);
        assert_eq!(parsed.payload, "myapp");
        assert_eq!(parsed.project, Some(PathBuf::from("/tmp/p")));
        assert_eq!(parsed.flags.jail.as_deref(), Some("deny"));
        assert_eq!(parsed.args, args(&["rake", "test"]));
        assert!(!parsed.plan_only);
    }

    #[test]
    fn exec_requires_a_manager_and_a_payload() {
        assert!(parse_hook_args(None, &args(&["myapp"])).is_err());
        assert!(parse_hook_args(None, &args(&["--pip"])).is_err());
        assert!(parse_hook_args(None, &args(&["--pip", "--npm", "myapp"])).is_err());
    }

    #[test]
    fn the_uv_alias_consumes_the_run_word_and_the_alias_managers_are_implied() {
        let parsed =
            parse_hook_args(Some(HookManager::Uv), &args(&["run", "myapp", "sync"])).unwrap();
        assert_eq!(parsed.manager, HookManager::Uv);
        assert_eq!(parsed.payload, "myapp");
        assert_eq!(parsed.args, args(&["sync"]));
        let parsed =
            parse_hook_args(Some(HookManager::Npx), &args(&["myapp", "tsc", "--noEmit"])).unwrap();
        assert_eq!(parsed.manager, HookManager::Npx);
        assert_eq!(parsed.payload, "myapp");
        assert_eq!(parsed.args, args(&["tsc", "--noEmit"]));
    }
}
