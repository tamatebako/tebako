//! The `--platform` press surface at the CLI boundary (tebako#1309,
//! spec 03 §3 / spec 17 §1a): a malformed selection refuses by name, an
//! off-host native target refuses by name, the wasm32-wasi target's
//! unsupported combinations (a C-backed format, a self-contained press, a
//! Gemfile deploy, a suite press) refuse by name, and the accepted target
//! reaches the platform-specific resolvers (the release-asset spelling
//! `wasi-wasm32` names the bootstrap it looks for) instead of silently
//! falling back to the host.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tebako-press-platform-{tag}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(dir: &Path, args: &[&str]) -> (i32, String) {
    let out = Command::new(tebako_bin())
        .arg("press")
        .args(args)
        .current_dir(dir)
        .env("TEBAKO_HOME", dir.join("home"))
        .env("TEBAKO_OFFLINE", "1")
        .env_remove("TEBAKO_BOOTSTRAP")
        .output()
        .expect("the CLI binary must run");
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap_or(-1), text)
}

fn script_project(dir: &Path) {
    fs::write(dir.join("main.rb"), "puts :ok\n").unwrap();
}

#[test]
fn a_malformed_platform_is_a_named_usage_refusal() {
    let dir = scratch("malformed");
    script_project(&dir);
    let (code, out) = run(
        &dir,
        &["-r", ".", "-e", "main.rb", "--platform", "plan9-x86_64"],
    );
    assert_ne!(code, 0, "{out}");
    assert!(out.contains("invalid --platform"), "{out}");
    assert!(out.contains("plan9-x86_64"), "{out}");
    // The refusal lists the axis, wasm32-wasi included.
    assert!(out.contains("wasm32-wasi"), "{out}");
    assert!(out.contains("aarch64-macos"), "{out}");
}

#[test]
fn an_off_host_native_platform_is_refused_by_name() {
    // A native target other than the host is refused before any store
    // work: the press executes the native pair on this host.
    let host = tpkg::Platform::host();
    let foreign = tpkg::Platform::ALL
        .into_iter()
        .find(|p| *p != host && *p != tpkg::Platform::Wasm32Wasi)
        .expect("a second native platform exists");
    let dir = scratch("offhost");
    script_project(&dir);
    let (code, out) = run(
        &dir,
        &[
            "-r",
            ".",
            "-e",
            "main.rb",
            "--platform",
            foreign.as_triplet(),
        ],
    );
    assert_eq!(code, 130, "{out}");
    assert!(out.contains("Option combination is not supported"), "{out}");
    assert!(out.contains(foreign.as_triplet()), "{out}");
    assert!(out.contains(host.as_triplet()), "{out}");
    assert!(out.contains("wasm32-wasi"), "{out}");
}

#[test]
fn wasm_with_a_c_backed_format_is_refused_by_name() {
    let dir = scratch("wasm-dwarfs");
    script_project(&dir);
    let (code, out) = run(
        &dir,
        &[
            "-r",
            ".",
            "-e",
            "main.rb",
            "--platform",
            "wasm32-wasi",
            "--format",
            "dwarfs",
        ],
    );
    assert_eq!(code, 130, "{out}");
    assert!(out.contains("LimniFS-only"), "{out}");
    assert!(out.contains("dwarfs"), "{out}");
    assert!(out.contains("--format limnifs"), "{out}");
}

#[test]
fn wasm_with_a_self_contained_press_is_refused_by_name() {
    let dir = scratch("wasm-fat");
    script_project(&dir);
    let (code, out) = run(
        &dir,
        &[
            "-r",
            ".",
            "-e",
            "main.rb",
            "--platform",
            "wasm32-wasi",
            "-m",
            "self-contained",
        ],
    );
    assert_eq!(code, 130, "{out}");
    assert!(out.contains("shared-runtime"), "{out}");
}

#[test]
fn wasm_with_a_gemfile_project_is_refused_by_name() {
    let dir = scratch("wasm-gemfile");
    fs::write(
        dir.join("Gemfile"),
        "source \"https://rubygems.org\"\ngem \"rake\"\n",
    )
    .unwrap();
    fs::write(dir.join("main.rb"), "puts :ok\n").unwrap();
    let (code, out) = run(
        &dir,
        &["-r", ".", "-e", "main.rb", "--platform", "wasm32-wasi"],
    );
    assert_eq!(code, 130, "{out}");
    assert!(out.contains("wasm32-wasi"), "{out}");
    assert!(out.contains("Gemfile"), "{out}");
}

#[test]
fn wasm_with_a_suite_press_is_refused_by_name() {
    let dir = scratch("wasm-suite");
    script_project(&dir);
    let suite = dir.join("suite.yaml");
    fs::write(
        &suite,
        "name: app\nversion: 1.0.0\nentries:\n  - {name: app, root: ., entry: main.rb}\n",
    )
    .unwrap();
    let (code, out) = run(
        &dir,
        &[
            "--suite",
            suite.to_str().unwrap(),
            "--platform",
            "wasm32-wasi",
        ],
    );
    assert_eq!(code, 130, "{out}");
    assert!(out.contains("--suite"), "{out}");
    assert!(out.contains("--platform"), "{out}");
}

#[test]
fn the_wasm_target_names_its_release_asset_spelling_to_the_resolvers() {
    // No wasm runtime or bootstrap line is published: the accepted
    // target reaches the platform-specific resolver and fails there by
    // name — it never falls back to the host platform.
    let dir = scratch("wasm-resolve");
    script_project(&dir);
    let (code, out) = run(
        &dir,
        &[
            "-r",
            ".",
            "-e",
            "main.rb",
            "--platform",
            "wasm32-wasi",
            "-o",
            "app",
        ],
    );
    assert_ne!(code, 0, "{out}");
    // The named refusal is the wasm spellings: the runtime resolver names
    // `wasi-wasm32` in its cache/offline message, the bootstrap resolver in
    // its own — which one fires first depends on the host's store and
    // TEBAKO_OFFLINE (CI sets it), so either named refusal answers.
    assert!(out.contains("wasi-wasm32"), "{out}");
    assert!(
        out.contains("bootstrap") || out.contains("not cached"),
        "{out}"
    );
}

#[test]
fn a_recipe_platform_list_is_honoured_and_ambiguity_refused_by_name() {
    let dir = scratch("recipe");
    script_project(&dir);
    let recipe = dir.join("Tebakofile");
    fs::write(
        &recipe,
        "name: app\nkind: app\nbuild:\n  system: press\n  press: {root: ., entry: main.rb}\n  runtime: {engine: ruby}\nplatforms:\n  - wasm32-wasi\n",
    )
    .unwrap();
    let (code, out) = run(&dir, &["--recipe", recipe.to_str().unwrap()]);
    assert_ne!(code, 0, "{out}");
    // The single declared leg is the target: the resolver looks for the
    // wasm bootstrap spelling.
    assert!(out.contains("wasi-wasm32"), "{out}");

    // Several legs are a feedstock matrix: a single press refuses to
    // pick one silently.
    let multi = dir.join("Tebakofile.multi");
    fs::write(
        &multi,
        "name: app\nkind: app\nbuild:\n  system: press\n  press: {root: ., entry: main.rb}\n  runtime: {engine: ruby}\nplatforms:\n  - aarch64-macos\n  - wasm32-wasi\n",
    )
    .unwrap();
    let (code, out) = run(&dir, &["--recipe", multi.to_str().unwrap()]);
    assert_ne!(code, 0, "{out}");
    assert!(out.contains("aarch64-macos, wasm32-wasi"), "{out}");
    assert!(out.contains("--platform"), "{out}");

    // An explicit --platform picks the leg.
    let (_, out) = run(
        &dir,
        &[
            "--recipe",
            multi.to_str().unwrap(),
            "--platform",
            "wasm32-wasi",
        ],
    );
    assert!(out.contains("wasi-wasm32"), "{out}");
}
