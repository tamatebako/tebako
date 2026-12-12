//! The detached-signature lane over plain files — `tebako-pkg sign`, and
//! `tebako sign` (the one CLI's spelling, for feedstock sidecars such as
//! SBOMs): `<artifact>.asc` per file, `<artifact>.pqc.asc` beside it
//! when the key carries the composite arm (spec 09 §5b), and a signed
//! `SHA256SUMS` over the set unless suppressed. In-process (rnp): the
//! lane a feedstock workflow used to hand to GnuPG, which cannot read a
//! v6 key.

use std::path::{Path, PathBuf};

use tebako_signer::PressKey;

/// What to sign with, and what to sign. `key_file` wins; else a `keyid`
/// selects the secret key under `$TEBAKO_HOME/keys`; else the
/// press-local key (generated and cached on first use).
pub struct SignSpec<'a> {
    /// The secret key's keyid (16 hex, case-insensitive).
    pub keyid: Option<&'a str>,
    /// A path to an armored (or binary) secret key export.
    pub key_file: Option<&'a Path>,
    /// Skip the `SHA256SUMS` + `SHA256SUMS.asc` pair over the set.
    pub no_sums: bool,
    /// Where the `SHA256SUMS` pair lands; the process's working
    /// directory when `None` (tebako-pkg sign's behavior).
    pub sums_dir: Option<&'a Path>,
    /// The files to sign, in order.
    pub artifacts: &'a [PathBuf],
}

/// One signed file: its name and the sha256 the sidecar covers.
#[derive(Debug)]
pub struct SignedFile {
    /// The file name as it appears in `SHA256SUMS`.
    pub name: String,
    /// Lowercase hex sha256 of the signed bytes.
    pub digest: String,
}

/// What `sign_files` did.
#[derive(Debug)]
pub struct SignOutcome {
    /// The PRIMARY keyid that signed (lowercase hex) — the identity a
    /// registry signature pin names (spec 09 §9).
    pub keyid: String,
    /// The signing arm's keyid when it differs from the primary.
    pub subkey_issuer: Option<String>,
    /// The signed files, in order.
    pub files: Vec<SignedFile>,
    /// The `SHA256SUMS` path when the pair was written.
    pub sums: Option<PathBuf>,
}

/// The signing key: the named file, the keyid's key under
/// `$TEBAKO_HOME/keys`, or the press-local key.
pub fn resolve_signing_key(
    keyid: Option<&str>,
    key_file: Option<&Path>,
    home: &Path,
) -> Result<PressKey, String> {
    if let Some(path) = key_file {
        let bytes = std::fs::read(path)
            .map_err(|e| format!("cannot read the key file {}: {e}", path.display()))?;
        return tebako_signer::press_key_from_secret_bytes(&bytes).map_err(|e| e.to_string());
    }
    match keyid {
        Some(keyid) => tebako_signer::secret_key_by_keyid(home, keyid)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| {
                format!(
                    "no secret key with keyid {keyid} under {}",
                    home.join("keys").display()
                )
            }),
        None => tebako_signer::press_local_key(home).map_err(|e| e.to_string()),
    }
}

/// Sign every file in `spec.artifacts`, registering the key's public
/// half in the trusted keyring first (a signed release verifies on the
/// signing host too).
pub fn sign_files(home: &Path, spec: &SignSpec<'_>) -> Result<SignOutcome, String> {
    let press = resolve_signing_key(spec.keyid, spec.key_file, home)?;
    tebako_signer::register_trusted(home, &press.public_key).map_err(|e| e.to_string())?;

    let mut files = Vec::with_capacity(spec.artifacts.len());
    let mut issuer = None;
    for artifact in spec.artifacts {
        let (digest, arm_issuer) = sign_artifact(artifact, &press)?;
        let name = artifact
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        files.push(SignedFile { name, digest });
        issuer = issuer.or(arm_issuer);
    }

    let mut sums = None;
    if !spec.no_sums {
        let body = files
            .iter()
            .map(|f| format!("{}  {}", f.digest, f.name))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let dir = spec.sums_dir.unwrap_or_else(|| Path::new(""));
        let sums_path = dir.join("SHA256SUMS");
        std::fs::write(&sums_path, &body)
            .map_err(|e| format!("cannot write {}: {e}", sums_path.display()))?;
        let armored = armored_signature(&press, body.as_bytes())?;
        let asc_path = dir.join("SHA256SUMS.asc");
        std::fs::write(&asc_path, &armored)
            .map_err(|e| format!("cannot write {}: {e}", asc_path.display()))?;
        sums = Some(sums_path);
    }

    Ok(SignOutcome {
        keyid: press.keyid_hex(),
        subkey_issuer: issuer.filter(|i| *i != press.keyid_hex()),
        files,
        sums,
    })
}

/// One armored detached signature over `data`, from the key's classical
/// arm (the signer's arm rule resolves the primary).
fn armored_signature(press: &PressKey, data: &[u8]) -> Result<Vec<u8>, String> {
    let sig = tebako_signer::sign_detached(data, &press.secret_key, &press.fingerprint)
        .map_err(|e| e.to_string())?;
    rnp::armor_bytes(&sig, rnp::ops::ArmorType::Signature)
        .map_err(|e| format!("cannot armor the signature: {e}"))
}

/// Sign one file in place: `<name>.asc`, and `<name>.pqc.asc` when the
/// key carries the composite arm. Returns the file's sha256 and the
/// signing arm's keyid.
fn sign_artifact(artifact: &Path, press: &PressKey) -> Result<(String, Option<String>), String> {
    let data = std::fs::read(artifact)
        .map_err(|_| format!("cannot read artifact: {}", artifact.display()))?;
    let armored = armored_signature(press, &data)?;
    // The signature's actual issuer: the signing ARM. Registry signature
    // pins name the PRIMARY (spec 09 §9); the issuer is reported for
    // transparency, and the install-time check resolves it back.
    let issuer = tebako_signer::signature_issuer_fingerprint(
        &rnp::dearmor_bytes(&armored).map_err(|e| e.to_string())?,
    )
    .ok()
    .and_then(|fp| tebako_signer::keyid_bytes_from_fingerprint(&fp).ok())
    .map(|b| tebako_signer::hex_lower(&b));
    let name = artifact
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let asc = artifact.with_file_name(format!("{name}.asc"));
    std::fs::write(&asc, &armored).map_err(|e| format!("cannot write {}: {e}", asc.display()))?;
    // spec 09 §5b: the PQC arm rides alongside (`<asset>.pqc.asc`) when
    // the signing key carries the composite RFC 9980 subkey. A purely
    // classical key answers None and the emission is skipped silently —
    // classical-only is a first-class line. A capability failure is the
    // named error, never a skip.
    match tebako_signer::pqc::pqc_arm_fingerprint(&press.secret_key) {
        Ok(Some(pqc_fp)) => {
            let pqc_sig = tebako_signer::sign_detached(&data, &press.secret_key, &pqc_fp)
                .map_err(|e| e.to_string())?;
            let pqc_armored = rnp::armor_bytes(&pqc_sig, rnp::ops::ArmorType::Signature)
                .map_err(|e| format!("cannot armor the pqc signature: {e}"))?;
            let pqc_asc = artifact.with_file_name(format!("{name}.pqc.asc"));
            std::fs::write(&pqc_asc, &pqc_armored)
                .map_err(|e| format!("cannot write {}: {e}", pqc_asc.display()))?;
        }
        Ok(None) => {}
        Err(e) => return Err(e.to_string()),
    }
    let digest = {
        use sha2::Digest;
        sha2::Sha256::digest(&data)
    };
    Ok((tebako_signer::hex_lower(&digest), issuer))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tebako-pkg-sign-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn trusted(public_key: &[u8], data: &[u8], signature: &[u8]) -> bool {
        matches!(
            tebako_signer::verify_detached_full(public_key, data, signature).unwrap(),
            tebako_signer::VerifyOutcome::Trusted(_)
        )
    }

    #[test]
    fn sign_files_writes_the_sidecars_and_a_signed_sums_pair() {
        let home = temp_home("plain");
        let dir = home.join("work");
        std::fs::create_dir_all(&dir).unwrap();
        let data = b"an sbom's bytes";
        std::fs::write(dir.join("a.cdx.json"), data).unwrap();
        let artifact = dir.join("a.cdx.json");
        let out = sign_files(
            &home,
            &SignSpec {
                keyid: None,
                key_file: None,
                no_sums: false,
                sums_dir: Some(&dir),
                artifacts: std::slice::from_ref(&artifact),
            },
        )
        .unwrap();

        let press = tebako_signer::press_local_key(&home).unwrap();
        assert_eq!(out.keyid, press.keyid_hex());
        assert_eq!(out.files.len(), 1);
        let sig = std::fs::read(dir.join("a.cdx.json.asc")).unwrap();
        assert!(trusted(&press.public_key, data, &sig), "the .asc verifies");
        assert!(dir.join("SHA256SUMS").is_file());
        assert!(dir.join("SHA256SUMS.asc").is_file());
        assert!(
            !dir.join("a.cdx.json.pqc.asc").exists(),
            "a classical key emits no pqc arm"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[cfg(unix)]
    #[test]
    fn a_dual_mode_instrument_by_keyid_signs_both_arms_from_the_classical_one() {
        // The feedstock lane's exact shape: the CI instrument staged as
        // keys/ci-signing.key, `--key <the primary keyid>`, a sidecar to
        // sign. The .asc issues from the Ed25519 arm and the .pqc.asc
        // from the composite arm; both verify against the anchor.
        let dm = tebako_signer::pqc::generate_dual_mode_key(
            "tebako-pkg sign test <dual@tebako.invalid>",
        )
        .expect("mint");
        let instrument = tebako_signer::pqc::export_signing_instrument(&dm.secret_key).unwrap();
        let home = temp_home("dual");
        let keys = home.join("keys");
        std::fs::create_dir_all(&keys).unwrap();
        std::fs::write(keys.join("ci-signing.key"), &instrument).unwrap();
        let data = b"an sbom's bytes, dual mode";
        let artifact = home.join("b.cdx.json");
        std::fs::write(&artifact, data).unwrap();
        let keyid = tebako_signer::hex_lower(
            &tebako_signer::keyid_bytes_from_fingerprint(&dm.primary_fingerprint).unwrap(),
        );

        let out = sign_files(
            &home,
            &SignSpec {
                keyid: Some(&keyid),
                key_file: None,
                no_sums: true,
                sums_dir: None,
                artifacts: std::slice::from_ref(&artifact),
            },
        )
        .unwrap();
        assert_eq!(out.keyid, keyid, "the pin names the primary");
        assert!(out.sums.is_none(), "--no-sums writes no SHA256SUMS");
        assert_eq!(
            out.subkey_issuer.as_deref(),
            Some(
                tebako_signer::hex_lower(
                    &tebako_signer::keyid_bytes_from_fingerprint(&dm.classical_sub_fingerprint)
                        .unwrap()
                )
                .as_str()
            ),
            "the issuer reported is the classical arm's"
        );

        let asc = std::fs::read(home.join("b.cdx.json.asc")).unwrap();
        let issuer =
            tebako_signer::signature_issuer_fingerprint(&rnp::dearmor_bytes(&asc).unwrap())
                .unwrap();
        assert!(issuer.eq_ignore_ascii_case(&dm.classical_sub_fingerprint));
        assert!(trusted(&dm.public_key, data, &asc), "the .asc verifies");
        let pqc_asc = std::fs::read(home.join("b.cdx.json.pqc.asc")).unwrap();
        let issuer =
            tebako_signer::signature_issuer_fingerprint(&rnp::dearmor_bytes(&pqc_asc).unwrap())
                .unwrap();
        assert!(issuer.eq_ignore_ascii_case(&dm.pqc_sub_fingerprint));
        assert!(
            trusted(&dm.public_key, data, &pqc_asc),
            "the .pqc.asc verifies"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_unknown_keyid_is_a_named_error() {
        let home = temp_home("nokey");
        let artifact = home.join("c.json");
        std::fs::write(&artifact, b"x").unwrap();
        let err = sign_files(
            &home,
            &SignSpec {
                keyid: Some("0123456789abcdef"),
                key_file: None,
                no_sums: true,
                sums_dir: None,
                artifacts: &[artifact],
            },
        )
        .unwrap_err();
        assert!(
            err.contains("no secret key with keyid 0123456789abcdef"),
            "{err}"
        );
        let _ = std::fs::remove_dir_all(&home);
    }
}
