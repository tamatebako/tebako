//! `tebako runtime <verb>` — the runtime query surface (spec 13 §2a,
//! spec 17 §2.2a).
//!
//! `tebako runtime capabilities <engine> [--json]` reads the cached
//! runtime entries' release-index mirrors (offline: `~/.tebako/runtimes/
//! <entry>/manifest.json`) and reports each line's declared capabilities
//! alongside the default JIT they imply:
//!
//! - the manifest's `capabilities` array is the authority when declared
//!   (`zjit` → ZJIT default, else `yjit` → YJIT default, else none);
//! - a legacy manifest (no `capabilities` field) reports the version
//!   heuristic's answer and says it is the fallback;
//! - unknown capability strings are ignored and reported as named
//!   diagnostics.
//!
//! `--json` is a machine contract: a `runtime_capabilities_schema: 1`
//! document on stdout (the local mirror the public capability matrix
//! tooling can read; the published matrix is generated from the runtime
//! factory's release cards outside this repo).

use std::path::Path;

use tebako_shim::runtime::{self, CachedRuntime};

use crate::error::TebakoError;

const EX_TEBAKO_UNAVAILABLE: i32 = 69;

fn err(code: i32, message: impl Into<String>) -> TebakoError {
    TebakoError {
        code,
        message: message.into(),
    }
}

fn s(text: &str) -> tebako_json::Value {
    tebako_json::Value::String(text.to_string())
}

fn arr(items: Vec<tebako_json::Value>) -> tebako_json::Value {
    tebako_json::Value::Array(items)
}

fn obj(members: Vec<(&str, tebako_json::Value)>) -> tebako_json::Value {
    tebako_json::Value::Object(
        members
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

/// One cached runtime line's capability report.
struct Row {
    engine: String,
    lang_version: String,
    tebako_version: String,
    platform: &'static str,
    declared: bool,
    capabilities: Vec<&'static str>,
    ignored: Vec<String>,
    diagnostics: Vec<String>,
    jit_policy: Option<&'static str>,
    jit_policy_source: &'static str,
    jit_env: Vec<(&'static str, &'static str)>,
    /// The release card's additive `precompiled` block (spec 17 §2.2b):
    /// advisory data — a default, never a lock.
    precompiled: crate::precompiled_view::PrecompiledReport,
}

fn row(rt: &CachedRuntime) -> Row {
    let caps = rt.capabilities.as_ref();
    let declared = caps.is_some();
    let jit_policy = tpkg::jit::policy_jit(&rt.engine, &rt.lang_version, caps);
    let jit_policy_source = if declared {
        "capabilities"
    } else {
        "version_heuristic"
    };
    let jit_env = jit_policy
        .and_then(|jit| tpkg::jit::enable_var(jit).map(|var| (var, "1")))
        .into_iter()
        .collect();
    Row {
        engine: rt.engine.clone(),
        lang_version: rt.lang_version.clone(),
        tebako_version: rt.tebako_version.clone(),
        platform: runtime::platform_string(),
        declared,
        capabilities: caps.map(|c| c.names()).unwrap_or_default(),
        ignored: caps.map(|c| c.unknown().to_vec()).unwrap_or_default(),
        diagnostics: caps.map(|c| c.diagnostics()).unwrap_or_default(),
        jit_policy,
        jit_policy_source,
        jit_env,
        precompiled: crate::precompiled_view::PrecompiledReport::read(&rt.dir, &rt.exe),
    }
}

fn row_json(r: &Row) -> tebako_json::Value {
    let jit_env = tebako_json::Value::Object(
        r.jit_env
            .iter()
            .map(|(k, v)| ((*k).to_string(), s(v)))
            .collect(),
    );
    let members = vec![
        ("engine", s(&r.engine)),
        ("lang_version", s(&r.lang_version)),
        ("tebako_version", s(&r.tebako_version)),
        ("platform", s(r.platform)),
        (
            "capabilities_declared",
            tebako_json::Value::Bool(r.declared),
        ),
        (
            "capabilities",
            arr(r.capabilities.iter().map(|c| s(c)).collect()),
        ),
        (
            "ignored_capabilities",
            arr(r.ignored.iter().map(|c| s(c)).collect()),
        ),
        (
            "diagnostics",
            arr(r.diagnostics.iter().map(|d| s(d)).collect()),
        ),
        (
            "jit_policy",
            r.jit_policy.map(s).unwrap_or(tebako_json::Value::Null),
        ),
        ("jit_policy_source", s(r.jit_policy_source)),
        ("jit_env", jit_env),
    ];
    let mut members: Vec<(String, tebako_json::Value)> = members
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    members.extend(
        r.precompiled
            .json_members()
            .into_iter()
            .map(|(k, v)| (k.to_string(), v)),
    );
    tebako_json::Value::Object(members)
}

fn row_human(r: &Row) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "{} {} (tebako {})  {}\n",
        r.engine, r.lang_version, r.tebako_version, r.platform
    ));
    if r.declared {
        let list = if r.capabilities.is_empty() {
            "(none declared)".to_string()
        } else {
            r.capabilities.join(", ")
        };
        out.push_str(&format!("  capabilities: {list}\n"));
    } else {
        out.push_str(
            "  capabilities: (not declared — legacy manifest; version heuristic applies)\n",
        );
    }
    if !r.ignored.is_empty() {
        out.push_str(&format!(
            "  ignored capabilities: {}\n",
            r.ignored.join(", ")
        ));
    }
    for d in &r.diagnostics {
        out.push_str(&format!("  note: {d}\n"));
    }
    match r.jit_policy {
        Some(jit) => {
            let env = r
                .jit_env
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(" ");
            let source = if r.declared {
                "declared capabilities"
            } else {
                "version heuristic"
            };
            out.push_str(&format!("  jit policy: {jit} ({env}; {source})\n"));
        }
        None => out.push_str("  jit policy: none\n"),
    }
    for line in r.precompiled.human_lines() {
        out.push_str(&format!("  {line}\n"));
    }
    out
}

/// `tebako runtime capabilities <engine> [--json]` — read-only, offline.
/// Returns the rendered report and exit code (0; a missing cached runtime
/// for `engine` is the named 69 error).
pub fn capabilities(home: &Path, engine: &str, json: bool) -> Result<(String, i32), TebakoError> {
    let mut cached: Vec<CachedRuntime> = runtime::scan_all_cached(home)
        .into_iter()
        .filter(|rt| rt.engine == engine)
        .collect();
    if cached.is_empty() {
        return Err(err(
            EX_TEBAKO_UNAVAILABLE,
            format!(
                "no cached {engine} runtime — capabilities are read from the cached runtime entry's release-index mirror\n  cache: {}\n  install one first (`tebako install {engine}[:<command>]`), then re-run",
                home.join("runtimes").display()
            ),
        ));
    }
    cached.sort_by(|a, b| {
        tpkg::versions::compare(&a.lang_version, &b.lang_version)
            .then_with(|| tpkg::versions::compare(&a.tebako_version, &b.tebako_version))
    });
    let rows: Vec<Row> = cached.iter().map(row).collect();
    if json {
        let doc = obj(vec![
            (
                "runtime_capabilities_schema",
                tebako_json::Value::Number("1".into()),
            ),
            ("engine", s(engine)),
            ("runtimes", arr(rows.iter().map(row_json).collect())),
        ]);
        return Ok((format!("{}\n", tebako_json::to_string(&doc)), 0));
    }
    let mut out = String::new();
    for r in &rows {
        out.push_str(&row_human(r));
    }
    Ok((out, 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn bool_of(v: Option<&tebako_json::Value>) -> Option<bool> {
        match v {
            Some(tebako_json::Value::Bool(b)) => Some(*b),
            _ => None,
        }
    }

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tebako-cli-runtime-caps-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A cached runtime entry whose manifest.json carries `entry_json`
    /// (the array entry, without the brackets).
    fn runtime_entry(home: &Path, lv: &str, tebako: &str, entry_json: &str) {
        let platform = runtime::platform_string();
        let dir = home.join(format!("runtimes/ruby-{lv}-{tebako}-{platform}"));
        fs::create_dir_all(&dir).unwrap();
        let exe_name = format!(
            "tebako-runtime-{tebako}-{lv}-{platform}{}",
            runtime::exe_suffix()
        );
        fs::write(dir.join(&exe_name), b"fake runtime exe\n").unwrap();
        fs::write(
            dir.join("manifest.json"),
            format!("[{{\"filename\": \"{exe_name}\"{entry_json}}}]\n"),
        )
        .unwrap();
    }

    #[test]
    fn capabilities_report_declared_jit_and_legacy_lines() {
        let home = scratch("declared");
        runtime_entry(
            &home,
            "4.1.0",
            "0.17.0",
            ", \"capabilities\": [\"zjit\", \"free_threaded\", \"parjit\"]",
        );
        runtime_entry(&home, "3.3.14", "0.17.0", "");
        let (out, code) = capabilities(&home, "ruby", false).unwrap();
        assert_eq!(code, 0);
        // Declared line: capability-driven ZJIT, the unknown named.
        assert!(out.contains("ruby 4.1.0 (tebako 0.17.0)"), "{out}");
        assert!(out.contains("capabilities: zjit, free_threaded"), "{out}");
        assert!(out.contains("ignored capabilities: parjit"), "{out}");
        assert!(
            out.contains("unknown runtime capability \"parjit\""),
            "{out}"
        );
        assert!(
            out.contains("jit policy: zjit (RUBY_ZJIT_ENABLE=1; declared capabilities)"),
            "{out}"
        );
        // Legacy line: version-heuristic JIT (none on Windows, where the
        // heuristic has no JIT), and says it is the fallback.
        assert!(out.contains("ruby 3.3.14 (tebako 0.17.0)"), "{out}");
        assert!(out.contains("legacy manifest"), "{out}");
        if cfg!(windows) {
            assert!(out.contains("jit policy: none"), "{out}");
        } else {
            assert!(
                out.contains("jit policy: yjit (RUBY_YJIT_ENABLE=1; version heuristic)"),
                "{out}"
            );
        }

        let (json, _) = capabilities(&home, "ruby", true).unwrap();
        let doc = tebako_json::parse(&json).unwrap();
        assert_eq!(
            doc.find("runtime_capabilities_schema")
                .and_then(|v| v.as_u64()),
            Some(1)
        );
        let tebako_json::Value::Array(rows) = doc.find("runtimes").unwrap() else {
            panic!("runtimes is an array: {json}");
        };
        // Rows are ordered by language version (3.3.14 legacy, then 4.1.0).
        let legacy = &rows[0];
        assert_eq!(
            legacy
                .find("lang_version")
                .and_then(|v| v.as_string())
                .as_deref(),
            Some("3.3.14")
        );
        assert_eq!(bool_of(legacy.find("capabilities_declared")), Some(false));
        assert_eq!(
            legacy
                .find("jit_policy_source")
                .and_then(|v| v.as_string())
                .as_deref(),
            Some("version_heuristic")
        );
        if cfg!(windows) {
            assert_eq!(
                legacy.find("jit_policy"),
                Some(&tebako_json::Value::Null),
                "{json}"
            );
        } else {
            assert_eq!(
                legacy
                    .find("jit_policy")
                    .and_then(|v| v.as_string())
                    .as_deref(),
                Some("yjit")
            );
        }
        let declared = &rows[1];
        assert_eq!(
            declared
                .find("lang_version")
                .and_then(|v| v.as_string())
                .as_deref(),
            Some("4.1.0")
        );
        assert_eq!(bool_of(declared.find("capabilities_declared")), Some(true));
        assert_eq!(
            declared
                .find("jit_policy")
                .and_then(|v| v.as_string())
                .as_deref(),
            Some("zjit")
        );
        assert_eq!(
            declared
                .find("jit_policy_source")
                .and_then(|v| v.as_string())
                .as_deref(),
            Some("capabilities")
        );
        assert_eq!(
            declared
                .find("jit_env")
                .and_then(|e| e.find("RUBY_ZJIT_ENABLE"))
                .and_then(|v| v.as_string())
                .as_deref(),
            Some("1")
        );
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn a_declaration_without_a_jit_capability_gets_no_default() {
        let home = scratch("jit-only");
        runtime_entry(&home, "4.1.0", "0.17.0", ", \"capabilities\": [\"jit\"]");
        let (out, _) = capabilities(&home, "ruby", false).unwrap();
        assert!(out.contains("capabilities: jit"), "{out}");
        assert!(out.contains("jit policy: none"), "{out}");
        let (json, _) = capabilities(&home, "ruby", true).unwrap();
        let doc = tebako_json::parse(&json).unwrap();
        let row = doc.find("runtimes").unwrap();
        let tebako_json::Value::Array(rows) = row else {
            panic!("runtimes is an array");
        };
        assert_eq!(
            rows[0].find("jit_policy"),
            Some(&tebako_json::Value::Null),
            "{json}"
        );
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn capabilities_surface_the_precompiled_block_and_refuse_a_torn_one_by_name() {
        let home = scratch("precompiled");
        let sha = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        runtime_entry(
            &home,
            "4.1.0",
            "0.17.0",
            &format!(
                ", \"precompiled\": {{\"reproducible\": true, \"source_date_epoch\": 1700000000, \"assets\": [{{\"kind\": \"ruby-index\", \"path\": \"/lib/tebako/precompiled/index.bin\", \"sha256\": \"{sha}\", \"size_bytes\": 99, \"flag\": \"--bootsnap\"}}]}}"
            ),
        );
        // Legacy line: no precompiled block.
        runtime_entry(&home, "3.3.14", "0.17.0", "");
        // Torn line: non-deterministic declaration refused by name.
        runtime_entry(
            &home,
            "3.4.0",
            "0.17.0",
            ", \"precompiled\": {\"reproducible\": false, \"assets\": []}",
        );
        let (out, _) = capabilities(&home, "ruby", false).unwrap();
        assert!(
            out.contains("precompiled: ruby-index /lib/tebako/precompiled/index.bin"),
            "{out}"
        );
        assert!(out.contains("flag --bootsnap"), "{out}");
        assert!(out.contains("default, not a lock"), "{out}");
        assert!(
            out.contains("precompiled: (not declared — the interpreter boots cold)"),
            "{out}"
        );
        assert!(
            out.contains(
                "precompiled: refused — the entry's precompiled declares reproducible: false"
            ),
            "{out}"
        );
        let (json, _) = capabilities(&home, "ruby", true).unwrap();
        let doc = tebako_json::parse(&json).unwrap();
        let tebako_json::Value::Array(rows) = doc.find("runtimes").unwrap() else {
            panic!("runtimes is an array: {json}");
        };
        let declared = &rows[0];
        assert_eq!(
            declared
                .find("lang_version")
                .and_then(|v| v.as_string())
                .as_deref(),
            Some("3.3.14")
        );
        assert_eq!(bool_of(declared.find("precompiled_declared")), Some(false));
        assert_eq!(
            declared.find("precompiled"),
            Some(&tebako_json::Value::Array(Vec::new()))
        );
        assert_eq!(
            declared.find("precompiled_error"),
            Some(&tebako_json::Value::Null)
        );
        let refused = &rows[1];
        assert_eq!(
            refused
                .find("lang_version")
                .and_then(|v| v.as_string())
                .as_deref(),
            Some("3.4.0")
        );
        assert_eq!(bool_of(refused.find("precompiled_declared")), Some(false));
        assert!(refused
            .find("precompiled_error")
            .and_then(|v| v.as_string())
            .unwrap_or_default()
            .contains("reproducible: false"));
        let declared = &rows[2];
        assert_eq!(
            declared
                .find("lang_version")
                .and_then(|v| v.as_string())
                .as_deref(),
            Some("4.1.0")
        );
        assert_eq!(bool_of(declared.find("precompiled_declared")), Some(true));
        assert_eq!(
            declared
                .find("precompiled_source_date_epoch")
                .and_then(|v| v.as_u64()),
            Some(1700000000)
        );
        let tebako_json::Value::Array(assets) = declared.find("precompiled").unwrap() else {
            panic!("precompiled is an array: {json}");
        };
        assert_eq!(assets.len(), 1);
        assert_eq!(
            assets[0]
                .find("kind")
                .and_then(|v| v.as_string())
                .as_deref(),
            Some("ruby-index")
        );
        assert_eq!(
            assets[0]
                .find("path")
                .and_then(|v| v.as_string())
                .as_deref(),
            Some("/lib/tebako/precompiled/index.bin")
        );
        assert_eq!(
            assets[0]
                .find("flag")
                .and_then(|v| v.as_string())
                .as_deref(),
            Some("--bootsnap")
        );
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn a_missing_cached_runtime_is_the_named_69() {
        let home = scratch("missing");
        let err = capabilities(&home, "ruby", false).unwrap_err();
        assert_eq!(err.code, EX_TEBAKO_UNAVAILABLE);
        assert!(err.message.contains("no cached ruby runtime"), "{err:?}");
        let _ = fs::remove_dir_all(&home);
    }
}
