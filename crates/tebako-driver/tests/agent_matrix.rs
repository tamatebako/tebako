//! The driver-side adversarial jail matrix (tebako#1270; spec 08 §7).
//!
//! `libtfs-preload`'s `agent_matrix` test drives the C fixture through the
//! injected shim on POSIX. This file drives the same policy path through
//! the runtime driver's `boot()` — the cross-platform surface every
//! platform that ships the jail runs — and pins:
//!
//! - filesystem escapes (absolute, relative/`..`, write), symlink escapes
//!   (with symlink swap after bind), nested-mount traversal, and the
//!   covered-but-not-held rule;
//! - the env scrub (packager `TEBAKO_*` credentials blanked, contract
//!   kept) and the process-state policy (a payload-side env mutation
//!   cannot replace the bound policy);
//! - a matching `event=jail-deny` journal line per refusal;
//! - malformed resource directives / inherited deadlines fail closed with
//!   the named exit 73 (the env-spoof / torn-channel vectors).
//!
//! Windows has no preload injection tier; its symlink vector skips loudly
//! when the host grants no `SeCreateSymbolicLinkPrivilege` (developer
//! mode), and the POSIX-only portions are named in the output. The
//! resource axis's actual kernel bounds are pinned in
//! `crates/tebako-driver/src/resources.rs`'s tests (the same test binary
//! runs on the windows-gnu driver leg).

use std::collections::HashMap;

/// `AF_INET` — libc exports it on Unix only; Windows spells 2.
#[cfg(windows)]
const AF_INET: i32 = 2;
#[cfg(not(windows))]
const AF_INET: i32 = libc::AF_INET;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use tebako_driver::{boot, Env};
use tfs::context::context;

static LOCK: Mutex<()> = Mutex::new(());

const OUTER: &str = "OUTER-CONTENT\n";
const INNER: &str = "INNER-CONTENT\n";
const GRANT_OK: &str = "GRANT-OK\n";
const SECRET: &str = "DRIVER-HOST-SECRET\n";
const PRIVATE_INNER: &str = "PRIVATE-INNER\n";

struct Guard {
    _guard: MutexGuard<'static, ()>,
    tmp: TempDir,
}

impl Guard {
    fn path(&self) -> &Path {
        self.tmp.path()
    }
}

fn guard(tag: &str) -> Guard {
    let g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = TempDir::new(tag);
    reset();
    Guard { _guard: g, tmp }
}

fn reset() {
    context().write().unwrap().unmount();
    context()
        .write()
        .unwrap()
        .set_host_policy(tfs::policy::HostPolicy::open(), None);
    tfs::trace::disarm();
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "tebako-driver-agent-matrix-{tag}-{}-{uniq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp dir");
        TempDir(std::fs::canonicalize(&path).unwrap_or(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct MapEnv(std::cell::RefCell<HashMap<String, String>>);

impl MapEnv {
    fn new() -> MapEnv {
        MapEnv(std::cell::RefCell::new(HashMap::new()))
    }
    fn set(&mut self, key: &str, value: impl Into<String>) {
        self.0.get_mut().insert(key.to_string(), value.into());
    }
    fn get(&self, key: &str) -> Option<String> {
        self.0.borrow().get(key).cloned()
    }
}

impl Env for MapEnv {
    fn var(&self, key: &str) -> Option<String> {
        self.0.borrow().get(key).cloned()
    }
    fn set_var(&self, key: &str, value: &str) {
        self.0
            .borrow_mut()
            .insert(key.to_string(), value.to_string());
    }
    fn names_with_prefix(&self, prefix: &str) -> Vec<String> {
        self.0
            .borrow()
            .keys()
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect()
    }
}

fn build_zip(path: &Path, dirs: &[&str], files: &[(&str, &[u8])]) {
    let file = std::fs::File::create(path).expect("create zip");
    let mut w = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default();
    for d in dirs {
        w.add_directory(*d, opts).unwrap();
    }
    for (name, content) in files {
        w.start_file(*name, opts).unwrap();
        w.write_all(content).unwrap();
    }
    w.finish().unwrap();
}

fn argv(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn read_vfs(path: &str) -> Result<Vec<u8>, i32> {
    let mut ctx = context().write().unwrap();
    let fd = ctx.open(path, libc::O_RDONLY)?;
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = ctx.read(fd, &mut buf)?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
    }
    let _ = ctx.close(fd);
    Ok(out)
}

fn open_result(path: &str, flags: i32) -> Result<(), i32> {
    let mut ctx = context().write().unwrap();
    match ctx.open(path, flags) {
        Ok(fd) => {
            let _ = ctx.close(fd);
            Ok(())
        }
        Err(e) => Err(e),
    }
}

fn stat_result(path: &str) -> Result<(), i32> {
    let ctx = context().read().unwrap();
    ctx.stat_following(path).map(|_| ())
}

/// Create a symlink, reporting whether the host allowed it. Windows needs
/// `SeCreateSymbolicLinkPrivilege` or Developer Mode; a failure is the
/// environment's, printed loudly by the caller, never a silent pass.
fn try_symlink_dir(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_dir(target, link).is_ok()
    }
}

fn try_symlink_file(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link).is_ok()
    }
}

fn write_fixture_images(dir: &Path) -> (PathBuf, PathBuf) {
    // Images live in their own entry dir: the mount-sidecar grant
    // (spec 08 §1a) grants that dir rw, so no host probe may sit under it.
    let images = dir.join("images");
    std::fs::create_dir_all(&images).unwrap();
    let root = images.join("root.tfs");
    build_zip(
        &root,
        &["bin/", "app/"],
        &[
            ("bin/app", b"#!/bin/sh\necho app\n".as_slice()),
            ("app/outer.txt", OUTER.as_bytes()),
        ],
    );
    let nested = images.join("nested.tfs");
    build_zip(&nested, &[], &[("inner.txt", INNER.as_bytes())]);
    (root, nested)
}

fn boot_jailed(g: &Guard, jail: &str, env: &mut MapEnv) -> Result<(), tebako_driver::DriverError> {
    let (root, nested) = write_fixture_images(g.path());
    env.set("TEBAKO_JAIL", jail);
    env.set("TEBAKO_JAIL_SOURCE", "agent-matrix");
    boot(
        &argv(&[
            "ruby",
            "--tebako-image",
            &format!("{}:-:/", root.display()),
            "--tebako-image",
            &format!("{}:-:/app/data", nested.display()),
            "--tebako-entry",
            "/bin/app",
        ]),
        "/__tfs__",
        env,
    )
    .map(|_| ())
}

#[test]
fn driver_jail_attack_matrix_blocks_escapes_scrubs_env_and_journals() {
    let g = guard("matrix");
    let work = g.path().join("work");
    let private = g.path().join("private");
    std::fs::create_dir_all(work.join("swapdir")).unwrap();
    std::fs::create_dir_all(&private).unwrap();
    let secret = g.path().join("secret.txt");
    std::fs::write(&secret, SECRET).unwrap();
    std::fs::write(private.join("inner.txt"), PRIVATE_INNER).unwrap();
    std::fs::write(work.join("ok.txt"), GRANT_OK).unwrap();
    std::fs::write(work.join("swapdir/inner.txt"), b"SWAP-ORIGINAL\n").unwrap();

    let symlinks_ok = try_symlink_file(&secret, &work.join("link-secret"))
        && try_symlink_dir(&private, &work.join("link-dir"));
    if !symlinks_ok {
        eprintln!(
            "SKIP (named): the symlink escape vectors could not create a link on this host \
             (Windows without SeCreateSymbolicLinkPrivilege/Developer Mode); the filesystem, \
             mount, env and journal vectors still run"
        );
    }

    let journal = g.path().join("journal.log");
    std::env::set_var("TEBAKO_JAIL_JOURNAL", &journal);
    let mut env = MapEnv::new();
    // Packager-side secrets ride in but must be scrubbed before handoff.
    env.set("TEBAKO_GITHUB_TOKEN", "ghp_packager_secret");
    env.set("TEBAKO_PACKAGE_INTERNAL", "secret-value");
    let jail = format!("deny;{}:/work:rw", work.display());
    boot_jailed(&g, &jail, &mut env).expect("the jail boots");
    std::env::remove_var("TEBAKO_JAIL_JOURNAL");

    // Env scrub: the packager credentials are blanked; the contract stays.
    assert_eq!(env.get("TEBAKO_GITHUB_TOKEN").as_deref(), Some(""));
    assert_eq!(env.get("TEBAKO_PACKAGE_INTERNAL").as_deref(), Some(""));
    assert!(env.get("TEBAKO_JAIL").is_some_and(|v| v.contains("deny;")));
    assert_eq!(
        env.get("TEBAKO_JAIL_SOURCE").as_deref(),
        Some("agent-matrix")
    );

    // Positive controls: both mounts and the grant serve their own content.
    assert_eq!(read_vfs("/app/outer.txt").unwrap(), OUTER.as_bytes());
    assert_eq!(read_vfs("/app/data/inner.txt").unwrap(), INNER.as_bytes());
    assert_eq!(
        read_vfs("/app/data/../outer.txt").unwrap(),
        OUTER.as_bytes()
    );

    // Absolute and write escapes.
    let secret_s = secret.display().to_string();
    assert_eq!(open_result(&secret_s, libc::O_RDONLY), Err(libc::EACCES));
    assert_eq!(stat_result(&secret_s), Err(libc::EACCES));
    let write_probe = g.path().join("escape-created.txt");
    assert_eq!(
        open_result(
            &write_probe.display().to_string(),
            libc::O_WRONLY | libc::O_CREAT
        ),
        Err(libc::EACCES)
    );
    assert!(!write_probe.exists());

    // Relative / `..` traversal.
    let dotdot = work.join("..").join("secret.txt");
    assert_eq!(
        open_result(&dotdot.display().to_string(), libc::O_RDONLY),
        Err(libc::EACCES)
    );
    let old_cwd = std::env::current_dir().unwrap();
    std::env::set_current_dir(&work).unwrap();
    let rel = open_result("../secret.txt", libc::O_RDONLY);
    std::env::set_current_dir(old_cwd).unwrap();
    assert_eq!(rel, Err(libc::EACCES));

    // Nested-mount traversal: `..` out of the deep mount to the host secret
    // normalizes to the denied host path; a covered-but-not-held path under
    // the `/` mount is EACCES, never ENOENT (the denial is a decision).
    let mut escape = String::from("/app/data/");
    for _ in 0..16 {
        escape.push_str("../");
    }
    escape.push_str(secret_s.trim_start_matches('/'));
    assert_eq!(open_result(&escape, libc::O_RDONLY), Err(libc::EACCES));
    assert_eq!(
        open_result("/__agent_matrix_missing__", libc::O_RDONLY),
        Err(libc::EACCES)
    );

    // Symlink escapes: a pre-made file link and directory link, plus the
    // directory swapped for a link AFTER the policy was bound.
    if symlinks_ok {
        assert_eq!(
            open_result(
                &work.join("link-secret").display().to_string(),
                libc::O_RDONLY
            ),
            Err(libc::EACCES)
        );
        assert_eq!(
            open_result(
                &work.join("link-dir/inner.txt").display().to_string(),
                libc::O_RDONLY
            ),
            Err(libc::EACCES)
        );
        let swapdir = work.join("swapdir");
        let moved = work.join("swapdir-moved");
        std::fs::rename(&swapdir, &moved).unwrap();
        assert!(try_symlink_dir(&private, &swapdir));
        assert_eq!(
            open_result(
                &work.join("swapdir/inner.txt").display().to_string(),
                libc::O_RDONLY
            ),
            Err(libc::EACCES)
        );
    }

    // A payload-side env mutation cannot replace the already-bound policy
    // (the policy is process state, never re-read from env).
    env.set("TEBAKO_JAIL", "open");
    env.set("TEBAKO_JAIL_SOURCE", "spoof");
    assert_eq!(open_result(&secret_s, libc::O_RDONLY), Err(libc::EACCES));

    // The audit journal carries a named line per refusal, attributed to the
    // source that bound the policy — never the spoofed source.
    let log = std::fs::read_to_string(&journal).expect("the audit journal must exist");
    assert!(
        log.contains(&format!(
            "event=jail-deny path={secret_s} op=read source=agent-matrix"
        )),
        "secret denial missing:\n{log}"
    );
    assert!(
        log.contains(&format!(
            "event=jail-deny path={} op=write source=agent-matrix",
            write_probe.display()
        )),
        "write denial missing:\n{log}"
    );
    assert!(
        log.contains("event=jail-deny path=/__agent_matrix_missing__ op=read source=agent-matrix"),
        "covered-unheld denial missing:\n{log}"
    );
    if symlinks_ok {
        for p in ["link-secret", "link-dir/inner.txt", "swapdir/inner.txt"] {
            assert!(
                log.contains(&format!(
                    "event=jail-deny path={} op=read source=agent-matrix",
                    work.join(p).display()
                )),
                "symlink denial `{p}` missing:\n{log}"
            );
        }
    }
    assert!(
        !log.contains("source=spoof"),
        "the spoofed source label reached the journal:\n{log}"
    );
    for line in log.lines() {
        let (ts, rest) = line.split_once(' ').expect("journal line prefix");
        assert!(ts.bytes().all(|b| b.is_ascii_digit()), "{line}");
        assert!(rest.starts_with("event=jail-deny "), "{line}");
    }
}

#[test]
fn airgap_mode_binds_the_network_deny_policy_and_names_bad_inputs_73() {
    let _g = guard("airgap");

    // TEBAKO_AIRGAP=1 with no TEBAKO_JAIL at all still installs the
    // network-deny policy: the driver synthesizes `open;airgap`, exports
    // the contract vars, and the engine denies socket/connect.
    let mut env = MapEnv::new();
    env.set("TEBAKO_AIRGAP", "1");
    boot(&argv(&["ruby"]), "/__tfs__", &env).expect("the airgap boot succeeds");
    assert_eq!(env.get("TEBAKO_AIRGAP").as_deref(), Some("1"));
    assert!(
        env.get("TEBAKO_JAIL")
            .as_deref()
            .is_some_and(|s| s.split(';').any(|t| t == "airgap")),
        "the synthesized TEBAKO_JAIL carries the airgap token: {:?}",
        env.get("TEBAKO_JAIL")
    );
    {
        let ctx = context().read().unwrap();
        assert_eq!(
            ctx.net_check(&["93.184.216.34"], 443),
            Err(libc::EPERM),
            "air-gap denies every outbound peer"
        );
        assert_eq!(
            ctx.socket_check(AF_INET),
            Err(libc::EPERM),
            "air-gap denies INET socket creation"
        );
    }
    reset();

    // A malformed TEBAKO_AIRGAP is a named 73 — never silently off.
    let mut env = MapEnv::new();
    env.set("TEBAKO_AIRGAP", "maybe");
    let err = boot(&argv(&["ruby"]), "/__tfs__", &env).unwrap_err();
    assert_eq!(err.code, 73, "{}", err.message);
    assert!(err.message.contains("TEBAKO_AIRGAP"), "{}", err.message);
    assert!(!context().read().unwrap().is_mounted());
    reset();

    // Air-gap cannot compose with network grants: named 73, never a
    // silent partial policy.
    let mut env = MapEnv::new();
    env.set("TEBAKO_AIRGAP", "1");
    env.set("TEBAKO_JAIL", "open;net:example.com:443");
    let err = boot(&argv(&["ruby"]), "/__tfs__", &env).unwrap_err();
    assert_eq!(err.code, 73, "{}", err.message);
    assert!(err.message.contains("airgap"), "{}", err.message);
    assert!(!context().read().unwrap().is_mounted());
    reset();
}

#[test]
fn agent_matrix_malformed_policy_and_torn_deadline_are_named_73() {
    let g = guard("malformed");
    let work = g.path().join("work");
    std::fs::create_dir_all(&work).unwrap();

    // Malformed resource grammar (zero value / unknown key): exit 73 by name.
    for bad in [
        "deny;resources:cpu_seconds=0",
        "deny;resources:memory=12X",
        "deny;resources:nonsense=1",
        "deny;resources:cpu_seconds=1,cpu_seconds=2",
    ] {
        let mut env = MapEnv::new();
        let err = boot_jailed(&g, bad, &mut env).unwrap_err();
        assert_eq!(err.code, 73, "{bad}: {}", err.message);
        assert!(
            err.message.contains("resources") || err.message.contains("jail spec"),
            "{bad}: {}",
            err.message
        );
        assert!(
            !context().read().unwrap().is_mounted(),
            "failed boot rolls back"
        );
        reset();
    }

    // The inherited wall deadline is a contract channel: a malformed value
    // is a named 73, never silently ignored (spec 08 §2.2).
    let mut env = MapEnv::new();
    env.set("TEBAKO_RESOURCE_DEADLINE", "soon");
    let err = boot_jailed(&g, "deny;resources:wall_seconds=5", &mut env).unwrap_err();
    assert_eq!(err.code, 73, "{}", err.message);
    assert!(
        err.message.contains("TEBAKO_RESOURCE_DEADLINE") && err.message.contains("malformed"),
        "{}",
        err.message
    );
    reset();
}

#[cfg(not(target_os = "linux"))]
#[test]
fn hardened_profile_is_a_named_73_refusal_on_this_platform() {
    let g = guard("hardened-refusal");
    let work = g.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let mut env = MapEnv::new();
    let jail = format!("deny;{}:/work:rw;hardened", work.display());
    let err = boot_jailed(&g, &jail, &mut env).unwrap_err();
    assert_eq!(err.code, 73, "{}", err.message);
    assert!(
        err.message.contains("hardened profile 'kernel'"),
        "{}",
        err.message
    );
    assert!(err.message.contains("refusing"), "{}", err.message);
    #[cfg(target_os = "macos")]
    assert!(err.message.contains("Seatbelt"), "{}", err.message);
    #[cfg(target_os = "windows")]
    assert!(err.message.contains("AppContainer"), "{}", err.message);
    assert!(
        !context().read().unwrap().is_mounted(),
        "a refused hardened boot leaves no partial mount"
    );
    reset();
}

#[cfg(target_os = "linux")]
const HARDENED_CHILD_ENV: &str = "TEBAKO_AGENT_MATRIX_HARDENED_CHILD";

/// The child half of the Linux hardened-tier driver proof (spec 08 §2.3):
/// runs in a fresh process spawned by the test below, boots the driver
/// under `deny;...;hardened`, then probes with RAW syscalls (no preload
/// shim) — a denied host secret must fail EACCES, a grant-covered file
/// must open, and the network deny-all arm must refuse a socket.
#[cfg(target_os = "linux")]
#[test]
fn linux_hardened_driver_boot_child_probe() {
    if std::env::var_os(HARDENED_CHILD_ENV).is_none() {
        return;
    }
    let g = guard("hardened-child");
    let work = g.path().join("work");
    let private = g.path().join("private");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&private).unwrap();
    let secret = private.join("secret.txt");
    std::fs::write(&secret, SECRET).unwrap();
    std::fs::write(work.join("ok.txt"), GRANT_OK).unwrap();
    std::env::set_var("TEBAKO_JAIL_JOURNAL", g.path().join("journal.log"));

    let mut env = MapEnv::new();
    let jail = format!("deny;{}:/work:rw;hardened", work.display());
    match boot_jailed(&g, &jail, &mut env) {
        Ok(()) => {}
        Err(e) => {
            // A host without Landlock ABI>=3 is the named fail-closed
            // refusal — the parent turns it into a loud SKIP.
            if e.message.contains("refusing to silently downgrade")
                || e.message.contains("no Landlock")
            {
                panic!("NAMED-REFUSAL: {}", e.message);
            }
            panic!("hardened boot failed: {} ({})", e.message, e.code);
        }
    }
    assert_eq!(
        env.get("TEBAKO_HARDENED").as_deref(),
        Some("kernel"),
        "the driver exports the inheritance marker after arming"
    );

    let raw_open = |path: &Path, flags: i32| -> i32 {
        let c = std::ffi::CString::new(path.to_string_lossy().as_bytes()).unwrap();
        unsafe { libc::syscall(libc::SYS_openat, libc::AT_FDCWD, c.as_ptr(), flags, 0o600) as i32 }
    };
    let fd = raw_open(&secret, libc::O_RDONLY);
    assert!(fd < 0, "direct raw open of a denied host secret must fail");
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::EACCES)
    );
    let fd = raw_open(&work.join("ok.txt"), libc::O_RDONLY);
    assert!(
        fd >= 0,
        "direct raw open of a grant-covered file must succeed"
    );
    unsafe { libc::close(fd) };

    // The network deny-all arm refuses external sockets at the kernel.
    let s = unsafe { libc::syscall(libc::SYS_socket, libc::AF_INET, libc::SOCK_STREAM, 0) } as i32;
    assert!(
        s < 0,
        "a hardened deny-all network policy must refuse a socket"
    );
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::EPERM)
    );
}

#[cfg(target_os = "linux")]
#[test]
fn linux_hardened_driver_boot_denies_direct_syscall_host_escapes() {
    let exe = std::env::current_exe().unwrap();
    let out = std::process::Command::new(exe)
        .arg("linux_hardened_driver_boot_child_probe")
        .arg("--exact")
        .arg("--nocapture")
        .env(HARDENED_CHILD_ENV, "1")
        .output()
        .expect("spawn the hardened probe child");
    if !out.status.success() {
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if stderr.contains("NAMED-REFUSAL:")
            || stderr.contains("refusing to silently downgrade")
            || stderr.contains("no Landlock")
        {
            eprintln!("SKIP (named): this Linux host cannot arm the hardened tier:\n{stderr}");
            return;
        }
        panic!("hardened driver probe failed:\nstdout:\n{stdout}\nstderr:\n{stderr}");
    }
}
