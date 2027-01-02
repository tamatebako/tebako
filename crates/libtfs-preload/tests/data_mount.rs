//! E2E proofs for the data-slice mount grant (spec 07 §8 tier 1, spec 17
//! §2.1, tebako#1454): `TEBAKO_MOUNT=<slice>:<guest-path>[:ro]` exposes a
//! `kind: data` `.tfs` to ANY dynamic binary through the preload shim —
//! no interpreter, no tebako runtime, no extraction.
//!
//! Each test injects the built `libtfs_preload` cdylib into the compiled
//! C probes (`tests/fixtures/print-data.c`, `write-file.c`) via
//! `DYLD_INSERT_LIBRARIES` (macOS) / `LD_PRELOAD` (linux) and asserts
//! observable outcomes:
//!
//! - the slice mounts at the granted guest path and a file read lands;
//! - the mount is read-only: an open-for-write and a create both fail
//!   EROFS;
//! - without the grant the guest path is invisible (ENOENT under the open
//!   policy, the named EACCES refusal under `TEBAKO_JAIL=deny`);
//! - a LAZY_SEEDING slices fetches only the touched block groups (the
//!   seeded-block set covers strictly fewer groups than the image spans);
//! - `:rw` is the mount grammar's named refusal (EX_CONFIG 78, naming
//!   `TEBAKO_MOUNT`).
//!
//! Skip policy matches `e2e.rs`: skip (pass trivially, with a note) when
//! no C compiler (`cc`) is on PATH or the cdylib was not built in the
//! target dir; a cc that EXISTS but fails to compile is a hard failure.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

const SECRET: &[u8] = b"data-slice-secret\n";

fn target_dir() -> PathBuf {
    if let Ok(t) = std::env::var("CARGO_TARGET_DIR") {
        let p = PathBuf::from(t);
        if p.is_absolute() {
            return p;
        }
        return Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(p);
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target")))
}

fn shim_path() -> Option<PathBuf> {
    let name = if cfg!(target_os = "macos") {
        "libtfs_preload.dylib"
    } else {
        "libtfs_preload.so"
    };
    let target = target_dir();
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

fn preload_var() -> &'static str {
    if cfg!(target_os = "macos") {
        "DYLD_INSERT_LIBRARIES"
    } else {
        "LD_PRELOAD"
    }
}

struct Fixture {
    dir: PathBuf,
    shim: PathBuf,
    /// The data slice image (a bare limnifs `.tfs`).
    slice: PathBuf,
    /// The `print-data` probe (reads a path, exit code = errno on failure).
    print_data: PathBuf,
    /// The `write-file` probe (opens O_WRONLY|O_CREAT|O_TRUNC, exit code =
    /// errno on failure).
    write_file: PathBuf,
    /// A unique guest path (never collides with a host directory).
    guest: String,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn fixtures() -> Option<&'static Fixture> {
    static FIX: OnceLock<Option<Fixture>> = OnceLock::new();
    FIX.get_or_init(build_fixtures).as_ref()
}

fn build_fixtures() -> Option<Fixture> {
    let Some(shim) = shim_path() else {
        eprintln!(
            "skip: libtfs_preload cdylib not found in the target dir \
             (build it with `cargo build -p libtfs-preload`)"
        );
        return None;
    };
    if !cc_available() {
        eprintln!("skip: no C compiler (`cc`) on PATH");
        return None;
    }
    let dir = std::env::temp_dir().join(format!("libtfs-preload-data-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = std::fs::canonicalize(&dir).unwrap();
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let compile = |name: &str| -> PathBuf {
        let out = bin.join(name);
        let o = Command::new("cc")
            .arg("-O2")
            .arg("-o")
            .arg(&out)
            .arg(src_dir.join(format!("{name}.c")))
            .output()
            .expect("spawn cc");
        assert!(
            o.status.success(),
            "cc failed for {name}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        out
    };
    let print_data = compile("print-data");
    let write_file = compile("write-file");

    // The data slice: a plain limnifs image holding data/secret.txt.
    let tree = dir.join("tree");
    std::fs::create_dir_all(tree.join("data")).unwrap();
    std::fs::write(tree.join("data/secret.txt"), SECRET).unwrap();
    let slice = dir.join("slice.tfs");
    write_limnifs(&tree, &slice);

    Some(Fixture {
        dir,
        shim,
        slice,
        print_data,
        write_file,
        guest: format!("/tbkdata{}", std::process::id()),
    })
}

fn write_limnifs(tree: &Path, out: &Path) {
    let mut config = limnifs_write::WriteConfig::default_v0_1();
    config.dictionaries.enabled = false;
    let artifact = limnifs_write::write_directory_with_config(tree, &config).unwrap();
    assert!(
        artifact.metadata_sidecar.is_none(),
        "the fixture keeps its metadata inline"
    );
    let mut image = artifact.bytes;
    for slab in &artifact.slabs {
        image.extend_from_slice(&slab.bytes);
    }
    std::fs::write(out, &image).unwrap();
}

/// Run one probe with the shim injected and the given mount env; returns
/// (exit code, stdout, stderr).
fn run_probe(fx: &Fixture, probe: &Path, arg: &str, env: &[(&str, &str)]) -> (i32, String, String) {
    let mut cmd = Command::new(probe);
    cmd.arg(arg)
        .env(preload_var(), &fx.shim)
        .env_remove("TEBAKO_TFS_MOUNTS")
        .env_remove("TEBAKO_MOUNT")
        .env_remove("TEBAKO_JAIL")
        .env_remove("TEBAKO_JAIL_SOURCE")
        .env_remove("TEBAKO_JAIL_JOURNAL");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("spawn probe");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn a_data_slice_mounts_into_an_arbitrary_binary_and_the_read_lands() {
    let Some(fx) = fixtures() else { return };
    let path = format!("{}/data/secret.txt", fx.guest);
    let mount = format!("{}:{}", fx.slice.display(), fx.guest);
    let (code, stdout, stderr) = run_probe(
        fx,
        &fx.print_data,
        &path,
        &[("TEBAKO_MOUNT", mount.as_str())],
    );
    assert_eq!(code, 0, "print-data failed: {stderr}");
    assert_eq!(
        stdout.as_bytes(),
        SECRET,
        "the read must come from the slice"
    );
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");

    // The explicit `:ro` spelling is the same grant (the only access the
    // read-only VFS honors).
    let mount_ro = format!("{}:{}:ro", fx.slice.display(), fx.guest);
    let (code, stdout, stderr) = run_probe(
        fx,
        &fx.print_data,
        &path,
        &[("TEBAKO_MOUNT", mount_ro.as_str())],
    );
    assert_eq!(code, 0, "print-data failed: {stderr}");
    assert_eq!(stdout.as_bytes(), SECRET);
}

#[test]
fn a_data_slice_is_read_only() {
    let Some(fx) = fixtures() else { return };
    let mount = format!("{}:{}", fx.slice.display(), fx.guest);
    // Truncating an existing slice file: EROFS (the probe exits with errno).
    let existing = format!("{}/data/secret.txt", fx.guest);
    let (code, _stdout, stderr) = run_probe(
        fx,
        &fx.write_file,
        &existing,
        &[("TEBAKO_MOUNT", mount.as_str())],
    );
    assert_eq!(
        code,
        libc::EROFS,
        "an overwrite of a slice file must fail EROFS, got {code}: {stderr}"
    );
    assert!(
        stderr.to_lowercase().contains("read-only"),
        "the refusal names read-only: {stderr}"
    );
    // Creating a new file inside a held tree: EROFS too.
    let created = format!("{}/data/new.txt", fx.guest);
    let (code, _stdout, stderr) = run_probe(
        fx,
        &fx.write_file,
        &created,
        &[("TEBAKO_MOUNT", mount.as_str())],
    );
    assert_eq!(
        code,
        libc::EROFS,
        "a create inside the slice must fail EROFS, got {code}: {stderr}"
    );
}

#[test]
fn without_the_mount_grant_the_slice_path_is_invisible() {
    let Some(fx) = fixtures() else { return };
    let path = format!("{}/data/secret.txt", fx.guest);
    // No TEBAKO_MOUNT: the guest path is an ordinary host path — the open
    // policy answers ENOENT (the slice is never mounted), and the deny
    // policy answers its named EACCES refusal.
    let (code, stdout, stderr) = run_probe(fx, &fx.print_data, &path, &[]);
    assert_eq!(
        code,
        libc::ENOENT,
        "ungranted path must be ENOENT: {stderr}"
    );
    assert!(stdout.is_empty(), "no content may leak: {stdout}");
    let (code, stdout, stderr) = run_probe(fx, &fx.print_data, &path, &[("TEBAKO_JAIL", "deny")]);
    assert_eq!(
        code,
        libc::EACCES,
        "under deny the ungranted path is the named EACCES refusal: {stderr}"
    );
    assert!(stdout.is_empty(), "no content may leak: {stdout}");
}

#[test]
fn a_lazy_data_slice_fetches_only_the_touched_groups() {
    let Some(fx) = fixtures() else { return };
    // A LAZY_SEEDING data slice: the image is ABSENT from the entry dir;
    // the seed descriptor points at the origin (file://), whose blksum
    // sidecar anchors the per-group digests. The payload is ~9 MiB of
    // incompressible bytes so the image spans several block groups — a
    // fully-seeded read would prove nothing about laziness.
    let root = fx.dir.join("lazy-tree");
    std::fs::create_dir_all(root.join("data")).unwrap();
    std::fs::write(root.join("data/secret.txt"), SECRET).unwrap();
    let mut big = vec![0u8; 9 * 1024 * 1024];
    let mut state = 0x9E3779B97F4A7C15u64;
    for chunk in big.chunks_mut(8) {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        let bytes = state.wrapping_mul(0x2545F4914F6CDD1D).to_le_bytes();
        chunk.copy_from_slice(&bytes[..chunk.len()]);
    }
    std::fs::write(root.join("data/big.bin"), &big).unwrap();
    let origin = fx.dir.join("lazy-origin");
    std::fs::create_dir_all(&origin).unwrap();
    let origin_image = origin.join("image.tfs");
    write_limnifs(&root, &origin_image);
    let image_bytes = std::fs::read(&origin_image).unwrap();
    let blksum = tpkg::lazy::Blksum::from_image_bytes(&image_bytes);
    std::fs::write(origin.join("image.tfs.blksum.json"), blksum.render()).unwrap();
    let entry = fx.dir.join("lazy-entry");
    std::fs::create_dir_all(&entry).unwrap();
    let seed = tpkg::lazy::LazySeed {
        source: format!("file://{}", origin_image.display()),
        sha256: blksum.sha256.clone(),
        blksum_sha256: tpkg::lazy::sha256_hex(blksum.render().as_bytes()),
        size_bytes: blksum.size_bytes,
        group_count: blksum.group_count(),
        startup: Vec::new(),
    };
    tpkg::lazy::write_descriptor(&entry, "image.tfs", &seed).unwrap();
    let lazy_image = entry.join("image.tfs");
    assert!(!lazy_image.exists(), "the fixture is LAZY_SEEDING");
    let groups = blksum.group_count();
    assert!(groups > 1, "the fixture spans several groups ({groups})");

    let guest = format!("/tbklazy{}", std::process::id());
    let mount = format!("{}:{}", lazy_image.display(), guest);
    let path = format!("{guest}/data/secret.txt");
    let (code, stdout, stderr) = run_probe(
        fx,
        &fx.print_data,
        &path,
        &[("TEBAKO_MOUNT", mount.as_str())],
    );
    assert_eq!(code, 0, "lazy print-data failed: {stderr}");
    assert_eq!(stdout.as_bytes(), SECRET);

    // Only touched groups were fetched into the block cache.
    let blocks = tpkg::lazy::blocks_dir(&entry, "image.tfs");
    let seeded = tpkg::lazy::scan_blocks(&blocks, blksum.size_bytes).unwrap();
    assert!(!seeded.is_empty(), "the touch fetched at least one group");
    assert!(
        (seeded.len() as u64) < groups,
        "lazy: the read must not fetch the whole image ({} of {groups} groups)",
        seeded.len()
    );
}

#[test]
fn rw_access_and_malformed_mount_specs_are_named_ex_config_refusals() {
    let Some(fx) = fixtures() else { return };
    let path = format!("{}/data/secret.txt", fx.guest);
    let rw = format!("{}:{}:rw", fx.slice.display(), fx.guest);
    let (code, _stdout, stderr) =
        run_probe(fx, &fx.print_data, &path, &[("TEBAKO_MOUNT", rw.as_str())]);
    assert_eq!(code, 78, "EX_CONFIG expected: {stderr}");
    assert!(
        stderr.contains("TEBAKO_MOUNT") && stderr.contains("read-only"),
        "the refusal names the variable and the read-only rule: {stderr}"
    );
    // A malformed entry (no mount point) is refused by name too.
    let bad = fx.slice.display().to_string();
    let (code, _stdout, stderr) =
        run_probe(fx, &fx.print_data, &path, &[("TEBAKO_MOUNT", bad.as_str())]);
    assert_eq!(code, 78, "EX_CONFIG expected: {stderr}");
    assert!(
        stderr.contains("TEBAKO_MOUNT") && stderr.contains("image[:slot]:mount"),
        "the refusal names the variable and the grammar: {stderr}"
    );
}
