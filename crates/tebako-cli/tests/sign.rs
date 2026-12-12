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
