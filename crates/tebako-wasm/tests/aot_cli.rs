//! The `tebako-wasm-aot` operator surface end-to-end (spec 17 §1a): the
//! path derivation, the cache-hit/miss/refusal exit codes, and the
//! precompile verb's engine-feature split.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tebako_wasm::{AotKey, ENGINE_VERSION};

const BIN: &str = env!("CARGO_BIN_EXE_tebako-wasm-aot");

/// A tiny valid WASI command module in WAT text (the engine accepts both
/// binary and text).
const MODULE: &str = r#"(module
  (import "wasi_snapshot_preview1" "proc_exit"
    (func $proc_exit (param i32)))
  (memory (export "memory") 1)
  (func (export "_start") (call $proc_exit (i32.const 0))))"#;

fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let module = tmp.path().join("runtime.wat");
    std::fs::write(&module, MODULE).unwrap();
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    (tmp, module, home)
}

fn run(command: &str, module: &Path, home: &Path) -> Output {
    Command::new(BIN)
        .arg(command)
        .arg(module)
        .arg("--home")
        .arg(home)
        .output()
        .expect("tebako-wasm-aot runs")
}

fn exit_code(out: &Output) -> i32 {
    out.status.code().expect("exit code")
}

#[test]
fn path_prints_the_keyed_entry_under_the_store_home() {
    let (_tmp, module, home) = fixture();
    let out = run("path", &module, &home);
    assert_eq!(
        exit_code(&out),
        0,
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let printed = String::from_utf8(out.stdout).unwrap();
    let key = AotKey::for_module_file(&module, ENGINE_VERSION).unwrap();
    assert_eq!(printed.trim(), key.entry_path(&home).to_string_lossy());
    assert!(printed.trim().contains("wasm-aot"), "{printed}");
}

#[test]
fn check_is_a_miss_then_a_precompiled_hit_then_a_named_tamper_refusal() {
    let (_tmp, module, home) = fixture();
    let key = AotKey::for_module_file(&module, ENGINE_VERSION).unwrap();

    let miss = run("check", &module, &home);
    assert_eq!(exit_code(&miss), 1, "a fresh home is a plain miss");
    assert!(String::from_utf8_lossy(&miss.stdout).starts_with("miss "));

    let pre = run("precompile", &module, &home);
    #[cfg(feature = "wasmtime")]
    {
        assert_eq!(
            exit_code(&pre),
            0,
            "{}",
            String::from_utf8_lossy(&pre.stderr)
        );
        let stdout = String::from_utf8_lossy(&pre.stdout);
        assert!(stdout.starts_with("ok "), "{stdout}");
        assert!(key.entry_path(&home).is_file());
        assert!(key.anchor_path(&home).is_file());

        let hit = run("check", &module, &home);
        assert_eq!(exit_code(&hit), 0);
        assert!(String::from_utf8_lossy(&hit.stdout).starts_with("hit "));

        // Tamper the compiled artifact: check refuses by name (exit 70).
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(
                key.entry_path(&home),
                std::fs::Permissions::from_mode(0o644),
            )
            .unwrap();
        }
        #[cfg(not(unix))]
        {
            let mut perms = std::fs::metadata(key.entry_path(&home))
                .unwrap()
                .permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            std::fs::set_permissions(key.entry_path(&home), perms).unwrap();
        }
        std::fs::write(key.entry_path(&home), b"TAMPERED").unwrap();
        let tampered = run("check", &module, &home);
        assert_eq!(exit_code(&tampered), 70);
        let stderr = String::from_utf8_lossy(&tampered.stderr);
        assert!(stderr.contains("trust anchor pins"), "{stderr}");
    }
    #[cfg(not(feature = "wasmtime"))]
    {
        assert_eq!(
            exit_code(&pre),
            69,
            "without the wasmtime feature precompile names the unlinked engine"
        );
        let stderr = String::from_utf8_lossy(&pre.stderr);
        assert!(stderr.contains("engine not linked"), "{stderr}");
        assert!(!key.entry_path(&home).exists());
    }
}

#[test]
fn usage_errors_exit_64() {
    let out = Command::new(BIN).arg("nope").output().unwrap();
    assert_eq!(exit_code(&out), 64);
    let out = Command::new(BIN).output().unwrap();
    assert_eq!(exit_code(&out), 64);
    let out = Command::new(BIN)
        .args(["path", "x.wasm", "--iterations", "0"])
        .output()
        .unwrap();
    assert_eq!(exit_code(&out), 64);
}
