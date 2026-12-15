//! The runtime-import export-surface gate (tebako#1247).
//!
//! The preload shim is only as complete as the libc symbols it exports:
//! an imported file-API symbol the shim does not interpose is a silent
//! escape (the tebako#1247 `readlinkat` class — bun imported it while the
//! shim exported `readlink` only). This gate derives the shim's Linux
//! export surface straight from the crate (`#[no_mangle]` /
//! `#[cfg_attr(..., no_mangle)]` definitions in `sys/mod.rs` + `lib.rs`,
//! evaluated per libc, unioned with the exe-shape keep list
//! `exe-shape-symbols.txt`) and diffs it against the REAL `nm -D`
//! listings of every wrapper-exe runtime binary in
//! `tests/fixtures/runtime-imports/` (provenance + regeneration:
//! `ci/runtime-import-fixtures.sh`).
//!
//! Scope of the diff: the **path-naming file-API family** — libc entry
//! points whose arguments name a filesystem path (directly or through a
//! `*at` dirfd pair), the directory-stream and descriptor-metadata twins
//! of those operations, and `syscall` (a raw syscall caller bypasses
//! userland interposition by construction). Buffer I/O on already-routed
//! descriptors (`read`/`write`/`lseek`/`mmap`/`close`/`dup`/`fcntl`),
//! buffered stdio, and class-L loader calls (`dlopen`/`dlerror`) are
//! owned by their own contracts (spec 22 §2, §3.6) and are not part of
//! this diff.
//!
//! A gap is a named failure. A gap that is harmless (or documented as
//! deliberately not interposed) is recorded in the fixture's
//! `<fixture>.allowlist` with its reason; a real-risk gap is tracked by
//! an issue and the allowlist entry names it. Stale allowlist entries
//! fail too, so the list cannot rot once a symbol is exported.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const FIXTURES_DIR: &str = "tests/fixtures/runtime-imports";

/// The path-naming file-API candidate family. Anything here that a
/// wrapper-exe runtime imports and the preload does not export is a
/// gate finding.
const FILE_API_SYMBOLS: &[&str] = &[
    "__fxstat",
    "__fxstat64",
    "__fxstatat",
    "__fxstatat64",
    "__lxstat",
    "__lxstat64",
    "__open64_2",
    "__open_2",
    "__openat64_2",
    "__openat_2",
    "__realpath_chk",
    "__xstat",
    "__xstat64",
    "access",
    "canonicalize_file_name",
    "chdir",
    "chmod",
    "chown",
    "closedir",
    "creat",
    "creat64",
    "dirfd",
    "eaccess",
    "euidaccess",
    "faccessat",
    "faccessat2",
    "fchdir",
    "fchmod",
    "fchmodat",
    "fchown",
    "fchownat",
    "fdopendir",
    "fopen",
    "fopen64",
    "freopen",
    "freopen64",
    "fstat",
    "fstat64",
    "fstatat",
    "fstatat64",
    "fstatfs",
    "fstatfs64",
    "fstatvfs",
    "fstatvfs64",
    "ftruncate",
    "ftruncate64",
    "futimens",
    "getcwd",
    "getdents",
    "getdents64",
    "glob",
    "glob64",
    "lchown",
    "link",
    "linkat",
    "lpathconf",
    "lstat",
    "lstat64",
    "mkdir",
    "mkdirat",
    "mkfifo",
    "mkfifoat",
    "mknod",
    "mknodat",
    "mount",
    "nftw",
    "nftw64",
    "open",
    "open64",
    "open_by_handle_at",
    "openat",
    "openat2",
    "openat64",
    "opendir",
    "pathconf",
    "readdir",
    "readdir64",
    "readdir_r",
    "readlink",
    "readlinkat",
    "realpath",
    "rename",
    "renameat",
    "renameat2",
    "rewinddir",
    "rmdir",
    "scandir",
    "scandir64",
    "seekdir",
    "stat",
    "stat64",
    "statfs",
    "statfs64",
    "statvfs",
    "statvfs64",
    "statx",
    "symlink",
    "symlinkat",
    "syscall",
    "telldir",
    "truncate",
    "truncate64",
    "umount",
    "umount2",
    "unlink",
    "unlinkat",
    "utime",
    "utimensat",
    "utimes",
];

#[derive(Clone, Copy)]
enum Libc {
    Gnu,
    Musl,
}

impl Libc {
    fn target_env(self) -> &'static str {
        match self {
            Libc::Gnu => "gnu",
            Libc::Musl => "musl",
        }
    }
}

struct TargetEnv {
    libc: Libc,
}

impl TargetEnv {
    fn cfg_true(&self, expr: &str) -> bool {
        let expr = expr.trim();
        if let Some(inner) = expr.strip_prefix("all(").and_then(|s| s.strip_suffix(')')) {
            return split_top_level(inner).iter().all(|e| self.cfg_true(e));
        }
        if let Some(inner) = expr.strip_prefix("any(").and_then(|s| s.strip_suffix(')')) {
            return split_top_level(inner).iter().any(|e| self.cfg_true(e));
        }
        if let Some(inner) = expr.strip_prefix("not(").and_then(|s| s.strip_suffix(')')) {
            return !self.cfg_true(inner);
        }
        if expr == "unix" || expr == "linux" {
            return true;
        }
        let Some((key, value)) = expr.split_once('=') else {
            // Bare cfg identifier: not one this crate evaluates true.
            return false;
        };
        let key = key.trim();
        let value = value.trim().trim_matches('"');
        match key {
            "target_os" => value == "linux",
            "target_env" => value == self.libc.target_env(),
            "target_pointer_width" => value == "64",
            "target_arch" => value == "x86_64",
            // The gate evaluates the injected shim (the library
            // constructor is live, the exe-shape staticlib cfg is not).
            "feature" => false,
            _ => false,
        }
    }

    /// True when the attribute list both requests `no_mangle` and its
    /// `cfg` gates hold for this libc.
    fn exported_by(&self, attrs: &[String]) -> bool {
        let mut no_mangle = false;
        let mut gates_hold = true;
        for attr in attrs {
            let a = attr.trim();
            if a == "#[no_mangle]" {
                no_mangle = true;
            } else if let Some(inner) = a.strip_prefix("#[cfg(").and_then(|s| s.strip_suffix(")]"))
            {
                gates_hold &= self.cfg_true(inner);
            } else if let Some(inner) = a
                .strip_prefix("#[cfg_attr(")
                .and_then(|s| s.strip_suffix(")]"))
            {
                let parts = split_top_level(inner);
                if let Some((cond, rest)) = parts.split_first() {
                    if self.cfg_true(cond) && rest.iter().any(|r| r.trim() == "no_mangle") {
                        no_mangle = true;
                    }
                }
            }
        }
        no_mangle && gates_hold
    }
}

fn split_top_level(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    let tail = s[start..].trim();
    if !tail.is_empty() {
        out.push(tail);
    }
    out
}

fn source_exports(path: &Path, env: &TargetEnv) -> BTreeSet<String> {
    let src =
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let mut out = BTreeSet::new();
    let mut attrs: Vec<String> = Vec::new();
    for raw in src.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        if line.starts_with("#[") {
            attrs.push(line.to_string());
            continue;
        }
        if line.contains("extern \"C\"") && line.contains("fn ") {
            let name = line
                .split("fn ")
                .nth(1)
                .and_then(|rest| rest.split(['(', '<']).next())
                .map(str::trim)
                .unwrap_or("");
            if !name.is_empty() && env.exported_by(&attrs) {
                out.insert(name.to_string());
            }
        }
        attrs.clear();
    }
    out
}

/// The one authoritative Linux shim export surface for a libc: every
/// Linux `no_mangle` definition in the crate's two definition owners,
/// unioned with the exe-shape keep list (the crate's second export form;
/// `gnu-only` entries drop on musl exactly as the link-unit stager does).
fn derived_surface(manifest_dir: &Path, libc: Libc) -> BTreeSet<String> {
    let env = TargetEnv { libc };
    let mut surface = source_exports(&manifest_dir.join("src/sys/mod.rs"), &env);
    surface.extend(source_exports(&manifest_dir.join("src/lib.rs"), &env));
    let keep = std::fs::read_to_string(manifest_dir.join("exe-shape-symbols.txt"))
        .expect("read exe-shape-symbols.txt");
    for line in keep.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if matches!(libc, Libc::Musl) && line.contains("gnu-only") {
            continue;
        }
        if let Some(sym) = line.split_whitespace().next() {
            surface.insert(sym.to_string());
        }
    }
    surface
}

fn fixture_imports(path: &Path) -> BTreeSet<String> {
    let txt =
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let mut out = BTreeSet::new();
    for line in txt.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let token = line.split_whitespace().next().unwrap_or("");
        // glibc listings carry the version suffix (`open@GLIBC_2.2.5`);
        // the interposed definition is the unversioned spelling.
        let name = token.split('@').next().unwrap_or("");
        if !name.is_empty() {
            out.insert(name.to_string());
        }
    }
    out
}

fn fixture_allowlist(path: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if !path.exists() {
        return out;
    }
    let txt =
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    for (lineno, raw) in txt.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let split = line
            .split_once('\t')
            .or_else(|| line.split_once("  "))
            .or_else(|| line.split_once(' '));
        let Some((sym, reason)) = split else {
            panic!(
                "{}:{}: allowlist entry needs `<symbol><TAB><reason>`: {raw:?}",
                path.display(),
                lineno + 1
            );
        };
        let reason = reason.trim();
        assert!(
            !reason.is_empty(),
            "{}:{}: allowlist entry for {sym} has no reason",
            path.display(),
            lineno + 1
        );
        out.insert(sym.trim().to_string(), reason.to_string());
    }
    out
}

fn fixture_libc(name: &str) -> Libc {
    if name.ends_with("-gnu") {
        Libc::Gnu
    } else if name.ends_with("-musl") {
        Libc::Musl
    } else {
        panic!("fixture {name} must end in -gnu or -musl");
    }
}

#[test]
fn runtime_imports_are_all_interposed_or_allowlisted() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let dir = manifest_dir.join(FIXTURES_DIR);
    let surface_gnu = derived_surface(&manifest_dir, Libc::Gnu);
    let surface_musl = derived_surface(&manifest_dir, Libc::Musl);
    assert!(
        surface_gnu.len() >= 50 && surface_musl.len() >= 50,
        "derived surface is suspiciously small (gnu {}, musl {}): the parser, not the crate, is broken",
        surface_gnu.len(),
        surface_musl.len()
    );

    let mut fixtures: Vec<(String, PathBuf)> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "nm"))
        .map(|p| {
            let stem = p.file_stem().unwrap().to_string_lossy().into_owned();
            (stem, p)
        })
        .collect();
    fixtures.sort();

    for required in [
        "bun-linux-x64-gnu",
        "bun-linux-x64-musl",
        "bun-linux-arm64-gnu",
        "bun-linux-arm64-musl",
        "node-linux-x64-gnu",
        "node-linux-x64-musl",
        "node-linux-arm64-gnu",
        "node-linux-arm64-musl",
    ] {
        assert!(
            fixtures.iter().any(|(name, _)| name == required),
            "missing fixture {required}.nm under {}",
            dir.display()
        );
    }

    let mut failures: Vec<String> = Vec::new();
    for (name, path) in &fixtures {
        let libc = fixture_libc(name);
        let surface = match libc {
            Libc::Gnu => &surface_gnu,
            Libc::Musl => &surface_musl,
        };
        let imports = fixture_imports(path);
        assert!(
            imports.len() >= 100,
            "{name}: only {} imported symbols parsed — truncated fixture?",
            imports.len()
        );
        let file_api: BTreeSet<String> = imports
            .iter()
            .filter(|s| FILE_API_SYMBOLS.contains(&s.as_str()))
            .cloned()
            .collect();
        assert!(
            file_api.len() >= 20,
            "{name}: only {} path-naming file-API imports — classifier or fixture broken",
            file_api.len()
        );

        let allow = fixture_allowlist(&dir.join(format!("{name}.allowlist")));
        let gaps: BTreeSet<String> = file_api.difference(surface).cloned().collect();
        for gap in &gaps {
            if !allow.contains_key(gap) {
                failures.push(format!(
                    "{name}.nm imports file-API symbol `{gap}` that the preload does not export \
                     (libc {}): interpose it, or record a reasoned allowlist entry in {name}.allowlist",
                    libc.target_env()
                ));
            }
        }
        for stale in allow.keys() {
            if !gaps.contains(stale) {
                failures.push(format!(
                    "{name}.allowlist lists `{stale}`, which is no longer an un-interposed gap — remove the stale entry"
                ));
            }
        }
    }

    assert!(
        failures.is_empty(),
        "preload export-surface gate failed:\n  {}",
        failures.join("\n  ")
    );
}

#[test]
fn the_derived_surface_tracks_cfg_and_both_export_forms() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let gnu = derived_surface(&manifest_dir, Libc::Gnu);
    let musl = derived_surface(&manifest_dir, Libc::Musl);

    // tebako#1247/#1249: readlinkat is the sighting that motivated the
    // gate; it must stay on both surfaces.
    assert!(gnu.contains("readlinkat") && musl.contains("readlinkat"));

    // gnu-only cfg + keep-list marker: scandir64 is glibc-only, its
    // musl flat is 64-bit always.
    assert!(gnu.contains("scandir64"));
    assert!(!musl.contains("scandir64"));

    // The exe-shape keep list omits the exec class by rule; the injected
    // shim's source definitions still export it (the union of both
    // forms is the shim surface).
    for name in ["dlopen", "execve", "posix_spawn", "posix_spawnp"] {
        assert!(gnu.contains(name) && musl.contains(name), "missing {name}");
    }
    // The keep list's own entries (both unconditionally exported and
    // linux-gated) are part of the union.
    for name in ["tebako_preload_init", "tebako_engine_io_enter", "readlink"] {
        assert!(gnu.contains(name) && musl.contains(name), "missing {name}");
    }
}
