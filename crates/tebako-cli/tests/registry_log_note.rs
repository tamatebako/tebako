//! `tebako registry log note | verify-note | cosign-note | consistency-proof
//! | trust-note` end to end through the real binary (spec 41 §8, tebako#1295):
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
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(memories[0].path())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode, 0o600,
            "the note witness memory is private (mode 0600)"
        );
    }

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

fn flip_b64_blob(b64: &str, index: usize) -> String {
    let mut chars: Vec<char> = b64.chars().collect();
    chars[index] = if chars[index] == 'A' { 'B' } else { 'A' };
    chars.into_iter().collect()
}

fn flip_b64_char(line: &str, index: usize) -> String {
    let (prefix, b64) = line
        .rsplit_once(' ')
        .expect("a signature line has a b64 blob");
    format!("{prefix} {}", flip_b64_blob(b64, index))
}

#[test]
fn forged_notes_missing_cosignatures_and_bad_proofs_fail_with_named_classes() {
    let root = scratch("negative");
    let home = root.join("home");
    let head_org = root.join("tamatebako");
    let work = root.join("work");
    for dir in [&home, &head_org, &work] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(home.join("layout-version"), "1\n").unwrap();

    let head_key = tebako_signer::press_local_key(&head_org).expect("head key");
    let h0 = head(0, &["app hello@1.0.0 universal - active -"], "-", &head_key);
    let log = work.join("tpkg-registry.log");
    fs::write(&log, render_log(std::slice::from_ref(&h0))).unwrap();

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
    let wrong_key = work.join("wrong.key");
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "keygen",
            "--name",
            "example.com/other-log",
            "--role",
            "log",
            "--out",
            wrong_key.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    let wrong_vkey = vkey_of(&out);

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
    let note_text = fs::read_to_string(&note_file).unwrap();

    // 1. A note whose text was edited after signing fails in the signature
    //    class, named as the log signature.
    let forged_note = work.join("forged.note");
    let mut lines: Vec<String> = note_text.lines().map(String::from).collect();
    assert_eq!(lines[1], "1");
    lines[1] = "2".to_string();
    fs::write(&forged_note, format!("{}\n", lines.join("\n"))).unwrap();
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "verify-note",
            "forged.note",
            "--log",
            "tpkg-registry.log",
            "--key",
            &log_vkey,
        ],
    );
    assert_eq!(code, 71, "stdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("does not validate"), "stdout:\n{out}");
    assert!(out.contains("note signature"), "stdout:\n{out}");

    // 2. No trusted log key for the origin: trust class (72).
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
            &cos_vkey,
        ],
    );
    assert_eq!(code, 72, "stdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("no trusted log key"), "stdout:\n{out}");

    // 3. Missing witness signature when one is required: trust class (72).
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
            "--require-cosignatures",
            "1",
        ],
    );
    assert_eq!(code, 72, "stdout:\n{out}\nstderr:\n{err}");
    assert!(
        out.contains("0 trusted cosignature(s); 1 required"),
        "stdout:\n{out}"
    );

    // 4. The cosigner refuses a note whose log signature does not verify
    //    against the supplied --tlog-key.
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
            &wrong_vkey,
        ],
    );
    assert_eq!(code, 72, "stdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("no trusted log key"), "stdout:\n{out}");

    // 5. A valid TOFU cosignature verifies end to end.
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
    let cosigned = fs::read_to_string(&note_file).unwrap();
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

    // 6. A forged cosignature (one base64 character flipped) is the
    //    signature class, named as the cosignature, never a silent 0.
    let mut bad_cosig_lines: Vec<String> = cosigned.lines().map(String::from).collect();
    let idx = bad_cosig_lines
        .iter()
        .position(|l| l.starts_with("\u{2014} example.com/witness "))
        .expect("the cosignature line");
    // Index 20 is inside the signature value (past the 4-byte key id).
    bad_cosig_lines[idx] = flip_b64_char(&bad_cosig_lines[idx], 20);
    let bad_cosig_file = work.join("bad-cosig.note");
    fs::write(&bad_cosig_file, format!("{}\n", bad_cosig_lines.join("\n"))).unwrap();
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "verify-note",
            "bad-cosig.note",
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
    assert_eq!(code, 71, "stdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("cosignature"), "stdout:\n{out}");
    assert!(out.contains("does not validate"), "stdout:\n{out}");

    // 7. Advance the log by one head: a bad consistency proof is refused
    //    (80) and a good one advances the memory.
    let h1 = head(
        1,
        &[
            "app hello@1.0.0 universal - active -",
            "app hello@2.0.0 universal - active -",
        ],
        &h0.root,
        &head_key,
    );
    fs::write(&log, render_log(&[h0.clone(), h1.clone()])).unwrap();
    let note2_file = work.join("reg2.note");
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
            note2_file.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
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
            "1",
            "--to",
            "2",
            "--out",
            proof_file.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    let proof_text = fs::read_to_string(&proof_file).unwrap();
    let bad_proof_text = flip_b64_blob(proof_text.trim_end(), 5) + "\n";
    let bad_proof_file = work.join("bad-proof.txt");
    fs::write(&bad_proof_file, bad_proof_text).unwrap();
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "cosign-note",
            "reg2.note",
            "--key-file",
            cos_key.to_str().unwrap(),
            "--tlog-key",
            &log_vkey,
            "--proof",
            bad_proof_file.to_str().unwrap(),
            "--out",
            note2_file.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 80, "stdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("does not rebuild"), "stdout:\n{out}");
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "cosign-note",
            "reg2.note",
            "--key-file",
            cos_key.to_str().unwrap(),
            "--tlog-key",
            &log_vkey,
            "--proof",
            proof_file.to_str().unwrap(),
            "--out",
            note2_file.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");

    // 8. Re-presenting the older size-1 note is STALE and refused (80).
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
        ],
    );
    assert_eq!(code, 80, "stdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("STALE"), "stdout:\n{out}");

    // 9. A split view: a different 2-head history at the remembered size
    //    has the same size but a different root — SPLIT VIEW (80).
    let alt_h0 = head(0, &["app other@1.0.0 universal - active -"], "-", &head_key);
    let alt_h1 = head(
        1,
        &[
            "app other@1.0.0 universal - active -",
            "app other@2.0.0 universal - active -",
        ],
        &alt_h0.root,
        &head_key,
    );
    let alt_log = work.join("alt-registry.log");
    fs::write(&alt_log, render_log(&[alt_h0, alt_h1])).unwrap();
    let alt_note = work.join("alt.note");
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "note",
            "alt-registry.log",
            "--key-file",
            log_key.to_str().unwrap(),
            "--out",
            alt_note.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "cosign-note",
            "alt.note",
            "--key-file",
            cos_key.to_str().unwrap(),
            "--tlog-key",
            &log_vkey,
        ],
    );
    assert_eq!(code, 80, "stdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("SPLIT VIEW"), "stdout:\n{out}");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn two_invited_witnesses_cosign_the_same_checkpoint_and_quorum_two_verifies() {
    let root = scratch("plural");
    let home_a = root.join("witness-a-home");
    let home_b = root.join("witness-b-home");
    let head_org = root.join("tamatebako");
    let work = root.join("work");
    for dir in [&home_a, &home_b, &head_org, &work] {
        fs::create_dir_all(dir).unwrap();
    }
    for home in [&home_a, &home_b] {
        fs::write(home.join("layout-version"), "1\n").unwrap();
    }

    let head_key = tebako_signer::press_local_key(&head_org).expect("head key");
    let h0 = head(0, &["app hello@1.0.0 universal - active -"], "-", &head_key);
    let log = work.join("tpkg-registry.log");
    fs::write(&log, render_log(std::slice::from_ref(&h0))).unwrap();

    let log_key = work.join("log.key");
    let (code, out, err) = run(
        &home_a,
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

    let mut cosigners: Vec<(PathBuf, PathBuf, String)> = Vec::new();
    for (tag, home) in [("a", &home_a), ("b", &home_b)] {
        let name = format!("example.com/witness-{tag}");
        let key_file = work.join(format!("cos-{tag}.key"));
        let (code, out, err) = run(
            home,
            &work,
            &[
                "registry",
                "log",
                "keygen",
                "--name",
                &name,
                "--role",
                "cosigner",
                "--out",
                key_file.to_str().unwrap(),
            ],
        );
        assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
        cosigners.push((home.clone(), key_file, vkey_of(&out)));
    }

    let note_file = work.join("reg.note");
    let (code, out, err) = run(
        &home_a,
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

    // Each invited witness runs on its own machine (its own TEBAKO_HOME
    // and its own per-origin memory) and appends its own type-0x04 line.
    for (home, key_file, _) in &cosigners {
        let (code, out, err) = run(
            home,
            &work,
            &[
                "registry",
                "log",
                "cosign-note",
                "reg.note",
                "--key-file",
                key_file.to_str().unwrap(),
                "--tlog-key",
                &log_vkey,
                "--out",
                note_file.to_str().unwrap(),
            ],
        );
        assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    }

    let note_text = fs::read_to_string(&note_file).unwrap();
    let sig_lines = note_text
        .lines()
        .filter(|l| l.starts_with("\u{2014} "))
        .count();
    assert_eq!(
        sig_lines, 3,
        "one log signature + two cosignature lines:\n{note_text}"
    );
    for (home, _, _) in &cosigners {
        let dir = home.join("note-witness");
        assert_eq!(
            fs::read_dir(&dir).expect("witness memory dir").count(),
            1,
            "each witness keeps its own memory file"
        );
    }

    let (code, out, err) = run(
        &home_a,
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
            &cosigners[0].2,
            "--key",
            &cosigners[1].2,
            "--require-cosignatures",
            "2",
            "--json",
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("\"cosignatures\": 2"), "{out}");
    assert!(out.contains("\"log_matches\": true"), "{out}");

    // A quorum of three is short of two witnesses: trust class (72).
    let (code, out, err) = run(
        &home_a,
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
            &cosigners[0].2,
            "--key",
            &cosigners[1].2,
            "--require-cosignatures",
            "3",
        ],
    );
    assert_eq!(code, 72, "stdout:\n{out}\nstderr:\n{err}");
    assert!(
        out.contains("2 trusted cosignature(s); 3 required"),
        "stdout:\n{out}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn mldsa44_checkpoint_note_and_cosignations_end_to_end() {
    let root = scratch("mldsa44");
    let home = root.join("home");
    let head_org = root.join("tamatebako");
    let work = root.join("work");
    for dir in [&home, &head_org, &work] {
        fs::create_dir_all(dir).unwrap();
    }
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

    // 1. The log's Ed25519 note key (default algorithm) and an ML-DSA-44
    //    cosigner key.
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
    assert!(
        out.contains("example.com/registry-log log ed25519"),
        "{out}"
    );
    let log_key_text = fs::read_to_string(&log_key).unwrap();
    assert!(
        log_key_text.contains("algorithm: ed25519"),
        "new key files name their algorithm:\n{log_key_text}"
    );
    let log_vkey = vkey_of(&out);

    let cos_key = work.join("cos-mldsa44.key");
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
            "--algorithm",
            "ml-dsa-44",
            "--out",
            cos_key.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    assert!(
        out.contains("example.com/witness cosigner ml-dsa-44"),
        "{out}"
    );
    let cos_vkey = vkey_of(&out);
    assert!(cos_vkey.starts_with("example.com/witness+"), "{cos_vkey}");
    let cos_key_text = fs::read_to_string(&cos_key).unwrap();
    assert!(
        cos_key_text.contains("algorithm: ml-dsa-44"),
        "{cos_key_text}"
    );
    // Split from the LEFT: the base64 blob itself contains '+' characters.
    let cos_blob = cos_vkey.splitn(3, '+').nth(2).unwrap();
    let cos_raw = base64::engine::general_purpose::STANDARD
        .decode(cos_blob)
        .expect("the ML-DSA-44 vkey key blob is base64");
    assert_eq!(
        cos_raw.len(),
        1 + 1312,
        "a type-0x06 vkey carries 1 type byte + the 1312-byte ML-DSA-44 public key"
    );
    assert_eq!(cos_raw[0], 0x06);

    let unknown_algo = work.join("bad-algo.key");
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
            "--algorithm",
            "ml-dsa-65",
            "--out",
            unknown_algo.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 64, "stdout:\n{out}\nstderr:\n{err}");
    assert!(
        out.contains("unknown note key algorithm"),
        "stdout:\n{out}\nstderr:\n{err}"
    );

    // 2. Publish the checkpoint note (Ed25519 type 0x01) and cosign it
    //    with the ML-DSA-44 witness (type 0x06).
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
        out.contains("cosigned by example.com/witness (") && out.contains(", ml-dsa-44)"),
        "{out}"
    );
    let note_text = fs::read_to_string(&note_file).unwrap();
    assert!(
        note_text.contains("\u{2014} example.com/witness "),
        "{note_text}"
    );

    // 3. verify-note counts the ML-DSA-44 cosignature and names the
    //    algorithm; an Ed25519-shaped requirement still passes with one
    //    trusted 0x06 witness.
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
        out.contains("cosignatures: 1 (example.com/witness ("),
        "stdout:\n{out}"
    );
    assert!(out.contains("ml-dsa-44"), "stdout:\n{out}");
    assert!(out.contains("log signature: valid"), "stdout:\n{out}");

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
            "--json",
        ],
    );
    assert_eq!(code, 72, "stdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("2 required"), "stdout:\n{out}");

    // 4. Pinning the ML-DSA-44 vkey works through trust-note; a type-0x06
    //    vkey of the wrong width is a named usage refusal.
    let (code, out, err) = run(&home, &work, &["registry", "log", "trust-note", &cos_vkey]);
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("pinned note key example.com/witness"), "{out}");
    let short_blob = base64::engine::general_purpose::STANDARD.encode({
        let mut raw = vec![0x06u8];
        raw.extend_from_slice(&[4u8; 32]);
        raw
    });
    let short_vkey = format!("example.com/short+00000000+{short_blob}");
    let (code, out, err) = run(
        &home,
        &work,
        &["registry", "log", "trust-note", &short_vkey],
    );
    assert_eq!(code, 64, "stdout:\n{out}\nstderr:\n{err}");
    assert!(
        out.contains("1312-byte ML-DSA-44"),
        "stdout:\n{out}\nstderr:\n{err}"
    );

    // 5. A tampered ML-DSA-44 cosignature fails named in the signature
    //    class (71), naming the ML-DSA-44 checkpoint cosignature.
    let tampered_note = work.join("tampered.note");
    let tampered: String = note_text
        .lines()
        .map(|line| {
            if line.starts_with("\u{2014} example.com/witness ") {
                let blob_len = line.rsplit_once(' ').unwrap().1.len();
                flip_b64_char(line, blob_len - 24)
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    assert_ne!(tampered, note_text);
    fs::write(&tampered_note, &tampered).unwrap();
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "verify-note",
            "tampered.note",
            "--log",
            "tpkg-registry.log",
            "--key",
            &log_vkey,
            "--key",
            &cos_vkey,
        ],
    );
    assert_eq!(code, 71, "stdout:\n{out}\nstderr:\n{err}");
    assert!(
        out.contains("ML-DSA-44 checkpoint cosignature"),
        "stdout:\n{out}\nstderr:\n{err}"
    );
    assert!(out.contains("does not validate"), "stdout:\n{out}");

    // Truncating the type-0x06 value (wrong signature length) is a named
    // refusal too: strip bytes from the base64 blob.
    let short_note = work.join("short.note");
    let short_sig: String = note_text
        .lines()
        .map(|line| {
            if let Some(rest) = line.strip_prefix("\u{2014} example.com/witness ") {
                let raw = base64::engine::general_purpose::STANDARD
                    .decode(rest)
                    .expect("cosignature line base64");
                let truncated = &raw[..raw.len() - 40];
                format!(
                    "\u{2014} example.com/witness {}",
                    base64::engine::general_purpose::STANDARD.encode(truncated)
                )
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    fs::write(&short_note, &short_sig).unwrap();
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "verify-note",
            "short.note",
            "--log",
            "tpkg-registry.log",
            "--key",
            &log_vkey,
            "--key",
            &cos_vkey,
        ],
    );
    assert_eq!(code, 71, "stdout:\n{out}\nstderr:\n{err}");
    assert!(
        out.contains("carries 2388 byte(s)") && out.contains("carries 2428"),
        "stdout:\n{out}\nstderr:\n{err}"
    );

    // 6. An ML-DSA-44 log-role key signs the checkpoint itself with type
    //    0x06 (cosigner name = origin); verify-note reads it as the log
    //    signature, and a second type-0x06 cosigner adds one cosignature.
    let mldsa_log_key = work.join("mldsa-log.key");
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "keygen",
            "--name",
            "example.com/mldsa-log",
            "--role",
            "log",
            "--algorithm",
            "ml-dsa-44",
            "--out",
            mldsa_log_key.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    let mldsa_log_vkey = vkey_of(&out);
    let mldsa_note = work.join("mldsa-log.note");
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "note",
            "tpkg-registry.log",
            "--key-file",
            mldsa_log_key.to_str().unwrap(),
            "--out",
            mldsa_note.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    let mldsa_note_text = fs::read_to_string(&mldsa_note).unwrap();
    assert!(
        mldsa_note_text.starts_with("example.com/mldsa-log\n2\n"),
        "{mldsa_note_text}"
    );
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "verify-note",
            "mldsa-log.note",
            "--log",
            "tpkg-registry.log",
            "--key",
            &mldsa_log_vkey,
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    assert!(
        out.contains("log signature: valid (example.com/mldsa-log, keyid "),
        "stdout:\n{out}"
    );
    assert!(out.contains(", ml-dsa-44)"), "stdout:\n{out}");
    assert!(out.contains("cosignatures: 0 (none)"), "stdout:\n{out}");
    // A type-0x06 log signature is not a witness cosignature.
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "verify-note",
            "mldsa-log.note",
            "--log",
            "tpkg-registry.log",
            "--key",
            &mldsa_log_vkey,
            "--require-cosignatures",
            "1",
        ],
    );
    assert_eq!(code, 72, "stdout:\n{out}\nstderr:\n{err}");

    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "cosign-note",
            "mldsa-log.note",
            "--key-file",
            cos_key.to_str().unwrap(),
            "--tlog-key",
            &mldsa_log_vkey,
            "--out",
            mldsa_note.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "verify-note",
            "mldsa-log.note",
            "--log",
            "tpkg-registry.log",
            "--key",
            &mldsa_log_vkey,
            "--key",
            &cos_vkey,
            "--require-cosignatures",
            "1",
        ],
    );
    assert_eq!(code, 0, "stdout:\n{out}\nstderr:\n{err}");
    assert!(
        out.contains("cosignatures: 1 (example.com/witness ("),
        "stdout:\n{out}"
    );

    // 7. Role discipline: an ML-DSA-44 log key cannot cosign, and an
    //    ML-DSA-44 cosigner key cannot publish the checkpoint note.
    let (code, out, err) = run(
        &home,
        &work,
        &[
            "registry",
            "log",
            "cosign-note",
            "mldsa-log.note",
            "--key-file",
            mldsa_log_key.to_str().unwrap(),
            "--tlog-key",
            &mldsa_log_vkey,
        ],
    );
    assert_eq!(code, 64, "stdout:\n{out}\nstderr:\n{err}");
    assert!(out.contains("role 'cosigner'"), "stdout:\n{out}");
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
