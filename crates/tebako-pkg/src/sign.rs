//! The detached-signature lane over plain files — `tebako-pkg sign`, and
//! `tebako sign` (the one CLI's spelling, for feedstock sidecars such as
//! SBOMs): `<artifact>.asc` per file, `<artifact>.pqc.asc` beside it,
//! and a signed `SHA256SUMS` over the set unless suppressed. In-process
//! (rnp): the lane a feedstock workflow used to hand to GnuPG, which
//! cannot read a v6 key.
//!
//! The arms and their keys (spec 09 §5b): the classical `.asc` is the
//! signing key's. The `.pqc.asc` comes from a SECOND key when one is
//! given — the dual-signature transition, where the classical key is
//! the root every toolchain reads and the PQC key is the new anchor —
//! or, with no second key, from the signing key's own composite arm
//! (the end state: one dual-mode key signs both). A build without the
//! PQC capability publishes classical-only and says so: the declared
//! arm reports as the capability-missing class on the verify side,
//! never a silent skip.

use std::path::{Path, PathBuf};

use tebako_signer::PressKey;

/// What to sign with, and what to sign. `key_file` wins; else a `keyid`
/// selects the secret key under `$TEBAKO_HOME/keys`; else the
/// press-local key (generated and cached on first use).
#[derive(Default)]
pub struct SignSpec<'a> {
    /// The secret key's keyid (16 hex, case-insensitive).
    pub keyid: Option<&'a str>,
    /// A path to an armored (or binary) secret key export.
    pub key_file: Option<&'a Path>,
    /// The key that signs the PQC arm: its keyid under
    /// `$TEBAKO_HOME/keys` (with `keyid`'s key signing the `.asc`), or
    /// absent — then the signing key's own composite arm serves when it
    /// carries one.
    pub pqc_keyid: Option<&'a str>,
    /// A path to the PQC key's armored (or binary) secret export.
    pub pqc_key_file: Option<&'a Path>,
    /// The PQC signing profile (spec 09 §5c): `None` selects the default
    /// hybrid lane (the `ML-DSA-65+Ed25519` arm, `<asset>.pqc.asc`);
    /// `Cnsa2` selects the CNSA 2.0 lane (the `ML-DSA-87+Ed448` arm over
    /// SHA-512, `<asset>.ml-dsa87.asc`).
    pub pqc_profile: Option<tpkg::pqc_profile::PqcProfile>,
    /// The PQC-only policy (`--require-pqc-only` / `TEBAKO_REQUIRE_PQC_ONLY=1`):
    /// the classical `<asset>.asc` arm is forbidden — a signing lane that
    /// cannot produce a PQC arm is refused by name (spec 09 §5c).
    pub require_pqc_only: bool,
    /// Skip the `SHA256SUMS` + `SHA256SUMS.asc` pair over the set.
    pub no_sums: bool,
    /// Where the `SHA256SUMS` pair lands; the process's working
    /// directory when `None` (tebako-pkg sign's behavior).
    pub sums_dir: Option<&'a Path>,
    /// The passphrase for a passphrase-protected signing key (or the
    /// PQC key) — spec 09 §11.7. `None`: resolved from the non-argv
    /// environment source (`TEBAKO_SIGNING_KEY_PASSPHRASE` /
    /// `TEBAKO_SIGNING_KEY_PASSPHRASE_FILE`) at signing time.
    pub passphrase: Option<&'a tebako_signer::KeyPassphrase>,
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
    /// The PQC key's PRIMARY keyid when its arm signed (the identity the
    /// registry's `pqc_signature` pin names).
    pub pqc_keyid: Option<String>,
    /// Which PQC arm was emitted (`pqc` for the hybrid lane, `ml-dsa87`
    /// for the CNSA 2.0 profile); `None` when no PQC arm was emitted.
    pub pqc_arm: Option<tpkg::pqc_profile::ArmKind>,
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
    use tpkg::pqc_profile::PqcProfile;
    // The passphrase for a passphrase-protected signing key (spec 09
    // §11.7): explicit when the caller supplies one, else the non-argv
    // environment source. An unprotected key never consults it.
    let passphrase = match spec.passphrase {
        Some(p) => Some(p.clone()),
        None => tebako_signer::KeyPassphrase::from_env(&|k| std::env::var(k).ok())
            .map_err(|e| e.to_string())?,
    };
    let profile = spec.pqc_profile.unwrap_or(PqcProfile::Hybrid);
    let press = resolve_signing_key(spec.keyid, spec.key_file, home)?;
    tebako_signer::register_trusted(home, &press.public_key).map_err(|e| e.to_string())?;
    let pqc_key = match (spec.pqc_keyid, spec.pqc_key_file) {
        (None, None) => None,
        (keyid, key_file) => {
            let pqc = resolve_signing_key(keyid, key_file, home)?;
            tebako_signer::register_trusted(home, &pqc.public_key).map_err(|e| e.to_string())?;
            Some(pqc)
        }
    };

    // The classical arm (spec 09 §5b): the signing key's classical arm,
    // emitted unless the PQC-only policy forbids it (spec 09 §5c). A key
    // with no classical signing arm at all (the CNSA 2.0 mint) emits none.
    let classical_present = tebako_signer::pqc::classical_signing_arm_present(&press.secret_key)
        .map_err(|e| e.to_string())?;
    let emit_classical = classical_present && !spec.require_pqc_only;

    // The PQC arm the profile selects (spec 09 §5b/§5c): a requested PQC
    // key's arm, else the signing key's own.
    let pqc_arm = resolve_pqc_arm(profile, &press, pqc_key.as_ref())?;
    if spec.require_pqc_only && pqc_arm.is_none() {
        return Err(format!(
            "pqc-only policy: {} forbids the classical arm and this signing lane has no {}              arm to emit — supply a key carrying the arm or a --pqc-key (spec 09 §5c)",
            tpkg::pqc_profile::REQUIRE_PQC_ONLY_ENV,
            profile.algorithm()
        ));
    }

    let mut files = Vec::with_capacity(spec.artifacts.len());
    let mut issuer = None;
    for artifact in spec.artifacts {
        let (digest, arm_issuer) = sign_artifact(
            artifact,
            &press,
            emit_classical,
            pqc_arm.as_ref(),
            passphrase.as_ref(),
        )?;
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
        if emit_classical {
            let armored = armored_signature(
                &press,
                &press.fingerprint,
                body.as_bytes(),
                passphrase.as_ref(),
            )?;
            let asc_path = dir.join("SHA256SUMS.asc");
            std::fs::write(&asc_path, &armored)
                .map_err(|e| format!("cannot write {}: {e}", asc_path.display()))?;
        }
        if let Some(arm) = &pqc_arm {
            let pqc_armored = arm_signature(arm, body.as_bytes(), passphrase.as_ref())?;
            let pqc_path = dir.join(format!("SHA256SUMS{}", arm.kind.suffix()));
            std::fs::write(&pqc_path, &pqc_armored)
                .map_err(|e| format!("cannot write {}: {e}", pqc_path.display()))?;
        }
        sums = Some(sums_path);
    }

    Ok(SignOutcome {
        keyid: press.keyid_hex(),
        subkey_issuer: issuer.filter(|i| *i != press.keyid_hex()),
        pqc_keyid: pqc_arm.as_ref().map(|arm| arm.key.keyid_hex()),
        pqc_arm: pqc_arm.as_ref().map(|arm| arm.kind),
        files,
        sums,
    })
}

/// The PQC arm a signing lane serves: the requested PQC key's arm when
/// one was given, else the signing key's own. `None` = the key carries no
/// arm for the profile (`hybrid`: a classical-only line, said out loud
/// when a PQC key was given; `cnsa2`: the arm was explicitly requested
/// and its absence is the named error).
fn resolve_pqc_arm<'a>(
    profile: tpkg::pqc_profile::PqcProfile,
    press: &'a PressKey,
    pqc_key: Option<&'a PressKey>,
) -> Result<Option<PqcArm<'a>>, String> {
    let source = pqc_key.unwrap_or(press);
    match profile {
        tpkg::pqc_profile::PqcProfile::Hybrid => {
            match tebako_signer::pqc::pqc_arm_fingerprint(&source.secret_key)
                .map_err(|e| e.to_string())?
            {
                Some(fingerprint) => Ok(Some(PqcArm {
                    key: source,
                    fingerprint,
                    kind: tpkg::pqc_profile::ArmKind::Pqc,
                })),
                None => {
                    if pqc_key.is_some() {
                        eprintln!(
                            "tebako: WARNING: a pqc signing key was given but it carries no {} arm ({}) — signing classical-only",
                            profile.algorithm(),
                            tebako_signer::pqc::compiled_out_reason()
                        );
                    }
                    Ok(None)
                }
            }
        }
        tpkg::pqc_profile::PqcProfile::Cnsa2 => {
            match tebako_signer::cnsa2::cnsa2_arm_fingerprint(&source.secret_key)
                .map_err(|e| e.to_string())?
            {
                Some(fingerprint) => Ok(Some(PqcArm {
                    key: source,
                    fingerprint,
                    kind: tpkg::pqc_profile::ArmKind::MlDsa87,
                })),
                None => Err(format!(
                    "pqc profile: the '{}' profile was requested but the signing key carries no \
                     {} signing subkey — mint a CNSA 2.0 key (tebako_signer::cnsa2::generate_cnsa2_key) \
                     or add the arm to a v6 key (add_cnsa2_signing_subkey); a requested profile is \
                     never silently downgraded (spec 09 §5c)",
                    profile.name(),
                    profile.algorithm()
                )),
            }
        }
    }
}

/// The key + arm fingerprint + arm kind that produce the PQC sidecar.
struct PqcArm<'a> {
    key: &'a PressKey,
    fingerprint: String,
    kind: tpkg::pqc_profile::ArmKind,
}

/// One armored detached signature over `data`, from the named arm of
/// `press` (a primary fingerprint resolves to the classical arm — the
/// signer's own rule).
fn armored_signature(
    press: &PressKey,
    arm: &str,
    data: &[u8],
    passphrase: Option<&tebako_signer::KeyPassphrase>,
) -> Result<Vec<u8>, String> {
    let sig =
        tebako_signer::sign_detached_with_passphrase(data, &press.secret_key, arm, passphrase)
            .map_err(|e| e.to_string())?;
    rnp::armor_bytes(&sig, rnp::ops::ArmorType::Signature)
        .map_err(|e| format!("cannot armor the signature: {e}"))
}

/// The PQC arm's armored detached signature: the CNSA 2.0 lane signs
/// over SHA-512 with the named ML-DSA-87+Ed448 subkey (spec 09 §5c); the
/// hybrid lane signs through the signer's unchanged composite path.
fn arm_signature(
    arm: &PqcArm<'_>,
    data: &[u8],
    passphrase: Option<&tebako_signer::KeyPassphrase>,
) -> Result<Vec<u8>, String> {
    let sig = match arm.kind {
        tpkg::pqc_profile::ArmKind::MlDsa87 => tebako_signer::cnsa2::sign_detached_cnsa2(
            data,
            &arm.key.secret_key,
            &arm.fingerprint,
            passphrase,
        )
        .map_err(|e| e.to_string())?,
        _ => tebako_signer::sign_detached_with_passphrase(
            data,
            &arm.key.secret_key,
            &arm.fingerprint,
            passphrase,
        )
        .map_err(|e| e.to_string())?,
    };
    rnp::armor_bytes(&sig, rnp::ops::ArmorType::Signature)
        .map_err(|e| format!("cannot armor the signature: {e}"))
}

/// Sign one file in place: `<name>.asc` from the signing key's classical
/// arm (when `emit_classical`), and the profile's PQC arm sidecar
/// (`<name>.pqc.asc` or `<name>.ml-dsa87.asc`, spec 09 §5b/§5c) when the
/// lane resolved one. Returns the file's sha256 and the classical arm's
/// keyid.
fn sign_artifact(
    artifact: &Path,
    press: &PressKey,
    emit_classical: bool,
    pqc_arm: Option<&PqcArm<'_>>,
    passphrase: Option<&tebako_signer::KeyPassphrase>,
) -> Result<(String, Option<String>), String> {
    let data = std::fs::read(artifact)
        .map_err(|_| format!("cannot read artifact: {}", artifact.display()))?;
    let name = artifact
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut issuer = None;
    if emit_classical {
        let armored = armored_signature(press, &press.fingerprint, &data, passphrase)?;
        // The signature's actual issuer: the signing ARM. Registry signature
        // pins name the PRIMARY (spec 09 §9); the issuer is reported for
        // transparency, and the install-time check resolves it back.
        issuer = tebako_signer::signature_issuer_fingerprint(
            &rnp::dearmor_bytes(&armored).map_err(|e| e.to_string())?,
        )
        .ok()
        .and_then(|fp| tebako_signer::keyid_bytes_from_fingerprint(&fp).ok())
        .map(|b| tebako_signer::hex_lower(&b));
        let asc = artifact.with_file_name(format!("{name}.asc"));
        std::fs::write(&asc, &armored)
            .map_err(|e| format!("cannot write {}: {e}", asc.display()))?;
    }
    if let Some(arm) = pqc_arm {
        let pqc_armored = arm_signature(arm, &data, passphrase)?;
        let pqc_asc = artifact.with_file_name(format!("{name}{}", arm.kind.suffix()));
        std::fs::write(&pqc_asc, &pqc_armored)
            .map_err(|e| format!("cannot write {}: {e}", pqc_asc.display()))?;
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
                pqc_keyid: None,
                pqc_key_file: None,
                no_sums: false,
                sums_dir: Some(&dir),
                passphrase: None,
                artifacts: std::slice::from_ref(&artifact),
                pqc_profile: None,
                require_pqc_only: false,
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
                pqc_keyid: None,
                pqc_key_file: None,
                no_sums: true,
                sums_dir: None,
                passphrase: None,
                artifacts: std::slice::from_ref(&artifact),
                pqc_profile: None,
                require_pqc_only: false,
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

    #[cfg(unix)]
    #[test]
    fn two_keys_sign_the_two_arms_and_the_outcome_names_both() {
        // The dual-signature transition's shape: the classical key every
        // toolchain reads signs the .asc, the new anchor's instrument
        // signs the .pqc.asc. Each arm verifies against its own key.
        let home = temp_home("two");
        let classical = tebako_signer::press_local_key(&home).unwrap();
        let dm = tebako_signer::pqc::generate_dual_mode_key(
            "tebako-pkg two-key test <dual@tebako.invalid>",
        )
        .expect("mint");
        let instrument = tebako_signer::pqc::export_signing_instrument(&dm.secret_key).unwrap();
        std::fs::create_dir_all(home.join("keys")).unwrap();
        std::fs::write(home.join("keys").join("pqc-signing.key"), &instrument).unwrap();
        let pqc_keyid = tebako_signer::hex_lower(
            &tebako_signer::keyid_bytes_from_fingerprint(&dm.primary_fingerprint).unwrap(),
        );
        let data = b"a sidecar under two keys";
        let artifact = home.join("two.cdx.json");
        std::fs::write(&artifact, data).unwrap();

        let out = sign_files(
            &home,
            &SignSpec {
                keyid: None,
                key_file: None,
                pqc_keyid: Some(pqc_keyid.as_str()),
                pqc_key_file: None,
                no_sums: true,
                sums_dir: None,
                passphrase: None,
                artifacts: std::slice::from_ref(&artifact),
                pqc_profile: None,
                require_pqc_only: false,
            },
        )
        .unwrap();
        assert_eq!(out.keyid, classical.keyid_hex(), "the classical pin");
        assert_eq!(
            out.pqc_keyid.as_deref(),
            Some(pqc_keyid.as_str()),
            "the pqc pin"
        );

        let asc = std::fs::read(home.join("two.cdx.json.asc")).unwrap();
        assert!(
            trusted(&classical.public_key, data, &asc),
            "the .asc is the classical key's"
        );
        let pqc_asc = std::fs::read(home.join("two.cdx.json.pqc.asc")).unwrap();
        let issuer =
            tebako_signer::signature_issuer_fingerprint(&rnp::dearmor_bytes(&pqc_asc).unwrap())
                .unwrap();
        assert!(issuer.eq_ignore_ascii_case(&dm.pqc_sub_fingerprint));
        assert!(
            trusted(&dm.public_key, data, &pqc_asc),
            "the .pqc.asc is the anchor's"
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
                pqc_keyid: None,
                pqc_key_file: None,
                no_sums: true,
                sums_dir: None,
                passphrase: None,
                artifacts: &[artifact],
                pqc_profile: None,
                require_pqc_only: false,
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
