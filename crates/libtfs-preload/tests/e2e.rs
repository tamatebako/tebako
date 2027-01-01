//! E2E proofs for the preload interposition shim (spec 07 §8 tier 1).
//!
//! Each test injects the built `libtfs_preload` cdylib into a tiny
//! dynamically-linked C tool via `DYLD_INSERT_LIBRARIES` (macOS) /
//! `LD_PRELOAD` (linux) and asserts observable behavior:
//!
//! - memfs read/stat/readdir with NO extraction,
//! - host passthrough (inert shim and open policy),
//! - the spec 08 jail (deny → EACCES; memfs unaffected; ro grant → EROFS
//!   on writes; rw grant passes),
//! - the grandchild staying in the VFS (env propagation),
//! - the slot form of `TEBAKO_TFS_MOUNTS` (spec 17 §2.1): a packaged
//!   payload's slot mounts its region, the child hand-off preserves it,
//!   and resolution failures are named EX_CONFIG errors,
//! - dlopen of a memfs library via the dlmap2file host cache,
//! - the linux LFS64+fortify surface the JDK needs (lseek64 SEEK_END
//!   probe, __read_chk fortified read, __fxstat64, anonymous mmap with
//!   the fd -1 bit-test lie, mmap64 CEN window on a flagged memfs fd —
//!   spec 22 class E),
//! - the tebako#439 alias surface (fopen64/openat64/__openat_2/
//!   __fxstatat64 — the LFS64/fortify/versioned twins of already-covered
//!   names, incl. OpenSSL 3.6's `openssl_fopen` → `fopen64`): the jail
//!   gates each alias exactly like its plain-name twin,
//! - the realpath family (spec 07 §8): glibc's realpath walks the
//!   path with libc-internal aliases no PLT interpose sees, so covered
//!   paths must be answered by the shim with the MOUNT spelling — never
//!   the host-canonicalized one (the dogfood linux-gnu jing
//!   ClassNotFound: usrmerge /lib→usr/lib leaked into the JDK's
//!   URLClassPath on a root-mounted payload),
//! - the vfork arm of the fork guard: atfork handlers never run for
//!   vfork(2), so the pid gate passes a vfork child's engine entries to
//!   the host libc (the dash vfork+lazy-init deadlock),
//! - the tebako#1149 virtual-cwd pair: `getcwd(NULL, 0)` under a
//!   recorded virtual cwd answers a malloc copy (ruby `ruby_getcwd`'s
//!   shape), and a vfork child's `chdir` never poisons the calling
//!   thread's cell (ruby's spawn `chdir:` shape),
//! - named errors + EX_CONFIG (78) on misformatted env.
//!
//! Skip policy (documented in the crate README/spec): tests SKIP (pass
//! trivially, with a note on stderr) when no C compiler (`cc`) is on PATH
//! or the cdylib was not built in the target dir (e.g. under
//! `cargo test -p tfs-cli` alone). A cc that EXISTS but fails to compile
//! is a hard failure, never a silent skip.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

const SECRET: &str = "VFS-SECRET-E2E\n";
const MOUNT: &str = "/tfs";

// ---------------------------------------------------------------------
// Fixture: compiled C tools + a zip image + the shim path
// ---------------------------------------------------------------------

struct Fixtures {
    /// Temp root (canonicalized — jail prefix matching compares canonical
    /// forms, and macOS temp dirs live behind /var -> /private/var).
    dir: PathBuf,
    /// The test image (zip backend).
    zip: PathBuf,
    /// The stitched package: the zip image as slot 0 plus a tpkg trailer
    /// (spec 17 §2.1's slot-form proofs).
    pkg: PathBuf,
    /// The fork-exec test image (DWARFS backend — the fork/exec
    /// regression needs a backend with a worker pool; zip has none).
    dwarfs: PathBuf,
    /// The built shim cdylib.
    shim: PathBuf,
    /// The LAZY_SEEDING entry's image path (the image ABSENT; the seed
    /// descriptor and blksum sidecar beside it) and the bytes its
    /// `data/secret.txt` holds.
    lazy: PathBuf,
    lazy_secret: Vec<u8>,
    /// A host directory with one readable file (jail grant fixture).
    work: PathBuf,
    /// The Rust dynamic tool (roadmap 39), when rustc is available.
    rust_tool: Option<PathBuf>,
}

fn target_dir() -> PathBuf {
    if let Ok(t) = std::env::var("CARGO_TARGET_DIR") {
        return PathBuf::from(t);
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .canonicalize()
        .unwrap()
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

fn compile(cc: &str, src: &Path, out: &Path, extra: &[&str]) {
    let o = Command::new(cc)
        .arg("-O2")
        .arg("-o")
        .arg(out)
        .arg(src)
        .args(extra)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "cc failed for {}: {}",
        src.display(),
        String::from_utf8_lossy(&o.stderr)
    );
}

fn fixtures() -> Option<&'static Fixtures> {
    static FIX: OnceLock<Option<Fixtures>> = OnceLock::new();
    FIX.get_or_init(build_fixtures).as_ref()
}

fn build_fixtures() -> Option<Fixtures> {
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

    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let dir = std::env::temp_dir().join(format!("libtfs-preload-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = std::fs::canonicalize(&dir).unwrap();

    // Compile the tools (dynamic linking is the default; that is the whole
    // point — the shim interposes the libc they link against).
    for name in [
        "print-data",
        "env-probe",
        "list-dir",
        "dl-user",
        "spawn-self",
        "mk-dir",
        "at-probe",
        "spawn-helper",
        "dir-stream",
        "mmap-probe",
        "map-tier-probe",
        "close-probe",
        "fcntl-probe",
        "dup-probe",
        "fopen-probe",
        "fork-exec",
        "alias-probe",
        "realpath-probe",
        "getcwd-probe",
        "getcwd-held-probe",
        "vfork-probe",
        "vcwd-probe",
        "connect-probe",
        "write-file",
        "path-ops",
    ] {
        let src = src_dir.join(format!("{name}.c"));
        let out = dir.join("bin").join(name);
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        let extra: &[&str] = if name == "dl-user" && cfg!(target_os = "linux") {
            &["-ldl"]
        } else if name == "mmap-probe" && cfg!(target_os = "linux") {
            // fortify + LFS64: the probe's read/fstat compile to
            // __read_chk/__fxstat64 — the JDK's exact fortified entry
            // points (spec 22 class E).
            &["-D_FORTIFY_SOURCE=2", "-D_FILE_OFFSET_BITS=64", "-O1"]
        } else {
            &[]
        };
        compile("cc", &src, &out, extra);
    }
    // The Rust dynamic tool (roadmap 39's std::fs proof): skipped with a
    // note when no rustc is on PATH; a rustc that EXISTS but fails is a
    // hard failure (the documented skip policy).
    let rust_tool = dir.join("bin").join("rust-tool");
    let rust_built = Command::new("rustc")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let rust_tool = if rust_built {
        let o = Command::new("rustc")
            .arg("-O")
            .arg("-o")
            .arg(&rust_tool)
            .arg(src_dir.join("rust-tool.rs"))
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "rustc failed: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        Some(rust_tool)
    } else {
        eprintln!("skip: no rustc on PATH (the rust-tool proofs are skipped)");
        None
    };
    // The plugin (shared library) for the dlopen proof.
    let libname = if cfg!(target_os = "macos") {
        "libplug.dylib"
    } else {
        "libplug.so"
    };
    let plug_src = src_dir.join("plug.c");
    let plug_out = dir.join("bin").join(libname);
    let shared_flag = if cfg!(target_os = "macos") {
        "-dynamiclib"
    } else {
        "-shared"
    };
    compile("cc", &plug_src, &plug_out, &["-fPIC", shared_flag]);

    // The jail-grant host fixture.
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(work.join("hostfile.txt"), b"HOST-FILE\n").unwrap();

    // The test image (zip backend): data, a directory, the plugin, and an
    // in-image helper binary (print-data — the spawn-helper proofs exec it
    // straight from the image, roadmap 39). Its dir is the sidecar entry,
    // kept apart from the host probe dir so the mount-sidecar grant
    // (tebako#1196) never shades the probe's deny assertions.
    let zip_dir = dir.join("image");
    std::fs::create_dir_all(&zip_dir).unwrap();
    let zip_path = zip_dir.join("img.zip");
    {
        let file = std::fs::File::create(&zip_path).unwrap();
        let mut zw = zip::ZipWriter::new(file);
        let ro = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(0o644);
        let rx = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .unix_permissions(0o755);
        use std::io::Write as _;
        // Explicit directory entries: the zip backend addresses only
        // explicit "path/" dirs (C++ semantics).
        zw.add_directory("data/", rx).unwrap();
        zw.add_directory("dir/", rx).unwrap();
        zw.add_directory("lib/", rx).unwrap();
        zw.add_directory("bin/", rx).unwrap();
        zw.start_file("data/secret.txt", ro).unwrap();
        zw.write_all(SECRET.as_bytes()).unwrap();
        zw.start_file("dir/a.txt", ro).unwrap();
        zw.write_all(b"a\n").unwrap();
        zw.start_file("dir/b.txt", ro).unwrap();
        zw.write_all(b"b\n").unwrap();
        zw.start_file(format!("lib/{libname}"), rx).unwrap();
        zw.write_all(&std::fs::read(&plug_out).unwrap()).unwrap();
        let print_data = dir.join("bin").join("print-data");
        zw.start_file("bin/print-data", rx).unwrap();
        zw.write_all(&std::fs::read(&print_data).unwrap()).unwrap();
        zw.finish().unwrap();
    }

    // The stitched-package fixture (spec 17 §2.1): the zip image bytes as
    // slot 0 of a tpkg package. The slot form mounts the region — the
    // whole-file spelling would leave the trailer inside the sniffed
    // bytes (tebako#455).
    let pkg_path = dir.join("pkg.tebako");
    {
        let zip_len = std::fs::copy(&zip_path, &pkg_path).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&pkg_path)
            .unwrap();
        let manifest = tpkg::Manifest {
            slots: vec![tpkg::Slot::new(0, zip_len, tpkg::TPKG_FORMAT_ZIP, "/tfs")],
            ..Default::default()
        };
        tpkg::write_to(&mut file, &manifest).unwrap();
    }

    // The fork-exec image (DWARFS backend — its block-cache worker pool is
    // the fork hazard the guard exists for). Contents matter: an in-image
    // `__tpkg__/manifest.yaml` WITHOUT the home annotation (the exec
    // materialization probe reads exactly this file), plus one data file.
    let dwarfs_path = dir.join("img.dwarfs");
    {
        let src = dir.join("dwarfs-src");
        std::fs::create_dir_all(src.join("__tpkg__")).unwrap();
        std::fs::create_dir_all(src.join("data")).unwrap();
        // A minimal valid payload manifest WITHOUT the home
        // annotation (the exec materialization probe reads exactly this
        // file; the tolerant walk answers false → the closure walk).
        let manifest = [
            "schema_version: 1",
            "identity:",
            "  schema_version: 1",
            "  kind: app",
            "  name: fork-exec-e2e",
            "  version: 0.0.1",
            "  producer: {tool: libtfs-preload-e2e, tool_version: \"1\"}",
            "  created: \"2026-08-22T00:00:00Z\"",
            "  source:",
            "    commit: \"0000000000000000000000000000000000000000\"",
            "    builder: local",
            "  digest:",
            "    tree_hash: \"sha256:0000000000000000000000000000000000000000000000000000000000000000\"",
            "    blob_sha256: \"0000000000000000000000000000000000000000000000000000000000000000\"",
            "  signing: {state: unsigned}",
            "  encryption: {state: none}",
            "",
        ]
        .join("\n");
        std::fs::write(src.join("__tpkg__/manifest.yaml"), manifest).unwrap();
        std::fs::write(src.join("data/secret.txt"), SECRET.as_bytes()).unwrap();
        let mut writer =
            dwarfs_t::Writer::new(dwarfs_t::WriterOptions::default()).expect("dwarfs writer");
        writer.add_tree(&src, "/").expect("dwarfs writer: scan");
        writer.write(&dwarfs_path).expect("dwarfs writer: write");
    }

    // The LAZY_SEEDING fixture (spec 39 §4): a self-contained limnifs
    // image beside its blksum sidecar, the seed descriptor in an entry
    // whose image is ABSENT. The secret is slab-sized (not inline) so a
    // reading child proves the on-demand group path, and a ~5 MiB
    // incompressible payload makes the image span block groups.
    let (lazy, lazy_secret) = {
        let root = dir.join("lazy-src");
        std::fs::create_dir_all(root.join("data")).unwrap();
        let secret: Vec<u8> = (0..64 * 1024)
            .map(|i| b"lazy-secret-0123456789abcdef"[i % 28])
            .collect();
        std::fs::write(root.join("data/secret.txt"), &secret).unwrap();
        let mut big = vec![0u8; 20 * 1024 * 1024];
        let mut state = 0x9E3779B97F4A7C15u64;
        for chunk in big.chunks_mut(8) {
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            let bytes = state.wrapping_mul(0x2545F4914F6CDD1D).to_le_bytes();
            chunk.copy_from_slice(&bytes[..chunk.len()]);
        }
        std::fs::write(root.join("data/big.bin"), &big).unwrap();
        let mut config = limnifs_write::WriteConfig::default_v0_1();
        config.dictionaries.enabled = false;
        let artifact = limnifs_write::write_directory_with_config(&root, &config).unwrap();
        assert!(
            artifact.metadata_sidecar.is_none(),
            "the lazy fixture keeps its metadata inline"
        );
        let mut image = artifact.bytes;
        for slab in &artifact.slabs {
            image.extend_from_slice(&slab.bytes);
        }
        let origin = dir.join("lazy-origin");
        std::fs::create_dir_all(&origin).unwrap();
        let origin_image = origin.join("image.tfs");
        std::fs::write(&origin_image, &image).unwrap();
        let blksum = tpkg::lazy::Blksum::from_image_bytes(&image);
        std::fs::write(origin.join("image.tfs.blksum.json"), blksum.render()).unwrap();
        let entry = dir.join("lazy-entry");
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
        (entry.join("image.tfs"), secret)
    };

    Some(Fixtures {
        dir,
        zip: zip_path,
        pkg: pkg_path,
        dwarfs: dwarfs_path,
        shim,
        lazy,
        lazy_secret,
        work,
        rust_tool,
    })
}

// ---------------------------------------------------------------------
// Running tools under the shim
// ---------------------------------------------------------------------

fn preload_var() -> &'static str {
    if cfg!(target_os = "macos") {
        "DYLD_INSERT_LIBRARIES"
    } else {
        "LD_PRELOAD"
    }
}

struct Run {
    rc: i32,
    /// The killing signal (unix; None on a clean exit and elsewhere) —
    /// `code()` maps a signal death to None, which used to read as a
    /// bare "rc: -1" with no name.
    signal: Option<i32>,
    stdout: String,
    stderr: String,
}

/// Run a fixture tool under the shim. `jail` is the TEBAKO_JAIL value
/// (None = unset). The preload/mount env is set ONLY on the child.
fn run(f: &Fixtures, tool: &str, args: &[&str], jail: Option<&str>) -> Run {
    let mounts = format!("{}:{MOUNT}", f.zip.display());
    run_with_mounts(f, tool, args, &mounts, jail)
}

/// [`run`] with an explicit `TEBAKO_TFS_MOUNTS` value (the slot-form
/// proofs).
fn run_with_mounts(
    f: &Fixtures,
    tool: &str,
    args: &[&str],
    mounts: &str,
    jail: Option<&str>,
) -> Run {
    let mut cmd = Command::new(f.dir.join("bin").join(tool));
    cmd.args(args)
        .env(preload_var(), &f.shim)
        .env("TEBAKO_TFS_MOUNTS", mounts)
        // Determinism: no inherited preload env from the test harness.
        .env_remove("DYLD_PRINT_LIBRARIES")
        .env_remove("TEBAKO_OFFLINE")
        .env_remove("TEBAKO_LAZY_SEAL");
    match jail {
        Some(j) => {
            cmd.env("TEBAKO_JAIL", j);
        }
        None => {
            cmd.env_remove("TEBAKO_JAIL");
        }
    }
    let out = cmd.output().unwrap();
    #[cfg(unix)]
    let signal = std::os::unix::process::ExitStatusExt::signal(&out.status);
    #[cfg(not(unix))]
    let signal = None;
    Run {
        rc: out.status.code().unwrap_or(-1),
        signal,
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn libname() -> &'static str {
    if cfg!(target_os = "macos") {
        "libplug.dylib"
    } else {
        "libplug.so"
    }
}

// ---------------------------------------------------------------------
// The proofs
// ---------------------------------------------------------------------

#[test]
fn memfs_read_and_stat_no_extraction() {
    let Some(f) = fixtures() else { return };
    let r = run(
        f,
        "print-data",
        &[&format!("{MOUNT}/data/secret.txt")],
        None,
    );
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    // /tfs does not exist on the host: byte-correct output can only have
    // come through the VFS (stat+open+read+close, no extraction).
    assert_eq!(r.stdout, SECRET, "stderr: {}", r.stderr);
}

/// tebako#848: a LAZY_SEEDING env image (image ABSENT, descriptor
/// beside it) must serve a reading child through the shim's own mount —
/// the interpreter's engine instance, not the driver's. Before the fix
/// the declaration resolved to a whole-file mount of a missing file and
/// the child exited 78 with an empty runtime root.
#[test]
fn a_lazy_seeding_declaration_serves_a_reading_child() {
    let Some(f) = fixtures() else { return };
    assert!(!f.lazy.exists(), "the fixture is LAZY_SEEDING");
    let mounts = format!("{}:{MOUNT}", f.lazy.display());
    let r = run_with_mounts(
        f,
        "print-data",
        &[&format!("{MOUNT}/data/secret.txt")],
        &mounts,
        None,
    );
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(
        r.stdout.as_bytes(),
        f.lazy_secret.as_slice(),
        "stderr: {}",
        r.stderr
    );
    // The read stayed lazy: the entry's block directory holds fewer
    // groups than the image spans (and fewer bytes than the image).
    let entry_dir = f.lazy.parent().unwrap();
    let seed = tpkg::lazy::read_descriptor(entry_dir, "image.tfs")
        .unwrap()
        .expect("the descriptor stays");
    let blocks = tpkg::lazy::blocks_dir(entry_dir, "image.tfs");
    let seeded = tpkg::lazy::scan_blocks(&blocks, seed.size_bytes).unwrap();
    assert!(
        (seeded.len() as u64) < seed.group_count,
        "lazy: only the demanded groups are fetched ({seeded:?} of {})",
        seed.group_count
    );
    let fetched: u64 = seeded
        .iter()
        .map(|g| {
            std::fs::metadata(blocks.join(tpkg::lazy::block_name(*g)))
                .unwrap()
                .len()
        })
        .sum();
    assert!(
        fetched < seed.size_bytes,
        "lazy: {fetched} of {} bytes fetched",
        seed.size_bytes
    );
}

#[test]
fn memfs_readdir() {
    let Some(f) = fixtures() else { return };
    let r = run(f, "list-dir", &[&format!("{MOUNT}/dir")], None);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    let mut names: Vec<&str> = r
        .stdout
        .lines()
        .map(|l| l.split(' ').next().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["a.txt", "b.txt"], "stdout: {}", r.stdout);
}

#[test]
fn host_passthrough_open_policy() {
    let Some(f) = fixtures() else { return };
    // No jail: host paths behave exactly as without the shim.
    let r = run(f, "print-data", &["/etc/hosts"], None);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert!(!r.stdout.is_empty());
}

/// Spec 25 §2's arming contract holds for the preload delivery, not just
/// the driver: `TEBAKO_TRACE` arms the interception bus at the shim's
/// constructor, BEFORE any mount — the stream carries the mount decision,
/// the dispatched stat+open of the memfs file, and (a second process
/// appending to the same channel — §2's re-derivation clause) the host
/// passthrough's `host` verdict.
#[test]
fn trace_bus_arms_from_tebako_trace_env() {
    let Some(f) = fixtures() else { return };
    let capture = f.dir.join("trace-capture.jsonl");
    let _ = std::fs::remove_file(&capture);
    let traced = |arg: &str| {
        let mut cmd = Command::new(f.dir.join("bin").join("print-data"));
        cmd.arg(arg)
            .env(preload_var(), &f.shim)
            .env("TEBAKO_TFS_MOUNTS", format!("{}:{MOUNT}", f.zip.display()))
            .env(tfs::trace::TRACE_ENV, &capture)
            .env_remove("DYLD_PRINT_LIBRARIES");
        cmd.output().unwrap()
    };

    let out = traced(&format!("{MOUNT}/data/secret.txt"));
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, SECRET.as_bytes());
    // A second process re-derives the channel from the inherited env and
    // appends (§2's children clause; the channel is append-mode).
    let out = traced("/etc/hosts");
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let text = std::fs::read_to_string(&capture).expect("the armed bus wrote the capture");
    let mount = text
        .lines()
        .find(|l| l.contains("\"op\":\"mount\""))
        .unwrap_or_else(|| panic!("a mount event was traced: {text}"));
    assert!(
        mount.contains(&format!("\"path\":\"{MOUNT}\"")) && mount.contains("\"verdict\":\"ok\""),
        "{mount}"
    );
    let open = text
        .lines()
        .find(|l| l.contains("\"op\":\"open\"") && l.contains("secret.txt"))
        .unwrap_or_else(|| panic!("an open event was traced: {text}"));
    assert!(open.contains("\"verdict\":\"image:/tfs\""), "{open}");
    let stat = text
        .lines()
        .find(|l| l.contains("\"op\":\"stat\"") && l.contains("secret.txt"))
        .unwrap_or_else(|| panic!("a stat event was traced: {text}"));
    assert!(stat.contains("\"verdict\":\"image:/tfs\""), "{stat}");
    let host = text
        .lines()
        .find(|l| l.contains("/etc/hosts"))
        .unwrap_or_else(|| panic!("the host passthrough was traced: {text}"));
    assert!(host.contains("\"verdict\":\"host\""), "{host}");
    // Every line carries the schema's envelope keys (v, pid, tid).
    for line in text.lines() {
        assert!(
            line.contains("\"v\":1") && line.contains("\"pid\":") && line.contains("\"tid\":"),
            "{line}"
        );
    }
}

#[test]
fn deny_jail_eperm_and_memfs_unaffected() {
    let Some(f) = fixtures() else { return };
    // deny: a host read fails EACCES (exit code == errno).
    let r = run(f, "print-data", &["/etc/hosts"], Some("deny"));
    assert_eq!(r.rc, libc::EACCES, "stderr: {}", r.stderr);
    assert!(
        r.stderr.contains("Permission denied"),
        "stderr: {}",
        r.stderr
    );
    // …while the same process reads the memfs unimpeded (spec 08 §3:
    // the policy is about HOST paths; memfs mounts are unaffected).
    let r = run(
        f,
        "print-data",
        &[&format!("{MOUNT}/data/secret.txt")],
        Some("deny"),
    );
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout, SECRET);
}

/// tebako#1196: host-owned scratch inside the per-process dlmap leaf
/// (`<exec-cache>/tebako-dl-<hex>/wrap-bin/<name>` — the driver's PATH
/// launchers) must pass through to the host under a deny jail even when
/// a payload is mounted at `/`: the open redirect matched mount coverage
/// alone, re-spelled the path to `/wrap-bin/<name>`, and the deny jail
/// refused the open (EACCES) on the driver's own launcher write.
#[test]
fn deny_jail_serves_driver_scratch_inside_the_dlmap_tree() {
    let Some(f) = fixtures() else { return };
    let cache = f.dir.join("tebako-exec-e2e");
    let wrap_dir = cache.join("tebako-dl-ab12").join("wrap-bin");
    std::fs::create_dir_all(&wrap_dir).unwrap();
    let target = wrap_dir.join("java");
    let mounts = format!("{}:/", f.zip.display());
    let jail = format!("deny;{}:{}:rw", cache.display(), cache.display());
    let r = run_with_mounts(
        f,
        "write-file",
        &[target.to_str().unwrap()],
        &mounts,
        Some(&jail),
    );
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(std::fs::read(&target).unwrap(), b"written\n");
    // The jail stays engaged for genuine host paths outside the cache.
    let outside = f.dir.join("outside.txt");
    let r = run_with_mounts(
        f,
        "write-file",
        &[outside.to_str().unwrap()],
        &mounts,
        Some(&jail),
    );
    assert_eq!(r.rc, libc::EACCES, "stderr: {}", r.stderr);
    assert!(!outside.exists());
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn scoped_jail_grants_and_write_gating() {
    let Some(f) = fixtures() else { return };
    let ro_jail = format!("deny;{}:/work:ro", f.work.display());
    // ro grant: the file inside is readable…
    let r = run(
        f,
        "print-data",
        &[f.work.join("hostfile.txt").to_str().unwrap()],
        Some(&ro_jail),
    );
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout, "HOST-FILE\n");
    // …outside the grant is still EACCES…
    let r = run(f, "print-data", &["/etc/hosts"], Some(&ro_jail));
    assert_eq!(r.rc, libc::EACCES, "stderr: {}", r.stderr);
    // …and a WRITE against the ro grant is EROFS (docker-style).
    let r = run(
        f,
        "mk-dir",
        &[f.work.join("newdir").to_str().unwrap()],
        Some(&ro_jail),
    );
    assert_eq!(r.rc, libc::EROFS, "stderr: {}", r.stderr);
    assert!(!f.work.join("newdir").exists());
    // An rw grant passes the write through.
    let made = f.dir.join("made");
    std::fs::create_dir_all(&made).unwrap();
    let r = run(
        f,
        "mk-dir",
        &[made.join("sub").to_str().unwrap()],
        Some(&format!("deny;{}:/made:rw", made.display())),
    );
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert!(made.join("sub").is_dir());
}

#[test]
fn memfs_writes_are_erofs() {
    let Some(f) = fixtures() else { return };
    // Write-class ops against a memfs path: payload images are always ro.
    let r = run(f, "mk-dir", &[&format!("{MOUNT}/data/newdir")], None);
    assert_eq!(r.rc, libc::EROFS, "stderr: {}", r.stderr);
}

/// The path-mutating write-class family (tebako#1253): every *at and
/// metadata/link/rmdir/truncate spelling is EROFS against an image, and
/// the jail's host policy gates the same calls (deny → EACCES, ro →
/// EROFS, rw → the real call succeeds).
#[test]
fn path_mutating_family_is_gated_on_memfs_and_host() {
    let Some(f) = fixtures() else { return };
    let file = format!("{MOUNT}/data/secret.txt");
    let dir = format!("{MOUNT}/data");
    let newp = format!("{MOUNT}/data/brand-new");
    let one_path_ops = [
        "chmod",
        "chown",
        "lchown",
        "fchmod",
        "fchown",
        "ftruncate",
        "futimens",
        "truncate",
        "utimes",
        "unlinkat",
        "fchmodat",
        "fchownat",
        "utimensat",
        "utimensat-fd",
    ];
    for op in one_path_ops {
        let r = run(f, "path-ops", &[op, &file], None);
        assert_eq!(r.rc, libc::EROFS, "{op} on memfs file: {}", r.stderr);
    }
    let one_path_ops_dir = ["rmdir", "unlinkat-dir"];
    for op in one_path_ops_dir {
        let r = run(f, "path-ops", &[op, &dir], None);
        assert_eq!(r.rc, libc::EROFS, "{op} on memfs dir: {}", r.stderr);
    }
    for op in ["mkdirat", "symlink", "symlinkat"] {
        let r = run(f, "path-ops", &[op, &newp], None);
        assert_eq!(r.rc, libc::EROFS, "{op} on memfs: {}", r.stderr);
    }
    for op in ["renameat", "link", "linkat"] {
        let r = run(f, "path-ops", &[op, &file, &newp], None);
        assert_eq!(r.rc, libc::EROFS, "{op} on memfs: {}", r.stderr);
    }
    assert!(!f.work.join("brand-new").exists());

    // Host paths under a deny policy: the write-class gate answers EACCES
    // (an un-granted host path is not writable).
    let host_file = f.work.join("secret.txt");
    std::fs::write(&host_file, b"HOST\n").unwrap();
    let elsewhere = f.dir.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let deny_jail = format!("deny;{}:/elsewhere:ro", elsewhere.display());
    for op in one_path_ops {
        let r = run(
            f,
            "path-ops",
            &[op, host_file.to_str().unwrap()],
            Some(&deny_jail),
        );
        assert_eq!(r.rc, libc::EACCES, "{op} under deny jail: {}", r.stderr);
    }
    let host_new = f.work.join("brand-new");
    for op in ["mkdirat", "symlink", "symlinkat"] {
        let r = run(
            f,
            "path-ops",
            &[op, host_new.to_str().unwrap()],
            Some(&deny_jail),
        );
        assert_eq!(r.rc, libc::EACCES, "{op} under deny jail: {}", r.stderr);
    }
    for op in ["renameat", "link", "linkat"] {
        let r = run(
            f,
            "path-ops",
            &[op, host_file.to_str().unwrap(), host_new.to_str().unwrap()],
            Some(&deny_jail),
        );
        assert_eq!(r.rc, libc::EACCES, "{op} under deny jail: {}", r.stderr);
    }
    assert!(!host_new.exists());

    // An ro grant answers EROFS, and an rw grant lets the real call run.
    let ro_jail = format!("deny;{}:/work:ro", f.work.display());
    let r = run(
        f,
        "path-ops",
        &["chmod", host_file.to_str().unwrap()],
        Some(&ro_jail),
    );
    assert_eq!(r.rc, libc::EROFS, "chmod under ro grant: {}", r.stderr);
    let r = run(
        f,
        "path-ops",
        &["mkdirat", host_new.to_str().unwrap()],
        Some(&ro_jail),
    );
    assert_eq!(r.rc, libc::EROFS, "mkdirat under ro grant: {}", r.stderr);
    assert!(!host_new.exists());

    let rw_dir = f.dir.join("rw-ops");
    std::fs::create_dir_all(&rw_dir).unwrap();
    let rw_jail = format!("deny;{}:/rw:rw", rw_dir.display());
    let rw_file = rw_dir.join("file.txt");
    std::fs::write(&rw_file, b"hello\n").unwrap();
    let r = run(
        f,
        "path-ops",
        &["mkdirat", rw_dir.join("sub").to_str().unwrap()],
        Some(&rw_jail),
    );
    assert_eq!(r.rc, 0, "mkdirat under rw grant: {}", r.stderr);
    assert!(rw_dir.join("sub").is_dir());
    let r = run(
        f,
        "path-ops",
        &["unlinkat", rw_file.to_str().unwrap()],
        Some(&rw_jail),
    );
    assert_eq!(r.rc, 0, "unlinkat under rw grant: {}", r.stderr);
    assert!(!rw_file.exists());
    let rw_file2 = rw_dir.join("file2.txt");
    std::fs::write(&rw_file2, b"hello\n").unwrap();
    let r = run(
        f,
        "path-ops",
        &[
            "renameat",
            rw_file2.to_str().unwrap(),
            rw_dir.join("renamed.txt").to_str().unwrap(),
        ],
        Some(&rw_jail),
    );
    assert_eq!(r.rc, 0, "renameat under rw grant: {}", r.stderr);
    assert!(rw_dir.join("renamed.txt").exists());
    let r = run(
        f,
        "path-ops",
        &["fchmod", rw_dir.join("renamed.txt").to_str().unwrap()],
        Some(&rw_jail),
    );
    assert_eq!(r.rc, 0, "fchmod under rw grant: {}", r.stderr);
    let r = run(
        f,
        "path-ops",
        &["symlinkat", rw_dir.join("link").to_str().unwrap()],
        Some(&rw_jail),
    );
    assert_eq!(r.rc, 0, "symlinkat under rw grant: {}", r.stderr);
    let r = run(
        f,
        "path-ops",
        &["rmdir", rw_dir.join("sub").to_str().unwrap()],
        Some(&rw_jail),
    );
    assert_eq!(r.rc, 0, "rmdir under rw grant: {}", r.stderr);
    assert!(!rw_dir.join("sub").exists());
}

#[test]
fn grandchild_stays_in_vfs() {
    let Some(f) = fixtures() else { return };
    let r = run(
        f,
        "spawn-self",
        &[&format!("{MOUNT}/data/secret.txt")],
        None,
    );
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    // Parent read + child read of the memfs file…
    assert_eq!(r.stdout.matches(SECRET).count(), 2, "stdout: {}", r.stdout);
    // …and the preload env propagated (the process tree stays in the VFS).
    assert!(r.stdout.contains("CHILD-ENV:ok"), "stdout: {}", r.stdout);
    assert!(r.stdout.contains("SPAWN-RC:0"), "stdout: {}", r.stdout);
}

// ---------------------------------------------------------------------
// spec 17 §2.1: the slot form of TEBAKO_TFS_MOUNTS (tebako#455)
// ---------------------------------------------------------------------

/// The consume side: a packaged payload's slot mounts its REGION. (The
/// whole-file spelling of a package leaves the appended trailer inside
/// the sniffed bytes — the packed-mn PDF leg's EINVAL/78.)
#[test]
fn slot_form_mounts_the_package_region() {
    let Some(f) = fixtures() else { return };
    let mounts = format!("{}:0:{MOUNT}", f.pkg.display());
    let r = run_with_mounts(
        f,
        "print-data",
        &[&format!("{MOUNT}/data/secret.txt")],
        &mounts,
        None,
    );
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout.matches(SECRET).count(), 1, "stdout: {}", r.stdout);
}

/// The issue's acceptance shape: a process holding a slot mount spawns a
/// child that reads a file through the mount — the slot form survives the
/// hand-off, so the child mounts the same region, never the whole
/// package file.
#[test]
fn slot_form_grandchild_reads_through_the_mount() {
    let Some(f) = fixtures() else { return };
    let mounts = format!("{}:0:{MOUNT}", f.pkg.display());
    let r = run_with_mounts(
        f,
        "spawn-self",
        &[&format!("{MOUNT}/data/secret.txt")],
        &mounts,
        None,
    );
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout.matches(SECRET).count(), 2, "stdout: {}", r.stdout);
    assert!(r.stdout.contains("CHILD-ENV:ok"), "stdout: {}", r.stdout);
    assert!(r.stdout.contains("SPAWN-RC:0"), "stdout: {}", r.stdout);
}

/// Slot-resolution failures are named errors (spec 17 §2.1), exit 78 —
/// never a silent whole-file fallback.
#[test]
fn slot_form_failures_are_named_errors() {
    let Some(f) = fixtures() else { return };
    // Out of range on a packaged file.
    let mounts = format!("{}:1:{MOUNT}", f.pkg.display());
    let r = run_with_mounts(f, "print-data", &["/etc/hosts"], &mounts, None);
    assert_eq!(r.rc, tfs_preload::spec::EX_CONFIG, "stderr: {}", r.stderr);
    assert!(r.stderr.contains("slot 1"), "stderr: {}", r.stderr);
    assert!(r.stderr.contains("out of range"), "stderr: {}", r.stderr);
    // A non-zero slot on a bare image (no slot table).
    let mounts = format!("{}:3:{MOUNT}", f.zip.display());
    let r = run_with_mounts(f, "print-data", &["/etc/hosts"], &mounts, None);
    assert_eq!(r.rc, tfs_preload::spec::EX_CONFIG, "stderr: {}", r.stderr);
    assert!(r.stderr.contains("no slot table"), "stderr: {}", r.stderr);
}

/// Regression (the packed-mn linux-gnu constructor hang, 2026-08-29): a
/// union member layered over an incumbent at the SAME mount point must
/// not deadlock the shim's constructor. Pre-fix, the EEXIST arm ran a
/// second `build_decl` (host IO that re-enters the interposed libc on
/// ELF targets) under the context write lock — a same-thread RwLock
/// self-deadlock; the payload compile parked forever before java ever
/// spawned. The union here is content-identical (slot 0 IS the zip
/// bytes), so the read still answers SECRET once. macOS passes either
/// way (dyld interpose doesn't rebind the shim's own calls); the linux
/// CI leg is the pin.
#[test]
fn union_member_remount_does_not_deadlock() {
    let Some(f) = fixtures() else { return };
    let mounts = format!("{}:{MOUNT},{}:0:{MOUNT}", f.zip.display(), f.pkg.display());
    let r = run_with_mounts(
        f,
        "print-data",
        &[&format!("{MOUNT}/data/secret.txt")],
        &mounts,
        None,
    );
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout.matches(SECRET).count(), 1, "stdout: {}", r.stdout);
}

/// Regression (tebako#527, the python-factory gnu boot hang): a
/// `--export-dynamic` exe carrying a STATIC jemalloc (the spec 29 link
/// unit's shape) exports malloc/calloc from its own dynamic table, so a
/// pre-constructor allocation (libstdc++'s ctor, the shim's own) enters
/// the exe's jemalloc — whose lazy `malloc_init_hard` holds the
/// non-recursive `init_lock` while its setup RE-ENTERS the shim: the
/// arena-base `pages_map` mmap AND `pages_boot`'s THP-probe
/// open/read of /sys/kernel/mm/transparent_hugepage/*. Pre-fix each
/// entry self-deadlocked the single thread — the mmap passthrough's lazy
/// `dlsym(RTLD_NEXT, …)` allocates (glibc's _dl_find_object growth), and
/// the open's engine path allocates (path normalization's Vec). The boot
/// gate now bars the engine until the constructor's mounts are live and
/// the thin-syscall bodies answer from the raw syscall layer — no
/// engine, no dlsym, no allocation — so jemalloc's init completes and
/// the probe reaches exit 0. The deadline must live INSIDE the test:
/// `run`'s `cmd.output()` waits forever, and a wedge would otherwise
/// burn CI's 180 s watchdog as an anonymous hang instead of a named
/// assertion. Skips with a note when no static libjemalloc is linkable
/// (the CI ubuntu leg installs libjemalloc-dev; the python-factory gnu
/// legs remain the end-to-end pin). Linux-only: macOS's dyld never
/// allocates under interpose resolution and ruby/musl never engage this
/// path.
#[cfg(target_os = "linux")]
#[test]
fn jemalloc_init_mmap_does_not_deadlock() {
    let Some(f) = fixtures() else { return };
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/jemalloc-probe.c");
    let bin = f.dir.join("bin").join("jemalloc-probe");
    let o = Command::new("cc")
        .arg("-O2")
        .arg("-o")
        .arg(&bin)
        .arg(&src)
        // The wedge's three ingredients, each verified necessary: the exe
        // exports its symbols (so dlsym's calloc binds to the exe's
        // jemalloc), jemalloc is STATIC (a shared one would init before
        // the shim's constructor), and the shim is preloaded with a mount
        // (so the constructor allocates).
        .args([
            "-Wl,--export-dynamic",
            "-Wl,--push-state,-Bstatic",
            "-ljemalloc",
            "-Wl,--pop-state",
            // Ubuntu's prof-enabled libjemalloc.a references libm
            // (prof.o/prof_data.o: log/exp/round) — -lm must follow it.
            "-lm",
            "-lpthread",
            "-ldl",
        ])
        .output()
        .unwrap();
    if !o.status.success() {
        let stderr = String::from_utf8_lossy(&o.stderr);
        if stderr.contains("cannot find -ljemalloc") {
            eprintln!("skip: no static libjemalloc to link against (apt: libjemalloc-dev)");
            return;
        }
        panic!("cc failed for {}: {stderr}", src.display());
    }
    let mut child = Command::new(&bin)
        .env(preload_var(), &f.shim)
        .env("TEBAKO_TFS_MOUNTS", format!("{}:{MOUNT}", f.zip.display()))
        .env_remove("TEBAKO_JAIL")
        .env_remove("DYLD_PRINT_LIBRARIES")
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break Some(s);
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let Some(status) = status else {
        panic!("jemalloc-probe wedged past 60 s — the tebako#527 init_lock deadlock is back");
    };
    let stderr = child
        .stderr
        .take()
        .map(|mut e| {
            let mut s = String::new();
            use std::io::Read as _;
            let _ = e.read_to_string(&mut s);
            s
        })
        .unwrap_or_default();
    assert_eq!(status.code(), Some(0), "stderr: {stderr}");
}

#[test]
fn dlopen_memfs_library_via_dlmap2file() {
    let Some(f) = fixtures() else { return };
    let r = run(f, "dl-user", &[&format!("{MOUNT}/lib/{}", libname())], None);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout.trim(), "42", "stdout: {}", r.stdout);
}

#[test]
fn misformatted_env_is_a_named_error() {
    let Some(f) = fixtures() else { return };
    // Relative image path in TEBAKO_TFS_MOUNTS.
    let mut cmd = Command::new(f.dir.join("bin").join("print-data"));
    cmd.arg("/etc/hosts")
        .env(preload_var(), &f.shim)
        .env("TEBAKO_TFS_MOUNTS", "relative/img.zip:/tfs");
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(tfs_preload::spec::EX_CONFIG));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("TEBAKO_TFS_MOUNTS"), "stderr: {stderr}");
    assert!(stderr.contains("not absolute"), "stderr: {stderr}");

    // Garbage TEBAKO_JAIL.
    let mut cmd = Command::new(f.dir.join("bin").join("print-data"));
    cmd.arg("/etc/hosts")
        .env(preload_var(), &f.shim)
        .env("TEBAKO_JAIL", "frob");
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(tfs_preload::spec::EX_CONFIG));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("TEBAKO_JAIL"), "stderr: {stderr}");

    // An image that does not exist.
    let mut cmd = Command::new(f.dir.join("bin").join("print-data"));
    cmd.arg("/etc/hosts")
        .env(preload_var(), &f.shim)
        .env("TEBAKO_TFS_MOUNTS", "/no/such/image.zip:/tfs");
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(tfs_preload::spec::EX_CONFIG));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("cannot mount"), "stderr: {stderr}");
}

/// Spawn `tool` under the shim and wait, but never past the deadline: a
/// wedged child is killed and reported as None (the in-test watchdog —
/// `cmd.output()` would park the suite forever on a spin regression).
/// The child's stdout/stderr ride the returned Output.
#[cfg(target_os = "macos")]
fn run_deadlined(cmd: &mut Command, secs: u64) -> Option<std::process::Output> {
    let mut child = cmd
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
    loop {
        if child.try_wait().unwrap().is_some() {
            return Some(child.wait_with_output().unwrap());
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait_with_output();
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// tebako#1057 (the macos-15 hang): a preload-inherited foreign child —
/// the fontist cold-start `git clone`'s remote helper — never finished
/// dyld's initializer pass, because the constructor's mount-open ran
/// O(N²) in the image's inode count (limnifs-core's linear
/// inode/dir-node walks, with a BLAKE3 re-hash per dir-node probe).
/// On a closure-scale payload that is minutes of compute per spawned
/// child, and the parent parks on the child forever. Mount-open is now
/// O(N): a closure-wide image mounts far under this deadline and the
/// child — which reads only a HOST path, the remote-helper shape —
/// starts and exits 0.
#[cfg(target_os = "macos")]
#[test]
fn ctor_mount_open_of_a_closure_wide_image_is_bounded() {
    let Some(f) = fixtures() else { return };
    // The closure-wide limnifs fixture: 50k files in a gem-tree shape
    // (the incident closure's scale). Built inside this test so the
    // shared fixtures stay cheap for the other proofs.
    let root = f.dir.join("wide-src");
    for gem in 0..2000u32 {
        let d = root.join(format!("gems/gem-{gem:05}/lib/gem{gem:05}"));
        std::fs::create_dir_all(&d).unwrap();
        for file in 0..25u32 {
            std::fs::write(d.join(format!("file{file:03}.rb")), "class F\nend\n").unwrap();
        }
    }
    let mut config = limnifs_write::WriteConfig::default_v0_1();
    config.dictionaries.enabled = false;
    let artifact = limnifs_write::write_directory_with_config(&root, &config).unwrap();
    assert!(
        artifact.metadata_sidecar.is_none(),
        "the wide fixture keeps its metadata inline"
    );
    let mut image = artifact.bytes;
    for slab in &artifact.slabs {
        image.extend_from_slice(&slab.bytes);
    }
    let wide = f.dir.join("wide.tfs");
    std::fs::write(&wide, &image).unwrap();

    let mut cmd = Command::new(f.dir.join("bin").join("print-data"));
    cmd.arg("/etc/hosts")
        .env(preload_var(), &f.shim)
        .env("TEBAKO_TFS_MOUNTS", format!("{}:{MOUNT}", wide.display()))
        .env_remove("TEBAKO_JAIL")
        .env_remove("DYLD_PRINT_LIBRARIES");
    // The fixed open is ~0.1 s here; the quadratic shape needed ~19 s on
    // this image class on a fast local machine (and minutes on the CI
    // runner's real closure). 12 s fails the regression, never the fix.
    let Some(output) = run_deadlined(&mut cmd, 12) else {
        panic!(
            "print-data under a closure-wide mount wedged past 12 s — \
             the tebako#1057 quadratic mount-open is back"
        );
    };
    assert_eq!(output.status.code(), Some(0));
}

/// tebako#1057's companion contract: with a STALE mounts declaration
/// (the image gone from the store) the constructor answers with the
/// named error immediately — a foreign child fails fast, never spins.
#[cfg(target_os = "macos")]
#[test]
fn ctor_stale_mounts_env_fails_fast() {
    let Some(f) = fixtures() else { return };
    let mut cmd = Command::new(f.dir.join("bin").join("print-data"));
    cmd.arg("/etc/hosts")
        .env(preload_var(), &f.shim)
        .env("TEBAKO_TFS_MOUNTS", "/no/such/image.tfs:/tfs")
        .env_remove("TEBAKO_JAIL")
        .env_remove("DYLD_PRINT_LIBRARIES");
    let Some(output) = run_deadlined(&mut cmd, 10) else {
        panic!("a stale TEBAKO_TFS_MOUNTS wedged the constructor past 10 s");
    };
    assert_eq!(output.status.code(), Some(tfs_preload::spec::EX_CONFIG));
}

// ---------------------------------------------------------------------
// Roadmap 39: the *at family, execve/posix_spawn of memfs paths, dir
// streams, and the Rust dynamic tool
// ---------------------------------------------------------------------

/// Run a fixture tool with an explicit cwd (the AT_FDCWD proofs).
fn run_in_dir(f: &Fixtures, cwd: &Path, tool: &str, args: &[&str], jail: Option<&str>) -> Run {
    let mut cmd = Command::new(f.dir.join("bin").join(tool));
    cmd.args(args)
        .current_dir(cwd)
        .env(preload_var(), &f.shim)
        .env("TEBAKO_TFS_MOUNTS", format!("{}:{MOUNT}", f.zip.display()))
        .env_remove("DYLD_PRINT_LIBRARIES");
    match jail {
        Some(j) => {
            cmd.env("TEBAKO_JAIL", j);
        }
        None => {
            cmd.env_remove("TEBAKO_JAIL");
        }
    }
    let out = cmd.output().unwrap();
    #[cfg(unix)]
    let signal = std::os::unix::process::ExitStatusExt::signal(&out.status);
    #[cfg(not(unix))]
    let signal = None;
    Run {
        rc: out.status.code().unwrap_or(-1),
        signal,
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

#[test]
fn at_family_serves_memfs_and_gates_at_fdcwd() {
    let Some(f) = fixtures() else { return };
    // fstatat on a memfs path: the engine answers (no extraction).
    let r = run(
        f,
        "at-probe",
        &["fstatat", &format!("{MOUNT}/data/secret.txt")],
        None,
    );
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout.trim(), format!("SIZE:{}", SECRET.len()));

    // dirfd-relative through a HOST dirfd: passes through to the host.
    let r = run(
        f,
        "at-probe",
        &["fstatat-rel", "hostfile.txt", f.work.to_str().unwrap()],
        None,
    );
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout.trim(), "SIZE:10");
    let r = run(
        f,
        "at-probe",
        &["openat", "hostfile.txt", f.work.to_str().unwrap()],
        None,
    );
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout, "HOST-FILE\n");

    // The AT_FDCWD regression pin, e2e form: a cwd-relative fstatat must
    // resolve against the cwd — never ENOTDIR (the fd-branch bug class
    // that broke runtime builds).
    let r = run_in_dir(f, &f.work, "at-probe", &["fstatat", "hostfile.txt"], None);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout.trim(), "SIZE:10");
    // …and the jail gates the same call (cwd outside the grant → EACCES).
    let r = run_in_dir(
        f,
        &f.work,
        "at-probe",
        &["fstatat", "hostfile.txt"],
        Some("deny"),
    );
    assert_eq!(r.rc, libc::EACCES, "stderr: {}", r.stderr);
}

#[cfg(target_os = "linux")]
#[test]
fn at_family_linux_extensions() {
    let Some(f) = fixtures() else { return };
    let secret = format!("{MOUNT}/data/secret.txt");

    // statx: the engine's answer in statx form, with the mask reported.
    let r = run(f, "at-probe", &["statx", &secret], None);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert!(
        r.stdout
            .starts_with(&format!("SIZE:{} MASK:", SECRET.len())),
        "stdout: {}",
        r.stdout
    );

    // fstatat64 (the LFS alias).
    let r = run(f, "at-probe", &["fstatat64", &secret], None);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout.trim(), format!("SIZE:{}", SECRET.len()));

    // The versioned pre-glibc-2.33 entry points.
    let r = run(f, "at-probe", &["__xstat", &secret], None);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout.trim(), format!("SIZE:{}", SECRET.len()));
    let r = run(f, "at-probe", &["__fxstatat", &secret], None);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout.trim(), format!("SIZE:{}", SECRET.len()));

    // getdents64 on a host directory passes through…
    let r = run(
        f,
        "at-probe",
        &["getdents64", f.work.to_str().unwrap()],
        None,
    );
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert!(r.stdout.starts_with("BYTES:"), "stdout: {}", r.stdout);
    let bytes: i64 = r
        .stdout
        .trim_start_matches("BYTES:")
        .trim()
        .parse()
        .unwrap();
    assert!(bytes > 0, "stdout: {}", r.stdout);
    // …and on a memfs REGULAR file fd the honest answer is ENOTDIR (20).
    let r = run(f, "at-probe", &["getdents64-file", &secret], None);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout.trim(), format!("ERRNO:{}", libc::ENOTDIR));
}

/// tebako#439 — the LFS64/fortify/versioned ALIAS surface is the same
/// jail. OpenSSL 3.6's BIO file path binds `fopen64` (crypto/o_fopen.c
/// defines `_FILE_OFFSET_BITS=64` itself on linux, so `openssl_fopen` —
/// the `BIO_new_file`/`X509_LOOKUP_load_file` choke point behind ruby's
/// `X509::Store#add_file` — tail-calls `fopen64@plt`, never `fopen`);
/// Rust std binds `openat64`, vendored fortify C++ binds `__openat_2`,
/// and `__fxstatat64` completes the versioned stat family (all four
/// imported by the 0.16.6 linux-gnu runtime exe). Each alias must serve
/// the memfs, fail EACCES under a deny jail, and pass an ro grant —
/// exactly like its plain-name twin.
#[cfg(target_os = "linux")]
#[test]
fn linux_alias_surface_jail_parity() {
    let Some(f) = fixtures() else { return };
    let secret = format!("{MOUNT}/data/secret.txt");

    // The alias serves the memfs (fopen64 delegates to the fopen body:
    // the Vfs answer materializes through dlmap2file like any stdio
    // read) — and keeps working under a deny jail (spec 08 §3).
    for jail in [None, Some("deny")] {
        let r = run(f, "alias-probe", &["fopen64", &secret], jail);
        assert_eq!(
            r.rc, 0,
            "fopen64 memfs, jail {jail:?}, stderr: {}",
            r.stderr
        );
        assert_eq!(r.stdout, SECRET, "fopen64 memfs stdout");
    }

    // The hole's shape: a denied HOST path through each alias → EACCES.
    for leg in ["fopen64", "openat64", "__openat_2", "__fxstatat64"] {
        let r = run(f, "alias-probe", &[leg, "/etc/hosts"], Some("deny"));
        assert_eq!(
            r.rc,
            libc::EACCES,
            "{leg} of a denied host path must fail EACCES, stderr: {}",
            r.stderr
        );
    }

    // The allowed-path control: an ro grant passes every read alias.
    let ro_jail = format!("deny;{}:/work:ro", f.work.display());
    let host = f.work.join("hostfile.txt");
    let host = host.to_str().unwrap();
    for leg in ["fopen64", "openat64", "__openat_2"] {
        let r = run(f, "alias-probe", &[leg, host], Some(&ro_jail));
        assert_eq!(r.rc, 0, "{leg} under the ro grant, stderr: {}", r.stderr);
        assert_eq!(r.stdout, "HOST-FILE\n", "{leg} stdout");
    }
    let r = run(f, "alias-probe", &["__fxstatat64", host], Some(&ro_jail));
    assert_eq!(
        r.rc, 0,
        "__fxstatat64 under the ro grant, stderr: {}",
        r.stderr
    );
    assert_eq!(r.stdout.trim(), "SIZE:10");
}

#[test]
fn dir_stream_rewind_tell_seek_and_readdir_r() {
    let Some(f) = fixtures() else { return };
    let r = run(f, "dir-stream", &[&format!("{MOUNT}/dir")], None);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    let expected = "r1:a.txt\ntell:1\nr2:b.txt\nr3:<end>\nafter-rewind:a.txt\nreaddir_r:0:b.txt\nreaddir_r:0:<end>\n";
    assert_eq!(r.stdout, expected, "stdout:\n{}", r.stdout);
}

#[test]
fn execve_of_memfs_helper_runs_without_extraction() {
    let Some(f) = fixtures() else { return };
    let helper = format!("{MOUNT}/bin/print-data");
    let data = format!("{MOUNT}/data/secret.txt");
    // execve replaces the process: the helper (materialized through the
    // dlmap2file host cache) prints the memfs data — proof the copy ran
    // AND the preload env reached it (it re-mounts the same image).
    let r = run(f, "spawn-helper", &["execve", &helper, &data], None);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout, SECRET, "stderr: {}", r.stderr);
}

#[test]
fn posix_spawn_of_memfs_helper_and_deny_jail_child_io() {
    let Some(f) = fixtures() else { return };
    let helper = format!("{MOUNT}/bin/print-data");
    let data = format!("{MOUNT}/data/secret.txt");
    let r = run(f, "spawn-helper", &["posix_spawn", &helper, &data], None);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout, SECRET, "stderr: {}", r.stderr);

    // Under a deny jail the memfs helper still spawns (memfs is
    // unaffected); the child's HOST read is what fails EACCES.
    let r = run(
        f,
        "spawn-helper",
        &["posix_spawn", &helper, "/etc/hosts"],
        Some("deny"),
    );
    assert_eq!(r.rc, libc::EACCES, "stderr: {}", r.stderr);
}

#[test]
fn rust_tool_reads_in_image_data() {
    let Some(f) = fixtures() else { return };
    if f.rust_tool.is_none() {
        return; // documented skip: no rustc on PATH
    }
    // std::fs::read_to_string (open/read/close through the shim).
    let r = run(
        f,
        "rust-tool",
        &["read", &format!("{MOUNT}/data/secret.txt")],
        None,
    );
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout, SECRET);
    // std::fs::metadata (the glibc stat family internally).
    let r = run(
        f,
        "rust-tool",
        &["metadata", &format!("{MOUNT}/data/secret.txt")],
        None,
    );
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout.trim(), format!("SIZE:{}", SECRET.len()));
    // std::fs::read_dir (opendir/readdir through the shim).
    let r = run(f, "rust-tool", &["read_dir", &format!("{MOUNT}/dir")], None);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout.trim(), "a.txt b.txt");
    // …and the deny jail gates the Rust binary identically.
    let r = run(f, "rust-tool", &["read", "/etc/hosts"], Some("deny"));
    assert_eq!(r.rc, libc::EACCES, "stderr: {}", r.stderr);
}

/// The linux LFS64+fortify surface (spec 22 class E): the JDK launcher
/// maps `JLI_Lseek` to `lseek64`, reads the END record through the
/// fortified `__read_chk`, stats via `__fxstat64`, and libzip mmaps the
/// jar central directory — all must be served by the shim on a flagged
/// memfs fd, never hit the kernel with the virtual fd (EBADF → "Invalid
/// or corrupt jarfile"). The anonymous-mmap probe pins the fd -1
/// bit-test lie (the JVM's PaX check): an ANONYMOUS request must pass
/// through to the host.
#[test]
fn linux_lseek64_and_mmap64_on_a_memfs_fd() {
    if !cfg!(target_os = "linux") {
        eprintln!("skip: lseek64/mmap64 are glibc entry points (linux only)");
        return;
    }
    let Some(f) = fixtures() else { return };
    let path = format!("{MOUNT}/data/secret.txt");
    let r = run(f, "mmap-probe", &[path.as_str()], None);
    assert_eq!(
        r.rc, 0,
        "mmap-probe failed (signal: {:?}), stderr: {} stdout: {}",
        r.signal, r.stderr, r.stdout
    );
    assert!(r.stdout.contains("anon-mmap:ok"), "stdout: {}", r.stdout);
    assert!(
        r.stdout.contains("lseek64-tail:E2E\n"),
        "stdout: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains("mmap64-head:VFS-SECRET-E2E"),
        "stdout: {}",
        r.stdout
    );
}

/// The darwin plain-`close` surface (spec 22 class E): the JVM's
/// `FileDescriptor.close0` imports PLAIN `close`, while the libc crate
/// maps `libc::close` to `close$NOCANCEL` on x86_64 darwin — so the
/// shim's close tuple used to cover only the NOCANCEL spelling and the
/// JVM's close of a flagged memfs fd fell through to the kernel (EBADF
/// → LauncherHelper jar.error1 — the macos-15-intel leg). The probe
/// CHECKS close's return on the flagged fd; on x86_64 it red-flags any
/// regression of the plain-close tuple (arm64: `libc::close` IS plain
/// close, one tuple covers both spellings).
#[test]
fn macos_plain_close_on_a_memfs_fd() {
    if !cfg!(target_os = "macos") {
        eprintln!("skip: the $NOCANCEL variant family is mach-o (macos only)");
        return;
    }
    let Some(f) = fixtures() else { return };
    let path = format!("{MOUNT}/data/secret.txt");
    let r = run(f, "close-probe", &[path.as_str()], None);
    assert_eq!(r.rc, 0, "close-probe failed, stderr: {}", r.stderr);
    assert!(r.stdout.contains("close-probe:ok"), "stdout: {}", r.stdout);
}

/// CPython's FileIO boot path (the python runtime factory's dogfood): `FileIO.__init__` runs `_Py_set_inheritable` →
/// `get_inheritable` → `fcntl(F_GETFD)` on the freshly opened flagged
/// memfs fd with raise=1 (Modules/_io/fileio.c:451) — unpatched, the
/// real fcntl answered EBADF and every source open died importing
/// `encodings`, before any user code. The probe replays the exact
/// sequence: O_CLOEXEC open → F_GETFD (bit set) → F_SETFD clear/set →
/// F_GETFL (truthful read-only) → F_SETFL accepted no-op → read →
/// close → EBADF on the dead fd → host-fd passthrough; on linux the
/// descriptor dance is replayed through `fcntl64` — glibc's headers
/// redirect fcntl→fcntl64 under _FILE_OFFSET_BITS=64 (CPython's
/// pyconfig.h sets it on every gnu build), so the gnu interpreter's
/// probe names fcntl64, never fcntl (tebako#529). Cross-platform:
/// fcntl's descriptor commands are plain POSIX.
#[test]
fn fcntl_on_a_memfs_fd() {
    let Some(f) = fixtures() else { return };
    let path = format!("{MOUNT}/data/secret.txt");
    let r = run(f, "fcntl-probe", &[path.as_str()], None);
    assert_eq!(r.rc, 0, "fcntl-probe failed, stderr: {}", r.stderr);
    assert!(r.stdout.contains("fcntl-probe:ok"), "stdout: {}", r.stdout);
}

/// tebako#1376: fcntl's variadic third argument is POINTER-width for the
/// locking commands (`F_SETLKW`/`F_SETLK`/`F_GETLK`/`F_OFD_*` take a
/// `struct flock *`). The interposer's fixed `int` slot narrowed the
/// pointer to 32 bits — the x86_64 shim's `fcntl_impl` did
/// `movl %edx, %ebp` before the tail call — so PHP's
/// `zend_shared_alloc_lock()` (`fcntl(lock_file, F_SETLKW, &fl)` at CLI
/// startup under `opcache.enable_cli=1`) reached the kernel with a
/// truncated address and died EFAULT ("Cannot create lock - Bad
/// address"). The probe's lock block takes a real write lock through the
/// HOST-fd passthrough arm (where the truncation lived) and replays it
/// through `fcntl64` on linux; both arches' slot widths are pinned —
/// register on x86_64, the [sp, 0] stack slot hoisted by the Darwin arm64
/// trampoline (`ldr x2`, never `w2`).
#[test]
fn fcntl_flock_pointer_on_a_host_fd() {
    let Some(f) = fixtures() else { return };
    let memfs = format!("{MOUNT}/data/secret.txt");
    let host = f.work.join("hostfile.txt");
    let r = run(
        f,
        "fcntl-probe",
        &[memfs.as_str(), host.to_str().unwrap()],
        None,
    );
    assert_eq!(r.rc, 0, "fcntl-probe failed, stderr: {}", r.stderr);
    assert!(r.stdout.contains("fcntl-probe:ok"), "stdout: {}", r.stdout);
}

/// tebako#534 — libxml2's `xmlInputFromFd` dup()s its fd unconditionally
/// and every VFS-fed parse died EBADF (the xml2rfc feedstock's lxml
/// compat shim is the workaround this fix retires). The probe pins the
/// whole dup class end-to-end: dup of a memfs fd clones the open-file
/// description (a read through the clone continues the ORIGINAL's
/// position; an lseek through the clone moves it), dup clears FD_CLOEXEC
/// while F_DUPFD_CLOEXEC sets it, dup2 onto a second live memfs fd
/// rebinds the number to the source's description (the regression pin),
/// dup2(fd, fd) is the liveness-checked no-op, a host-numbered dup2
/// target is ENOTSUP (the named error), a dead fd is EBADF, and host
/// fds pass through untouched.
#[test]
fn dup_family_on_a_memfs_fd() {
    let Some(f) = fixtures() else { return };
    let path = format!("{MOUNT}/data/secret.txt");
    let r = run(f, "dup-probe", &[path.as_str()], None);
    assert_eq!(r.rc, 0, "dup-probe failed, stderr: {}", r.stderr);
    assert!(r.stdout.contains("dup-probe:ok"), "stdout: {}", r.stdout);
}

/// tebako#444 — the fopen write/append/update modes ride the SAME jail
/// gate as open(O_WRONLY/O_CREAT/O_RDWR): pre-fix every non-'r' mode
/// sailed through to the real fopen ungated, and "r+" was misclassified
/// as a read (writes landed in the materialized copy, silently lost).
/// The matrix: every write-ish mode ("w","a","r+","w+","a+","wx") of a
/// host path is EACCES under deny, EROFS against an ro grant, and succeeds
/// under an rw grant; a memfs-HELD path is EROFS under NO jail at all
/// (payload images are always ro); "r+" of a memfs file is EROFS (the
/// update classification pin). The audit's adjacent-write legs ride
/// along: open(O_WRONLY|O_CREAT)/open(O_RDWR) (gated by the engine from
/// the start — regression pins) and creat (never interposed before this
/// fix — glibc builds it over libc-internal open aliases, libSystem
/// gives it its own stub).
#[test]
fn fopen_write_modes_ride_the_jail_gate() {
    let Some(f) = fixtures() else { return };
    let secret = format!("{MOUNT}/data/secret.txt");
    let host = f.work.join("hostfile.txt");
    let host = host.to_str().unwrap();
    let deny = "deny";
    let ro_jail = format!("deny;{}:/work:ro", f.work.display());

    // Every write-ish mode of a host path: EACCES under deny…
    for mode in ["w", "a", "r+", "w+", "a+", "wx"] {
        let r = run(f, "fopen-probe", &["fopen-write", mode, host], Some(deny));
        assert_eq!(
            r.rc,
            libc::EACCES,
            "fopen({host}, {mode:?}) under deny, stderr: {}",
            r.stderr
        );
        assert!(
            r.stderr.contains("Permission denied"),
            "fopen {mode:?}: the named EACCES, stderr: {}",
            r.stderr
        );
        // …and EROFS against the ro grant.
        let r = run(
            f,
            "fopen-probe",
            &["fopen-write", mode, host],
            Some(&ro_jail),
        );
        assert_eq!(
            r.rc,
            libc::EROFS,
            "fopen({host}, {mode:?}) against the ro grant, stderr: {}",
            r.stderr
        );
    }
    // The audit's adjacent-write legs, deny arm.
    for leg in ["open-write", "open-rdwr", "creat-write"] {
        let r = run(f, "fopen-probe", &[leg, host], Some(deny));
        assert_eq!(
            r.rc,
            libc::EACCES,
            "{leg} of a denied host path, stderr: {}",
            r.stderr
        );
        let r = run(f, "fopen-probe", &[leg, host], Some(&ro_jail));
        assert_eq!(
            r.rc,
            libc::EROFS,
            "{leg} against the ro grant, stderr: {}",
            r.stderr
        );
    }

    // The rw grant passes the write through — the file really lands.
    let outdir = f.dir.join("rw-out");
    std::fs::create_dir_all(&outdir).unwrap();
    let outfile = outdir.join("created.txt");
    let rw_jail = format!("deny;{}:/rw:rw", outdir.display());
    let r = run(
        f,
        "fopen-probe",
        &["fopen-write", "w", outfile.to_str().unwrap()],
        Some(&rw_jail),
    );
    assert_eq!(r.rc, 0, "rw-granted fopen write, stderr: {}", r.stderr);
    assert_eq!(r.stdout, "OK:w\n");
    assert_eq!(std::fs::read(&outfile).unwrap(), b"Z");
    let r = run(
        f,
        "fopen-probe",
        &["creat-write", outdir.join("created2.txt").to_str().unwrap()],
        Some(&rw_jail),
    );
    assert_eq!(r.rc, 0, "rw-granted creat, stderr: {}", r.stderr);

    // A memfs-HELD path: EROFS with NO jail at all (payload images are
    // always ro) — the "w" form and the "r+" update-classification pin.
    let r = run(f, "fopen-probe", &["fopen-write", "w", &secret], None);
    assert_eq!(
        r.rc,
        libc::EROFS,
        "memfs-held fopen w, stderr: {}",
        r.stderr
    );
    let r = run(f, "fopen-probe", &["fopen-write", "r+", &secret], None);
    assert_eq!(
        r.rc,
        libc::EROFS,
        "memfs-held fopen r+ (the update classification pin), stderr: {}",
        r.stderr
    );
    // The engine-side write gate on the same path (the regression pin —
    // open was never the hole, and must stay gated).
    let r = run(f, "fopen-probe", &["open-rdwr", &secret], None);
    assert_eq!(
        r.rc,
        libc::EROFS,
        "memfs-held open(O_RDWR), stderr: {}",
        r.stderr
    );
    let r = run(f, "fopen-probe", &["creat-write", &secret], None);
    assert_eq!(r.rc, libc::EROFS, "memfs-held creat, stderr: {}", r.stderr);

    // Controls: the read side still serves the memfs under deny, the
    // host read is EACCES under deny (both pre-existing; must not
    // regress), and an UNjailed host write succeeds (no false denial
    // under the open policy).
    let r = run(f, "fopen-probe", &["fopen-read", &secret], Some(deny));
    assert_eq!(r.rc, 0, "memfs fopen read under deny, stderr: {}", r.stderr);
    assert_eq!(r.stdout, SECRET);
    let r = run(f, "fopen-probe", &["fopen-read", host], Some(deny));
    assert_eq!(r.rc, libc::EACCES, "host fopen read under deny");
    let plain = f.dir.join("plain.txt");
    let r = run(
        f,
        "fopen-probe",
        &["fopen-write", "w", plain.to_str().unwrap()],
        None,
    );
    assert_eq!(r.rc, 0, "unjailed host fopen write, stderr: {}", r.stderr);
    assert_eq!(std::fs::read(&plain).unwrap(), b"Z");
}

/// The 2026-08-22 fork/exec deadlock regression pin (runtime 0.16.4: a
/// payload mounted at `/` spawning `git clone` wedged git's pre-exec
/// helper child). The fixture forks; the CHILD execve's a HOST binary
/// whose path is covered by the root mount — the exec materialization
/// probe reads the in-image manifest through dwarfs-t's block cache,
/// whose worker pool did not survive the fork, and waits on a future no
/// dead thread completes. The fork-child guard passes every engine entry
/// in a fork child through to the real libc, so the exec completes.
///
/// Needs the DWARFS image: the zip backend has no worker pool, so a zip
/// mount cannot distinguish the guard from the bug. The fixture is its
/// own watchdog — a wedged child is SIGKILLed and reported as rc 124, so
/// a regression FAILS here instead of hanging the suite.
///
/// The exec'd grandchild (print-data, a non-SIP host binary) re-enters a
/// fresh, healthy shim through the inherited preload env and reads a host
/// file covered by the root mount — proving the spec 22 §3
/// child-namespace propagation survives the guard.
#[test]
fn fork_child_exec_under_root_mount_completes() {
    let Some(f) = fixtures() else { return };
    let mut cmd = Command::new(f.dir.join("bin").join("fork-exec"));
    cmd.arg(f.dir.join("bin").join("print-data"))
        .arg(f.work.join("hostfile.txt"))
        .env(preload_var(), &f.shim)
        .env("TEBAKO_TFS_MOUNTS", format!("{}:/", f.dwarfs.display()))
        .env_remove("DYLD_PRINT_LIBRARIES")
        .env_remove("TEBAKO_JAIL");
    let out = cmd.output().unwrap();
    #[cfg(unix)]
    let signal = std::os::unix::process::ExitStatusExt::signal(&out.status);
    #[cfg(not(unix))]
    let signal = None;
    assert_eq!(
        out.status.code(),
        Some(0),
        "fork-exec failed (signal: {signal:?}, rc 124 = wedged child — the \
         fork/exec deadlock regression), stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        out.stdout, b"HOST-FILE\n",
        "the grandchild's host read under the root mount"
    );
}

// ---------------------------------------------------------------------
// The 2026-09-03 dogfood linux-gnu pair: realpath + vfork (spec 07 §8)
// ---------------------------------------------------------------------

/// glibc realpath(3) walks the path with libc-INTERNAL stat/readlink
/// aliases that PLT interposition never sees — so before the shim
/// interposed the realpath family, realpath under a VFS mount fell
/// through to the host resolver. On a root-mounted payload whose
/// spelling crosses a host symlink (usrmerge /lib → usr/lib on the
/// ubuntu:24.04 dogfood container) the JDK's File.getCanonicalFile
/// leaked the RESOLVED spelling into URLClassPath, the jar lookup then
/// missed, and the user saw ClassNotFoundException on a byte-perfect
/// jar. The shim now answers covered paths with the MOUNT spelling
/// (lexically normalized — the VFS is already canonical; host symlink
/// resolution must never rewrite a VFS path).
///
/// The red state is portable (macOS + linux): pre-fix there was no
/// realpath interpose at all, so the probe below fell through to the
/// host realpath — which resolved the symlinked mount point and then
/// ENOENT'd on the in-image file.
#[test]
fn realpath_under_symlinked_mount_keeps_the_vfs_spelling() {
    let Some(f) = fixtures() else { return };
    // A symlinked mount spelling: vlink → vtarget. The image mounts at
    // the LINK; realpath must answer with the link spelling, not the
    // host-resolved target.
    let target = f.dir.join("vtarget");
    std::fs::create_dir_all(&target).unwrap();
    let link = f.dir.join("vlink");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let want = format!("{}/data/secret.txt", link.display());
    let mounts = format!("{}:{}", f.zip.display(), link.display());

    // Caller-buffer arm (the JDK's canonicalize_md.c shape).
    let r = run_with_mounts(f, "realpath-probe", &[&want], &mounts, None);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(
        r.stdout,
        format!("{want}\n"),
        "the VFS spelling, not the host-canonicalized one"
    );

    // NULL-buffer arm (glibc canonicalize_file_name semantics).
    let r = run_with_mounts(f, "realpath-probe", &[&want, "null"], &mounts, None);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout, format!("{want}\n"), "NULL-buffer arm");

    // Host control: an uncovered host path still gets the HOST realpath
    // (f.dir is canonicalized at fixture build, so the host canonical
    // form is exactly this spelling).
    let host = f.work.join("hostfile.txt").display().to_string();
    let r = run_with_mounts(f, "realpath-probe", &[&host], &mounts, None);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout, format!("{host}\n"), "host passthrough");

    // The NULL-arm host pass-through — Rust std::fs::canonicalize's only
    // shape, and the jail bind's canonicalize rides it. A plain-dlsym
    // realpath on glibc ≤ 2.31 lands on the GLIBC_2.0 compat twin
    // (__old_realpath), which EINVALs a NULL buffer: the 0.16.19 factory
    // re-cut's linux-gnu x86_64 legs (ubuntu-20.04) died at the child
    // constructor's policy bind with exactly that (2026-09-02). The
    // pass-through reroutes the arm to canonicalize_file_name; this pin
    // keeps the arm exercised on every CI host glibc.
    let r = run_with_mounts(f, "realpath-probe", &[&host, "null"], &mounts, None);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(r.stdout, format!("{host}\n"), "NULL-arm host passthrough");
}

/// An in-image link resolves to its target's spelling (spec 11 §9). The
/// C ABI learned the three link verbs in 2.8.60, so `realpath` must now
/// answer the target: the link's own spelling is what the pre-link shim
/// could only answer, and it made `File.getCanonicalFile` disagree with
/// the following `stat` about one file. A dangling link answers ENOENT
/// tebako#920: `getcwd` from the shim's constructor and from a plain
/// call answers the HOST directory in a preloaded process. Before the
/// fix this died with 506 frames of the same `getcwd` image offset; the
/// probe is the reproduction, and its two lines are the contract (the
/// constructor's answer equals main's, and both name the directory the
/// child was started in).
#[test]
fn getcwd_answers_from_preloaded_code() {
    let Some(f) = fixtures() else { return };
    let here = std::env::current_dir().expect("the test process has a cwd");
    let r = run_with_mounts(f, "getcwd-probe", &[], "", None);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    let want = format!("ctor:{}\nmain:{}\n", here.display(), here.display());
    assert_eq!(r.stdout, want, "stderr: {}", r.stderr);
}

/// tebako#1158 — the macOS pkg-postinstall warm-dispatch hang. libSystem's
/// getcwd keys on (st_dev, st_ino) of INTERPOSED stat answers twice: the
/// fcntl(F_GETPATH) fast path's identity double-check, and the walk-up
/// fallback's `stat("/")` root reference. The engine's RawStat carries no
/// host identity (fill_stat zeroes the pair), and the synthetic namespace
/// root makes "/" itself a VFS answer whenever ANY mount is live — so a
/// process whose KERNEL cwd is a VFS-held spelling (the postinstall's
/// `cd /`, the payload mounted at "/") declines the fast path (EINVAL on
/// the double-check) and then never matches the walk-up's poisoned root
/// reference: the climb at "/" re-discovers the "." entry and loops at
/// 100% CPU forever — the issue's zero-output hang, which the CI legs met
/// as the 6-hour cap. The shim's getcwd now answers the host arm from the
/// kernel's own channel (proc_pidinfo), never running libSystem's
/// identity-keyed code at all.
///
/// The probe's FIRST call is the NULL-buf arm (ruby's ruby_getcwd shape):
/// pre-fix that is the walk-up's unbounded reallocf growth, so the
/// deadline — never an assertion diff — is the red signal. Three legs:
/// the incident's exact composition (mount at "/", cwd "/"), the minimal
/// synthetic-root form (the mount elsewhere, cwd "/"), and the normal-run
/// control (mount at "/", cwd a plain host dir — the shape every non-pkg
/// run already takes). macOS only: the walk-up lives in libSystem;
/// glibc's getcwd is the getcwd(2) syscall and never walks.
#[cfg(target_os = "macos")]
#[test]
fn getcwd_from_a_vfs_held_kernel_cwd_never_spins() {
    let Some(f) = fixtures() else { return };
    let probe = f.dir.join("bin").join("getcwd-held-probe");
    let run = |mounts: &str, cwd: &Path| {
        let mut cmd = Command::new(&probe);
        cmd.current_dir(cwd)
            .env(preload_var(), &f.shim)
            .env("TEBAKO_TFS_MOUNTS", mounts)
            .env_remove("DYLD_PRINT_LIBRARIES")
            .env_remove("TEBAKO_JAIL");
        run_deadlined(&mut cmd, 10)
    };

    // The incident's exact composition.
    let root_mounts = format!("{}:/", f.zip.display());
    let Some(out) = run(&root_mounts, Path::new("/")) else {
        panic!(
            "getcwd from a root-held cwd wedged past 10 s — the tebako#1158 \
             walk-up spin is back"
        );
    };
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "null:/\nbuf:/\n",
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // The minimal synthetic-root form: the mount is NOT at "/", yet "/"
    // is still a VFS answer (the namespace root), so the walk-up's root
    // reference is poisoned exactly the same way.
    let Some(out) = run(&format!("{}:{MOUNT}", f.zip.display()), Path::new("/")) else {
        panic!("getcwd from / with only a synthetic root wedged past 10 s");
    };
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "null:/\nbuf:/\n",
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // The normal-run control: a plain host cwd answers itself, unchanged.
    let Some(out) = run(&root_mounts, &f.work) else {
        panic!("getcwd from a host cwd under a root mount wedged past 10 s");
    };
    let want = format!("null:{0}\nbuf:{0}\n", f.work.display());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        want,
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// and a cycle ELOOP, as POSIX does; both used to succeed with the link
/// spelling, because the routing stat was the lstat form.
#[test]
fn realpath_resolves_an_in_image_link() {
    let Some(f) = fixtures() else { return };
    // The image: a relative link (stays in its own directory), a dangling
    // one, and a two-hop cycle.
    let tree = f.dir.join("linktree");
    std::fs::create_dir_all(tree.join("data")).unwrap();
    std::fs::create_dir_all(tree.join("bin")).unwrap();
    std::fs::write(tree.join("data/value.txt"), b"VALUE\n").unwrap();
    std::os::unix::fs::symlink("../data/value.txt", tree.join("bin/alias")).unwrap();
    std::os::unix::fs::symlink("../missing", tree.join("data/dangling")).unwrap();
    std::os::unix::fs::symlink("loop-b", tree.join("data/loop-a")).unwrap();
    std::os::unix::fs::symlink("loop-a", tree.join("data/loop-b")).unwrap();
    let mut config = limnifs_write::WriteConfig::default_v0_1();
    config.dictionaries.enabled = false;
    let artifact = limnifs_write::write_directory_with_config(&tree, &config).unwrap();
    assert!(
        artifact.metadata_sidecar.is_none(),
        "the link fixture keeps its metadata inline"
    );
    let mut image = artifact.bytes;
    for slab in &artifact.slabs {
        image.extend_from_slice(&slab.bytes);
    }
    let image_path = f.dir.join("linktree.tfs");
    std::fs::write(&image_path, image).unwrap();
    let mounts = format!("{}:/link", image_path.display());

    let r = run_with_mounts(f, "realpath-probe", &["/link/bin/alias"], &mounts, None);
    assert_eq!(r.rc, 0, "stderr: {}", r.stderr);
    assert_eq!(
        r.stdout, "/link/data/value.txt\n",
        "the target's spelling, not the link's"
    );

    let r = run_with_mounts(f, "realpath-probe", &["/link/data/dangling"], &mounts, None);
    assert_eq!(r.rc, 1, "stderr: {}", r.stderr);
    assert_eq!(
        r.stdout,
        format!("ERR {}\n", libc::ENOENT),
        "a dangling link has no canonical form"
    );

    let r = run_with_mounts(f, "realpath-probe", &["/link/data/loop-a"], &mounts, None);
    assert_eq!(r.rc, 1, "stderr: {}", r.stderr);
    assert_eq!(
        r.stdout,
        format!("ERR {}\n", libc::ELOOP),
        "a cycle is ELOOP, never a hang"
    );
}

/// The vfork arm of the fork guard: pthread_atfork handlers do NOT run
/// for vfork(2), so the atfork guard alone never armed in a vfork child
/// — and a vfork child shares the parent's whole address space with the
/// parent's calling thread suspended in the kernel. dash's execvp PATH
/// search hit exactly this in the dogfood repro (parent in kernel_clone,
/// child in futex_wait). The pid gate (INIT_PID) catches what atfork
/// cannot: the child's getpid differs from the init pid even though the
/// address space is shared, so every engine entry in the child passes
/// through to the host libc — the same semantics as the fork guard.
///
/// The fixture stats a path that exists IN THE IMAGE (root-mounted
/// DWARFS — the zip backend has no worker pool, so it cannot
/// distinguish the guard from the bug) but not on the host: the gated
/// child must answer the HOST's ENOENT ('E'). Ungated, the child either
/// wedges in the engine (the fixture's sibling watchdog SIGKILLs the
/// probe's process group after a grace window — a wedged vfork child
/// suspends the parent, so the parent cannot be its own watchdog) or
/// answers the image's 'H'. Both fail here; a regression can never hang
/// the suite.
#[test]
fn vfork_child_stat_answers_from_the_host() {
    let Some(f) = fixtures() else { return };
    let mut cmd = Command::new(f.dir.join("bin").join("vfork-probe"));
    cmd.arg("/data/secret.txt")
        .env(preload_var(), &f.shim)
        .env("TEBAKO_TFS_MOUNTS", format!("{}:/", f.dwarfs.display()))
        .env_remove("DYLD_PRINT_LIBRARIES")
        .env_remove("TEBAKO_JAIL");
    let out = cmd.output().unwrap();
    #[cfg(unix)]
    let signal = std::os::unix::process::ExitStatusExt::signal(&out.status);
    #[cfg(not(unix))]
    let signal = None;
    assert_eq!(
        out.status.code(),
        Some(0),
        "vfork-probe failed (signal: {signal:?} — SIGKILL here means the \
         watchdog fired: the vfork child wedged in the engine, the \
         pid-gate regression), stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        out.stdout, b"E\n",
        "the vfork child answered the HOST stat (ENOENT), not the image"
    );
}

/// tebako#1149: the two virtual-cwd contracts, pinned end-to-end with
/// the shim's own syscall surface (the issue's R-Q minimal repro —
/// `Open3.popen3("/bin/true", chdir: "/__tfs__")` + `Dir.getwd` —
/// transliterated to the C probe so the injected shim is the code under
/// test).
///
/// The contract arm: with a virtual cwd recorded, `getcwd(NULL, 0)` —
/// ruby `ruby_getcwd`'s shape, the call `Dir.getwd` and
/// `File.absolute_path` route through — must answer a malloc copy of
/// the recorded point. Pre-fix the arm answered ERANGE for every NULL
/// buffer, which is exactly the issue's `Errno::ERANGE` on any thread
/// holding a virtual cwd.
///
/// The poison arm: ruby's unprivileged spawn is `vfork(2)`, and the
/// child applies the spawn's `chdir:` option inside the parent's shared
/// address space. Ungated, the child's shim `chdir` wrote the phantom
/// VFS point into the PARENT thread's TLS cell, where it persisted
/// after the child exec'd. The pid gate (spec 22 §3.5's vfork backstop)
/// now no-ops the child's write, so the calling thread's getcwd after
/// the spawn still answers the point the thread itself recorded. This
/// is the red probe for both fixes at once: pre-fix it dies at the
/// first `getcwd(NULL, 0)` (contract bug), and with only the contract
/// fix it dies at the second (phantom answer).
#[test]
fn a_vfork_spawn_neither_poisons_nor_eranges_the_calling_threads_cwd() {
    let Some(f) = fixtures() else { return };
    let r = run(f, "vcwd-probe", &["/tfs/data", "/tfs/dir"], None);
    assert_eq!(
        r.rc, 0,
        "vcwd-probe failed (signal: {:?}), stderr: {}",
        r.signal, r.stderr
    );
    assert_eq!(
        r.stdout, "pre:/tfs/data\npost:/tfs/data\n",
        "the calling thread's cwd is its own recorded point — never the \
         vfork child's phantom and never an ERANGE (tebako#1149)"
    );
}

// ---------------------------------------------------------------------
// tebako#448: the macOS insertion guard (arm64e / Rosetta exec targets)
// ---------------------------------------------------------------------

/// Compile the insert-probe for one `-arch`. None — with a stderr note,
/// the suite's documented skip idiom — when the toolchain cannot build
/// that arch at all (the absent-prerequisite arm; the standard-fixture
/// "a cc that fails is a hard failure" rule does not cover optional arch
/// slices).
#[cfg(target_os = "macos")]
fn compile_arch_probe(f: &Fixtures, arch: &str) -> Option<PathBuf> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/insert-probe.c");
    let out = f.dir.join("bin").join(format!("insert-probe-{arch}"));
    let o = Command::new("cc")
        .arg("-O2")
        .arg("-arch")
        .arg(arch)
        .arg("-o")
        .arg(&out)
        .arg(&src)
        .output()
        .unwrap();
    if !o.status.success() {
        eprintln!(
            "skip: cc -arch {arch} unsupported: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        return None;
    }
    Some(out)
}

/// Preflight: does the probe RUN here unarmed (no insertion, no mounts)?
/// Distinguishes a usable arch leg from a host that cannot run the arch
/// at all — Rosetta absent, or a kernel refusing third-party arm64e
/// (macOS 14.1: "not running binary built against preview arm64e ABI").
#[cfg(target_os = "macos")]
fn arch_probe_runs(probe: &Path) -> bool {
    Command::new(probe)
        .env_remove("DYLD_INSERT_LIBRARIES")
        .env_remove("TEBAKO_TFS_MOUNTS")
        .output()
        .map(|o| o.status.code() == Some(42))
        .unwrap_or(false)
}

/// Launch the inserted spawn-helper so its INTERPOSED exec/spawn surface
/// execs the probe with the inherited env — the guard's decision point.
/// `path_override` arms the spawnp bare-name leg's PATH search; `debug`
/// sets TEBAKO_DEBUG_TFS so the guard's own strip note lands on stderr.
#[cfg(target_os = "macos")]
fn run_guarded(f: &Fixtures, mode: &str, target: &str, path: Option<&Path>, debug: bool) -> Run {
    let mut cmd = Command::new(f.dir.join("bin").join("spawn-helper"));
    cmd.arg(mode)
        .arg(target)
        .arg("x")
        .env(preload_var(), &f.shim)
        .env("TEBAKO_TFS_MOUNTS", "")
        .env_remove("TEBAKO_JAIL")
        .env_remove("DYLD_PRINT_LIBRARIES");
    if let Some(p) = path {
        cmd.env("PATH", p);
    }
    if debug {
        cmd.env("TEBAKO_DEBUG_TFS", "1");
    }
    let out = cmd.output().unwrap();
    let signal = std::os::unix::process::ExitStatusExt::signal(&out.status);
    Run {
        rc: out.status.code().unwrap_or(-1),
        signal,
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// tebako#448 — the macOS insertion guard. A virtualized parent (the
/// shim loaded via DYLD_INSERT_LIBRARIES) execs a child whose Mach-O the
/// arm64-only interpose dylib cannot load: before the fix the forwarded
/// insertion made dyld TERMINATE the child ("mach-o file, but is an
/// incompatible architecture (have 'arm64', need 'arm64e')" — the 0.16.7
/// native_ext leg on macos-14). The interposed execve/posix_spawn/
/// posix_spawnp must strip DYLD_INSERT_LIBRARIES for exactly those
/// targets and keep it otherwise.
///
/// Three legs: an arm64 CONTROL (insertion kept — the child reports the
/// var and exits 42), an x86_64-only probe under Rosetta (no arm64 slice
/// → stripped; runs all three exec surfaces incl. spawnp's bare-name PATH
/// resolution), and an arm64e probe — the issue's exact shape — which
/// skips loudly on hosts whose kernel refuses third-party arm64e
/// binaries (macOS 14.1's "preview arm64e ABI" refusal; the macos-14 CI
/// runners run them, and that is where the bug bit).
#[cfg(target_os = "macos")]
#[test]
fn exec_strips_insertion_when_the_target_cannot_load_the_dylib() {
    let Some(f) = fixtures() else { return };

    // The arm64 control: the guard must NOT strip what dyld can load —
    // the inserted child reports the inherited var and exits 42. (cc must
    // build the host's own arch — a hard failure otherwise, per the
    // suite's skip policy.)
    let arm64 = compile_arch_probe(f, "arm64").expect("the host arch compiles");
    let r = run_guarded(f, "execve", arm64.to_str().unwrap(), None, false);
    assert_eq!(
        r.rc, 42,
        "arm64 control (signal: {:?}), stderr: {}",
        r.signal, r.stderr
    );
    assert_eq!(r.stdout, "INSERT:set\n", "the control keeps insertion");

    // The x86_64-only leg: no arm64 slice → the arm64 dylib cannot load
    // (dyld's own words on this host, pre-fix: "incompatible architecture
    // (have 'arm64', need 'x86_64')" + SIGABRT). Stripped, the child runs.
    if let Some(x64) = compile_arch_probe(f, "x86_64") {
        if arch_probe_runs(&x64) {
            for mode in ["execve", "posix_spawn"] {
                let r = run_guarded(f, mode, x64.to_str().unwrap(), None, true);
                assert_eq!(
                    r.rc, 42,
                    "x86_64 {mode} (signal: {:?} — pre-fix dyld aborts here), stderr: {}",
                    r.signal, r.stderr
                );
                assert_eq!(r.stdout, "INSERT:unset\n", "x86_64 {mode} kept the var");
                // The guard's own note on the crate's debug channel —
                // proof the strip fired, not that dyld relented.
                assert!(
                    r.stderr.contains("[preload] strip DYLD_INSERT_LIBRARIES"),
                    "x86_64 {mode}: the guard note, stderr: {}",
                    r.stderr
                );
            }
            // spawnp of a BARE name: the guard resolves it through the
            // caller's PATH, then strips by the resolved file's slices.
            let r = run_guarded(
                f,
                "posix_spawnp",
                "insert-probe-x86_64",
                Some(&f.dir.join("bin")),
                false,
            );
            assert_eq!(
                r.rc, 42,
                "x86_64 posix_spawnp (signal: {:?}), stderr: {}",
                r.signal, r.stderr
            );
            assert_eq!(r.stdout, "INSERT:unset\n", "spawnp bare-name strip");
        } else {
            eprintln!("skip: the x86_64 probe does not run here (Rosetta absent)");
        }
    }

    // The arm64e leg — the issue's exact dyld kill.
    if let Some(arm64e) = compile_arch_probe(f, "arm64e") {
        if arch_probe_runs(&arm64e) {
            for mode in ["execve", "posix_spawn"] {
                let r = run_guarded(f, mode, arm64e.to_str().unwrap(), None, false);
                assert_eq!(
                    r.rc, 42,
                    "arm64e {mode} (signal: {:?} — the tebako#448 kill), stderr: {}",
                    r.signal, r.stderr
                );
                assert_eq!(r.stdout, "INSERT:unset\n", "arm64e {mode} kept the var");
            }
        } else {
            eprintln!(
                "skip: this host's kernel refuses third-party arm64e binaries \
                 (preview ABI) — the arm64e leg proves out on macos-14 CI"
            );
        }
    }
}

// ---------------------------------------------------------------------
// The network axis (spec 08 §2 — the socket family's e2e proof)
// ---------------------------------------------------------------------

/// One loopback listener per test (the connect target the kernel will
/// accept on); the port is ephemeral, the address always 127.0.0.1.
fn loopback_listener() -> (std::net::TcpListener, u16) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    (l, port)
}

/// [`run`] with extra env (the journal override).
fn run_with_env(
    f: &Fixtures,
    tool: &str,
    args: &[&str],
    jail: Option<&str>,
    extra: &[(&str, String)],
) -> Run {
    let mounts = format!("{}:{MOUNT}", f.zip.display());
    let mut cmd = Command::new(f.dir.join("bin").join(tool));
    cmd.args(args)
        .env(preload_var(), &f.shim)
        .env("TEBAKO_TFS_MOUNTS", mounts)
        .env_remove("DYLD_PRINT_LIBRARIES")
        .env_remove("TEBAKO_OFFLINE")
        .env_remove("TEBAKO_LAZY_SEAL");
    match jail {
        Some(j) => {
            cmd.env("TEBAKO_JAIL", j);
        }
        None => {
            cmd.env_remove("TEBAKO_JAIL");
        }
    }
    for (k, v) in extra {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    #[cfg(unix)]
    let signal = std::os::unix::process::ExitStatusExt::signal(&out.status);
    #[cfg(not(unix))]
    let signal = None;
    Run {
        rc: out.status.code().unwrap_or(-1),
        signal,
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// The floor: under `deny` with no `net:` grant, a loopback connect is the
/// jail's EPERM — journaled with the peer and `op=connect`.
#[test]
fn net_deny_floor_refuses_and_journals() {
    let Some(f) = fixtures() else { return };
    let (_l, port) = loopback_listener();
    let journal = f.dir.join("net-deny.journal");
    let r = run_with_env(
        f,
        "connect-probe",
        &["127.0.0.1", &port.to_string()],
        Some("deny"),
        &[(
            "TEBAKO_JAIL_JOURNAL",
            journal.to_string_lossy().into_owned(),
        )],
    );
    assert_eq!(r.rc, 3, "stderr: {} stdout: {}", r.stderr, r.stdout);
    assert!(r.stdout.contains("REFUSED 1"), "stdout: {}", r.stdout);
    let log = std::fs::read_to_string(&journal).unwrap();
    assert!(
        log.contains(&format!("event=jail-deny peer=127.0.0.1:{port}"))
            && log.contains("op=connect"),
        "journal: {log}"
    );
}

/// A literal-IP grant passes the connect; a port pin bites on any other
/// port.
#[test]
fn net_grants_allow_and_the_port_pin_bites() {
    let Some(f) = fixtures() else { return };
    let (_l, port) = loopback_listener();
    let (_l2, port2) = loopback_listener();
    let jail = format!("deny;net:127.0.0.1:{port}");
    let ok = run(
        f,
        "connect-probe",
        &["127.0.0.1", &port.to_string()],
        Some(&jail),
    );
    assert_eq!(ok.rc, 0, "stderr: {} stdout: {}", ok.stderr, ok.stdout);
    assert_eq!(ok.stdout, "CONNECTED\n");
    let refused = run(
        f,
        "connect-probe",
        &["127.0.0.1", &port2.to_string()],
        Some(&jail),
    );
    assert_eq!(
        refused.rc, 3,
        "the unpinned port must refuse, stderr: {} stdout: {}",
        refused.stderr, refused.stdout
    );
}

/// The name bridge: a `net:localhost` grant judges the numeric peer
/// through the probe's own getaddrinfo observation — and a literal-IP
/// probe (whose observation maps the address to itself, never to the
/// granted name) is refused. That asymmetry is the contract: grants name
/// INTENT, not an address the name once had.
#[test]
fn net_name_grants_judge_through_the_resolver_observation() {
    let Some(f) = fixtures() else { return };
    let (_l, port) = loopback_listener();
    let jail = "deny;net:localhost";
    // The `4` pin keeps "localhost" on the listener's family everywhere
    // (some resolvers answer ::1 first).
    let by_name = run(
        f,
        "connect-probe",
        &["localhost", &port.to_string(), "4"],
        Some(jail),
    );
    assert_eq!(
        by_name.rc, 0,
        "the granted name must pass (stderr: {} stdout: {})",
        by_name.stderr, by_name.stdout
    );
    let by_ip = run(
        f,
        "connect-probe",
        &["127.0.0.1", &port.to_string()],
        Some(jail),
    );
    assert_eq!(
        by_ip.rc, 3,
        "the literal probe names no granted host (stderr: {} stdout: {})",
        by_ip.stderr, by_ip.stdout
    );
}

/// Under `open` (and with no jail at all) the axis changes nothing.
#[test]
fn net_open_policy_and_no_policy_pass() {
    let Some(f) = fixtures() else { return };
    let (_l, port) = loopback_listener();
    for jail in [None, Some("open")] {
        let r = run(f, "connect-probe", &["127.0.0.1", &port.to_string()], jail);
        assert_eq!(
            r.rc, 0,
            "jail {jail:?}: stderr: {} stdout: {}",
            r.stderr, r.stdout
        );
    }
}

/// tebako#1304: exec of a pressed package executable (a file carrying a
/// tpkg trailer) strips the outer shim insertion and namespace contract
/// — the inner package bootstraps a fresh namespace. An ordinary child
/// keeps the #1270 re-assertion.
#[test]
fn a_nested_package_target_gets_the_outer_namespace_stripped() {
    let Some(f) = fixtures() else { return };
    let probe = f.dir.join("bin").join("env-probe");
    let pkg_tool = f.dir.join("bin").join("env-pkg");
    let len = std::fs::copy(&probe, &pkg_tool).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&pkg_tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    {
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&pkg_tool)
            .unwrap();
        let manifest = tpkg::Manifest {
            slots: vec![tpkg::Slot::new(0, len, tpkg::TPKG_FORMAT_ZIP, MOUNT)],
            ..Default::default()
        };
        tpkg::write_to(&mut file, &manifest).unwrap();
    }

    for mode in ["execve", "posix_spawn"] {
        let pkg = run(
            f,
            "spawn-helper",
            &[mode, pkg_tool.to_str().unwrap(), "x"],
            None,
        );
        assert_eq!(
            pkg.rc, 0,
            "{mode}: stderr: {} stdout: {}",
            pkg.stderr, pkg.stdout
        );
        assert!(
            pkg.stdout.contains("TFS_MOUNTS=(unset)"),
            "{mode}: nested package inherited TEBAKO_TFS_MOUNTS: {}",
            pkg.stdout
        );
        assert!(
            pkg.stdout.contains("PRELOAD=(unset)"),
            "{mode}: nested package inherited the outer preload: {}",
            pkg.stdout
        );

        let plain = run(
            f,
            "spawn-helper",
            &[mode, probe.to_str().unwrap(), "x"],
            None,
        );
        assert_eq!(
            plain.rc, 0,
            "{mode}: stderr: {} stdout: {}",
            plain.stderr, plain.stdout
        );
        assert!(
            plain
                .stdout
                .contains(&format!("TFS_MOUNTS={}", f.zip.display())),
            "{mode}: an ordinary child lost the contract: {}",
            plain.stdout
        );
        assert!(
            !plain.stdout.contains("PRELOAD=(unset)"),
            "{mode}: an ordinary child lost the preload: {}",
            plain.stdout
        );
    }
}

/// The POSIX map tier (spec 20 §10.3): a VFS file whose image carries a
/// page-aligned extent maps the ARCHIVE FILE directly through the shim
/// — on macOS and linux — and the bytes equal the read path. An image
/// without aligned extents (or the plain read-and-fill fallback) answers
/// the identical bytes, so the tier is an optimization with a named
/// fallback: the probe never sees a broken mapping either way.
#[test]
fn posix_map_tier_serves_mmap_with_and_without_extents() {
    let Some(f) = fixtures() else { return };
    let tree = f.dir.join("maptree");
    std::fs::create_dir_all(tree.join("data")).unwrap();
    // A deterministic, incompressible 16 KiB payload: the file must be
    // slab-backed (past the 4 KiB inline threshold) so the map tier has
    // an extent to serve.
    let payload: Vec<u8> = (0..16_384u32)
        .map(|i| b'a' + ((i.wrapping_mul(2654435761) >> 13) % 26) as u8)
        .collect();
    std::fs::write(tree.join("data/blob.txt"), &payload).unwrap();

    let mut config = limnifs_write::WriteConfig::default_v0_1();
    config.dictionaries.enabled = false;
    let artifact = limnifs_write::write_directory_with_config(&tree, &config).unwrap();
    assert!(artifact.metadata_sidecar.is_none());
    let mut base = artifact.bytes;
    for slab in &artifact.slabs {
        base.extend_from_slice(&slab.bytes);
    }

    // (a) The aligned, indexed image: the map tier answers with the
    // archive file's pages.
    let aligned = tfs::backends_limnifs::attach_path_index(
        base.clone(),
        tfs::backends_limnifs::PathIndexOptions {
            align_extents: true,
        },
    )
    .expect("the path index attaches");
    let aligned_path = f.dir.join("map-aligned.tfs");
    std::fs::write(&aligned_path, aligned).unwrap();
    let aligned_mounts = format!("{}:{MOUNT}", aligned_path.display());
    let target = format!("{MOUNT}/data/blob.txt");
    let base_name = "map-aligned.tfs";
    let r = run_with_mounts(
        f,
        "map-tier-probe",
        &[&target, base_name],
        &aligned_mounts,
        None,
    );
    assert_eq!(
        r.rc, 0,
        "map-tier-probe failed (signal: {:?}), stderr: {} stdout: {}",
        r.signal, r.stderr, r.stdout
    );
    assert!(r.stdout.contains("map-len:16384"), "stdout: {}", r.stdout);
    assert!(
        r.stdout.contains(&format!("map-head:{}", "a")),
        "stdout: {}",
        r.stdout
    );
    assert!(
        r.stdout.contains(&format!(
            "map-window:{}",
            String::from_utf8_lossy(&payload[4096..4104])
        )),
        "stdout: {}",
        r.stdout
    );
    #[cfg(target_os = "linux")]
    assert!(
        r.stdout.contains("map-file:backed"),
        "linux: the mapping must be the archive file itself (the map tier, not the fallback); stdout: {}",
        r.stdout
    );

    // (b) The indexed image WITHOUT aligned extents (and a third image
    // with no index at all): the read-and-fill fallback answers the
    // same bytes.
    for (tag, image) in [
        (
            "map-plain.tfs",
            tfs::backends_limnifs::attach_path_index(
                base.clone(),
                tfs::backends_limnifs::PathIndexOptions::default(),
            )
            .expect("the path index attaches"),
        ),
        ("map-walk.tfs", base),
    ] {
        let path = f.dir.join(tag);
        std::fs::write(&path, image).unwrap();
        let mounts = format!("{}:{MOUNT}", path.display());
        let r = run_with_mounts(f, "map-tier-probe", &[&target, tag], &mounts, None);
        assert_eq!(
            r.rc, 0,
            "{tag}: map-tier-probe failed (signal: {:?}), stderr: {} stdout: {}",
            r.signal, r.stderr, r.stdout
        );
        assert!(
            r.stdout.contains("map-len:16384"),
            "{tag} stdout: {}",
            r.stdout
        );
        #[cfg(target_os = "linux")]
        assert!(
            r.stdout.contains("map-file:anonymous"),
            "{tag}: no aligned extent exists, so the shim must keep the read-and-fill mapping; stdout: {}",
            r.stdout
        );
    }
}
