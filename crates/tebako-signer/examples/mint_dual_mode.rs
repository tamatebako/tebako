//! The root-ceremony mint (docs/root-ceremony.md §3's executable form):
//! mint the dual-mode anchor — the v6 key carrying the classical Ed25519
//! signing arm and the RFC 9980 composite ML-DSA-65+Ed25519 arm — write
//! the exports, and prove both arms sign+verify before the pen leaves
//! the paper. The ceremony's offline act; the outputs land where the
//! operator names, never in a repository.
//!
//! Usage:
//!   cargo run -p tebako-signer --features pqc --example mint_dual_mode -- \
//!     --userid "<uid>" --out <dir>
//!
//! Writes: anchor.key.asc (0600, the secret — NEVER committed),
//! anchor.pub.asc (0644, the public half), anchor.meta.json (the
//! fingerprints + keyids the ceremony log records). Prints the public
//! facts + the arm proofs; the secret is never echoed.

#[cfg(all(feature = "pqc", unix))]
fn main() {
    let mut mode = "mint".to_string();
    let mut userid = None;
    let mut out = None;
    let mut from_secret = None;
    let mut anchor_dir = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--mode" => mode = args.next().unwrap_or_default(),
            "--userid" => userid = args.next(),
            "--out" => out = args.next(),
            "--from-secret" => from_secret = args.next(),
            "--anchor-dir" => anchor_dir = args.next(),
            other => {
                eprintln!("unexpected argument: {other}");
                std::process::exit(64);
            }
        }
    }
    let out = out.unwrap_or_else(|| {
        eprintln!("--out is required (the ceremony directory)");
        std::process::exit(64);
    });
    std::fs::create_dir_all(&out).expect("create the ceremony directory");
    match mode.as_str() {
        "mint" => mint(userid, &out),
        "successor" => successor(from_secret, anchor_dir, &out),
        "ci-subkey" => ci_subkey(anchor_dir, &out),
        other => {
            eprintln!("unknown mode: {other} (mint | successor | ci-subkey)");
            std::process::exit(64);
        }
    }
}

/// The mint (runbook §3): the fresh v6 dual-mode anchor.
#[cfg(all(feature = "pqc", unix))]
fn mint(userid: Option<String>, out: &str) {
    let userid = userid.unwrap_or_else(|| {
        eprintln!("--userid is required");
        std::process::exit(64);
    });

    println!("== minting the dual-mode anchor");
    println!("userid: {userid}");
    let dm = tebako_signer::pqc::generate_dual_mode_key(&userid).expect("the mint");

    // The version evidence: v6 by construction (the composite arm exists
    // only at v6), recorded so the shape's reader-compatibility is on
    // the record.
    let ctx = rnp::Context::new().expect("ctx");
    ctx.load_keys(
        rnp::KeyringFormat::Gpg,
        &dm.public_key,
        rnp::LoadSaveFlags::PUBLIC,
    )
    .expect("load the minted public key");
    let primary = ctx
        .find_key(rnp::KeyIdentifier::Fingerprint(&dm.primary_fingerprint))
        .expect("find")
        .expect("the minted primary");
    let version = primary.version().expect("version");

    // The arm proofs: BOTH arms sign + verify against the minted key
    // before anything is written — a key that cannot prove both modes
    // never leaves this process.
    let msg = b"the canonical trailer bytes of a tebako package";
    let classical_sig =
        tebako_signer::sign_detached(msg, &dm.secret_key, &dm.classical_sub_fingerprint)
            .expect("the classical arm signs");
    let pqc_sig = tebako_signer::sign_detached(msg, &dm.secret_key, &dm.pqc_sub_fingerprint)
        .expect("the PQC arm signs");
    for (name, sig) in [("classical", &classical_sig), ("pqc", &pqc_sig)] {
        let outcome =
            tebako_signer::verify_detached_full(&dm.public_key, msg, sig).expect("verify");
        match outcome {
            tebako_signer::VerifyOutcome::Trusted(_) => println!("arm proof {name}: Trusted"),
            other => {
                eprintln!("arm proof {name} FAILED: {other:?} — the mint is rejected");
                std::process::exit(70);
            }
        }
    }

    // The exports. The secret lands 0600 by explicit chmod AFTER the
    // write (create mode is umask-dependent; the ceremony leaves nothing
    // to the umask).
    let key_path = std::path::Path::new(&out).join("anchor.key.asc");
    let pub_path = std::path::Path::new(&out).join("anchor.pub.asc");
    let meta_path = std::path::Path::new(&out).join("anchor.meta.json");
    std::fs::write(&key_path, &dm.secret_key).expect("write the secret key");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key_path, std::fs::Permissions::from_mode(0o600))
            .expect("chmod 0600 the secret key");
    }
    std::fs::write(&pub_path, &dm.public_key).expect("write the public key");
    let keyid_hex = tebako_signer::hex_lower(&dm.pqc_sub_keyid);
    let meta = format!(
        concat!(
            "{{\n",
            "  \"userid\": {userid:?},\n",
            "  \"primary_version\": {version},\n",
            "  \"primary_fingerprint\": {primary:?},\n",
            "  \"classical_sub_fingerprint\": {classical:?},\n",
            "  \"pqc_sub_fingerprint\": {pqc:?},\n",
            "  \"pqc_sub_keyid\": {keyid:?},\n",
            "  \"pqc_algorithm\": \"ML-DSA-65+ED25519\"\n",
            "}}\n"
        ),
        userid = userid,
        version = version,
        primary = dm.primary_fingerprint,
        classical = dm.classical_sub_fingerprint,
        pqc = dm.pqc_sub_fingerprint,
        keyid = keyid_hex,
    );
    std::fs::write(&meta_path, meta).expect("write the metadata");

    println!("== the anchor (public facts)");
    println!("primary version:      {version}");
    println!("primary fingerprint:  {}", dm.primary_fingerprint);
    println!("classical arm fp:     {}", dm.classical_sub_fingerprint);
    println!("PQC arm fp:           {}", dm.pqc_sub_fingerprint);
    println!("PQC arm keyid:        {keyid_hex}");
    println!("== written");
    println!("secret (0600): {}", key_path.display());
    println!("public:        {}", pub_path.display());
    println!("metadata:      {}", meta_path.display());
}

/// Runbook §3's second act: the executed (v4) root signs the successor
/// statement that forwards trust to the minted anchor. The v4 root's
/// secret never leaves the operator's hands in the designed flow — this
/// mode takes its path, signs, and writes ONLY the statement.
#[cfg(all(feature = "pqc", unix))]
fn successor(from_secret: Option<String>, anchor_dir: Option<String>, out: &str) {
    use tebako_signer::sign_successor_statement;
    let from_secret = from_secret.unwrap_or_else(|| {
        eprintln!("--from-secret <the executed root's .key.asc> is required");
        std::process::exit(64);
    });
    let anchor_dir = anchor_dir.unwrap_or_else(|| {
        eprintln!("--anchor-dir <the mint's directory> is required");
        std::process::exit(64);
    });
    let meta: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(format!("{anchor_dir}/anchor.meta.json"))
            .expect("read anchor.meta.json (run --mode mint first)"),
    )
    .expect("parse anchor.meta.json");
    let anchor_fp = meta["primary_fingerprint"]
        .as_str()
        .expect("primary_fingerprint");
    let root_secret = std::fs::read(&from_secret).expect("read the executed root's secret key");

    // The predecessor is the key that signs — resolve its fingerprint
    // from the secret itself, so the statement names what actually
    // signed it (never a typed-in value).
    let ctx = rnp::Context::new().expect("ctx");
    ctx.load_keys(
        rnp::KeyringFormat::Gpg,
        &root_secret,
        rnp::LoadSaveFlags::SECRET,
    )
    .expect("load the executed root's secret key");
    let pred_fp = ctx
        .identifiers(rnp::IdentifierKind::Fingerprint)
        .expect("iterate")
        .next()
        .expect("the executed root holds a primary")
        .to_uppercase();

    println!("== signing the successor statement");
    println!("predecessor (the signing root): {pred_fp}");
    println!("successor   (the dual-mode anchor): {anchor_fp}");
    let stmt = sign_successor_statement(&root_secret, &pred_fp, anchor_fp)
        .expect("sign the successor statement");
    let path = std::path::Path::new(out).join("successor-statement.asc");
    std::fs::write(&path, &stmt).expect("write the successor statement");
    println!("== written");
    println!("statement: {}", path.display());
}

/// Runbook §6's CI instrument: the anchor's signing arms — BOTH of them
/// on a dual-mode anchor — exported as the org-secret material
/// (TEBAKO_CI_SIGNING_KEY), with the primary left PUBLIC. The cut is
/// `export_signing_instrument`'s (librnp has no secret-subkeys-only
/// export: a plain subkey export carries the primary's secret along),
/// so nothing a CI secret holds can certify, rotate, or extend the root.
#[cfg(all(feature = "pqc", unix))]
fn ci_subkey(anchor_dir: Option<String>, out: &str) {
    let anchor_dir = anchor_dir.unwrap_or_else(|| {
        eprintln!("--anchor-dir <the mint's directory> is required");
        std::process::exit(64);
    });
    let meta: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(format!("{anchor_dir}/anchor.meta.json"))
            .expect("read anchor.meta.json (run --mode mint first)"),
    )
    .expect("parse anchor.meta.json");
    let field = |name: &str| {
        meta[name]
            .as_str()
            .unwrap_or_else(|| panic!("{name} missing from anchor.meta.json"))
            .to_string()
    };
    let primary_fp = field("primary_fingerprint");
    let classical_fp = field("classical_sub_fingerprint");
    let pqc_fp = meta["pqc_sub_fingerprint"].as_str().map(str::to_string);
    let secret =
        std::fs::read(format!("{anchor_dir}/anchor.key.asc")).expect("read anchor.key.asc");

    // The cut fails closed unless the primary cannot sign with it.
    let exported = tebako_signer::pqc::export_signing_instrument(&secret)
        .expect("cut the CI instrument (the primary must stay public)");

    // The proof, per arm: the instrument signs and the anchor's PUBLIC
    // half verifies — exactly CI's shape (secret instrument here, public
    // anchor on the verifier's side).
    let msg = b"the canonical trailer bytes of a tebako package";
    let public =
        std::fs::read(format!("{anchor_dir}/anchor.pub.asc")).expect("read anchor.pub.asc");
    let mut arms = vec![("classical", classical_fp.as_str())];
    if let Some(pqc) = pqc_fp.as_deref() {
        arms.push(("pqc", pqc));
    }
    for (name, fp) in &arms {
        let sig = tebako_signer::sign_detached(msg, &exported, fp).unwrap_or_else(|e| {
            panic!("the exported instrument does not sign with the {name} arm: {e}")
        });
        match tebako_signer::verify_detached_full(&public, msg, &sig).expect("verify") {
            tebako_signer::VerifyOutcome::Trusted(_) => println!("arm proof {name}: Trusted"),
            other => {
                eprintln!("instrument proof FAILED on the {name} arm: {other:?}");
                std::process::exit(70);
            }
        }
    }
    // And the negative proof: the primary's authority did not make it.
    // The named-key form: sign_detached itself routes a primary to its
    // arm, so the proof asks for the primary explicitly.
    if tebako_signer::sign_detached_as(msg, &exported, &primary_fp).is_ok() {
        eprintln!("instrument proof FAILED: the primary signs with the instrument");
        std::process::exit(70);
    }
    println!("primary proof: the instrument cannot sign with the primary");

    let path = std::path::Path::new(out).join("ci-signing.key.asc");
    std::fs::write(&path, &exported).expect("write the CI instrument");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .expect("chmod 0600 the CI instrument");
    }
    println!("== written");
    println!("CI instrument (0600): {}", path.display());
}

#[cfg(not(all(feature = "pqc", unix)))]
fn main() {
    eprintln!("the ceremony mint needs the pqc feature on a unix host");
    std::process::exit(65);
}
