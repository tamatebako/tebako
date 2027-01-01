//! Named errors for the vendored-dependency advisory monitor (spec 00
//! invariant 9: named errors, never silent fallbacks). Feed, pin, ledger
//! and version parse failures are the malformed class (65); file-system
//! failures are the I/O class (74).

use std::fmt;

/// Exit class for malformed input (pins, ledger, feed, version).
pub const EX_MALFORMED: i32 = 65;
/// Exit class for I/O failures.
pub const EX_IO: i32 = 74;
/// Exit class for a capability compiled out of this build (the
/// optional-capability rule, spec 14: the `http` feed reader off —
/// `EX_TEBAKO_UNAVAILABLE`'s 69).
pub const EX_UNAVAILABLE: i32 = 69;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdvisoryError {
    /// A schema-versioned document carries no version, a newer major, or
    /// an unsupported version.
    SchemaVersion {
        what: String,
        declared: Option<u32>,
        spoken: u32,
    },
    /// Semantic validation failure in a pins, ledger or advisory document.
    Invalid { what: String, reason: String },
    /// Structural YAML failure.
    Yaml { what: String, reason: String },
    /// Structural JSON failure.
    Json { what: String, reason: String },
    /// A feed document is well-formed JSON but its advisory shape is
    /// malformed or unsupported — fail closed, never guess.
    Feed { input: String, reason: String },
    /// A version string (pin, feed range, ledger value) does not parse.
    Version { value: String, context: String },
    /// File-system read/write failure.
    Io { path: String, reason: String },
    /// A capability this build does not carry: the `http` feed reader is
    /// compiled out and a URL feed was requested. Named, never a silent
    /// fallback to local files (the optional-capability rule, spec 14).
    FeatureDisabled { feature: String, what: String },
}

impl AdvisoryError {
    pub fn exit_code(&self) -> i32 {
        match self {
            AdvisoryError::Io { .. } => EX_IO,
            AdvisoryError::FeatureDisabled { .. } => EX_UNAVAILABLE,
            _ => EX_MALFORMED,
        }
    }
}

impl fmt::Display for AdvisoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AdvisoryError::SchemaVersion {
                what,
                declared,
                spoken,
            } => match declared {
                None => write!(
                    f,
                    "{what} carries no schema_version — a pre-era document; regenerate it with a current tool (this tool speaks schema_version {spoken})"
                ),
                Some(v) if v > spoken => write!(
                    f,
                    "{what} declares schema_version {v} but this tool speaks {spoken} — upgrade the advisory monitor"
                ),
                Some(v) => write!(
                    f,
                    "{what} declares unsupported schema_version {v} (this tool speaks {spoken})"
                ),
            },
            AdvisoryError::Invalid { what, reason } => write!(f, "invalid {what}: {reason}"),
            AdvisoryError::Yaml { what, reason } => {
                write!(f, "cannot parse {what} YAML: {reason}")
            }
            AdvisoryError::Json { what, reason } => {
                write!(f, "cannot parse {what} JSON: {reason}")
            }
            AdvisoryError::Feed { input, reason } => {
                write!(f, "cannot use advisory feed {input}: {reason}")
            }
            AdvisoryError::Version { value, context } => {
                write!(f, "invalid version '{value}' in {context}")
            }
            AdvisoryError::Io { path, reason } => write!(f, "cannot access {path}: {reason}"),
            AdvisoryError::FeatureDisabled { feature, what } => write!(
                f,
                "{what} needs the '{feature}' feature, which is not compiled into this build — rebuild with --features {feature}, or fetch the feed to a file and pass a local path (--offline)"
            ),
        }
    }
}

impl std::error::Error for AdvisoryError {}

pub fn invalid(what: impl Into<String>, reason: impl Into<String>) -> AdvisoryError {
    AdvisoryError::Invalid {
        what: what.into(),
        reason: reason.into(),
    }
}

pub fn yaml_err(what: impl Into<String>, reason: impl Into<String>) -> AdvisoryError {
    AdvisoryError::Yaml {
        what: what.into(),
        reason: reason.into(),
    }
}

pub fn feed_err(input: impl Into<String>, reason: impl Into<String>) -> AdvisoryError {
    AdvisoryError::Feed {
        input: input.into(),
        reason: reason.into(),
    }
}

pub fn io_err(path: impl Into<String>, reason: impl Into<String>) -> AdvisoryError {
    AdvisoryError::Io {
        path: path.into(),
        reason: reason.into(),
    }
}
