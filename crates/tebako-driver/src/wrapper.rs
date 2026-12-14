//! The wrapper-exe driver pattern (spec 29) — the boot-tail the
//! standalone runtime exe (`tebako-runtime-launcher`, the repo's one
//! binary home of the pattern) runs around the SHARED spec-17 boot
//! ([`crate::driver::boot`], byte-identical to the linked pattern):
//!
//! 1. boot the handoff (wire parse → env image + payload mounts → jail
//!    → class-R materialization → child-injection and PATH env) exactly
//!    as the linked driver does — the launcher ABI never learns which
//!    pattern a runtime uses (spec 17 §6);
//! 2. answer `--tebako-extract` driver-side (spec 29 §4: dump the
//!    mounted images to disk, exit 0 — BEFORE any interpreter exec;
//!    the unmodified upstream interpreter knows no tebako options);
//! 3. read the env image's `layout.interpreter` declaration (spec 29
//!    §2 — absent key, malformed value, or a path that does not resolve
//!    inside the env mount are named boot errors, exit 65);
//! 4. honor `layout.visibility` (spec 29 §3): `preload` materializes
//!    only the interpreter's load closure (spec 22 §2.1's walk — the
//!    env image stays MOUNTED, the armed preload shim serves its reads)
//!    and requires the image's `preload_shim` grant; `exec-cache`
//!    materializes through the home-tree-aware exec routing (spec 22
//!    §6/§3.2) and bridges the entry token to its host twin (a
//!    host-plain interpreter cannot read the VFS). A declared mechanism
//!    unusable on this host, or an unknown value, is exit 65 naming the
//!    mechanism and the fact — never a silent fallback. Absent the key,
//!    the locked default order applies (preload on POSIX, exec-cache on
//!    windows) and is journaled;
//! 5. compose the interpreter's argv (spec 29 §1):
//!    `[<interpreter>, <args_default…>, <entry>, <user args…>]` — the
//!    entrypoint's declared `args_default` (spec 03 §2.2, read from the
//!    app payload's own manifest) composes between, so a jar entry
//!    `{path: /app/jing.jar, args_default: ["-jar"]}` launches
//!    `java -jar <entry> <user args…>`.
//!
//! The process layer ([`Launch`]'s consumer, the launcher binary) then
//! execs on POSIX (the interpreter REPLACES the wrapper process) or
//! spawns+waits+propagates on windows — spec 29 §1's process semantics.
//!
//! No per-runtime knowledge lives here (spec 29 §7): the interpreter
//! path, the visibility, and the entrypoint's `args_default` are all
//! authored in the images' own manifests and flowed, never hardcoded.

use tfs::context::context;

use crate::driver::{
    boot, env_var, errno_text, join_mount, mounted_manifest_at, qualify_mount, BootOutcome,
    DriverError, Env,
};
use crate::handoff::Handoff;
use crate::layout::{EntryDelivery, ImageLayout};
use crate::{EX_TEBAKO_IO, EX_TEBAKO_MANIFEST};

/// The wrapper pattern's baked runtime root. Spec 17 §1's "per-platform
/// baked default owned by the runtime factory" is owned by the launcher
/// crate itself for repacked runtimes — the wrapper IS the runtime exe
/// tebako ships, and the env image's `layout.mount_root` is authored to
/// match (spec 18 C3's pair check is unchanged; a mismatch is exit 78).
/// The spelling follows the ecosystem's one namespace convention;
/// `TEBAKO_MOUNT_ROOT` still overrides at boot when the image grants
/// `mount_root_override` (the shared boot owns that flow).
#[cfg(windows)]
pub const WRAPPER_RUNTIME_ROOT: &str = "A:/t";
#[cfg(not(windows))]
pub const WRAPPER_RUNTIME_ROOT: &str = "/__tfs__";

fn manifest(message: impl Into<String>) -> DriverError {
    DriverError::new(EX_TEBAKO_MANIFEST, message.into())
}

fn io(message: impl Into<String>) -> DriverError {
    DriverError::new(EX_TEBAKO_IO, message.into())
}

/// What the process layer is asked to do after a successful wrapper
/// boot (spec 29 §1's process semantics live in the launcher binary).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    /// The interpreter's materialized HOST path — the exec/spawn target
    /// and argv[0] (spec 29 §1: the interpreter stands at index 0).
    pub program: String,
    /// The interpreter's full argv:
    /// `[<program>, <args_default…>, <entry…>, <user args…>]`.
    pub argv: Vec<String>,
}

/// The wrapper boot's directive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootAction {
    /// `--tebako-extract` answered driver-side (spec 29 §4): the mounted
    /// images were dumped to `dest`; the process exits 0 without ever
    /// exec'ing the interpreter. `skipped_symlinks` is the extraction's
    /// own accounting (no backend carries readlink today).
    Extracted {
        dest: String,
        skipped_symlinks: usize,
    },
    /// Exec (POSIX) or spawn+wait+propagate (windows) this interpreter.
    Launch(Launch),
}

/// The kernel-visibility mechanism this boot honors (spec 29 §3) — the
/// set reachable in this build: tier 1 (`preload`, POSIX interposition)
/// and tier 2b (`exec-cache`, the materialized home tree). Tier 2a
/// (`seccomp-notify`) is named-and-refused until it lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mechanism {
    Preload,
    ExecCache,
}

impl Mechanism {
    fn name(self) -> &'static str {
        match self {
            Mechanism::Preload => "preload",
            Mechanism::ExecCache => "exec-cache",
        }
    }
}

/// The visibility decision (spec 29 §3): a declaration is honored or
/// fails closed (never a silent fallback); absent it, the locked default
/// order applies — preload on POSIX (tier 1), exec-cache on windows
/// (tier 2b, the only mechanism with no interposition API) — journaled
/// at boot either way. `preload` needs the image's `preload_shim` grant
/// (schema_minor 2): without the shim the interposition cannot arm and
/// the mounted env image would be invisible to the interpreter.
fn mechanism(layout: &ImageLayout, image: &str) -> Result<Mechanism, DriverError> {
    let declared = layout.visibility.as_deref();
    let mech = match declared {
        Some("preload") => {
            if cfg!(windows) {
                return Err(manifest(
                    "layout.visibility 'preload' is unusable on this host: windows has no interposition API — the factory validates the declaration against the runtime's platform list at press",
                ));
            }
            if layout.preload_shim.is_none() {
                return Err(manifest(format!(
                    "layout.visibility 'preload' but env image '{image}' declares no preload_shim — the interposition cannot arm: ship libtfs-preload in the image or declare exec-cache"
                )));
            }
            Mechanism::Preload
        }
        Some("exec-cache") => Mechanism::ExecCache,
        Some("seccomp-notify") => {
            return Err(manifest(
                "layout.visibility 'seccomp-notify' is not reachable in this driver build (the linux tier-2a surface is unimplemented) — the factory must not declare it for this runtime",
            ));
        }
        Some(other) => {
            return Err(manifest(format!(
                "layout.visibility '{other}' is not a known mechanism (preload | seccomp-notify | exec-cache)"
            )));
        }
        None => {
            if cfg!(windows) {
                Mechanism::ExecCache
            } else if layout.preload_shim.is_some() {
                Mechanism::Preload
            } else {
                // The POSIX default is tier 1 — which the shim grant
                // gates: without it there is no interposition to arm,
                // and a silent tier-2b slide is the forbidden fallback.
                return Err(manifest(format!(
                    "env image '{image}' declares no layout.visibility and no preload_shim — the default mechanism (preload) cannot arm: ship libtfs-preload in the image or declare exec-cache"
                )));
            }
        }
    };
    tebako_log::log!(
        tebako_log::Level::Debug,
        "driver",
        "event=visibility mechanism={} image={} source={}",
        mech.name(),
        image,
        if declared.is_some() {
            "declared"
        } else {
            "default"
        }
    );
    Ok(mech)
}

/// The `--tebako-extract` scan (spec 29 §4): the runtime-side option
/// rides the interpreter's OWN argument position (spec 06 §1) — the
/// args before `--tebako-entry`, never the user's (a post-entry token
/// is the app's argument, exactly as the linked interpreter would parse
/// it). The value is the next token; a bare flag is a named error.
fn extract_dest(h: &Handoff) -> Result<Option<String>, DriverError> {
    let Some(pos) = h
        .interpreter_args
        .iter()
        .position(|a| a == "--tebako-extract")
    else {
        return Ok(None);
    };
    h.interpreter_args
        .get(pos + 1)
        .cloned()
        .map(Some)
        .ok_or_else(|| manifest("--tebako-extract shall name a destination directory"))
}

/// Resolve the declared interpreter to its effective VFS path (spec 29
/// §2): the value is POSIX-absolute in-image on every platform (no
/// drive qualifier, no `..`), joined under the env image's mount (the
/// effective runtime root — drive-qualified by construction), and must
/// resolve inside that mount. Every refusal is exit 65 naming the key
/// or the path and the mount.
fn interpreter_vfs_path(
    layout: &ImageLayout,
    root: &str,
    image: &str,
) -> Result<String, DriverError> {
    let declared = layout.interpreter.as_deref().ok_or_else(|| {
        manifest(format!(
            "env image '{image}' declares no layout.interpreter — the wrapper pattern requires it; a layout block without interpreter is the LINKED pattern"
        ))
    })?;
    let well_formed = declared.len() > 1
        && declared.starts_with('/')
        && !declared
            .split('/')
            .any(|c| c == ".." || c.contains(':') || c.contains('\\'));
    if !well_formed {
        return Err(manifest(format!(
            "layout.interpreter '{declared}' is not a usable in-image path (want POSIX-absolute, no drive qualifier, no '..') — the env image's declaration lies"
        )));
    }
    let vfs = join_mount(root, declared);
    let mut ctx = context().write().unwrap();
    match ctx.open(&vfs, libc::O_RDONLY) {
        Ok(fd) => {
            let _ = ctx.close(fd);
            Ok(vfs)
        }
        Err(e) => Err(manifest(format!(
            "layout.interpreter '{declared}' does not resolve at '{vfs}' inside the env image mounted at '{root}' ({}) — the env image's declaration lies",
            errno_text(e)
        ))),
    }
}

/// The entrypoint's declared `args_default` (spec 03 §2.2), read from
/// the app payload's own manifest — the FIRST `--tebako-image` triple's
/// mount (spec 17 §1's entry base). Composed between the interpreter
/// and the entry (spec 29 §1). The positional-entry form matches the
/// declaration by PATH; a bare `--tebako-entry <name>` (spec 32 §2's
/// spawned-payload child) matches by NAME. No manifest, a non-app
/// payload, no entrypoint declaring the path/name, and the
/// runtime-entrypoint bare form (spec 30 §2 — the tail bypasses the
/// composition for it) all mean an empty list — never an error; a
/// corrupt manifest stays the named 65 it is everywhere (the image
/// lying).
pub(crate) fn args_default(h: &Handoff, runtime_root: &str) -> Result<Vec<String>, DriverError> {
    let (Some(first), Some(entry)) = (h.images.first(), h.entry.as_deref()) else {
        return Ok(Vec::new());
    };
    if entry == "self" {
        return Ok(Vec::new());
    }
    let mount = qualify_mount(&first.mount, runtime_root);
    let Some(manifest_doc) = mounted_manifest_at(&mount)? else {
        return Ok(Vec::new());
    };
    if let tpkg::Provides::App(app) = &manifest_doc.provides {
        if entry.contains('/') {
            let spelled = format!("/{}", entry.trim_start_matches('/'));
            if let Some(ep) = app.entrypoints.iter().find(|ep| ep.path == spelled) {
                return Ok(ep.args_default.clone());
            }
        } else if let Some(ep) = app.entrypoints.iter().find(|ep| ep.name == entry) {
            return Ok(ep.args_default.clone());
        }
    }
    Ok(Vec::new())
}

/// The composition (spec 29 §1): the interpreter at index 0, then the
/// boot's rewritten argv sans the original program name. The boot
/// already composed the entrypoint's declared `args_default` between
/// argv0 and the resolved entry (spec 17 §1, tebako#503 — single
/// owner), so `rest` is `[args_default…, entry resolved, user args…]`
/// in the entry case, the interpreter's own args in the bare/smoke
/// forms, the user args in the interpreter-keyword form (the keyword
/// itself was dropped by the boot).
/// True when two in-image paths name the same file, following links.
///
/// The direct-program form is about identity, not spelling: bun's `bunx`
/// is a LINK to the `bun` binary, so it must take the direct form — the
/// kernel execs the interpreter — while node's `bin/npm` is a link to a
/// shebang script and must compose through the interpreter (tebako#923;
/// #915 for the script side). The engine already owns link resolution
/// (spec 11 §9: the chain follows through the mount router, `ELOOP` at
/// 32 hops), so this asks it rather than walking the chain again.
fn same_image_file(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let mut ctx = context().write().unwrap();
    let (ca, cb) = match (ctx.canonical(a), ctx.canonical(b)) {
        (Ok(ca), Ok(cb)) => (ca, cb),
        _ => return false,
    };
    if ca == cb {
        return true;
    }
    same_content(&mut ctx, &ca, &cb)
}

/// Content identity for a COPY-SHAPED entry (tebako#938).
///
/// A packaging flow that cannot create a link stages the second name as a
/// copy — upstream's Linux bun zip carries one binary, and the Windows
/// staging path has no symlink — so the image holds two independent files
/// for one program. Path identity is false by construction there, and the
/// entry then took the composition path, where the interpreter SPAWNS the
/// copy: the kernel is handed a path inside the image and answers ENOENT
/// on POSIX, while on Windows the interpreter reads the PE bytes as a
/// script (`MZx\x01…`, "Expected ";" but found """).
///
/// The direct form is about identity, not spelling, so the bits decide:
/// equal size first (the cheap discriminator), then a chunked comparison
/// through the engine's own reader — nothing is materialized to answer it,
/// and it runs once per boot, only for an entry that is neither the
/// interpreter's own path nor a link to it.
fn same_content(ctx: &mut tfs::context::FsContext, a: &str, b: &str) -> bool {
    use tfs::backend::EntryType;
    let (Ok(sa), Ok(sb)) = (ctx.stat(a), ctx.stat(b)) else {
        return false;
    };
    if sa.entry_type != EntryType::File || sb.entry_type != EntryType::File {
        return false;
    }
    if sa.size != sb.size || sa.size <= 0 {
        return false;
    }
    let (Ok(fa), Ok(fb)) = (ctx.open(a, libc::O_RDONLY), ctx.open(b, libc::O_RDONLY)) else {
        return false;
    };
    let mut bufa = vec![0u8; 64 * 1024];
    let mut bufb = vec![0u8; 64 * 1024];
    let mut equal = true;
    loop {
        let (na, nb) = match (ctx.read(fa, &mut bufa), ctx.read(fb, &mut bufb)) {
            (Ok(na), Ok(nb)) => (na, nb),
            _ => {
                equal = false;
                break;
            }
        };
        if na != nb || bufa[..na] != bufb[..nb] {
            equal = false;
            break;
        }
        if na == 0 {
            break;
        }
    }
    let _ = ctx.close(fa);
    let _ = ctx.close(fb);
    if equal && std::env::var_os("TEBAKO_DEBUG_TFS").is_some() {
        eprintln!("[driver] entry identity by content: {a} == {b}");
    }
    equal
}

fn compose(program: String, outcome: &BootOutcome) -> Launch {
    let rest = outcome.argv.get(1..).unwrap_or(&[]);
    let mut argv = Vec::with_capacity(1 + rest.len());
    argv.push(program.clone());
    argv.extend(rest.iter().cloned());
    Launch { program, argv }
}

/// Materialize the interpreter per the mechanism (spec 29 §3 → the
/// spec-22 machinery, reused): `preload` walks only the exe's load
/// closure (the mounted env image serves everything else through the
/// armed shim); `exec-cache` routes through the home-tree decision (a
/// home-annotated mount extracts whole, anything else answers the
/// closure mirror). The trace op names the process semantics (exec on
/// POSIX, spawn on windows — spec 22 §2's op split).
fn materialize(vfs: &str, mech: Mechanism, root: &str) -> Result<String, DriverError> {
    let result = {
        let mut ctx = context().write().unwrap();
        match mech {
            Mechanism::Preload => ctx.dlmap2file(vfs),
            Mechanism::ExecCache if cfg!(windows) => ctx.exec_materialize_for_spawn(vfs),
            Mechanism::ExecCache => ctx.exec_materialize(vfs),
        }
    };
    result
        .map(|c| c.to_string_lossy().into_owned())
        .map_err(|e| {
            if e == libc::ENOENT {
                manifest(format!(
                    "the interpreter at '{vfs}' does not resolve inside the env image mounted at '{root}' ({})",
                    errno_text(e)
                ))
            } else {
                io(format!(
                    "cannot materialize the interpreter '{vfs}' (mechanism {}): {}",
                    mech.name(),
                    errno_text(e)
                ))
            }
        })
}

/// The entry token under `exec-cache` (spec 29 §3's host-plain child):
/// the interpreter cannot read the VFS, so an entry inside this boot's
/// mounts is bridged to its materialized host twin (the exec routing —
/// a home mount answers whole-tree, an app-kind mount's file operand
/// carries its spec 22 §3 Rule E5 parent subtree, anything else the
/// file plus its closure or Rule E4 siblings). The `exec` DELIVERY
/// under `preload` bridges through the SAME routing: a raw-syscall
/// entry reader (tebako#1243) resolves its subdirectory imports against
/// the twin's tree, so the twin's tree must carry the entry's whole
/// parent subtree, not Rule E4's sibling files alone (tebako#1247). An
/// entry outside the mounts
/// passes through verbatim — it belongs to the interpreter's own
/// startup (spec 17 §1) and answers with its own honest error (the
/// spec 22 §3.2 argv bridge's discipline: never a silent rewrite of
/// host tokens). Under `preload` with the default `read` delivery the
/// armed shim serves the VFS spelling
/// — no bridge. `entry_index` is the entry's position in
/// `launch.argv` (after program + defaults) in the entry case.
fn bridge_entry(
    launch: &mut Launch,
    mech: Mechanism,
    entry_index: Option<usize>,
    delivery: EntryDelivery,
) -> Result<(), DriverError> {
    let Some(index) = entry_index else {
        return Ok(());
    };
    // The entry's DELIVERY is the runtime's declaration, not a guess about
    // the file (spec 29 §3, schema_minor 5). `read` keeps the VFS
    // spelling, so the interpreter opens the entry through the shim and
    // every relative include the program performs resolves INSIDE the
    // image — the node factory's `npm` entry is a 54-byte script whose
    // whole body is `require('../lib/cli.js')`, and a twin put it in an
    // empty directory where that require could not resolve. `exec`
    // materializes the twin, which is what a runtime whose file-runner
    // spawn-execs its entry needs, because the spawned shebang would
    // otherwise resolve through the kernel's PATH (tebako#831) — and
    // equally what a runtime whose interpreter READS its entry through
    // raw syscalls needs, since an inline openat(2) traverses no libc
    // symbol the preload can interpose (tebako#1243: bun ≥ 1.4, gnu and
    // musl alike).
    if delivery == EntryDelivery::Read && mech == Mechanism::Preload {
        return Ok(());
    }
    // tebako#831: under PRELOAD the ENTRY token bridges to its host
    // twin too (dlmap2file preserves the image's perms — an
    // interpreted entry stays 0644, i.e. data). Interpreters
    // heuristic over their script argument — exec-bit probes,
    // spawn-first file runners, shebang re-execs — and a VFS path
    // reaches those heuristics through the shim's answers: bun 1.4's
    // runner spawn-execs a VFS script, the shim's exec interposition
    // materializes it with the exec bit FORCED, and the shebang then
    // resolves through the KERNEL's env — the host PATH (a hostile
    // `bun` first on PATH wins; none present means `env: bun: No such
    // file or directory`; a not-found interpreter falls back to
    // in-process reading, masking the whole failure as a false pass).
    // A 0644 host twin is what every interpreter treats as plain
    // input — the same shape the exec-cache mechanism has always
    // handed its interpreters. Template tokens (spec 33 §3) stay VFS
    // under preload: the interpreter reads them through the shim by
    // design, and they are never spawn heuristics' subject.
    if mech == Mechanism::Preload {
        let Some(token) = launch.argv.get(index).cloned() else {
            return Ok(());
        };
        // A LINK entry is not a file to materialize. Node's `bin/npm` is a
        // link to `npm-cli.js`, and a twin carries the target's BYTES at a
        // temp path — so the script's own relative requires (`../lib/cli.js`)
        // would resolve outside the image, which is the very failure the
        // link reader and the composition were fixed for (tebako#926).
        // A VFS spelling is what the interpreter reads through the shim,
        // and there the link resolves: realpath answers the canonical
        // target, which is what node's module resolution asks for.
        if matches!(
            context().read().unwrap().stat(&token),
            Ok(st) if st.entry_type == tfs::backend::EntryType::Symlink
        ) {
            return Ok(());
        }
        if !context().read().unwrap().path_is_embedded(&token) {
            return Ok(());
        }
        // tebako#1247: the twin rides the EXEC routing (the same surface
        // the exec-cache arm bridges through), never the bare Class L
        // closure walk — a raw-syscall entry reader (tebako#1243: bun's
        // inline openat(2) traverses no libc symbol) resolves its
        // RELATIVE imports against the twin's tree, so an app-kind
        // mount's file operand carries Rule E5's recursive parent
        // subtree (a `./lib/x.ts` import lands beside the twin) and a
        // home-annotated mount answers whole-tree. The bare dlmap2file
        // answer — the twin plus Rule E4's non-recursive sibling files —
        // left the subdirectory image-only and the interpreter answered
        // its own opaque "Module not found".
        let host = {
            let mut ctx = context().write().unwrap();
            ctx.exec_materialize(&token)
        };
        launch.argv[index] = host
            .map(|c| c.to_string_lossy().into_owned())
            .map_err(|e| {
                if e == libc::ENOENT {
                    manifest(format!(
                        "the entrypoint '{token}' does not resolve inside the mounted tree"
                    ))
                } else {
                    io(format!(
                        "cannot materialize the entrypoint '{token}' for the preloaded interpreter: {}",
                        errno_text(e)
                    ))
                }
            })?;
        return Ok(());
    }
    bridge_token(launch, mech, index)
}

/// The per-token bridge (spec 29 §3, extended by spec 33 §3): index
/// `index` of `launch.argv`, when an embedded (VFS) path, is
/// materialized to its host twin under exec-cache — the entry itself,
/// and the runtime-on-runtime composition template's tokens (the jar
/// lives in the DEPENDING runtime's image). Non-embedded tokens pass
/// verbatim.
fn bridge_token(launch: &mut Launch, mech: Mechanism, index: usize) -> Result<(), DriverError> {
    if mech != Mechanism::ExecCache {
        return Ok(());
    }
    let Some(token) = launch.argv.get(index).cloned() else {
        return Ok(());
    };
    if !context().read().unwrap().path_is_embedded(&token) {
        return Ok(());
    }
    let host = {
        let mut ctx = context().write().unwrap();
        if cfg!(windows) {
            ctx.exec_materialize_for_spawn(&token)
        } else {
            ctx.exec_materialize(&token)
        }
    };
    launch.argv[index] = host
        .map(|c| c.to_string_lossy().into_owned())
        .map_err(|e| {
            if e == libc::ENOENT {
                manifest(format!(
                    "the entrypoint '{token}' does not resolve inside the mounted tree"
                ))
            } else {
                io(format!(
                    "cannot materialize the entrypoint '{token}' for the host-plain interpreter: {}",
                    errno_text(e)
                ))
            }
        })?;
    Ok(())
}

/// The compound template token's bridge (spec 33 §3): a token EMBEDDING
/// the depending mount inside a larger argument (`-D…home={mount}`,
/// `--module-path={mount}/…`) cannot ride the per-token path bridge —
/// the token is not a path. Under exec-cache the mount's materialized
/// home-tree root splices in place of the VFS spelling: the host-plain
/// owner reads the home arbitrarily, so the whole tree is the honest
/// unit and the depending image must carry the home annotation
/// (`identity.annotations.home`, spec 22 §3 — the shipped `java_home`
/// spelling reads as its alias) — an unannotated image
/// answers the per-file closure walk, which cannot serve those reads, so
/// the boot refuses by name (65) instead of handing the owner a partial
/// home. Tokens not addressing the mount never reach here.
fn bridge_template_compound(
    launch: &mut Launch,
    mech: Mechanism,
    index: usize,
    mount: &str,
) -> Result<(), DriverError> {
    if mech != Mechanism::ExecCache {
        return Ok(());
    }
    let Some(token) = launch.argv.get(index).cloned() else {
        return Ok(());
    };
    let host = {
        let mut ctx = context().write().unwrap();
        if cfg!(windows) {
            ctx.exec_materialize_for_spawn(mount)
        } else {
            ctx.exec_materialize(mount)
        }
    };
    let host = host
        .map(|c| c.to_string_lossy().into_owned())
        .map_err(|e| {
            manifest(format!(
                "on_runtime.argv_template token '{token}' embeds the depending runtime's mount '{mount}' but the image does not materialize as a home tree ({}) — the depending image must carry identity.annotations.home (or the legacy java_home spelling) marking its root a tool home; a per-file closure cannot serve the host-plain owner's reads",
                errno_text(e)
            ))
        })?;
    launch.argv[index] = token.replace(mount, &host);
    Ok(())
}

/// The wrapper boot (spec 29): the shared spec-17 boot, then the
/// boot-tail above. `argv` is the process argv with argv[0] at index 0;
/// `runtime_root` is the launcher's baked root ([`WRAPPER_RUNTIME_ROOT`]
/// — overridable via `TEBAKO_MOUNT_ROOT` when the image grants it);
/// `env` is the process environment. Any failure unmounts everything
/// (the shared boot's rule — extended to the wrapper's own tail: a
/// refused interpreter declaration or visibility never leaves a partial
/// mount behind either) and carries the loader's named exit code.
pub fn run(argv: &[String], runtime_root: &str, env: &dyn Env) -> Result<BootAction, DriverError> {
    let h = Handoff::parse(argv)?;
    let outcome = boot(argv, runtime_root, env)?;
    match tail(&h, &outcome, env) {
        Ok(action) => Ok(action),
        Err(e) => {
            context().write().unwrap().unmount();
            Err(e)
        }
    }
}

/// The FIRST payload image's own entrypoint declaration of a bare name
/// (spec 32 §2's wrapper case): the spawned-payload child leads its
/// triples with the provider's image, and the provider's App manifest
/// owns the bare name. `Ok(None)` on every gap (no image, no manifest,
/// not an app, no such name) — the caller's runtime-entrypoint fallback
/// (spec 30 §2); the shared boot already refused a name NEITHER surface
/// declares, and verified the declared path exists.
fn payload_entrypoint(
    h: &Handoff,
    runtime_root: &str,
    name: &str,
) -> Result<Option<tpkg::Entrypoint>, DriverError> {
    let Some(first) = h.images.first() else {
        return Ok(None);
    };
    let mount = qualify_mount(&first.mount, runtime_root);
    let Some(manifest_doc) = mounted_manifest_at(&mount)? else {
        return Ok(None);
    };
    let tpkg::Provides::App(app) = &manifest_doc.provides else {
        return Ok(None);
    };
    Ok(app.entrypoints.iter().find(|e| e.name == name).cloned())
}

/// The env image's own runtime entrypoint declaration (spec 30 §2's
/// wrapper case): the bare-name lookup against `runtimeProvides.
/// entrypoints`. The shared boot already refused an undeclared name
/// with a named 65 before this tail runs — a miss here is the same
/// refusal, kept defensive (the tail must never guess around a
/// declaration gap).
fn runtime_entrypoint(runtime_root: &str, name: &str) -> Result<tpkg::Entrypoint, DriverError> {
    let manifest_doc = mounted_manifest_at(runtime_root)?.ok_or_else(|| {
        manifest(format!(
            "--tebako-entry '{name}' names a runtime entrypoint but no env image is mounted (TEBAKO_RUNTIME_IMAGE unset)"
        ))
    })?;
    let tpkg::Provides::Runtime(runtime) = &manifest_doc.provides else {
        return Err(manifest(format!(
            "--tebako-entry '{name}' names a runtime entrypoint but the image mounted at '{runtime_root}' is not a runtime payload"
        )));
    };
    runtime
        .entrypoints
        .iter()
        .find(|e| e.name == name)
        .cloned()
        .ok_or_else(|| {
            let declared = runtime
                .entrypoints
                .iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            manifest(format!(
                "--tebako-entry '{name}': the env image declares no runtime entrypoint of that name (declared: {declared})"
            ))
        })
}

/// The boot-tail proper (everything after the shared boot): extract,
/// interpreter declaration, visibility, materialization, composition.
/// Split from [`run`] so the unmount-on-failure rule lives in exactly
/// one place.
fn tail(h: &Handoff, outcome: &BootOutcome, env: &dyn Env) -> Result<BootAction, DriverError> {
    // `--tebako-extract` is answered BEFORE the interpreter is executed
    // (spec 29 §4) — including before its declaration is consulted.
    if let Some(dest) = extract_dest(h)? {
        let skipped = context()
            .write()
            .unwrap()
            .extract_all(std::path::Path::new(&dest))
            .map_err(|e| {
                if e == libc::ENODEV {
                    manifest("--tebako-extract with no images mounted — nothing to dump")
                } else {
                    io(format!(
                        "--tebako-extract: cannot dump the mounted images to '{dest}': {}",
                        errno_text(e)
                    ))
                }
            })?;
        return Ok(BootAction::Extracted {
            dest,
            skipped_symlinks: skipped,
        });
    }
    let layout = outcome.layout.clone().ok_or_else(|| {
        manifest(
            "layout.interpreter cannot resolve: no env image mounted (TEBAKO_RUNTIME_IMAGE unset) — the wrapper pattern's interpreter lives in the env image",
        )
    })?;
    let image = env_var(env, "TEBAKO_RUNTIME_IMAGE").unwrap_or_else(|| "-".to_string());
    let vfs = interpreter_vfs_path(&layout, &outcome.runtime_root, &image)?;
    let mech = mechanism(&layout, &image)?;
    // spec 30 §2's wrapper case: a bare entry name (never a path, never
    // the reserved `self` keyword) names the env image's OWN runtime
    // entrypoint — the spawned-runtime child execs the materialized
    // program DIRECTLY with the declaration's args_default between the
    // program and the user args, bypassing the layout.interpreter
    // default and the boot's resolved-entry token entirely (the
    // declaration is the single owner; the linked pattern's boot arm
    // already composed the same resolution for the in-process case).
    //
    // That direct form is the INTERPRETER's own case and only that one:
    // an entrypoint whose resolved path is the layout.interpreter (the
    // bare `node` / `java` keyword) is the program this wrapper exists
    // to start. Every other declared entrypoint is a program the
    // INTERPRETER runs — npm, npx and corepack are shebang scripts, not
    // executables the kernel can start — and spec 07 §10 composes them
    // as `[interpreter, args_default…, entry, args…]`. Falling through
    // is that composition: the boot already resolved the entry against
    // this image and composed the declaration's args_default.
    // spec 32 §2: the name the FIRST payload image's own App manifest
    // declares is NOT this case — the spawned-payload child's entry is
    // an in-image script the INTERPRETER runs, so it falls through to
    // the composition below (the boot already resolved it against the
    // provider's image and composed the declaration's args_default).
    // spec 33 §3: on a runtime-on-runtime boot there is NO
    // direct-program form — the boot already resolved the bare name
    // against the DEPENDING runtime's entrypoints and composed it
    // through the template; the owner's own entrypoints stay spawn-only.
    if outcome.on_runtime.is_none() {
        if let Some(name) = h.entry.as_deref() {
            if !name.contains('/')
                && name != "self"
                && payload_entrypoint(h, &outcome.runtime_root, name)?.is_none()
            {
                let ep = runtime_entrypoint(&outcome.runtime_root, name)?;
                if same_image_file(&join_mount(&outcome.runtime_root, &ep.path), &vfs) {
                    let program = materialize(&vfs, mech, &outcome.runtime_root)?;
                    let mut argv =
                        Vec::with_capacity(1 + ep.args_default.len() + h.user_args.len());
                    // argv[0] for an ALIAS is the entry's name: a
                    // multicall interpreter dispatches on it (`bunx` runs
                    // bun's package runner, spec 29 §1's identity form).
                    // The interpreter's OWN entrypoint keeps the program
                    // path, because argv[0] is load-bearing for runtimes
                    // that resolve their installation from it (CPython's
                    // getpath) and the name adds nothing there.
                    let own_name = vfs.rsplit('/').next().unwrap_or(vfs.as_str());
                    if ep.name == own_name {
                        argv.push(program.clone());
                    } else {
                        argv.push(ep.name.clone());
                    }
                    argv.extend(ep.args_default.iter().cloned());
                    argv.extend(h.user_args.iter().cloned());
                    return Ok(BootAction::Launch(Launch { program, argv }));
                }
                // A declared entrypoint that is not the interpreter is a
                // program the interpreter runs: fall through, where the
                // boot's composition already carries it.
            }
        }
    }
    let program = materialize(&vfs, mech, &outcome.runtime_root)?;
    let mut launch = compose(program, outcome);
    // spec 33 §3: the composition template's VFS tokens bridge to their
    // host twins under exec-cache exactly like the entry — the jar lives
    // in the DEPENDING runtime's image, and the host-plain owner cannot
    // read the VFS. A token EMBEDDING the mount in a larger argument
    // (`-D…home={mount}`, `--module-path={mount}/…`) splices the mount's
    // materialized home-tree root instead.
    if let Some(meta) = &outcome.on_runtime {
        for index in 1..=meta.template_len {
            let Some(token) = launch.argv.get(index).cloned() else {
                continue;
            };
            let path_form = token == meta.mount || token.starts_with(&format!("{}/", meta.mount));
            if token.contains(&meta.mount) && !path_form {
                bridge_template_compound(&mut launch, mech, index, &meta.mount)?;
            } else {
                bridge_token(&mut launch, mech, index)?;
            }
        }
    }
    bridge_entry(
        &mut launch,
        mech,
        outcome.entry_index,
        layout.entry_delivery,
    )?;
    Ok(BootAction::Launch(launch))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout_view(interpreter: Option<&str>, visibility: Option<&str>, shim: bool) -> ImageLayout {
        ImageLayout {
            schema_version: 1,
            era: 2,
            image_layout: 1,
            mount_root: "/__tfs__".to_string(),
            interpreter_api_version: "21".to_string(),
            mount_root_override: false,
            preload_shim: shim.then(|| "lib/tebako/libtfs_preload.so".to_string()),
            runtime_dll: None,
            interpreter: interpreter.map(str::to_string),
            visibility: visibility.map(str::to_string),
            // The preload+link cases this suite already carries are the
            // `read` shape; the exec arm is exercised by the factory's bun
            // smoke, which is the runtime that needs it (tebako#831).
            entry_delivery: EntryDelivery::Read,
        }
    }

    #[test]
    fn declared_mechanisms_are_honored_or_refused_by_name() {
        // exec-cache: universal, no shim needed
        assert_eq!(
            mechanism(
                &layout_view(Some("/bin/java"), Some("exec-cache"), false),
                "/e.tfs"
            )
            .unwrap(),
            Mechanism::ExecCache
        );
        // an unknown value is a named 65 naming the key's value
        let err = mechanism(
            &layout_view(Some("/bin/java"), Some("fuse"), false),
            "/e.tfs",
        )
        .unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{err}");
        assert!(err.message.contains("'fuse'"), "{err}");
        assert!(err.message.contains("layout.visibility"), "{err}");
        // seccomp-notify is named-and-refused until the tier-2a surface lands
        let err = mechanism(
            &layout_view(Some("/bin/java"), Some("seccomp-notify"), false),
            "/e.tfs",
        )
        .unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{err}");
        assert!(err.message.contains("seccomp-notify"), "{err}");
    }

    #[cfg(not(windows))]
    #[test]
    fn preload_requires_the_shim_grant() {
        // declared preload + the shim declared → honored
        assert_eq!(
            mechanism(
                &layout_view(Some("/bin/java"), Some("preload"), true),
                "/e.tfs"
            )
            .unwrap(),
            Mechanism::Preload
        );
        // declared preload without the shim → 65 naming mechanism + fact
        let err = mechanism(
            &layout_view(Some("/bin/java"), Some("preload"), false),
            "/e.tfs",
        )
        .unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{err}");
        assert!(err.message.contains("preload"), "{err}");
        assert!(err.message.contains("preload_shim"), "{err}");
        // the POSIX default needs the grant too — never a silent slide
        // to tier 2b (spec 29 §3's no-silent-fallback law)
        let err = mechanism(&layout_view(Some("/bin/java"), None, false), "/e.tfs").unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{err}");
        assert!(err.message.contains("preload_shim"), "{err}");
        // …and takes tier 1 when the image delivers the shim
        assert_eq!(
            mechanism(&layout_view(Some("/bin/java"), None, true), "/e.tfs").unwrap(),
            Mechanism::Preload
        );
    }

    #[test]
    fn the_interpreter_declaration_is_form_checked() {
        let l = layout_view(Some("bin/java"), None, false);
        let err = interpreter_vfs_path(&l, "/__tfs__", "/e.tfs").unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{err}");
        assert!(err.message.contains("layout.interpreter"), "{err}");
        assert!(err.message.contains("bin/java"), "{err}");
        for bad in ["/", "/../x", "/a/../../b", "/C:/x", "/a\\b"] {
            let l = layout_view(Some(bad), None, false);
            let err = interpreter_vfs_path(&l, "/__tfs__", "/e.tfs").unwrap_err();
            assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{bad}: {err}");
        }
    }

    #[test]
    fn the_absent_interpreter_key_is_named() {
        let l = layout_view(None, None, false);
        let err = interpreter_vfs_path(&l, "/__tfs__", "/e.tfs").unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{err}");
        assert!(err.message.contains("layout.interpreter"), "{err}");
        assert!(err.message.contains("LINKED"), "{err}");
    }

    #[test]
    fn compose_puts_the_interpreter_at_index_zero() {
        // the boot's rewritten argv already carries the entrypoint's
        // args_default between argv0 and the entry (spec 17 §1,
        // tebako#503) — compose only swaps in the interpreter program
        let outcome = BootOutcome {
            argv: vec![
                "wrapper".to_string(),
                "-jar".to_string(),
                "/bin/app".to_string(),
                "-x".to_string(),
            ],
            layout: None,
            runtime_root: "/__tfs__".to_string(),
            on_runtime: None,
            entry_index: None,
            preload_shim_host: None,
        };
        let launch = compose("/cache/java".to_string(), &outcome);
        assert_eq!(launch.program, "/cache/java");
        assert_eq!(launch.argv, vec!["/cache/java", "-jar", "/bin/app", "-x"]);
        // no defaults, no entry (the bare form): the interpreter's own args
        let outcome = BootOutcome {
            argv: vec!["wrapper".to_string(), "--version".to_string()],
            layout: None,
            runtime_root: "/__tfs__".to_string(),
            on_runtime: None,
            entry_index: None,
            preload_shim_host: None,
        };
        let launch = compose("/cache/java".to_string(), &outcome);
        assert_eq!(launch.argv, vec!["/cache/java", "--version"]);
    }

    #[test]
    fn extract_scans_the_interpreters_own_args_only() {
        let h = Handoff {
            interpreter_args: vec!["--tebako-extract".to_string(), "dest".to_string()],
            ..Handoff::default()
        };
        assert_eq!(extract_dest(&h).unwrap().as_deref(), Some("dest"));
        // a post-entry token is the app's argument — never answered here
        let h = Handoff {
            entry: Some("/bin/app".to_string()),
            user_args: vec!["--tebako-extract".to_string(), "dest".to_string()],
            ..Handoff::default()
        };
        assert_eq!(extract_dest(&h).unwrap(), None);
        // a bare flag is a named error
        let h = Handoff {
            interpreter_args: vec!["--tebako-extract".to_string()],
            ..Handoff::default()
        };
        let err = extract_dest(&h).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_MANIFEST, "{err}");
    }
}
