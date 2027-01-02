//! `tebako cache evict | verify | export | import` (spec 05 §3.2/§4,
//! tebako#1449): the store budget with pin/newest protection and the
//! dry-run, the integrity re-check's named findings and exit 70, and the
//! content-addressed carrier's digest verification on import.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tebako-cli-store-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(home: &Path, cwd: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(tebako_bin())
        .args(args)
        .env("TEBAKO_HOME", home)
        .current_dir(cwd)
        .output()
        .unwrap_or_else(|e| panic!("spawn failed: {e}"));
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let mut hasher = sha2::Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// An installed payload record with REAL digests (the anchor matches the
/// bytes it names).
fn write_payload(home: &Path, name: &str, version: &str, bytes: &[u8]) {
    let dir = home.join("payloads").join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{version}.tfs")), bytes).unwrap();
    fs::write(
        dir.join(format!("{version}.tfs.sha256")),
        format!("{}  {version}.tfs\n", sha256_hex(bytes)),
    )
    .unwrap();
    fs::write(dir.join(format!("{version}.tfs.origin")), "file:///x\n").unwrap();
}

/// An installed runtime entry: exe + entry-level `sha256` + env image +
/// its facet anchor. `entry` names the directory
/// (`ruby-<lv>-<ver>-<triplet>`); the platform part of the name is the
/// host's, so `entry_asset_names` flows the synthesized spelling.
fn write_runtime(
    home: &Path,
    entry: &str,
    exe_bytes: &[u8],
    image_bytes: &[u8],
) -> (String, String) {
    let dir = home.join("runtimes").join(entry);
    fs::create_dir_all(&dir).unwrap();
    let parts: Vec<&str> = entry.splitn(4, '-').collect();
    let (engine, lv, ver, platform) = (parts[0], parts[1], parts[2], parts[3]);
    // The product's own spelling (`.exe` on windows, the synthesized
    // fallback) — the fixture never hand-rolls a name the store would
    // not look for (tebako#1480: the windows-gnu leg's `.exe` finding).
    let (platform, profile) = match platform.strip_suffix(tpkg::runtime_store::LEAN_ENTRY_SUFFIX) {
        Some(base) => (base, tpkg::runtime_store::RuntimeProfile::Lean),
        None => (platform, tpkg::runtime_store::RuntimeProfile::Full),
    };
    let (exe, image) =
        tpkg::runtime_store::entry_asset_names(&dir, engine, lv, ver, platform, profile);
    fs::write(dir.join(&exe), exe_bytes).unwrap();
    fs::write(dir.join("sha256"), format!("{}\n", sha256_hex(exe_bytes))).unwrap();
    fs::write(dir.join(&image), image_bytes).unwrap();
    fs::write(
        dir.join(format!("{image}.sha256")),
        format!("{}  {image}\n", sha256_hex(image_bytes)),
    )
    .unwrap();
    (exe, image)
}

fn set_mtime(path: &Path, secs_since_epoch: u64) {
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(
        std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs_since_epoch),
    )
    .unwrap();
}

#[test]
fn evict_respects_pins_and_newest_and_dry_run_mutates_nothing() {
    let dir = scratch("evict");
    let home = dir.join("home");
    // 100 bytes each: 1.0 pinned by config, 3.0 the name's newest floor,
    // 2.0 the only evictable entry.
    let bytes = [b'x'; 100];
    for v in ["1.0", "2.0", "3.0"] {
        write_payload(&home, "tool", v, &bytes);
    }
    fs::write(
        home.join("config.yaml"),
        "store:\n  max_size: 250\ndefaults:\n  tool: tool@1.0\n",
    )
    .unwrap();

    // Dry run: the plan prints, nothing is removed, no journal line.
    let (code, stdout, stderr) = run(&home, &dir, &["cache", "evict", "--dry-run"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.contains("Would evict payload tool@2.0"), "{stdout}");
    assert!(!stdout.contains("tool@1.0"), "{stdout}");
    assert!(!stdout.contains("tool@3.0"), "{stdout}");
    assert!(stdout.contains("dry run — nothing removed"), "{stdout}");
    assert!(home.join("payloads/tool/2.0.tfs").is_file());
    assert!(
        !home.join("journal.log").exists(),
        "dry run must not journal"
    );

    // The real pass removes exactly 2.0 and journals it.
    let (code, stdout, stderr) = run(&home, &dir, &["cache", "evict"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.contains("Evicted payload tool@2.0"), "{stdout}");
    assert!(!home.join("payloads/tool/2.0.tfs").exists());
    assert!(home.join("payloads/tool/1.0.tfs").is_file());
    assert!(home.join("payloads/tool/3.0.tfs").is_file());
    let journal = fs::read_to_string(home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=store-evict-entry kind=payload name=tool@2.0"),
        "{journal}"
    );
    assert!(
        journal.contains("event=store-evict budget=250"),
        "{journal}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn eviction_is_lru_oldest_first() {
    let dir = scratch("lru");
    let home = dir.join("home");
    let bytes = [b'y'; 100];
    // Two names, two versions each: a@2.0 and b@2.0 are the newest floors;
    // a@1.0 and b@1.0 are the only candidates, and a@1.0 is the oldest.
    write_payload(&home, "a", "1.0", &bytes);
    write_payload(&home, "a", "2.0", &bytes);
    write_payload(&home, "b", "1.0", &bytes);
    write_payload(&home, "b", "2.0", &bytes);
    set_mtime(&home.join("payloads/a/1.0.tfs"), 1_000_000);
    set_mtime(&home.join("payloads/b/1.0.tfs"), 2_000_000);
    set_mtime(&home.join("payloads/a/2.0.tfs"), 3_000_000);
    set_mtime(&home.join("payloads/b/2.0.tfs"), 4_000_000);
    // 400 bytes held, budget 300: one 100-byte victim — the oldest.
    fs::write(home.join("config.yaml"), "store:\n  max_size: 300\n").unwrap();

    let (code, stdout, stderr) = run(&home, &dir, &["cache", "evict"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.contains("Evicted payload a@1.0"), "{stdout}");
    assert!(!stdout.contains("b@1.0"), "{stdout}");
    assert!(!home.join("payloads/a/1.0.tfs").exists());
    assert!(home.join("payloads/b/1.0.tfs").is_file());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn within_budget_evicts_nothing_and_says_so() {
    let dir = scratch("fits");
    let home = dir.join("home");
    write_payload(&home, "tool", "1.0", &[b'z'; 10]);
    fs::write(home.join("config.yaml"), "store:\n  max_size: 1M\n").unwrap();
    let (code, stdout, stderr) = run(&home, &dir, &["cache", "evict"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.contains("Within budget"), "{stdout}");
    assert!(home.join("payloads/tool/1.0.tfs").is_file());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn verify_names_a_flipped_byte_and_exits_70() {
    let dir = scratch("verify");
    let home = dir.join("home");
    write_payload(&home, "good", "1.0", b"good image bytes");
    write_payload(&home, "tool", "1.0", b"original bytes");
    // Flip one byte of the artifact AFTER its anchor was recorded.
    fs::write(home.join("payloads/tool/1.0.tfs"), b"originaX bytes").unwrap();
    let (exe, image) = write_runtime(
        &home,
        "ruby-3.3.6-0.20.0-aarch64-darwin",
        b"runtime exe bytes",
        b"env image bytes",
    );

    // Full verify: the flipped payload is the one named finding; the good
    // payload and the clean runtime are silent.
    let (code, stdout, stderr) = run(&home, &dir, &["cache", "verify"]);
    assert_eq!(code, 70, "{stdout}{stderr}");
    assert!(
        stdout.contains("FINDING payload:tool@1.0 corrupt: 1.0.tfs"),
        "{stdout}"
    );
    assert!(stdout.contains("sha256 mismatch"), "{stdout}");
    assert!(!stdout.contains("payload:good@1.0"), "{stdout}");
    assert!(!stdout.contains("runtime:ruby-3.3.6"), "{stdout}");
    assert!(stdout.contains("1 finding(s)"), "{stdout}");

    // --quick reads stat + anchor presence only: a flipped byte of the
    // same size passes the quick pass.
    let (code, stdout, stderr) = run(&home, &dir, &["cache", "verify", "--quick"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.contains("0 finding(s)"), "{stdout}");

    // Flip a byte of the runtime's env image: the finding names the
    // runtime AND the image file.
    let runtime_dir = home.join("runtimes/ruby-3.3.6-0.20.0-aarch64-darwin");
    fs::write(runtime_dir.join(&image), b"env imaXe bytes").unwrap();
    let (code, stdout, stderr) = run(&home, &dir, &["cache", "verify"]);
    assert_eq!(code, 70, "{stdout}{stderr}");
    assert!(
        stdout.contains("FINDING runtime:ruby-3.3.6-0.20.0-aarch64-darwin corrupt"),
        "{stdout}"
    );
    assert!(stdout.contains(&image), "{stdout}");

    // A missing anchor is its own named finding.
    fs::remove_file(runtime_dir.join(format!("{exe}.sha256"))).ok();
    fs::remove_file(runtime_dir.join("sha256")).unwrap();
    let (code, stdout, stderr) = run(&home, &dir, &["cache", "verify"]);
    assert_eq!(code, 70, "{stdout}{stderr}");
    assert!(stdout.contains("missing-anchor"), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn export_import_round_trip_verifies_and_refuses_tampered() {
    let dir = scratch("carrier");
    let src = dir.join("src-home");
    let dst = dir.join("dst-home");
    write_payload(&src, "tool", "1.0", b"payload bytes for the carrier");
    write_runtime(
        &src,
        "ruby-3.3.6-0.20.0-aarch64-darwin",
        b"runtime exe bytes",
        b"env image bytes",
    );
    let tar = dir.join("store.tar");

    let (code, stdout, stderr) = run(&src, &dir, &["cache", "export", tar.to_str().unwrap()]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(tar.is_file(), "{stdout}");
    assert!(dir.join("store.tar.sha256").is_file(), "{stdout}");
    assert!(stdout.contains("exported 2 entries"), "{stdout}");
    assert!(stdout.contains("sha256 "), "{stdout}");

    // Import into a fresh store: every digest verified, then landed.
    let (code, stdout, stderr) = run(&dst, &dir, &["cache", "import", tar.to_str().unwrap()]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.contains("imported payload tool@1.0"), "{stdout}");
    assert!(
        stdout.contains("imported runtime ruby-3.3.6-0.20.0-aarch64-darwin"),
        "{stdout}"
    );
    assert!(dst.join("payloads/tool/1.0.tfs").is_file());
    assert!(dst.join("payloads/tool/1.0.tfs.sha256").is_file());
    assert!(dst
        .join("runtimes/ruby-3.3.6-0.20.0-aarch64-darwin/sha256")
        .is_file());

    // The restored store verifies clean.
    let (code, stdout, stderr) = run(&dst, &dir, &["cache", "verify"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.contains("0 finding(s)"), "{stdout}");

    // An idempotent second import keeps the present entries and lands none.
    let (code, stdout, stderr) = run(&dst, &dir, &["cache", "import", tar.to_str().unwrap()]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.contains("imported 0 entries"), "{stdout}");
    assert!(stdout.contains("kept 2"), "{stdout}");

    // A tampered carrier: flip one byte of the payload inside the tar.
    let tampered = dir.join("tampered.tar");
    rewrite_tar(&tar, &tampered, |path, bytes| {
        if path == "payloads/tool/1.0.tfs" {
            let mut flipped = bytes.to_vec();
            flipped[0] ^= 0xff;
            flipped
        } else {
            bytes.to_vec()
        }
    });
    let fresh = dir.join("fresh-home");
    let (code, stdout, stderr) = run(
        &fresh,
        &dir,
        &["cache", "import", tampered.to_str().unwrap()],
    );
    assert_eq!(code, 70, "{stdout}{stderr}");
    assert!(stdout.contains("refusing to import tool@1.0"), "{stdout}");
    assert!(
        stdout.contains("does not match the bundle's pinned"),
        "{stdout}"
    );
    assert!(
        !fresh.join("payloads/tool/1.0.tfs").exists(),
        "a refused import lands nothing"
    );

    // A carrier whose manifest lost an entry's digest is refused by name.
    let undigested = dir.join("undigested.tar");
    rewrite_tar(&tar, &undigested, |path, bytes| {
        if path == "tebako-cache.yaml" {
            let text = String::from_utf8(bytes.to_vec()).unwrap();
            // Blank the runtime entry's top-level digest only.
            let mut out = Vec::new();
            let mut in_runtime = false;
            for line in text.lines() {
                let head = line.trim_start().trim_start_matches("- ");
                if head.starts_with("kind:") {
                    in_runtime = line.contains("kind: runtime");
                }
                if in_runtime && head.starts_with("sha256:") {
                    let indent = &line[..line.len() - head.len()];
                    out.push(format!("{indent}sha256: ''"));
                } else {
                    out.push(line.to_string());
                }
            }
            out.join("\n").into_bytes()
        } else {
            bytes.to_vec()
        }
    });
    let fresh2 = dir.join("fresh2-home");
    let (code, stdout, stderr) = run(
        &fresh2,
        &dir,
        &["cache", "import", undigested.to_str().unwrap()],
    );
    assert_eq!(code, 70, "{stdout}{stderr}");
    assert!(
        stdout.contains("refusing to import ruby-3.3.6-0.20.0-aarch64-darwin"),
        "{stdout}"
    );
    assert!(stdout.contains("carries no sha256 digest"), "{stdout}");
    let _ = fs::remove_dir_all(&dir);
}

/// Rebuild a tar with one entry rewritten (the tamper harness): every
/// other entry is copied verbatim.
fn rewrite_tar<F: Fn(&str, &[u8]) -> Vec<u8>>(src: &Path, dst: &Path, f: F) {
    let mut archive = tar::Archive::new(fs::File::open(src).unwrap());
    let out = fs::File::create(dst).unwrap();
    let mut builder = tar::Builder::new(out);
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path().unwrap().to_string_lossy().into_owned();
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut entry, &mut bytes).unwrap();
        entries.push((path, bytes));
    }
    for (path, bytes) in entries {
        let bytes = f(&path, &bytes);
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(0);
        header.set_cksum();
        builder
            .append_data(&mut header, &path, bytes.as_slice())
            .unwrap();
    }
    builder.into_inner().unwrap();
}
