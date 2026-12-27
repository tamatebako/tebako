//! `tebako runtime capabilities <engine>` and the runtime-entry
//! `tebako inspect` capability surface (spec 13 §2a, spec 17 §2.2a):
//! temp TEBAKO_HOMEs with fixture release-index mirrors — no network.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tebako-cli-runtime-caps-it-{tag}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(home: &Path, args: &[&str]) -> (i32, String, String) {
    let mut cmd = Command::new(tebako_bin());
    cmd.args(args).env("TEBAKO_HOME", home);
    let out = cmd.output().unwrap_or_else(|e| panic!("spawn failed: {e}"));
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// A cached ruby runtime entry whose release-index entry carries
/// `extra` (a JSON snippet starting with `, `, or empty).
fn runtime_entry(home: &Path, lv: &str, tebako: &str, extra: &str) -> PathBuf {
    let platform = tpkg::runtime_store::platform_string();
    let dir = home.join(format!("runtimes/ruby-{lv}-{tebako}-{platform}"));
    fs::create_dir_all(&dir).unwrap();
    let exe_name = format!(
        "tebako-runtime-{tebako}-ruby-{lv}-{platform}{}",
        tpkg::runtime_store::exe_suffix()
    );
    let exe = dir.join(&exe_name);
    fs::write(&exe, b"fake runtime exe\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(
        dir.join("manifest.json"),
        format!(
            "[{{\"filename\": \"{exe_name}\", \"tebako_version\": \"{tebako}\", \"ruby_version\": \"{lv}\", \"platform\": \"{platform}\", \"contract_era\": 2, \"contract_version\": 2, \"mount_root\": \"/__tfs__\", \"sha256\": \"{}\"{extra}}}]\n",
            "a".repeat(64)
        ),
    )
    .unwrap();
    dir
}

#[test]
fn runtime_capabilities_reports_declared_and_legacy_lines() {
    let home = scratch("declared");
    // A declared 4.1 line: zjit + free_threaded + an unknown future value.
    runtime_entry(
        &home,
        "4.1.0",
        "0.17.0",
        ", \"capabilities\": [\"zjit\", \"free_threaded\", \"parjit\"]",
    );
    // A legacy line (no capabilities field): version heuristic YJIT.
    runtime_entry(&home, "3.3.14", "0.17.0", "");

    // Human form.
    let (code, stdout, _stderr) = run(&home, &["runtime", "capabilities", "ruby"]);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("ruby 4.1.0 (tebako 0.17.0)"), "{stdout}");
    assert!(
        stdout.contains("capabilities: zjit, free_threaded"),
        "{stdout}"
    );
    assert!(stdout.contains("ignored capabilities: parjit"), "{stdout}");
    assert!(
        stdout.contains("jit policy: zjit (RUBY_ZJIT_ENABLE=1; declared capabilities)"),
        "{stdout}"
    );
    assert!(
        stdout
            .contains("capabilities: (not declared — legacy manifest; version heuristic applies)"),
        "{stdout}"
    );
    if cfg!(windows) {
        assert!(stdout.contains("jit policy: none"), "{stdout}");
    } else {
        assert!(
            stdout.contains("jit policy: yjit (RUBY_YJIT_ENABLE=1; version heuristic)"),
            "{stdout}"
        );
    }

    // Machine form: stdout is the document alone (the banner moves to stderr).
    let (code, stdout, stderr) = run(&home, &["runtime", "capabilities", "ruby", "--json"]);
    assert_eq!(code, 0, "{stderr}");
    let doc = tebako_json::parse(&stdout).expect("stdout is the JSON document alone");
    assert_eq!(
        doc.find("runtime_capabilities_schema")
            .and_then(|v| v.as_u64()),
        Some(1)
    );
    assert_eq!(
        doc.find("engine").and_then(|v| v.as_string()).as_deref(),
        Some("ruby")
    );
    let tebako_json::Value::Array(rows) = doc.find("runtimes").expect("runtimes array") else {
        panic!("runtimes is an array: {stdout}");
    };
    assert_eq!(rows.len(), 2);
    // Rows are ordered by language version (3.3.14 legacy, then 4.1.0).
    let legacy = &rows[0];
    assert_eq!(
        legacy
            .find("lang_version")
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("3.3.14")
    );
    assert_eq!(
        legacy
            .find("capabilities_declared")
            .map(|v| matches!(v, tebako_json::Value::Bool(false))),
        Some(true),
        "{}",
        &stdout
    );
    assert_eq!(
        legacy
            .find("jit_policy_source")
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("version_heuristic")
    );
    if cfg!(windows) {
        assert_eq!(
            legacy.find("jit_policy"),
            Some(&tebako_json::Value::Null),
            "{stdout}"
        );
    } else {
        assert_eq!(
            legacy
                .find("jit_policy")
                .and_then(|v| v.as_string())
                .as_deref(),
            Some("yjit")
        );
    }
    let declared = &rows[1];
    assert_eq!(
        declared
            .find("lang_version")
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("4.1.0")
    );
    assert_eq!(
        declared.find("capabilities"),
        Some(&tebako_json::Value::Array(vec![
            tebako_json::Value::String("zjit".into()),
            tebako_json::Value::String("free_threaded".into()),
        ])),
        "{stdout}"
    );
    assert_eq!(
        declared
            .find("ignored_capabilities")
            .and_then(|v| match v {
                tebako_json::Value::Array(items) => items.first(),
                _ => None,
            })
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("parjit")
    );
    assert_eq!(
        declared
            .find("jit_policy")
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("zjit")
    );
    assert_eq!(
        declared
            .find("jit_policy_source")
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("capabilities")
    );
    assert_eq!(
        declared
            .find("jit_env")
            .and_then(|e| e.find("RUBY_ZJIT_ENABLE"))
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("1")
    );
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn a_declared_jit_capability_of_jit_only_selects_no_default() {
    let home = scratch("jit-only");
    runtime_entry(&home, "4.1.0", "0.17.0", ", \"capabilities\": [\"jit\"]");
    let (code, stdout, _) = run(&home, &["runtime", "capabilities", "ruby", "--json"]);
    assert_eq!(code, 0);
    let doc = tebako_json::parse(&stdout).unwrap();
    let tebako_json::Value::Array(rows) = doc.find("runtimes").unwrap() else {
        panic!("runtimes array");
    };
    assert_eq!(rows[0].find("jit_policy"), Some(&tebako_json::Value::Null));
    assert_eq!(
        rows[0]
            .find("capabilities")
            .and_then(|v| match v {
                tebako_json::Value::Array(items) => items.first(),
                _ => None,
            })
            .and_then(|v| v.as_string())
            .as_deref(),
        Some("jit")
    );
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn a_missing_cached_runtime_is_the_named_69() {
    let home = scratch("missing");
    let (code, _stdout, stderr) = run(&home, &["runtime", "capabilities", "ruby"]);
    assert_eq!(code, 69, "{stderr}");
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn a_missing_engine_argument_is_a_usage_error() {
    let home = scratch("usage");
    let (code, _stdout, stderr) = run(&home, &["runtime", "capabilities"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains("tebako runtime capabilities"), "{stderr}");
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn inspect_of_a_runtime_entry_reports_its_capabilities() {
    let home = scratch("inspect");
    let dir = runtime_entry(
        &home,
        "4.1.0",
        "0.17.0",
        ", \"capabilities\": [\"zjit\", \"musl\"]",
    );

    let path = dir.to_string_lossy().into_owned();
    let (code, stdout, _stderr) = run(&home, &["inspect", &path]);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("class: runtime directory"), "{stdout}");
    assert!(stdout.contains("capabilities: zjit, musl"), "{stdout}");

    let (code, stdout, _stderr) = run(&home, &["inspect", &path, "--json"]);
    assert_eq!(code, 0, "{stdout}");
    // `inspect` keeps its banner on stdout (no machine_stdout contract):
    // the pretty JSON document starts at the brace-led line.
    let start = stdout
        .lines()
        .position(|l| l.starts_with('{'))
        .unwrap_or_else(|| panic!("no JSON document in inspect output: {stdout}"));
    let json: String = stdout.lines().skip(start).collect::<Vec<_>>().join("\n");
    let doc = tebako_json::parse(&json).expect("inspect JSON parses");
    assert_eq!(
        doc.find("capabilities"),
        Some(&tebako_json::Value::Array(vec![
            tebako_json::Value::String("zjit".into()),
            tebako_json::Value::String("musl".into()),
        ])),
        "{stdout}"
    );
    assert_eq!(
        doc.find("capabilities_declared")
            .map(|v| matches!(v, tebako_json::Value::Bool(true))),
        Some(true),
        "{stdout}"
    );
    let _ = fs::remove_dir_all(&home);
}
