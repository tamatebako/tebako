//! `tebako audit evidence verify` — offline verification of signed
//! verification-run verdicts (spec 47).
//!
//! A verdict is the durable evidence record a verification run publishes
//! beside its release artifacts (schema `docs/spec/schemas/verdict.yaml`):
//! a schema-versioned JSON document naming the subject (release / tag /
//! artifact digests), the run's inputs, the per-check result rows, the
//! evidence files with their sha256 digests, and the signature arms. The
//! citation rule is the point: evidence is cited by the immutable artifact
//! URL plus its digest, never by an expiring CI run id.
//!
//! Verification is strictly offline and fail-closed:
//!
//! - the shape is validated strictly (a missing required field, an
//!   unknown kind and a schema-version mismatch are all named);
//! - every declared `evidence` file is hashed against its declared digest
//!   (missing or tampered is a named finding in the evidence class, 83);
//! - subject digests are checked where the subject file is present beside
//!   the verdict, and against the evidence block when the same name
//!   appears in both;
//! - both signature arms (classical `<verdict>.asc` and PQC
//!   `<verdict>.pqc.asc`) are verified through `tebako-signer` against
//!   the trusted keyring whenever declared or present; a verdict claiming
//!   `signed: true` without a valid arm fails closed (71), an untrusted
//!   signer is 72, and `TEBAKO_REQUIRE_SIGNED=1` refuses an unsigned
//!   verdict (71);
//! - a release reference (`tfs:github:owner/repo:tag#artifact`) or a URL
//!   fetches the verdict asset with its per-asset `.sha256` sidecar and
//!   signature siblings through `tebako-http` (no monolith `SHA256SUMS`),
//!   with `file://` mirrors supported (`TEBAKO_EVIDENCE_MIRROR` redirects
//!   a service reference to a mirror root; a `file://` URL or a local
//!   path needs no network at all).

use std::path::{Path, PathBuf};

use crate::error::TebakoError;
use crate::rnp_verify::RnpVerifier;
use tebako_verify::evidence::{
    finding as shared_finding, is_safe_bare_name, parse_sha256_sidecar, render_json, sha256_hex,
    subject_summary, verify_local, verify_one, SiblingSource, VerifiedVerdict, MIRROR_ENV,
};

/// The verdict-document constants (owned by `tebako-verify::evidence`).
pub use tebako_verify::evidence::{
    DOCUMENT_KEY, DOCUMENT_VERSION, SCHEMA_VERSION, VERDICT_KINDS, VERDICT_NAME, VERDICT_SUFFIX,
};

fn finding(code: i32, path: &str, finding: &str, detail: impl AsRef<str>) -> TebakoError {
    TebakoError::from(shared_finding(code, path, finding, detail))
}

/// The remote (release-asset / URL) sibling source — the CLI's one
/// network-using source; the standalone verifier reads local paths only.
struct RemoteAccess {
    dir_url: String,
    label: String,
}

impl SiblingSource for RemoteAccess {
    fn read_optional(&self, name: &str) -> Result<Option<Vec<u8>>, tebako_verify::VerifyError> {
        let url = format!("{}/{}", self.dir_url.trim_end_matches('/'), name);
        match crate::fetch::fetch_bytes(&url) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(tebako_http::FetchError::IndexUnavailable(_)) => Ok(None),
            Err(e) => Err(shared_finding(
                EX_IO,
                &self.label,
                "asset-fetch-failed",
                format!("cannot fetch {url}: {e}"),
            )),
        }
    }

    fn label(&self) -> &str {
        &self.label
    }
}

const EX_USAGE: i32 = 64;
const USAGE: &str = "usage: tebako audit evidence verify <verdict-file-or-dir | tfs:<service>:<owner>/<repo>:<tag>#<asset> | https://… | file://…> [--json]";
/// The manifest/shape class (schema validation findings).
const EX_MANIFEST: i32 = 65;
/// The trust class (signer key not in the trusted keyring).
const EX_TRUST: i32 = 72;
/// The I/O and transport class.
const EX_IO: i32 = 74;
/// The evidence integrity class (spec 47 §7).
pub const EX_EVIDENCE: i32 = tpkg::EX_TEBAKO_EVIDENCE;

// ---------------------------------------------------------------- sources

fn split_url_asset(url: &str) -> Option<(String, String)> {
    let scheme_end = url.find("://")? + 3;
    let rest = &url[scheme_end..];
    let slash = rest.rfind('/')?;
    let dir = &url[..scheme_end + slash];
    let asset = &rest[slash + 1..];
    if asset.is_empty() || asset.contains('?') || asset.contains('#') || dir.is_empty() {
        return None;
    }
    Some((dir.to_string(), asset.to_string()))
}

fn verify_remote(
    dir_url: &str,
    asset: &str,
    label: &str,
    source: &'static str,
    pin: Option<&str>,
    keyring: &[u8],
) -> Result<Vec<VerifiedVerdict>, TebakoError> {
    if !is_safe_bare_name(asset) {
        return Err(finding(
            EX_MANIFEST,
            label,
            "release-ref-invalid",
            format!("verdict asset name `{asset}` must be a bare file name"),
        ));
    }
    let access = RemoteAccess {
        dir_url: dir_url.to_string(),
        label: label.to_string(),
    };
    let bytes = access.read_optional(asset)?.ok_or_else(|| {
        finding(
            EX_IO,
            label,
            "verdict-missing",
            format!("verdict asset `{asset}` is missing from {dir_url}"),
        )
    })?;
    let digest = sha256_hex(&bytes);
    if let Some(expected) = pin {
        if !digest.eq_ignore_ascii_case(expected) {
            return Err(finding(
                EX_EVIDENCE,
                label,
                "digest-pin-mismatch",
                format!(
                    "verdict asset `{asset}` hashes to {digest} but the reference pins {expected} — the asset was tampered"
                ),
            ));
        }
    }
    let sidecar_name = format!("{asset}.sha256");
    let raw = access.read_optional(&sidecar_name)?.ok_or_else(|| {
        finding(
            EX_EVIDENCE,
            label,
            "sidecar-missing",
            format!(
                "no per-asset `.sha256` sidecar at {}/{sidecar_name} — the verdict asset has no digest anchor (a monolith SHA256SUMS is not consulted)",
                dir_url.trim_end_matches('/')
            ),
        )
    })?;
    let text = std::str::from_utf8(&raw).map_err(|e| {
        finding(
            EX_EVIDENCE,
            label,
            "sidecar-malformed",
            format!("`{sidecar_name}` is not UTF-8: {e}"),
        )
    })?;
    let expected = parse_sha256_sidecar(text, asset).ok_or_else(|| {
        finding(
            EX_EVIDENCE,
            label,
            "sidecar-malformed",
            format!("`{sidecar_name}` is not `<64 hex>  {asset}` — a sidecar pinning another asset is malformed"),
        )
    })?;
    if expected != digest {
        return Err(finding(
            EX_EVIDENCE,
            label,
            "sidecar-mismatch",
            format!(
                "verdict asset `{asset}` hashes to {digest} but its sidecar pins {expected} — the asset was tampered"
            ),
        ));
    }
    let verdict = verify_one(
        &bytes,
        asset,
        label,
        &access,
        source,
        "verified",
        keyring,
        &RnpVerifier,
    )?;
    Ok(vec![verdict])
}

pub(crate) fn verify_target(
    target: &str,
    keyring: &[u8],
) -> Result<Vec<VerifiedVerdict>, TebakoError> {
    if target.starts_with("http://") {
        let (dir_url, asset) = split_url_asset(target).ok_or_else(|| {
            finding(
                EX_MANIFEST,
                target,
                "release-ref-invalid",
                "the verdict URL must name a file (https://… or file://…); no query string is allowed",
            )
        })?;
        return verify_remote(&dir_url, &asset, target, "url", None, keyring);
    }
    if target.starts_with("tfs:")
        || target.starts_with("tfs+")
        || target.starts_with("https://")
        || target.starts_with("file://")
    {
        let reference = tebako_resolve::Reference::parse(target)
            .map_err(|e| finding(EX_MANIFEST, target, "release-ref-invalid", e.to_string()))?;
        return match reference {
            tebako_resolve::Reference::Service {
                ref artifact,
                ref sha256,
                ..
            } => {
                let asset = artifact.clone().ok_or_else(|| {
                    finding(
                        EX_USAGE,
                        target,
                        "release-ref-needs-artifact",
                        "a release reference must select the verdict asset with `#<artifact>` (for example tfs:github:owner/repo:v1.0.0#repro.verdict.json)",
                    )
                })?;
                if !is_safe_bare_name(&asset) {
                    return Err(finding(
                        EX_MANIFEST,
                        target,
                        "release-ref-invalid",
                        format!("the `#artifact` selector `{asset}` must be a bare asset name"),
                    ));
                }
                let locator =
                    tebako_resolve::release_download_locator(&reference).ok_or_else(|| {
                        finding(
                            EX_MANIFEST,
                            target,
                            "release-ref-unsupported",
                            "this reference class has no release-asset directory; pass an https:// or file:// URL to the verdict asset",
                        )
                    })?;
                let dir_url = match locator {
                    tebako_resolve::ReleaseDownloadLocator::Release {
                        base,
                        tag,
                        asset_infix,
                    } => match std::env::var(MIRROR_ENV)
                        .ok()
                        .filter(|v| !v.trim().is_empty())
                    {
                        Some(mirror) => format!(
                            "{}/{}{}",
                            mirror.trim_end_matches('/'),
                            tag,
                            asset_infix
                        ),
                        None => format!("{base}/{tag}{asset_infix}"),
                    },
                    tebako_resolve::ReleaseDownloadLocator::Oci { .. } => {
                        return Err(finding(
                            EX_MANIFEST,
                            target,
                            "release-ref-unsupported",
                            "an OCI reference has no per-asset sidecars; pass the verdict asset's https:// or file:// URL",
                        ))
                    }
                };
                verify_remote(
                    &dir_url,
                    &asset,
                    target,
                    "release",
                    sha256.as_deref(),
                    keyring,
                )
            }
            tebako_resolve::Reference::Https { url, sha256 } => {
                if url.contains('?') {
                    return Err(finding(
                        EX_MANIFEST,
                        target,
                        "release-ref-invalid",
                        "the verdict asset URL must not carry a query string",
                    ));
                }
                let (dir_url, asset) = split_url_asset(&url).ok_or_else(|| {
                    finding(
                        EX_MANIFEST,
                        target,
                        "release-ref-invalid",
                        "the https reference must name a verdict asset file",
                    )
                })?;
                verify_remote(
                    &dir_url,
                    &asset,
                    target,
                    "url",
                    sha256.as_deref(),
                    keyring,
                )
            }
            tebako_resolve::Reference::File { path, sha256 } => {
                let path = PathBuf::from(path);
                verify_local(&path, target, sha256.as_deref(), keyring, &RnpVerifier)
                    .map_err(TebakoError::from)
            }
            _ => Err(finding(
                EX_MANIFEST,
                target,
                "release-ref-unsupported",
                "only release references (tfs:github:/tfs:gitlab:/tfs+github://), https:// URLs and file:// mirrors are supported",
            )),
        };
    }
    verify_local(Path::new(target), target, None, keyring, &RnpVerifier).map_err(TebakoError::from)
}

/// The trusted keyring the verdict verification runs against (the
/// store's keyring + pins + embedded roots); a keyring build failure is
/// the trust-class finding (72), never an empty keyring.
pub(crate) fn load_keyring(target: &str) -> Result<Vec<u8>, TebakoError> {
    match tfs::journal::tebako_home_dir() {
        Some(home) => tebako_signer::verification_keyring(&home).map_err(|e| {
            finding(
                EX_TRUST,
                target,
                "keyring-error",
                format!("cannot build the verification keyring: {e}"),
            )
        }),
        None => Ok(Vec::new()),
    }
}

// -------------------------------------------------------------------- run

/// `tebako audit evidence verify <file-or-dir | release-ref | url> [--json]`
/// (spec 47 §3).
pub fn run(args: &[String]) -> Result<(), TebakoError> {
    let Some(sub) = args.first() else {
        return Err(TebakoError::new(USAGE, EX_USAGE));
    };
    if sub != "verify" {
        return Err(TebakoError::new(
            format!(
                "unknown audit evidence subcommand '{sub}' — only `verify` ships; workflows write the verdict JSON and sign it with `tebako sign` ({USAGE})"
            ),
            EX_USAGE,
        ));
    }
    let mut target: Option<String> = None;
    let mut json = false;
    for arg in &args[1..] {
        match arg.as_str() {
            "--json" => json = true,
            other if other.starts_with("--") => {
                return Err(TebakoError::new(
                    format!("unknown audit evidence verify option '{other}' ({USAGE})"),
                    EX_USAGE,
                ))
            }
            other => {
                if target.is_some() {
                    return Err(TebakoError::new(
                        format!("audit evidence verify takes one target ({USAGE})"),
                        EX_USAGE,
                    ));
                }
                target = Some(other.to_string());
            }
        }
    }
    let Some(target) = target else {
        return Err(TebakoError::new(
            format!("audit evidence verify needs a verdict file, directory or release reference ({USAGE})"),
            EX_USAGE,
        ));
    };

    let keyring = load_keyring(&target)?;

    let verified = verify_target(&target, &keyring)?;

    if json {
        let doc = render_json(&target, &verified);
        println!("{}", tebako_json::to_string(&doc));
    } else {
        let mut out = format!("OK: {} verdict(s) verified\n", verified.len());
        for v in &verified {
            out.push_str(&format!(
                "  {}: {} ({}) result={} — subject: {}\n",
                v.path,
                v.verdict.kind,
                v.verdict.id,
                v.verdict.result.status,
                subject_summary(&v.verdict.subject)
            ));
            out.push_str(&format!(
                "    evidence: {} file(s) verified; checks: {}\n",
                v.verdict.evidence.len(),
                v.verdict.result.checks.len()
            ));
            let signature = match (&v.classical, &v.pqc) {
                (None, None) => "unsigned".to_string(),
                (classical, pqc) => {
                    let mut arms = Vec::new();
                    if let Some(c) = classical {
                        arms.push(format!("classical trusted {} ({})", c.keyid, c.asc));
                    }
                    if let Some(p) = pqc {
                        arms.push(format!("pqc trusted {} ({})", p.keyid, p.asc));
                    }
                    arms.join(", ")
                }
            };
            out.push_str(&format!("    signature: {signature}\n"));
        }
        print!("{out}");
    }

    for v in &verified {
        if v.signature_state == "unsigned" {
            eprintln!(
                "tebako: warning: {}: verdict is unsigned — accepted (unsigned is first-class); set TEBAKO_REQUIRE_SIGNED=1 to refuse unsigned verdicts",
                v.path
            );
        }
    }
    Ok(())
}
