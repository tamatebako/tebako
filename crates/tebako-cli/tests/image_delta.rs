//! Image deltas (spec 55): content-defined chunking at press output, the
//! dual-signed content-addressed delta between two images, byte-identical
//! reconstruction, the named refusals (wrong base, tampered delta, missing
//! or untrusted signature arm) and the measured share a small update
//! transfers.
//!
//! The images are REAL press-output images: built in-process by the same
//! `image::build_image` the `tebako press` limnifs path calls (spec 20 §6),
//! from two trees that differ by one edited file and one added file.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tebako_cli::compliance::SigningKeys;
use tebako_cli::image::build_image;
use tebako_cli::image_delta::{self, ImageDeltaRequest};
use tebako_cli::options::PressImageFormat;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tebako-cli-image-delta-{tag}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A deterministic pseudo-random byte stream (xorshift64*), so the two
/// images are reproducible and incompressible (a compressed image whose
/// content is all zeros would share trivially).
fn stream(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        let word = state.wrapping_mul(0x2545_f491_4f6c_dd1d);
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.truncate(len);
    out
}

/// Mint a dual-mode (classical + PQC) signing key in the home's key store
/// and return its primary keyid (the sota_airgap fixture's idiom).
fn mint_dual_key(home: &Path) -> String {
    let dual =
        tebako_signer::pqc::generate_dual_mode_key("tebako delta test <delta@tebako.invalid>")
            .expect("mint dual-mode key");
    let instrument = tebako_signer::pqc::export_signing_instrument(&dual.secret_key).unwrap();
    fs::create_dir_all(home.join("keys")).unwrap();
    fs::write(home.join("keys/ci-signing.key"), &instrument).unwrap();
    tebako_signer::hex_lower(
        &tebako_signer::keyid_bytes_from_fingerprint(&dual.primary_fingerprint).unwrap(),
    )
}

/// A payload tree: `files` written relative to `root`.
fn write_tree(root: &Path, files: &[(String, Vec<u8>)]) {
    for (rel, bytes) in files {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
    }
}

/// Build a press-output image of `tree` at `image` (the limnifs default
/// writer, the same call `tebako press` makes).
fn press_image(tree: &Path, image: &Path) {
    build_image(
        image,
        tree,
        PressImageFormat::Limnifs,
        &tpkg::exclude::ExcludeSet::default(),
    )
    .expect("press the fixture tree to a limnifs image");
}

/// Two trees that differ by ONE edited file and ONE added file, and their
/// pressed images.
struct Fixture {
    dir: PathBuf,
    home: PathBuf,
    keyid: String,
    old_image: PathBuf,
    new_image: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let dir = scratch(tag);
        let home = dir.join("home");
        fs::create_dir_all(&home).unwrap();
        let keyid = mint_dual_key(&home);
        // 48 files of 128 KiB (≈ 6 MiB of incompressible content) plus the
        // entry script: a payload-shaped tree.
        let mut old_files: Vec<(String, Vec<u8>)> = Vec::new();
        for i in 0..48 {
            old_files.push((
                format!("lib/mod_{i:02}.dat"),
                stream(128 * 1024, 0x1000 + i as u64),
            ));
        }
        old_files.push(("bin/app.rb".to_string(), b"puts 'hello'\n".to_vec()));
        let old_tree = dir.join("tree-old");
        write_tree(&old_tree, &old_files);
        // The update: one file's middle 2 KiB rewritten, one small file
        // added. Every other byte is untouched.
        let mut new_files = old_files.clone();
        {
            let edited = &mut new_files[7].1;
            let at = edited.len() / 2;
            edited[at..at + 2048].copy_from_slice(&stream(2048, 0xfeed_beef));
        }
        new_files.push(("lib/added.rb".to_string(), stream(1024, 0xabc).to_vec()));
        let new_tree = dir.join("tree-new");
        write_tree(&new_tree, &new_files);

        let old_image = dir.join("app-2.0.tfs");
        let new_image = dir.join("app-2.1.tfs");
        press_image(&old_tree, &old_image);
        press_image(&new_tree, &new_image);
        Fixture {
            dir,
            home,
            keyid,
            old_image,
            new_image,
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn keys(keyid: &str) -> SigningKeys {
    SigningKeys {
        keyid: Some(keyid.to_string()),
        ..Default::default()
    }
}

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn cli(home: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(tebako_bin());
    cmd.env("TEBAKO_HOME", home)
        .env("TEBAKO_OFFLINE", "1")
        .env_remove("SOURCE_DATE_EPOCH")
        .env_remove("TEBAKO_REQUIRE_SIGNED");
    for arg in args {
        cmd.arg(arg);
    }
    cmd.output().unwrap()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The vertical slice: a signed delta between two pressed images (2.0 →
/// 2.1) reconstructs the new image byte-identically from the old one, and
/// the bytes an update transfers are a small fraction of the new image.
#[test]
fn a_small_update_reconstructs_byte_identically_and_transfers_a_fraction() {
    let fx = Fixture::new("vertical");
    let delta_dir = fx.dir.join("app-2.1.delta");
    let outcome = image_delta::create(
        &ImageDeltaRequest {
            old: &fx.old_image,
            new: &fx.new_image,
            output: &delta_dir,
            keys: &keys(&fx.keyid),
        },
        &fx.home,
    )
    .expect("create the image delta");

    // The delta pins both artifacts by digest and size.
    let old_bytes = fs::read(&fx.old_image).unwrap();
    let new_bytes = fs::read(&fx.new_image).unwrap();
    assert_eq!(outcome.base_sha256, tebako_resolve::sha256_hex(&old_bytes));
    assert_eq!(
        outcome.target_sha256,
        tebako_resolve::sha256_hex(&new_bytes)
    );
    assert_eq!(outcome.base_size, old_bytes.len() as u64);
    assert_eq!(outcome.target_size, new_bytes.len() as u64);
    // Most of the new image is reused: the chunks the two images share are
    // named by their base offset and never copied into the delta.
    assert!(
        outcome.reused_chunks > 0 && outcome.reused_bytes > outcome.added_bytes,
        "expected the update to share most chunks: {outcome:?}"
    );

    // Verify offline against the trusted keyring.
    let report = image_delta::verify(&delta_dir, &fx.home).expect("verify the delta");
    assert_eq!(report.base_sha256, outcome.base_sha256);
    assert_eq!(report.target_sha256, outcome.target_sha256);
    assert_eq!(report.keyid, fx.keyid);
    assert!(!report.pqc_keyid.is_empty(), "both arms signed");

    // Apply: the reconstructed file is byte-identical with the new image.
    let restored = fx.dir.join("restored-2.1.tfs");
    let applied = image_delta::apply(&fx.old_image, &delta_dir, &restored, &fx.home)
        .expect("apply the delta");
    assert_eq!(fs::read(&restored).unwrap(), new_bytes, "byte-identical");
    assert_eq!(applied.sha256, outcome.target_sha256);
    assert_eq!(applied.added_chunks, outcome.added_chunks);

    // The measured transfer share: the delta directory's own bytes (chunk
    // blobs + manifest + both signature arms) over the new image's bytes.
    let ratio = outcome.transfer_ratio();
    println!(
        "image delta: old {} B, new {} B, delta {} B = {:.2} % (added {} chunks / {} B; reused {} chunks / {} B)",
        outcome.base_size,
        outcome.target_size,
        outcome.delta_bytes,
        ratio * 100.0,
        outcome.added_chunks,
        outcome.added_bytes,
        outcome.reused_chunks,
        outcome.reused_bytes
    );
    assert!(
        ratio <= 0.20,
        "a small update must transfer ≤ 20 % of the new image, measured {:.2} % ({} of {} bytes)",
        ratio * 100.0,
        outcome.delta_bytes,
        outcome.target_size
    );

    // Re-applying over an existing artifact replaces it atomically: the
    // same delta applied to the same base yields the same bytes again.
    let applied_again = image_delta::apply(&fx.old_image, &delta_dir, &restored, &fx.home)
        .expect("re-apply over an existing output");
    assert_eq!(applied_again.size, new_bytes.len() as u64);
    assert_eq!(fs::read(&restored).unwrap(), new_bytes);
}

/// The named refusals: a delta applied to the wrong base, a tampered chunk
/// or manifest, and a dropped signature arm are each refused by name, and
/// no output is created.
#[test]
fn a_wrong_base_a_tampered_delta_and_a_missing_arm_are_refused_by_name() {
    let fx = Fixture::new("refusals");
    let delta_dir = fx.dir.join("app-2.1.delta");
    image_delta::create(
        &ImageDeltaRequest {
            old: &fx.old_image,
            new: &fx.new_image,
            output: &delta_dir,
            keys: &keys(&fx.keyid),
        },
        &fx.home,
    )
    .expect("create the image delta");
    let untouched = fx.dir.join("out.tfs");

    // Wrong base: the delta was built for app-2.0.tfs; app-2.1.tfs is a
    // different image, so the base digest refuses it by name (70).
    let err = image_delta::apply(&fx.new_image, &delta_dir, &untouched, &fx.home).unwrap_err();
    assert_eq!(err.code, 70, "{err:?}");
    assert!(err.message.contains("base digest mismatch"), "{err:?}");
    assert!(
        err.message.contains(&tebako_resolve::sha256_hex(
            &fs::read(&fx.new_image).unwrap()
        )),
        "the refusal names the installed digest: {err:?}"
    );
    assert!(!untouched.exists(), "a refused apply writes nothing");

    // Tampered chunk blob: the content address no longer matches (70).
    let delta_yaml = fs::read_to_string(delta_dir.join("IMAGE-DELTA.yaml")).unwrap();
    let first_blob = {
        let doc: serde_norway::Value = serde_norway::from_str(&delta_yaml).unwrap();
        doc.get("chunks")
            .and_then(|c| c.as_sequence())
            .unwrap()
            .iter()
            .find(|row| row.get("op").and_then(|o| o.as_str()) == Some("add"))
            .and_then(|row| row.get("blob").and_then(|b| b.as_str()).map(str::to_string))
            .expect("the delta carries at least one added chunk")
    };
    let blob_path = delta_dir.join(&first_blob);
    let original = fs::read(&blob_path).unwrap();
    let mut tampered = original.clone();
    tampered[0] ^= 0xff;
    fs::write(&blob_path, &tampered).unwrap();
    let err = image_delta::apply(&fx.old_image, &delta_dir, &untouched, &fx.home).unwrap_err();
    assert_eq!(err.code, 70, "{err:?}");
    assert!(
        err.message.contains("tampered or incomplete"),
        "the refusal names the tamper: {err:?}"
    );
    assert!(!untouched.exists());
    fs::write(&blob_path, &original).unwrap();

    // Tampered manifest bytes: the classical arm no longer verifies (71).
    let manifest_path = delta_dir.join("IMAGE-DELTA.yaml");
    let manifest = fs::read_to_string(&manifest_path).unwrap();
    fs::write(&manifest_path, manifest.replace("op: reuse", "op: add")).unwrap();
    let err = image_delta::apply(&fx.old_image, &delta_dir, &untouched, &fx.home).unwrap_err();
    assert_eq!(err.code, 71, "{err:?}");
    assert!(err.message.contains("invalid"), "{err:?}");
    assert!(!untouched.exists());
    fs::write(&manifest_path, &manifest).unwrap();

    // A dropped PQC arm: the signed-with-both-arms claim fails closed (71).
    let pqc_arm = delta_dir.join("signatures/IMAGE-DELTA.yaml.pqc.asc");
    let pqc_original = fs::read(&pqc_arm).unwrap();
    fs::remove_file(&pqc_arm).unwrap();
    let err = image_delta::verify(&delta_dir, &fx.home).unwrap_err();
    assert_eq!(err.code, 71, "{err:?}");
    assert!(
        err.message.contains("pqc") || err.message.contains("PQC"),
        "{err:?}"
    );
    assert!(!untouched.exists());
    fs::write(&pqc_arm, &pqc_original).unwrap();

    // The restored delta applies again after every tamper was undone.
    image_delta::apply(&fx.old_image, &delta_dir, &untouched, &fx.home).expect("apply restored");
    assert_eq!(
        fs::read(&untouched).unwrap(),
        fs::read(&fx.new_image).unwrap()
    );
}

/// A delta created with one signing key is refused by a store that trusts
/// a different key (71, naming the untrusted keyid) — the signature is
/// verified, not merely parsed.
#[test]
fn a_delta_from_an_untrusted_signer_is_refused_by_name() {
    let fx = Fixture::new("signer");
    let delta_dir = fx.dir.join("app-2.1.delta");
    image_delta::create(
        &ImageDeltaRequest {
            old: &fx.old_image,
            new: &fx.new_image,
            output: &delta_dir,
            keys: &keys(&fx.keyid),
        },
        &fx.home,
    )
    .expect("create the image delta");
    // A second store whose trusted keyring holds a different key.
    let other_home = fx.dir.join("other-home");
    fs::create_dir_all(&other_home).unwrap();
    let other_keyid = mint_dual_key(&other_home);
    assert_ne!(other_keyid, fx.keyid);
    let out = fx.dir.join("out.tfs");
    let err = image_delta::apply(&fx.old_image, &delta_dir, &out, &other_home).unwrap_err();
    assert_eq!(err.code, 71, "{err:?}");
    assert!(
        err.message.contains("untrusted") || err.message.contains("invalid"),
        "the refusal names the signer problem: {err:?}"
    );
    assert!(!out.exists());
}

/// A classical-only key cannot serve the PQC arm: the delta refuses to
/// emit (71) and leaves no output directory behind.
#[test]
fn a_classical_only_key_cannot_emit_a_delta() {
    let fx = Fixture::new("arms");
    let home = fx.dir.join("classical-home");
    fs::create_dir_all(&home).unwrap();
    tebako_signer::press_local_key(&home).unwrap();
    let delta_dir = fx.dir.join("app-2.1.delta");
    let err = image_delta::create(
        &ImageDeltaRequest {
            old: &fx.old_image,
            new: &fx.new_image,
            output: &delta_dir,
            keys: &SigningKeys {
                key_file: Some(home.join("keys/press-local.key")),
                ..Default::default()
            },
        },
        &home,
    )
    .unwrap_err();
    assert_eq!(err.code, 71, "{err:?}");
    assert!(err.message.contains("both arms"), "{err:?}");
    assert!(!delta_dir.exists(), "a refused delta leaves nothing behind");
    // No key at all is the usage refusal (65).
    let err = image_delta::create(
        &ImageDeltaRequest {
            old: &fx.old_image,
            new: &fx.new_image,
            output: &delta_dir,
            keys: &SigningKeys::default(),
        },
        &home,
    )
    .unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("must be signed"), "{err:?}");
}

/// The CLI verbs: `tebako delta create` → `verify` → `apply`, offline,
/// with the JSON documents and the byte-identical result.
#[test]
fn the_delta_cli_verbs_create_verify_and_apply() {
    let fx = Fixture::new("cli");
    let delta_dir = fx.dir.join("cli.delta");
    let create = cli(
        &fx.home,
        &[
            "delta",
            "create",
            &fx.old_image.display().to_string(),
            &fx.new_image.display().to_string(),
            "--output",
            &delta_dir.display().to_string(),
            "--key",
            &fx.keyid,
            "--json",
        ],
    );
    assert!(
        create.status.success(),
        "delta create failed: {}",
        text(&create)
    );
    let doc = tebako_json::parse(stdout(&create).trim()).unwrap_or_else(|e| {
        panic!(
            "delta create --json is one JSON value ({e}): {}",
            stdout(&create)
        )
    });
    assert_eq!(
        doc.find("schema_version").and_then(|v| v.as_u64()),
        Some(1),
        "{}",
        stdout(&create)
    );
    assert!(doc.find("delta_bytes").is_some(), "{}", stdout(&create));
    assert!(delta_dir.join("IMAGE-DELTA.yaml").is_file());
    assert!(delta_dir.join("signatures/IMAGE-DELTA.yaml.asc").is_file());
    assert!(delta_dir
        .join("signatures/IMAGE-DELTA.yaml.pqc.asc")
        .is_file());

    let verify = cli(
        &fx.home,
        &["delta", "verify", &delta_dir.display().to_string()],
    );
    assert!(
        verify.status.success(),
        "delta verify failed: {}",
        text(&verify)
    );
    assert!(text(&verify).contains("verified"), "{}", text(&verify));

    // An existing output path is a named usage refusal (the delta never
    // overwrites).
    let again = cli(
        &fx.home,
        &[
            "delta",
            "create",
            &fx.old_image.display().to_string(),
            &fx.new_image.display().to_string(),
            "--output",
            &delta_dir.display().to_string(),
            "--key",
            &fx.keyid,
        ],
    );
    assert_eq!(again.status.code(), Some(65), "{}", text(&again));
    assert!(text(&again).contains("already exists"), "{}", text(&again));

    let restored = fx.dir.join("cli-out.tfs");
    let apply = cli(
        &fx.home,
        &[
            "delta",
            "apply",
            &fx.old_image.display().to_string(),
            &delta_dir.display().to_string(),
            "--output",
            &restored.display().to_string(),
            "--json",
        ],
    );
    assert!(
        apply.status.success(),
        "delta apply failed: {}",
        text(&apply)
    );
    assert_eq!(
        fs::read(&restored).unwrap(),
        fs::read(&fx.new_image).unwrap(),
        "the CLI apply is byte-identical"
    );

    // The wrong base through the CLI: exit 70 and nothing written.
    let refused = fx.dir.join("refused.tfs");
    let wrong = cli(
        &fx.home,
        &[
            "delta",
            "apply",
            &fx.new_image.display().to_string(),
            &delta_dir.display().to_string(),
            "--output",
            &refused.display().to_string(),
        ],
    );
    assert_eq!(wrong.status.code(), Some(70), "{}", text(&wrong));
    assert!(
        text(&wrong).contains("base digest mismatch"),
        "{}",
        text(&wrong)
    );
    assert!(!refused.exists());
}

/// `tebako press --incremental-from` refuses, BEFORE any press work, the
/// invocations whose delta could not be signed or placed — the CLI's
/// option-grammar refusals (exit 1), never a silent full press.
#[test]
fn press_refuses_an_incremental_lane_it_cannot_sign() {
    let dir = scratch("press-usage");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let old = dir.join("app-2.0.tfs");
    fs::write(&old, b"not really an image").unwrap();
    let old_arg = old.display().to_string();
    let delta_arg = dir.join("delta").display().to_string();

    // --incremental-from without a signing key: the delta must carry both
    // arms, so the press refuses by name before pressing anything.
    let out = cli(
        &home,
        &[
            "press",
            "-r",
            ".",
            "-e",
            "app.rb",
            "--incremental-from",
            &old_arg,
        ],
    );
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(
        text(&out).contains("both arms") || text(&out).contains("--key"),
        "{}",
        text(&out)
    );
    assert!(
        !text(&out).contains("Created tebako package"),
        "the press never ran: {}",
        text(&out)
    );

    // --delta-out without --incremental-from names no base to diff.
    let out = cli(
        &home,
        &[
            "press",
            "-r",
            ".",
            "-e",
            "app.rb",
            "--delta-out",
            &delta_arg,
        ],
    );
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(text(&out).contains("--incremental-from"), "{}", text(&out));

    // Delta signing keys without --incremental-from sign nothing.
    let out = cli(
        &home,
        &["press", "-r", ".", "-e", "app.rb", "--key", "deadbeef"],
    );
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(text(&out).contains("--incremental-from"), "{}", text(&out));

    let _ = fs::remove_dir_all(&dir);
}
