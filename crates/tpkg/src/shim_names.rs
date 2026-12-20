//! The namespaced shim grammar (spec 07 §1a — the SINGLE owner).
//!
//! A shim name is either a PRIMARY or a NAMESPACED name:
//!
//! ```text
//! primary    = [a-z0-9] *([a-z0-9] / "-")   ; no dots, enforced at press
//! namespaced = primary "." secondary        ; one separator, the dot
//! secondary  = [a-z0-9] *([a-z0-9] / "-")   ; same alphabet as primary
//! ```
//!
//! The manifest schema rejects any declared entrypoint / expose name
//! outside the dot-free primary/secondary alphabet at validation (press)
//! time. Dispatch parses a shim name by splitting on the LAST dot: the
//! part before is the primary namespace (a registered shim), the part
//! after is the secondary (a declared secondary entrypoint of that
//! primary's payload). Anything else is a named error, never a guess.

use std::fmt;

/// The spec 07 §1a grammar, for error messages.
pub const GRAMMAR: &str =
    "[a-z0-9][a-z0-9-]* (primary/secondary; no dots — the dot is the namespace separator)";

/// One parsed shim name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShimName<'a> {
    /// A bare primary name.
    Primary(&'a str),
    /// A `<primary>.<secondary>` namespaced name (split on the LAST dot).
    Namespaced {
        primary: &'a str,
        secondary: &'a str,
    },
}

impl ShimName<'_> {
    /// The primary namespace (the bare name for a primary, the left side
    /// for a namespaced name).
    pub fn primary(&self) -> &str {
        match self {
            ShimName::Primary(name) => name,
            ShimName::Namespaced { primary, .. } => primary,
        }
    }

    /// The secondary name, when namespaced.
    pub fn secondary(&self) -> Option<&str> {
        match self {
            ShimName::Primary(_) => None,
            ShimName::Namespaced { secondary, .. } => Some(secondary),
        }
    }
}

impl fmt::Display for ShimName<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ShimName::Primary(name) => f.write_str(name),
            ShimName::Namespaced { primary, secondary } => write!(f, "{primary}.{secondary}"),
        }
    }
}

/// The primary/secondary alphabet: `[a-z0-9][a-z0-9-]*` (dot-free).
pub fn is_valid_component(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() || c.is_ascii_digit() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Parse a shim name under the spec 07 §1a grammar. `None` means the
/// name violates the grammar (a dot is the namespace separator, never
/// part of a component; at most one dot is admitted).
pub fn parse(name: &str) -> Option<ShimName<'_>> {
    match name.rsplit_once('.') {
        None => is_valid_component(name).then_some(ShimName::Primary(name)),
        Some((primary, secondary))
            if is_valid_component(primary) && is_valid_component(secondary) =>
        {
            Some(ShimName::Namespaced { primary, secondary })
        }
        Some(_) => None,
    }
}

/// Whether `name` is a well-formed primary or namespaced shim name.
pub fn is_valid_shim_name(name: &str) -> bool {
    parse(name).is_some()
}

/// Whether `name` is a bare (dot-free) primary/secondary name.
pub fn is_valid_primary(name: &str) -> bool {
    is_valid_component(name)
}

/// The named grammar error for a declared manifest name (press/validate
/// time): names the offending value and the spec 07 §1a alphabet.
pub fn grammar_error(what: &str, name: &str) -> String {
    format!("{what} {name:?} violates the shim-name grammar (spec 07 §1a): {GRAMMAR}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_alphabet_accepts_lowercase_digits_and_hyphens() {
        for ok in ["a", "0", "metanorma", "mn2pdf", "xml2rfc", "x-y", "a-1-b"] {
            assert!(is_valid_component(ok), "{ok}");
            assert!(is_valid_shim_name(ok), "{ok}");
        }
        for bad in [
            "", ".", "..", "-a", "A", "Foo", "foo_bar", "foo.bar", "foo/bar",
        ] {
            assert!(!is_valid_component(bad), "{bad}");
        }
    }

    #[test]
    fn namespaced_names_split_on_the_last_dot() {
        assert_eq!(
            parse("metanorma.fontist"),
            Some(ShimName::Namespaced {
                primary: "metanorma",
                secondary: "fontist"
            })
        );
        assert_eq!(
            parse("metanorma.mn2pdf"),
            Some(ShimName::Namespaced {
                primary: "metanorma",
                secondary: "mn2pdf"
            })
        );
        // more than one dot leaves a dot in the primary — invalid
        assert_eq!(parse("a.b.c"), None);
        assert_eq!(parse("metanorma."), None);
        assert_eq!(parse(".fontist"), None);
        assert_eq!(parse("metanorma..fontist"), None);
        assert_eq!(parse("metanorma"), Some(ShimName::Primary("metanorma")));
    }
}
