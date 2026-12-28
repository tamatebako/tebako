//! The lockfile-first press's author tier, at the CLI boundary: `tebako
//! init` writes an editable Tebakofile from the detected project, and
//! `tebako press --accept` generates (or reuses and validates) that file
//! and presses it in one step. Every refusal is a named error; these cases
//! stop before any runtime download, so the suite needs only the binary.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tebako-init-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(dir: &Path, args: &[&str]) -> (i32, String) {
    let out = Command::new(tebako_bin())
        .args(args)
        .current_dir(dir)
        .env("TEBAKO_HOME", dir.join("home"))
        .env("TEBAKO_OFFLINE", "1")
        .output()
        .expect("the CLI binary must run");
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap_or(-1), text)
}

fn write_ruby_script(path: &Path) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, "#!/usr/bin/env ruby\nputs :ok\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn node_project(dir: &Path, bins: &str) {
    fs::write(
        dir.join("package.json"),
        format!(r#"{{"name":"hello","bin":{{{bins}}},"engines":{{"node":">=24"}}}}"#),
    )
    .unwrap();
    fs::write(dir.join("package-lock.json"), "{}").unwrap();
    fs::write(dir.join("a.js"), "console.log('a')\n").unwrap();
    fs::write(dir.join("b.js"), "console.log('b')\n").unwrap();
}

fn python_project(dir: &Path) {
    fs::write(
        dir.join("pyproject.toml"),
        "[project]\nname = \"x\"\nrequires-python = \">=3.11\"\n\n[project.scripts]\nmycli = \"x.cli:main\"\n",
    )
    .unwrap();
}

#[test]
fn init_writes_a_loadable_tebakofile_for_node_python_and_ruby() {
    // Node: package.json + package-lock.json.
    let node = scratch("node");
    node_project(&node, r#""hello":"a.js""#);
    let (code, out) = run(&node, &["init"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("Wrote"), "{out}");
    let recipe = node.join("Tebakofile");
    assert!(recipe.is_file(), "{out}");
    let loaded = tebako_cli::recipe::load(&recipe).expect("the node Tebakofile loads");
    assert_eq!(loaded.entry, "a.js");
    assert_eq!(loaded.lockfile.as_deref(), Some("package-lock.json"));
    assert_eq!(loaded.requirement.as_deref(), Some(">=24"));

    // Python: pyproject.toml + requirements.txt; the generated file loads
    // and a recipe-driven press reaches the python lockfile gate.
    let py = scratch("python");
    python_project(&py);
    fs::write(py.join("requirements.txt"), "isodate>=0.7.2\n").unwrap();
    let (code, out) = run(&py, &["init"]);
    assert_eq!(code, 0, "{out}");
    let py_recipe = py.join("Tebakofile");
    let loaded = tebako_cli::recipe::load(&py_recipe).expect("the python Tebakofile loads");
    assert_eq!(loaded.entry, "mycli");
    assert_eq!(loaded.engine.as_str(), "python");
    assert_eq!(loaded.lockfile.as_deref(), Some("requirements.txt"));
    assert_eq!(loaded.requirement.as_deref(), Some(">=3.11"));
    let (code, out) = run(&py, &["press", "--recipe", "Tebakofile"]);
    assert_eq!(code, 255, "{out}");
    assert!(out.contains("requirements.txt line 1"), "{out}");
    assert!(out.contains("not pinned"), "{out}");

    // Ruby: Gemfile + Gemfile.lock + the ruby directive.
    let rb = scratch("ruby");
    fs::write(
        rb.join("Gemfile"),
        "source \"https://rubygems.org\"\nruby \"3.3.7\"\n",
    )
    .unwrap();
    fs::write(rb.join("Gemfile.lock"), "BUNDLED WITH\n   2.5.0\n").unwrap();
    write_ruby_script(&rb.join("bin").join("cli"));
    let (code, out) = run(&rb, &["init"]);
    assert_eq!(code, 0, "{out}");
    let loaded =
        tebako_cli::recipe::load(&rb.join("Tebakofile")).expect("the ruby Tebakofile loads");
    assert_eq!(loaded.engine.as_str(), "ruby");
    assert_eq!(loaded.entry, "bin/cli");
    assert_eq!(loaded.lockfile.as_deref(), Some("Gemfile.lock"));
    assert_eq!(loaded.requirement.as_deref(), Some("= 3.3.7"));
}

#[test]
fn init_refuses_unsupported_lockfiles_and_ecosystems_by_name() {
    let pnpm = scratch("pnpm");
    node_project(&pnpm, r#""hello":"a.js""#);
    fs::remove_file(pnpm.join("package-lock.json")).unwrap();
    fs::write(pnpm.join("pnpm-lock.yaml"), "").unwrap();
    let (code, out) = run(&pnpm, &["init"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("pnpm-lock.yaml"), "{out}");
    assert!(out.contains("package-lock.json"), "{out}");
    assert!(!pnpm.join("Tebakofile").exists());

    let uv = scratch("uv");
    python_project(&uv);
    fs::write(uv.join("uv.lock"), "version = 1\n").unwrap();
    let (code, out) = run(&uv, &["init"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("uv.lock"), "{out}");
    assert!(
        out.contains("uv export --no-hashes --no-emit-project"),
        "{out}"
    );
    assert!(!uv.join("Tebakofile").exists());

    for (tag, marker, ecosystem) in [
        ("maven", "pom.xml", "maven"),
        ("gradle", "build.gradle.kts", "gradle"),
        ("dotnet", "Hello.csproj", "dotnet"),
        ("r", "DESCRIPTION", "r"),
        ("julia", "Project.toml", "julia"),
    ] {
        let dir = scratch(tag);
        fs::write(dir.join(marker), "").unwrap();
        let (code, out) = run(&dir, &["init"]);
        assert_eq!(code, 1, "{out}");
        assert!(out.contains(&format!("{ecosystem} project")), "{out}");
        assert!(out.contains(marker), "{out}");
        assert!(!dir.join("Tebakofile").exists());
    }
}

#[test]
fn accept_writes_the_tebakofile_shows_the_choice_and_presses_it() {
    let dir = scratch("accept-python");
    python_project(&dir);
    // A floating requirement passes detection/init and meets the python
    // lockfile-true gate after the Tebakofile is written and re-loaded.
    fs::write(dir.join("requirements.txt"), "isodate>=0.7.2\n").unwrap();
    let (code, out) = run(&dir, &["press", "--accept"]);
    assert_eq!(code, 255, "{out}");
    assert!(out.contains("Wrote"), "{out}");
    assert!(
        out.contains(
            "Accepted Tebakofile: engine python, entry \"mycli\", runtime requirement \">=3.11\", lockfile \"requirements.txt\""
        ),
        "{out}"
    );
    assert!(out.contains("requirements.txt line 1"), "{out}");
    assert!(out.contains("not pinned"), "{out}");
    let recipe = dir.join("Tebakofile");
    assert!(
        recipe.is_file(),
        "the Tebakofile was written before the press"
    );
    let loaded = tebako_cli::recipe::load(&recipe).unwrap();
    assert_eq!(loaded.entry, "mycli");
    assert_eq!(loaded.lockfile.as_deref(), Some("requirements.txt"));
}

#[test]
fn accept_uses_and_validates_an_existing_tebakofile() {
    // An ambiguous node project: without a Tebakofile detection refuses.
    // The existing Tebakofile names the entry, so --accept presses it
    // instead of re-detecting.
    let dir = scratch("accept-existing");
    node_project(&dir, r#""one":"a.js","two":"b.js""#);
    let recipe = dir.join("Tebakofile");
    let authored = "build:\n  system: press\n  press:\n    root: \".\"\n    entry: \"a.js\"\n    lockfile: \"package-lock.json\"\n  runtime:\n    engine: \"node\"\n    requirement: \">=24\"\n";
    fs::write(&recipe, authored).unwrap();
    let (code, out) = run(&dir, &["press", "--accept"]);
    // The press runs past detection to the named runtime-resolution
    // refusal (platform-dependent exit: offline bootstrap 138, or the
    // no-download-source pair refusal 255).
    assert_ne!(code, 0, "{out}");
    assert!(
        out.contains("node runtime pair") || out.contains("offline") || out.contains("bootstrap"),
        "{out}"
    );
    assert!(out.contains("Using existing Tebakofile"), "{out}");
    assert!(
        out.contains(
            "Accepted Tebakofile: engine node, entry \"a.js\", runtime requirement \">=24\", lockfile \"package-lock.json\""
        ),
        "{out}"
    );
    assert!(!out.contains("several bin commands"), "{out}");
    assert_eq!(
        fs::read_to_string(&recipe).unwrap(),
        authored,
        "an existing Tebakofile is never rewritten"
    );

    // An invalid Tebakofile is validated by name, never regenerated.
    let bad = scratch("accept-bad");
    node_project(&bad, r#""hello":"a.js""#);
    let bad_recipe = bad.join("Tebakofile");
    let bad_text = "build:\n  system: press\n  press:\n    entry: \"a.js\"\n    lockfile: \"package-lock.json\"\n  runtime:\n    engine: \"deno\"\n";
    fs::write(&bad_recipe, bad_text).unwrap();
    let (code, out) = run(&bad, &["press", "--accept"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("Using existing Tebakofile"), "{out}");
    assert!(out.contains("deno"), "{out}");
    assert_eq!(fs::read_to_string(&bad_recipe).unwrap(), bad_text);

    // -e/--engine never restate what an existing Tebakofile owns.
    let (code, out) = run(&bad, &["press", "--accept", "-e", "a.js"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("already exists"), "{out}");
}

#[test]
fn accept_resolves_an_ambiguous_project_through_e_and_refuses_without_it() {
    let dir = scratch("accept-ambiguous");
    node_project(&dir, r#""one":"a.js","two":"b.js""#);
    let (code, out) = run(&dir, &["press", "--accept"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("several bin commands"), "{out}");
    assert!(out.contains("one, two"), "{out}");
    assert!(
        !dir.join("Tebakofile").exists(),
        "an ambiguous project writes no Tebakofile"
    );

    let (code, out) = run(&dir, &["press", "--accept", "-e", "a.js"]);
    assert_ne!(code, 0, "{out}");
    assert!(
        out.contains("node runtime pair") || out.contains("offline") || out.contains("bootstrap"),
        "{out}"
    );
    assert!(out.contains("Wrote"), "{out}");
    assert!(out.contains("entry \"a.js\""), "{out}");
    let loaded = tebako_cli::recipe::load(&dir.join("Tebakofile")).unwrap();
    assert_eq!(loaded.entry, "a.js");
}

#[test]
fn accept_refuses_conflicting_flags_and_unsupported_projects_named() {
    let dir = scratch("accept-conflict");
    node_project(&dir, r#""hello":"a.js""#);
    let (code, out) = run(&dir, &["press", "--accept", "--recipe", "Tebakofile"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("--accept writes or reuses"), "{out}");

    let maven = scratch("accept-maven");
    fs::write(maven.join("pom.xml"), "").unwrap();
    let (code, out) = run(&maven, &["press", "--accept"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("maven project"), "{out}");
    assert!(!maven.join("Tebakofile").exists());

    let pnpm = scratch("accept-pnpm");
    node_project(&pnpm, r#""hello":"a.js""#);
    fs::remove_file(pnpm.join("package-lock.json")).unwrap();
    fs::write(pnpm.join("pnpm-lock.yaml"), "").unwrap();
    let (code, out) = run(&pnpm, &["press", "--accept"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("pnpm-lock.yaml"), "{out}");
    assert!(!pnpm.join("Tebakofile").exists());
}
