//! `tebako sign` — the detached-signature lane in the one CLI. A
//! separate test binary: the home comes from the process env, which is
//! process-global; the test here takes the one lock. The engine's own
//! suite (tebako-pkg `sign`) covers the lane's shapes — the dual-mode
//! instrument by keyid included; this file proves the CLI surface.

use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tebako-cli-sign-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn arg(value: &str) -> String {
    value.to_string()
}

#[test]
fn sign_signs_with_the_press_local_key_and_names_its_failures() {
    let _guard = ENV_LOCK.lock().unwrap();
    let dir = scratch("lane");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    std::env::set_var("TEBAKO_HOME", &home);

    let artifact = dir.join("notes.cdx.json");
    let data = b"an sbom's bytes";
    fs::write(&artifact, data).unwrap();
    let path = arg(&artifact.display().to_string());

    // the lane: a detached .asc that verifies against the press key
    tebako_cli::sign::run(&[arg("--no-sums"), path.clone()]).unwrap();
    let press = tebako_signer::press_local_key(&home).unwrap();
    let signature = fs::read(dir.join("notes.cdx.json.asc")).unwrap();
    assert!(
        matches!(
            tebako_signer::verify_detached_full(&press.public_key, data, &signature).unwrap(),
            tebako_signer::VerifyOutcome::Trusted(_)
        ),
        "the .asc verifies against the signing key"
    );
    assert!(
        !dir.join("notes.cdx.json.pqc.asc").exists(),
        "a classical key emits no pqc arm"
    );

    // A valued flag consumes its value — the value is never an artifact.
    // (The first cut collected it: "cannot read artifact: <keyid>". The
    // proof needs a value that is NOT a file: a --key-file path would be
    // silently signed as a second artifact and the bug would pass.)
    let donor = scratch("donor");
    let key = tebako_signer::press_local_key(&donor).unwrap();
    let keys = home.join("keys"); // the lane resolves keys under TEBAKO_HOME
    fs::create_dir_all(&keys).unwrap();
    fs::copy(
        donor.join("keys").join("press-local.key"),
        keys.join("ci-signing.key"),
    )
    .unwrap();
    let by_flag = dir.join("by-flag.cdx.json");
    let data = b"signed through a valued flag";
    fs::write(&by_flag, data).unwrap();
    tebako_cli::sign::run(&[
        arg("--key"),
        arg(&key.keyid_hex()),
        arg("--no-sums"),
        arg(&by_flag.display().to_string()),
    ])
    .unwrap();
    let signature = fs::read(dir.join("by-flag.cdx.json.asc")).unwrap_or_else(|e| {
        panic!("the flag's value was not read as an artifact, and the file was signed: {e}")
    });
    assert!(
        matches!(
            tebako_signer::verify_detached_full(&key.public_key, data, &signature).unwrap(),
            tebako_signer::VerifyOutcome::Trusted(_)
        ),
        "the .asc verifies against the key the flag named"
    );
    // the flag's value left no sidecar of its own — it was never an artifact
    assert!(
        !dir.join(format!("{}.asc", key.keyid_hex())).exists(),
        "the keyid was signed as an artifact"
    );

    // usage: no artifacts, an unknown option, a value-less flag
    for (args, needle) in [
        (vec![], "usage: tebako sign"),
        (
            vec![arg("--bogus"), path.clone()],
            "unknown sign option '--bogus'",
        ),
        (vec![arg("--key")], "--key needs a value"),
    ] {
        let err = tebako_cli::sign::run(&args).unwrap_err();
        assert_eq!(err.code, 64, "{args:?}: {err:?}");
        assert!(err.message.contains(needle), "{args:?}: {err:?}");
    }

    // a keyid nothing matches is the signature-failure class (71)
    let err = tebako_cli::sign::run(&[
        arg("--key"),
        arg("0123456789abcdef"),
        arg("--no-sums"),
        path,
    ])
    .unwrap_err();
    assert_eq!(err.code, 71, "{err:?}");
    assert!(
        err.message
            .contains("no secret key with keyid 0123456789abcdef"),
        "{err:?}"
    );

    std::env::remove_var("TEBAKO_HOME");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sign_cnsa2_profile_emits_the_ml_dsa87_arm_and_names_its_refusals() {
    let _guard = ENV_LOCK.lock().unwrap();
    let dir = scratch("cnsa2");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    std::env::set_var("TEBAKO_HOME", &home);
    let keys = home.join("keys");
    fs::create_dir_all(&keys).unwrap();

    // The CNSA 2.0 key: ML-DSA-87+Ed448 signing subkey, no classical arm.
    let cnsa2 = tebako_signer::cnsa2::generate_cnsa2_key("cnsa2 cli test <c@tebako.invalid>")
        .expect("mint");
    fs::write(keys.join("cnsa2.key"), &cnsa2.secret_key).unwrap();
    let keyid = tebako_signer::hex_lower(
        &tebako_signer::keyid_bytes_from_fingerprint(&cnsa2.primary_fingerprint).unwrap(),
    );

    let artifact = dir.join("sidecar.cdx.json");
    let data = b"an sbom's bytes under the CNSA 2.0 profile";
    fs::write(&artifact, data).unwrap();
    tebako_cli::sign::run(&[
        arg("--key"),
        arg(&keyid),
        arg("--pqc-profile"),
        arg("cnsa2"),
        arg("--require-pqc-only"),
        arg("--no-sums"),
        arg(&artifact.display().to_string()),
    ])
    .unwrap();

    assert!(
        dir.join("sidecar.cdx.json.ml-dsa87.asc").is_file(),
        "the cnsa2 profile emits the .ml-dsa87.asc arm"
    );
    assert!(
        !dir.join("sidecar.cdx.json.asc").exists(),
        "a CNSA 2.0 key carries no classical signing arm"
    );
    assert!(
        !dir.join("sidecar.cdx.json.pqc.asc").exists(),
        "the cnsa2 profile does not emit the hybrid pqc arm"
    );
    let signature = fs::read(dir.join("sidecar.cdx.json.ml-dsa87.asc")).unwrap();
    assert!(
        matches!(
            tebako_signer::verify_detached_full(&cnsa2.public_key, data, &signature).unwrap(),
            tebako_signer::VerifyOutcome::Trusted(_)
        ),
        "the ml-dsa87 arm verifies against the CNSA 2.0 key"
    );
    assert_eq!(
        tebako_signer::signature_issuer_fingerprint(
            &tebako_signer::dearmor_bytes(&signature).unwrap()
        )
        .unwrap(),
        cnsa2.cnsa2_arm_fingerprint
    );

    // The requested profile is never silently downgraded: a classical key
    // has no ML-DSA-87+Ed448 arm.
    let press_artifact = dir.join("classical.cdx.json");
    fs::write(&press_artifact, b"classical bytes").unwrap();
    let err = tebako_cli::sign::run(&[
        arg("--pqc-profile"),
        arg("cnsa2"),
        arg("--no-sums"),
        arg(&press_artifact.display().to_string()),
    ])
    .unwrap_err();
    assert_eq!(err.code, 71, "{err:?}");
    assert!(err.message.contains("cnsa2"), "{err:?}");
    assert!(
        err.message.contains("ML-DSA-87+ED448"),
        "the refusal names the missing arm: {err:?}"
    );
    assert!(
        !dir.join("classical.cdx.json.ml-dsa87.asc").exists(),
        "no arm is emitted on the refusal"
    );

    // The PQC-only policy refuses a lane that can only produce the
    // classical arm, by name.
    let err = tebako_cli::sign::run(&[
        arg("--require-pqc-only"),
        arg("--no-sums"),
        arg(&press_artifact.display().to_string()),
    ])
    .unwrap_err();
    assert_eq!(err.code, 71, "{err:?}");
    assert!(err.message.contains("pqc-only policy"), "{err:?}");
    assert!(err.message.contains("TEBAKO_REQUIRE_PQC_ONLY"), "{err:?}");

    // An unknown profile is a named usage error.
    let err = tebako_cli::sign::run(&[
        arg("--pqc-profile"),
        arg("bogus"),
        arg("--no-sums"),
        arg(&press_artifact.display().to_string()),
    ])
    .unwrap_err();
    assert_eq!(err.code, 64, "{err:?}");
    assert!(
        err.message.contains("unknown PQC profile 'bogus'"),
        "{err:?}"
    );

    std::env::remove_var("TEBAKO_HOME");
    let _ = fs::remove_dir_all(&dir);
}
