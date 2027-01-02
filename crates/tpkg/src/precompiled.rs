//! The runtime release card's additive `precompiled` capability block
//! (spec 17 §2.2b, `runtime-manifest.yaml` MINOR 6, tebako#1439).
//!
//! A runtime release-index entry declares the precompiled interpreter
//! state its env image carries through the additive `precompiled` map:
//!
//! ```text
//! precompiled:
//!   reproducible: true            # required; false is refused by name
//!   source_date_epoch: 0          # optional pin (the factory's epoch)
//!   assets:                       # required, non-empty
//!     - kind: java-cds            # python-pyc | java-cds | node-v8cache |
//!                                 #   ruby-index | dotnet-r2r
//!       path: /lib/tebako/precompiled/app.jsa   # in-image POSIX-absolute
//!       sha256: <64 lowercase hex>
//!       size_bytes: 123456      # optional
//!       flag: "-XX:SharedArchiveFile="   # optional interpreter default
//! ```
//!
//! The runtime factory is the single owner of the declaration (spec 13
//! §2a); the precompiled state itself is a DEFAULT, never a lock (spec
//! 17 §2.2b): a payload that overrides interpreter flags still runs, and
//! a stale or mismatched archive is ignored by name, never refused.
//! The loader injects nothing and never gates resolution on the block —
//! the query surfaces (`tebako runtime capabilities`, `tebako info
//! runtimes`, `tebako inspect --contract`) read it.
//!
//! - **Absent field = not precompiled.** [`Precompiled::parse`] returns
//!   `Ok(None)`; the interpreter boots cold exactly as today.
//! - **Unknown kinds are ignored with a named diagnostic** (forward
//!   vocabulary, the [`crate::capability::Capabilities`] rule) — never a
//!   failure, never a guess.
//! - **A torn or non-deterministic block is refused by name**: the
//!   block declares nothing and the reader's error names the entry and
//!   the offending field — never a silent drop (the `entry_signature` /
//!   `entry_blksum` rule). `reproducible: false` is the determinism
//!   refusal: the factory's twin-run byte-identical gate is what makes
//!   the archive usable at all.

/// The fixed precompiled-state kind vocabulary. Unknown values are
/// future vocabulary — ignored with a diagnostic, never an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PrecompiledKind {
    /// Python bytecode (`__pycache__` `.pyc` compiled at factory time).
    PythonPyc,
    /// Java class-data sharing archive (AppCDS `.jsa`).
    JavaCds,
    /// Node V8 startup snapshot / compile cache.
    NodeV8cache,
    /// Ruby load-path index / precompiled ISeq.
    RubyIndex,
    /// .NET ReadyToRun composite image.
    DotnetR2r,
}

impl PrecompiledKind {
    /// Every kind this reader knows, in vocabulary order.
    pub const ALL: [PrecompiledKind; 5] = [
        PrecompiledKind::PythonPyc,
        PrecompiledKind::JavaCds,
        PrecompiledKind::NodeV8cache,
        PrecompiledKind::RubyIndex,
        PrecompiledKind::DotnetR2r,
    ];

    /// The manifest spelling (exact, lowercase kebab case).
    pub fn name(self) -> &'static str {
        match self {
            PrecompiledKind::PythonPyc => "python-pyc",
            PrecompiledKind::JavaCds => "java-cds",
            PrecompiledKind::NodeV8cache => "node-v8cache",
            PrecompiledKind::RubyIndex => "ruby-index",
            PrecompiledKind::DotnetR2r => "dotnet-r2r",
        }
    }

    /// Parse one manifest spelling; `None` for a string outside the
    /// vocabulary (the caller records the named diagnostic).
    pub fn parse(raw: &str) -> Option<PrecompiledKind> {
        PrecompiledKind::ALL.into_iter().find(|k| k.name() == raw)
    }
}

/// One precompiled archive the env image carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrecompiledAsset {
    /// The engine family the archive serves.
    pub kind: PrecompiledKind,
    /// The archive's in-image path (POSIX-absolute, no `..` segment —
    /// the uniform VFS namespace, spec 17 §1).
    pub path: String,
    /// The archive bytes' sha256 (64 lowercase hex).
    pub sha256: String,
    /// The archive's size in bytes, when declared.
    pub size_bytes: Option<u64>,
    /// The interpreter flag the runtime's DEFAULT composes from `path`
    /// (e.g. `-XX:SharedArchiveFile=`), when the engine needs one. A
    /// default only — an explicit interpreter flag, env var or payload
    /// `interp_env` declaration always overrides it (spec 17 §2.2b).
    pub flag: Option<String>,
}

/// A runtime entry's declared precompiled interpreter state (the
/// `precompiled` block of a release-index entry that carries it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Precompiled {
    /// Known-kind assets, in manifest order.
    assets: Vec<PrecompiledAsset>,
    /// Kind strings outside [`PrecompiledKind::ALL`], in manifest order,
    /// deduplicated — ignored with a named diagnostic.
    unknown: Vec<String>,
    /// The pinned `SOURCE_DATE_EPOCH` the archive was produced at, when
    /// declared (the determinism pin, documentation for the reader).
    pub source_date_epoch: Option<u64>,
}

fn is_sha256(raw: &str) -> bool {
    raw.len() == 64 && raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// An in-image POSIX-absolute path with no `..` segment (the uniform VFS
/// namespace, spec 17 §1).
fn is_in_image_path(raw: &str) -> bool {
    raw.starts_with('/')
        && !raw.ends_with('/')
        && raw.len() > 1
        && !raw.split('/').any(|seg| seg == "..")
}

impl Precompiled {
    /// Parse the additive `precompiled` block of a release-index entry.
    ///
    /// `Ok(None)` = the field is absent (not precompiled — the additive
    /// rule). `Ok(Some)` = the runtime declares its precompiled state;
    /// unknown kinds are recorded for [`Precompiled::diagnostics`]. A
    /// present but torn or non-deterministic block is the named error:
    /// the block declares nothing and is refused by name, never silently
    /// dropped.
    pub fn parse(entry: &tebako_json::Value) -> Result<Option<Precompiled>, String> {
        let Some(node) = entry.find("precompiled") else {
            return Ok(None);
        };
        if !matches!(node, tebako_json::Value::Object(_)) {
            return Err("the entry's precompiled must be a map".to_string());
        }
        match node.find("reproducible") {
            Some(tebako_json::Value::Bool(true)) => {}
            Some(tebako_json::Value::Bool(false)) => {
                return Err(
                    "the entry's precompiled declares reproducible: false — a non-deterministic archive is refused by name (spec 17 §2.2b: no timestamps or random material; the factory's twin-run byte-identical gate)"
                        .to_string(),
                );
            }
            _ => {
                return Err(
                    "the entry's precompiled lacks a usable reproducible bool (required; true declares the twin-run byte-identical determinism gate)"
                        .to_string(),
                );
            }
        }
        let source_date_epoch = match node.find("source_date_epoch") {
            None => None,
            Some(v) => Some(
                v.as_u64()
                    .ok_or_else(|| {
                        "the entry's precompiled.source_date_epoch must be a non-negative integer (the pinned SOURCE_DATE_EPOCH)".to_string()
                    })?,
            ),
        };
        let Some(tebako_json::Value::Array(items)) = node.find("assets") else {
            return Err(
                "the entry's precompiled.assets must be a non-empty list of archive declarations"
                    .to_string(),
            );
        };
        if items.is_empty() {
            return Err(
                "the entry's precompiled.assets is empty — a precompiled declaration names at least one archive"
                    .to_string(),
            );
        }
        let known = PrecompiledKind::ALL
            .iter()
            .map(|k| k.name())
            .collect::<Vec<_>>()
            .join(", ");
        let mut assets = Vec::new();
        let mut unknown: Vec<String> = Vec::new();
        for (i, item) in items.iter().enumerate() {
            if !matches!(item, tebako_json::Value::Object(_)) {
                return Err(format!(
                    "the entry's precompiled.assets[{i}] must be a map (kind, path, sha256)"
                ));
            }
            let kind_raw = item
                .find("kind")
                .and_then(|v| v.as_string())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    format!(
                        "the entry's precompiled.assets[{i}] lacks a usable kind (known vocabulary: {known})"
                    )
                })?;
            let Some(kind) = PrecompiledKind::parse(&kind_raw) else {
                if !unknown.contains(&kind_raw) {
                    unknown.push(kind_raw);
                }
                continue;
            };
            let path = item
                .find("path")
                .and_then(|v| v.as_string())
                .filter(|s| is_in_image_path(s))
                .ok_or_else(|| {
                    format!(
                        "the entry's precompiled.assets[{i}] ({}) lacks a usable path — an in-image POSIX-absolute path with no '..' segment",
                        kind.name()
                    )
                })?;
            let sha256 = item
                .find("sha256")
                .and_then(|v| v.as_string())
                .filter(|s| is_sha256(s))
                .ok_or_else(|| {
                    format!(
                        "the entry's precompiled.assets[{i}] ({}) lacks a usable sha256 (64 lowercase hex)",
                        kind.name()
                    )
                })?;
            let size_bytes = match item.find("size_bytes") {
                None => None,
                Some(v) => Some(v.as_u64().ok_or_else(|| {
                    format!(
                        "the entry's precompiled.assets[{i}] ({}) size_bytes must be a non-negative integer",
                        kind.name()
                    )
                })?),
            };
            let flag = match item.find("flag") {
                None => None,
                Some(v) => Some(
                    v.as_string()
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            format!(
                                "the entry's precompiled.assets[{i}] ({}) flag must be a non-empty string",
                                kind.name()
                            )
                        })?
                        .to_string(),
                ),
            };
            if assets.iter().any(|a: &PrecompiledAsset| a.kind == kind) {
                return Err(format!(
                    "the entry's precompiled.assets declares kind {} twice — one archive per engine family",
                    kind.name()
                ));
            }
            assets.push(PrecompiledAsset {
                kind,
                path,
                sha256,
                size_bytes,
                flag,
            });
        }
        Ok(Some(Precompiled {
            assets,
            unknown,
            source_date_epoch,
        }))
    }

    /// The known-kind archives declared, in manifest order.
    pub fn assets(&self) -> &[PrecompiledAsset] {
        &self.assets
    }

    /// Does the declaration carry an archive of `kind`?
    pub fn has_kind(&self, kind: PrecompiledKind) -> bool {
        self.assets.iter().any(|a| a.kind == kind)
    }

    /// The manifest spellings of the known kinds, manifest order.
    pub fn kinds(&self) -> Vec<&'static str> {
        self.assets.iter().map(|a| a.kind.name()).collect()
    }

    /// The unknown kind strings this reader ignored, manifest order.
    pub fn unknown(&self) -> &[String] {
        &self.unknown
    }

    /// The vocabulary this reader knows, for diagnostics and help.
    pub fn vocabulary() -> Vec<&'static str> {
        PrecompiledKind::ALL.iter().map(|k| k.name()).collect()
    }

    /// Named diagnostics for everything the reader ignored — empty when
    /// the declaration was fully understood.
    pub fn diagnostics(&self) -> Vec<String> {
        let known = Precompiled::vocabulary().join(", ");
        self.unknown
            .iter()
            .map(|raw| {
                format!("unknown precompiled kind \"{raw}\" ignored (known vocabulary: {known})")
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Result<Option<Precompiled>, String> {
        let v = tebako_json::parse(json).expect("test json parses");
        Precompiled::parse(&v)
    }

    const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn valid_asset(kind: &str) -> String {
        format!(
            "{{\"kind\": \"{kind}\", \"path\": \"/lib/tebako/precompiled/x.bin\", \"sha256\": \"{SHA}\"}}"
        )
    }

    #[test]
    fn the_vocabulary_round_trips_every_spelling() {
        for kind in PrecompiledKind::ALL {
            assert_eq!(PrecompiledKind::parse(kind.name()), Some(kind));
        }
        assert_eq!(
            PrecompiledKind::parse("python-pyc"),
            Some(PrecompiledKind::PythonPyc)
        );
        assert_eq!(
            PrecompiledKind::parse("java-cds"),
            Some(PrecompiledKind::JavaCds)
        );
        assert_eq!(
            PrecompiledKind::parse("node-v8cache"),
            Some(PrecompiledKind::NodeV8cache)
        );
        assert_eq!(
            PrecompiledKind::parse("ruby-index"),
            Some(PrecompiledKind::RubyIndex)
        );
        assert_eq!(
            PrecompiledKind::parse("dotnet-r2r"),
            Some(PrecompiledKind::DotnetR2r)
        );
        // Exact spelling only — no case folding, no aliases.
        assert_eq!(PrecompiledKind::parse("JAVA-CDS"), None);
        assert_eq!(PrecompiledKind::parse("java_cds"), None);
    }

    #[test]
    fn an_absent_block_is_not_precompiled() {
        let entry = tebako_json::parse("{\"filename\": \"exe\"}").unwrap();
        assert_eq!(Precompiled::parse(&entry).unwrap(), None);
    }

    #[test]
    fn a_valid_block_round_trips_every_field() {
        let json = format!(
            "{{\"precompiled\": {{\"reproducible\": true, \"source_date_epoch\": 1000, \"assets\": [{{\"kind\": \"java-cds\", \"path\": \"/lib/tebako/precompiled/app.jsa\", \"sha256\": \"{SHA}\", \"size_bytes\": 1234, \"flag\": \"-XX:SharedArchiveFile=\"}}]}}}}"
        );
        let p = parse(&json).unwrap().expect("declared");
        assert_eq!(p.source_date_epoch, Some(1000));
        assert_eq!(p.kinds(), vec!["java-cds"]);
        assert!(p.has_kind(PrecompiledKind::JavaCds));
        assert!(!p.has_kind(PrecompiledKind::RubyIndex));
        let a = &p.assets()[0];
        assert_eq!(a.kind, PrecompiledKind::JavaCds);
        assert_eq!(a.path, "/lib/tebako/precompiled/app.jsa");
        assert_eq!(a.sha256, SHA);
        assert_eq!(a.size_bytes, Some(1234));
        assert_eq!(a.flag.as_deref(), Some("-XX:SharedArchiveFile="));
        assert!(p.diagnostics().is_empty(), "{:?}", p.diagnostics());
    }

    #[test]
    fn optional_fields_may_be_omitted() {
        let json = format!(
            "{{\"precompiled\": {{\"reproducible\": true, \"assets\": [{}]}}}}",
            valid_asset("python-pyc")
        );
        let p = parse(&json).unwrap().expect("declared");
        assert_eq!(p.source_date_epoch, None);
        assert_eq!(p.kinds(), vec!["python-pyc"]);
        assert_eq!(p.assets()[0].size_bytes, None);
        assert_eq!(p.assets()[0].flag, None);
    }

    #[test]
    fn an_unknown_kind_is_ignored_with_a_named_diagnostic() {
        let json = format!(
            "{{\"precompiled\": {{\"reproducible\": true, \"assets\": [{}, {}]}}}}",
            valid_asset("java-cds"),
            valid_asset("wasm-aot")
        );
        let p = parse(&json).unwrap().expect("declared");
        assert_eq!(p.kinds(), vec!["java-cds"]);
        assert_eq!(p.unknown(), &["wasm-aot".to_string()]);
        let diags = p.diagnostics();
        assert_eq!(diags.len(), 1);
        assert!(diags[0].contains("\"wasm-aot\""), "{}", diags[0]);
        assert!(
            diags[0].contains("unknown precompiled kind"),
            "{}",
            diags[0]
        );
        assert!(diags[0].contains("java-cds"), "{}", diags[0]);
    }

    /// The schema card (docs/spec/schemas/runtime-manifest.yaml) and this
    /// reader must not drift: the MINOR that added the block, the block's
    /// optionality, its required fields and the kind vocabulary are
    /// pinned here (the covenant_schema.rs precedent).
    #[test]
    fn schema_card_declares_the_precompiled_block_and_its_vocabulary() {
        let card: serde_norway::Value = serde_norway::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/spec/schemas/runtime-manifest.yaml"
        )))
        .expect("runtime-manifest schema card parses");
        assert_eq!(
            card.get("schema").and_then(|v| v.as_str()),
            Some("runtime-manifest")
        );
        assert_eq!(card.get("schema_minor").and_then(|v| v.as_u64()), Some(6));
        let block = card.get("grammar").and_then(|g| g.get("precompiled"));
        let block = block.expect("grammar.precompiled declared");
        assert_eq!(block.get("required").and_then(|v| v.as_bool()), Some(false));
        let fields = block.get("fields").expect("precompiled.fields");
        assert_eq!(
            fields
                .get("reproducible")
                .and_then(|f| f.get("required"))
                .and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            fields
                .get("reproducible")
                .and_then(|f| f.get("const"))
                .and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            fields
                .get("assets")
                .and_then(|f| f.get("required"))
                .and_then(|v| v.as_bool()),
            Some(true)
        );
        let vocabulary: Vec<String> = fields
            .get("assets")
            .and_then(|a| a.get("entry"))
            .and_then(|e| e.get("kind"))
            .and_then(|k| k.get("vocabulary"))
            .and_then(|v| v.as_sequence())
            .expect("assets.entry.kind.vocabulary")
            .iter()
            .map(|v| v.as_str().expect("vocabulary string").to_string())
            .collect();
        assert_eq!(vocabulary, Precompiled::vocabulary());
        // The block itself is additive: the schema's grammar still declares
        // every earlier field beside it, so a card with or without the
        // block validates against the same grammar.
        let grammar = card.get("grammar").and_then(|g| g.as_mapping()).unwrap();
        for earlier in [
            "schema_version",
            "era",
            "contract_version",
            "mount_root",
            "capabilities",
        ] {
            assert!(
                grammar.contains_key(serde_norway::Value::String(earlier.to_string())),
                "{earlier}"
            );
        }
    }

    #[test]
    fn a_torn_block_is_refused_by_name() {
        // Not a map.
        let err = parse("{\"precompiled\": \"yes\"}").unwrap_err();
        assert!(err.contains("precompiled must be a map"), "{err}");
        // Missing / non-bool reproducible.
        for bad in [
            format!(
                "{{\"precompiled\": {{\"assets\": [{}]}}}}",
                valid_asset("java-cds")
            ),
            format!(
                "{{\"precompiled\": {{\"reproducible\": \"true\", \"assets\": [{}]}}}}",
                valid_asset("java-cds")
            ),
        ] {
            let err = parse(&bad).unwrap_err();
            assert!(err.contains("reproducible"), "{bad} -> {err}");
        }
        // Non-deterministic declaration refused by name.
        let err = parse(&format!(
            "{{\"precompiled\": {{\"reproducible\": false, \"assets\": [{}]}}}}",
            valid_asset("java-cds")
        ))
        .unwrap_err();
        assert!(err.contains("reproducible: false"), "{err}");
        assert!(err.contains("refused by name"), "{err}");
        // Missing / empty / non-array assets.
        for bad in [
            "{\"precompiled\": {\"reproducible\": true}}",
            "{\"precompiled\": {\"reproducible\": true, \"assets\": []}}",
            "{\"precompiled\": {\"reproducible\": true, \"assets\": \"x\"}}",
        ] {
            let err = parse(bad).unwrap_err();
            assert!(err.contains("precompiled.assets"), "{bad} -> {err}");
        }
        // Bad sha256 / bad path / bad kind / bad size / bad flag.
        let bad_sha = "{\"precompiled\": {\"reproducible\": true, \"assets\": [{\"kind\": \"java-cds\", \"path\": \"/a\", \"sha256\": \"ABCD\"}]}}".to_string();
        assert!(parse(&bad_sha).unwrap_err().contains("sha256"));
        let upper = format!(
            "{{\"precompiled\": {{\"reproducible\": true, \"assets\": [{{\"kind\": \"java-cds\", \"path\": \"/a\", \"sha256\": \"{}\"}}]}}}}",
            "A".repeat(64)
        );
        assert!(parse(&upper).unwrap_err().contains("sha256"));
        for bad_path in ["", "relative/path", "/a/../b", "/a/"] {
            let bad = format!(
                "{{\"precompiled\": {{\"reproducible\": true, \"assets\": [{{\"kind\": \"java-cds\", \"path\": \"{bad_path}\", \"sha256\": \"{SHA}\"}}]}}}}"
            );
            assert!(
                parse(&bad).unwrap_err().contains("path"),
                "{bad_path} must be refused by name"
            );
        }
        let no_kind = format!(
            "{{\"precompiled\": {{\"reproducible\": true, \"assets\": [{{\"path\": \"/a\", \"sha256\": \"{SHA}\"}}]}}}}"
        );
        let err = parse(&no_kind).unwrap_err();
        assert!(err.contains("lacks a usable kind"), "{err}");
        assert!(err.contains("java-cds"), "{err}");
        let bad_size = format!(
            "{{\"precompiled\": {{\"reproducible\": true, \"assets\": [{{\"kind\": \"java-cds\", \"path\": \"/a\", \"sha256\": \"{SHA}\", \"size_bytes\": -1}}]}}}}"
        );
        assert!(parse(&bad_size).unwrap_err().contains("size_bytes"));
        let bad_flag = format!(
            "{{\"precompiled\": {{\"reproducible\": true, \"assets\": [{{\"kind\": \"java-cds\", \"path\": \"/a\", \"sha256\": \"{SHA}\", \"flag\": \"\"}}]}}}}"
        );
        assert!(parse(&bad_flag).unwrap_err().contains("flag"));
        let bad_epoch = format!(
            "{{\"precompiled\": {{\"reproducible\": true, \"source_date_epoch\": \"soon\", \"assets\": [{}]}}}}",
            valid_asset("java-cds")
        );
        assert!(parse(&bad_epoch).unwrap_err().contains("source_date_epoch"));
        // Duplicate kind: one archive per engine family.
        let dup = format!(
            "{{\"precompiled\": {{\"reproducible\": true, \"assets\": [{}, {}]}}}}",
            valid_asset("java-cds"),
            valid_asset("java-cds")
        );
        let err = parse(&dup).unwrap_err();
        assert!(err.contains("declares kind java-cds twice"), "{err}");
    }
}
