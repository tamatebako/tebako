//! Registry row-state resolution and status-signature verification
//! (spec 04 §2, schema MINOR 13).
//!
//! One home for the status-row policy both the CLI installer and the
//! shim dispatcher ride:
//!
//! - `status_signature` verification against the registry's head
//!   `signing:` key (the trust layer lives here because tebako-resolve
//!   stays rnp-free for the size-gated bootstrap);
//! - the `TEBAKO_ALLOW_YANKED` forensic override parse (fail closed on a
//!   malformed value);
//! - the named journal line grammar (`event=yank-refused`,
//!   `event=yank-skip`, `event=yank-bypass`,
//!   `event=yank-installed-warning`);
//! - the loud stderr warning texts (never silent).
//!
//! The selection itself (status-aware, healthy-alternative skipping) is
//! tebako-resolve's (`RegistryPayload::resolve_version` /
//! `resolve_satisfying`); this module turns its outcomes into named
//! errors, journal lines and warnings.

use tebako_resolve::registry::{Registry, RegistryVersion, SelectedRow, VersionRequest};
use tebako_resolve::RegistryError;

use crate::{
    ShimError, EX_TEBAKO_MANIFEST, EX_TEBAKO_SHA, EX_TEBAKO_SIGNATURE, EX_TEBAKO_TRUST,
    EX_TEBAKO_UNAVAILABLE, EX_USAGE,
};

/// Resolve the forensic override from an env view (`None` = unset).
pub fn allow_yanked_from(raw: Option<&str>) -> Result<bool, RegistryError> {
    tebako_resolve::parse_allow_yanked(raw)
}

/// Resolve the forensic override from the process environment.
pub fn allow_yanked_process_env() -> Result<bool, RegistryError> {
    allow_yanked_from(
        std::env::var(tebako_resolve::ALLOW_YANKED_ENV)
            .ok()
            .as_deref(),
    )
}

/// Resolve the forensic override from an injected env map.
pub fn allow_yanked_map(
    env: &std::collections::BTreeMap<String, String>,
) -> Result<bool, RegistryError> {
    allow_yanked_from(
        env.get(tebako_resolve::ALLOW_YANKED_ENV)
            .map(String::as_str),
    )
}

/// The named exit code for a registry-status error (spec 04 §2 / spec 06
/// §4's classes): the refusals are the unavailable class (69), an
/// unsigned status on a signed registry the sha/trust-policy class (70),
/// an invalid status signature 71, a key-mismatched / untrusted status
/// signature 72, a malformed override the usage class (64).
pub fn registry_error_code(e: &RegistryError) -> u8 {
    use RegistryError as R;
    match e {
        R::Withdrawn { .. } | R::Yanked { .. } | R::Quarantined { .. } => EX_TEBAKO_UNAVAILABLE,
        R::UnsignedStatus { .. } => EX_TEBAKO_SHA,
        R::InvalidStatusSignature { .. } => EX_TEBAKO_SIGNATURE,
        R::UntrustedStatusSignature { .. } | R::RegistryKeyMismatch { .. } => EX_TEBAKO_TRUST,
        R::InvalidOverride { .. } => EX_USAGE,
        R::PreEra | R::BadRef { .. } | R::Yaml { .. } | R::Invalid { .. } => EX_TEBAKO_MANIFEST,
    }
}

/// [`registry_error_code`] as a [`ShimError`].
pub fn map_registry_error(e: RegistryError) -> ShimError {
    ShimError::new(registry_error_code(&e), e.to_string())
}

/// Decode a `status_signature.sig` value: an armored PGP SIGNATURE
/// block passes through; a hex string decodes to the binary OpenPGP
/// packets (spec 41 §4's head-record spelling).
fn decode_status_signature(raw: &str) -> Result<Vec<u8>, String> {
    let trimmed = raw.trim();
    if trimmed.contains("-----BEGIN PGP SIGNATURE-----") {
        return Ok(trimmed.as_bytes().to_vec());
    }
    let bytes = trimmed.as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(2) {
        return Err(
            "status_signature.sig is neither an armored block nor even-length hex".to_string(),
        );
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let nibble = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    for pair in bytes.chunks(2) {
        let hi = nibble(pair[0]).ok_or_else(|| "status_signature.sig is not hex".to_string())?;
        let lo = nibble(pair[1]).ok_or_else(|| "status_signature.sig is not hex".to_string())?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

/// Verify every `status_signature` of a registry document against its
/// head `signing:` key (spec 04 §2, MINOR 13). A signed registry's
/// yanked/quarantined rows are required to carry one (enforced at parse);
/// here the crypto is checked: valid over the canonical status payload,
/// issued by the head key, keyid naming that key's primary. A book pin
/// (`pinned_fingerprint`, spec 09 §9.1) must agree with the document's
/// declared `signing.fingerprint`, and a pin with no `signing:` block
/// fails closed — a status declaration must be verifiable.
pub fn verify_registry_status_signatures(
    registry: &Registry,
    pinned_fingerprint: Option<&str>,
) -> Result<(), RegistryError> {
    match (&registry.signing, pinned_fingerprint) {
        (None, Some(pinned)) => {
            return Err(RegistryError::RegistryKeyMismatch {
                declared: "none".to_string(),
                pinned: pinned.to_string(),
            })
        }
        (None, None) => return Ok(()),
        (Some(signing), Some(pinned)) if !pinned.eq_ignore_ascii_case(&signing.fingerprint) => {
            return Err(RegistryError::RegistryKeyMismatch {
                declared: signing.fingerprint.clone(),
                pinned: pinned.to_string(),
            })
        }
        (Some(_), _) => {}
    }
    let Some(signing) = &registry.signing else {
        return Ok(());
    };
    let keyring = signing.key.as_bytes();
    for payload in &registry.payloads {
        for row in &payload.versions {
            let Some(sig) = &row.status_signature else {
                continue;
            };
            let canonical = row.status_signature_payload(&payload.name);
            let sig_bytes = decode_status_signature(&sig.sig).map_err(|reason| {
                RegistryError::InvalidStatusSignature {
                    payload: payload.name.clone(),
                    version: row.version.clone(),
                    reason: reason.into_boxed_str(),
                }
            })?;
            let outcome =
                tebako_signer::verify_detached_full(keyring, canonical.as_bytes(), &sig_bytes)
                    .map_err(|e| RegistryError::InvalidStatusSignature {
                        payload: payload.name.clone(),
                        version: row.version.clone(),
                        reason: e.to_string().into_boxed_str(),
                    })?;
            match outcome {
                tebako_signer::VerifyOutcome::Trusted(issuer) => {
                    let issuer = issuer.to_ascii_lowercase();
                    let pin = sig.keyid.to_ascii_lowercase();
                    let primary = tebako_signer::primary_keyid_of(keyring, &issuer).map_err(|e| {
                        RegistryError::UntrustedStatusSignature {
                            payload: payload.name.clone(),
                            version: row.version.clone(),
                            reason: e.to_string().into_boxed_str(),
                        }
                    })?;
                    if issuer != pin && primary.as_deref() != Some(pin.as_str()) {
                        let primary_note = primary
                            .as_deref()
                            .map_or_else(String::new, |p| format!(" (primary {p})"));
                        return Err(RegistryError::UntrustedStatusSignature {
                            payload: payload.name.clone(),
                            version: row.version.clone(),
                            reason: format!(
                                "signed by {issuer}{primary_note} but status_signature.keyid pins {pin} — the signer key changed (SignerKeyChanged)"
                            )
                            .into_boxed_str(),
                        });
                    }
                }
                tebako_signer::VerifyOutcome::Untrusted(keyid) => {
                    return Err(RegistryError::UntrustedStatusSignature {
                        payload: payload.name.clone(),
                        version: row.version.clone(),
                        reason: format!(
                            "issued by {keyid}, not the registry head key {}",
                            signing.fingerprint
                        )
                        .into_boxed_str(),
                    })
                }
                tebako_signer::VerifyOutcome::Invalid(keyid) => {
                    return Err(RegistryError::InvalidStatusSignature {
                        payload: payload.name.clone(),
                        version: row.version.clone(),
                        reason: format!(
                            "signature verification failed (signer {}) — the status row or its signature is tampered",
                            keyid.unwrap_or_else(|| "unknown".to_string())
                        )
                        .into_boxed_str(),
                    })
                }
            }
        }
    }
    Ok(())
}

/// A journal field value safe for the `<key>=<value>` line grammar: no
/// whitespace (token continuation) and no `=` (a second key).
fn field(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c.is_whitespace() || c == '=' {
                '_'
            } else {
                c
            }
        })
        .collect()
}

fn advisories_field(row: &RegistryVersion) -> String {
    row.advisories
        .as_ref()
        .map(|a| a.join(","))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "-".to_string())
}

fn reason_field(row: &RegistryVersion) -> String {
    row.reason
        .as_deref()
        .map(field)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "-".to_string())
}

fn replacement_field(row: &RegistryVersion) -> String {
    row.replacement
        .as_deref()
        .map(field)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "-".to_string())
}

/// The journal line for a named yank/quarantine refusal
/// (`event=yank-refused`, spec 04 §2).
pub fn refusal_line(registry_ref: &str, payload: &str, row: &RegistryVersion) -> String {
    format!(
        "event=yank-refused registry={} payload={payload} version={} status={} advisories={} reason={} replacement={}",
        field(registry_ref),
        row.version,
        row.status_display(),
        advisories_field(row),
        reason_field(row),
        replacement_field(row),
    )
}

/// Whether a refusal should journal: every non-active row does (withdrawn
/// included — the journal carries the full decision record).
pub fn refusal_lines(registry_ref: &str, payload: &str, row: &RegistryVersion) -> Vec<String> {
    vec![refusal_line(registry_ref, payload, row)]
}

/// The journal lines for blocked rows skipped in favour of a healthy
/// alternative (`event=yank-skip`).
pub fn skip_lines(registry_ref: &str, payload: &str, skipped: &[&RegistryVersion]) -> Vec<String> {
    skipped
        .iter()
        .map(|row| {
            format!(
                "event=yank-skip registry={} payload={payload} version={} status={} advisories={} reason={} replacement={}",
                field(registry_ref),
                row.version,
                row.status_display(),
                advisories_field(row),
                reason_field(row),
                replacement_field(row),
            )
        })
        .collect()
}

/// The journal line for a forensic override bypass (`event=yank-bypass`).
pub fn bypass_line(registry_ref: &str, payload: &str, row: &RegistryVersion) -> String {
    format!(
        "event=yank-bypass registry={} payload={payload} version={} status={} advisories={} replacement={} override={}",
        field(registry_ref),
        row.version,
        row.status_display(),
        advisories_field(row),
        replacement_field(row),
        tebako_resolve::ALLOW_YANKED_ENV,
    )
}

/// The loud stderr warning when `TEBAKO_ALLOW_YANKED` admits a
/// yanked/quarantined row (forensic only — never silent).
pub fn bypass_warning(payload: &str, row: &RegistryVersion) -> String {
    format!(
        "tebako: WARNING: '{payload}' version '{}' is {} — resolving it ONLY because TEBAKO_ALLOW_YANKED=1 is set (forensic override)\n  reason: {}\n  advisories: {}\n  replacement: {}\n  unset TEBAKO_ALLOW_YANKED and install a healthy version",
        row.version,
        row.status_display(),
        row.reason.as_deref().unwrap_or("-"),
        advisories_field(row),
        replacement_field(row),
    )
}

/// The loud note when a blocked row was skipped in favour of a healthy
/// alternative (spec 04 §2).
pub fn skip_note(payload: &str, skipped: &RegistryVersion, picked: &str) -> String {
    format!(
        "tebako: note: skipping {payload} {} (status: {}) in favour of {picked} — reason: {}; advisories: {}; replacement: {}",
        skipped.version,
        skipped.status_display(),
        skipped.reason.as_deref().unwrap_or("-"),
        advisories_field(skipped),
        replacement_field(skipped),
    )
}

/// The journal line for the already-installed-artifact warning
/// (`event=yank-installed-warning`): the shim found the installed
/// version's origin registry (the `.registry` provenance marker) marking
/// it non-active in its cached registry copy. Never auto-deletes — the
/// warning names the explicit verbs.
pub fn installed_warning_line(registry_ref: &str, payload: &str, row: &RegistryVersion) -> String {
    format!(
        "event=yank-installed-warning registry={} payload={payload} version={} status={} advisories={} reason={} replacement={}",
        field(registry_ref),
        row.version,
        row.status_display(),
        advisories_field(row),
        reason_field(row),
        replacement_field(row),
    )
}

/// The loud stderr warning for an already-installed artifact whose
/// registry row is non-active (withdrawn/yanked/quarantined).
pub fn installed_warning(payload: &str, row: &RegistryVersion, registry_ref: &str) -> String {
    format!(
        "tebako-shim: WARNING: installed '{payload}' {} is {} in its origin registry {registry_ref}\n  reason: {}\n  advisories: {}\n  replacement: {}\n  it is NOT removed automatically — run `tebako uninstall {payload}` or install a healthy version explicitly",
        row.version,
        row.status_display(),
        row.reason.as_deref().unwrap_or("-"),
        advisories_field(row),
        replacement_field(row),
    )
}

/// Resolve a version request against a payload with the override policy
/// and turn the selection into the named error on refusal.
pub fn select_row<'a>(
    payload: &'a tebako_resolve::RegistryPayload,
    request: VersionRequest<'_>,
    allow_yanked: bool,
) -> Result<Option<SelectedRow<'a>>, RegistryError> {
    payload.resolve_version(request, allow_yanked)
}
