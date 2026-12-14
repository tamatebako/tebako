//! The spec-29 wrapper pattern against the process-global TFS context:
//! the shared spec-17 boot + the wrapper boot-tail (interpreter
//! declaration, visibility decision, materialization, argv composition,
//! `--tebako-extract`) — and the golden parity of the linked vs wrapper
//! boots on the same inputs. All tests serialize on LOCK (the
//! tests/boot.rs pattern); fixtures are zips built in-code.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use tebako_driver::wrapper::{run, BootAction, WRAPPER_RUNTIME_ROOT};
use tebako_driver::{boot, Env};
use tfs::context::context;

static LOCK: Mutex<()> = Mutex::new(());

/// The platform's injection variable (mirrors injection.rs's
/// crate-private `INJECT_VAR`; tests/boot.rs keeps its own copy too).
#[cfg(all(unix, target_os = "macos"))]
const INJECT_VAR: &str = "DYLD_INSERT_LIBRARIES";
#[cfg(all(unix, not(target_os = "macos")))]
const INJECT_VAR: &str = "LD_PRELOAD";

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
    // A poisoned lock means an earlier test panicked; that is its
    // failure, not this one's. Take the guard through the poison.
    let g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let tmp = TempDir::new(tag);
    context().write().unwrap().unmount();
    context()
        .write()
        .unwrap()
        .set_host_policy(tfs::policy::HostPolicy::open(), None);
    tfs::trace::disarm();
    Guard { _guard: g, tmp }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let uniq = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "tebako-wrapper-{tag}-{}-{uniq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp dir");
        TempDir(path)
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

/// A map-backed [`Env`] (no process-env mutation).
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

    fn map(&self) -> HashMap<String, String> {
        self.0.borrow().clone()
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

/// A symbolic link, spelled for the host. A Windows test that cannot
/// create one (no privilege: `SeCreateSymbolicLinkPrivilege` or Developer
/// Mode) SKIPS — the environment is not the thing under test, and a red
/// leg from a missing privilege would hide the real ones.
fn symlink_or_skip(target: &str, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        // Both shapes here are FILE links; windows distinguishes file from
        // directory links, and the target spelling (relative) is the same.
        std::os::windows::fs::symlink_file(target, link).is_ok()
    }
}

/// Build a limnifs image from a directory tree (the lazy-mount e2e's
/// pattern). Links are real entries here — the zip fixture writer cannot
/// express one, and the link identity is the point of its own test.
fn build_limnifs_from_tree(dir: &Path, out: &Path) {
    let artifact = limnifs_write::write_directory_with_config(
        dir,
        &limnifs_write::WriteConfig::default_v0_1(),
    )
    .expect("limnifs fixture");
    let mut image = artifact.bytes;
    for slab in &artifact.slabs {
        image.extend_from_slice(&slab.bytes);
    }
    std::fs::write(out, &image).expect("write limnifs fixture");
}

fn build_zip(path: &Path, dirs: &[&str], files: &[(&str, &[u8])]) {
    let file = std::fs::File::create(path).expect("create zip");
    let mut w = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default();
    for d in dirs {
        w.add_directory(*d, opts).unwrap();
    }
    for (name, content) in files {
        w.start_file(name, opts).unwrap();
        w.write_all(content).unwrap();
    }
    w.finish().unwrap();
}

/// The era-2 layout declaration for the tests' root (spec 18 C3) — the
/// declared mount root pairs the platform's baked root (the wrapper's
/// own constant: `A:/t` on windows, `/__tfs__` elsewhere), flowed from
/// the one spelling, never a second hand-written copy.
fn good_layout() -> String {
    format!(
        "schema_version: 1\nera: 2\nimage_layout: 1\nmount_root: {WRAPPER_RUNTIME_ROOT}\ninterpreter_api_version: \"21\"\n"
    )
}

/// The fake interpreter bytes the fixtures carry at `bin/stub`.
const STUB: &[u8] = b"#!/bin/sh\necho stub\n";

/// The wrapper-pattern env image: the layout declaration with the
/// caller's spec-29 keys appended, plus the stub interpreter. `shim`
/// adds a (fake) libtfs-preload and its `preload_shim` grant — the
/// preload mechanism's arming input (materialized, never loaded, in
/// these in-process tests).
fn write_env_image(dir: &Path, spec29_keys: &str, shim: bool) -> PathBuf {
    let layout = format!("{}{spec29_keys}", good_layout());
    let mut files: Vec<(&str, &[u8])> = vec![
        ("lib/tebako/layout.yaml", layout.as_bytes()),
        ("bin/stub", STUB),
    ];
    if shim {
        files.push((
            "lib/tebako/libtfs_preload.so",
            b"ELF pretend shim\n".as_slice(),
        ));
    }
    let p = dir.join("env.tfs");
    build_zip(&p, &["bin/", "lib/", "lib/tebako/"], &files);
    p
}

/// The spec-29 key sets used across the suite.
const EXEC_CACHE: &str = "interpreter: /bin/stub\nvisibility: exec-cache\n";
const PRELOAD: &str =
    "interpreter: /bin/stub\nvisibility: preload\npreload_shim: lib/tebako/libtfs_preload.so\n";
const PRELOAD_EXEC: &str = "interpreter: /bin/stub\nvisibility: preload\npreload_shim: lib/tebako/libtfs_preload.so\nentry_delivery: exec\n";
const DEFAULT_WITH_SHIM: &str =
    "interpreter: /bin/stub\npreload_shim: lib/tebako/libtfs_preload.so\n";
const NO_INTERPRETER: &str = "";

/// A payload-manifest fixture (spec 03; the tests/boot.rs shape).
fn payload_manifest(kind: &str, provides: &str) -> String {
    format!(
        "identity:\n  schema_version: 1\n  kind: {kind}\n  name: app\n  version: \"1\"\n  \
         producer: {{tool: t, tool_version: \"1\"}}\n  \
         created: \"2026-08-13T00:00:00Z\"\n  \
         digest: {{tree_hash: sha256:{z}, blob_sha256: {z}}}\n  \
         signing: {{state: unsigned}}\n  encryption: {{state: none}}\n{provides}\n",
        z = "0".repeat(64)
    )
}

/// The app payload: `bin/app` plus the manifest declaring the
/// entrypoint's `args_default: ["-jar"]` (spec 03 §2.2 — the jar-entry
/// shape of spec 29 §1's example).
fn write_app_image(dir: &Path) -> PathBuf {
    let manifest = payload_manifest(
        "app",
        "provides:\n  \
         entrypoints: [{name: app, path: /bin/app, args_default: [\"-jar\"]}]\n  \
         platforms: universal\n  capabilities: {exec: true, read: true}",
    );
    let p = dir.join("app.tfs");
    build_zip(
        &p,
        &["bin/", "__tpkg__/"],
        &[
            ("bin/app", b"#!/usr/bin/env java\necho app\n".as_slice()),
            ("__tpkg__/manifest.yaml", manifest.as_bytes()),
        ],
    );
    p
}

fn argv(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// The launch half of a run(), unwrapped.
fn launch_of(action: BootAction) -> tebako_driver::Launch {
    match action {
        BootAction::Launch(l) => l,
        other => panic!("expected a Launch, got {other:?}"),
    }
}

// ---------------------------------------------------------------------
// the launch shapes
// ---------------------------------------------------------------------

#[test]
fn exec_cache_composes_argv_and_bridges_the_entry() {
    let g = guard("ec-launch");
    let env_image = write_env_image(g.path(), EXEC_CACHE, false);
    let app = write_app_image(g.path());
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let launch = launch_of(
        run(
            &argv(&[
                "tebako-runtime-launcher",
                "--tebako-image",
                &format!("{}:-:/", app.display()),
                "--tebako-entry",
                "/bin/app",
                "user1",
                "user 2",
            ]),
            WRAPPER_RUNTIME_ROOT,
            &env,
        )
        .unwrap(),
    );

    // [interpreter, args_default…, entry, user args…] (spec 29 §1).
    assert_eq!(launch.argv.len(), 5, "{:?}", launch.argv);
    assert_eq!(launch.argv[0], launch.program);
    assert_eq!(launch.argv[1], "-jar");
    assert_eq!(launch.argv[4], "user 2");
    assert_eq!(launch.argv[3], "user1");
    // The interpreter is the MATERIALIZED host copy of the in-image stub.
    assert_ne!(launch.program, "/__tfs__/bin/stub");
    assert_eq!(std::fs::read(&launch.program).unwrap(), STUB);
    // exec-cache's child is host-plain: the entry token is bridged to
    // its host twin (never the VFS spelling it cannot read).
    assert_ne!(launch.argv[2], "/bin/app");
    assert_eq!(
        std::fs::read(&launch.argv[2]).unwrap(),
        b"#!/usr/bin/env java\necho app\n"
    );
    // The boot armed the handoff env (the exec-cache root export).
    assert!(env.get("TEBAKO_EXEC_CACHE").is_some());
    let mounts = env.get("TEBAKO_TFS_MOUNTS").expect("the mounts list");
    // The mounts list carries the QUALIFIED point (`A:/` on windows —
    // the drive-qualified root mount, driver.rs's qualify_mount).
    let want_mount = if cfg!(windows) { "A:/" } else { "/" };
    assert!(
        mounts.contains(&format!("{}:{}", app.display(), want_mount)),
        "{mounts}"
    );
}

#[cfg(unix)]
#[test]
fn preload_exec_delivery_materializes_the_entry_twin() {
    // The OTHER delivery, and the reason it exists: a runtime whose
    // file-runner SPAWN-EXECS its entry needs a host twin, because the
    // spawned shebang resolves through the kernel's PATH (tebako#831). The
    // runtime asks for it in its image; the wrapper does not guess.
    let g = guard("pl-exec");
    let env_image = write_env_image(g.path(), PRELOAD_EXEC, true);
    let app = write_app_image(g.path());
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let launch = launch_of(
        run(
            &argv(&[
                "tebako-runtime-launcher",
                "--tebako-image",
                &format!("{}:-:/", app.display()),
                "--tebako-entry",
                "/bin/app",
                "-version",
            ]),
            WRAPPER_RUNTIME_ROOT,
            &env,
        )
        .unwrap(),
    );

    assert_ne!(launch.argv[2], "/bin/app");
    assert!(
        Path::new(&launch.argv[2]).is_absolute(),
        "an exec-delivery entry is a host twin"
    );
    assert_eq!(launch.argv[3], "-version");
}

/// The nested-import entry payload (tebako#1247's bun shape): the entry
/// `/app/cli.ts` imports `./lib.ts` (a same-directory sibling — the
/// tebako#1243 proven case) and `./lib/x.ts` (a SUBDIRECTORY file — the
/// residual). `kind` decides the manifest's identity: app rides spec 22
/// §3 Rule E5's subtree sweep, anything else keeps Rule E4's
/// sibling-only answer.
fn write_nested_entry_image(dir: &Path, kind: &str) -> PathBuf {
    let provides = if kind == "app" {
        "provides:\n  \
         entrypoints: [{name: app, path: /app/cli.ts}]\n  \
         platforms: universal\n  capabilities: {exec: true, read: true}"
    } else {
        "provides:\n  \
         mount_semantics: {suggested: /app}\n  \
         capabilities: {exec: false, read: true}"
    };
    let manifest = payload_manifest(kind, provides);
    let p = dir.join(format!("nested-{kind}.tfs"));
    build_zip(
        &p,
        &["app/", "app/lib/", "__tpkg__/"],
        &[
            (
                "app/cli.ts",
                b"import { greet } from \"./lib.ts\";\nimport { deep } from \"./lib/x.ts\";\n"
                    .as_slice(),
            ),
            ("app/lib.ts", b"export function greet() {}\n".as_slice()),
            ("app/lib/x.ts", b"export function deep() {}\n".as_slice()),
            ("__tpkg__/manifest.yaml", manifest.as_bytes()),
        ],
    );
    p
}

#[cfg(unix)]
#[test]
fn preload_exec_delivery_sweeps_the_entrys_app_subtree() {
    // tebako#1247: a raw-syscall entry reader (bun's inline openat(2)
    // traverses no libc symbol, so the preload cannot serve its reads)
    // resolves its RELATIVE imports against the host twin's tree. The
    // bridge therefore rides the exec routing: an app-kind mount's file
    // operand carries Rule E5's recursive parent subtree (spec 22 §3),
    // and a `./lib/x.ts` import lands beside the twin. The bare
    // closure-walk answer (the twin plus Rule E4's non-recursive
    // siblings) left the subdirectory image-only, and bun answered its
    // own opaque "Module not found".
    let g = guard("pl-exec-nested");
    let env_image = write_env_image(g.path(), PRELOAD_EXEC, true);
    let app = write_nested_entry_image(g.path(), "app");
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let launch = launch_of(
        run(
            &argv(&[
                "tebako-runtime-launcher",
                "--tebako-image",
                &format!("{}:-:/", app.display()),
                "--tebako-entry",
                "/app/cli.ts",
            ]),
            WRAPPER_RUNTIME_ROOT,
            &env,
        )
        .unwrap(),
    );

    // No args_default on this declaration: [program, entry twin].
    assert_eq!(launch.argv.len(), 2, "{:?}", launch.argv);
    let twin = PathBuf::from(&launch.argv[1]);
    assert!(
        twin.is_absolute(),
        "an exec-delivery entry is a host twin: {:?}",
        launch.argv
    );
    assert_eq!(
        std::fs::read(&twin).unwrap(),
        b"import { greet } from \"./lib.ts\";\nimport { deep } from \"./lib/x.ts\";\n"
    );
    let dir = twin.parent().expect("the twin has a parent dir");
    assert_eq!(
        std::fs::read(dir.join("lib.ts")).unwrap(),
        b"export function greet() {}\n",
        "the same-directory import (the tebako#1243 case) rides along"
    );
    assert_eq!(
        std::fs::read(dir.join("lib").join("x.ts")).unwrap(),
        b"export function deep() {}\n",
        "the SUBDIRECTORY import materializes beside the twin (tebako#1247)"
    );
}

#[cfg(unix)]
#[test]
fn preload_exec_delivery_keeps_a_non_app_entry_on_the_sibling_sweep() {
    // Rule E5 is APP-kind-scoped (spec 22 §3 — the app dir is the
    // application's install prefix): a data payload's file operand keeps
    // Rule E4's non-recursive answer. The twin and its same-directory
    // FILES land; the subdirectory stays image-only. This pins the
    // sweep's reach — the subtree answer must not leak across kinds.
    let g = guard("pl-exec-data");
    let env_image = write_env_image(g.path(), PRELOAD_EXEC, true);
    let app = write_nested_entry_image(g.path(), "data");
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let launch = launch_of(
        run(
            &argv(&[
                "tebako-runtime-launcher",
                "--tebako-image",
                &format!("{}:-:/", app.display()),
                "--tebako-entry",
                "/app/cli.ts",
            ]),
            WRAPPER_RUNTIME_ROOT,
            &env,
        )
        .unwrap(),
    );

    assert_eq!(launch.argv.len(), 2, "{:?}", launch.argv);
    let twin = PathBuf::from(&launch.argv[1]);
    assert!(
        twin.is_absolute(),
        "an exec-delivery entry is a host twin: {:?}",
        launch.argv
    );
    let dir = twin.parent().expect("the twin has a parent dir");
    assert_eq!(
        std::fs::read(dir.join("lib.ts")).unwrap(),
        b"export function greet() {}\n",
        "Rule E4's sibling FILES still ride along"
    );
    assert!(
        !dir.join("lib").join("x.ts").exists(),
        "a non-app mount's operand gets no subtree sweep: {dir:?}"
    );
}

// Preload is POSIX-only (a `visibility: preload` image is the named 65 on
// windows — there is no interposition API), and this case reads the
// platform's injection variable, which exists only on unix. The gate was
// attached to the neighbouring case by an edit that inserted a test between
// the attribute and its function, so a WINDOWS leg compiled this body
// without INJECT_VAR and failed to build.
#[cfg(unix)]
#[test]
fn preload_bridges_the_entry_and_arms_the_injection_env() {
    let g = guard("pl-launch");
    let env_image = write_env_image(g.path(), PRELOAD, true);
    let app = write_app_image(g.path());
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let launch = launch_of(
        run(
            &argv(&[
                "tebako-runtime-launcher",
                "--tebako-image",
                &format!("{}:-:/", app.display()),
                "--tebako-entry",
                "/bin/app",
                "-version",
            ]),
            WRAPPER_RUNTIME_ROOT,
            &env,
        )
        .unwrap(),
    );

    assert_eq!(launch.argv[0], launch.program);
    assert_eq!(launch.argv[1], "-jar");
    // tebako#831: under preload the ENTRY bridges to its host twin
    // (perms preserved — an interpreted entry stays data, not a
    // program). Interpreters heuristic over their script argument
    // (exec-bit probes, spawn-first file runners, shebang re-execs):
    // bun 1.4's runner spawn-execs a VFS script, the shim's exec
    // interposition materializes it with the exec bit forced, and the
    // shebang then resolves through the kernel's env — the HOST PATH
    // (a hostile interpreter first on PATH wins; none present means a
    // named not-found; the not-found fallback reads in-process,
    // masking the failure as a false pass). A 0644 host twin is the
    // shape every interpreter treats as plain input — what exec-cache
    // has always handed its interpreters.
    // The DEFAULT delivery is `read` (spec 29 §3.1): the entry keeps its
    // VFS spelling, so the interpreter opens it through the armed shim and
    // its own relative includes resolve inside the image. A twin here is
    // what broke node's 54-byte `bin/npm`, whose whole body is
    // `require('../lib/cli.js')` (tebako#930) — the twin sits alone in a
    // temp directory, where that require finds nothing.
    assert_eq!(launch.argv[2], "/bin/app");
    assert_eq!(launch.argv[3], "-version");
    assert_eq!(std::fs::read(&launch.program).unwrap(), STUB);
    // The spec-22 §3 arming already happened in the shared boot (reuse):
    // the shim's VFS spelling for the spawn hook, the host copy on the
    // platform's injection var, the mounts list for the re-entry.
    assert_eq!(
        env.get("TEBAKO_PRELOAD_SHIM").as_deref(),
        Some("/__tfs__/lib/tebako/libtfs_preload.so")
    );
    let inject = env.get(INJECT_VAR).expect("the injection var is armed");
    assert_eq!(std::fs::read(&inject).unwrap(), b"ELF pretend shim\n");
}

#[cfg(unix)]
#[test]
fn the_default_order_picks_preload_when_the_image_delivers_the_shim() {
    let g = guard("pl-default");
    let env_image = write_env_image(g.path(), DEFAULT_WITH_SHIM, true);
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let launch = launch_of(
        run(
            &argv(&["tebako-runtime-launcher", "--version"]),
            WRAPPER_RUNTIME_ROOT,
            &env,
        )
        .unwrap(),
    );
    // The bare smoke form: [interpreter, interpreter args…].
    assert_eq!(
        launch.argv,
        vec![launch.program.clone(), "--version".to_string()]
    );
    // Tier 1 by default (spec 29 §3): the closure answer (dlmap2file)
    // — the env image stays mounted, the shim serves its reads.
    assert_eq!(std::fs::read(&launch.program).unwrap(), STUB);
    assert!(env.get("TEBAKO_PRELOAD_SHIM").is_some());
}

#[test]
fn the_self_keyword_composes_without_an_entry_or_defaults() {
    let g = guard("keyword");
    let env_image = write_env_image(g.path(), EXEC_CACHE, false);
    let app = write_app_image(g.path());
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let launch = launch_of(
        run(
            &argv(&[
                "tebako-runtime-launcher",
                "--tebako-image",
                &format!("{}:-:/", app.display()),
                "--tebako-entry",
                "self",
                "-version",
            ]),
            WRAPPER_RUNTIME_ROOT,
            &env,
        )
        .unwrap(),
    );
    // `self` is the reserved keyword (the deploy self-check's re-entry
    // form, spec 17 §1): dropped, no entry, no args_default. Any OTHER
    // bare name resolves against the env image's runtime entrypoints
    // (spec 30 §2 — the_runtime_entrypoint_execs_directly below).
    assert_eq!(
        launch.argv,
        vec![launch.program.clone(), "-version".to_string()]
    );
}

#[test]
fn the_runtime_entrypoint_execs_directly() {
    let g = guard("rt-entry");
    // The env image IS the runtime payload: a manifest declaring the
    // spawn surface (spec 30 §2) rides next to the layout — `jing` is a
    // declared runtime entrypoint at /bin/stub with its own
    // args_default.
    let layout = format!("{}{EXEC_CACHE}", good_layout());
    let manifest = payload_manifest(
        "runtime",
        "provides:\n  \
         provides: [{engine: java, version: \"21\", abi_line: \"21\", platform: aarch64-macos}]\n  \
         built_from: {src_sha256: 0000000000000000000000000000000000000000000000000000000000000000, patch_set: base}\n  \
         entrypoints: [{name: jing, path: /bin/stub, args_default: [\"-jar\"]}]\n  \
         capabilities: {exec: true, read: true, runtime: true}",
    );
    let env_image = g.path().join("env.tfs");
    build_zip(
        &env_image,
        &["bin/", "lib/", "lib/tebako/", "__tpkg__/"],
        &[
            ("lib/tebako/layout.yaml", layout.as_bytes()),
            ("bin/stub", STUB),
            ("__tpkg__/manifest.yaml", manifest.as_bytes()),
        ],
    );
    let app = write_app_image(g.path());
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let launch = launch_of(
        run(
            &argv(&[
                "tebako-runtime-launcher",
                "--tebako-image",
                &format!("{}:-:/", app.display()),
                "--tebako-entry",
                "jing",
                "input.xml",
            ]),
            WRAPPER_RUNTIME_ROOT,
            &env,
        )
        .unwrap(),
    );
    // The declared program is materialized and exec'd DIRECTLY — the
    // declaration's args_default between the program and the user args,
    // no resolved-entry token, no bridge (spec 30 §2's wrapper case).
    assert_eq!(std::fs::read(&launch.program).unwrap(), STUB);
    // argv[0] is the ENTRY's name (spec 29 §1's identity form): a
    // multicall interpreter dispatches on it, and a launcher that ignores
    // it loses nothing.
    assert_eq!(
        launch.argv,
        vec![
            "jing".to_string(),
            "-jar".to_string(),
            "input.xml".to_string()
        ]
    );
}

#[test]
fn a_runtime_entrypoint_that_is_not_the_interpreter_is_composed() {
    let g = guard("rt-entry-composed");
    // The node runtime's shape: the env image declares its own command
    // surface, and exactly one of those entrypoints is the interpreter.
    // `npm` is a shebang script — bytes no kernel can exec — so the
    // wrapper must run it THROUGH the interpreter (spec 07 §10's
    // composition), never materialize it as the program. The
    // dereference-era bug this pins is the reverse: a payload that
    // flattened `bin/npm` into a copy broke its own relative requires.
    let layout = format!("{}{EXEC_CACHE}", good_layout());
    let manifest = payload_manifest(
        "runtime",
        "provides:\n  \
         provides: [{engine: node, version: \"24.22.1\", abi_line: \"24\", platform: aarch64-macos}]\n  \
         built_from: {src_sha256: 0000000000000000000000000000000000000000000000000000000000000000, patch_set: base}\n  \
         entrypoints: [{name: node, path: /bin/stub}, {name: npm, path: /bin/npm, args_default: [\"--version\"]}]\n  \
         capabilities: {exec: true, read: true, runtime: true}",
    );
    let env_image = g.path().join("env.tfs");
    build_zip(
        &env_image,
        &["bin/", "lib/", "lib/tebako/", "__tpkg__/"],
        &[
            ("lib/tebako/layout.yaml", layout.as_bytes()),
            ("bin/stub", STUB),
            (
                "bin/npm",
                b"#!/usr/bin/env node\nconsole.log('11.6.2')\n".as_slice(),
            ),
            ("__tpkg__/manifest.yaml", manifest.as_bytes()),
        ],
    );
    let app = write_app_image(g.path());
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let launch = launch_of(
        run(
            &argv(&[
                "tebako-runtime-launcher",
                "--tebako-image",
                &format!("{}:-:/", app.display()),
                "--tebako-entry",
                "npm",
                "--version",
            ]),
            WRAPPER_RUNTIME_ROOT,
            &env,
        )
        .unwrap(),
    );
    // The program is the INTERPRETER, and the entry rides the argv as the
    // script — after the declaration's args_default, before the user's.
    // Under exec-cache the entry token is bridged to its materialized
    // host twin (spec 29 §3) and the separator is the platform's, so the
    // assertion is on the shape rather than on a temp path or a `/`.
    assert_eq!(std::fs::read(&launch.program).unwrap(), STUB);
    assert_eq!(launch.argv[0], launch.program);
    assert_eq!(
        launch.argv[1], "--version",
        "the declaration's args_default"
    );
    let token = launch.argv[2].replace('\\', "/");
    assert!(
        token.ends_with("bin/npm"),
        "the entry rides the argv as the script: {:?}",
        launch.argv
    );
    assert!(
        !token.eq_ignore_ascii_case(&launch.program.replace('\\', "/")),
        "the entry is not the program: {:?}",
        launch.argv
    );
    assert_eq!(launch.argv[3], "--version", "the user's args");
    assert_eq!(launch.argv.len(), 4, "{:?}", launch.argv);
}

#[test]
fn an_undeclared_runtime_entrypoint_is_a_named_65() {
    let g = guard("rt-entry-65");
    let env_image = write_env_image(g.path(), EXEC_CACHE, false);
    let app = write_app_image(g.path());
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let err = run(
        &argv(&[
            "tebako-runtime-launcher",
            "--tebako-image",
            &format!("{}:-:/", app.display()),
            "--tebako-entry",
            "jing",
        ]),
        WRAPPER_RUNTIME_ROOT,
        &env,
    )
    .unwrap_err();
    assert_eq!(err.code, 65, "{err}");
    assert!(err.message.contains("'jing'"), "{err}");
}

#[test]
fn an_entry_naming_no_declared_entrypoint_composes_positionally() {
    let g = guard("no-defaults");
    let env_image = write_env_image(g.path(), EXEC_CACHE, false);
    // One payload carrying BOTH the declared entrypoint (bin/app, with
    // args_default) and an undeclared executable (bin/raw): the entry
    // resolves against the first image's mount, so both spellings must
    // live in the same image for the miss-on-defaults case to boot.
    let manifest = payload_manifest(
        "app",
        "provides:\n  \
         entrypoints: [{name: app, path: /bin/app, args_default: [\"-jar\"]}]\n  \
         platforms: universal\n  capabilities: {exec: true, read: true}",
    );
    let app = g.path().join("app.tfs");
    build_zip(
        &app,
        &["bin/", "__tpkg__/"],
        &[
            ("bin/app", b"#!/usr/bin/env java\necho app\n".as_slice()),
            ("bin/raw", b"#!/bin/sh\necho raw\n".as_slice()),
            ("__tpkg__/manifest.yaml", manifest.as_bytes()),
        ],
    );
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let launch = launch_of(
        run(
            &argv(&[
                "tebako-runtime-launcher",
                "--tebako-image",
                &format!("{}:-:/", app.display()),
                "--tebako-entry",
                "/bin/raw",
            ]),
            WRAPPER_RUNTIME_ROOT,
            &env,
        )
        .unwrap(),
    );
    // /bin/raw is in no manifest entrypoint — args_default is empty, the
    // interpreter takes the entry positionally (spec 29 §1): exactly
    // [program, entry], with "-jar" nowhere. Under exec-cache the entry
    // token is still bridged to its host twin.
    assert_eq!(launch.argv.len(), 2, "{:?}", launch.argv);
    assert!(
        !launch.argv.iter().any(|a| a == "-jar"),
        "{:?}",
        launch.argv
    );
    assert_ne!(launch.argv[1], "/bin/raw");
    assert_eq!(
        std::fs::read(&launch.argv[1]).unwrap(),
        b"#!/bin/sh\necho raw\n"
    );
}

#[test]
fn extract_dumps_the_mounts_and_never_launches() {
    let g = guard("extract");
    let env_image = write_env_image(g.path(), EXEC_CACHE, false);
    let app = write_app_image(g.path());
    let dest = g.path().join("dump");
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let action = run(
        &argv(&[
            "tebako-runtime-launcher",
            "--tebako-extract",
            &dest.display().to_string(),
            "--tebako-image",
            &format!("{}:-:/", app.display()),
        ]),
        WRAPPER_RUNTIME_ROOT,
        &env,
    )
    .unwrap();
    let BootAction::Extracted {
        dest: got,
        skipped_symlinks,
    } = action
    else {
        panic!("expected Extracted, got {action:?}");
    };
    assert_eq!(got, dest.display().to_string());
    assert_eq!(skipped_symlinks, 0);
    // Two mounts: each extracts into <dest>/<mount-point-basename> (the
    // context's extract_all contract) — the env image's tree and the
    // app payload's tree, both whole. The basename of the platform's
    // baked root: `t` on windows (`A:/t`), `__tfs__` elsewhere; the
    // qualified root mount slugs `root` on every platform.
    let env_sub = if cfg!(windows) { "t" } else { "__tfs__" };
    assert_eq!(
        std::fs::read(dest.join(env_sub).join("bin/stub")).unwrap(),
        STUB,
        "the env image's interpreter landed"
    );
    assert!(
        dest.join(env_sub).join("lib/tebako/layout.yaml").is_file(),
        "the env image's layout declaration landed"
    );
    assert!(dest.join("root/bin/app").is_file(), "the payload landed");
}

#[test]
fn extract_with_nothing_mounted_is_a_named_65() {
    let g = guard("extract-empty");
    let env = MapEnv::new();
    let err = run(
        &argv(&[
            "tebako-runtime-launcher",
            "--tebako-extract",
            &g.path().join("dump").display().to_string(),
        ]),
        WRAPPER_RUNTIME_ROOT,
        &env,
    )
    .unwrap_err();
    assert_eq!(err.code, 65, "{}", err.message);
    assert!(err.message.contains("--tebako-extract"), "{}", err.message);
}

// ---------------------------------------------------------------------
// the named boot errors (spec 29 §2/§3/§4 — exit 65, nothing mounted)
// ---------------------------------------------------------------------

fn run_err(v: &[&str], env: &MapEnv) -> tebako_driver::DriverError {
    run(&argv(v), WRAPPER_RUNTIME_ROOT, env).unwrap_err()
}

#[test]
fn no_env_image_names_the_interpreter_key() {
    let g = guard("no-env");
    let app = write_app_image(g.path());
    let env = MapEnv::new();
    let err = run_err(
        &[
            "tebako-runtime-launcher",
            "--tebako-image",
            &format!("{}:-:/", app.display()),
            "--tebako-entry",
            "/bin/app",
        ],
        &env,
    );
    assert_eq!(err.code, 65, "{}", err.message);
    assert!(
        err.message.contains("layout.interpreter"),
        "{}",
        err.message
    );
    assert!(
        err.message.contains("TEBAKO_RUNTIME_IMAGE"),
        "{}",
        err.message
    );
    assert!(!context().read().unwrap().is_mounted());
}

#[test]
fn the_absent_interpreter_key_is_a_named_65() {
    let g = guard("no-interp");
    let env_image = write_env_image(g.path(), NO_INTERPRETER, false);
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());
    let err = run_err(&["tebako-runtime-launcher", "--version"], &env);
    assert_eq!(err.code, 65, "{}", err.message);
    assert!(
        err.message.contains("layout.interpreter"),
        "{}",
        err.message
    );
    assert!(
        err.message.contains("LINKED"),
        "the refusal names the linked pattern: {}",
        err.message
    );
    assert!(!context().read().unwrap().is_mounted());
}

#[test]
fn an_unresolvable_interpreter_names_the_path_and_the_mount() {
    let g = guard("interp-miss");
    let env_image = write_env_image(
        g.path(),
        "interpreter: /bin/java\nvisibility: exec-cache\n",
        false,
    );
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());
    let err = run_err(&["tebako-runtime-launcher", "--version"], &env);
    assert_eq!(err.code, 65, "{}", err.message);
    assert!(err.message.contains("/bin/java"), "{}", err.message);
    // The mount the interpreter resolved against: the platform's baked
    // root (`A:/t` on windows).
    assert!(
        err.message.contains(WRAPPER_RUNTIME_ROOT),
        "{}",
        err.message
    );
    assert!(!context().read().unwrap().is_mounted());
}

#[test]
fn a_malformed_interpreter_is_a_named_65() {
    let g = guard("interp-bad");
    let env_image = write_env_image(
        g.path(),
        "interpreter: bin/java\nvisibility: exec-cache\n",
        false,
    );
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());
    let err = run_err(&["tebako-runtime-launcher", "--version"], &env);
    assert_eq!(err.code, 65, "{}", err.message);
    assert!(
        err.message.contains("layout.interpreter"),
        "{}",
        err.message
    );
    assert!(err.message.contains("bin/java"), "{}", err.message);
}

#[test]
fn an_unknown_visibility_is_a_named_65() {
    let g = guard("vis-bad");
    let env_image = write_env_image(
        g.path(),
        "interpreter: /bin/stub\nvisibility: fuse\n",
        false,
    );
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());
    let err = run_err(&["tebako-runtime-launcher", "--version"], &env);
    assert_eq!(err.code, 65, "{}", err.message);
    assert!(err.message.contains("'fuse'"), "{}", err.message);
    assert!(err.message.contains("layout.visibility"), "{}", err.message);
    // FUSE on the exec path stays refused by construction (spec 07 §8's
    // locked law) — the mechanism set simply does not contain it.
}

#[test]
fn seccomp_notify_is_named_65_until_the_tier_lands() {
    let g = guard("vis-seccomp");
    let env_image = write_env_image(
        g.path(),
        "interpreter: /bin/stub\nvisibility: seccomp-notify\n",
        false,
    );
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());
    let err = run_err(&["tebako-runtime-launcher", "--version"], &env);
    assert_eq!(err.code, 65, "{}", err.message);
    assert!(err.message.contains("seccomp-notify"), "{}", err.message);
}

#[cfg(unix)]
#[test]
fn declared_preload_without_the_shim_grant_is_a_named_65() {
    let g = guard("pl-no-grant");
    let env_image = write_env_image(
        g.path(),
        "interpreter: /bin/stub\nvisibility: preload\n",
        false,
    );
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());
    let err = run_err(&["tebako-runtime-launcher", "--version"], &env);
    assert_eq!(err.code, 65, "{}", err.message);
    assert!(err.message.contains("preload"), "{}", err.message);
    assert!(err.message.contains("preload_shim"), "{}", err.message);
    assert!(!context().read().unwrap().is_mounted());
}

#[cfg(unix)]
#[test]
fn the_default_order_without_a_shim_grant_fails_closed() {
    let g = guard("default-no-grant");
    // No visibility key, no shim: the POSIX default (tier 1) cannot arm
    // — a named 65, never a silent slide to exec-cache (spec 29 §3).
    let env_image = write_env_image(g.path(), "interpreter: /bin/stub\n", false);
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());
    let err = run_err(&["tebako-runtime-launcher", "--version"], &env);
    assert_eq!(err.code, 65, "{}", err.message);
    assert!(err.message.contains("preload_shim"), "{}", err.message);
}

#[test]
fn a_malformed_triple_is_a_named_65_and_mounts_nothing() {
    let g = guard("malformed");
    let env = MapEnv::new();
    let err = run_err(
        &[
            "tebako-runtime-launcher",
            "--tebako-image",
            "/x/y.tfs:/",
            "--tebako-entry",
            "/x",
        ],
        &env,
    );
    assert_eq!(err.code, 65, "{}", err.message);
    assert!(!context().read().unwrap().is_mounted());
    let _ = g;
}

// ---------------------------------------------------------------------
// golden parity: the wrapper's boot IS the linked boot
// ---------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn linked_and_wrapper_boots_compose_identically() {
    let g = guard("parity");
    let env_image = write_env_image(g.path(), PRELOAD, true);
    let app = write_app_image(g.path());
    let wire = argv(&[
        "tebako-runtime-launcher",
        "--tebako-image",
        &format!("{}:-:/", app.display()),
        "--tebako-entry",
        "/bin/app",
        "user1",
    ]);

    // The linked boot on the same inputs.
    let mut linked_env = MapEnv::new();
    linked_env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());
    let linked = boot(&wire, "/__tfs__", &linked_env).unwrap();

    // Reset the process-global context; the wrapper boot reruns the same
    // boot internally.
    context().write().unwrap().unmount();
    context()
        .write()
        .unwrap()
        .set_host_policy(tfs::policy::HostPolicy::open(), None);

    let mut wrapper_env = MapEnv::new();
    wrapper_env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());
    let launch = launch_of(run(&wire, WRAPPER_RUNTIME_ROOT, &wrapper_env).unwrap());

    // Parity: the handoff env the two boots produce is byte-identical,
    // and the wrapper's argv tail past the materialized interpreter is
    // the linked argv minus its program name — BOTH carry the
    // entrypoint's args_default between the program and the entry (the
    // boot's single ownership, spec 17 §1 / tebako#503).
    assert_eq!(linked_env.map(), wrapper_env.map(), "the handoff envs");
    let linked_tail: Vec<String> = linked.argv.iter().skip(1).cloned().collect();
    let wrapper_tail: Vec<String> = launch.argv.iter().skip(1).cloned().collect();
    // tebako#831's one deliberate divergence: the WRAPPER boot bridges
    // its entry token to the host twin (interpreters heuristic over a
    // VFS script argument — spawn-first runners, shebang re-execs —
    // and the kernel's env resolves the shebang through the HOST
    // PATH); the LINKED boot keeps the VFS spelling (its interpreter
    // reads the VFS natively and spawns nothing). Parity is the tail's
    // SHAPE with the entry identified by CONTENT, not spelling.
    assert_eq!(wrapper_tail.len(), linked_tail.len(), "the argv tail shape");
    for (i, (w, l)) in wrapper_tail.iter().zip(&linked_tail).enumerate() {
        if w == l {
            continue;
        }
        assert_eq!(
            i, 1,
            "only the entry token diverges: {wrapper_tail:?} vs {linked_tail:?}"
        );
        assert_eq!(l, "/bin/app", "the linked boot's VFS spelling");
        assert!(
            Path::new(w).is_absolute(),
            "the bridged entry is a host path"
        );
        assert_eq!(
            std::fs::read(w).unwrap(),
            b"#!/usr/bin/env java\necho app\n",
            "the bridged entry carries the fixture's bytes"
        );
    }
    assert_eq!(launch.argv[1], "-jar", "the entrypoint's args_default");
}

// ---------------------------------------------------------------------
// spec 33: the runtime-on-runtime boot — the owner provides the process
// (its env image rides TEBAKO_RUNTIME_IMAGE), the depending runtime's
// env image leads the triples at its declared mount, and the driver
// discovers the composition from that image's on_runtime block.
// ---------------------------------------------------------------------

/// The depending runtime's env image: kind runtime carrying the owner
/// edge + the on_runtime block (mount `declared_mount`, the jruby-shaped
/// template), an entrypoint with its own args_default, and the files the
/// template/entrypoint name.
fn write_dep_runtime_image(dir: &Path, declared_mount: &str) -> PathBuf {
    let manifest = format!(
        "identity:\n  schema_version: 1\n  kind: runtime\n  name: tebako-runtime-jruby\n  version: 9.4.8.0\n  \
         producer: {{tool: t, tool_version: \"1\"}}\n  \
         created: \"2026-09-07T00:00:00Z\"\n  \
         digest: {{tree_hash: sha256:{z}, blob_sha256: {z}}}\n  \
         signing: {{state: unsigned}}\n  encryption: {{state: none}}\n\
         provides:\n  \
         provides: {{engine: ruby, implementation: jruby, version: 9.4.8.0, abi_line: \"9.4\", platform: aarch64-macos}}\n  \
         built_from: {{src_sha256: {z}, patch_set: v2.4.0}}\n  \
         entrypoints: [{{name: jruby, path: /bin/jruby, args_default: [\"-X+O\"]}}]\n  \
         on_runtime:\n    \
         mount: {declared_mount}\n    \
         argv_template: [\"-classpath\", \"{{mount}}/lib/jruby.jar\", \"org.jruby.Main\"]\n  \
         capabilities: {{exec: true, read: true, runtime: true}}\n\
         requires:\n  - {{kind: runtime, engine: java, constraint: \">= 21\"}}\n",
        z = "0".repeat(64)
    );
    let p = dir.join("jruby-env.tfs");
    build_zip(
        &p,
        &["bin/", "lib/", "__tpkg__/"],
        &[
            ("bin/jruby", b"#!/bin/sh\necho jruby\n".as_slice()),
            ("lib/jruby.jar", b"jar bytes\n".as_slice()),
            ("__tpkg__/manifest.yaml", manifest.as_bytes()),
        ],
    );
    p
}

/// The dep image with a caller-authored template (the failure-matrix
/// cases). Files: the jar + bin/jruby as above.
fn write_dep_runtime_image_template(dir: &Path, template: &str) -> PathBuf {
    let manifest = format!(
        "identity:\n  schema_version: 1\n  kind: runtime\n  name: tebako-runtime-jruby\n  version: 9.4.8.0\n  \
         producer: {{tool: t, tool_version: \"1\"}}\n  \
         created: \"2026-09-07T00:00:00Z\"\n  \
         digest: {{tree_hash: sha256:{z}, blob_sha256: {z}}}\n  \
         signing: {{state: unsigned}}\n  encryption: {{state: none}}\n\
         provides:\n  \
         provides: {{engine: ruby, implementation: jruby, version: 9.4.8.0, abi_line: \"9.4\", platform: aarch64-macos}}\n  \
         built_from: {{src_sha256: {z}, patch_set: v2.4.0}}\n  \
         on_runtime:\n    \
         mount: /__runners__/jruby\n    \
         argv_template: {template}\n  \
         capabilities: {{exec: true, read: true, runtime: true}}\n\
         requires:\n  - {{kind: runtime, engine: java, constraint: \">= 21\"}}\n",
        z = "0".repeat(64)
    );
    let p = dir.join("jruby-env.tfs");
    build_zip(
        &p,
        &["bin/", "lib/", "__tpkg__/"],
        &[
            ("bin/jruby", b"#!/bin/sh\necho jruby\n".as_slice()),
            ("lib/jruby.jar", b"jar bytes\n".as_slice()),
            ("__tpkg__/manifest.yaml", manifest.as_bytes()),
        ],
    );
    p
}

#[test]
fn on_runtime_composes_template_then_entry_under_the_owner() {
    let g = guard("onrt-compose");
    let env_image = write_env_image(g.path(), EXEC_CACHE, false);
    let dep = write_dep_runtime_image(g.path(), "/__runners__/jruby");
    let app = write_app_image(g.path());
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let launch = launch_of(
        run(
            &argv(&[
                "tebako-runtime-launcher",
                "--tebako-image",
                &format!("{}:-:/__runners__/jruby", dep.display()),
                "--tebako-image",
                &format!("{}:-:/", app.display()),
                "--tebako-entry",
                "/bin/app",
                "user1",
            ]),
            WRAPPER_RUNTIME_ROOT,
            &env,
        )
        .unwrap(),
    );

    // [owner interpreter, template…, entry, user args…] (spec 33 §3) —
    // the APP payload's own args_default (["-jar"]) does NOT compose:
    // entry-directed defaults belong to the depending runtime's manifest
    // on this boot (the single-owner rule).
    assert_eq!(launch.argv.len(), 6, "{:?}", launch.argv);
    assert_eq!(launch.argv[0], launch.program);
    assert_eq!(launch.argv[1], "-classpath");
    assert_eq!(launch.argv[3], "org.jruby.Main");
    // The template's jar token lives in the depending image — the
    // host-plain owner (exec-cache) receives its materialized host twin.
    assert_eq!(std::fs::read(&launch.argv[2]).unwrap(), b"jar bytes\n");
    // The entry resolved against the APP payload (the second triple —
    // the first non-depending mount), bridged the same way.
    assert_eq!(
        std::fs::read(&launch.argv[4]).unwrap(),
        b"#!/usr/bin/env java\necho app\n"
    );
    assert_eq!(launch.argv[5], "user1");
    assert_eq!(std::fs::read(&launch.program).unwrap(), STUB);
}

#[test]
fn on_runtime_bare_name_resolves_against_the_depending_runtime() {
    let g = guard("onrt-bare");
    let env_image = write_env_image(g.path(), EXEC_CACHE, false);
    let dep = write_dep_runtime_image(g.path(), "/__runners__/jruby");
    let app = write_app_image(g.path());
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let launch = launch_of(
        run(
            &argv(&[
                "tebako-runtime-launcher",
                "--tebako-image",
                &format!("{}:-:/__runners__/jruby", dep.display()),
                "--tebako-image",
                &format!("{}:-:/", app.display()),
                "--tebako-entry",
                "jruby",
                "-v",
            ]),
            WRAPPER_RUNTIME_ROOT,
            &env,
        )
        .unwrap(),
    );

    // The bare name is the depending runtime's user-facing command
    // (spec 33 §3): its declared path + args_default compose THROUGH the
    // template — never the direct-program form (that belongs to
    // owner-pattern boots).
    assert_eq!(launch.argv.len(), 7, "{:?}", launch.argv);
    assert_eq!(launch.argv[1], "-classpath");
    assert_eq!(launch.argv[3], "org.jruby.Main");
    assert_eq!(launch.argv[4], "-X+O");
    assert_eq!(
        std::fs::read(&launch.argv[5]).unwrap(),
        b"#!/bin/sh\necho jruby\n"
    );
    assert_eq!(launch.argv[6], "-v");
}

#[test]
fn on_runtime_self_boot_resolves_against_the_depending_mount() {
    // No payload triples: the entry resolves against the depending
    // runtime's own mount (the runtime's self-boot smoke form).
    let g = guard("onrt-self");
    let env_image = write_env_image(g.path(), EXEC_CACHE, false);
    let dep = write_dep_runtime_image(g.path(), "/__runners__/jruby");
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let launch = launch_of(
        run(
            &argv(&[
                "tebako-runtime-launcher",
                "--tebako-image",
                &format!("{}:-:/__runners__/jruby", dep.display()),
                "--tebako-entry",
                "/bin/jruby",
            ]),
            WRAPPER_RUNTIME_ROOT,
            &env,
        )
        .unwrap(),
    );

    // The path form matches the depending runtime's declared entrypoint —
    // its args_default composes after the template (single owner).
    assert_eq!(launch.argv.len(), 6, "{:?}", launch.argv);
    assert_eq!(launch.argv[1], "-classpath");
    assert_eq!(launch.argv[3], "org.jruby.Main");
    assert_eq!(launch.argv[4], "-X+O");
    assert_eq!(
        std::fs::read(&launch.argv[5]).unwrap(),
        b"#!/bin/sh\necho jruby\n"
    );
}

#[test]
fn on_runtime_unknown_placeholder_is_a_named_boot_error() {
    let g = guard("onrt-badph");
    let env_image = write_env_image(g.path(), EXEC_CACHE, false);
    let dep = write_dep_runtime_image_template(g.path(), "[\"{home}/lib/jruby.jar\"]");
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let err = run(
        &argv(&[
            "tebako-runtime-launcher",
            "--tebako-image",
            &format!("{}:-:/__runners__/jruby", dep.display()),
            "--tebako-entry",
            "/bin/jruby",
        ]),
        WRAPPER_RUNTIME_ROOT,
        &env,
    )
    .unwrap_err();
    assert_eq!(err.code, 65, "{err}");
    assert!(err.message.contains("{home}"), "{err}");
    assert!(err.message.contains("argv_template"), "{err}");
}

#[test]
fn on_runtime_template_escape_is_a_named_boot_error() {
    let g = guard("onrt-escape");
    let env_image = write_env_image(g.path(), EXEC_CACHE, false);
    let dep = write_dep_runtime_image_template(g.path(), "[\"{mount}/../evil.jar\"]");
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let err = run(
        &argv(&[
            "tebako-runtime-launcher",
            "--tebako-image",
            &format!("{}:-:/__runners__/jruby", dep.display()),
            "--tebako-entry",
            "/bin/jruby",
        ]),
        WRAPPER_RUNTIME_ROOT,
        &env,
    )
    .unwrap_err();
    assert_eq!(err.code, 65, "{err}");
    assert!(err.message.contains("argv_template"), "{err}");
}

#[test]
fn on_runtime_mount_mismatch_is_the_shard_lying() {
    // The loader composed the triple at /__runners__/other but the
    // mounted image declares /__runners__/jruby — the release-index
    // mirror contradicts the in-image authority (spec 33 §1's
    // cross-check): a named 65, never a guessed-around composition.
    let g = guard("onrt-lie");
    let env_image = write_env_image(g.path(), EXEC_CACHE, false);
    let dep = write_dep_runtime_image(g.path(), "/__runners__/jruby");
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let err = run(
        &argv(&[
            "tebako-runtime-launcher",
            "--tebako-image",
            &format!("{}:-:/__runners__/other", dep.display()),
            "--tebako-entry",
            "/bin/jruby",
        ]),
        WRAPPER_RUNTIME_ROOT,
        &env,
    )
    .unwrap_err();
    assert_eq!(err.code, 65, "{err}");
    assert!(err.message.contains("on_runtime"), "{err}");
    assert!(err.message.contains("/__runners__/jruby"), "{err}");
}

/// The depending runtime's env image WITH the home annotation
/// (`identity.annotations.java_home`, spec 22 §3's whole-tree signal)
/// and a caller-authored template — the truffleruby-jvm shape: a
/// compound `-D…home={mount}` token plus a `--module-path {mount}/…`
/// pair. Files: the module jar + the entrypoint script.
fn write_dep_runtime_image_home(dir: &Path, template: &str) -> PathBuf {
    let manifest = format!(
        "identity:\n  annotations:\n    java_home: \"/\"\n  schema_version: 1\n  kind: runtime\n  name: tebako-runtime-truffleruby-jvm\n  version: 34.0.1\n  \
         producer: {{tool: t, tool_version: \"1\"}}\n  \
         created: \"2026-09-07T00:00:00Z\"\n  \
         digest: {{tree_hash: sha256:{z}, blob_sha256: {z}}}\n  \
         signing: {{state: unsigned}}\n  encryption: {{state: none}}\n\
         provides:\n  \
         provides: {{engine: ruby, implementation: truffleruby, version: 34.0.1, abi_line: \"34\", platform: aarch64-macos}}\n  \
         built_from: {{src_sha256: {z}, patch_set: v2.4.0}}\n  \
         entrypoints: [{{name: ruby, path: /bin/ruby}}]\n  \
         on_runtime:\n    \
         mount: /__runners__/truffleruby\n    \
         argv_template: {template}\n  \
         capabilities: {{exec: true, read: true, runtime: true}}\n\
         requires:\n  - {{kind: runtime, engine: java, implementation: graalvm, constraint: \">= 24\"}}\n",
        z = "0".repeat(64)
    );
    let p = dir.join("truffleruby-env.tfs");
    build_zip(
        &p,
        &["bin/", "modules/", "__tpkg__/"],
        &[
            ("bin/ruby", b"#!/bin/sh\necho truffleruby\n".as_slice()),
            ("modules/truffleruby.jar", b"jar bytes\n".as_slice()),
            ("__tpkg__/manifest.yaml", manifest.as_bytes()),
        ],
    );
    p
}

#[test]
fn on_runtime_compound_token_splices_the_home_tree_root() {
    // The truffleruby-jvm launch line (spec 33 §3's worked shape): the
    // compound `-D…home={mount}` token embeds the depending mount inside
    // a larger argument; the host-plain owner (java) cannot read the VFS,
    // so the mount's materialized home-tree root splices in place.
    let g = guard("onrt-compound");
    let env_image = write_env_image(g.path(), EXEC_CACHE, false);
    let dep = write_dep_runtime_image_home(
        g.path(),
        "[\"-Dorg.graalvm.language.ruby.home={mount}\", \"--module-path\", \"{mount}/modules\", \"-m\", \"dev.truffleruby.launcher/org.truffleruby.launcher.RubyLauncher\"]",
    );
    let app = write_app_image(g.path());
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let launch = launch_of(
        run(
            &argv(&[
                "tebako-runtime-launcher",
                "--tebako-image",
                &format!("{}:-:/__runners__/truffleruby", dep.display()),
                "--tebako-image",
                &format!("{}:-:/", app.display()),
                "--tebako-entry",
                "/bin/app",
                "user1",
            ]),
            WRAPPER_RUNTIME_ROOT,
            &env,
        )
        .unwrap(),
    );

    assert_eq!(launch.argv.len(), 8, "{:?}", launch.argv);
    // The compound token: prefix verbatim, the mount spliced to the
    // whole-tree root — and the tree carries the home's files.
    let root = launch.argv[1]
        .strip_prefix("-Dorg.graalvm.language.ruby.home=")
        .expect("the -D prefix rides verbatim");
    assert!(
        root.contains("tebako-home-"),
        "the splice answers the home-tree root, not the VFS spelling: {root}"
    );
    let root = std::path::PathBuf::from(root);
    assert_eq!(
        std::fs::read(root.join("modules/truffleruby.jar")).unwrap(),
        b"jar bytes\n"
    );
    assert_eq!(
        std::fs::read(root.join("bin/ruby")).unwrap(),
        b"#!/bin/sh\necho truffleruby\n"
    );
    // The pure-path template token answers its host twin inside the same
    // tree; flags and class names pass verbatim.
    assert_eq!(launch.argv[2], "--module-path");
    assert_eq!(
        std::path::PathBuf::from(&launch.argv[3]),
        root.join("modules"),
        "the module path is the tree's own modules dir"
    );
    assert_eq!(launch.argv[4], "-m");
    assert_eq!(
        launch.argv[5],
        "dev.truffleruby.launcher/org.truffleruby.launcher.RubyLauncher"
    );
    // The entry (app payload) bridges as before; user args ride last.
    assert_eq!(
        std::fs::read(&launch.argv[6]).unwrap(),
        b"#!/usr/bin/env java\necho app\n"
    );
    assert_eq!(launch.argv[7], "user1");
}

#[test]
fn on_runtime_bare_mount_token_answers_the_home_tree_root() {
    // The whole-token `{mount}` form splices the same tree root (never
    // EISDIR) — the dep home IS the argument here.
    let g = guard("onrt-baremount");
    let env_image = write_env_image(g.path(), EXEC_CACHE, false);
    let dep = write_dep_runtime_image_home(g.path(), "[\"{mount}\"]");
    let app = write_app_image(g.path());
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let launch = launch_of(
        run(
            &argv(&[
                "tebako-runtime-launcher",
                "--tebako-image",
                &format!("{}:-:/__runners__/truffleruby", dep.display()),
                "--tebako-image",
                &format!("{}:-:/", app.display()),
                "--tebako-entry",
                "/bin/app",
            ]),
            WRAPPER_RUNTIME_ROOT,
            &env,
        )
        .unwrap(),
    );

    assert_eq!(launch.argv.len(), 3, "{:?}", launch.argv);
    let root = std::path::PathBuf::from(&launch.argv[1]);
    assert!(root.is_dir(), "the tree root lands: {root:?}");
    assert_eq!(
        std::fs::read(root.join("bin/ruby")).unwrap(),
        b"#!/bin/sh\necho truffleruby\n"
    );
}

#[test]
fn on_runtime_compound_token_without_the_home_annotation_is_a_named_error() {
    // The compound token on an UNANNOTATED image: a per-file closure
    // cannot serve a host-plain owner's arbitrary home reads — a named
    // 65 demanding the annotation, never a partial answer.
    let g = guard("onrt-nohome");
    let env_image = write_env_image(g.path(), EXEC_CACHE, false);
    let dep = write_dep_runtime_image_template(
        g.path(),
        "[\"-Dorg.graalvm.language.ruby.home={mount}\", \"{mount}/lib/jruby.jar\"]",
    );
    let app = write_app_image(g.path());
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let err = run(
        &argv(&[
            "tebako-runtime-launcher",
            "--tebako-image",
            &format!("{}:-:/__runners__/jruby", dep.display()),
            "--tebako-image",
            &format!("{}:-:/", app.display()),
            "--tebako-entry",
            "/bin/app",
        ]),
        WRAPPER_RUNTIME_ROOT,
        &env,
    )
    .unwrap_err();
    assert_eq!(err.code, 65, "{err}");
    assert!(err.message.contains("argv_template"), "{err}");
    assert!(err.message.contains("java_home"), "{err}");
}

#[test]
fn an_entrypoint_that_links_to_the_interpreter_takes_the_direct_form() {
    let g = guard("rt-entry-link");
    // The bun distribution's shape: `bunx` is a LINK to the `bun` binary,
    // not a script. Spelling comparison sees two paths and composes it as
    // a script — bun then reads its own ELF and prints the bytes
    // (tebako#923). Identity is the resolved target.
    let layout = format!("{}{EXEC_CACHE}", good_layout());
    let manifest = payload_manifest(
        "runtime",
        "provides:\n  \
         provides: [{engine: bun, version: \"1.4.4\", abi_line: \"1\", platform: aarch64-macos}]\n  \
         built_from: {src_sha256: 0000000000000000000000000000000000000000000000000000000000000000, patch_set: base}\n  \
         entrypoints: [{name: bun, path: /bin/stub}, {name: bunx, path: /bin/bunx}]\n  \
         capabilities: {exec: true, read: true, runtime: true}",
    );
    // A real tree, so `bin/bunx` is a real symlink to the interpreter.
    let tree = g.path().join("tree");
    std::fs::create_dir_all(tree.join("bin")).unwrap();
    std::fs::create_dir_all(tree.join("lib/tebako")).unwrap();
    std::fs::create_dir_all(tree.join("__tpkg__")).unwrap();
    std::fs::write(tree.join("lib/tebako/layout.yaml"), layout.as_bytes()).unwrap();
    std::fs::write(tree.join("bin/stub"), STUB).unwrap();
    if !symlink_or_skip("stub", &tree.join("bin/bunx")) {
        eprintln!("skip: this host cannot create a symlink for the bunx shape");
        return;
    }
    std::fs::write(tree.join("__tpkg__/manifest.yaml"), manifest.as_bytes()).unwrap();
    let env_image = g.path().join("env.tfs");
    build_limnifs_from_tree(&tree, &env_image);

    let app = write_app_image(g.path());
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let launch = launch_of(
        run(
            &argv(&[
                "tebako-runtime-launcher",
                "--tebako-image",
                &format!("{}:-:/", app.display()),
                "--tebako-entry",
                "bunx",
                "--version",
            ]),
            WRAPPER_RUNTIME_ROOT,
            &env,
        )
        .unwrap(),
    );
    // The link resolves to the interpreter, so the kernel execs the
    // interpreter's bytes and the entry never rides the argv. argv[0] is
    // the ENTRY's name, because a multicall interpreter dispatches on it:
    // `bunx` must run bun's package runner, not `bun` (spec 29 §1).
    assert_eq!(std::fs::read(&launch.program).unwrap(), STUB);
    assert_eq!(launch.argv[0], "bunx");
    assert_eq!(
        launch.argv[1], "--version",
        "the user's args: {:?}",
        launch.argv
    );
    assert_eq!(launch.argv.len(), 2, "{:?}", launch.argv);
}

#[test]
fn an_entrypoint_that_is_a_copy_of_the_interpreter_takes_the_direct_form() {
    // tebako#938: a packaging flow that cannot create a link stages the
    // second name as a copy — upstream's Linux bun zip carries one binary,
    // and the Windows staging path has no symlink. Path identity is false
    // by construction there, so the entry used to take the composition
    // path and the interpreter SPAWNED the copy: ENOENT on POSIX, and on
    // Windows the interpreter read its own PE bytes as a script. Identity
    // is about content, so byte-identical entries take the direct form.
    let g = guard("rt-entry-copy");
    let layout = format!("{}{EXEC_CACHE}", good_layout());
    let manifest = payload_manifest(
        "runtime",
        "provides:\n  \
         provides: [{engine: bun, version: \"1.4.4\", abi_line: \"1\", platform: aarch64-macos}]\n  \
         built_from: {src_sha256: 0000000000000000000000000000000000000000000000000000000000000000, patch_set: base}\n  \
         entrypoints: [{name: bun, path: /bin/stub}, {name: bunx, path: /bin/bunx}]\n  \
         capabilities: {exec: true, read: true, runtime: true}",
    );
    let tree = g.path().join("tree");
    std::fs::create_dir_all(tree.join("bin")).unwrap();
    std::fs::create_dir_all(tree.join("lib/tebako")).unwrap();
    std::fs::create_dir_all(tree.join("__tpkg__")).unwrap();
    std::fs::write(tree.join("lib/tebako/layout.yaml"), layout.as_bytes()).unwrap();
    std::fs::write(tree.join("bin/stub"), STUB).unwrap();
    // The COPY shape: the same bytes under the alias name, no link.
    std::fs::write(tree.join("bin/bunx"), STUB).unwrap();
    std::fs::write(tree.join("__tpkg__/manifest.yaml"), manifest.as_bytes()).unwrap();
    let env_image = g.path().join("env.tfs");
    build_limnifs_from_tree(&tree, &env_image);

    let app = write_app_image(g.path());
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let launch = launch_of(
        run(
            &argv(&[
                "tebako-runtime-launcher",
                "--tebako-image",
                &format!("{}:-:/", app.display()),
                "--tebako-entry",
                "bunx",
                "--version",
            ]),
            WRAPPER_RUNTIME_ROOT,
            &env,
        )
        .unwrap(),
    );
    assert_eq!(
        std::fs::read(&launch.program).unwrap(),
        STUB,
        "the copy is the interpreter, so its bytes are what the kernel execs"
    );
    assert_eq!(
        launch.argv[0], "bunx",
        "argv[0] carries the entry's name: {:?}",
        launch.argv
    );
    assert_eq!(launch.argv[1], "--version");
    assert_eq!(launch.argv.len(), 2, "{:?}", launch.argv);
}

#[test]
fn a_different_entrypoint_that_happens_to_share_a_size_is_not_the_interpreter() {
    // The cheap discriminator must not be the ONLY one: equal size, one
    // byte apart, and the composition path is the right answer.
    let g = guard("rt-entry-copy-differs");
    let layout = format!("{}{EXEC_CACHE}", good_layout());
    let manifest = payload_manifest(
        "runtime",
        "provides:\n  \
         provides: [{engine: bun, version: \"1.4.4\", abi_line: \"1\", platform: aarch64-macos}]\n  \
         built_from: {src_sha256: 0000000000000000000000000000000000000000000000000000000000000000, patch_set: base}\n  \
         entrypoints: [{name: bun, path: /bin/stub}, {name: bunx, path: /bin/bunx}]\n  \
         capabilities: {exec: true, read: true, runtime: true}",
    );
    let tree = g.path().join("tree");
    std::fs::create_dir_all(tree.join("bin")).unwrap();
    std::fs::create_dir_all(tree.join("lib/tebako")).unwrap();
    std::fs::create_dir_all(tree.join("__tpkg__")).unwrap();
    std::fs::write(tree.join("lib/tebako/layout.yaml"), layout.as_bytes()).unwrap();
    std::fs::write(tree.join("bin/stub"), STUB).unwrap();
    let mut near = STUB.to_vec();
    let last = near.len() - 1;
    near[last] ^= 0x01;
    assert_eq!(near.len(), STUB.len(), "the sizes must match");
    std::fs::write(tree.join("bin/bunx"), &near).unwrap();
    std::fs::write(tree.join("__tpkg__/manifest.yaml"), manifest.as_bytes()).unwrap();
    let env_image = g.path().join("env.tfs");
    build_limnifs_from_tree(&tree, &env_image);

    let app = write_app_image(g.path());
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let launch = launch_of(
        run(
            &argv(&[
                "tebako-runtime-launcher",
                "--tebako-image",
                &format!("{}:-:/", app.display()),
                "--tebako-entry",
                "bunx",
                "--version",
            ]),
            WRAPPER_RUNTIME_ROOT,
            &env,
        )
        .unwrap(),
    );
    // Composed, not direct: the entry rides the argv after the program.
    assert_eq!(launch.argv[0], launch.program, "{:?}", launch.argv);
    assert!(
        launch.argv.iter().any(|a| a.contains("bunx")),
        "the entry must ride the argv: {:?}",
        launch.argv
    );
}

#[test]
fn a_link_entry_stays_a_vfs_spelling_under_preload() {
    // Preload is a POSIX mechanism (dyld interpose / LD_PRELOAD); the
    // driver refuses a `visibility: preload` layout on windows with a named
    // 65 — "windows has no interposition API" — which is the right answer
    // there and not what this test is about.
    if cfg!(windows) {
        eprintln!("skip: preload visibility is POSIX-only");
        return;
    }
    let g = guard("rt-entry-link-preload");
    // Node's shape under the PRELOAD mechanism: `bin/npm` is a link to
    // `npm-cli.js`. Materializing the entry would hand the interpreter the
    // target's BYTES at a temp path, so npm's own `../lib/cli.js` would
    // resolve outside the image — the factory's macOS smoke answered
    // "cannot materialize the entrypoint '/__tfs__/bin/npm' … Is a
    // directory" instead (tebako#926). A link entry therefore stays the
    // VFS spelling, which the armed shim serves and whose realpath answers
    // the canonical target.
    let manifest = payload_manifest(
        "runtime",
        "provides:\n  \
         provides: [{engine: node, version: \"24.22.1\", abi_line: \"137\", platform: aarch64-macos}]\n  \
         built_from: {src_sha256: 0000000000000000000000000000000000000000000000000000000000000000, patch_set: base}\n  \
         entrypoints: [{name: node, path: /bin/stub}, {name: npm, path: /bin/npm}]\n  \
         capabilities: {exec: true, read: true, runtime: true}",
    );
    let tree = g.path().join("tree");
    std::fs::create_dir_all(tree.join("bin")).unwrap();
    std::fs::create_dir_all(tree.join("lib/tebako")).unwrap();
    std::fs::create_dir_all(tree.join("lib/node_modules/npm/bin")).unwrap();
    std::fs::create_dir_all(tree.join("__tpkg__")).unwrap();
    std::fs::write(
        tree.join("lib/tebako/layout.yaml"),
        format!("{}{PRELOAD}", good_layout()).as_bytes(),
    )
    .unwrap();
    std::fs::write(
        tree.join("lib/tebako/libtfs_preload.so"),
        b"ELF pretend shim\n",
    )
    .unwrap();
    std::fs::write(tree.join("bin/stub"), STUB).unwrap();
    std::fs::write(
        tree.join("lib/node_modules/npm/bin/npm-cli.js"),
        b"#!/usr/bin/env node\nconsole.log('11.6.2')\n",
    )
    .unwrap();
    if !symlink_or_skip(
        "../lib/node_modules/npm/bin/npm-cli.js",
        &tree.join("bin/npm"),
    ) {
        eprintln!("skip: this host cannot create a symlink for the npm shape");
        return;
    }
    std::fs::write(tree.join("__tpkg__/manifest.yaml"), manifest.as_bytes()).unwrap();
    let env_image = g.path().join("env.tfs");
    build_limnifs_from_tree(&tree, &env_image);

    let app = write_app_image(g.path());
    let mut env = MapEnv::new();
    env.set("TEBAKO_RUNTIME_IMAGE", env_image.display().to_string());

    let launch = launch_of(
        run(
            &argv(&[
                "tebako-runtime-launcher",
                "--tebako-image",
                &format!("{}:-:/", app.display()),
                "--tebako-entry",
                "npm",
                "--version",
            ]),
            WRAPPER_RUNTIME_ROOT,
            &env,
        )
        .unwrap(),
    );
    // The program is the interpreter; the entry rides as the VFS spelling.
    assert_eq!(std::fs::read(&launch.program).unwrap(), STUB);
    let token = launch.argv[1].replace('\\', "/");
    assert!(
        token.ends_with("/bin/npm"),
        "the link entry keeps its VFS spelling: {:?}",
        launch.argv
    );
    assert_eq!(
        launch.argv[2], "--version",
        "the user's args: {:?}",
        launch.argv
    );
}
