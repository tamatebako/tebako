//! The freestanding-boundary gate (docs/freestanding.md).
//!
//! The document states the boundary and the rules that keep it from
//! eroding. Those rules are enforced here rather than left to review:
//!
//! 1. Every production `Command::new(...)` call site in the product
//!    crates' runtime source (`crates/*/src/**/*.rs`, outside
//!    `#[cfg(test)]` items) is listed in `exec-surface.txt` with the
//!    program expression and a reason. A new spawn site fails the
//!    required test leg until it is justified; a stale line fails until
//!    removed.
//! 2. No crate source — production or test — invokes a forbidden host
//!    tool (`sh`, `curl`, `git`, `mkdwarfs`). HTTP, imaging, repository
//!    reads and crypto are in-process.
//! 3. The run path (bootstrap, driver, shim, runtime-launcher) spawns
//!    only the published handoff program: bootstrap -> resolved runtime,
//!    launcher -> runtime, shim -> dispatched target; the driver spawns
//!    nothing. No literal program appears on that path.
//!
//! Text-based like the other surface gates (exe_shape_surface.rs,
//! interpose_surface.rs): every platform runs it, no build needed.

use std::fs;
use std::path::{Path, PathBuf};

/// The host tools the boundary forbids delegating to (docs/freestanding.md
/// "What the product must never require of the host").
const FORBIDDEN_HOST_TOOLS: &[&str] = &["sh", "curl", "git", "mkdwarfs"];

/// The audience-1 run path: the artifacts a package executes carry.
const RUN_PATH_CRATES: &[&str] = &[
    "tebako-bootstrap",
    "tebako-driver",
    "tebako-shim",
    "tebako-runtime-launcher",
];

struct Spawn {
    file: String,
    line: usize,
    /// The first argument of `Command::new(...)`, whitespace-normalized.
    program: String,
    /// True when the call site sits inside a `#[cfg(test)]` item.
    test_only: bool,
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn crate_sources(root: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let crates = root.join("crates");
    let mut dirs: Vec<PathBuf> = fs::read_dir(&crates)
        .expect("read crates/")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    for dir in dirs {
        let src = dir.join("src");
        if src.is_dir() {
            walk_rs(&src, root, &mut out);
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn walk_rs(dir: &Path, root: &Path, out: &mut Vec<(String, String)>) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .expect("read source dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            walk_rs(&path, root, out);
        } else if path.file_name().and_then(|n| n.to_str()) == Some("tests.rs") {
            // A `tests.rs` file is the external `#[cfg(test)] mod tests;`
            // module of its directory (the file-level counterpart of the
            // `#[cfg(test)]` span `find_spawns` already masks): it is
            // never compiled into a shipped binary, so its spawns are not
            // production sites (tebako#1480 — the block cache's probe).
            continue;
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            let rel = path
                .strip_prefix(root)
                .expect("source under the workspace root")
                .to_string_lossy()
                .replace('\\', "/");
            let text = fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
            out.push((rel, text));
        }
    }
}

/// Blank comments and string/char literal contents in place, keeping
/// byte offsets and newlines (so line numbers survive). Delimiters are
/// checked against the masked copy; arguments are read from the source.
fn mask(src: &str) -> String {
    let b = src.as_bytes();
    let n = b.len();
    let mut out = b.to_vec();
    let blank = |out: &mut [u8], a: usize, z: usize| {
        for byte in out.iter_mut().take(z).skip(a) {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    };
    let mut i = 0usize;
    while i < n {
        let c = b[i];
        if c == b'/' && i + 1 < n && b[i + 1] == b'/' {
            let mut j = i;
            while j < n && b[j] != b'\n' {
                j += 1;
            }
            blank(&mut out, i, j);
            i = j;
            continue;
        }
        if c == b'/' && i + 1 < n && b[i + 1] == b'*' {
            let start = i;
            i += 2;
            let mut depth = 1usize;
            while i < n && depth > 0 {
                if b[i] == b'/' && i + 1 < n && b[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if b[i] == b'*' && i + 1 < n && b[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            blank(&mut out, start, i);
            continue;
        }
        // Raw strings: r"...", r#"..."#, br#"..."#, cr#"..."#.
        let prefix = usize::from((c == b'b' || c == b'c') && i + 1 < n);
        if i + prefix < n && b[i + prefix] == b'r' {
            let mut j = i + prefix + 1;
            let mut hashes = 0usize;
            while j < n && b[j] == b'#' {
                hashes += 1;
                j += 1;
            }
            if j < n && b[j] == b'"' {
                let start = i;
                j += 1;
                let mut end = n;
                let mut k = j;
                while k < n {
                    if b[k] == b'"' {
                        let mut h = 0usize;
                        while h < hashes && k + 1 + h < n && b[k + 1 + h] == b'#' {
                            h += 1;
                        }
                        if h == hashes {
                            end = k + 1 + hashes;
                            break;
                        }
                    }
                    k += 1;
                }
                blank(&mut out, start, end);
                i = end;
                continue;
            }
        }
        // Normal, byte and C strings.
        if c == b'"' || ((c == b'b' || c == b'c') && i + 1 < n && b[i + 1] == b'"') {
            let start = i;
            i = if c == b'"' { i + 1 } else { i + 2 };
            while i < n {
                if b[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if b[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            blank(&mut out, start, i);
            continue;
        }
        // Char literals, not lifetimes.
        if c == b'\'' {
            let mut j = i + 1;
            if j < n {
                if b[j] == b'\\' {
                    j += 1;
                    while j < n && b[j] != b'\'' && j - i < 16 {
                        j += 1;
                    }
                    if j < n && b[j] == b'\'' {
                        let z = j + 1;
                        blank(&mut out, i, z);
                        i = z;
                        continue;
                    }
                } else if b[j] != b'\'' && j + 1 < n && b[j + 1] == b'\'' {
                    let z = j + 2;
                    blank(&mut out, i, z);
                    i = z;
                    continue;
                }
            }
        }
        i += 1;
    }
    String::from_utf8(out).expect("masked source stays UTF-8")
}

fn skip_attribute(masked: &str, start: usize) -> usize {
    let b = masked.as_bytes();
    let mut depth = 0i32;
    let mut j = start + 1;
    while j < b.len() {
        if b[j] == b'[' {
            depth += 1;
        } else if b[j] == b']' {
            depth -= 1;
            if depth == 0 {
                return j + 1;
            }
        }
        j += 1;
    }
    b.len()
}

fn skip_item(masked: &str, mut i: usize) -> usize {
    let b = masked.as_bytes();
    let n = b.len();
    loop {
        while i < n && b[i].is_ascii_whitespace() {
            i += 1;
        }
        if i + 1 < n && b[i] == b'#' && b[i + 1] == b'[' {
            i = skip_attribute(masked, i);
            continue;
        }
        break;
    }
    let mut j = i;
    let mut paren = 0i32;
    let mut bracket = 0i32;
    while j < n {
        match b[j] {
            b'(' => paren += 1,
            b')' => paren -= 1,
            b'[' => bracket += 1,
            b']' => bracket -= 1,
            b'{' if paren == 0 && bracket == 0 => {
                let mut depth = 0i32;
                let mut k = j;
                while k < n {
                    match b[k] {
                        b'{' => depth += 1,
                        b'}' => {
                            depth -= 1;
                            if depth == 0 {
                                return k + 1;
                            }
                        }
                        _ => {}
                    }
                    k += 1;
                }
                return n;
            }
            b';' if paren == 0 && bracket == 0 => return j + 1,
            _ => {}
        }
        j += 1;
    }
    n
}

/// Byte spans of items annotated `#[cfg(test)]`.
fn cfg_test_spans(masked: &str) -> Vec<(usize, usize)> {
    let b = masked.as_bytes();
    let n = b.len();
    let mut spans = Vec::new();
    let mut i = 0usize;
    while i + 1 < n {
        if b[i] == b'#' && b[i + 1] == b'[' {
            let end = skip_attribute(masked, i);
            let content: String = masked[i + 2..end.saturating_sub(1)]
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            if content == "cfg(test)" {
                let item_end = skip_item(masked, end);
                spans.push((i, item_end));
                i = item_end;
                continue;
            }
            i = end;
            continue;
        }
        i += 1;
    }
    spans
}

fn inside(pos: usize, spans: &[(usize, usize)]) -> bool {
    spans.iter().any(|&(a, b)| pos >= a && pos < b)
}

fn find_spawns(file: &str, src: &str) -> Vec<Spawn> {
    let masked = mask(src);
    let spans = cfg_test_spans(&masked);
    let bytes = masked.as_bytes();
    let mut out = Vec::new();
    let needle = "Command";
    let mut from = 0usize;
    while let Some(rel) = masked[from..].find(needle) {
        let at = from + rel;
        from = at + needle.len();
        if at > 0 && (bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_') {
            continue;
        }
        if at + needle.len() < bytes.len()
            && (bytes[at + needle.len()].is_ascii_alphanumeric()
                || bytes[at + needle.len()] == b'_')
        {
            continue;
        }
        let mut j = at + needle.len();
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if !masked[j..].starts_with("::") {
            continue;
        }
        j += 2;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if !masked[j..].starts_with("new") {
            continue;
        }
        j += 3;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j >= bytes.len() || bytes[j] != b'(' {
            continue;
        }
        let open = j;
        let mut depth = 0i32;
        let mut close = None;
        let mut k = open;
        while k < bytes.len() {
            if bytes[k] == b'(' {
                depth += 1;
            } else if bytes[k] == b')' {
                depth -= 1;
                if depth == 0 {
                    close = Some(k);
                    break;
                }
            }
            k += 1;
        }
        let Some(close) = close else { continue };
        let arg = &src[open + 1..close];
        let program = arg.split_whitespace().collect::<Vec<_>>().join(" ");
        let line = src[..at].bytes().filter(|&c| c == b'\n').count() + 1;
        out.push(Spawn {
            file: file.to_string(),
            line,
            program,
            test_only: inside(at, &spans),
        });
    }
    out
}

fn literal_program(expr: &str) -> Option<&str> {
    let trimmed = expr.trim();
    trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .filter(|s| !s.contains('"'))
}

fn normalize_tool(name: &str) -> &str {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    base.strip_suffix(".exe").unwrap_or(base)
}

fn parse_census(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (idx, raw) in text.lines().enumerate() {
        let body = raw.split('#').next().unwrap_or("").trim();
        if body.is_empty() {
            continue;
        }
        let (file, program) = body.split_once(" :: ").unwrap_or_else(|| {
            panic!(
                "exec-surface.txt:{}: expected `<path> :: <expression>`: {raw}",
                idx + 1
            )
        });
        out.push((file.trim().to_string(), program.trim().to_string()));
    }
    out
}

fn production_pairs(root: &Path) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for (file, src) in crate_sources(root) {
        for spawn in find_spawns(&file, &src) {
            if !spawn.test_only {
                pairs.push((spawn.file, spawn.program));
            }
        }
    }
    pairs.sort();
    pairs
}

#[test]
fn the_spawn_census_matches_the_source() {
    let root = workspace_root();
    let extracted = production_pairs(&root);
    assert!(
        extracted.len() >= 25,
        "the spawn scan found only {} production sites — the scanner, not the code, is broken",
        extracted.len()
    );
    let census_text =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("exec-surface.txt"))
            .expect("read exec-surface.txt");
    let mut listed = parse_census(&census_text);
    listed.sort();

    let mut remaining = listed.clone();
    let mut unlisted = Vec::new();
    for pair in &extracted {
        if let Some(pos) = remaining.iter().position(|item| item == pair) {
            remaining.remove(pos);
        } else {
            unlisted.push(format!("{} :: {}", pair.0, pair.1));
        }
    }
    let stale: Vec<_> = remaining
        .iter()
        .map(|(f, p)| format!("{f} :: {p}"))
        .collect();
    assert!(
        unlisted.is_empty() && stale.is_empty(),
        "freestanding boundary drift — every production Command::new must be in \
         tests/freestanding/exec-surface.txt with its reason.\n\
         spawn sites not in the census: {unlisted:#?}\n\
         census entries with no spawn site: {stale:#?}"
    );
}

#[test]
fn no_crate_invokes_a_forbidden_host_tool() {
    let root = workspace_root();
    let mut found = Vec::new();
    for (file, src) in crate_sources(&root) {
        for spawn in find_spawns(&file, &src) {
            if let Some(program) = literal_program(&spawn.program) {
                let tool = normalize_tool(program);
                if FORBIDDEN_HOST_TOOLS.contains(&tool) {
                    found.push(format!("{}:{} invokes `{tool}`", spawn.file, spawn.line));
                }
            }
        }
    }
    assert!(
        found.is_empty(),
        "the freestanding boundary forbids delegating to {FORBIDDEN_HOST_TOOLS:?} \
         (docs/freestanding.md): HTTP, imaging, repositories and crypto stay in-process\n\
         offending call sites: {found:#?}"
    );
}

#[test]
fn the_run_path_spawns_only_the_published_handoff() {
    let root = workspace_root();
    let mut run_path: Vec<(String, String)> = production_pairs(&root)
        .into_iter()
        .filter(|(file, _)| {
            file.strip_prefix("crates/")
                .and_then(|rest| rest.split('/').next())
                .is_some_and(|crate_name| RUN_PATH_CRATES.contains(&crate_name))
        })
        .collect();
    run_path.sort();
    let mut expected = vec![
        (
            "crates/tebako-bootstrap/src/lib.rs".to_string(),
            "runtime".to_string(),
        ),
        (
            "crates/tebako-bootstrap/src/platform.rs".to_string(),
            "runtime".to_string(),
        ),
        (
            "crates/tebako-runtime-launcher/src/main.rs".to_string(),
            "&launch.program".to_string(),
        ),
        (
            "crates/tebako-runtime-launcher/src/main.rs".to_string(),
            "&launch.program".to_string(),
        ),
        (
            "crates/tebako-shim/src/dispatch.rs".to_string(),
            "&plan.program".to_string(),
        ),
        (
            "crates/tebako-shim/src/dispatch.rs".to_string(),
            "&plan.program".to_string(),
        ),
    ];
    expected.sort();
    assert_eq!(
        run_path, expected,
        "the run path (bootstrap/driver/shim/runtime-launcher) may spawn only the \
         resolved handoff program; the driver spawns nothing"
    );
    for (file, program) in &run_path {
        assert!(
            literal_program(program).is_none(),
            "{file} spawns a literal program `{program}` on the run path — the \
             handoff target is resolved, never a host tool"
        );
    }
}

#[test]
fn the_scanner_ignores_comments_strings_and_cfg_test_items() {
    let src = r##"
fn prod() {
    std::process::Command::new(runtime);
    let _s = "Command::new(\"curl\")";
    /* Command::new("git") */
    // Command::new("mkdwarfs")
}

#[cfg(test)]
#[allow(dead_code)]
mod tests {
    fn t() {
        std::process::Command::new("clang");
    }
}

fn after() {
    Command::new(&plan.program);
}
"##;
    let spawns = find_spawns("x.rs", src);
    let prod: Vec<&str> = spawns
        .iter()
        .filter(|s| !s.test_only)
        .map(|s| s.program.as_str())
        .collect();
    assert_eq!(prod, vec!["runtime", "&plan.program"]);
    let tests: Vec<&str> = spawns
        .iter()
        .filter(|s| s.test_only)
        .map(|s| s.program.as_str())
        .collect();
    assert_eq!(tests, vec!["\"clang\""]);
    let forbidden: Vec<&str> = spawns
        .iter()
        .filter_map(|s| literal_program(&s.program))
        .filter(|p| FORBIDDEN_HOST_TOOLS.contains(&normalize_tool(p)))
        .collect();
    assert!(
        forbidden.is_empty(),
        "comments/strings leaked: {forbidden:?}"
    );
}
