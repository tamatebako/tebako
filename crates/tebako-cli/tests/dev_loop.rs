//! The dev loop surface (spec 16 §3.8, issue #1462): `tebako dev`,
//! `tebako explain`, `tebako repl`, `tebako debug` and `tebako schema`.
//!
//! The dev loop is driven through `tebako_cli::dev::run_loop` with the
//! press injected (a stub returning a script fixture), so the watcher,
//! the restart, the child termination and the timing print are proved
//! without a runtime download; the CLI-level cases assert the argv
//! plumbing and the named refusals, which need no debugger and no
//! network.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tebako_cli::debug::{self, Debugger};
use tebako_cli::dev::{self, DevOptions};

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tebako-dev-loop-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Run the CLI with an isolated TEBAKO_HOME; returns (code, stdout, stderr).
fn run_cli_split(home: &Path, cwd: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(tebako_bin())
        .args(args)
        .current_dir(cwd)
        .env("TEBAKO_HOME", home)
        .env("TEBAKO_OFFLINE", "1")
        .env_remove("TEBAKO_BOOTSTRAP")
        .output()
        .expect("spawn tebako");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Run the CLI with an isolated TEBAKO_HOME; returns (code, stdout+stderr).
fn run_cli(home: &Path, cwd: &Path, args: &[&str]) -> (i32, String) {
    let (code, stdout, stderr) = run_cli_split(home, cwd, args);
    (code, format!("{stdout}{stderr}"))
}

/// A press stub: the "pressed package" is a shell script (no runtime, no
/// network — the dev loop's run path is the real `tebako run` plan).
#[cfg(unix)]
fn script_package(dir: &Path, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let path = dir.join("app");
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn timing_lines(lines: &[String]) -> Vec<&String> {
    lines
        .iter()
        .filter(|l| l.starts_with("dev: press ") && l.contains(", run "))
        .collect()
}

// ---------------------------------------------------------------------
// tebako dev
// ---------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn dev_once_presses_runs_and_prints_the_measured_timings() {
    let dir = scratch("once");
    let project = dir.join("project");
    fs::create_dir_all(&project).unwrap();
    let marker = dir.join("ran");
    let package = script_package(
        &dir,
        &format!("printf 'child-ran\\n' > '{}'", marker.display()),
    );
    let presses = Arc::new(AtomicUsize::new(0));
    let mut opts = DevOptions::new(project);
    opts.once = true;
    let mut lines: Vec<String> = Vec::new();
    let counter = Arc::clone(&presses);
    let stub = package.clone();
    let code = {
        let mut press = move || {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(stub.clone())
        };
        let mut report = |line: &str| lines.push(line.to_string());
        dev::run_loop(&opts, &mut press, &mut report).expect("the once loop runs")
    };
    assert_eq!(code, 0);
    assert_eq!(presses.load(Ordering::SeqCst), 1, "one press in --once");
    assert_eq!(
        fs::read_to_string(&marker).unwrap().trim(),
        "child-ran",
        "the child ran: {lines:?}"
    );
    let timings = timing_lines(&lines);
    assert_eq!(timings.len(), 1, "{lines:?}");
    let line = timings[0];
    assert!(line.starts_with("dev: press "), "{line}");
    let (press_ms, run_ms) = parse_timing(line).unwrap_or_else(|| panic!("bad timing {line}"));
    assert!(press_ms < 60_000 && run_ms < 60_000, "{line}");
    let _ = fs::remove_dir_all(&dir);
}

/// `dev: press 320 ms, run 210 ms` → (320, 210).
fn parse_timing(line: &str) -> Option<(u64, u64)> {
    let rest = line.strip_prefix("dev: press ")?;
    let (press, rest) = rest.split_once(" ms, run ")?;
    let (run, rest) = rest.split_once(" ms")?;
    if !rest.is_empty() {
        return None;
    }
    Some((press.parse().ok()?, run.parse().ok()?))
}

#[cfg(unix)]
#[test]
fn dev_once_returns_the_child_exit_code() {
    let dir = scratch("exit-code");
    let project = dir.join("project");
    fs::create_dir_all(&project).unwrap();
    let package = script_package(&dir, "exit 3");
    let mut opts = DevOptions::new(project);
    opts.once = true;
    let mut lines: Vec<String> = Vec::new();
    let mut press = move || Ok(package.clone());
    let mut report = |line: &str| lines.push(line.to_string());
    let code = dev::run_loop(&opts, &mut press, &mut report).expect("loop runs");
    assert_eq!(code, 3, "{lines:?}");
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn dev_no_run_presses_without_running() {
    let dir = scratch("no-run");
    let project = dir.join("project");
    fs::create_dir_all(&project).unwrap();
    let marker = dir.join("ran");
    let package = script_package(
        &dir,
        &format!("printf 'child-ran\\n' > '{}'", marker.display()),
    );
    let mut opts = DevOptions::new(project);
    opts.once = true;
    opts.no_run = true;
    let mut lines: Vec<String> = Vec::new();
    let mut press = move || Ok(package.clone());
    let mut report = |line: &str| lines.push(line.to_string());
    let code = dev::run_loop(&opts, &mut press, &mut report).expect("loop runs");
    assert_eq!(code, 0);
    assert!(!marker.exists(), "the payload never ran: {lines:?}");
    assert!(lines.iter().any(|l| l.contains("run skipped")), "{lines:?}");
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn dev_watcher_detects_a_change_and_restarts() {
    let dir = scratch("watch");
    let project = dir.join("project");
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join("app.rb"), "puts 1\n").unwrap();
    // A long-running child: the watcher's change must terminate it.
    let package = script_package(&dir, "exec sleep 30");
    let presses = Arc::new(AtomicUsize::new(0));
    let mut opts = DevOptions::new(project.clone());
    opts.poll_interval = Duration::from_millis(20);
    opts.watch_timeout = Some(Duration::from_millis(4000));
    let counter = Arc::clone(&presses);
    let stub = package.clone();
    let edited = project.clone();
    let handle = std::thread::spawn(move || {
        let mut lines: Vec<String> = Vec::new();
        let mut press = move || {
            // The first press schedules the author's edit a little later, so
            // the change lands after the loop's snapshot (never a race with
            // the test's own thread scheduling).
            if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                let edited = edited.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(200));
                    fs::write(edited.join("app.rb"), "puts 2\n").unwrap();
                });
            }
            Ok(stub.clone())
        };
        let mut report = |line: &str| lines.push(line.to_string());
        let code = dev::run_loop(&opts, &mut press, &mut report).expect("watch loop runs");
        (code, lines)
    });
    let (code, lines) = handle.join().expect("watch thread");
    assert_eq!(code, 0, "the watch timeout exits 0: {lines:?}");
    let calls = presses.load(Ordering::SeqCst);
    assert!(
        calls >= 2,
        "the change re-pressed (presses = {calls}): {lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.contains("change detected")),
        "the restart is reported: {lines:?}"
    );
    assert!(
        timing_lines(&lines).len() >= 2,
        "each cycle prints its timings: {lines:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn dev_watch_survives_a_failed_press_and_reports_it() {
    let dir = scratch("watch-fail");
    let project = dir.join("project");
    fs::create_dir_all(&project).unwrap();
    let marker = dir.join("ran");
    let package = script_package(
        &dir,
        &format!(
            "printf 'child-ran\\n' > '{}'\nexec sleep 30",
            marker.display()
        ),
    );
    let presses = Arc::new(AtomicUsize::new(0));
    let mut opts = DevOptions::new(project.clone());
    opts.poll_interval = Duration::from_millis(20);
    opts.watch_timeout = Some(Duration::from_millis(4000));
    let counter = Arc::clone(&presses);
    let stub = package.clone();
    let edited = project.clone();
    let handle = std::thread::spawn(move || {
        let mut lines: Vec<String> = Vec::new();
        let mut press = move || {
            if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                // The author fixes the typo a little after the failed press.
                let edited = edited.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(200));
                    fs::write(edited.join("fixed.rb"), "puts 1\n").unwrap();
                });
                return Err(tebako_cli::error::TebakoError::new(
                    "the project does not parse yet",
                    130,
                ));
            }
            Ok(stub.clone())
        };
        let mut report = |line: &str| lines.push(line.to_string());
        let code = dev::run_loop(&opts, &mut press, &mut report).expect("watch loop runs");
        (code, lines)
    });
    let (code, lines) = handle.join().expect("watch thread");
    assert_eq!(code, 0, "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|l| l.contains("dev: press failed") && l.contains("130")),
        "the failed press is reported with its code: {lines:?}"
    );
    assert!(presses.load(Ordering::SeqCst) >= 2, "{lines:?}");
    assert_eq!(
        fs::read_to_string(&marker).unwrap().trim(),
        "child-ran",
        "the press succeeded on the next edit: {lines:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn dev_usage_is_named_and_strict() {
    let dir = scratch("usage");
    let home = dir.join("home");
    let (code, out) = run_cli(&home, &dir, &["dev", "--nope"]);
    assert_ne!(code, 0);
    assert!(out.contains("unknown dev option '--nope'"), "{out}");
    let (code, out) = run_cli(&home, &dir, &["dev", ".", "--poll-interval", "0"]);
    assert_ne!(code, 0);
    assert!(
        out.contains("--poll-interval must be at least 1 ms"),
        "{out}"
    );
    let (code, out) = run_cli(
        &home,
        &dir,
        &["dev", ".", "--once", "--watch-timeout", "10"],
    );
    assert_ne!(code, 0);
    assert!(
        out.contains("--once") && out.contains("--watch-timeout"),
        "{out}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn dev_refuses_a_missing_project_directory_by_name() {
    let dir = scratch("missing");
    let home = dir.join("home");
    let missing = dir.join("not-here");
    let (code, out) = run_cli(&home, &dir, &["dev", missing.to_str().unwrap(), "--once"]);
    assert_ne!(code, 0);
    assert!(out.contains("not-here"), "{out}");
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// tebako explain
// ---------------------------------------------------------------------

/// The spec 06 §4 exit-code table rows: (code, name).
fn spec_exit_codes() -> Vec<(i32, String)> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/spec/06-launcher-abi.md");
    let text = fs::read_to_string(&path).expect("docs/spec/06-launcher-abi.md is readable");
    let mut rows = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("| ") else {
            continue;
        };
        let cells: Vec<&str> = rest.split('|').map(str::trim).collect();
        if cells.len() < 3 {
            continue;
        }
        let Ok(code) = cells[0].parse::<i32>() else {
            continue;
        };
        let name = cells[1].trim_matches('`');
        if !name.starts_with("EX_") {
            continue;
        }
        rows.push((code, name.to_string()));
    }
    rows
}

#[test]
fn explain_resolves_every_named_exit_code_of_the_registry() {
    let rows = spec_exit_codes();
    assert!(rows.len() >= 20, "the spec 06 §4 table parsed: {rows:?}");
    let dir = scratch("explain");
    let home = dir.join("home");
    for (code, name) in &rows {
        let row = tebako_cli::explain::lookup(*code)
            .unwrap_or_else(|| panic!("explain lacks exit code {code} ({name})"));
        assert_eq!(row.name.as_deref(), Some(name.as_str()), "code {code}");
        assert!(!row.meaning.is_empty(), "code {code} has a meaning");
        // The CLI face: `tebako explain <code>` and `tebako explain <name>`.
        let (exit, out) = run_cli(&home, &dir, &["explain", &code.to_string()]);
        assert_eq!(exit, 0, "explain {code}: {out}");
        assert!(out.contains(name), "explain {code} names {name}: {out}");
        assert!(
            out.contains("https://tebako.org/docs/reference/exit-codes/"),
            "explain {code} carries the docs link: {out}"
        );
        let (exit, out) = run_cli(&home, &dir, &["explain", name]);
        assert_eq!(exit, 0, "explain {name}: {out}");
        assert!(out.contains(&format!("exit code {code}")), "{out}");
    }
    // No row the spec does not declare (64, EX_USAGE, is the CLI's own
    // class row outside the 06 §4 loader/tool table).
    let spec: BTreeSet<i32> = rows.iter().map(|(c, _)| *c).collect();
    for row in tebako_cli::explain::EXIT_CODES {
        if row.code == 64 {
            continue;
        }
        assert!(
            spec.contains(&row.code),
            "explain row {} ({}) is not in spec 06 §4",
            row.code,
            row.name
        );
    }
    let _ = fs::remove_dir_all(&dir);
}

/// Every `EX_*` constant with a numeric value in the crate sources must
/// resolve — a new named exit code cannot land without its explain row.
#[test]
fn explain_covers_every_ex_constant_in_the_sources() {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    walk(&crates, &mut files);
    assert!(files.len() > 100, "walked the crate sources");
    let mut found: BTreeSet<(i32, String)> = BTreeSet::new();
    for file in &files {
        let Ok(text) = fs::read_to_string(file) else {
            continue;
        };
        for line in text.lines() {
            let Some(pos) = line.find("const EX_") else {
                continue;
            };
            let declaration = &line[pos + "const ".len()..];
            let Some((name, value)) = declaration.split_once('=') else {
                continue;
            };
            let name = name.split(':').next().unwrap_or("").trim();
            let value = value.trim().trim_end_matches(';').trim();
            let Ok(code) = value.parse::<i32>() else {
                continue;
            };
            found.insert((code, name.to_string()));
        }
    }
    assert!(found.len() >= 20, "found the EX_ constants: {found:?}");
    for (code, name) in &found {
        assert!(
            tebako_cli::explain::lookup(*code).is_some(),
            "the EX_ constant {name} = {code} ({:?}) has no explain row",
            found.iter().find(|(c, n)| c == code && n == name)
        );
    }
}

#[test]
fn explain_refuses_an_unknown_code_by_name() {
    let dir = scratch("explain-unknown");
    let home = dir.join("home");
    let (code, out) = run_cli(&home, &dir, &["explain", "99"]);
    assert_eq!(code, 64, "{out}");
    assert!(out.contains("unknown exit code '99'"), "{out}");
    let (code, out) = run_cli(&home, &dir, &["explain", "EX_NOPE"]);
    assert_eq!(code, 64, "{out}");
    assert!(out.contains("unknown exit code 'EX_NOPE'"), "{out}");
    let (code, out) = run_cli(&home, &dir, &["explain"]);
    assert_eq!(code, 64, "{out}");
    assert!(out.contains("no exit code given"), "{out}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn explain_covers_the_packaging_table_and_lists_every_row() {
    let dir = scratch("explain-list");
    let home = dir.join("home");
    let (code, out) = run_cli(&home, &dir, &["explain", "130"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Option combination is not supported"), "{out}");
    let (code, out) = run_cli(&home, &dir, &["explain", "PACKAGING_130"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Option combination is not supported"), "{out}");
    let (code, out) = run_cli(&home, &dir, &["explain", "--list"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("EX_TEBAKO_ADVISORY"), "{out}");
    assert!(out.contains("EX_USAGE"), "{out}");
    assert!(out.contains("Option combination is not supported"), "{out}");
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// tebako repl
// ---------------------------------------------------------------------

#[test]
fn repl_commands_are_the_engines_own_and_unknown_engines_refuse_by_name() {
    assert_eq!(
        tebako_cli::repl::repl_command("ruby"),
        Some(vec![
            "-rirb".to_string(),
            "-e".to_string(),
            "IRB.start".to_string()
        ])
    );
    assert_eq!(
        tebako_cli::repl::repl_command("jruby"),
        tebako_cli::repl::repl_command("ruby")
    );
    assert_eq!(tebako_cli::repl::repl_command("python"), Some(vec![]));
    assert_eq!(tebako_cli::repl::repl_command("node"), Some(vec![]));
    assert_eq!(
        tebako_cli::repl::repl_command("bun"),
        Some(vec!["repl".to_string()])
    );
    // No REPL concept: refused, never invented.
    assert_eq!(tebako_cli::repl::repl_command("java"), None);
    assert_eq!(tebako_cli::repl::repl_command("openjdk"), None);

    let dir = scratch("repl");
    let home = dir.join("home");
    let (code, out) = run_cli(&home, &dir, &["repl", "java"]);
    assert_eq!(code, 64, "{out}");
    assert!(out.contains("has no REPL"), "{out}");
    assert!(out.contains("java"), "{out}");
    let (code, out) = run_cli(&home, &dir, &["repl"]);
    assert_eq!(code, 64, "{out}");
    assert!(out.contains("no engine given"), "{out}");
    let (code, out) = run_cli(&home, &dir, &["repl", "ruby", "--wat"]);
    assert_eq!(code, 64, "{out}");
    assert!(out.contains("unknown option '--wat'"), "{out}");
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// tebako debug
// ---------------------------------------------------------------------

#[test]
fn debug_print_emits_the_lldb_and_gdb_command_lines() {
    let dir = scratch("debug");
    let home = dir.join("home");
    let package = dir.join("app");
    fs::write(&package, b"not a real package").unwrap();
    let pkg = package.to_str().unwrap();

    let (code, out) = run_cli(
        &home,
        &dir,
        &[
            "debug",
            "--print",
            "--debugger",
            "lldb",
            pkg,
            "--",
            "--flag",
            "v",
        ],
    );
    assert_eq!(code, 0, "{out}");
    // The command line shell-quotes a path that carries a backslash
    // (Windows); compare separator-agnostic and unquoted on every platform.
    let norm = |s: &str| s.replace('\'', "").replace('\\', "/");
    let want = format!("lldb -- {} --flag v", norm(pkg));
    assert!(norm(&out).contains(&want), "{out}");

    let (code, out) = run_cli(&home, &dir, &["debug", "--print", "--debugger", "gdb", pkg]);
    assert_eq!(code, 0, "{out}");
    let want = format!("gdb --args {}", norm(pkg));
    assert!(norm(&out).contains(&want), "{out}");

    // The attach form is pure argv too.
    let (code, out) = run_cli(
        &home,
        &dir,
        &["debug", "--attach", "4242", "--print", "--debugger", "lldb"],
    );
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("lldb -p 4242"), "{out}");
    let (code, out) = run_cli(
        &home,
        &dir,
        &["debug", "--attach", "4242", "--print", "--debugger", "gdb"],
    );
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("gdb -p 4242"), "{out}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn debug_plans_are_pure_argv_composition() {
    let plan = tebako_cli::run::RunPlan {
        program: PathBuf::from("/tmp/pkg"),
        args: vec!["arg one".to_string()],
        env: vec![("TEBAKO_JAIL".to_string(), "open".to_string())],
    };
    let lldb = debug::launch_plan(&plan, Debugger::Lldb);
    assert_eq!(lldb.program, PathBuf::from("lldb"));
    assert_eq!(lldb.argv, vec!["--", "/tmp/pkg", "arg one"]);
    assert_eq!(lldb.env, plan.env);
    assert_eq!(
        lldb.command_line(),
        "lldb TEBAKO_JAIL=open -- /tmp/pkg 'arg one'"
    );
    let gdb = debug::launch_plan(&plan, Debugger::Gdb);
    assert_eq!(gdb.argv, vec!["--args", "/tmp/pkg", "arg one"]);
    let attach = debug::attach_plan(7, Debugger::Lldb);
    assert_eq!(attach.argv, vec!["-p", "7"]);
    assert!(attach.env.is_empty());
}

#[test]
fn debug_refuses_usage_errors_by_name() {
    let dir = scratch("debug-usage");
    let home = dir.join("home");
    let (code, out) = run_cli(&home, &dir, &["debug", "--print"]);
    assert_eq!(code, 64, "{out}");
    assert!(out.contains("no package given"), "{out}");
    let (code, out) = run_cli(&home, &dir, &["debug", "--attach", "--print"]);
    assert_eq!(code, 64, "{out}");
    assert!(out.contains("--attach requires a process id"), "{out}");
    let (code, out) = run_cli(&home, &dir, &["debug", "--attach", "abc"]);
    assert_eq!(code, 64, "{out}");
    assert!(out.contains("expects a process id"), "{out}");
    let (code, out) = run_cli(
        &home,
        &dir,
        &["debug", "--print", "--debugger", "nope", "pkg"],
    );
    assert_eq!(code, 64, "{out}");
    assert!(out.contains("unknown debugger 'nope'"), "{out}");
    let package = dir.join("app");
    fs::write(&package, b"not a real package").unwrap();
    let pkg = package.to_str().unwrap();
    // --print never spawns: an explicit missing debugger path still prints.
    let (code, out) = run_cli(
        &home,
        &dir,
        &["debug", "--print", "--debugger", "/no/such/lldb", pkg],
    );
    assert_eq!(code, 0, "print never spawns: {out}");
    assert!(out.contains("/no/such/lldb"), "{out}");
    // Without --print, a missing debugger path is the named unavailable error.
    let (code, out) = run_cli(&home, &dir, &["debug", "--debugger", "/no/such/lldb", pkg]);
    assert_eq!(code, 69, "{out}");
    assert!(out.contains("does not exist"), "{out}");
    // A missing package is named before any debugger is resolved.
    let (code, out) = run_cli(
        &home,
        &dir,
        &["debug", "--print", dir.join("nope").to_str().unwrap()],
    );
    assert_ne!(code, 0, "{out}");
    assert!(out.contains("nope"), "{out}");
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// tebako schema
// ---------------------------------------------------------------------

#[test]
fn schema_prints_the_manifest_document_its_path_and_the_vscode_association() {
    let dir = scratch("schema");
    let home = dir.join("home");
    let id = "https://tebako.org/schemas/tpkg-manifest-v1.schema.json";

    // The default: the manifest schema document itself, banner on stderr.
    let out = Command::new(tebako_bin())
        .args(["schema"])
        .current_dir(&dir)
        .env("TEBAKO_HOME", &home)
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(stdout.trim_start().starts_with('{'), "{stdout}");
    assert!(stdout.contains(id), "{stdout}");
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        stderr.contains("Tebako"),
        "the banner moved to stderr: {stderr}"
    );

    let (code, out) = run_cli(&home, &dir, &["schema", "--path"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(id), "{out}");

    let (code, association, _stderr) = run_cli_split(&home, &dir, &["schema", "--vscode"]);
    assert_eq!(code, 0, "{association}");
    assert!(association.contains("\"yaml.schemas\""), "{association}");
    assert!(association.contains(id), "{association}");
    assert!(
        association.contains("**/__tpkg__/manifest.yaml"),
        "{association}"
    );
    assert!(
        association.contains("https://tebako.org/schemas/tebako-compose-v1.schema.json"),
        "{association}"
    );
    // The shipped association template is the same bytes `--vscode` prints.
    let template =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/vscode/settings.json");
    let template_text = fs::read_to_string(&template).unwrap();
    // The checked-out template carries CRLF on a Windows runner; the
    // command prints LF — compare line-ending-normalised.
    assert_eq!(
        association.replace("\r\n", "\n").trim().to_string(),
        template_text.replace("\r\n", "\n").trim().to_string(),
        "templates/vscode/settings.json mirrors `tebako schema --vscode`"
    );

    let (code, out) = run_cli(&home, &dir, &["schema", "--list"]);
    assert_eq!(code, 0, "{out}");
    for name in [
        "manifest",
        "package-manifest",
        "compose",
        "blksum",
        "lazy-seed",
    ] {
        assert!(out.contains(name), "{out}");
    }

    // The embedded document IS the repository's schema file.
    let repo_schema =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schema/tpkg-manifest-v1.schema.json");
    let repo_text = fs::read_to_string(&repo_schema).unwrap();
    assert_eq!(
        stdout, repo_text,
        "the embedded manifest schema is the shipped file"
    );

    // --write lands the document and prints the path.
    let target = dir.join("manifest.schema.json");
    let (code, out) = run_cli(
        &home,
        &dir,
        &["schema", "--write", target.to_str().unwrap()],
    );
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("manifest.schema.json"), "{out}");
    assert_eq!(fs::read_to_string(&target).unwrap(), repo_text);

    let (code, out) = run_cli(&home, &dir, &["schema", "nope"]);
    assert_eq!(code, 64, "{out}");
    assert!(out.contains("unknown schema 'nope'"), "{out}");
    let _ = fs::remove_dir_all(&dir);
}
