//! The named exit-code and finding model shared by every verification
//! surface. Codes mirror the spec 06 §4 table (the CLI's own table).

use std::fmt;

/// Usage / malformed argument.
pub const EX_USAGE: i32 = 64;
/// Malformed shape: manifest/schema/descriptor/verdict/certificate.
pub const EX_MANIFEST: i32 = 65;
/// A digest/size mismatch (the CLI's sha256 class).
pub const EX_SHA: i32 = 70;
/// Signature invalid or missing when claimed.
pub const EX_SIGNATURE: i32 = 71;
/// Signer key not in the trusted key set / anchor problems.
pub const EX_TRUST: i32 = 72;
/// Filesystem / I/O failure.
pub const EX_IO: i32 = 74;
/// Evidence integrity finding (spec 47 §7, `tpkg::EX_TEBAKO_EVIDENCE`).
pub const EX_EVIDENCE: i32 = tpkg::EX_TEBAKO_EVIDENCE;

/// A named verification failure: a message, a stable exit code, and —
/// when the failure is a structured finding — the path and finding class
/// the JSON document reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyError {
    pub code: i32,
    pub message: String,
    pub path: Option<String>,
    pub finding: Option<String>,
}

impl VerifyError {
    pub fn new(message: impl Into<String>, code: i32) -> Self {
        VerifyError {
            code,
            message: message.into(),
            path: None,
            finding: None,
        }
    }

    pub fn finding(code: i32, path: &str, finding: &str, detail: impl AsRef<str>) -> Self {
        VerifyError {
            code,
            message: format!("{path}: {finding}: {}", detail.as_ref()),
            path: Some(path.to_string()),
            finding: Some(finding.to_string()),
        }
    }

    /// The JSON finding object (the `--json` `findings[]` element).
    pub fn to_json(&self) -> tebako_json::Value {
        use tebako_json::Value;
        let mut members = vec![
            ("code".to_string(), Value::Number(self.code.to_string())),
            ("message".to_string(), Value::String(self.message.clone())),
        ];
        if let Some(path) = &self.path {
            members.push(("path".to_string(), Value::String(path.clone())));
        }
        if let Some(finding) = &self.finding {
            members.push(("finding".to_string(), Value::String(finding.clone())));
        }
        Value::Object(members)
    }
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for VerifyError {}

pub fn usage(message: impl Into<String>) -> VerifyError {
    VerifyError::new(message, EX_USAGE)
}

pub fn manifest(message: impl Into<String>) -> VerifyError {
    VerifyError::new(message, EX_MANIFEST)
}

pub fn sha(message: impl Into<String>) -> VerifyError {
    VerifyError::new(message, EX_SHA)
}

pub fn signature(message: impl Into<String>) -> VerifyError {
    VerifyError::new(message, EX_SIGNATURE)
}

pub fn trust(message: impl Into<String>) -> VerifyError {
    VerifyError::new(message, EX_TRUST)
}

pub fn io(message: impl Into<String>) -> VerifyError {
    VerifyError::new(message, EX_IO)
}

pub fn evidence(message: impl Into<String>) -> VerifyError {
    VerifyError::new(message, EX_EVIDENCE)
}
