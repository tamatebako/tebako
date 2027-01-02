//! The runtime release card's additive `precompiled` block on the CLI's
//! query surfaces (spec 17 §2.2b, runtime-manifest MINOR 6, tebako#1439).
//!
//! One view over `tpkg::runtime_store::entry_precompiled_in_dir`, shared
//! by `tebako runtime capabilities`, `tebako info runtimes` and
//! `tebako inspect --contract <runtime-dir>` so the three surfaces render
//! the same declaration with the same additive field names:
//!
//! - `precompiled_declared` — the entry carries a usable `precompiled`
//!   block (`false` for an absent block and for a refused one);
//! - `precompiled` — the declared archives (`kind`, `path`, `sha256`,
//!   optional `size_bytes`/`flag`), manifest order, known kinds only;
//! - `source_date_epoch` — the pinned epoch when the block declares one;
//! - `ignored_precompiled_kinds` — unknown kind strings ignored with a
//!   named diagnostic (forward vocabulary);
//! - `precompiled_diagnostics` — every named diagnostic the reader
//!   emitted (unknown kinds);
//! - `precompiled_error` — the named refusal when the block is present
//!   but torn or non-deterministic (`reproducible: false`), else null.
//!
//! The block is advisory: it is a default, never a lock (spec 17 §2.2b),
//! so no surface here gates resolution or boot on it.

use std::path::Path;

use tpkg::precompiled::Precompiled;

fn s(text: &str) -> tebako_json::Value {
    tebako_json::Value::String(text.to_string())
}

fn arr(items: Vec<tebako_json::Value>) -> tebako_json::Value {
    tebako_json::Value::Array(items)
}

/// One cached runtime entry's precompiled-state view.
#[derive(Debug, Clone)]
pub struct PrecompiledReport {
    declared: bool,
    assets: Vec<PrecompiledAssetView>,
    ignored: Vec<String>,
    diagnostics: Vec<String>,
    error: Option<String>,
    source_date_epoch: Option<u64>,
}

/// One declared archive, flattened for the query surfaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrecompiledAssetView {
    pub kind: String,
    pub path: String,
    pub sha256: String,
    pub size_bytes: Option<u64>,
    pub flag: Option<String>,
}

impl From<&tpkg::precompiled::PrecompiledAsset> for PrecompiledAssetView {
    fn from(a: &tpkg::precompiled::PrecompiledAsset) -> Self {
        PrecompiledAssetView {
            kind: a.kind.name().to_string(),
            path: a.path.clone(),
            sha256: a.sha256.clone(),
            size_bytes: a.size_bytes,
            flag: a.flag.clone(),
        }
    }
}

impl PrecompiledReport {
    /// Build the view from a parsed block.
    pub fn from_declared(p: &Precompiled) -> Self {
        PrecompiledReport {
            declared: true,
            assets: p.assets().iter().map(PrecompiledAssetView::from).collect(),
            ignored: p.unknown().to_vec(),
            diagnostics: p.diagnostics(),
            error: None,
            source_date_epoch: p.source_date_epoch,
        }
    }

    /// A named refusal: the block was present but torn or non-deterministic.
    pub fn refused(error: impl Into<String>) -> Self {
        PrecompiledReport {
            declared: false,
            assets: Vec::new(),
            ignored: Vec::new(),
            diagnostics: Vec::new(),
            error: Some(error.into()),
            source_date_epoch: None,
        }
    }

    /// An entry whose release card carries no `precompiled` block.
    pub fn not_declared() -> Self {
        PrecompiledReport {
            declared: false,
            assets: Vec::new(),
            ignored: Vec::new(),
            diagnostics: Vec::new(),
            error: None,
            source_date_epoch: None,
        }
    }

    /// Read the cached entry's `precompiled` block
    /// (`<entry_dir>/manifest.json`, the exe named by `exe_path`).
    pub fn read(entry_dir: &Path, exe_path: &Path) -> Self {
        let exe_name = exe_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        match tpkg::runtime_store::entry_precompiled_in_dir(entry_dir, exe_name) {
            Ok(None) => PrecompiledReport::not_declared(),
            Ok(Some(p)) => PrecompiledReport::from_declared(&p),
            Err(e) => PrecompiledReport::refused(e),
        }
    }

    pub fn declared(&self) -> bool {
        self.declared
    }

    /// The declared known kinds, manifest order.
    pub fn kinds(&self) -> Vec<&str> {
        self.assets.iter().map(|a| a.kind.as_str()).collect()
    }

    /// The named refusal, when the block is present but unusable.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The additive flat fields (the same names on every surface).
    pub fn json_members(&self) -> Vec<(&'static str, tebako_json::Value)> {
        let assets = arr(self
            .assets
            .iter()
            .map(|a| {
                let mut members = vec![
                    ("kind".to_string(), s(&a.kind)),
                    ("path".to_string(), s(&a.path)),
                    ("sha256".to_string(), s(&a.sha256)),
                ];
                if let Some(n) = a.size_bytes {
                    members.push((
                        "size_bytes".to_string(),
                        tebako_json::Value::Number(n.to_string()),
                    ));
                }
                if let Some(f) = &a.flag {
                    members.push(("flag".to_string(), s(f)));
                }
                tebako_json::Value::Object(members)
            })
            .collect());
        vec![
            (
                "precompiled_declared",
                tebako_json::Value::Bool(self.declared),
            ),
            ("precompiled", assets),
            (
                "precompiled_source_date_epoch",
                self.source_date_epoch
                    .map(|e| tebako_json::Value::Number(e.to_string()))
                    .unwrap_or(tebako_json::Value::Null),
            ),
            (
                "ignored_precompiled_kinds",
                arr(self.ignored.iter().map(|k| s(k)).collect()),
            ),
            (
                "precompiled_diagnostics",
                arr(self.diagnostics.iter().map(|d| s(d)).collect()),
            ),
            (
                "precompiled_error",
                self.error
                    .as_deref()
                    .map(s)
                    .unwrap_or(tebako_json::Value::Null),
            ),
        ]
    }

    /// The block's human lines (one per declared archive plus the
    /// default-not-a-lock note, or the not-declared / refused line).
    pub fn human_lines(&self) -> Vec<String> {
        if let Some(err) = &self.error {
            return vec![format!("precompiled: refused — {err}")];
        }
        if !self.declared {
            return vec!["precompiled: (not declared — the interpreter boots cold)".to_string()];
        }
        let mut lines = Vec::new();
        for a in &self.assets {
            let mut detail = vec![format!("sha256 {}…", &a.sha256[..12.min(a.sha256.len())])];
            if let Some(n) = a.size_bytes {
                detail.push(format!("{n} bytes"));
            }
            if let Some(f) = &a.flag {
                detail.push(format!("flag {f}"));
            }
            lines.push(format!(
                "precompiled: {} {} ({})",
                a.kind,
                a.path,
                detail.join(", ")
            ));
        }
        for d in &self.diagnostics {
            lines.push(format!("precompiled note: {d}"));
        }
        lines.push(
            "precompiled: default, not a lock — an explicit interpreter flag, env var or payload interp_env wins (spec 17 §2.2b)"
                .to_string(),
        );
        lines
    }

    /// The one-line suffix for list rows (`tebako info runtimes`).
    pub fn human_suffix(&self) -> String {
        if self.error.is_some() {
            return ", precompiled refused".to_string();
        }
        if self.declared {
            return format!(", precompiled {}", self.kinds().join("+"));
        }
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_declared_block_renders_assets_and_the_default_note() {
        let p: Precompiled = {
            let v = tebako_json::parse(
                r#"{"precompiled": {"reproducible": true, "source_date_epoch": 3, "assets": [{"kind": "java-cds", "path": "/lib/tebako/precompiled/app.jsa", "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef", "size_bytes": 42, "flag": "-XX:SharedArchiveFile="}]}}"#,
            )
            .unwrap();
            Precompiled::parse(&v).unwrap().unwrap()
        };
        let r = PrecompiledReport::from_declared(&p);
        assert!(r.declared());
        assert_eq!(r.kinds(), vec!["java-cds"]);
        assert_eq!(r.error(), None);
        let members = r.json_members();
        let get = |k: &str| {
            members
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.clone())
        };
        assert_eq!(
            get("precompiled_declared"),
            Some(tebako_json::Value::Bool(true))
        );
        assert_eq!(
            get("precompiled_source_date_epoch"),
            Some(tebako_json::Value::Number("3".into()))
        );
        let lines = r.human_lines();
        assert!(
            lines[0].contains("java-cds /lib/tebako/precompiled/app.jsa"),
            "{lines:?}"
        );
        assert!(
            lines[0].contains("flag -XX:SharedArchiveFile="),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l.contains("default, not a lock")),
            "{lines:?}"
        );
        assert_eq!(r.human_suffix(), ", precompiled java-cds");
    }

    #[test]
    fn an_absent_block_and_a_refusal_are_distinct_and_named() {
        let absent = PrecompiledReport::not_declared();
        assert!(!absent.declared());
        assert_eq!(absent.error(), None);
        assert_eq!(absent.human_suffix(), "");
        assert!(absent.human_lines()[0].contains("not declared"));

        let refused =
            PrecompiledReport::refused("the entry's precompiled declares reproducible: false");
        assert!(!refused.declared());
        assert_eq!(
            refused.error(),
            Some("the entry's precompiled declares reproducible: false")
        );
        assert!(refused.human_lines()[0].contains("refused — the entry's precompiled"));
        assert_eq!(refused.human_suffix(), ", precompiled refused");
    }
}
