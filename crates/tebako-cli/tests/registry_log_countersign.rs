//! `tebako registry log countersign` end to end through the real binary
//! (spec 41 §4–§5, tebako#1294): the witness loads its key from a file or
//! the key store, verifies the primary chain against its trust store,
//! enforces the witness memory (direct successor only), countersigns, and
//! the verification read-back names the checkpoint `witnessed`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tebako_cli::registry_log::{hex, tree_root, Head};

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tebako-cli-registry-log-countersign-{tag}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn head(seq: u64, rows: &[&str], prev: &str, signer: &tebako_signer::PressKey) -> Head {
    let mut h = Head {
        seq,
        ts: 1_761_000_000 + seq,
        root: hex(&tree_root(rows)),
        rows: rows.len(),
        prev: prev.to_string(),
        key: "-".to_string(),
        sig: "-".to_string(),
        wkey: "-".to_string(),
        wsig: "-".to_string(),
        line: (seq + 1) as usize,
    };
    h.sign(signer).expect("sign the head");
    h
}

fn render_log(heads: &[Head]) -> String {
    let mut text = String::new();
    for h in heads {
        text.push_str(&h.render());
        text.push('\n');
    }
    text
}

fn run(home: &Path, work: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(tebako_bin())
        .args(args)
        .env("TEBAKO_HOME", home)
        .current_dir(work)
        .output()
        .expect("spawn the tebako binary");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn countersign_loads_keys_enforces_memory_and_verifies_end_to_end() {
    let root = scratch("e2e");
    let home = root.join("witness-home");
    let head_org = root.join("tamatebako");
    let witness_org = root.join("tebako-packages");
    let work = root.join("work");
    for dir in [&home, &head_org, &witness_org, &work] {
        fs::create_dir_all(dir).unwrap();
    }
    // Pre-stamp the store layout so the binary's first-run note stays out
    // of the transcript under test.
    fs::write(home.join("layout-version"), "1\n").unwrap();

    let head_key = tebako_signer::press_local_key(&head_org).expect("head key");
    let witness_key = tebako_signer::press_local_key(&witness_org).expect("witness key");
    // The witness machine pins the head key (to verify the primary) and
    // its own witness public half (to verify its existing seal).
    tebako_signer::register_trusted(&home, &head_key.public_key).expect("pin head key");
    tebako_signer::register_trusted(&home, &witness_key.public_key).expect("pin witness key");
    let witness_secret_file = witness_org.join("keys/press-local.key");
    assert!(witness_secret_file.exists());

    let h0 = head(0, &["app hello@1.0.0 universal - active -"], "-", &head_key);
    let log = work.join("tpkg-registry.log");
    fs::write(&log, render_log(std::slice::from_ref(&h0))).unwrap();

    // 1. TOFU bootstrap through the real CLI: --witness-key-file, JSON
    //    document on stdout alone (banner to stderr).
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "countersign",
            "tpkg-registry.log",
            "--witness-key-file",
            witness_secret_file.to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    assert!(
        out.starts_with('{'),
        "the JSON document is stdout alone: {out}"
    );
    assert!(out.contains("\"countersigned\": [\n    0\n  ]"), "{out}");
    assert!(out.contains("\"registry_id\": \"tpkg-registry\""), "{out}");
    assert!(
        out.contains(&format!("\"witness_key\": \"{}\"", witness_key.keyid_hex())),
        "{out}"
    );
    assert!(err.contains("version"), "the banner moved to stderr: {err}");

    let text = fs::read_to_string(&log).unwrap();
    assert!(
        text.contains(&format!("wkey={}", witness_key.keyid_hex())),
        "{text}"
    );
    assert!(text.contains("wsig="), "{text}");
    let memory = home.join("witness/tpkg-registry.yaml");
    let mem_text = fs::read_to_string(&memory).expect("witness memory written");
    assert!(mem_text.contains("last_seq: 0"), "{mem_text}");
    assert!(mem_text.contains(&h0.root), "{mem_text}");

    // 2. The verification read-back names the checkpoint `witnessed`.
    let (code, out, err) = run(
        &home,
        &work,
        &["registry", "log", "verify", "tpkg-registry.log"],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    assert!(
        out.contains("signature valid, witness witnessed"),
        "stdout:\n{out}"
    );

    // 3. Head 1 is the direct successor: --witness-key reads the witness
    //    machine's key store.
    let keys_dir = home.join("keys");
    fs::create_dir_all(&keys_dir).unwrap();
    fs::copy(
        &witness_secret_file,
        keys_dir.join(format!("{}.key", witness_key.keyid_hex())),
    )
    .unwrap();
    let rows1 = [
        "app hello@1.0.0 universal - active -",
        "app hello@2.0.0 universal - active -",
    ];
    let h1 = head(1, &rows1, &h0.root, &head_key);
    let countersigned_h0 = text.lines().next().unwrap().to_string();
    fs::write(&log, format!("{countersigned_h0}\n{}\n", h1.render())).unwrap();
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "countersign",
            "tpkg-registry.log",
            "--witness-key",
            &witness_key.keyid_hex(),
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("countersigned head 1"), "stdout:\n{out}");
    let mem_text = fs::read_to_string(&memory).unwrap();
    assert!(mem_text.contains("last_seq: 1"), "{mem_text}");
    assert!(mem_text.contains(&h1.root), "{mem_text}");

    // 4. Idempotent re-run: success, no rewrite.
    let before = fs::read(&log).unwrap();
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "countersign",
            "tpkg-registry.log",
            "--witness-key",
            &witness_key.keyid_hex(),
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("already countersigned"), "stdout:\n{out}");
    assert_eq!(fs::read(&log).unwrap(), before);

    // 5. A conflicting history at the remembered seq is a split view:
    //    refused with exit 80 and the log left untouched.
    let conflicting = head(
        1,
        &[
            "app hello@1.0.0 universal - active -",
            "app hello@9.0.0 universal - active -",
        ],
        &h0.root,
        &head_key,
    );
    assert_ne!(conflicting.root, h1.root);
    fs::write(
        &log,
        format!("{countersigned_h0}\n{}\n", conflicting.render()),
    )
    .unwrap();
    let refused = fs::read(&log).unwrap();
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "countersign",
            "tpkg-registry.log",
            "--witness-key",
            &witness_key.keyid_hex(),
        ],
    );
    assert_eq!(code, 80, "stdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("SPLIT VIEW"), "stdout:\n{out}");
    assert_eq!(fs::read(&log).unwrap(), refused);

    let _ = fs::remove_dir_all(&root);
}
