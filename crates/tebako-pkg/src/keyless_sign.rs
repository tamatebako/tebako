//! `tebako-pkg sign --keyless` — the keyless (OIDC-backed) signing verb
//! (spec 09 §11.8, tebako#1381).
//!
//! A signing-enabled factory leg holds no long-lived private key: the
//! verb obtains the job's GitHub Actions OIDC token, asks the
//! self-operated signing authority for the detached signature
//! (`POST <authority>/v1/sign`), verifies every returned arm and the
//! `TEBAKO-SIGN-ATTESTATION-V1` envelope against the trusted keyring
//! through the unchanged consumer path, writes `<name>.asc` (and
//! `<name>.pqc.asc` when the authority returns the pqc arm) plus the
//! attestation aside as evidence, and journals one `event=keyless-sign`
//! row per artifact (spec 09 §11.5).
//!
//! In-process HTTP through `tebako-http` — never a shell-out (spec 00's
//! law 5).

use std::io::Write as _;
use std::path::{Path, PathBuf};

use tebako_signer::keyless_client::{
    fetch_actions_oidc_token, fresh_nonce, sign_keyless, AuthorityConfig, HttpAnswer,
    KeylessSignRequest, KeylessTransport,
};

/// The production transport: `tebako-http`'s raw-status surfaces
/// (https-or-loopback, upload-channel timeouts).
pub struct HttpTransport;

impl KeylessTransport for HttpTransport {
    fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpAnswer, String> {
        tebako_http::get_raw_with_headers(url, headers)
            .map(|r| HttpAnswer {
                status: r.status,
                body: r.body,
            })
            .map_err(|e| e.to_string())
    }

    fn post(&self, url: &str, headers: &[(&str, &str)], body: &[u8]) -> Result<HttpAnswer, String> {
        tebako_http::post_raw_with_headers(url, body, headers)
            .map(|r| HttpAnswer {
                status: r.status,
                body: r.body,
            })
            .map_err(|e| e.to_string())
    }
}

/// What the keyless verb signs and how (spec 09 §11.8's command surface:
/// `tebako-pkg sign --keyless --authority <url> --audience <aud> --no-sums
/// <name>`).
pub struct KeylessSpec<'a> {
    /// The authority base URL (`--authority`; else `TEBAKO_SIGNING_AUTHORITY`).
    pub authority: Option<&'a str>,
    /// The exact OIDC audience (`--audience`; else `TEBAKO_SIGNING_AUDIENCE`).
    pub audience: Option<&'a str>,
    /// The requested arms (`classical` or `classical,pqc`, spec 09 §5b).
    pub arms: &'a [&'a str],
    /// The artifacts to sign, in order.
    pub artifacts: &'a [PathBuf],
}

/// One keyless-signed artifact.
#[derive(Debug)]
pub struct KeylessSignedFile {
    /// The artifact name (the `.asc` / `.attestation` stem).
    pub name: String,
    /// `sha256:<hex>` of the signed bytes.
    pub digest: String,
    /// The arms the authority returned (`classical`, then `pqc`).
    pub arms: Vec<String>,
    /// The verified identity attestation.
    pub attestation: tebako_signer::Attestation,
    /// Where the attestation envelope was written (evidence, never a
    /// release asset — spec 09 §11.3).
    pub attestation_path: PathBuf,
}

/// What the keyless verb did.
#[derive(Debug)]
pub struct KeylessOutcome {
    /// The signed files, in order.
    pub files: Vec<KeylessSignedFile>,
}

/// Append one line to the audit journal (`<home>/journal.log`) —
/// best-effort, like every journal write.
fn journal(home: &Path, line: &str) {
    let _ = std::fs::create_dir_all(home);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(home.join("journal.log"))
    {
        let _ = writeln!(f, "{now} {line}");
    }
}

/// Sign every artifact keylessly through the production transport and
/// the process environment.
pub fn sign_keyless_files(home: &Path, spec: &KeylessSpec<'_>) -> Result<KeylessOutcome, String> {
    sign_keyless_files_with(&HttpTransport, home, spec, &|k| std::env::var(k).ok())
}

/// [`sign_keyless_files`] with an explicit transport and environment
/// (the tests' scripted authority seam).
pub fn sign_keyless_files_with(
    transport: &dyn KeylessTransport,
    home: &Path,
    spec: &KeylessSpec<'_>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<KeylessOutcome, String> {
    if spec.artifacts.is_empty() {
        return Err("no artifact to sign".to_string());
    }
    let authority =
        AuthorityConfig::resolve(spec.authority, spec.audience, env).map_err(|e| e.to_string())?;
    let keyring = tebako_signer::verification_keyring(home).map_err(|e| e.to_string())?;
    let token =
        fetch_actions_oidc_token(transport, env, &authority.audience).map_err(|e| e.to_string())?;

    let mut files = Vec::with_capacity(spec.artifacts.len());
    for artifact in spec.artifacts {
        let name = artifact
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .ok_or_else(|| format!("cannot derive an artifact name from {}", artifact.display()))?;
        let bytes = std::fs::read(artifact)
            .map_err(|e| format!("cannot read artifact {}: {e}", artifact.display()))?;
        let nonce = fresh_nonce().map_err(|e| e.to_string())?;
        let outcome = sign_keyless(
            transport,
            &authority,
            &token,
            &KeylessSignRequest {
                artifact: &name,
                bytes: &bytes,
                arms: spec.arms,
                nonce: &nonce,
                keyring: &keyring,
            },
        )
        .map_err(|e| e.to_string())?;

        let classical = outcome
            .arm(tebako_signer::keyless::CLASSICAL_ARM)
            .ok_or_else(|| "the authority returned no classical arm".to_string())?;
        let asc = artifact.with_file_name(format!("{name}.asc"));
        std::fs::write(&asc, &classical.asc)
            .map_err(|e| format!("cannot write {}: {e}", asc.display()))?;
        if let Some(pqc) = outcome.arm(tebako_signer::keyless::PQC_ARM) {
            let pqc_asc = artifact.with_file_name(format!("{name}.pqc.asc"));
            std::fs::write(&pqc_asc, &pqc.asc)
                .map_err(|e| format!("cannot write {}: {e}", pqc_asc.display()))?;
        }
        let attestation_path = artifact.with_file_name(format!("{name}.attestation"));
        std::fs::write(&attestation_path, &outcome.attestation_envelope)
            .map_err(|e| format!("cannot write {}: {e}", attestation_path.display()))?;

        journal(home, &outcome.attestation.journal_line());

        files.push(KeylessSignedFile {
            name,
            digest: outcome.attestation.digest.clone(),
            arms: outcome.arms.iter().map(|a| a.arm.clone()).collect(),
            attestation: outcome.attestation,
            attestation_path,
        });
    }
    Ok(KeylessOutcome { files })
}
