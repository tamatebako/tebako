//! Named operational errors for the conformance kit (spec 00 invariant 9:
//! named errors, never silent fallbacks).

use std::fmt;

/// Usage / bad invocation.
pub const EX_USAGE: i32 = 64;
/// Malformed input (bad clause map, unparsable target document, bad ref).
pub const EX_MALFORMED: i32 = 65;
/// I/O or operational failure reading an input.
pub const EX_IO: i32 = 74;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConformanceError {
    pub code: i32,
    pub message: String,
}

impl ConformanceError {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        ConformanceError {
            code,
            message: message.into(),
        }
    }

    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(EX_USAGE, message)
    }

    pub fn malformed(message: impl Into<String>) -> Self {
        Self::new(EX_MALFORMED, message)
    }

    pub fn io(message: impl Into<String>) -> Self {
        Self::new(EX_IO, message)
    }
}

impl fmt::Display for ConformanceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} [{}]", self.message, self.code)
    }
}

impl std::error::Error for ConformanceError {}
