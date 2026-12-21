//! `tebako registry log note | verify-note | cosign-note | consistency-proof
//! | trust-note` end to end through the real binary (spec 41 §9, tebako#1295):
//! the head-record tree, the C2SP tlog-checkpoint signed note, timestamped
//! Ed25519 cosignatures, and the per-origin witness memory.

use base64::Engine as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tebako_cli::registry_log::{hex, tree_root, Head};

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tebako-cli-registry-log-note-{tag}-{}",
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

fn vkey_of(out: &str) -> String {
    out.lines()
        .find_map(|l| l.strip_prefix("vkey: "))
        .unwrap_or_else(|| panic!("no vkey line in:\n{out}"))
        .to_string()
}

fn note_root_line(note: &str) -> String {
    note.lines().nth(2).expect("note root line").to_string()
}

#[test]
fn checkpoint_note_cosignation_memory_and_consistency_end_to_end() {
    let root = scratch("e2e");
    let home = root.join("home");
    let head_org = root.join("tamatebako");
    let work = root.join("work");
    for dir in [&home, &head_org, &work] {
        fs::create_dir_all(dir).unwrap();
    }
    // Pre-stamp the store layout so the first-run migration note stays out
    // of the transcript under test.
    fs::write(home.join("layout-version"), "1\n").unwrap();

    let head_key = tebako_signer::press_local_key(&head_org).expect("head key");
    let h0 = head(0, &["app hello@1.0.0 universal - active -"], "-", &head_key);
    let h1 = head(
        1,
        &[
            "app hello@1.0.0 universal - active -",
            "app hello@2.0.0 universal - active -",
        ],
        &h0.root,
        &head_key,
    );
    let log = work.join("tpkg-registry.log");
    fs::write(&log, render_log(&[h0.clone(), h1.clone()])).unwrap();

    // 1. Generate the log note key and the cosigner key (distinct roles).
    let log_key = work.join("log.key");
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "keygen",
            "--name",
            "example.com/registry-log",
            "--role",
            "log",
            "--out",
            log_key.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    let log_vkey = vkey_of(&out);
    let cos_key = work.join("cos.key");
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "keygen",
            "--name",
            "example.com/witness",
            "--role",
            "cosigner",
            "--out",
            cos_key.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    let cos_vkey = vkey_of(&out);
    assert!(log_vkey.starts_with("example.com/registry-log+"));
    assert!(cos_vkey.starts_with("example.com/witness+"));

    // 2. Publish a signed checkpoint note for the 2-head log. Without --out
    //    stdout is the artifact alone (the banner moves to stderr).
    let note_file = work.join("reg.note");
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "note",
            "tpkg-registry.log",
            "--key-file",
            log_key.to_str().unwrap(),
            "--out",
            note_file.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    assert!(
        out.contains("checkpoint note for example.com/registry-log: size 2"),
        "{out}"
    );
    let note_text = fs::read_to_string(&note_file).unwrap();
    assert!(
        note_text.starts_with("example.com/registry-log\n2\n"),
        "{note_text}"
    );
    assert!(
        note_text.contains("\u{2014} example.com/registry-log "),
        "{note_text}"
    );

    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "note",
            "tpkg-registry.log",
            "--key-file",
            log_key.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "stderr:\n{err}");
    assert_eq!(out, note_text, "stdout is the note artifact alone");
    assert!(
        !out.contains("version"),
        "the banner must not pollute the note"
    );
    assert!(err.contains("version"), "the banner moved to stderr: {err}");

    // 3. Verify the note against the log with the log vkey supplied out of
    //    band.
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "verify-note",
            "reg.note",
            "--log",
            "tpkg-registry.log",
            "--key",
            &log_vkey,
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    assert!(
        out.contains("checkpoint example.com/registry-log: size 2"),
        "{out}"
    );
    assert!(out.contains("log signature: valid"), "{out}");
    assert!(out.contains("cosignatures: 0 (none)"), "{out}");

    // 4. The cosigner (TOFU) countersigns the note; the witness memory is
    //    written under $TEBAKO_HOME/note-witness/.
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "cosign-note",
            "reg.note",
            "--key-file",
            cos_key.to_str().unwrap(),
            "--tlog-key",
            &log_vkey,
            "--out",
            note_file.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("cosigned by example.com/witness"), "{out}");
    let memory_dir = home.join("note-witness");
    let memories: Vec<_> = fs::read_dir(&memory_dir)
        .expect("note-witness dir")
        .filter_map(|e| e.ok())
        .collect();
    assert_eq!(memories.len(), 1, "one per-origin memory file");
    let mem_text = fs::read_to_string(memories[0].path()).unwrap();
    assert!(mem_text.contains("last_size: 2"), "{mem_text}");

    // Idempotent re-run: already cosigned, note unchanged.
    let before = fs::read(&note_file).unwrap();
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "cosign-note",
            "reg.note",
            "--key-file",
            cos_key.to_str().unwrap(),
            "--tlog-key",
            &log_vkey,
            "--out",
            note_file.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    assert!(
        out.contains("already cosigned by example.com/witness"),
        "{out}"
    );
    assert_eq!(fs::read(&note_file).unwrap(), before);

    // 5. The verification read-back counts the cosignature; a higher quorum
    //    requirement fails in the trust class.
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "verify-note",
            "reg.note",
            "--log",
            "tpkg-registry.log",
            "--key",
            &log_vkey,
            "--key",
            &cos_vkey,
            "--require-cosignatures",
            "1",
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    assert!(
        out.contains("cosignatures: 1 (example.com/witness"),
        "stdout:\n{out}"
    );
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "verify-note",
            "reg.note",
            "--log",
            "tpkg-registry.log",
            "--key",
            &log_vkey,
            "--key",
            &cos_vkey,
            "--require-cosignatures",
            "2",
        ],
    );
    assert_eq!(code, 72, "stdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("2 required"), "stdout:\n{out}");

    // 6. Pin both vkeys in the trust store: verification needs no --key.
    for vkey in [&log_vkey, &cos_vkey] {
        let (code, out, err) = run(&home, &work, &["registry", "log", "trust-note", vkey]);
        assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
        assert!(out.contains("pinned note key"), "{out}");
    }
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "verify-note",
            "reg.note",
            "--log",
            "tpkg-registry.log",
            "--require-cosignatures",
            "1",
            "--json",
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("\"cosignatures\": 1"), "{out}");
    assert!(out.contains("\"log_matches\": true"), "{out}");

    // 7. Advance the log by one head. The consistency proof from 2 to 3 is
    //    required by the witness memory before the new checkpoint cosigns.
    let h2 = head(
        2,
        &[
            "app hello@1.0.0 universal - active -",
            "app hello@2.0.0 universal - active -",
            "app hello@3.0.0 universal - active -",
        ],
        &h1.root,
        &head_key,
    );
    fs::write(&log, render_log(&[h0.clone(), h1.clone(), h2.clone()])).unwrap();
    let proof_file = work.join("proof.txt");
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "consistency-proof",
            "tpkg-registry.log",
            "--from",
            "2",
            "--to",
            "3",
            "--out",
            proof_file.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    assert!(
        out.contains("consistency proof from size 2 to size 3: 1 hash(es)"),
        "{out}"
    );
    let proof_text = fs::read_to_string(&proof_file).unwrap();
    assert_eq!(proof_text.lines().count(), 1);

    // Without --out the proof lines are the artifact alone.
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "consistency-proof",
            "tpkg-registry.log",
            "--from",
            "2",
            "--to",
            "3",
        ],
    );
    assert_eq!(code, 0, "stderr:\n{err}");
    assert_eq!(out, proof_text);
    assert!(!out.contains("version"), "proof stdout is artifact alone");
    assert!(err.contains("version"), "banner on stderr: {err}");

    // Verify the proof against the two notes' roots (and reject a bad one).
    let old_root = note_root_line(&before_utf8(&before));
    let note3_file = work.join("reg3.note");
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "note",
            "tpkg-registry.log",
            "--key-file",
            log_key.to_str().unwrap(),
            "--out",
            note3_file.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    let new_root = note_root_line(&fs::read_to_string(&note3_file).unwrap());
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "consistency-proof",
            "tpkg-registry.log",
            "--from",
            "2",
            "--to",
            "3",
            "--old-root",
            &old_root,
            "--new-root",
            &new_root,
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    let wrong_root = base64::engine::general_purpose::STANDARD.encode([0u8; 32]);
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "consistency-proof",
            "tpkg-registry.log",
            "--from",
            "2",
            "--to",
            "3",
            "--old-root",
            &old_root,
            "--new-root",
            &wrong_root,
        ],
    );
    assert_eq!(code, 80, "stdout:\n{out}\nstderr:\n{err}");

    // Cosigning the size-3 note without a proof is refused (usage, 64).
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "cosign-note",
            "reg3.note",
            "--key-file",
            cos_key.to_str().unwrap(),
            "--tlog-key",
            &log_vkey,
            "--out",
            note3_file.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 64, "stdout:\n{out}\nstderr:\n{err}");
    assert!(
        out.contains("consistency proof is required"),
        "stdout:\n{out}"
    );
    // With the proof it cosigns and the memory advances.
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "cosign-note",
            "reg3.note",
            "--key-file",
            cos_key.to_str().unwrap(),
            "--tlog-key",
            &log_vkey,
            "--proof",
            proof_file.to_str().unwrap(),
            "--out",
            note3_file.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("cosigned by example.com/witness"), "{out}");
    let mem_text = fs::read_to_string(memories[0].path()).unwrap();
    assert!(mem_text.contains("last_size: 3"), "{mem_text}");
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "verify-note",
            "reg3.note",
            "--log",
            "tpkg-registry.log",
            "--require-cosignatures",
            "1",
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    assert!(
        out.contains("cosignatures: 1 (example.com/witness"),
        "{out}"
    );

    // 8. The old size-2 note no longer matches the advanced 3-head log.
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "verify-note",
            "reg.note",
            "--log",
            "tpkg-registry.log",
        ],
    );
    assert_eq!(code, 80, "stdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("does not match the log"), "stdout:\n{out}");

    // 9. A cosigner key cannot sign a log checkpoint note.
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "note",
            "tpkg-registry.log",
            "--key-file",
            cos_key.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 64, "stdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("log-role key"), "stdout:\n{out}");

    let _ = fs::remove_dir_all(&root);
}

fn before_utf8(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}
