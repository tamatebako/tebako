//! Ecosystem delegation hooks (spec 16 §3.7, tebako#1463): the project
//! gate's named refusals (missing lockfile, unsupported manager) through
//! the real binary argv, and the composed dispatch plan (`--plan`) the
//! exact argv/env the delegation produces per ecosystem. Temp homes and
//! seeded store entries only — no network, no runtime execution.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Windows path separators normalized to `/` — the handoff wire's image
/// triple is compared slash-wise on every platform (tebako#1480: the
/// windows-gnu leg rendered `C:\\...\\payloads\\...`).
fn slashed(s: &str) -> String {
    s.replace('\\', "/")
}

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tebako-cli-hooks-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_cli(home: &Path, cwd: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(tebako_bin())
        .args(args)
        .env("TEBAKO_HOME", home)
        .env("TEBAKO_OFFLINE", "1")
        .current_dir(cwd)
        .env_remove("TEBAKO_REQUIRE_SIGNED")
        .env_remove("TEBAKO_AIRGAP")
        .output()
        .unwrap_or_else(|e| panic!("spawn failed: {e}"));
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, text).unwrap();
}

fn ruby_project(dir: &Path, lock: bool) {
    write(&dir.join("Gemfile"), "source \"https://rubygems.org\"\n");
    write(&dir.join("app.rb"), "puts :hi\n");
    if lock {
        write(&dir.join("Gemfile.lock"), "BUNDLED WITH\n   2.5.0\n");
    }
}

fn node_project(dir: &Path, lockfile: Option<&str>) {
    write(
        &dir.join("package.json"),
        "{\"name\":\"demo\",\"bin\":\"cli.js\"}\n",
    );
    if let Some(name) = lockfile {
        write(&dir.join(name), "{}\n");
    }
}

fn python_project(dir: &Path, lockfile: Option<&str>) {
    write(
        &dir.join("pyproject.toml"),
        "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n[project.scripts]\ndemo = \"demo:main\"\n",
    );
    if let Some(name) = lockfile {
        write(&dir.join(name), "idna==3.7\n");
    }
}

fn seed_runtime(home: &Path, engine: &str, lv: &str, tebako_version: &str) {
    let platform = tpkg::runtime_store::platform_string();
    let rdir = home
        .join("runtimes")
        .join(format!("{engine}-{lv}-{tebako_version}-{platform}"));
    fs::create_dir_all(&rdir).unwrap();
    let base = format!("tebako-runtime-{tebako_version}-{lv}-{platform}");
    let exe = if cfg!(windows) {
        format!("{base}.exe")
    } else {
        base.clone()
    };
    fs::write(rdir.join(&exe), b"runtime exe").unwrap();
    fs::write(
        rdir.join("sha256"),
        format!("{}  {exe}\n", tebako_resolve::sha256_hex(b"runtime exe")),
    )
    .unwrap();
    let image = format!("{base}.tfs");
    fs::write(rdir.join(&image), b"runtime image").unwrap();
    fs::write(
        rdir.join(format!("{image}.sha256")),
        format!(
            "{}  {image}\n",
            tebako_resolve::sha256_hex(b"runtime image")
        ),
    )
    .unwrap();
}

/// Seed an installed payload record: image + sha256 sidecar + manifest
/// mirror with one app entrypoint.
fn seed_payload(
    home: &Path,
    name: &str,
    version: &str,
    engine: &str,
    constraint: &str,
    entry_name: &str,
    entry_path: &str,
) {
    let dir = home.join("payloads").join(name);
    fs::create_dir_all(&dir).unwrap();
    let image = dir.join(format!("{version}.tfs"));
    let bytes = format!("fake payload image {name} {version}\n");
    fs::write(&image, &bytes).unwrap();
    fs::write(
        dir.join(format!("{version}.tfs.sha256")),
        format!(
            "{}  {version}.tfs\n",
            tebako_resolve::sha256_hex(bytes.as_bytes())
        ),
    )
    .unwrap();
    write(
        &dir.join(format!("{version}.manifest.yaml")),
        &format!(
            "identity:\n  schema_version: 1\n  kind: app\n  name: {name}\n  version: \"{version}\"\n  producer: {{tool: tests, tool_version: \"1\"}}\n  created: \"2026-01-01T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{tree}\"\n    blob_sha256: {blob}\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  entrypoints:\n    - name: {entry_name}\n      path: {entry_path}\n      runtime_requirement: {{engine: {engine}, constraint: \"{constraint}\"}}\n  platforms: universal\n  capabilities: {{exec: true, read: true}}\n",
            tree = "a".repeat(64),
            blob = "b".repeat(64),
        ),
    );
}

/// Pin the payload version the way a project does (the dispatch chain's
/// project-file link): `demo: <version>` in `.tebako-tools.yaml`.
fn pin_version(proj: &Path, payload: &str, version: &str) {
    write(
        &proj.join(".tebako-tools.yaml"),
        &format!("{payload}: {version}\n"),
    );
}

fn line_with<'a>(stdout: &'a str, prefix: &str) -> Option<&'a str> {
    stdout
        .lines()
        .find(|l| l.starts_with(prefix))
        .map(|l| l.trim_start_matches(prefix))
}

// ---------------------------------------------------------------------
// named refusals (EX_TEBAKO_HOOK, 85)
// ---------------------------------------------------------------------

#[test]
fn the_bundle_hook_refuses_a_project_without_gemfile_lock_by_name() {
    let dir = scratch("bundle-no-lock");
    let home = dir.join("home");
    let proj = dir.join("proj");
    ruby_project(&proj, false);
    let (code, stdout, _stderr) = run_cli(&home, &proj, &["bundle", "exec", "demo"]);
    assert_eq!(
        code,
        i32::from(tebako_cli::hooks::EX_HOOK as u8),
        "{stdout}"
    );
    assert!(stdout.contains("Gemfile.lock"), "{stdout}");
    assert!(stdout.contains("tebako exec --bundle"), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_bundle_hook_refuses_a_non_ruby_project_naming_both_ecosystems() {
    let dir = scratch("bundle-wrong-eco");
    let home = dir.join("home");
    let proj = dir.join("proj");
    node_project(&proj, Some("package-lock.json"));
    let (code, stdout, _stderr) = run_cli(&home, &proj, &["exec", "--bundle", "demo"]);
    assert_eq!(
        code,
        i32::from(tebako_cli::hooks::EX_HOOK as u8),
        "{stdout}"
    );
    assert!(stdout.contains("node project"), "{stdout}");
    assert!(stdout.contains("not a ruby project"), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_uv_hook_names_uv_lock_as_an_unsupported_manager_with_the_export_remedy() {
    let dir = scratch("uv-unsupported");
    let home = dir.join("home");
    let proj = dir.join("proj");
    python_project(&proj, Some("uv.lock"));
    let (code, stdout, _stderr) = run_cli(&home, &proj, &["uv", "run", "demo"]);
    assert_eq!(
        code,
        i32::from(tebako_cli::hooks::EX_HOOK as u8),
        "{stdout}"
    );
    assert!(stdout.contains("uv.lock"), "{stdout}");
    assert!(stdout.contains("uv export"), "{stdout}");
    assert!(stdout.contains("tebako exec --uv"), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_pip_hook_refuses_a_uv_locked_project_by_name() {
    let dir = scratch("pip-uv-locked");
    let home = dir.join("home");
    let proj = dir.join("proj");
    python_project(&proj, Some("uv.lock"));
    let (code, stdout, _stderr) = run_cli(&home, &proj, &["pip", "demo"]);
    assert_eq!(
        code,
        i32::from(tebako_cli::hooks::EX_HOOK as u8),
        "{stdout}"
    );
    assert!(stdout.contains("uv.lock"), "{stdout}");
    assert!(stdout.contains("requirements.txt"), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_uv_hook_refuses_a_pip_locked_project_naming_the_lockfile_it_requires() {
    let dir = scratch("uv-pip-locked");
    let home = dir.join("home");
    let proj = dir.join("proj");
    python_project(&proj, Some("requirements.txt"));
    let (code, stdout, _stderr) = run_cli(&home, &proj, &["exec", "--uv", "demo"]);
    assert_eq!(
        code,
        i32::from(tebako_cli::hooks::EX_HOOK as u8),
        "{stdout}"
    );
    assert!(stdout.contains("requirements.txt"), "{stdout}");
    assert!(stdout.contains("uv.lock"), "{stdout}");
    assert!(stdout.contains("tebako exec --uv"), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_node_hooks_refuse_a_pnpm_locked_project_naming_the_manager() {
    let dir = scratch("node-pnpm");
    let home = dir.join("home");
    let proj = dir.join("proj");
    node_project(&proj, Some("pnpm-lock.yaml"));
    for verb in ["npm", "npx"] {
        let (code, stdout, _stderr) = run_cli(&home, &proj, &[verb, "demo"]);
        assert_eq!(
            code,
            i32::from(tebako_cli::hooks::EX_HOOK as u8),
            "{stdout}"
        );
        assert!(stdout.contains("pnpm-lock.yaml"), "{stdout}");
        assert!(stdout.contains("pnpm"), "{stdout}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_node_hooks_refuse_a_project_without_package_lock_by_name() {
    let dir = scratch("node-no-lock");
    let home = dir.join("home");
    let proj = dir.join("proj");
    node_project(&proj, None);
    let (code, stdout, _stderr) = run_cli(&home, &proj, &["npx", "demo"]);
    assert_eq!(
        code,
        i32::from(tebako_cli::hooks::EX_HOOK as u8),
        "{stdout}"
    );
    assert!(stdout.contains("package-lock.json"), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_hook_in_a_directory_that_is_no_project_is_refused_by_name() {
    let dir = scratch("not-a-project");
    let home = dir.join("home");
    let proj = dir.join("proj");
    fs::create_dir_all(&proj).unwrap();
    let (code, stdout, _stderr) = run_cli(&home, &proj, &["exec", "--pip", "demo"]);
    assert_eq!(
        code,
        i32::from(tebako_cli::hooks::EX_HOOK as u8),
        "{stdout}"
    );
    assert!(stdout.contains("no project detected"), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn hook_usage_errors_are_ex_usage_and_name_the_grammar() {
    let dir = scratch("usage");
    let home = dir.join("home");
    let (code, stdout, _stderr) = run_cli(&home, &dir, &["exec", "demo"]);
    assert_eq!(code, 64, "{stdout}");
    assert!(stdout.contains("a hook manager is required"), "{stdout}");
    assert!(
        stdout.contains("tebako exec (--bundle|--uv|--pip|--npm|--npx)"),
        "{stdout}"
    );
    let (code, stdout, _stderr) = run_cli(&home, &dir, &["exec", "--bundle", "--npm", "demo"]);
    assert_eq!(code, 64, "{stdout}");
    assert!(stdout.contains("two managers"), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------
// the composed plan (`--plan`): exact argv/env per ecosystem
// ---------------------------------------------------------------------

#[test]
fn the_bundle_hook_plan_runs_the_payload_entrypoint_with_its_own_lockfile_bound() {
    let dir = scratch("bundle-plan");
    let home = dir.join("home");
    let proj = dir.join("proj");
    ruby_project(&proj, true);
    seed_payload(
        &home,
        "demo",
        "1.2.3",
        "ruby",
        ">= 3.3, < 5.0",
        "demo",
        "/local/app.rb",
    );
    seed_runtime(&home, "ruby", "4.0.6", "0.18.0");
    pin_version(&proj, "demo", "1.2.3");
    let (code, stdout, stderr) = run_cli(
        &home,
        &proj,
        &[
            "bundle", "exec", "demo", "--plan", "--", "exec", "rake", "test",
        ],
    );
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    assert_eq!(
        line_with(&stdout, "hook="),
        Some("bundle payload=demo@1.2.3")
    );
    assert_eq!(line_with(&stdout, "entry="), Some("demo"));
    let program = line_with(&stdout, "program=").expect("program line");
    assert!(program.contains("tebako-runtime-0.18.0-4.0.6"), "{program}");
    let args: Vec<&str> = stdout
        .lines()
        .filter_map(|l| l.strip_prefix("arg="))
        .collect();
    // argv[0] is the program; the handoff wire then carries the payload
    // image triple, the entrypoint path, and the delegated args with the
    // `exec` word consumed.
    assert_eq!(args[0], program, "{args:?}");
    let triple = args
        .iter()
        .position(|a| *a == "--tebako-image")
        .expect("image triple");
    assert!(
        slashed(args[triple + 1]).ends_with("payloads/demo/1.2.3.tfs:0:/"),
        "{args:?}"
    );
    let entry = args
        .iter()
        .position(|a| *a == "--tebako-entry")
        .expect("entry flag");
    assert_eq!(args[entry + 1], "/local/app.rb", "{args:?}");
    assert_eq!(&args[entry + 2..], &["rake", "test"], "{args:?}");
    assert!(!args.contains(&"exec"), "{args:?}");
    assert_eq!(
        line_with(&stdout, "env=BUNDLE_GEMFILE="),
        Some("/local/Gemfile")
    );
    assert_eq!(
        line_with(&stdout, "env=BUNDLE_PATH="),
        Some("/local/vendor/bundle")
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_python_pip_hook_plan_delegates_to_the_runtime_env_images_own_pip() {
    let dir = scratch("pip-plan");
    let home = dir.join("home");
    let proj = dir.join("proj");
    python_project(&proj, Some("requirements.txt"));
    seed_payload(
        &home,
        "demo",
        "1.0.0",
        "python",
        ">= 3.11",
        "demo",
        "/local/demo",
    );
    seed_runtime(&home, "python", "3.12.7", "0.18.0");
    pin_version(&proj, "demo", "1.0.0");
    let (code, stdout, stderr) =
        run_cli(&home, &proj, &["exec", "--pip", "demo", "--plan", "list"]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    assert_eq!(line_with(&stdout, "hook="), Some("pip payload=demo@1.0.0"));
    assert_eq!(line_with(&stdout, "entry="), Some("pip"));
    let args: Vec<&str> = stdout
        .lines()
        .filter_map(|l| l.strip_prefix("arg="))
        .collect();
    let entry = args
        .iter()
        .position(|a| *a == "--tebako-entry")
        .expect("entry flag");
    assert_eq!(args[entry + 1], "pip", "{args:?}");
    assert_eq!(&args[entry + 2..], &["list"], "{args:?}");
    // The payload's own image stays mounted under the runtime's pip.
    assert!(
        args.iter()
            .any(|a| slashed(a).ends_with("payloads/demo/1.0.0.tfs:0:/")),
        "{args:?}"
    );
    assert!(!stdout.contains("BUNDLE_"), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_node_npm_and_npx_hooks_plan_their_bare_runtime_tool_entries() {
    let dir = scratch("node-plan");
    let home = dir.join("home");
    let proj = dir.join("proj");
    node_project(&proj, Some("package-lock.json"));
    seed_payload(
        &home,
        "demo",
        "2.0.0",
        "node",
        ">= 20",
        "demo",
        "/local/cli.js",
    );
    seed_runtime(&home, "node", "22.11.0", "0.18.0");
    pin_version(&proj, "demo", "2.0.0");
    for (verb, tool, delegated) in [
        ("npm", "npm", vec!["run", "build"]),
        ("npx", "npx", vec!["tsc", "--noEmit"]),
    ] {
        let mut argv = vec![verb, "demo", "--plan", "--"];
        argv.extend(delegated.iter().copied());
        let (code, stdout, stderr) = run_cli(&home, &proj, &argv);
        assert_eq!(code, 0, "{stdout}\n{stderr}");
        assert_eq!(
            line_with(&stdout, "hook="),
            Some(format!("{tool} payload=demo@2.0.0").as_str()),
            "{stdout}"
        );
        assert_eq!(line_with(&stdout, "entry="), Some(tool), "{stdout}");
        let args: Vec<&str> = stdout
            .lines()
            .filter_map(|l| l.strip_prefix("arg="))
            .collect();
        let entry = args
            .iter()
            .position(|a| *a == "--tebako-entry")
            .expect("entry flag");
        assert_eq!(args[entry + 1], tool, "{args:?}");
        assert_eq!(&args[entry + 2..], delegated.as_slice(), "{args:?}");
        assert!(
            args.iter()
                .any(|a| slashed(a).ends_with("payloads/demo/2.0.0.tfs:0:/")),
            "{args:?}"
        );
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_hook_with_no_cached_runtime_is_the_named_unavailable_refusal() {
    let dir = scratch("no-runtime");
    let home = dir.join("home");
    let proj = dir.join("proj");
    ruby_project(&proj, true);
    seed_payload(
        &home,
        "demo",
        "1.2.3",
        "ruby",
        ">= 3.3, < 5.0",
        "demo",
        "/local/app.rb",
    );
    pin_version(&proj, "demo", "1.2.3");
    let (code, stdout, _stderr) = run_cli(&home, &proj, &["bundle", "exec", "demo", "--plan"]);
    assert_eq!(code, 69, "{stdout}");
    assert!(stdout.contains("runtime"), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_hook_on_an_unknown_payload_is_refused_by_name() {
    let dir = scratch("no-payload");
    let home = dir.join("home");
    let proj = dir.join("proj");
    ruby_project(&proj, true);
    let (code, stdout, _stderr) = run_cli(&home, &proj, &["bundle", "exec", "ghost", "--plan"]);
    assert_ne!(code, 0, "{stdout}");
    assert!(stdout.contains("ghost"), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}
