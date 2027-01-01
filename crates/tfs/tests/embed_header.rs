//! Header/symbol parity for the embedding C ABI (spec 11 §8): every
//! function declared in `include/tebako/fs/embed.h` is exported by the
//! crate (a `#[no_mangle] pub unsafe extern "C" fn` in
//! `crates/tfs/src/c_api_embed.rs`) and listed in
//! `crates/tfs/exports.txt` — and the three lists agree in both
//! directions. The header's constants are locked against the Rust side's.

use std::collections::BTreeSet;
use std::path::PathBuf;

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("workspace root")
}

fn header_source() -> String {
    std::fs::read_to_string(workspace_root().join("include/tebako/fs/embed.h"))
        .expect("include/tebako/fs/embed.h")
}

fn exports_source() -> String {
    std::fs::read_to_string(workspace_root().join("crates/tfs/exports.txt"))
        .expect("crates/tfs/exports.txt")
}

fn c_api_embed_source() -> String {
    std::fs::read_to_string(workspace_root().join("crates/tfs/src/c_api_embed.rs"))
        .expect("crates/tfs/src/c_api_embed.rs")
}

/// The `tebako_img_*` functions declared in the header: a line whose
/// return type precedes the name and whose name is followed by `(`.
fn header_functions(header: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for line in header.lines() {
        let line = line.trim();
        let after_return = ["int ", "long long ", "const char *", "const char*", "void "]
            .iter()
            .find_map(|ret| line.strip_prefix(ret));
        let Some(rest) = after_return else {
            continue;
        };
        let name = rest.split('(').next().unwrap_or("").trim();
        if name.starts_with("tebako_img_")
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && rest.contains('(')
        {
            names.insert(name.to_string());
        }
    }
    names
}

fn export_names(source: &str) -> BTreeSet<String> {
    source
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

/// The header's `#define NAME VALUE` constants (numeric, `u` suffix
/// stripped).
fn header_constants(header: &str) -> BTreeSet<(String, u64)> {
    let mut out = BTreeSet::new();
    for line in header.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("#define TEBAKO_IMG_") else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let (Some(name), Some(value)) = (parts.next(), parts.next()) else {
            continue;
        };
        let value = value.trim_end_matches('u');
        if let Ok(value) = value.parse::<u64>() {
            out.insert((format!("TEBAKO_IMG_{name}"), value));
        }
    }
    out
}

/// The Rust side's `pub const TEBAKO_IMG_*: u32 = N;` constants.
fn rust_constants(source: &str) -> BTreeSet<(String, u64)> {
    let mut out = BTreeSet::new();
    for line in source.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("pub const TEBAKO_IMG_") else {
            continue;
        };
        let Some((name, value)) = rest.split_once(':') else {
            continue;
        };
        let Some((_, value)) = value.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_end_matches(';').trim();
        if let Ok(value) = value.parse::<u64>() {
            out.insert((format!("TEBAKO_IMG_{}", name.trim()), value));
        }
    }
    out
}

#[test]
fn the_header_names_exactly_the_exported_symbols() {
    let header = header_source();
    let declared = header_functions(&header);
    assert!(
        declared.len() >= 8,
        "the header parser lost the declarations: {declared:?}"
    );

    let exported: BTreeSet<String> = export_names(&exports_source())
        .into_iter()
        .filter(|n| n.starts_with("tebako_img_"))
        .collect();
    assert_eq!(
        declared, exported,
        "include/tebako/fs/embed.h and crates/tfs/exports.txt disagree"
    );

    let rust = c_api_embed_source();
    for name in &declared {
        let declaration = format!("pub unsafe extern \"C\" fn {name}(");
        assert!(
            rust.contains(&declaration),
            "{name} is declared in embed.h but c_api_embed.rs does not export it"
        );
    }
    // ...and the Rust module exports nothing that the header omits.
    for line in rust.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("pub unsafe extern \"C\" fn ") else {
            continue;
        };
        let name = rest.split('(').next().unwrap_or("");
        if name.starts_with("tebako_img_") {
            assert!(
                declared.contains(name),
                "{name} is exported by c_api_embed.rs but missing from embed.h"
            );
        }
    }
}

#[test]
fn every_embedding_export_is_also_in_the_full_export_surface() {
    let header = header_source();
    let all = export_names(&exports_source());
    for name in header_functions(&header) {
        assert!(
            all.contains(&name),
            "{name} is missing from crates/tfs/exports.txt"
        );
    }
}

#[test]
fn the_header_constants_match_the_rust_side() {
    let header = header_source();
    let rust = c_api_embed_source();
    assert_eq!(
        header_constants(&header),
        rust_constants(&rust),
        "the TEBAKO_IMG_* constants drifted between embed.h and c_api_embed.rs"
    );
    // The ABI version the header declares is the one the function answers.
    let version = header
        .lines()
        .find_map(|l| l.trim().strip_prefix("#define TEBAKO_IMG_ABI_VERSION "))
        .and_then(|v| v.trim().parse::<i32>().ok())
        .expect("TEBAKO_IMG_ABI_VERSION in embed.h");
    // SAFETY: process-global constant.
    assert_eq!(
        unsafe { tfs::c_api_embed::tebako_img_abi_version() },
        version
    );
    assert_eq!(
        std::mem::size_of::<tfs::c_api_embed::TebakoImgStat>(),
        header_size_of_stat()
    );
}

/// The header asserts `sizeof(struct tebako_img_stat) == 24`.
fn header_size_of_stat() -> usize {
    let header = header_source();
    assert!(
        header.contains("_Static_assert(sizeof(struct tebako_img_stat) == 24"),
        "the header must pin the stat layout"
    );
    24
}
