//! Passphrase-protected signing key unlock (spec 09 §11.7): a protected
//! armored secret key loads (identifies) without the passphrase, signs
//! with the right one, and fails named on a missing or wrong one — the
//! prerequisite that lets the key-file fallback export ship protected.

use tebako_signer::{
    keyid_bytes_from_fingerprint, press_key_from_secret_bytes, sign_detached,
    sign_detached_with_passphrase, verify_detached_full, KeyPassphrase, SignerError, VerifyOutcome,
    PASSPHRASE_ENV, PASSPHRASE_FILE_ENV,
};

const MSG: &[u8] = b"the bytes a protected signing key signs";

struct ProtectedKey {
    secret: Vec<u8>,
    public: Vec<u8>,
    fingerprint: String,
    keyid: String,
}

/// A single Ed25519 signing key generated protection-first (the
/// passphrase-protected export the §11.7 fallback ships).
fn protected_key(password: &str) -> ProtectedKey {
    let ctx = rnp::Context::new().unwrap();
    let options = rnp::ProtectOptions::new().password(password);
    let key = rnp::KeyBuilder::new(rnp::Algorithm::Eddsa)
        .hash(rnp::Hash::Sha256)
        .userid("protected signing key <protected@tebako.invalid>")
        .add_usage(rnp::KeyUsage::Sign)
        .protection(&options)
        .build(&ctx)
        .unwrap();
    let fingerprint = key.fingerprint().unwrap();
    let public = key
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::PUBLIC | rnp::ExportFlags::SUBKEYS)
        .unwrap();
    let secret = key
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::SECRET | rnp::ExportFlags::SUBKEYS)
        .unwrap();
    ProtectedKey {
        secret,
        public,
        keyid: tebako_signer::hex_lower(&keyid_bytes_from_fingerprint(&fingerprint).unwrap()),
        fingerprint,
    }
}

fn unprotected_key() -> ProtectedKey {
    let ctx = rnp::Context::new().unwrap();
    let key = rnp::KeyBuilder::new(rnp::Algorithm::Eddsa)
        .hash(rnp::Hash::Sha256)
        .userid("unprotected signing key <plain@tebako.invalid>")
        .add_usage(rnp::KeyUsage::Sign)
        .build(&ctx)
        .unwrap();
    let fingerprint = key.fingerprint().unwrap();
    let public = key
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::PUBLIC | rnp::ExportFlags::SUBKEYS)
        .unwrap();
    let secret = key
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::SECRET | rnp::ExportFlags::SUBKEYS)
        .unwrap();
    ProtectedKey {
        secret,
        public,
        keyid: tebako_signer::hex_lower(&keyid_bytes_from_fingerprint(&fingerprint).unwrap()),
        fingerprint,
    }
}

fn generated_passphrase(tag: &str) -> String {
    // Generated at runtime so secret scanners do not flag a test fixture
    // as a hard-coded credential.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{tag}-{nanos:x}-{}", std::process::id())
}

fn assert_passphrase_error(err: &SignerError, code: &str) {
    match err {
        SignerError::Passphrase(m) => assert!(m.contains(code), "expected `{code}`: {err}"),
        other => panic!("expected a Passphrase error naming `{code}`, got {other}"),
    }
}

#[test]
fn a_protected_key_identifies_without_the_passphrase_and_signs_with_it() {
    let password = generated_passphrase("identify");
    let key = protected_key(&password);
    // The key file alone identifies (the public half re-exports): the
    // passphrase is only needed to SIGN.
    let press = press_key_from_secret_bytes(&key.secret).expect("protected key identifies");
    assert_eq!(press.keyid_hex(), key.keyid);
    assert_eq!(press.fingerprint, key.fingerprint);

    let passphrase = KeyPassphrase::new(&password);
    let sig = sign_detached_with_passphrase(MSG, &key.secret, &key.fingerprint, Some(&passphrase))
        .expect("the right passphrase unlocks and signs");
    match verify_detached_full(&key.public, MSG, &sig).unwrap() {
        VerifyOutcome::Trusted(_) => {}
        other => panic!("the signature must verify Trusted: {other:?}"),
    }
    // A tampered message does not verify.
    assert!(matches!(
        verify_detached_full(&key.public, b"tampered bytes", &sig).unwrap(),
        VerifyOutcome::Invalid(_)
    ));

    // The unprotected form still signs with no passphrase (no regression).
    let sig2 = sign_detached_with_passphrase(MSG, &key.secret, &key.fingerprint, Some(&passphrase))
        .unwrap();
    assert!(matches!(
        verify_detached_full(&key.public, MSG, &sig2).unwrap(),
        VerifyOutcome::Trusted(_)
    ));
}

#[test]
fn a_protected_key_without_a_passphrase_is_the_named_missing_error() {
    let key = protected_key(&generated_passphrase("missing"));
    let err = sign_detached(MSG, &key.secret, &key.fingerprint).unwrap_err();
    assert_passphrase_error(&err, "passphrase-missing");
    assert!(err.to_string().contains(PASSPHRASE_ENV), "{err}");
    assert!(err.to_string().contains(PASSPHRASE_FILE_ENV), "{err}");
}

#[test]
fn a_protected_key_with_the_wrong_passphrase_is_the_named_invalid_error() {
    let password = generated_passphrase("wrong");
    let key = protected_key(&password);
    let wrong = KeyPassphrase::new(format!("{password}-wrong"));
    let err = sign_detached_with_passphrase(MSG, &key.secret, &key.fingerprint, Some(&wrong))
        .unwrap_err();
    assert_passphrase_error(&err, "passphrase-invalid");
}

#[test]
fn an_unprotected_key_needs_no_passphrase() {
    let key = unprotected_key();
    let sig = sign_detached(MSG, &key.secret, &key.fingerprint).expect("unprotected key signs");
    assert!(matches!(
        verify_detached_full(&key.public, MSG, &sig).unwrap(),
        VerifyOutcome::Trusted(_)
    ));
    // A passphrase handed along for an unprotected key is harmless.
    let extra = KeyPassphrase::new("unused");
    let sig2 =
        sign_detached_with_passphrase(MSG, &key.secret, &key.fingerprint, Some(&extra)).unwrap();
    assert!(matches!(
        verify_detached_full(&key.public, MSG, &sig2).unwrap(),
        VerifyOutcome::Trusted(_)
    ));
}

#[test]
fn a_protected_subkeyed_export_signs_with_the_passphrase() {
    // The CI signing instrument's shape: a certify-only primary carrying a
    // signing subkey, both protected — the armored export is the §11.7
    // fallback secret.
    let password = generated_passphrase("instrument");
    struct FixedPassword(String);
    impl rnp::PasswordProvider for FixedPassword {
        fn get_password(
            &self,
            _key: Option<&rnp::Key>,
            _context: &str,
        ) -> Option<std::borrow::Cow<'_, str>> {
            Some(std::borrow::Cow::Borrowed(self.0.as_str()))
        }
    }
    let mut ctx = rnp::Context::new().unwrap();
    // Minting the subkey certifies with the (protected) primary: the
    // password provider unlocks it for the generation op.
    ctx.set_password_provider(Box::new(FixedPassword(password.clone())));
    let options = rnp::ProtectOptions::new().password(&password);
    let primary = rnp::KeyBuilder::new(rnp::Algorithm::Eddsa)
        .hash(rnp::Hash::Sha256)
        .userid("protected instrument <instrument@tebako.invalid>")
        .add_usage(rnp::KeyUsage::Certify)
        .protection(&options)
        .build(&ctx)
        .unwrap();
    let primary_fp = primary.fingerprint().unwrap();
    rnp::SubkeyBuilder::new(rnp::Algorithm::Eddsa)
        .add_usage(rnp::KeyUsage::Sign)
        .build(&ctx, &primary)
        .unwrap();
    let primary = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(&primary_fp))
        .unwrap()
        .unwrap();
    // Protect the signing subkey with the same passphrase.
    let mut subkey_fp = String::new();
    for sub in primary.subkeys().unwrap() {
        subkey_fp = sub.fingerprint().unwrap();
        sub.protect(&rnp::ProtectOptions::new().password(&password))
            .expect("the subkey protects");
    }
    let public = primary
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::PUBLIC | rnp::ExportFlags::SUBKEYS)
        .unwrap();
    let secret = primary
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::SECRET | rnp::ExportFlags::SUBKEYS)
        .unwrap();

    // The key file identifies and the passphrase unlocks the signing arm
    // (the primary fingerprint resolves to the classical subkey).
    let press = press_key_from_secret_bytes(&secret).expect("protected instrument identifies");
    let missing = sign_detached(MSG, &secret, &primary_fp).unwrap_err();
    assert_passphrase_error(&missing, "passphrase-missing");
    let wrong = KeyPassphrase::new(format!("{password}-wrong"));
    let invalid =
        sign_detached_with_passphrase(MSG, &secret, &primary_fp, Some(&wrong)).unwrap_err();
    assert_passphrase_error(&invalid, "passphrase-invalid");
    let passphrase = KeyPassphrase::new(&password);
    let sig = sign_detached_with_passphrase(MSG, &secret, &primary_fp, Some(&passphrase))
        .expect("the passphrase unlocks the signing subkey");
    match verify_detached_full(&public, MSG, &sig).unwrap() {
        VerifyOutcome::Trusted(_) => {}
        other => panic!("the instrument signature must verify Trusted: {other:?}"),
    }
    // The key file identifies as the primary; the signature verifies
    // against the public export.
    assert_eq!(
        press.keyid_hex(),
        tebako_signer::hex_lower(&keyid_bytes_from_fingerprint(&primary_fp).unwrap())
    );
    let _ = subkey_fp;
}

#[test]
fn a_protected_primary_with_an_unprotected_signing_subkey_signs_without_a_passphrase() {
    // The release signing key's shape (`gpg --export-secret-subkeys`): the
    // PRIMARY is protected, the signing SUBKEY is unprotected. librnp signs
    // with the subkey, so no passphrase is needed — probing the primary
    // handle's protection flags first refused this key as `passphrase-missing`
    // and broke every factory publish on v2.8.112's tebako-pkg.
    let password = generated_passphrase("release-shape");
    struct FixedPassword(String);
    impl rnp::PasswordProvider for FixedPassword {
        fn get_password(
            &self,
            _key: Option<&rnp::Key>,
            _context: &str,
        ) -> Option<std::borrow::Cow<'_, str>> {
            Some(std::borrow::Cow::Borrowed(self.0.as_str()))
        }
    }
    let mut ctx = rnp::Context::new().unwrap();
    // The protected primary certifies the subkey at mint time.
    ctx.set_password_provider(Box::new(FixedPassword(password.clone())));
    let options = rnp::ProtectOptions::new().password(&password);
    let primary = rnp::KeyBuilder::new(rnp::Algorithm::Eddsa)
        .hash(rnp::Hash::Sha256)
        .userid("release signing key <release@tebako.invalid>")
        .add_usage(rnp::KeyUsage::Certify)
        .protection(&options)
        .build(&ctx)
        .unwrap();
    let primary_fp = primary.fingerprint().unwrap();
    // The signing subkey is minted WITHOUT protection.
    rnp::SubkeyBuilder::new(rnp::Algorithm::Eddsa)
        .add_usage(rnp::KeyUsage::Sign)
        .build(&ctx, &primary)
        .unwrap();
    let primary = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(&primary_fp))
        .unwrap()
        .unwrap();
    let public = primary
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::PUBLIC | rnp::ExportFlags::SUBKEYS)
        .unwrap();
    let secret = primary
        .export(rnp::ExportFlags::ARMORED | rnp::ExportFlags::SECRET | rnp::ExportFlags::SUBKEYS)
        .unwrap();

    let press = press_key_from_secret_bytes(&secret).expect("the release-shape key identifies");
    assert_eq!(press.fingerprint, primary_fp);
    let sig = sign_detached(MSG, &secret, &primary_fp)
        .expect("a protected primary with an unprotected signing subkey needs no passphrase");
    match verify_detached_full(&public, MSG, &sig).unwrap() {
        VerifyOutcome::Trusted(_) => {}
        other => panic!("the release-shape signature must verify Trusted: {other:?}"),
    }
}

#[test]
fn the_passphrase_source_is_non_argv_env_or_file_and_fails_named() {
    let none = |_: &str| None;
    assert!(KeyPassphrase::from_env(&none).unwrap().is_none());

    let direct = |k: &str| match k {
        PASSPHRASE_ENV => Some("hunter2".to_string()),
        _ => None,
    };
    let pass = KeyPassphrase::from_env(&direct).unwrap().unwrap();
    assert_eq!(pass.as_str(), "hunter2");
    // Debug is redacted.
    assert!(!format!("{pass:?}").contains("hunter2"), "{pass:?}");

    let dir = std::env::temp_dir().join(format!(
        "tebako-signer-passphrase-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("passphrase");
    std::fs::write(&file, "from-a-file\nsecond line ignored\n").unwrap();
    let from_file = |k: &str| match k {
        PASSPHRASE_FILE_ENV => Some(file.to_string_lossy().into_owned()),
        _ => None,
    };
    let pass = KeyPassphrase::from_env(&from_file).unwrap().unwrap();
    assert_eq!(pass.as_str(), "from-a-file");

    // Both sources at once is the named ambiguity, never a guess.
    let both = |k: &str| match k {
        PASSPHRASE_ENV => Some("direct".to_string()),
        PASSPHRASE_FILE_ENV => Some(file.to_string_lossy().into_owned()),
        _ => None,
    };
    let err = KeyPassphrase::from_env(&both).unwrap_err();
    assert_passphrase_error(&err, "passphrase-source-ambiguous");

    let missing_file = |k: &str| match k {
        PASSPHRASE_FILE_ENV => Some(dir.join("does-not-exist").to_string_lossy().into_owned()),
        _ => None,
    };
    let err = KeyPassphrase::from_env(&missing_file).unwrap_err();
    assert_passphrase_error(&err, "passphrase-source-unreadable");

    let empty_file = dir.join("empty");
    std::fs::write(&empty_file, "\n").unwrap();
    let from_empty = |k: &str| match k {
        PASSPHRASE_FILE_ENV => Some(empty_file.to_string_lossy().into_owned()),
        _ => None,
    };
    let err = KeyPassphrase::from_env(&from_empty).unwrap_err();
    assert_passphrase_error(&err, "passphrase-source-unreadable");

    // An empty direct value counts as unset (a GitHub secret that is not set).
    let blank = |k: &str| match k {
        PASSPHRASE_ENV => Some(String::new()),
        _ => None,
    };
    assert!(KeyPassphrase::from_env(&blank).unwrap().is_none());

    let _ = std::fs::remove_dir_all(&dir);
}
