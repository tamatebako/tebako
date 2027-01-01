//! Emits the resolved wasmtime version as `TEBAKO_WASMTIME_VERSION`.
//!
//! The AOT cache key carries the engine version as one of its three
//! segments (spec 17 §1a): the serialized `.cwasm` artifact is only
//! loadable by the exact wasmtime release that produced it, and wasmtime
//! exposes no public version constant. The one owner of that value is
//! cargo's own resolution (`Cargo.lock`), so the build script reads the
//! locked `wasmtime` package version and hands it to the crate — never a
//! hand-copied literal that could drift from the pinned dependency.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let lock_path = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"))
        .join("../../Cargo.lock");
    println!("cargo:rerun-if-changed={}", lock_path.display());
    match wasmtime_version_in_lock(&lock_path) {
        Ok(version) => println!("cargo:rustc-env=TEBAKO_WASMTIME_VERSION={version}"),
        Err(detail) => {
            // The build script cannot emit a crate attribute; the crate's
            // `aot::ENGINE_VERSION` references the env var, so a failure
            // here fails the build with this message.
            println!("cargo:rustc-env=TEBAKO_WASMTIME_VERSION=");
            panic!(
                "tebako-wasm: cannot resolve the pinned wasmtime version from {}: {detail}",
                lock_path.display()
            );
        }
    }
}

/// The `wasmtime` package version `cargo` locked for this workspace.
///
/// `tebako-wasm`'s lock entry names the package it resolved in its
/// `dependencies` list: a bare `"wasmtime"` when one wasmtime version is
/// in the lock, or `"wasmtime <version>"` when several share it — the
/// qualifier then names the exact one this crate links, so a second
/// wasmtime line elsewhere in the graph can never be mistaken for ours.
fn wasmtime_version_in_lock(lock_path: &std::path::Path) -> Result<String, String> {
    let text = std::fs::read_to_string(lock_path).map_err(|e| e.to_string())?;
    let mut packages: Vec<(String, String, Vec<String>)> = Vec::new();
    let (mut name, mut version, mut deps): (Option<String>, Option<String>, Vec<String>) =
        (None, None, Vec::new());
    let mut in_deps = false;
    let flush = |name: &mut Option<String>,
                 version: &mut Option<String>,
                 deps: &mut Vec<String>,
                 packages: &mut Vec<(String, String, Vec<String>)>| {
        if let (Some(n), Some(v)) = (name.take(), version.take()) {
            packages.push((n, v, std::mem::take(deps)));
        } else {
            deps.clear();
        }
    };
    for raw in text.lines() {
        let line = raw.trim();
        if line == "[[package]]" {
            flush(&mut name, &mut version, &mut deps, &mut packages);
            in_deps = false;
            continue;
        }
        if let Some(rest) = line.strip_prefix("name = ") {
            name = Some(rest.trim_matches('"').to_string());
            in_deps = false;
        } else if let Some(rest) = line.strip_prefix("version = ") {
            version = Some(rest.trim_matches('"').to_string());
            in_deps = false;
        } else if line.starts_with("dependencies = [") {
            in_deps = true;
            if let Some(rest) = line.strip_prefix("dependencies = [") {
                if let Some(inner) = rest.trim().strip_suffix(']') {
                    push_dep(inner, &mut deps);
                    in_deps = false;
                }
            }
        } else if in_deps {
            if line.starts_with(']') {
                in_deps = false;
            } else {
                push_dep(line.trim_end_matches(','), &mut deps);
            }
        }
    }
    flush(&mut name, &mut version, &mut deps, &mut packages);

    let ours = packages
        .iter()
        .find(|(n, _, _)| n == "tebako-wasm")
        .ok_or("no tebako-wasm package in Cargo.lock")?;
    let qualified: Vec<&str> = ours
        .2
        .iter()
        .filter_map(|d| d.strip_prefix("wasmtime "))
        .collect();
    if qualified.len() == 1 {
        let version = qualified[0].to_string();
        if packages
            .iter()
            .any(|(n, v, _)| n == "wasmtime" && *v == version)
        {
            return Ok(version);
        }
        return Err(format!(
            "tebako-wasm's lock dependency names wasmtime {version}, but no such package is locked"
        ));
    }
    if !ours.2.iter().any(|d| d == "wasmtime") {
        return Err("tebako-wasm's lock entry does not depend on wasmtime".to_string());
    }
    let mut versions: Vec<&str> = packages
        .iter()
        .filter(|(n, _, _)| n == "wasmtime")
        .map(|(_, v, _)| v.as_str())
        .collect();
    versions.sort_unstable();
    versions.dedup();
    match versions.as_slice() {
        [only] => Ok((*only).to_string()),
        [] => Err("no wasmtime package in Cargo.lock".to_string()),
        many => Err(format!(
            "several wasmtime versions are locked ({many:?}) and tebako-wasm's dependency line is unqualified"
        )),
    }
}

fn push_dep(token: &str, deps: &mut Vec<String>) {
    let t = token.trim().trim_matches(',').trim();
    if let Some(inner) = t.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        deps.push(inner.to_string());
    }
}
