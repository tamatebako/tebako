//! The `--runtime-profile` press surface at the CLI boundary (spec 03
//! §2.11, spec 05 §5, tebako#1440): a malformed profile refuses by name
//! (full | lean), and a recipe naming a malformed `build.runtime.profile`
//! refuses by name at load — never a silent default.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("tebako-press-profile-{tag}-{}", std::process::id()));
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

#[test]
fn a_malformed_runtime_profile_is_a_named_usage_refusal() {
    let dir = scratch("malformed");
    fs::write(dir.join("main.rb"), "puts :ok\n").unwrap();
    let (code, out) = run(
        &dir,
        &["-r", ".", "-e", "main.rb", "--runtime-profile", "slim"],
    );
    assert_ne!(code, 0, "{out}");
    assert!(out.contains("unknown runtime profile 'slim'"), "{out}");
    assert!(out.contains("full, lean"), "{out}");
}

#[test]
fn a_recipe_naming_a_malformed_runtime_profile_is_refused_by_name() {
    let dir = scratch("recipe");
    fs::write(dir.join("main.rb"), "puts :ok\n").unwrap();
    let recipe = dir.join("Tebakofile");
    fs::write(
        &recipe,
        "build:\n  system: press\n  press:\n    root: \".\"\n    entry: \"main.rb\"\n  runtime:\n    engine: ruby\n    profile: slim\n",
    )
    .unwrap();
    let (code, out) = run(&dir, &["--recipe", recipe.to_str().unwrap()]);
    assert_ne!(code, 0, "{out}");
    assert!(out.contains("build.runtime.profile"), "{out}");
    assert!(out.contains("slim"), "{out}");
    assert!(out.contains("full, lean"), "{out}");
}

#[test]
fn a_suite_press_refuses_a_non_default_runtime_profile_by_name() {
    let dir = scratch("suite");
    let suite = dir.join("suite.yaml");
    fs::write(
        &suite,
        "name: demo\nversion: \"1.0.0\"\nentries:\n  - {name: one, root: \".\", entry: \"main.rb\"}\n",
    )
    .unwrap();
    let (code, out) = run(
        &dir,
        &[
            "--suite",
            suite.to_str().unwrap(),
            "--runtime-profile",
            "lean",
        ],
    );
    assert_ne!(code, 0, "{out}");
    assert!(out.contains("--runtime-profile lean"), "{out}");
    assert!(out.contains("per-entry L1 manifest"), "{out}");
}
