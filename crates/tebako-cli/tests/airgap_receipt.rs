//! `tebako run --airgap` / `TEBAKO_AIRGAP=1` and sealed run receipts
//! (tebako#1397). Unix only: the fixture package is a shell script.

#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn workdir(tag: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "tebako-cli-airgap-{tag}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    let digest: [u8; 32] = sha2::Sha256::digest(bytes).into();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

const PROBE: &str = "#!/bin/sh\n\
printf 'JAIL=%s\\n' \"${TEBAKO_JAIL-UNSET}\"\n\
printf 'AIRGAP=%s\\n' \"${TEBAKO_AIRGAP-UNSET}\"\n\
printf 'SOURCE=%s\\n' \"${TEBAKO_JAIL_SOURCE-UNSET}\"\n\
printf 'ARG1=%s\\n' \"${1-}\"\n\
printf 'ERR-LINE\\n' >&2\n\
exit \"${PROBE_EXIT:-0}\"\n";

fn script_pkg(dir: &Path, name: &str) -> PathBuf {
    let pkg = dir.join(name);
    fs::write(&pkg, PROBE).unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(&pkg, fs::Permissions::from_mode(0o755)).unwrap();
    pkg
}

fn package_manifest(jail: tpkg::HostJail) -> tpkg::PackageManifest {
    tpkg::PackageManifest {
        schema_version: tpkg::PACKAGE_SCHEMA_VERSION,
        package: tpkg::PackageIdentity {
            name: "probe".to_string(),
            version: "1.0.0".to_string(),
            producer: tpkg::Producer {
                tool: "tebako-cli".to_string(),
                tool_version: "0.15.9".to_string(),
            },
            created: "2026-07-27T00:00:00Z".to_string(),
        },
        entries: vec![tpkg::PackageEntry {
            name: "probe".to_string(),
            slot: Some(0),
            entrypoint: "probe".to_string(),
            runtime_ref: "ruby@9.9.9;tebako=9.9.9".to_string(),
            interp_env: Default::default(),
        }],
        jail: Some(jail),
        env: Default::default(),
        lock: None,
        mounts: Vec::new(),
    }
}

fn script_pkg_with_jail(dir: &Path, name: &str, jail: tpkg::HostJail) -> PathBuf {
    let pkg = dir.join(name);
    fs::write(&pkg, PROBE).unwrap();
    let payload = dir.join(format!("{name}.payload"));
    fs::write(&payload, b"fake image payload").unwrap();
    let mut m = tpkg::Manifest {
        package_flags: 0,
        launcher_abi: 0,
        ..Default::default()
    };
    m.set_runtime_ref(b"ruby@9.9.9;tebako=9.9.9");
    let base = fs::metadata(&pkg).unwrap().len();
    let size = fs::metadata(&payload).unwrap().len();
    m.slots.push(tpkg::Slot::new(
        base,
        size,
        tpkg::TPKG_FORMAT_DWARFS,
        "/__tfs__",
    ));
    m.set_package_manifest(&package_manifest(jail)).unwrap();
    {
        use std::io::Write as _;
        let mut f = fs::OpenOptions::new().append(true).open(&pkg).unwrap();
        f.write_all(&fs::read(&payload).unwrap()).unwrap();
        tpkg::write_to(&mut f, &m).unwrap();
    }
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&pkg, fs::Permissions::from_mode(0o755)).unwrap();
    }
    pkg
}

struct Ctx {
    dir: PathBuf,
    home: PathBuf,
    journal: PathBuf,
}

impl Ctx {
    fn new(tag: &str) -> Ctx {
        let dir = workdir(tag);
        let home = dir.join("home");
        fs::create_dir_all(&home).unwrap();
        let journal = home.join("journal.log");
        Ctx { dir, home, journal }
    }

    fn run(&self, args: &[&str], envs: &[(&str, &str)]) -> (i32, String, String) {
        let mut cmd = Command::new(tebako_bin());
        cmd.args(args)
            .env("TEBAKO_HOME", &self.home)
            .env("TEBAKO_JAIL_JOURNAL", &self.journal)
            .env_remove("TEBAKO_AIRGAP")
            .env_remove("TEBAKO_OFFLINE")
            .env_remove("TEBAKO_SIGN");
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let out = cmd.output().unwrap_or_else(|e| panic!("spawn failed: {e}"));
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

impl Drop for Ctx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn receipts(ctx: &Ctx) -> Vec<tebako_cli::receipt::RunReceipt> {
    let ledger = tebako_cli::audit::Ledger::read(&ctx.journal).unwrap();
    tebako_cli::receipt::receipts_in(&ledger).unwrap()
}

#[test]
fn airgap_run_denies_network_seals_a_signed_receipt_and_records_outputs() {
    let ctx = Ctx::new("sealed");
    let pkg = script_pkg(&ctx.dir, "probe");
    let pkg_str = pkg.to_str().unwrap();

    let (code, stdout, stderr) = ctx.run(
        &["run", pkg_str, "--airgap", "--", "arg one"],
        &[("PROBE_EXIT", "7")],
    );
    assert_eq!(code, 7, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(stdout.contains("JAIL=open;airgap"), "{stdout}");
    assert!(stdout.contains("AIRGAP=1"), "{stdout}");
    assert!(stdout.contains("SOURCE=user"), "{stdout}");
    assert!(stdout.contains("ARG1=arg one"), "{stdout}");
    assert!(stderr.contains("ERR-LINE"), "{stderr}");

    let rs = receipts(&ctx);
    assert_eq!(rs.len(), 1, "one run-receipt record");
    let r = &rs[0];
    assert_eq!(r.argv, vec!["arg one".to_string()]);
    assert_eq!(r.package, pkg_str);
    assert_eq!(r.package_sha256, sha256_hex(&fs::read(&pkg).unwrap()));
    assert_eq!(r.package_bytes, fs::metadata(&pkg).unwrap().len());
    assert_eq!(r.jail, "open;airgap");
    assert_eq!(r.jail_sha256, sha256_hex(b"open;airgap"));
    assert_eq!(r.profile, None);
    assert_eq!(r.profile_sha256, None);
    assert_eq!(r.exit_code, 7);
    assert!(r.airgap);
    let child_stdout = "JAIL=open;airgap\nAIRGAP=1\nSOURCE=user\nARG1=arg one\n";
    let child_stderr = "ERR-LINE\n";
    assert_eq!(r.stdout_sha256, sha256_hex(child_stdout.as_bytes()));
    assert_eq!(r.stdout_bytes, child_stdout.len() as u64);
    assert_eq!(r.stderr_sha256, sha256_hex(child_stderr.as_bytes()));
    assert_eq!(r.stderr_bytes, child_stderr.len() as u64);
    assert!(r.signed(), "the receipt is signed with the press-local key");
    assert_ne!(r.sig, "-");

    // The signature verifies against the generated press-local key, over
    // the canonical receipt payload.
    let key = tebako_signer::press_local_key(&ctx.home).unwrap();
    assert_eq!(r.verify_signature(&key.public_key), "valid");

    // The receipt is anchored by construction: the journal's seal covers it.
    let seal = ctx.journal.with_file_name("journal.log.seal");
    assert!(seal.is_file(), "the run receipt auto-sealed the journal");
    let (code, stdout, stderr) = ctx.run(
        &[
            "audit",
            "verify",
            "--journal",
            ctx.journal.to_str().unwrap(),
        ],
        &[],
    );
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    assert!(stdout.contains("sealed over"), "{stdout}");
}

#[test]
fn tebako_airgap_env_activates_the_same_mode_and_receipt() {
    let ctx = Ctx::new("env");
    let pkg = script_pkg(&ctx.dir, "probe");
    let (code, stdout, stderr) =
        ctx.run(&["run", pkg.to_str().unwrap()], &[("TEBAKO_AIRGAP", "1")]);
    assert_eq!(code, 0, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(stdout.contains("JAIL=open;airgap"), "{stdout}");
    assert!(stdout.contains("AIRGAP=1"), "{stdout}");
    let rs = receipts(&ctx);
    assert_eq!(rs.len(), 1);
    assert!(rs[0].airgap);
    assert!(rs[0].signed());
}

#[test]
fn receipt_flag_without_airgap_records_airgap_false() {
    let ctx = Ctx::new("plain");
    let pkg = script_pkg(&ctx.dir, "probe");
    let (code, stdout, stderr) = ctx.run(&["run", pkg.to_str().unwrap(), "--receipt"], &[]);
    assert_eq!(code, 0, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(stdout.contains("JAIL=UNSET"), "{stdout}");
    assert!(stdout.contains("AIRGAP=UNSET"), "{stdout}");
    let rs = receipts(&ctx);
    assert_eq!(rs.len(), 1);
    assert!(!rs[0].airgap);
    assert_eq!(rs[0].jail, "-");
    assert_eq!(rs[0].jail_sha256, "-");
    assert!(!rs[0].jail.contains("airgap"));
}

#[test]
fn airgap_caps_a_manifest_network_grant_and_receipts_the_hardened_profile() {
    let ctx = Ctx::new("manifest");
    let mut jail = tpkg::HostJail::deny();
    jail.network
        .push(tpkg::jail::NetGrant::parse("example.com:443").unwrap());
    jail.hardened = Some(tpkg::HardenedProfile::Kernel);
    let pkg = script_pkg_with_jail(&ctx.dir, "probe", jail);
    let (code, stdout, stderr) = ctx.run(
        &["run", pkg.to_str().unwrap(), "--airgap"],
        &[("PROBE_EXIT", "0")],
    );
    // The plain fixture script has no driver, so only the env is asserted.
    assert_eq!(code, 0, "stdout:\n{stdout}\nstderr:\n{stderr}");
    let jail_line = stdout
        .lines()
        .find(|l| l.starts_with("JAIL="))
        .expect("JAIL line");
    assert!(jail_line.contains("airgap"), "{jail_line}");
    assert!(jail_line.contains("hardened=kernel"), "{jail_line}");
    assert!(
        !jail_line.contains("net:"),
        "airgap strips the manifest net grant: {jail_line}"
    );
    let rs = receipts(&ctx);
    assert_eq!(rs.len(), 1);
    assert_eq!(rs[0].profile.as_deref(), Some("kernel"));
    assert_eq!(
        rs[0].profile_sha256.as_deref(),
        Some(sha256_hex(b"kernel").as_str())
    );
}

#[test]
fn store_download_install_and_registry_actions_are_refused_under_airgap() {
    let ctx = Ctx::new("refuse");
    for args in [
        vec!["install", "somepkg"],
        vec!["update-registries"],
        vec!["add-registry", "tfs:github:example/reg"],
        vec!["press", "-r", ".", "-e", "x"],
        vec!["publish"],
        vec!["self-update"],
        vec!["cache", "seal"],
        vec!["registry", "doctor", "example/reg"],
    ] {
        let (code, stdout, stderr) = ctx.run(&args, &[("TEBAKO_AIRGAP", "1")]);
        let all = format!("{stdout}\n{stderr}");
        assert_eq!(code, 64, "{args:?}: {all}");
        assert!(
            all.contains("air-gap mode") && all.contains("TEBAKO_AIRGAP"),
            "{args:?}: {all}"
        );
    }
    // A malformed TEBAKO_AIRGAP is a named error, never silently ignored.
    let (code, stdout, stderr) = ctx.run(&["list-registries"], &[("TEBAKO_AIRGAP", "maybe")]);
    let all = format!("{stdout}\n{stderr}");
    assert_eq!(code, 64, "{all}");
    assert!(all.contains("TEBAKO_AIRGAP"), "{all}");
}
