//! Data payloads (`kind: data`, spec 03 §2.2; spec 17 §2.1; tebako#1454)
//! at the CLI boundary: `tebako press --data <dir|file> --mount
//! <guest-path>` produces a bare `.tfs` with a kind-data manifest and no
//! interpreter/entrypoint; `tebako inspect --data` describes it; `tebako
//! exec --mount <slice>:<guest-path>[:ro] -- <cmd>` mounts it into an
//! arbitrary non-tebako binary through the preload shim.
//!
//! The exec proofs skip (pass trivially, with a stderr note) when no C
//! compiler or no built `libtfs_preload` cdylib is available — the
//! e2e.rs skip policy.

#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("tebako-data-payload-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(tebako_bin())
        .args(args)
        .current_dir(dir)
        .env("TEBAKO_HOME", dir.join("home"))
        .env("SOURCE_DATE_EPOCH", "1700000000")
        .output()
        .expect("the CLI binary must run");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn slice_fixture(dir: &Path) -> PathBuf {
    let tree = dir.join("fonts");
    fs::create_dir_all(tree.join("sub")).unwrap();
    fs::write(tree.join("a.txt"), b"hello-data-slice\n").unwrap();
    fs::write(tree.join("sub/b.bin"), b"0123456789").unwrap();
    tree
}

// ---------------------------------------------------------------------
// press --data
// ---------------------------------------------------------------------

#[test]
fn press_data_slice_and_inspect_describes_it() {
    let dir = scratch("press");
    let tree = slice_fixture(&dir);
    let (code, stdout, stderr) = run(
        &dir,
        &[
            "press",
            "--data",
            tree.to_str().unwrap(),
            "--mount",
            "/usr/share/fonts",
            "-o",
            "fonts.tfs",
        ],
    );
    assert_eq!(code, 0, "press --data failed: {stdout}\n{stderr}");
    assert!(
        stdout.contains("kind data") && stdout.contains("mount /usr/share/fonts"),
        "the press names the slice facts: {stdout}"
    );
    let image = dir.join("fonts.tfs");
    assert!(image.is_file(), "the slice image exists");

    // The embedded manifest is the ONE model, kind data, no entrypoint,
    // with the tree hash stamped (spec 03 §7).
    let inspected = tebako_info::payload::inspect_image(&image).unwrap();
    assert!(
        inspected.mount_error.is_none(),
        "{:?}",
        inspected.mount_error
    );
    let manifest = inspected.manifest.as_ref().expect("embedded manifest");
    assert_eq!(manifest.identity.kind, tpkg::PayloadKind::Data);
    assert_eq!(manifest.identity.name, "fonts");
    assert!(
        inspected.manifest_validation.is_none(),
        "{:?}",
        inspected.manifest_validation
    );
    let tpkg::Provides::Data(data) = &manifest.provides else {
        panic!("provides must be the data shape");
    };
    assert_eq!(data.mount_semantics.suggested, "/usr/share/fonts");
    assert!(!data.capabilities.exec && data.capabilities.read);
    assert!(
        manifest.identity.digest.tree_hash != format!("sha256:{}", "0".repeat(64)),
        "the image build stamps the tree hash: {}",
        manifest.identity.digest.tree_hash
    );

    // `tebako inspect --data` describes the slice.
    let (code, stdout, stderr) = run(&dir, &["inspect", "--data", "fonts.tfs"]);
    assert_eq!(code, 0, "inspect --data failed: {stdout}\n{stderr}");
    assert!(
        stdout.contains("kind: data  name: fonts  version: 2023-11-14T22:13:20Z"),
        "{stdout}"
    );
    assert!(
        stdout.contains("mount: /usr/share/fonts  (suggested)"),
        "{stdout}"
    );
    assert!(
        stdout.contains("capabilities: read-only (exec: false, read: true)"),
        "{stdout}"
    );
    assert!(
        stdout.contains("entries: 2 files, 1 directories, 0 symlinks"),
        "{stdout}"
    );
    assert!(stdout.contains("size: "), "{stdout}");
    assert!(stdout.contains("tree_hash sha256:"), "{stdout}");

    // The JSON twin carries the data block.
    let (code, stdout, stderr) = run(&dir, &["inspect", "--data", "--json", "fonts.tfs"]);
    assert_eq!(code, 0, "inspect --data --json failed: {stdout}\n{stderr}");
    // `inspect` keeps its banner on stdout (no machine_stdout contract);
    // the JSON document follows it.
    let json_text = stdout
        .get(stdout.find('{').expect("a JSON document")..)
        .expect("utf-8 boundary");
    let doc = tebako_json::parse(json_text.trim()).unwrap();
    let data = doc.find("data").expect("data key");
    assert_eq!(
        data.find("mount").and_then(|v| v.as_string()).as_deref(),
        Some("/usr/share/fonts")
    );
    assert_eq!(data.find("files").and_then(|v| v.as_u64()), Some(2));
    assert_eq!(data.find("directories").and_then(|v| v.as_u64()), Some(1));
    assert_eq!(
        data.find("content_bytes").and_then(|v| v.as_u64()),
        Some(27)
    );
    assert!(matches!(
        data.find("read_only"),
        Some(tebako_json::Value::Bool(true))
    ));
}

#[test]
fn press_data_is_deterministic_under_source_date_epoch() {
    let dir = scratch("determinism");
    let tree = slice_fixture(&dir);
    for sub in ["one", "two"] {
        let cwd = dir.join(sub);
        fs::create_dir_all(&cwd).unwrap();
        let (code, stdout, stderr) = run(
            &cwd,
            &[
                "press",
                "--data",
                tree.to_str().unwrap(),
                "--mount",
                "/usr/share/fonts",
                "-o",
                "fonts.tfs",
            ],
        );
        assert_eq!(code, 0, "press --data failed: {stdout}\n{stderr}");
    }
    let a = fs::read(dir.join("one/fonts.tfs")).unwrap();
    let b = fs::read(dir.join("two/fonts.tfs")).unwrap();
    assert_eq!(
        a, b,
        "two presses of one tree at one SOURCE_DATE_EPOCH must be byte-identical"
    );
}

#[test]
fn press_data_single_file_lands_at_the_image_root() {
    let dir = scratch("file");
    let file = dir.join("weights.bin");
    fs::write(&file, b"12345").unwrap();
    let (code, stdout, stderr) = run(
        &dir,
        &[
            "press",
            "--data",
            file.to_str().unwrap(),
            "--mount",
            "/models/weights",
            "-o",
            "weights-slice.tfs",
        ],
    );
    assert_eq!(code, 0, "press --data <file> failed: {stdout}\n{stderr}");
    let image = dir.join("weights-slice.tfs");
    let inspected = tebako_info::payload::inspect_image(&image).unwrap();
    let manifest = inspected.manifest.expect("manifest");
    assert_eq!(manifest.identity.name, "weights-slice");
    let mount = tfs::mount::build_from_file(&image.to_string_lossy(), "/data").unwrap();
    let mut buf = [0u8; 16];
    let n = mount.backend.pread("weights.bin", &mut buf, 0).unwrap();
    assert_eq!(
        &buf[..n],
        b"12345",
        "the single file lands at the image root"
    );
    let (code, stdout, _stderr) = run(&dir, &["inspect", "--data", "weights-slice.tfs"]);
    assert_eq!(code, 0, "{stdout}");
    assert!(
        stdout.contains("entries: 1 files, 0 directories"),
        "{stdout}"
    );
}

#[test]
fn press_data_refusals_are_named() {
    let dir = scratch("refusals");
    let tree = slice_fixture(&dir);
    let tree_arg = tree.to_str().unwrap();

    // --data requires an absolute --mount.
    let (code, _stdout, stderr) = run(&dir, &["press", "--data", tree_arg, "-o", "x.tfs"]);
    assert_ne!(code, 0);
    assert!(
        stderr.contains("--mount"),
        "missing mount names the flag: {stderr}"
    );
    let (code, _stdout, stderr) = run(
        &dir,
        &[
            "press", "--data", tree_arg, "--mount", "relative", "-o", "x.tfs",
        ],
    );
    assert_ne!(code, 0);
    assert!(stderr.contains("absolute guest path"), "{stderr}");

    // An application-press option does not combine with --data.
    let (code, _stdout, stderr) = run(
        &dir,
        &[
            "press", "--data", tree_arg, "--mount", "/data", "-e", "app.rb", "-o", "x.tfs",
        ],
    );
    assert_ne!(code, 0);
    assert!(
        stderr.contains("-e/--entry-point") && stderr.contains("does not combine with --data"),
        "{stderr}"
    );

    // A source carrying its own payload manifest is refused by name (the
    // verb authors the slice's manifest — it never discards the author's).
    fs::create_dir_all(tree.join("__tpkg__")).unwrap();
    fs::write(tree.join("__tpkg__/manifest.yaml"), "identity: {}\n").unwrap();
    let (code, stdout, stderr) = run(
        &dir,
        &[
            "press", "--data", tree_arg, "--mount", "/data", "-o", "x.tfs",
        ],
    );
    assert_eq!(code, 130, "the packaging-error code: {stdout}\n{stderr}");
    assert!(
        stdout.contains("already carries a payload manifest"),
        "{stdout}\n{stderr}"
    );
}

#[test]
fn inspect_data_refuses_a_non_data_image() {
    let dir = scratch("nondata");
    // A zip image carrying a kind: app manifest (a plain fixture image).
    let image = dir.join("app.tfs");
    {
        let file = fs::File::create(&image).unwrap();
        let mut zw = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("__tpkg__/manifest.yaml", opts).unwrap();
        use std::io::Write as _;
        write!(
            zw,
            "identity:\n  schema_version: 1\n  kind: app\n  name: app\n  version: 1.0\n  \
             producer: {{tool: probe, tool_version: 1}}\n  created: \"2026-07-26T00:00:00Z\"\n  \
             digest: {{tree_hash: \"sha256:{z}\", blob_sha256: \"{z}\"}}\n  \
             signing: {{state: unsigned}}\n  encryption: {{state: none}}\n\
             provides:\n  entrypoints: [{{name: app, path: /bin/app}}]\n  \
             platforms: universal\n  capabilities: {{exec: true, read: true}}\n",
            z = "0".repeat(64)
        )
        .unwrap();
        zw.finish().unwrap();
    }
    let (code, stdout, stderr) = run(&dir, &["inspect", "--data", "app.tfs"]);
    assert_eq!(
        code, 65,
        "a non-data image is a named refusal: {stdout}\n{stderr}"
    );
    let text = format!("{stdout}{stderr}");
    assert!(
        text.contains("not a data slice") && text.contains("kind app"),
        "the refusal names the actual kind: {text}"
    );
}

// ---------------------------------------------------------------------
// exec --mount (the preload shim into an arbitrary non-tebako binary)
// ---------------------------------------------------------------------

fn shim_path() -> Option<PathBuf> {
    let name = if cfg!(target_os = "macos") {
        "libtfs_preload.dylib"
    } else {
        "libtfs_preload.so"
    };
    let target = match std::env::var("CARGO_TARGET_DIR") {
        Ok(t) => PathBuf::from(t),
        Err(_) => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"),
    };
    for profile in ["debug", "release"] {
        for cand in [
            target.join(profile).join(name),
            target.join(profile).join("deps").join(name),
        ] {
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

fn cc_available() -> bool {
    Command::new("cc")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn compile_probe(name: &str, out_dir: &Path) -> PathBuf {
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../libtfs-preload/tests/fixtures")
        .join(format!("{name}.c"));
    let out = out_dir.join(name);
    let o = Command::new("cc")
        .arg("-O2")
        .arg("-o")
        .arg(&out)
        .arg(&src)
        .output()
        .expect("spawn cc");
    assert!(
        o.status.success(),
        "cc failed for {}: {}",
        src.display(),
        String::from_utf8_lossy(&o.stderr)
    );
    out
}

#[test]
fn exec_mounts_a_data_slice_into_an_arbitrary_binary() {
    let Some(shim) = shim_path() else {
        eprintln!("skip: libtfs_preload cdylib not built (run `cargo build -p libtfs-preload`)");
        return;
    };
    if !cc_available() {
        eprintln!("skip: no C compiler (`cc`) on PATH");
        return;
    }
    let dir = scratch("exec");
    let tree = slice_fixture(&dir);
    let (code, stdout, stderr) = run(
        &dir,
        &[
            "press",
            "--data",
            tree.to_str().unwrap(),
            "--mount",
            "/usr/share/fonts",
            "-o",
            "fonts.tfs",
        ],
    );
    assert_eq!(code, 0, "press --data failed: {stdout}\n{stderr}");
    let slice = dir.join("fonts.tfs");
    let print_data = compile_probe("print-data", &dir);
    let write_file = compile_probe("write-file", &dir);
    let guest = format!("/tbkexec{}", std::process::id());
    let mounted = format!("{}:{}", slice.display(), guest);

    // The arbitrary non-tebako binary reads from the slice.
    let path = format!("{guest}/a.txt");
    let out = Command::new(tebako_bin())
        .args([
            "exec",
            "--mount",
            mounted.as_str(),
            "--",
            print_data.to_str().unwrap(),
            path.as_str(),
        ])
        .current_dir(&dir)
        .env("TEBAKO_HOME", dir.join("home"))
        .env("TEBAKO_TFS_PRELOAD", &shim)
        .output()
        .expect("run tebako exec");
    assert_eq!(
        out.status.code(),
        Some(0),
        "tebako exec read failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"hello-data-slice\n");

    // A write attempt through the same mount fails read-only: an
    // overwrite of an in-image file and a create inside an in-image
    // directory (a held tree — spec 24 §5's write gate).
    let overwrite = format!("{guest}/a.txt");
    let out = Command::new(tebako_bin())
        .args([
            "exec",
            "--mount",
            mounted.as_str(),
            "--",
            write_file.to_str().unwrap(),
            overwrite.as_str(),
        ])
        .current_dir(&dir)
        .env("TEBAKO_HOME", dir.join("home"))
        .env("TEBAKO_TFS_PRELOAD", &shim)
        .output()
        .expect("run tebako exec");
    assert_ne!(
        out.status.code(),
        Some(0),
        "an overwrite inside the slice must fail"
    );
    let stderr = String::from_utf8_lossy(&out.stderr).to_lowercase();
    assert!(
        stderr.contains("read-only"),
        "the refusal names read-only: {stderr}"
    );

    let created = format!("{guest}/sub/new.txt");
    let ro_mount = format!("{mounted}:ro");
    let out = Command::new(tebako_bin())
        .args([
            "exec",
            "--mount",
            ro_mount.as_str(),
            "--",
            write_file.to_str().unwrap(),
            created.as_str(),
        ])
        .current_dir(&dir)
        .env("TEBAKO_HOME", dir.join("home"))
        .env("TEBAKO_TFS_PRELOAD", &shim)
        .output()
        .expect("run tebako exec");
    assert_ne!(
        out.status.code(),
        Some(0),
        "a write into the slice must fail"
    );
    let stderr = String::from_utf8_lossy(&out.stderr).to_lowercase();
    assert!(
        stderr.contains("read-only"),
        "the refusal names read-only: {stderr}"
    );

    // `:rw` is the mount grammar's named refusal, echoed before any exec.
    let rw_mount = format!("{}:{guest}:rw", slice.display());
    let out = Command::new(tebako_bin())
        .args([
            "exec",
            "--mount",
            rw_mount.as_str(),
            "--",
            print_data.to_str().unwrap(),
            path.as_str(),
        ])
        .current_dir(&dir)
        .env("TEBAKO_HOME", dir.join("home"))
        .env("TEBAKO_TFS_PRELOAD", &shim)
        .output()
        .expect("run tebako exec");
    assert_ne!(out.status.code(), Some(0));
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text.contains("access 'rw'") && text.contains("read-only"),
        "the :rw refusal is named: {text}"
    );

    // No --mount: usage refusal.
    let out = Command::new(tebako_bin())
        .args(["exec", "--", print_data.to_str().unwrap(), path.as_str()])
        .current_dir(&dir)
        .env("TEBAKO_HOME", dir.join("home"))
        .output()
        .expect("run tebako exec");
    assert_ne!(out.status.code(), Some(0));
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("--mount"), "{text}");
}
