//! The zero-ceremony press's refusals, at the CLI boundary: a project the
//! press cannot build must say WHICH project it found and what it read —
//! the author-tier failure contract. These cases never reach the heavy
//! work (no runtime download, no bootstrap), so the suite needs nothing
//! beyond the binary.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("tebako-press-detect-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Run `tebako press` in `dir` (no flags) and return (exit code, combined
/// output): usage refusals go to stderr, named packaging errors to stdout
/// (the CLI's own split), and the contract is the TEXT either way.
fn press(dir: &Path) -> (i32, String) {
    press_args(dir, &[])
}

fn press_args(dir: &Path, args: &[&str]) -> (i32, String) {
    let out = Command::new(tebako_bin())
        .arg("press")
        .args(args)
        .current_dir(dir)
        .env("TEBAKO_HOME", dir.join("home"))
        .output()
        .expect("the CLI binary must run");
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap_or(-1), text)
}

#[test]
fn a_node_project_without_a_lockfile_is_refused_by_name() {
    // The node backend presses (no longer a refusal), and its FIRST gate is
    // the lockfile: the press vendors lockfile-true, so a project without
    // one is a named error naming the file and the remedy — before any
    // runtime is resolved.
    let dir = scratch("node-nolock");
    fs::write(
        dir.join("package.json"),
        r#"{"name":"hello","bin":{"hello":"cli.js"},"engines":{"node":">=24"}}"#,
    )
    .unwrap();
    fs::write(dir.join("cli.js"), "console.log('hi')\n").unwrap();

    let (code, err) = press(&dir);
    assert_eq!(code, 255, "{err}");
    assert!(err.contains("package-lock.json"), "{err}");
    assert!(err.contains("lockfile-true"), "{err}");
    assert!(err.contains("npm install --package-lock-only"), "{err}");
}

#[test]
fn a_node_project_with_an_ambiguous_bin_is_refused_by_name() {
    let dir = scratch("node-ambiguous");
    fs::write(
        dir.join("package.json"),
        r#"{"name":"hello","bin":{"one":"a.js","two":"b.js"}}"#,
    )
    .unwrap();

    let (code, err) = press(&dir);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("several bin commands"), "{err}");
    assert!(err.contains("one, two"), "{err}");
    assert!(err.contains("-e <entry>"), "{err}");
}

#[test]
fn a_python_project_names_its_engine_and_the_current_limit() {
    let dir = scratch("python");
    fs::write(dir.join("pyproject.toml"), "[project]\nname = \"x\"\n").unwrap();

    let (code, err) = press(&dir);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("python project"), "{err}");
    // No console command declared: the entry point is exactly what is
    // missing, so the refusal names that rather than the whole backend.
    assert!(err.contains("[project.scripts]"), "{err}");
}

/// PEP 621's console command and `requires-python` derive the plan, and
/// the vendoring backend ships — so a script-carrying project proceeds
/// past detection and meets the backend's FIRST gate instead: the
/// lockfile-true requirement (no `requirements.txt` → a named refusal
/// before any runtime resolution).
#[test]
fn a_python_project_reaches_the_backend_and_meets_the_lockfile_gate() {
    let dir = scratch("python-scripts");
    fs::write(
        dir.join("pyproject.toml"),
        "[project]\nname = \"x\"\nrequires-python = \">=3.11,<4\"\n\n[project.scripts]\nmycli = \"x.cli:main\"\n",
    )
    .unwrap();

    let (code, err) = press(&dir);
    // Named packaging errors exit 255 (the usage-refusal 1 is detection's).
    assert_eq!(code, 255, "{err}");
    assert!(err.contains("requirements.txt"), "{err}");
    assert!(err.contains("lockfile-true"), "{err}");
    assert!(err.contains("uv pip compile"), "{err}");
}

#[test]
fn a_python_project_with_several_scripts_is_refused_with_their_names() {
    let dir = scratch("python-many");
    fs::write(
        dir.join("pyproject.toml"),
        "[project]\nname = \"x\"\n\n[project.scripts]\na-one = \"x.a:main\"\nb-two = \"x.b:main\"\n",
    )
    .unwrap();

    let (code, err) = press(&dir);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("2 console commands"), "{err}");
    assert!(err.contains("a-one, b-two"), "{err}");
    assert!(err.contains("-e <entry>"), "{err}");
}

#[test]
fn an_unparseable_pyproject_is_named_as_such() {
    let dir = scratch("python-broken");
    fs::write(dir.join("pyproject.toml"), "[project\nname = ").unwrap();

    let (code, err) = press(&dir);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("pyproject.toml"), "{err}");
    assert!(err.contains("does not parse"), "{err}");
}

#[test]
fn an_empty_directory_names_what_was_looked_for() {
    let dir = scratch("empty");
    let (code, err) = press(&dir);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("no project detected"), "{err}");
    for marker in [
        "Gemfile",
        "Gemfile.lock",
        "package.json",
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "bun.lock",
        "pyproject.toml",
        "requirements.txt",
        "uv.lock",
        "pom.xml",
        "build.gradle",
        "build.gradle.kts",
        "*.csproj",
        "packages.lock.json",
        "DESCRIPTION",
        "Project.toml",
        "Cargo.toml",
    ] {
        assert!(err.contains(marker), "must name {marker}: {err}");
    }
    assert!(err.contains("-r <root> -e <entry>"), "{err}");
}

#[test]
fn unsupported_lockfiles_and_ecosystems_are_refused_by_name_at_the_press() {
    let pnpm = scratch("node-pnpm");
    fs::write(
        pnpm.join("package.json"),
        r#"{"name":"hello","bin":{"hello":"cli.js"}}"#,
    )
    .unwrap();
    fs::write(pnpm.join("pnpm-lock.yaml"), "").unwrap();
    let (code, err) = press(&pnpm);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("pnpm-lock.yaml"), "{err}");
    assert!(err.contains("package-lock.json"), "{err}");
    assert!(err.contains("npm install --package-lock-only"), "{err}");
    // The explicit -r/-e form bypasses detection but the backend's own
    // lockfile gate still names the manager and the remedy.
    let (code, err) = press_args(&pnpm, &["--engine", "node", "-r", ".", "-e", "cli.js"]);
    assert_eq!(code, 255, "{err}");
    assert!(err.contains("pnpm-lock.yaml"), "{err}");
    assert!(err.contains("package-lock.json"), "{err}");
    assert!(err.contains("npm install --package-lock-only"), "{err}");

    let uv = scratch("python-uv");
    fs::write(
        uv.join("pyproject.toml"),
        "[project]
name = \"x\"\n\n[project.scripts]\nx = \"x:main\"\n",
    )
    .unwrap();
    fs::write(
        uv.join("uv.lock"),
        "version = 1
",
    )
    .unwrap();
    let (code, err) = press(&uv);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("uv.lock"), "{err}");
    assert!(err.contains("requirements.txt"), "{err}");
    assert!(err.contains("uv export"), "{err}");
    let (code, err) = press_args(&uv, &["--engine", "python", "-r", ".", "-e", "x"]);
    assert_eq!(code, 255, "{err}");
    assert!(err.contains("uv.lock"), "{err}");
    assert!(err.contains("requirements.txt"), "{err}");
    assert!(err.contains("uv export"), "{err}");

    let maven = scratch("maven");
    fs::write(maven.join("pom.xml"), "").unwrap();
    let (code, err) = press(&maven);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("maven project"), "{err}");
    assert!(err.contains("pom.xml"), "{err}");
    assert!(err.contains("not available in this release"), "{err}");
}

#[test]
fn a_floating_python_requirement_is_refused_by_name_before_any_runtime() {
    let dir = scratch("python-floating");
    fs::write(
        dir.join("pyproject.toml"),
        "[project]\nname = \"x\"\nrequires-python = \">=3.11\"\n\n[project.scripts]\nmycli = \"x.cli:main\"\n",
    )
    .unwrap();
    fs::write(dir.join("requirements.txt"), "# closure\nisodate>=0.7.2\n").unwrap();
    let (code, err) = press(&dir);
    assert_eq!(code, 255, "{err}");
    assert!(err.contains("requirements.txt line 2"), "{err}");
    assert!(err.contains("isodate>=0.7.2"), "{err}");
    assert!(err.contains("lockfile-true"), "{err}");
    assert!(err.contains("name==version"), "{err}");
}

#[test]
fn the_ambiguous_node_remedy_e_resolves_the_engine_and_reaches_the_lockfile_gate() {
    // The refusal tells the author to pass -e <entry>; following the
    // remedy must keep the node backend and its requirement, never fall
    // through to the ruby scenario.
    let dir = scratch("node-remedy");
    fs::write(
        dir.join("package.json"),
        r#"{"name":"hello","bin":{"one":"a.js","two":"b.js"},"engines":{"node":">=24"}}"#,
    )
    .unwrap();
    fs::write(dir.join("a.js"), "console.log('a')\n").unwrap();
    fs::write(dir.join("b.js"), "console.log('b')\n").unwrap();
    let (code, err) = press_args(&dir, &["-e", "a.js"]);
    assert_eq!(code, 255, "{err}");
    assert!(err.contains("package-lock.json"), "{err}");
    assert!(err.contains("lockfile-true"), "{err}");

    // The explicit -r/-e form with --engine names the backend too.
    let (code, err) = press_args(&dir, &["--engine", "node", "-r", ".", "-e", "a.js"]);
    assert_eq!(code, 255, "{err}");
    assert!(err.contains("package-lock.json"), "{err}");
}

#[test]
fn the_ambiguous_python_remedy_e_resolves_the_engine() {
    let dir = scratch("python-remedy");
    fs::write(
        dir.join("pyproject.toml"),
        "[project]\nname = \"x\"\nrequires-python = \">=3.11\"\n\n[project.scripts]\na-one = \"x.a:main\"\nb-two = \"x.b:main\"\n",
    )
    .unwrap();
    let (code, err) = press_args(&dir, &["-e", "b-two"]);
    assert_eq!(code, 255, "{err}");
    assert!(err.contains("requirements.txt"), "{err}");

    let (code, err) = press_args(&dir, &["--engine", "python", "-r", ".", "-e", "b-two"]);
    assert_eq!(code, 255, "{err}");
    assert!(err.contains("requirements.txt"), "{err}");
}

#[test]
fn an_unknown_engine_is_refused_by_name() {
    let dir = scratch("unknown-engine");
    let (code, err) = press_args(&dir, &["--engine", "deno", "-r", ".", "-e", "main.rb"]);
    assert_eq!(code, 1, "{err}");
    assert!(
        err.contains("deno") && err.contains("ruby, node, python"),
        "{err}"
    );
}

#[test]
fn a_committed_recipe_replays_the_engine_entry_and_requirement() {
    let dir = scratch("recipe-node");
    fs::write(
        dir.join("package.json"),
        r#"{"name":"hello","bin":{"hello":"cli.js"},"engines":{"node":">=24"}}"#,
    )
    .unwrap();
    fs::write(dir.join("cli.js"), "console.log('hi')\n").unwrap();
    fs::write(
        dir.join("Tebakofile"),
        "name: \"cli\"\nkind: app\nbuild:\n  system: press\n  press:\n    root: \".\"\n    entry: \"cli.js\"\n    mode: \"shared-runtime\"\n    format: \"limnifs\"\n    lockfile: \"package-lock.json\"\n  runtime:\n    engine: \"node\"\n    requirement: \">=24\"\n",
    )
    .unwrap();
    let (code, err) = press_args(&dir, &["--recipe", "Tebakofile"]);
    assert_eq!(code, 255, "{err}");
    assert!(err.contains("package-lock.json"), "{err}");
    assert!(err.contains("lockfile-true"), "{err}");
}

#[test]
fn a_recipe_that_is_not_a_press_recipe_or_conflicts_with_flags_is_refused() {
    let dir = scratch("recipe-bad");
    fs::write(dir.join("Tebakofile"), "build:\n  system: upstream\n").unwrap();
    let (code, err) = press_args(&dir, &["--recipe", "Tebakofile"]);
    assert_eq!(code, 1, "{err}");
    assert!(
        err.contains("build.system") && err.contains("system: press"),
        "{err}"
    );

    let (code, err) = press_args(&dir, &["--recipe", "Tebakofile", "-r", "."]);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("--recipe carries"), "{err}");
}
