//! `tebako dev` — the author's inner loop (spec 16 §3.7, tebako#1462):
//! watch the project directory, re-press the package on change, run it
//! in place, restart the child, terminate it on Ctrl-C.
//!
//! The loop is deliberately thin over the existing machinery: the press
//! is the SAME `crate::press` the author already runs (no second press
//! pipeline), and the run is the SAME `crate::run::plan_run` the `tebako
//! run` surface uses (package jail request ∩ user tightening, the
//! handoff env) — the child is the pressed package itself, spawned as a
//! child process instead of exec'd so the loop can restart it.
//!
//! The watcher is a std-only polling scan of (mtime, length) snapshots —
//! no new dependency, no platform watcher crate. `--poll-interval <ms>`
//! sets the cadence (default 200 ms), `--watch-timeout <ms>` bounds a
//! watch run (tests/CI), `--once` presses and runs exactly once and
//! exits with the child's code, `--no-run` presses without running.
//!
//! Human output rides the `report` sink (the CLI points it at stderr) so
//! the child's stdout stays the payload's alone. Every cycle prints the
//! measured timings: `dev: press 320 ms, run 210 ms`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use crate::error::{plain_error, TebakoError};
use crate::run::{parse_run_args, plan_run, RunPlan};

/// The usage-error class (spec 07 §7).
const EX_USAGE: i32 = tebako_shim::EX_USAGE as i32;

/// Directory names the watcher never descends into: VCS metadata, the
/// dev loop's own work area (`.tebako-dev` — the press output and the
/// press prefix live there, and watching them would re-press forever),
/// and dependency/tool caches that churn without the author editing.
const IGNORED_DIRS: [&str; 6] = [
    ".git",
    ".tebako-dev",
    "node_modules",
    "target",
    "__pycache__",
    ".venv",
];

/// The name of the dev work area the CLI places beside the project (the
/// press output and press prefix live under it; the watcher skips it).
pub const DEV_DIR: &str = ".tebako-dev";

/// The default poll cadence in milliseconds.
pub const DEFAULT_POLL_INTERVAL_MS: u64 = 200;

/// `tebako dev` options.
#[derive(Debug, Clone)]
pub struct DevOptions {
    /// The directory tree to watch (the project root).
    pub watch_dir: PathBuf,
    /// Poll cadence for the watcher.
    pub poll_interval: Duration,
    /// Press and run once, then exit with the child's code.
    pub once: bool,
    /// Press (and re-press on change) without running the package.
    pub no_run: bool,
    /// Bound the watch run: exit 0 once this much wall time passed.
    pub watch_timeout: Option<Duration>,
    /// Arguments handed to the payload after the package token.
    pub run_args: Vec<String>,
}

impl DevOptions {
    /// Defaults for `watch_dir`: 200 ms poll, no timeout.
    pub fn new(watch_dir: PathBuf) -> DevOptions {
        DevOptions {
            watch_dir,
            poll_interval: Duration::from_millis(DEFAULT_POLL_INTERVAL_MS),
            once: false,
            no_run: false,
            watch_timeout: None,
            run_args: Vec::new(),
        }
    }
}

/// A file's change fingerprint: modification time (ns since the epoch)
/// and length. A file touched to the same length still moves the mtime;
/// a file rewritten within the filesystem's timestamp granularity
/// changes length.
type Snapshot = BTreeMap<PathBuf, (u128, u64)>;

fn fingerprint(path: &Path) -> Option<(u128, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Some((mtime, meta.len()))
}

/// Walk `dir` and record every regular file's fingerprint, skipping the
/// ignored directory names. Symlinks are not followed (a link loop would
/// hang the scan).
pub fn snapshot(dir: &Path) -> Snapshot {
    let mut out = Snapshot::new();
    walk(dir, &mut out);
    out
}

fn walk(dir: &Path, out: &mut Snapshot) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            let skip = entry
                .file_name()
                .to_str()
                .is_some_and(|name| IGNORED_DIRS.contains(&name));
            if !skip {
                walk(&path, out);
            }
        } else if file_type.is_file() {
            if let Some(print) = fingerprint(&path) {
                out.insert(path, print);
            }
        }
    }
}

/// Did anything change between two snapshots?
fn changed(before: &Snapshot, after: &Snapshot) -> bool {
    before != after
}

/// The dev loop's human output sink: the CLI prints each line on stderr
/// so the child's stdout stays clean; tests collect the lines.
pub type Reporter<'a> = &'a mut dyn FnMut(&str);

/// Resolve the run plan for the pressed package through the ONE run
/// surface (`crate::run`), with the user's payload args.
pub fn dev_run_plan(package: &Path, run_args: &[String]) -> Result<RunPlan, TebakoError> {
    // The `--` separator keeps the payload's own flags (dashes and all)
    // out of the `tebako run` option grammar.
    let mut argv: Vec<String> = vec![package.to_string_lossy().into_owned(), "--".to_string()];
    argv.extend(run_args.iter().cloned());
    let parsed = parse_run_args(&argv)
        .map_err(|message| TebakoError::new(format!("tebako dev: {message}"), EX_USAGE))?;
    plan_run(&parsed)
}

/// Spawn the package as a child (the loop restarts it, so this is a
/// spawn, never the exec the `tebako run` surface does). The child
/// inherits stdio: its stdout is the payload's alone, its stderr ours.
fn spawn_package(plan: &RunPlan) -> Result<Child, TebakoError> {
    let mut cmd = Command::new(&plan.program);
    cmd.args(&plan.args);
    for (key, value) in &plan.env {
        cmd.env(key, value);
    }
    cmd.stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    cmd.spawn().map_err(|e| {
        plain_error(format!(
            "tebako dev: cannot execute the package {}: {e}",
            plan.program.display()
        ))
    })
}

/// Terminate a child: kill, reap, never leave it behind.
fn terminate(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// What ended a watch wait.
enum Step {
    Changed,
    Timeout,
    Interrupted,
}

/// Sleep in small slices, checking the interrupt flag; returns `true`
/// when interrupted.
fn nap(duration: Duration) -> bool {
    let slice = Duration::from_millis(10);
    let deadline = Instant::now() + duration;
    loop {
        if signals::interrupted() {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        std::thread::sleep(slice.min(deadline - now));
    }
}

fn deadline_passed(start: Instant, timeout: Option<Duration>) -> bool {
    timeout.is_some_and(|t| start.elapsed() >= t)
}

/// The dev loop: press → run → watch → (change) → press …
///
/// `press` is the caller's press closure (the CLI passes `crate::press`
/// over the dev press options; tests pass a stub so the loop is provable
/// without a runtime download). Returns the process exit code: `--once`
/// returns the child's own code, the watch loop returns 0 at
/// `--watch-timeout` and 130 on an interrupt (the child is terminated
/// first).
pub fn run_loop(
    opts: &DevOptions,
    press: &mut dyn FnMut() -> Result<PathBuf, TebakoError>,
    report: Reporter<'_>,
) -> Result<i32, TebakoError> {
    signals::install();
    let start = Instant::now();
    loop {
        if signals::interrupted() {
            report("dev: interrupted");
            return Ok(130);
        }
        let press_start = Instant::now();
        let package = match press() {
            Ok(package) => package,
            // A watch run keeps watching through a failed press (a typo is
            // not the end of the loop): the failure is reported and the
            // loop waits for the next edit. `--once` returns it as-is.
            Err(e) if !opts.once => {
                report(&format!(
                    "dev: press failed ({} ms): {} [{}] — watching {}",
                    press_start.elapsed().as_millis(),
                    e.message,
                    e.code,
                    opts.watch_dir.display()
                ));
                let mut seen = snapshot(&opts.watch_dir);
                match wait_for_change(opts, &mut seen, start, &mut *report) {
                    Step::Changed => continue,
                    Step::Timeout => return Ok(0),
                    Step::Interrupted => {
                        report("dev: interrupted");
                        return Ok(130);
                    }
                }
            }
            Err(e) => return Err(e),
        };
        let press_ms = press_start.elapsed().as_millis();
        // The snapshot is taken AFTER the press: the press's stamp on the
        // work area is never mistaken for an author edit.
        let mut seen = snapshot(&opts.watch_dir);
        if opts.no_run {
            report(&format!(
                "dev: press {press_ms} ms, run skipped (pressed {})",
                package.display()
            ));
            if opts.once {
                return Ok(0);
            }
            match wait_for_change(opts, &mut seen, start, &mut *report) {
                Step::Changed => continue,
                Step::Timeout => return Ok(0),
                Step::Interrupted => {
                    report("dev: interrupted");
                    return Ok(130);
                }
            }
        }
        let plan = dev_run_plan(&package, &opts.run_args)?;
        let mut child = spawn_package(&plan)?;
        let run_start = Instant::now();
        report(&format!(
            "dev: running {} (watching {})",
            package.display(),
            opts.watch_dir.display()
        ));
        if opts.once {
            let status = child.wait().map_err(|e| {
                plain_error(format!(
                    "tebako dev: lost the package child {}: {e}",
                    plan.program.display()
                ))
            })?;
            report(&format!(
                "dev: press {press_ms} ms, run {} ms",
                run_start.elapsed().as_millis()
            ));
            return Ok(exit_code(status));
        }
        // Watch while the child runs: a change restarts it, a child that
        // exited on its own prints its timing and leaves the loop
        // watching for the next change (never a tight re-press loop).
        loop {
            if signals::interrupted() {
                terminate(&mut child);
                report(&format!(
                    "dev: press {press_ms} ms, run {} ms",
                    run_start.elapsed().as_millis()
                ));
                report("dev: interrupted — child terminated");
                return Ok(130);
            }
            if let Ok(Some(status)) = child.try_wait() {
                report(&format!(
                    "dev: press {press_ms} ms, run {} ms",
                    run_start.elapsed().as_millis()
                ));
                report(&format!(
                    "dev: child exited with code {} — watching for a change",
                    exit_code(status)
                ));
                match wait_for_change(opts, &mut seen, start, &mut *report) {
                    Step::Changed => break,
                    Step::Timeout => return Ok(0),
                    Step::Interrupted => {
                        report("dev: interrupted");
                        return Ok(130);
                    }
                }
            }
            let after = snapshot(&opts.watch_dir);
            if changed(&seen, &after) {
                seen = after;
                let run_ms = run_start.elapsed().as_millis();
                terminate(&mut child);
                report(&format!("dev: press {press_ms} ms, run {run_ms} ms"));
                report("dev: change detected — restarting");
                break;
            }
            if deadline_passed(start, opts.watch_timeout) {
                terminate(&mut child);
                report(&format!(
                    "dev: press {press_ms} ms, run {} ms",
                    run_start.elapsed().as_millis()
                ));
                return Ok(0);
            }
            if nap(opts.poll_interval) {
                continue;
            }
        }
    }
}

/// Watch the directory until a change lands, the timeout passes, or the
/// user interrupts. The snapshot is refreshed in place on change.
fn wait_for_change(
    opts: &DevOptions,
    seen: &mut Snapshot,
    start: Instant,
    report: Reporter<'_>,
) -> Step {
    report(&format!("dev: watching {}", opts.watch_dir.display()));
    loop {
        if signals::interrupted() {
            return Step::Interrupted;
        }
        let after = snapshot(&opts.watch_dir);
        if changed(seen, &after) {
            *seen = after;
            return Step::Changed;
        }
        if deadline_passed(start, opts.watch_timeout) {
            return Step::Timeout;
        }
        if nap(opts.poll_interval) {
            return Step::Interrupted;
        }
    }
}

fn exit_code(status: std::process::ExitStatus) -> i32 {
    status.code().unwrap_or(1)
}

/// SIGINT/SIGTERM set a flag the loop polls; the loop then terminates
/// the child and exits 130 (128 + SIGINT). A signal HANDLER (not a
/// default disposition) is what lets the loop kill the child instead of
/// the terminal's process-group signal racing it. Windows keeps the
/// default console control-event behavior.
mod signals {
    #[cfg(unix)]
    mod imp {
        use std::sync::atomic::{AtomicBool, Ordering};

        static INTERRUPTED: AtomicBool = AtomicBool::new(false);

        extern "C" fn on_signal(_signal: libc::c_int) {
            INTERRUPTED.store(true, Ordering::SeqCst);
        }

        pub fn install() {
            // SAFETY: `on_signal` only stores into a static atomic, which
            // is async-signal-safe. `libc::signal` is the POSIX FFI
            // boundary — the only unsafe in this module.
            unsafe {
                libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
                libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
            }
        }

        pub fn interrupted() -> bool {
            INTERRUPTED.load(Ordering::SeqCst)
        }
    }

    #[cfg(not(unix))]
    mod imp {
        pub fn install() {}
        pub fn interrupted() -> bool {
            false
        }
    }

    pub use imp::{install, interrupted};
}
