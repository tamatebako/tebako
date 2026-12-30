//! The offline trust inputs: the embedded first-party roots (spec 09 §9's
//! zero-interaction rule, carried by `tebako-roots` without librnp) plus
//! the out-of-band `--anchors` PGP public keys / pinned fingerprints.
//!
//! There is NO store here: no `TEBAKO_HOME`, no keyring directory, no
//! trust store. The trust set is exactly (embedded roots ∪ anchor keys),
//! optionally restricted to the pinned fingerprints.

use std::path::Path;

use crate::error::{self, VerifyError};
use crate::openpgp::{self, KeySet};
use tebako_json::Value;

/// Which keys the run trusts, and where each came from (the `--json`
/// `anchors` block).
#[derive(Debug, Clone)]
pub struct TrustReport {
    /// Fingerprints of the embedded roots (current + predecessors).
    pub embedded: Vec<String>,
    /// Fingerprints of the anchor public keys loaded from `--anchors`.
    pub anchor_keys: Vec<String>,
    /// The pinned fingerprints supplied through `--anchors`.
    pub pins: Vec<String>,
}

impl TrustReport {
    pub fn to_json(&self) -> Value {
        let strings =
            |items: &[String]| Value::Array(items.iter().cloned().map(Value::String).collect());
        Value::Object(vec![
            ("embedded_roots".to_string(), strings(&self.embedded)),
            ("anchor_keys".to_string(), strings(&self.anchor_keys)),
            ("pins".to_string(), strings(&self.pins)),
        ])
    }
}

/// The embedded first-party root keyring: binary public-key packets of
/// the v6 anchor and its predecessors (the same set tebako-signer's
/// `verification_keyring` embeds on a PQC-capable build).
pub fn embedded_keyring() -> Result<Vec<u8>, VerifyError> {
    let mut ring = Vec::new();
    for armored in [
        tebako_roots::V6_ROOT_PUBLIC_KEY,
        tebako_roots::V4_ROOT_PUBLIC_KEY,
    ] {
        let bytes = openpgp::dearmor(armored.as_bytes())
            .map_err(|e| error::trust(format!("embedded root does not dearmor: {e}")))?;
        ring.extend_from_slice(&bytes);
    }
    Ok(ring)
}

/// The embedded roots' fingerprints (uppercase hex).
pub fn embedded_fingerprints() -> Vec<String> {
    vec![
        tebako_roots::V6_ROOT_FINGERPRINT.to_string(),
        tebako_roots::V4_ROOT_FINGERPRINT.to_string(),
    ]
}

/// What an `--anchors` input contributed.
#[derive(Debug, Default)]
pub struct AnchorInput {
    key_bytes: Vec<Vec<u8>>,
    pins: Vec<String>,
}

fn is_fingerprint(token: &str) -> bool {
    matches!(token.len(), 40 | 64) && token.chars().all(|c| c.is_ascii_hexdigit())
}

/// Parse an anchor text file: either armored public key block(s), or
/// fingerprint lines (whitespace/comma separated, `#` comments), or the
/// pin-store file layout `<FINGERPRINT>.pub` carrying an armored key.
fn read_anchor_file(path: &Path, input: &mut AnchorInput) -> Result<(), VerifyError> {
    let bytes = std::fs::read(path)
        .map_err(|e| error::io(format!("cannot read anchor {}: {e}", path.display())))?;
    let text_like = std::str::from_utf8(&bytes).ok();
    let is_armored = text_like
        .map(|t| t.contains("-----BEGIN PGP PUBLIC KEY BLOCK-----"))
        .unwrap_or(false);
    if is_armored {
        // The key material may be several concatenated armor blocks.
        let decoded = openpgp::dearmor(&bytes).map_err(|e| {
            error::manifest(format!(
                "anchor {} is not a readable OpenPGP public key block: {e}",
                path.display()
            ))
        })?;
        input.key_bytes.push(decoded);
        return Ok(());
    }
    if let Some(text) = text_like {
        // Fingerprint pin lines: a file whose every non-comment token is
        // a 40/64-hex fingerprint.
        let mut tokens = Vec::new();
        let mut bad = None;
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            for token in line.split(|c: char| c.is_whitespace() || c == ',') {
                let token = token.trim();
                if token.is_empty() {
                    continue;
                }
                // A sidecar-shaped line (`<sha256>  <name>`) is NOT a pin.
                if is_fingerprint(token) {
                    tokens.push(token.to_ascii_uppercase());
                } else {
                    bad = Some(token.to_string());
                }
            }
        }
        if let Some(token) = bad {
            return Err(error::manifest(format!(
                "anchor {}: {token:?} is neither an armored PGP public key block nor a 40/64-hex fingerprint",
                path.display()
            )));
        }
        if tokens.is_empty() {
            return Err(error::manifest(format!(
                "anchor {} carries no public key and no fingerprint",
                path.display()
            )));
        }
        input.pins.extend(tokens);
        return Ok(());
    }
    Err(error::manifest(format!(
        "anchor {} is neither an armored PGP public key block nor a fingerprint list",
        path.display()
    )))
}

/// Load `--anchors <file|dir>`: a file, or every file in a directory
/// (sorted by name), each contributing armored public keys and/or
/// fingerprints.
pub fn load_anchors(path: &Path) -> Result<AnchorInput, VerifyError> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| error::io(format!("cannot access anchors {}: {e}", path.display())))?;
    let mut input = AnchorInput::default();
    if meta.is_dir() {
        let read = std::fs::read_dir(path)
            .map_err(|e| error::io(format!("cannot list anchors {}: {e}", path.display())))?;
        let mut files: Vec<std::path::PathBuf> = Vec::new();
        for entry in read {
            let entry = entry
                .map_err(|e| error::io(format!("cannot list anchors {}: {e}", path.display())))?;
            let p = entry.path();
            let ft = entry
                .file_type()
                .map_err(|e| error::io(format!("cannot stat {}: {e}", p.display())))?;
            if ft.is_file() || ft.is_symlink() {
                files.push(p);
            }
        }
        files.sort();
        if files.is_empty() {
            return Err(error::trust(format!(
                "anchors directory {} is empty",
                path.display()
            )));
        }
        for file in files {
            read_anchor_file(&file, &mut input)?;
        }
    } else if meta.is_file() {
        read_anchor_file(path, &mut input)?;
    } else {
        return Err(error::io(format!(
            "anchors {} is neither a file nor a directory",
            path.display()
        )));
    }
    Ok(input)
}

/// The result of building the offline trust set.
#[derive(Debug)]
pub struct Trust {
    /// The concatenated binary keyring (embedded roots then anchors).
    pub keyring: Vec<u8>,
    /// The parsed key set.
    pub keys: KeySet,
    /// Provenance for the JSON report.
    pub report: TrustReport,
}

fn hex_upper(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02X}"));
    }
    out
}

/// Build the offline trust set: the embedded roots plus every anchor
/// source given (the `--anchors` input and, for `signature`, the
/// `--keyring` file). Pinned fingerprints must name a key in the loaded
/// set — an unmatched pin is a named trust failure (72); pins never
/// remove trust from the embedded roots.
pub fn build_trust(anchor_paths: &[std::path::PathBuf]) -> Result<Trust, VerifyError> {
    let mut keyring = embedded_keyring()?;
    let mut report = TrustReport {
        embedded: embedded_fingerprints(),
        anchor_keys: Vec::new(),
        pins: Vec::new(),
    };
    let mut pins: Vec<String> = Vec::new();
    for path in anchor_paths {
        let input = load_anchors(path)?;
        for bytes in input.key_bytes {
            let set = KeySet::from_binary(&bytes).map_err(|e| {
                error::manifest(format!(
                    "anchor key material in {} does not parse: {e}",
                    path.display()
                ))
            })?;
            if set.is_empty() {
                return Err(error::manifest(format!(
                    "anchor {} carries no public key packet",
                    path.display()
                )));
            }
            for record in &set.records {
                report
                    .anchor_keys
                    .push(hex_upper(&record.key.fingerprint()));
            }
            keyring.extend_from_slice(&bytes);
        }
        pins.extend(input.pins);
    }
    let keys = KeySet::from_binary(&keyring)
        .map_err(|e| error::trust(format!("the combined trust keyring does not parse: {e}")))?;
    report.pins = pins.clone();
    for pin in &pins {
        let found = keys.records.iter().any(|r| {
            hex_upper(&r.key.fingerprint()) == *pin || hex_upper(&r.primary_keyid) == *pin
        });
        if !found {
            return Err(error::trust(format!(
                "pinned fingerprint {pin} matches no embedded root or anchor key — import the key, or fix the pin"
            )));
        }
    }
    Ok(Trust {
        keyring,
        keys,
        report,
    })
}
