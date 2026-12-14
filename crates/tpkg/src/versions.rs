//! Dotted-version comparison and requirement-constraint matching
//! (spec 05 §5 compatibility model).
//!
//! Two constraint forms, one matcher:
//! - **range** (`>= 3.3, < 5.0`) — pure-language payloads; any newer
//!   runtime within the range works;
//! - **abi-line** (`~> 3.3.0`) — native-extension payloads lock to the
//!   ABI line they were built against (pessimistic / rubygems semantics:
//!   `~> 3.3.0` means `>= 3.3.0, < 3.4`; `~> 3.3` means `>= 3.3, < 4`).
//!
//! Hand-rolled (no semver crate): the loaders keep bootstrap size
//! discipline. Versions are dot-separated components; missing components
//! are zero. Within one component (spec 05 §5's ordering rule): a leading
//! numeric prefix compares numerically (`1.10 > 1.9`); at an equal prefix
//! a PLAIN component ranks ABOVE a suffixed one (`3.13.15 > 3.13.15-jit`
//! — semver's release > prerelease rule, so a factory's build variant
//! never silently outranks its plain twin in a newest-satisfying pick);
//! two suffixes order lexicographically; a component without a numeric
//! prefix falls back to whole-component string order. Constraint MATCHING
//! is unaffected by the ordering rule: a variant version still satisfies
//! an open constraint (a platform where ONLY the variant exists still
//! resolves) — it just never wins a max pick against the plain twin.
//!
//! Since payload-manifest schema_minor 12 the constraint grammar (spec 03)
//! admits the same suffixed component shape versions carry, so an exact
//! pin can NAME a variant line (`= 1.16.9-ruby4.0` — spec 03 §2.8's
//! binding rule against a line-split base). Matching semantics: equality
//! clauses are suffix-exact (`= 1.16.9` never matches `1.16.9-ruby4.0`);
//! ordering clauses follow [`compare()`] unchanged (a plain bound excludes
//! variants ranking below it; a suffixed bound admits its own line
//! upward); `~>` computes its upper bound from the numeric core.
//!
//! Constraint GRAMMAR is not re-implemented here: [`Constraint`] (the
//! manifest model) validates at parse (spec 03 — the unified model), and
//! [`from_validated`] only clause-splits that validated string into the
//! evaluable form. [`parse_constraint`] (for the few raw-string callers)
//! is validate-then-split.
//!
//! **Placement (spec 00 §10 SSOT):** the spec 05 §5 evaluation semantics
//! have exactly ONE owner — this module. tebako-shim (dispatch),
//! tebako-cli (install/compose/check) and tebako-driver (spec 30 §2's
//! spawn-time runtime-edge resolution) all consume it from here; the
//! shim's pre-move private copy is retired (spec 30). The wrapper-factory
//! release-tag grammar (spec 13 §4a, tebako#1248) lives here too —
//! [`parse_release_tag`] / [`release_tag_line`] / [`flavor_for_line`],
//! the one owner the factories' guards assert parity with.

use std::cmp::Ordering;

use crate::ManifestError;

fn components(v: &str) -> Vec<&str> {
    v.split('.').collect()
}

/// Split a component into its leading numeric prefix and the optional
/// non-numeric suffix (`15-jit` → `(15, Some("-jit"))`, `15` →
/// `(15, None)`). A component with no leading digit (or a prefix too big
/// for u64) has no numeric prefix and falls back to string order.
fn numeric_prefix(c: &str) -> Option<(u64, Option<&str>)> {
    let digits = c.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let (num, rest) = c.split_at(digits);
    let n = num.parse::<u64>().ok()?;
    Some((n, if rest.is_empty() { None } else { Some(rest) }))
}

fn compare_component(a: &str, b: &str) -> Ordering {
    match (numeric_prefix(a), numeric_prefix(b)) {
        (Some((x, sx)), Some((y, sy))) => x.cmp(&y).then_with(|| match (sx, sy) {
            (None, None) => Ordering::Equal,
            // The plain-wins rule (spec 05 §5): release > prerelease.
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(s), Some(t)) => s.cmp(t),
        }),
        _ => a.cmp(b),
    }
}

/// Compare two dotted versions (`1.2` == `1.2.0`, `1.10` > `1.9`,
/// `3.13.15` > `3.13.15-jit` — the plain-wins rule, spec 05 §5).
pub fn compare(a: &str, b: &str) -> Ordering {
    let (ca, cb) = (components(a), components(b));
    for i in 0..ca.len().max(cb.len()) {
        let (x, y) = (
            ca.get(i).copied().unwrap_or("0"),
            cb.get(i).copied().unwrap_or("0"),
        );
        let ord = compare_component(x, y);
        if ord != Ordering::Equal {
            return ord;
        }
    }
    Ordering::Equal
}

/// The language part of a composite runtime version (tebako#842). A
/// runtime factory's registry row version is `<lang>[-<flavor>]-<wrapper>`
/// — the factory's own tebako line trails it as a dash plus at least two
/// dot-separated numeric components (ruby `4.0.7-0.17.1`, python
/// `3.13.15-jit-0.2.7`). The wrapper is never part of the version a
/// runtime constraint names, so the matcher derives the language part
/// when a registry row does not carry `language_version` explicitly. A
/// string without the wrapper shape returns whole: a plain `4.0.7`, a
/// flavor label (`3.13.15-jit`), and a payload variant label
/// (`1.16.9-ruby4.0` — the label's components are not all numeric).
pub fn language_part(version: &str) -> &str {
    let Some((head, tail)) = version.rsplit_once('-') else {
        return version;
    };
    let mut parts = 0usize;
    let mut numeric = true;
    for c in tail.split('.') {
        parts += 1;
        if c.is_empty() || !c.bytes().all(|b| b.is_ascii_digit()) {
            numeric = false;
        }
    }
    if numeric && parts >= 2 && !head.is_empty() {
        head
    } else {
        version
    }
}

/// The payload min-runtime floor (spec 03 §2.9, schema_minor 15,
/// tebako#666): a runtime whose own tebako version is BELOW the floor
/// the payload declares is stale for that payload — resolution skips it
/// (spec 05 §5) and the runtime's driver refuses the manifest by name
/// (spec 17 §8).
pub fn below_floor(tebako_version: &str, floor: &str) -> bool {
    compare(tebako_version, floor) == Ordering::Less
}

/// The sharded release-tag era (spec 36 §6): tebako ≥ 0.17 publishes
/// per-line shard tags (`v<tebako>-<engine><line>`) — from 0.17.1
/// per-platform (`v<tebako>-<engine><line>-<platform>`); the ≤ 0.16
/// era's monolithic `v<tebako>` tags are immutable. A pre-release
/// suffix rides its numeric line (`0.17.0-rc1` is the sharded era). ONE
/// owner (spec 00 §10): every tag-probe order derives from here.
pub fn sharded_release_era(tebako_version: &str) -> bool {
    let bare = tebako_version.strip_prefix('v').unwrap_or(tebako_version);
    let numeric = bare.split('-').next().unwrap_or(bare);
    let mut parts = numeric.split('.').map(|p| p.parse::<u64>().unwrap_or(0));
    let triple = (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    );
    triple >= (0, 17, 0)
}

/// A parsed wrapper-factory release tag (spec 13 §4a, tebako#1248).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReleaseTag<'a> {
    /// The tebako tools line the tag publishes (`v2.8.103-2` → `2.8.103`).
    pub line: &'a str,
    /// The release serial — `None` on the line's first release.
    pub serial: Option<u64>,
}

/// The tag→flavor mapping's refusal shapes (spec 13 §4a).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlavorMapError {
    /// The tag's line matches no flavor's wrapper line.
    NoMatch,
    /// The tag's line matches more than one flavor — the refused
    /// collision (two flavors on one line).
    Ambiguous,
}

/// The spec 13 §4a `<line>` shape: dotted decimals, at least two
/// components, dash-free by construction (a dash never reaches here —
/// the caller splits it off first).
fn line_shape(s: &str) -> bool {
    let mut components = 0usize;
    for c in s.split('.') {
        if c.is_empty() || !c.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        components += 1;
    }
    components >= 2
}

/// `<line>[-<N>]` split under the spec 13 §4a grammar: the serial is
/// the trailing dash-segment exactly when it is ASCII digits, and the
/// grammar admits it only at >= 2 (the first release carries no
/// suffix). Anything else with a dash is not this grammar.
fn split_serial(bare: &str) -> Option<(&str, Option<u64>)> {
    match bare.rsplit_once('-') {
        Some((head, tail)) if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) => {
            let serial = tail.parse::<u64>().ok()?;
            (serial >= 2 && line_shape(head)).then_some((head, Some(serial)))
        }
        Some(_) => None,
        None => line_shape(bare).then_some((bare, None)),
    }
}

/// Parse a wrapper-factory release tag under the spec 13 §4a grammar
/// (tebako#1248): `v<line>` for a line's first release, `v<line>-<N>`
/// for a later one — `<N>` ASCII digits, integer >= 2. The leading `v`
/// is the factory convention and is required. ONE owner (spec 00 §10):
/// the factories' publish guards assert parity with this parse.
/// `None` for every other shape — `v2.8.103-1` (the first release
/// carries no suffix), `v2.8.103-a`, `v2.8.103-2-1`, a dash-carrying
/// line.
pub fn parse_release_tag(tag: &str) -> Option<ReleaseTag<'_>> {
    let bare = tag.strip_prefix('v')?;
    split_serial(bare).map(|(line, serial)| ReleaseTag { line, serial })
}

/// The tebako line a release tag publishes, for a consumer holding the
/// tag (the shim's registry-row fallback): a spec 13 §4a serial strips,
/// and every other spelling passes through VERBATIM — a consumer never
/// guesses (the guard's refusals are the factory's; an off-grammar tag
/// was never minted by one, and pass-through keeps the pre-grammar
/// behavior for every other tag shape).
pub fn release_tag_line(tag: &str) -> &str {
    let bare = tag.strip_prefix('v').unwrap_or(tag);
    match split_serial(bare) {
        Some((line, Some(_))) => line,
        _ => bare,
    }
}

/// The tag→flavor mapping (spec 13 §4a): a tag publishes exactly the
/// flavor whose wrapper line equals the tag's LINE — the serial is
/// ignored for the mapping, so callers pass the parsed line. `Err` when
/// the line matches zero or several flavors — the guard's two refusals,
/// never a guessed flavor. `flavors` is `(flavor name, wrapper line)`
/// pairs.
pub fn flavor_for_line<'a>(
    line: &str,
    flavors: &'a [(&str, &str)],
) -> Result<&'a str, FlavorMapError> {
    let mut matches = flavors
        .iter()
        .filter(|(_, flavor_line)| *flavor_line == line)
        .map(|(flavor, _)| *flavor);
    let first = matches.next().ok_or(FlavorMapError::NoMatch)?;
    if matches.next().is_some() {
        return Err(FlavorMapError::Ambiguous);
    }
    Ok(first)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
    Pessimistic,
}

#[derive(Debug, Clone)]
struct Clause {
    op: Op,
    version: String,
}

/// A parsed requirement constraint: a comma-separated conjunction of
/// clauses (`>= 3.3, < 5.0`), a single abi-line clause (`~> 3.3.0`), or a
/// bare version (exact match).
#[derive(Debug, Clone)]
pub struct Constraint {
    source: String,
    clauses: Vec<Clause>,
}

/// Validate a raw constraint string and build the evaluable form. The
/// grammar is the manifest model's (the unified grammar); anything
/// fancier than the spec 03 grammar is a named error, never a silent
/// fallback.
pub fn parse_constraint(source: &str) -> Result<Constraint, ManifestError> {
    let validated = crate::Constraint::new(source).map_err(|e| {
        ManifestError::InvalidOwned(
            format!(
                "malformed requirement constraint \"{source}\" ({e}) — expected e.g. \">= 3.3, < 5.0\" or \"~> 3.3.0\""
            ),
        )
    })?;
    Ok(from_validated(&validated))
}

/// Clause-split an already-validated constraint into the evaluable form.
/// The grammar was checked when the [`crate::Constraint`] was built (at
/// manifest parse), so this never fails and never re-validates.
pub fn from_validated(validated: &crate::Constraint) -> Constraint {
    let source = validated.as_str();
    let mut clauses = Vec::new();
    for raw in source.split(',') {
        let part = raw.trim();
        let (op, rest) = if let Some(r) = part.strip_prefix("~>") {
            (Op::Pessimistic, r)
        } else if let Some(r) = part.strip_prefix(">=") {
            (Op::Ge, r)
        } else if let Some(r) = part.strip_prefix("<=") {
            (Op::Le, r)
        } else if let Some(r) = part.strip_prefix("!=") {
            (Op::Ne, r)
        } else if let Some(r) = part.strip_prefix('=') {
            (Op::Eq, r.strip_prefix('=').unwrap_or(r))
        } else if let Some(r) = part.strip_prefix('>') {
            (Op::Gt, r)
        } else if let Some(r) = part.strip_prefix('<') {
            (Op::Lt, r)
        } else {
            (Op::Eq, part)
        };
        clauses.push(Clause {
            op,
            version: rest.trim().to_string(),
        });
    }
    Constraint {
        source: source.to_string(),
        clauses,
    }
}

/// The pessimistic upper bound: drop the last component, increment the
/// new last (`~> 3.3.0` → `< 3.4`; `~> 3.3` → `< 4`; `~> 3` → `< 4`).
/// Components are read by numeric PREFIX (schema_minor 12: a suffixed
/// component contributes its decimals) and the label's own dot counts
/// under the same component model as [`compare()`] — `~> 1.16.9-ruby4.0`
/// is a four-component spelling, so the bound is `< 1.16.10`.
fn pessimistic_upper(version: &str) -> String {
    let mut parts: Vec<u64> = version
        .split('.')
        .map(|c| numeric_prefix(c).map(|(n, _)| n).unwrap_or(0))
        .collect();
    if parts.len() > 1 {
        parts.pop();
    }
    let last = parts.len() - 1;
    parts[last] += 1;
    parts
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(".")
}

impl Constraint {
    pub fn matches(&self, version: &str) -> bool {
        self.clauses.iter().all(|clause| {
            let ord = compare(version, &clause.version);
            match clause.op {
                Op::Eq => ord == Ordering::Equal,
                Op::Ne => ord != Ordering::Equal,
                Op::Gt => ord == Ordering::Greater,
                Op::Ge => ord != Ordering::Less,
                Op::Lt => ord == Ordering::Less,
                Op::Le => ord != Ordering::Greater,
                Op::Pessimistic => {
                    ord != Ordering::Less
                        && compare(version, &pessimistic_upper(&clause.version)) == Ordering::Less
                }
            }
        })
    }

    pub fn source(&self) -> &str {
        &self.source
    }
}

/// The newest version string from an iterator, by [`compare`].
pub fn newest<'a, I>(versions: I) -> Option<String>
where
    I: IntoIterator<Item = &'a String>,
{
    versions.into_iter().max_by(|a, b| compare(a, b)).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_part_strips_only_the_factory_wrapper() {
        // tebako#842: a factory row version trails the factory's own
        // tebako line — dash plus >=2 numeric dotted components.
        assert_eq!(language_part("4.0.7-0.17.1"), "4.0.7");
        assert_eq!(language_part("3.1.6-0.16.23"), "3.1.6");
        assert_eq!(language_part("3.13.15-jit-0.2.7"), "3.13.15-jit");
        assert_eq!(language_part("3.14.7-jit-0.2.0"), "3.14.7-jit");
        assert_eq!(language_part("4.0.7-0.17"), "4.0.7");
        // Shapes that are NOT <lang>-<wrapper> return whole: a plain
        // version, a flavor-only label, and a payload variant label
        // (whose components are not all numeric).
        assert_eq!(language_part("4.0.7"), "4.0.7");
        assert_eq!(language_part("3.13.15-jit"), "3.13.15-jit");
        assert_eq!(language_part("1.16.9-ruby4.0"), "1.16.9-ruby4.0");
        assert_eq!(language_part("34.0.1"), "34.0.1");
        assert_eq!(language_part("-0.17.1"), "-0.17.1");
    }

    #[test]
    fn a_language_pin_anchors_on_the_derived_language_part() {
        // tebako#842's contract: the composite is LESS than its plain
        // language version under the plain-wins rule, so a pin anchored
        // at that version must be matched against the DERIVED part —
        // otherwise every published row is excluded.
        let composite = "4.0.7-0.17.1";
        assert_eq!(compare(composite, "4.0.7"), Ordering::Less);
        for pin in [">= 4.0.7", "= 4.0.7", "~> 4.0.7"] {
            let c = parse_constraint(pin).unwrap();
            assert!(
                !c.matches(composite),
                "{pin} must not match the raw composite"
            );
            assert!(
                c.matches(language_part(composite)),
                "{pin} must match the derived language part"
            );
        }
        // The flavored row derives with its flavor, so a plain pin never
        // matches the jit row and a jit-labeled pin does.
        assert!(parse_constraint("~> 3.13.0")
            .unwrap()
            .matches(language_part("3.13.15-jit-0.2.7")));
        assert!(!parse_constraint("= 3.13.15")
            .unwrap()
            .matches(language_part("3.13.15-jit-0.2.7")));
    }

    #[test]
    fn compare_dotted() {
        assert_eq!(compare("1.2", "1.2.0"), Ordering::Equal);
        assert_eq!(compare("1.10", "1.9"), Ordering::Greater);
        assert!(compare("3.3.5", "3.4.0") == Ordering::Less);
        assert_eq!(compare("4.0.6", "4.0.6"), Ordering::Equal);
    }

    #[test]
    fn below_floor_matches_the_payload_min_runtime_rule() {
        // spec 03 §2.9 (tebako#666): strictly-below is stale; equal or
        // newer serves. Missing components are zero (`2.8` == `2.8.0`).
        assert!(below_floor("2.8.7", "2.8.8"));
        assert!(below_floor("0.16.23", "2.8.8"));
        assert!(!below_floor("2.8.8", "2.8.8"));
        assert!(!below_floor("2.9.0", "2.8.8"));
        assert!(!below_floor("2.8.8", "2.8"));
        assert!(below_floor("2.7", "2.8"));
    }

    #[test]
    fn release_tag_grammar_is_the_locked_serial_shape() {
        // spec 13 §4a (tebako#1248): v<line> or v<line>-<N>, N >= 2.
        let t = parse_release_tag("v2.8.103").unwrap();
        assert_eq!(
            t,
            ReleaseTag {
                line: "2.8.103",
                serial: None
            }
        );
        let t = parse_release_tag("v2.8.103-2").unwrap();
        assert_eq!(
            t,
            ReleaseTag {
                line: "2.8.103",
                serial: Some(2)
            }
        );
        let t = parse_release_tag("v2.8.103-17").unwrap();
        assert_eq!(t.serial, Some(17));
        // The first release carries no suffix — "-1" (and "-0") refused.
        assert_eq!(parse_release_tag("v2.8.103-1"), None);
        assert_eq!(parse_release_tag("v2.8.103-0"), None);
        // A non-digit suffix is not the grammar.
        assert_eq!(parse_release_tag("v2.8.103-a"), None);
        assert_eq!(parse_release_tag("v0.17.0-rc1"), None);
        // One serial, never a chain.
        assert_eq!(parse_release_tag("v2.8.103-2-1"), None);
        // The line is dotted decimals, >= 2 components, dash-free.
        assert_eq!(parse_release_tag("v2"), None);
        assert_eq!(parse_release_tag("v2.8.103-rc.1"), None);
        assert!(parse_release_tag("v2.8").is_some());
        // The factory convention's leading v is required.
        assert_eq!(parse_release_tag("2.8.103"), None);
        assert_eq!(parse_release_tag("v2.8.103-"), None);
    }

    #[test]
    fn release_tag_line_strips_only_a_grammar_serial() {
        assert_eq!(release_tag_line("v2.8.103"), "2.8.103");
        assert_eq!(release_tag_line("v2.8.103-2"), "2.8.103");
        // Off-grammar spellings pass through verbatim — never a guessed
        // line, and the pre-grammar behavior for every other tag shape.
        assert_eq!(release_tag_line("v2.8.103-1"), "2.8.103-1");
        assert_eq!(release_tag_line("v2.8.103-a"), "2.8.103-a");
        assert_eq!(release_tag_line("v0.17.0-rc1"), "0.17.0-rc1");
        assert_eq!(release_tag_line("2.8.103"), "2.8.103");
    }

    #[test]
    fn the_flavor_mapping_ignores_the_serial_and_refuses_collisions() {
        // spec 13 §4a: one releasable line per flavor; the serial is
        // ignored for the mapping.
        let flavors = [("native", "2.8.103"), ("jvm", "2.8.102")];
        let tag = parse_release_tag("v2.8.103-2").unwrap();
        assert_eq!(flavor_for_line(tag.line, &flavors), Ok("native"));
        let tag = parse_release_tag("v2.8.103").unwrap();
        assert_eq!(flavor_for_line(tag.line, &flavors), Ok("native"));
        // A line no flavor serves.
        let tag = parse_release_tag("v2.8.104").unwrap();
        assert_eq!(
            flavor_for_line(tag.line, &flavors),
            Err(FlavorMapError::NoMatch)
        );
        // Two flavors on one line — the truffleruby v2.8.103 collision
        // (tag run 49204105871), refused.
        let collided = [("native", "2.8.103"), ("jvm", "2.8.103")];
        let tag = parse_release_tag("v2.8.103-2").unwrap();
        assert_eq!(
            flavor_for_line(tag.line, &collided),
            Err(FlavorMapError::Ambiguous)
        );
    }

    #[test]
    fn sharded_release_era_is_the_locked_boundary() {
        // spec 36 §6: ≥ 0.17 shards; a pre-release suffix rides its
        // numeric line; a leading `v` is spelling, not data.
        assert!(sharded_release_era("0.17.0"));
        assert!(sharded_release_era("0.17.1"));
        assert!(sharded_release_era("0.17.0-rc1"));
        assert!(sharded_release_era("v0.17.1"));
        assert!(sharded_release_era("2.0.0"));
        assert!(!sharded_release_era("0.16.32"));
        assert!(!sharded_release_era("0.16.99-rc2"));
        assert!(!sharded_release_era("v0.16.28"));
    }

    #[test]
    fn plain_wins_over_a_variant_suffix() {
        // spec 05 §5: at an equal numeric prefix, plain ranks ABOVE
        // suffixed (semver's release > prerelease rule) — a factory's
        // build variant never outranks its plain twin in a max pick.
        assert_eq!(compare("3.13.15", "3.13.15-jit"), Ordering::Greater);
        assert_eq!(compare("3.13.15-jit", "3.13.15"), Ordering::Less);
        assert_eq!(compare("3.13.15-jit", "3.13.15-jit"), Ordering::Equal);
        // two suffixes order lexicographically
        assert_eq!(compare("3.13.15-a", "3.13.15-jit"), Ordering::Less);
        // numeric dominance is unchanged across the suffix boundary
        assert_eq!(compare("3.13.16-jit", "3.13.15"), Ordering::Greater);
        assert_eq!(compare("3.13.15-jit", "3.13.16"), Ordering::Less);
        assert_eq!(compare("1.10", "1.9"), Ordering::Greater);
        // a component with no numeric prefix keeps whole-string order
        assert_eq!(compare("1.2.rc1", "1.2.rc2"), Ordering::Less);
        // and the max pick over twins lands on the plain
        let vs = vec![
            "3.13.15-jit".to_string(),
            "3.13.15".to_string(),
            "3.13.9".to_string(),
        ];
        assert_eq!(newest(&vs).as_deref(), Some("3.13.15"));
    }

    #[test]
    fn variant_matching_is_unchanged_only_the_pick_changes() {
        // An open constraint still MATCHES the variant (a platform where
        // only the variant exists still resolves)…
        let c = parse_constraint("~> 3.13.0").unwrap();
        assert!(c.matches("3.13.15"));
        assert!(c.matches("3.13.15-jit"));
        assert!(!c.matches("3.14.0"));
        // …but the max pick among satisfiers is the plain twin.
        let vs = ["3.13.15-jit".to_string(), "3.13.15".to_string()];
        let pick = vs
            .iter()
            .filter(|v| c.matches(v))
            .max_by(|a, b| compare(a, b));
        assert_eq!(pick.map(String::as_str), Some("3.13.15"));
    }

    #[test]
    fn suffixed_clauses_name_a_variant_line() {
        // schema_minor 12: the grammar admits the variant-suffixed
        // component shape versions already carry, so an exact pin names
        // a base/runtime LINE (spec 03 §2.8's binding rule).
        let c = parse_constraint("= 1.16.9-ruby4.0").unwrap();
        assert!(c.matches("1.16.9-ruby4.0"));
        // suffix-exact: the plain twin, a neighboring variant, and a
        // newer release are all DIFFERENT versions.
        assert!(!c.matches("1.16.9"));
        assert!(!c.matches("1.16.9-ruby4.1"));
        assert!(!c.matches("1.16.10"));
        // …and the plain pin never matches the variant.
        assert!(!parse_constraint("= 1.16.9")
            .unwrap()
            .matches("1.16.9-ruby4.0"));
        // Ordering clauses follow compare(): a plain bound excludes the
        // variants ranking below it…
        assert!(!parse_constraint(">= 1.16.9")
            .unwrap()
            .matches("1.16.9-ruby4.0"));
        // …while a suffixed bound admits its own line upward — the
        // variant, the plain twin, and newer releases.
        let line = parse_constraint(">= 1.16.9-ruby4.0, < 1.17").unwrap();
        assert!(line.matches("1.16.9-ruby4.0"));
        assert!(line.matches("1.16.9"));
        assert!(line.matches("1.16.12"));
        assert!(!line.matches("1.16.9-ruby3.0")); // an older-labeled variant
        assert!(!line.matches("1.17.0"));
        // The pessimistic bound reads the numeric core under the same
        // component model as compare(): the label's own dot counts, so
        // this four-component spelling is `>= 1.16.9-ruby4.0, < 1.16.10`.
        let p = parse_constraint("~> 1.16.9-ruby4.0").unwrap();
        assert!(p.matches("1.16.9-ruby4.0"));
        assert!(p.matches("1.16.9"));
        assert!(!p.matches("1.16.10"));
        assert!(!p.matches("1.17.0"));
        // …including on a single-component clause.
        let p = parse_constraint("~> 3-jit").unwrap();
        assert!(p.matches("3.13.15-jit"));
        assert!(!p.matches("4.0.0"));
    }

    #[test]
    fn malformed_labels_are_named_errors() {
        // An empty suffix, a non-ASCII byte, and a charset outsider are
        // all named parse errors, never silently accepted.
        assert!(parse_constraint("= 1.16.9-").is_err());
        assert!(parse_constraint("= 1.16.9-rüby").is_err());
        assert!(parse_constraint("= 1.16.9-ruby_4").is_err());
        // …and a component must still lead with decimals.
        assert!(parse_constraint("= 1.16.-ruby4").is_err());
    }

    #[test]
    fn range_form() {
        let c = parse_constraint(">= 3.3, < 5.0").unwrap();
        assert!(c.matches("3.3.0"));
        assert!(c.matches("4.0.6"));
        assert!(!c.matches("3.2.9"));
        assert!(!c.matches("5.0.0"));
    }

    #[test]
    fn abi_line_form() {
        let c = parse_constraint("~> 3.3.0").unwrap();
        assert!(c.matches("3.3.0"));
        assert!(c.matches("3.3.9"));
        assert!(!c.matches("3.4.0"));
        assert!(!c.matches("3.2.9"));

        let c = parse_constraint("~> 3.3").unwrap();
        assert!(c.matches("3.4.2"));
        assert!(!c.matches("4.0.0"));
    }

    #[test]
    fn exact_and_negated() {
        assert!(parse_constraint("3.3.5").unwrap().matches("3.3.5"));
        assert!(!parse_constraint("3.3.5").unwrap().matches("3.3.6"));
        assert!(parse_constraint("= 3.3.5").unwrap().matches("3.3.5"));
        assert!(parse_constraint("!= 3.3.5, >= 3.3")
            .unwrap()
            .matches("3.3.6"));
        assert!(!parse_constraint("!= 3.3.5, >= 3.3")
            .unwrap()
            .matches("3.3.5"));
    }

    #[test]
    fn malformed_is_a_named_error() {
        assert!(parse_constraint(">= ").is_err());
        assert!(parse_constraint("~> 3.x").is_err());
        assert!(parse_constraint("").is_err());
    }

    #[test]
    fn from_validated_clause_splits_without_revalidating() {
        let validated = crate::Constraint::new(">= 3.3, < 5.0").unwrap();
        let c = from_validated(&validated);
        assert_eq!(c.source(), ">= 3.3, < 5.0");
        assert!(c.matches("4.0.6"));
        assert!(!c.matches("5.0.0"));
    }
}
