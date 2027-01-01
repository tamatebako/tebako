//! `tebako debug` — run (or attach) a debugger to a pressed package, with
//! the in-VFS paths visible (spec 16 §3.8, tebako#1462).
//!
//! The plumbing is pure argv + env: the package's run plan (the ONE
//! `crate::run::plan_run` surface — jail request ∩ user tightening, the
//! handoff env) is composed exactly as `tebako run` composes it, and the
//! debugger is SPAWNED DIRECTLY (never through a shell) with the package
//! as its debuggee:
//!
//! - lldb (macOS/Xcode CLT, Linux): `lldb -- <package> [args...]`
//! - gdb (Linux): `gdb --args <package> [args...]`
//! - attach to a running payload: `lldb -p <pid>` / `gdb -p <pid>`
//!
//! The debugger inherits this process's stdio (it is interactive). The
//! package's mount paths are the in-VFS paths the driver mounts, so a
//! breakpoint set on the payload's source file (the path printed by the
//! run's own error/backtrace, e.g. `/__tpkg__/...` or the payload's
//! mount) resolves. `--print` prints the exact command line instead of
//! spawning it — the documented command lines in `docs/dev-loop.md` are
//! this output.
//!
//! No debugger installed is a named error (exit 69, the loader's
//! unavailable class) naming the binary and the `--debugger <path>`
//! remedy.

use std::path::{Path, PathBuf};

use crate::error::TebakoError;
use crate::run::{parse_run_args, plan_run, RunPlan};

/// The usage-error class (spec 07 §7).
const EX_USAGE: i32 = 64;
/// The loader's unavailable class: the debugger itself is not installed.
const EX_UNAVAILABLE: i32 = tebako_shim::EX_TEBAKO_UNAVAILABLE as i32;

/// The debuggers this verb knows how to drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Debugger {
    Lldb,
    Gdb,
}

impl Debugger {
    /// The default debugger for the host: lldb on macOS (Xcode CLT) and
    /// windows, gdb on Linux (lldb also works there via `--debugger lldb`).
    pub fn host_default() -> Debugger {
        if cfg!(target_os = "linux") {
            Debugger::Gdb
        } else {
            Debugger::Lldb
        }
    }

    pub fn parse(name: &str) -> Option<Debugger> {
        match name {
            "lldb" => Some(Debugger::Lldb),
            "gdb" => Some(Debugger::Gdb),
            _ => None,
        }
    }

    pub fn binary(&self) -> &'static str {
        match self {
            Debugger::Lldb => "lldb",
            Debugger::Gdb => "gdb",
        }
    }
}

/// The debugger invocation: program, argv (program's own args), and the
/// env the package's run plan exports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugPlan {
    pub program: PathBuf,
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl DebugPlan {
    /// The command line as the user would type it (`--print` output; the
    /// executable is always spawned argv-only, never through a shell).
    pub fn command_line(&self) -> String {
        let mut parts: Vec<String> = vec![self.program.to_string_lossy().into_owned()];
        for (key, value) in &self.env {
            parts.push(format!("{key}={}", shell_quote(value)));
        }
        for arg in &self.argv {
            parts.push(shell_quote(arg));
        }
        parts.join(" ")
    }
}

/// Quote one word for the human command line.
fn shell_quote(word: &str) -> String {
    if !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:=,+@%".contains(c))
    {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// The launch plan: `<debugger> <debugger args> <package> <payload args>`.
pub fn launch_plan(plan: &RunPlan, debugger: Debugger) -> DebugPlan {
    let program = PathBuf::from(debugger.binary());
    let package = plan.program.to_string_lossy().into_owned();
    let mut argv: Vec<String> = match debugger {
        // lldb takes the debuggee after `--` (never as an lldb option).
        Debugger::Lldb => vec!["--".to_string(), package],
        // gdb takes the debuggee after `--args` (the rest are its args).
        Debugger::Gdb => vec!["--args".to_string(), package],
    };
    argv.extend(plan.args.iter().cloned());
    DebugPlan {
        program,
        argv,
        env: plan.env.clone(),
    }
}

/// The attach plan: `<debugger> -p <pid>`.
pub fn attach_plan(pid: u32, debugger: Debugger) -> DebugPlan {
    DebugPlan {
        program: PathBuf::from(debugger.binary()),
        argv: vec!["-p".to_string(), pid.to_string()],
        env: Vec::new(),
    }
}

/// Look a bare program name up on PATH (the one probe `tebako debug` runs
/// for the debugger the user asked for — the debugger is the interactive
/// tool being launched, not a dependency of any shipped payload).
fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
        if cfg!(windows) {
            let exe = dir.join(format!("{name}.exe"));
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    None
}

/// Resolve the debugger program to spawn: the `--debugger` value (a path
/// must exist; a bare name is looked up on PATH) or the host default's
/// name on PATH. A miss is the named unavailable error.
fn resolve_debugger(explicit: Option<&str>) -> Result<PathBuf, TebakoError> {
    match explicit {
        Some(value) => {
            let path_like = value.contains('/') || value.contains('\\');
            if path_like {
                let candidate = Path::new(value);
                if candidate.is_file() {
                    Ok(candidate.to_path_buf())
                } else {
                    Err(TebakoError::new(
                        format!(
                            "tebako debug: the debugger '{value}' does not exist — pass a path to an installed lldb or gdb"
                        ),
                        EX_UNAVAILABLE,
                    ))
                }
            } else {
                find_on_path(value).ok_or_else(|| {
                    TebakoError::new(
                        format!(
                            "tebako debug: the debugger '{value}' is not on PATH — install it or pass --debugger <path>"
                        ),
                        EX_UNAVAILABLE,
                    )
                })
            }
        }
        None => {
            let name = Debugger::host_default().binary();
            find_on_path(name).ok_or_else(|| {
                TebakoError::new(
                    format!(
                        "tebako debug: no debugger found ('{name}' is not on PATH) — install lldb/gdb or pass --debugger <path>"
                    ),
                    EX_UNAVAILABLE,
                )
            })
        }
    }
}

/// The parsed `tebako debug` argv.
enum Request {
    Launch {
        package: String,
        payload: Vec<String>,
    },
    Attach {
        pid: u32,
    },
}

fn parse(args: &[String]) -> Result<(Request, bool, Option<String>), TebakoError> {
    const USAGE: &str = "usage: tebako debug [--print] [--debugger lldb|gdb|<path>] <package> [-- <args>...]\n       tebako debug --attach <pid> [--print] [--debugger lldb|gdb|<path>]";
    let mut print = false;
    let mut debugger: Option<String> = None;
    let mut attach = false;
    let mut package: Option<String> = None;
    let mut pid: Option<u32> = None;
    let mut payload: Vec<String> = Vec::new();
    let mut after_dash = false;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if after_dash {
            payload.push(arg.to_string());
            i += 1;
            continue;
        }
        match arg {
            "--" => after_dash = true,
            "--print" => print = true,
            "--attach" => attach = true,
            "--debugger" => {
                i += 1;
                let Some(value) = args.get(i) else {
                    return Err(TebakoError::new(
                        format!("tebako debug: option '--debugger' requires a value — {USAGE}"),
                        EX_USAGE,
                    ));
                };
                debugger = Some(value.clone());
            }
            other if other.starts_with("--debugger=") => {
                debugger = Some(other["--debugger=".len()..].to_string());
            }
            other if other.starts_with('-') => {
                return Err(TebakoError::new(
                    format!("tebako debug: unknown option '{other}' — {USAGE}"),
                    EX_USAGE,
                ));
            }
            other if attach => {
                if pid.is_some() {
                    return Err(TebakoError::new(
                        format!("tebako debug: unexpected argument '{other}' — {USAGE}"),
                        EX_USAGE,
                    ));
                }
                pid = Some(other.parse::<u32>().map_err(|_| {
                    TebakoError::new(
                        format!(
                            "tebako debug: --attach expects a process id, got '{other}' — {USAGE}"
                        ),
                        EX_USAGE,
                    )
                })?);
            }
            other if package.is_none() => package = Some(other.to_string()),
            other => {
                return Err(TebakoError::new(
                    format!(
                        "tebako debug: unexpected argument '{other}' — {USAGE} (pass payload args after `--`)"
                    ),
                    EX_USAGE,
                ));
            }
        }
        i += 1;
    }
    if let Some(name) = &debugger {
        if Debugger::parse(name).is_none() && !name.contains('/') && !name.contains('\\') {
            return Err(TebakoError::new(
                format!(
                    "tebako debug: unknown debugger '{name}' — the debuggers are lldb and gdb (or pass --debugger path/to/debugger)"
                ),
                EX_USAGE,
            ));
        }
    }
    let request = if attach {
        let Some(pid) = pid else {
            return Err(TebakoError::new(
                format!("tebako debug: --attach requires a process id — {USAGE}"),
                EX_USAGE,
            ));
        };
        Request::Attach { pid }
    } else {
        let Some(package) = package else {
            return Err(TebakoError::new(
                format!("tebako debug: no package given — {USAGE}"),
                EX_USAGE,
            ));
        };
        Request::Launch { package, payload }
    };
    Ok((request, print, debugger))
}

/// `tebako debug [--print] [--debugger …] <package> [-- <args>...]` /
/// `tebako debug --attach <pid> [--print] [--debugger …]`.
pub fn run(args: &[String]) -> Result<(), TebakoError> {
    let (request, print, debugger_name) = parse(args)?;
    let debugger = match &debugger_name {
        Some(name) => Debugger::parse(name).unwrap_or_else(Debugger::host_default),
        None => Debugger::host_default(),
    };
    let mut plan = match request {
        Request::Attach { pid } => attach_plan(pid, debugger),
        Request::Launch { package, payload } => {
            // The `--` separator keeps the payload's own flags (dashes and
            // all) out of the `tebako run` option grammar.
            let mut argv: Vec<String> = vec![package, "--".to_string()];
            argv.extend(payload);
            let parsed = parse_run_args(&argv).map_err(|message| {
                TebakoError::new(format!("tebako debug: {message}"), EX_USAGE)
            })?;
            let run_plan = plan_run(&parsed)?;
            launch_plan(&run_plan, debugger)
        }
    };
    // A path-shaped `--debugger` is the program, even for `--print` (the
    // printed command line is the one that would run).
    if let Some(name) = &debugger_name {
        if name.contains('/') || name.contains('\\') {
            plan.program = PathBuf::from(name);
        }
    }
    if print {
        println!("{}", plan.command_line());
        return Ok(());
    }
    plan.program = resolve_debugger(debugger_name.as_deref())?;
    let mut command = std::process::Command::new(&plan.program);
    command.args(&plan.argv);
    for (key, value) in &plan.env {
        command.env(key, value);
    }
    match command.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(TebakoError::new(
            format!(
                "tebako debug: the debugger {} exited with {}",
                plan.program.display(),
                status.code().unwrap_or(1)
            ),
            status.code().unwrap_or(1),
        )),
        Err(e) => Err(TebakoError::new(
            format!(
                "tebako debug: cannot spawn the debugger {}: {e}",
                plan.program.display()
            ),
            EX_UNAVAILABLE,
        )),
    }
}
