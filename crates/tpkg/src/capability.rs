//! The runtime capability vocabulary (spec 13 §2a, spec 17 §2.2a).
//!
//! A runtime release-index entry declares the build features of one
//! runtime line × platform through the additive `capabilities` array:
//!
//! ```text
//! capabilities: ["zjit" | "yjit" | "jit" | "free_threaded" | "musl" | "sdk" | "windows_signed"]
//! ```
//!
//! The runtime factory is the single owner of the declaration (spec 13
//! §2a); the loader's JIT policy ([`crate::jit`]), the CLI query
//! surfaces and the published coverage matrix read it, so a new runtime
//! line or flavor needs manifest data, never a product-code special case.
//!
//! - **Absent field = legacy manifest.** [`Capabilities::parse`] returns
//!   `None`; the caller falls back to the version-based JIT heuristic
//!   (spec 17 §2.2a).
//! - **Unknown strings are ignored with a named diagnostic** (a
//!   capability a future factory added) — never a failure, never a
//!   guess. [`Capabilities::diagnostics`] names each ignored item.
//! - **A present but torn value** (not an array, or a non-string member)
//!   declares nothing and yields the same named diagnostic: when the
//!   manifest spoke, the reader never guesses the legacy heuristic.
//!   An array with no known capability (e.g. only `jit`, which names the
//!   generic switch) is a declaration of "no JIT default".

/// The fixed capability vocabulary. Unknown values are future vocabulary
/// — ignored with a diagnostic, never an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Capability {
    /// Ruby ZJIT compiled in (`RUBY_ZJIT_ENABLE`).
    Zjit,
    /// Ruby YJIT compiled in (`RUBY_YJIT_ENABLE`).
    Yjit,
    /// A generic interpreter JIT is compiled in (the engine's own switch;
    /// implies no loader-chosen default — spec 17 §2.2a).
    Jit,
    /// The interpreter supports free-threaded mode.
    FreeThreaded,
    /// The runtime is built against musl libc.
    Musl,
    /// An SDK / build-header facet ships beside the runtime.
    Sdk,
    /// The Windows assets are Authenticode-signed.
    WindowsSigned,
}

impl Capability {
    /// Every capability this reader knows, in vocabulary order.
    pub const ALL: [Capability; 7] = [
        Capability::Zjit,
        Capability::Yjit,
        Capability::Jit,
        Capability::FreeThreaded,
        Capability::Musl,
        Capability::Sdk,
        Capability::WindowsSigned,
    ];

    /// The manifest spelling (exact, lowercase snake case).
    pub fn name(self) -> &'static str {
        match self {
            Capability::Zjit => "zjit",
            Capability::Yjit => "yjit",
            Capability::Jit => "jit",
            Capability::FreeThreaded => "free_threaded",
            Capability::Musl => "musl",
            Capability::Sdk => "sdk",
            Capability::WindowsSigned => "windows_signed",
        }
    }

    /// Parse one manifest spelling; `None` for a string outside the
    /// vocabulary (the caller records the named diagnostic).
    pub fn parse(raw: &str) -> Option<Capability> {
        Capability::ALL.into_iter().find(|c| c.name() == raw)
    }
}

/// A runtime entry's declared capabilities (the `capabilities` field of
/// a release-index entry that carries it).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// Known capabilities, in manifest order, deduplicated.
    declared: Vec<Capability>,
    /// Strings outside [`Capability::ALL`], in manifest order,
    /// deduplicated — ignored with a named diagnostic.
    unknown: Vec<String>,
    /// Non-string members found in the array (count) — ignored with a
    /// named diagnostic.
    non_string: usize,
    /// `capabilities` is present but not an array — declares nothing,
    /// ignored with a named diagnostic.
    torn: bool,
}

impl Capabilities {
    /// Parse the additive `capabilities` field of a release-index entry.
    ///
    /// `None` = the field is absent (a legacy manifest — the caller uses
    /// the version-based fallback). `Some` = the runtime declares its
    /// capabilities; unknown strings and torn members are recorded for
    /// [`Capabilities::diagnostics`], never an error.
    pub fn parse(entry: &tebako_json::Value) -> Option<Capabilities> {
        let node = entry.find("capabilities")?;
        let mut caps = Capabilities::default();
        let tebako_json::Value::Array(items) = node else {
            caps.torn = true;
            return Some(caps);
        };
        for item in items {
            match item {
                tebako_json::Value::String(raw) => match Capability::parse(raw) {
                    Some(cap) => {
                        if !caps.declared.contains(&cap) {
                            caps.declared.push(cap);
                        }
                    }
                    None => {
                        if !caps.unknown.contains(raw) {
                            caps.unknown.push(raw.clone());
                        }
                    }
                },
                _ => caps.non_string += 1,
            }
        }
        Some(caps)
    }

    /// The known capabilities declared, in manifest order.
    pub fn declared(&self) -> &[Capability] {
        &self.declared
    }

    /// Is `cap` declared?
    pub fn has(&self, cap: Capability) -> bool {
        self.declared.contains(&cap)
    }

    /// The manifest spellings of the known capabilities, manifest order.
    pub fn names(&self) -> Vec<&'static str> {
        self.declared.iter().map(|c| c.name()).collect()
    }

    /// The unknown strings this reader ignored, manifest order.
    pub fn unknown(&self) -> &[String] {
        &self.unknown
    }

    /// The vocabulary this reader knows, for diagnostics and help.
    pub fn vocabulary() -> Vec<&'static str> {
        Capability::ALL.iter().map(|c| c.name()).collect()
    }

    /// Named diagnostics for everything the reader ignored — empty when
    /// the declaration was fully understood. Each line names the raw
    /// value (or the torn shape) and what was done with it.
    pub fn diagnostics(&self) -> Vec<String> {
        let known = Capabilities::vocabulary().join(", ");
        let mut out = Vec::new();
        if self.torn {
            out.push(format!(
                "runtime capabilities is not an array — ignored; no capabilities are declared by this entry (known vocabulary: {known})"
            ));
        }
        for raw in &self.unknown {
            out.push(format!(
                "unknown runtime capability \"{raw}\" ignored (known vocabulary: {known})"
            ));
        }
        if self.non_string > 0 {
            out.push(format!(
                "runtime capabilities ignores {} non-string member{} (every capability is a string; known vocabulary: {known})",
                self.non_string,
                if self.non_string == 1 { "" } else { "s" }
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps(json: &str) -> Option<Capabilities> {
        let v = tebako_json::parse(json).expect("test json parses");
        Capabilities::parse(&v)
    }

    #[test]
    fn the_vocabulary_round_trips_every_spelling() {
        for cap in Capability::ALL {
            assert_eq!(Capability::parse(cap.name()), Some(cap), "{}", cap.name());
        }
        assert_eq!(Capability::parse("zjit"), Some(Capability::Zjit));
        assert_eq!(Capability::parse("yjit"), Some(Capability::Yjit));
        assert_eq!(Capability::parse("jit"), Some(Capability::Jit));
        assert_eq!(
            Capability::parse("free_threaded"),
            Some(Capability::FreeThreaded)
        );
        assert_eq!(Capability::parse("musl"), Some(Capability::Musl));
        assert_eq!(Capability::parse("sdk"), Some(Capability::Sdk));
        assert_eq!(
            Capability::parse("windows_signed"),
            Some(Capability::WindowsSigned)
        );
        // Exact spelling only — no case folding, no aliases.
        assert_eq!(Capability::parse("ZJIT"), None);
        assert_eq!(Capability::parse("free-threaded"), None);
    }

    #[test]
    fn an_absent_field_is_a_legacy_manifest() {
        assert_eq!(caps("{\"filename\": \"x\"}"), None);
    }

    #[test]
    fn known_capabilities_parse_in_manifest_order_deduplicated() {
        let c = caps(
            r#"{"capabilities": ["musl", "zjit", "free_threaded", "zjit", "sdk", "windows_signed"]}"#,
        )
        .expect("declared");
        assert_eq!(
            c.names(),
            vec!["musl", "zjit", "free_threaded", "sdk", "windows_signed"]
        );
        assert!(c.has(Capability::Zjit));
        assert!(!c.has(Capability::Yjit));
        assert!(c.diagnostics().is_empty(), "{:?}", c.diagnostics());
    }

    #[test]
    fn an_empty_or_no_jit_declaration_is_still_a_declaration() {
        let empty = caps(r#"{"capabilities": []}"#).expect("declared");
        assert!(empty.declared().is_empty());
        assert!(empty.diagnostics().is_empty());
        let jit_only = caps(r#"{"capabilities": ["jit"]}"#).expect("declared");
        assert!(jit_only.has(Capability::Jit));
        assert!(!jit_only.has(Capability::Zjit));
    }

    #[test]
    fn an_unknown_capability_is_ignored_with_a_named_diagnostic() {
        let c = caps(r#"{"capabilities": ["zjit", "parjit", "parjit", "future_thing"]}"#)
            .expect("declared");
        // The known capability still lands; the unknowns never fail it.
        assert_eq!(c.names(), vec!["zjit"]);
        assert_eq!(
            c.unknown(),
            &["parjit".to_string(), "future_thing".to_string()]
        );
        let diags = c.diagnostics();
        assert_eq!(diags.len(), 2);
        assert!(diags[0].contains("\"parjit\""), "{}", diags[0]);
        assert!(
            diags[0].contains("unknown runtime capability"),
            "{}",
            diags[0]
        );
        assert!(diags[0].contains("zjit"), "{}", diags[0]);
        assert!(diags[1].contains("\"future_thing\""), "{}", diags[1]);
    }

    #[test]
    fn a_torn_value_declares_nothing_with_a_named_diagnostic() {
        // Present but not an array.
        let torn = caps(r#"{"capabilities": "zjit"}"#).expect("declared");
        assert!(torn.declared().is_empty());
        let diags = torn.diagnostics();
        assert_eq!(diags.len(), 1);
        assert!(diags[0].contains("not an array"), "{}", diags[0]);
        // Non-string members are ignored by name, the strings still land.
        let mixed = caps(r#"{"capabilities": ["yjit", 7, true]}"#).expect("declared");
        assert_eq!(mixed.names(), vec!["yjit"]);
        let diags = mixed.diagnostics();
        assert_eq!(diags.len(), 1);
        assert!(diags[0].contains("2 non-string members"), "{}", diags[0]);
    }
}
