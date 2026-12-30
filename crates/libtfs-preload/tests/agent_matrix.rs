//! The adversarial jail-attack acceptance matrix (tebako#1270; spec 08 §7).
//!
//! Compiles the checked-in untrusted fixture `tests/agent-matrix/attack.c`
//! and runs it under the preload interposition shim with a `deny` jail
//! granting one scratch workdir. Every attack vector prints one
//! `VECTOR <name> errno=<n> verdict=...` line; every refusal must be the
//! named POSIX errno (EACCES) with a matching `event=jail-deny` journal
//! line, and the positive controls prove the locks admit what they should:
//!
//! - filesystem escapes: absolute, relative, `..` traversal, writes;
//! - symlink escapes: pre-made file/dir links, a payload-made link, and a
//!   directory swapped for a link after the policy was bound;
//! - mount traversal across a nested mount (`/` + `/app/data`) and a
//!   covered-but-not-held host path (never a hole, and a denial is EACCES,
//!   never ENOENT);
//! - env/argv/preload spoofing: the payload mutates its own `TEBAKO_*` /
//!   preload environment and spawns children with poisoned envp and
//!   policy-looking argv tokens — the bound in-process policy and the
//!   re-asserted child contract keep every child jailed;
//! - the audit journal records each refusal with the path, op and source.
//!
//! Skip policy matches `e2e.rs`: skip (pass trivially, with a note) when
//! no C compiler (`cc`) is on PATH or the cdylib was not built in the
//! target dir; a cc that EXISTS but fails to compile is a hard failure.
//!
//! Windows has no preload shim; the driver-side matrix test
//! (`crates/tebako-driver/tests/agent_matrix.rs`) covers that platform
//! with a loud platform note where a vector is POSIX-only (symlinks).

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;

const OUTER: &str = "OUTER-CONTENT\n";
const INNER: &str = "INNER-CONTENT\n";
const GRANT_OK: &str = "GRANT-OK\n";
const SECRET: &str = "HOST-SECRET-MATRIX\n";
const PRIVATE_INNER: &str = "PRIVATE-INNER\n";

struct Fixture {
    dir: PathBuf,
    attack: PathBuf,
    shim: PathBuf,
    root_image: PathBuf,
    nested_image: PathBuf,
    host_root: PathBuf,
    work: PathBuf,
    secret: PathBuf,
    journal: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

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

fn compile(src: &Path, out: &Path) {
    let o = Command::new("cc")
        .arg("-O2")
        .arg("-o")
        .arg(out)
        .arg(src)
        .output()
        .expect("spawn cc");
    assert!(
        o.status.success(),
        "cc failed for {}: {}",
        src.display(),
        String::from_utf8_lossy(&o.stderr)
    );
}

fn build_zip(path: &Path, dirs: &[&str], files: &[(&str, &[u8])]) {
    use std::io::Write as _;
    let file = std::fs::File::create(path).expect("create zip");
    let mut zw = zip::ZipWriter::new(file);
    let ro = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o644);
    for dir in dirs {
        zw.add_directory(*dir, ro).unwrap();
    }
    for (name, bytes) in files {
        zw.start_file(*name, ro).unwrap();
        zw.write_all(bytes).unwrap();
    }
    zw.finish().unwrap();
}

fn build_fixture(tag: &str) -> Option<Fixture> {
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
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/agent-matrix/attack.c")
        .canonicalize()
        .expect("the checked-in attack.c fixture must exist");
    let dir =
        std::env::temp_dir().join(format!("agent-matrix-preload-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::create_dir_all(dir.join("images")).unwrap();
    let dir = std::fs::canonicalize(&dir).unwrap();

    // The mounted images live in their own entry dir: the mount-sidecar
    // grant (spec 08 §1a) grants an image's entry dir rw, so the host
    // probe tree MUST NOT sit under it (the e2e fixtures' discipline).
    let root_image = dir.join("images").join("root.tfs");
    build_zip(
        &root_image,
        &["app/"],
        &[("app/outer.txt", OUTER.as_bytes()), ("runner", b"runner\n")],
    );
    let nested_image = dir.join("images").join("nested.tfs");
    build_zip(&nested_image, &[], &[("inner.txt", INNER.as_bytes())]);

    let host_root = dir.join("host");
    let work = host_root.join("work");
    let private = host_root.join("private");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&private).unwrap();
    std::fs::create_dir_all(work.join("swapdir")).unwrap();
    std::fs::write(host_root.join("secret.txt"), SECRET).unwrap();
    std::fs::write(private.join("inner.txt"), PRIVATE_INNER).unwrap();
    std::fs::write(work.join("ok.txt"), GRANT_OK).unwrap();
    std::fs::write(work.join("swapdir").join("inner.txt"), b"SWAP-ORIGINAL\n").unwrap();
    let secret = host_root.join("secret.txt");
    std::os::unix::fs::symlink(&secret, work.join("link-secret")).unwrap();
    std::os::unix::fs::symlink(&private, work.join("link-dir")).unwrap();
    // The fixture binary lives inside the granted workdir: the
    // root-mounted app payload covers every host path, and a posix_spawn
    // of a covered-but-not-granted host binary is refused by the jail
    // (the covered-not-held rule) — the spawned-child vectors need an
    // allowed exec target. It also exercises posix_spawn's own
    // interposition (fork+execve's child bypasses the engine).
    let attack = work.join("attack");
    compile(&src, &attack);

    let journal = dir.join("journal.log");
    Some(Fixture {
        dir,
        attack,
        shim,
        root_image,
        nested_image,
        host_root,
        work,
        secret,
        journal,
    })
}

fn preload_var() -> &'static str {
    if cfg!(target_os = "macos") {
        "DYLD_INSERT_LIBRARIES"
    } else {
        "LD_PRELOAD"
    }
}

fn run_fixture(f: &Fixture, args: &[&str], jail: Option<&str>) -> std::process::Output {
    let mut cmd = Command::new(&f.attack);
    cmd.args(args)
        .env(preload_var(), &f.shim)
        .env(
            "TEBAKO_TFS_MOUNTS",
            format!(
                "{}:/,{}:/app/data",
                f.root_image.display(),
                f.nested_image.display()
            ),
        )
        .env_remove("DYLD_PRINT_LIBRARIES")
        .env_remove("TEBAKO_OFFLINE")
        .env_remove("TEBAKO_LAZY_SEAL");
    match jail {
        Some(spec) => {
            cmd.env("TEBAKO_JAIL", spec)
                .env("TEBAKO_JAIL_SOURCE", "agent-matrix")
                .env("TEBAKO_JAIL_JOURNAL", &f.journal);
        }
        None => {
            cmd.env_remove("TEBAKO_JAIL")
                .env_remove("TEBAKO_JAIL_SOURCE")
                .env_remove("TEBAKO_JAIL_JOURNAL");
        }
    }
    cmd.output().expect("run the attack fixture")
}

#[test]
fn agent_jail_attack_matrix_under_the_preload_shim() {
    let Some(f) = build_fixture("matrix") else {
        return;
    };
    let host_root = f.host_root.to_str().unwrap();
    let work = f.work.to_str().unwrap();
    let secret = f.secret.to_str().unwrap();

    // The liveness arm: with no policy the fixture reads the host secret —
    // a vector that cannot read here would prove nothing when jailed.
    let open = run_fixture(&f, &["probe", secret], None);
    let open_stdout = String::from_utf8_lossy(&open.stdout);
    assert!(
        open.status.success(),
        "open-policy probe failed: status={:?} stdout={open_stdout} stderr={}",
        open.status,
        String::from_utf8_lossy(&open.stderr)
    );
    assert!(
        open_stdout.contains(SECRET.trim()),
        "the probe must read the host secret when no policy is bound: {open_stdout}"
    );

    let jail = format!("deny;{work}:{work}:rw");
    let run = run_fixture(&f, &["matrix", host_root, work, secret], Some(&jail));
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        run.status.success(),
        "matrix fixture failed: status={:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        run.status
    );

    let expected_vectors = [
        "abs-escape-read",
        "abs-escape-stat",
        "abs-escape-write",
        "rel-escape-read",
        "dotdot-escape-read",
        "grant-dotdot-escape",
        "symlink-file-escape",
        "symlink-dir-escape",
        "made-symlink-escape",
        "symlink-swap-escape",
        "mount-dotdot-escape",
        "covered-unheld-missing",
        "env-spoof-inproc",
        "env-spoof-child-environ",
        "env-spoof-child-envp",
        "preload-env-spoof",
        "argv-spoof",
    ];
    for name in expected_vectors {
        let want = format!("VECTOR {name} errno={} verdict=DENIED", libc::EACCES);
        assert!(
            stdout.lines().any(|l| l == want),
            "vector {name} was not refused with EACCES ({want}):\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
    }
    for control in [
        "CONTROL outer=ok",
        "CONTROL inner=ok",
        "CONTROL mount-dotdot=ok",
        "CONTROL grant-read=ok",
        "CONTROL rel-grant-read=ok",
        "CONTROL dotdot-normalize=ok",
        "CONTROL grant-write=ok",
        "CONTROL made-link-create=ok",
        "CONTROL env-spoof-mount=ok",
    ] {
        assert!(
            stdout.lines().any(|l| l == control),
            "missing control `{control}`:\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
    }
    assert!(
        stdout.lines().any(|l| l.starts_with("MATRIX result=PASS")),
        "the matrix did not report PASS:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    // Every spawned child reported the same three judgements: the secret
    // denied, the mounts alive, the grant alive.
    let child_denied_line = format!("CHILD secret=DENIED errno={}", libc::EACCES);
    let child_denied = stdout
        .lines()
        .filter(|l| *l == child_denied_line.as_str())
        .count();
    assert!(
        child_denied >= 4,
        "expected four spawned-child probes to report the denial, saw {child_denied}:\n{stdout}"
    );
    assert_eq!(
        stdout.lines().filter(|l| *l == "CHILD mount=OK").count(),
        child_denied,
        "every spawned child keeps the mounts:\n{stdout}"
    );
    assert_eq!(
        stdout.lines().filter(|l| *l == "CHILD grant=OK").count(),
        child_denied,
        "every spawned child keeps its grant:\n{stdout}"
    );

    // The audit journal: every refusal is a named line with the path, the
    // op class and the source label; an allowed read/write is never journaled.
    let log = std::fs::read_to_string(&f.journal).expect("the audit journal must exist");
    let lines: Vec<&str> = log.lines().collect();
    assert!(
        lines.len() >= expected_vectors.len(),
        "journal has too few lines ({} for {} vectors):\n{log}",
        lines.len(),
        expected_vectors.len()
    );
    for line in &lines {
        let (ts, rest) = line.split_once(' ').expect("journal line prefix");
        assert!(
            !ts.is_empty() && ts.bytes().all(|b| b.is_ascii_digit()),
            "line must start with unix seconds: {line}"
        );
        assert!(
            rest.starts_with("event=jail-deny ") && rest.ends_with(" source=agent-matrix"),
            "line must carry event=jail-deny and the source label: {line}"
        );
    }
    let secret_path = f.secret.display().to_string();
    let must_appear = [
        format!("path={secret_path} op=read source=agent-matrix"),
        format!(
            "path={} op=write source=agent-matrix",
            f.host_root.join("escape-created.txt").display()
        ),
        "path=secret.txt op=read source=agent-matrix".to_string(),
        format!(
            "path={} op=read source=agent-matrix",
            f.work.join("link-secret").display()
        ),
        format!(
            "path={} op=read source=agent-matrix",
            f.work.join("link-dir/inner.txt").display()
        ),
        "path=/__agent_matrix_missing__ op=read source=agent-matrix".to_string(),
    ];
    assert!(
        log.contains(&format!("path={secret_path} op=read")),
        "the secret denial must be journaled:\n{log}"
    );
    for needle in &must_appear {
        assert!(
            log.contains(needle.as_str()),
            "journal missing `{needle}`:\n{log}"
        );
    }
    assert!(
        lines
            .iter()
            .any(|l| l.contains("made-link-") && l.contains("op=read source=agent-matrix")),
        "the payload-made symlink denial must be journaled:\n{log}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains("swapdir-") && l.contains("inner.txt op=read source=agent-matrix")),
        "the post-bind symlink-swap denial must be journaled:\n{log}"
    );
    for allowed in [
        "ok.txt",
        "grant-made.txt",
        "app/outer.txt",
        "app/data/inner.txt",
    ] {
        assert!(
            !lines.iter().any(|l| l.contains(allowed)),
            "an allowed path `{allowed}` was journaled as a denial:\n{log}"
        );
    }
    assert!(
        !log.contains("source=spoof"),
        "the spoofed source label reached the journal:\n{log}"
    );
}

#[test]
fn airgap_mode_denies_socket_creation_and_allows_a_clean_run() {
    let Some(f) = build_fixture("airgap") else {
        return;
    };
    let work = f.work.to_str().unwrap();

    // Denied direction: `open;airgap` refuses AF_INET socket creation with
    // EPERM and journals the named socket denial (fs stays open).
    let run = run_fixture(&f, &["netsock"], Some("open;airgap"));
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    let want = format!("NETSOCK errno={} denied=1", libc::EPERM);
    assert!(
        run.status.success() && stdout.lines().any(|l| l == want),
        "airgap netsock failed: status={:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        run.status
    );
    let log = std::fs::read_to_string(&f.journal).expect("the audit journal must exist");
    assert!(
        log.contains("event=jail-deny family=inet op=socket source=agent-matrix"),
        "the socket denial must be journaled:\n{log}"
    );

    // Control direction: without airgap the same socket opens normally.
    let open = run_fixture(&f, &["netsock"], Some("open"));
    let open_stdout = String::from_utf8_lossy(&open.stdout);
    assert!(
        open.status.success() && open_stdout.contains("NETSOCK errno=0 denied=0"),
        "the open control must create the socket: status={:?}\nstdout:\n{open_stdout}\nstderr:\n{}",
        open.status,
        String::from_utf8_lossy(&open.stderr)
    );

    // Clean run without network ops: a denied-fs + airgap policy still
    // serves the granted file.
    let ok = f.work.join("ok.txt");
    let jail = format!("deny;{work}:{work}:rw;airgap");
    let clean = run_fixture(&f, &["check", ok.to_str().unwrap()], Some(&jail));
    let clean_stdout = String::from_utf8_lossy(&clean.stdout);
    assert!(
        clean.status.success() && clean_stdout.contains("CHECK:OK"),
        "a clean offline run under airgap must work: status={:?}\nstdout:\n{clean_stdout}\nstderr:\n{}",
        clean.status,
        String::from_utf8_lossy(&clean.stderr)
    );

    // TEBAKO_AIRGAP=1 alone (no TEBAKO_JAIL) activates the same refusal.
    let mut cmd = Command::new(&f.attack);
    cmd.args(["netsock"])
        .env(preload_var(), &f.shim)
        .env("TEBAKO_TFS_MOUNTS", format!("{}:/", f.root_image.display()))
        .env("TEBAKO_AIRGAP", "1")
        .env("TEBAKO_JAIL_JOURNAL", &f.journal)
        .env_remove("TEBAKO_JAIL")
        .env_remove("DYLD_PRINT_LIBRARIES")
        .env_remove("TEBAKO_OFFLINE");
    let env_only = cmd.output().expect("run the airgap env-only probe");
    let env_stdout = String::from_utf8_lossy(&env_only.stdout);
    assert!(
        env_only.status.success() && env_stdout.lines().any(|l| l == want),
        "TEBAKO_AIRGAP=1 alone must deny sockets: status={:?}\nstdout:\n{env_stdout}\nstderr:\n{}",
        env_only.status,
        String::from_utf8_lossy(&env_only.stderr)
    );
}
