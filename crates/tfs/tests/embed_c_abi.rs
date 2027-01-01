//! The embedding C ABI end-to-end: compile the documented C example
//! (`examples/embedding/c/embed_read.c`) against `<tebako/fs/embed.h>`
//! and the Rust libtfs cdylib with the system C compiler, run it on a
//! fixture image, and check the observable answers (file open, memory
//! open, lazy open, stat, pread, readdir, close, the named last error).
//!
//! Skips (with a message) when no C compiler is available; builds the
//! cdylib itself when `cargo test` has not (cargo test alone builds
//! dependencies as rlibs only) — the same discipline as the contract
//! crate's C harness.
#![cfg(feature = "backend-limnifs")]

mod embed_support;

use std::path::{Path, PathBuf};
use std::process::Command;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn libtfs_cdylib() -> Option<PathBuf> {
    let target_dir = match std::env::var("CARGO_TARGET_DIR") {
        Ok(v) => {
            let p = PathBuf::from(v);
            if p.is_absolute() {
                p
            } else {
                workspace_root().join(p)
            }
        }
        Err(_) => workspace_root().join("target"),
    };
    for profile in ["debug", "release"] {
        for name in ["libtfs.dylib", "libtfs.so", "tfs.dll"] {
            let candidate = target_dir.join(profile).join(name);
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

fn have_cc() -> bool {
    Command::new("cc")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[test]
fn the_c_example_compiles_against_the_header_and_runs() {
    if !have_cc() {
        eprintln!("skipping embedding C example test: no `cc` available");
        return;
    }
    let root = workspace_root();
    let dylib = match libtfs_cdylib() {
        Some(d) => d,
        None => {
            eprintln!("libtfs cdylib not found; building it (`cargo build -p tfs`)");
            let status = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
                .args(["build", "-p", "tfs"])
                .current_dir(&root)
                .status()
                .expect("spawn cargo build -p tfs");
            assert!(status.success(), "cargo build -p tfs failed");
            libtfs_cdylib().expect("cdylib must exist after building it")
        }
    };

    let tmp = tempfile::tempdir().expect("tempdir");
    let image_path = tmp.path().join("fixture.lmfs");
    let image_bytes = embed_support::limnifs_image(&tmp.path().join("tree"));
    std::fs::write(&image_path, &image_bytes).expect("write image");

    let source = root.join("examples/embedding/c/embed_read.c");
    let binary = tmp.path().join("embed_read");
    let compile = Command::new("cc")
        .arg("-O1")
        .arg("-I")
        .arg(root.join("include"))
        .arg(&source)
        .arg(&dylib)
        .arg(format!(
            "-Wl,-rpath,{}",
            dylib.parent().expect("dylib dir").display()
        ))
        .arg("-o")
        .arg(&binary)
        .output()
        .expect("spawn cc");
    assert!(
        compile.status.success(),
        "cc failed:\n{}",
        String::from_utf8_lossy(&compile.stderr)
    );

    let run = Command::new(&binary)
        .arg(&image_path)
        .output()
        .expect("run embed_read");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        run.status.success(),
        "embed_read failed:\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}"
    );
    for expected in [
        "embedding ABI version 1",
        "[file] hello.txt",
        "size=29 content=hello from the embedding ABI",
        "[file] missing path -> errno=2",
        "[memory] hello.txt",
        "\nok\n",
    ] {
        assert!(
            stdout.contains(expected),
            "missing {expected:?} in the C example output:\n{stdout}"
        );
    }
    // The lazy leg either serves the same answer (cdylib built with
    // `backend-remote`) or reports the named capability refusal — never
    // a silent wrong answer.
    assert!(
        stdout.contains("[lazy] hello.txt")
            || stdout.contains("[lazy] not available for this image"),
        "the lazy leg printed neither an answer nor the named refusal:\n{stdout}"
    );
}
