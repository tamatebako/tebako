//! Install/registry surface tests (spec 04 §2, spec 16 §3.3): the
//! add-registry flow, the nickname resolution matrix, the ref form,
//! signature trust, the embedded-manifest preference, and uninstall.
//! Everything runs against `file://` mirrors and temp TEBAKO_HOMEs — no
//! network, no env mutation (the env-mutating legs live in
//! install_env.rs, a separate test binary).

use std::collections::HashMap;
use std::fs;
use std::io::Write as _;
use std::path::PathBuf;

use tebako_cli::install;
use tebako_resolve::{sha256_hex, Fetcher, Transport};

/// The registered shim path for a command — windows names it
/// `<command>.exe` (production's own mapping, tebako-shim#manage).
fn shim_path(home: &std::path::Path, command: &str) -> PathBuf {
    home.join("shims")
        .join(tebako_shim::manage::shim_file_name(command))
}
use tpkg::Platform;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tebako-cli-install-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A temp TEBAKO_HOME plus a mirror dir holding payload/registry files.
struct Fixture {
    dir: PathBuf,
    home: PathBuf,
    mirror: PathBuf,
    shim_binary: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let dir = scratch(tag);
        let home = dir.join("home");
        let mirror = dir.join("mirror");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&mirror).unwrap();
        // a stand-in dispatcher binary the shims link to
        let shim_binary = dir.join("tebako-shim");
        fs::write(&shim_binary, b"#!/bin/sh\n").unwrap();
        cached_ruby_runtimes(&home);
        Fixture {
            dir,
            home,
            mirror,
            shim_binary,
        }
    }

    /// Every .tfs fixture is a real mountable image (the entry carries
    /// `bytes`): install reads it and synthesizes the manifest mirror
    /// from the registry's tier-3 fields. Raw fake bytes stopped being
    /// acceptable when the reader began failing closed on unmountable
    /// images (tebako#744). Non-image sidecars (.asc, .yaml) pass
    /// through verbatim.
    fn payload(&self, file: &str, bytes: &[u8]) -> String {
        let out = if file.ends_with(".tfs") && !bytes.starts_with(b"PK\x03\x04") {
            entry_image(bytes)
        } else {
            bytes.to_vec()
        };
        fs::write(self.mirror.join(file), out).unwrap();
        tebako_http::file_url(&self.mirror.join(file))
    }

    fn registry(&self, file: &str, yaml: &str) -> String {
        fs::write(self.mirror.join(file), yaml).unwrap();
        tebako_http::file_url(&self.mirror.join(file))
    }

    fn payloads_dir(&self) -> PathBuf {
        self.home.join("payloads")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Seed the home's runtime cache with the two ruby lines every fixture
/// requirement resolves against (3.3.5 for `~> 3.3.0`, 3.4.2 for
/// `~> 3.4.0` / `>= 3.1`). `tebako install` warms an app payload's
/// entrypoint runtime (spec 16 §3.3/§6), and these tests are about the
/// payload surface — a cache hit keeps the runtime axis out of the
/// network.
fn cached_ruby_runtimes(home: &std::path::Path) {
    for (lv, ver) in [("3.3.5", "0.0.1"), ("3.4.2", "0.3.0")] {
        let platform = tebako_shim::runtime::platform_string();
        let dir = home
            .join("runtimes")
            .join(format!("ruby-{lv}-{ver}-{platform}"));
        fs::create_dir_all(&dir).unwrap();
        let exe = format!(
            "tebako-runtime-{ver}-{lv}-{platform}{}",
            tebako_shim::runtime::exe_suffix()
        );
        fs::write(dir.join(&exe), b"fake ruby runtime exe\n").unwrap();
        let image = entry_image(b"runtime-image");
        let image_name = format!("tebako-runtime-{ver}-{lv}-{platform}.tfs");
        fs::write(dir.join(&image_name), &image).unwrap();
        fs::write(
            dir.join(format!("{image_name}.sha256")),
            format!("{}  {image_name}\n", sha256_hex(&image)),
        )
        .unwrap();
    }
}

fn sha(byte: u8) -> String {
    String::from(char::from(byte)).repeat(64)
}

/// The spec example registry, pointed at file:// mirrors. The version
/// carries a runtime_requirement: a registry entry without one is a
/// ZERO-RUNTIME payload and install materializes its entrypoints from
/// the image — the fake-byte fixtures below are not images. Tests that
/// exercise zero-runtime materialization build real zip images.
fn registry_yaml(name: &str, version: &str, payload_ref: &str, default: Option<&str>) -> String {
    let mut yaml = format!(
        "schema_version: 1\npayloads:\n  - name: {name}\n    kind: app\n    versions:\n      - version: {version}\n        platforms: universal\n        release: {{ref: {payload_ref}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [{name}]\n"
    );
    if let Some(d) = default {
        yaml.push_str(&format!("    default: {d}\n"));
    }
    yaml
}

/// `tebako install <app>` warms the entrypoint's own runtime (spec 07
/// §2, spec 16 §3.3/§6): a store that installs and goes dark must
/// dispatch without a network read. The fixture starts with an EMPTY
/// runtime cache and a configured file:// source, so the only path to a
/// warmed store is the install's own resolution — and the journal carries
/// the event.
#[test]
fn install_warms_the_entrypoint_runtime_from_the_configured_source() {
    let fx = Fixture::new("warm-runtime");
    let _ = fs::remove_dir_all(fx.home.join("runtimes"));
    let platform = tebako_shim::runtime::platform_string();
    let rt_dir = fx.mirror.join("v0.0.1");
    fs::create_dir_all(&rt_dir).unwrap();
    let exe_name = format!(
        "tebako-runtime-0.0.1-3.3.5-{platform}{}",
        tebako_shim::runtime::exe_suffix()
    );
    let image_name = format!("tebako-runtime-0.0.1-3.3.5-{platform}.tfs");
    let exe_bytes = b"fake runtime exe\n".to_vec();
    let image_bytes = entry_image(b"runtime-image");
    fs::write(rt_dir.join(&exe_name), &exe_bytes).unwrap();
    fs::write(rt_dir.join(&image_name), &image_bytes).unwrap();
    fs::write(
        rt_dir.join("manifest.json"),
        format!(
            "[{{\"tebako_version\": \"0.0.1\", \"contract_era\": 2, \"contract_version\": 2, \"mount_root\": \"/__tfs__\", \"ruby_version\": \"3.3.5\", \"platform\": \"{platform}\", \"filename\": \"{exe_name}\", \"sha256\": \"{}\", \"image\": {{\"filename\": \"{image_name}\", \"sha256\": \"{}\"}}}}]\n",
            sha256_hex(&exe_bytes),
            sha256_hex(&image_bytes)
        ),
    )
    .unwrap();
    fs::write(
        fx.home.join("config.yaml"),
        format!(
            "runtimes:\n  ruby:\n    version: \"3.3.5\"\n    tebako: \"0.0.1\"\n    source: {}\n",
            tebako_http::file_url(&fx.mirror)
        ),
    )
    .unwrap();
    let payload_ref = fx.payload("app-1.0.tfs", b"app-bytes");
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &registry_yaml("app", "1.0", &payload_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    let out = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.commands, vec!["app"]);
    let cached = fx
        .home
        .join("runtimes")
        .join(format!("ruby-3.3.5-0.0.1-{platform}"));
    assert!(cached.join(&exe_name).is_file(), "the runtime exe warms");
    assert!(cached.join(&image_name).is_file(), "the env image warms");
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=runtime-warm engine=ruby lang_version=3.3.5 tebako_version=0.0.1"),
        "{journal}"
    );

    // A second install is a cache hit on both the payload and the
    // warmed runtime — no re-download, no new warm event.
    let again = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(again.status, tebako_resolve::InstallStatus::Hit);
    let journal2 = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert_eq!(
        journal2.matches("event=runtime-warm").count(),
        journal.matches("event=runtime-warm").count() + 1,
        "the hit install warms its runtime again (one line per install): {journal2}"
    );
}

// ---------------------------------------------------------------------
// add-registry / list-registries
// ---------------------------------------------------------------------

#[test]
fn add_registry_registers_and_preserves_config_keys() {
    let fx = Fixture::new("addreg");
    fs::write(
        fx.home.join("config.yaml"),
        "defaults:\n  metanorma: 1.2.3\n",
    )
    .unwrap();
    let payload_ref = fx.payload("app-1.0.tfs", b"app-bytes");
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &registry_yaml("app", "1.0", &payload_ref, Some("1.0")),
    );

    let (outcome, registry) = install::add_registry(&fx.home, &reg_ref).unwrap();
    assert_eq!(outcome, tebako_shim::config::AddRegistryOutcome::Added);
    assert_eq!(registry.payloads.len(), 1);

    // existing keys survive; the ref is registered once
    let cfg = tebako_shim::config::load_config(&fx.home).unwrap();
    assert_eq!(
        cfg.defaults.get("metanorma").and_then(|p| p.version()),
        Some("1.2.3")
    );
    assert_eq!(
        cfg.registries,
        vec![tebako_shim::config::RegistryBookEntry::bare(
            reg_ref.clone()
        )]
    );
    let rows = install::list_registries(&fx.home).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].reference, reg_ref);

    let (outcome, _) = install::add_registry(&fx.home, &reg_ref).unwrap();
    assert_eq!(
        outcome,
        tebako_shim::config::AddRegistryOutcome::AlreadyPresent
    );
    assert_eq!(install::list_registries(&fx.home).unwrap().len(), 1);
}

/// spec 04 §2: a `file://` reference naming a DIRECTORY resolves the
/// registry document inside it (`tpkg-registry.yaml`). A library is a
/// directory by design, and the library guide's first command names one
/// that way — failing there with "Is a directory" taught the wrong thing.
#[test]
fn add_registry_resolves_a_file_directory_to_its_document() {
    let fx = Fixture::new("addregdir");
    let payload_ref = fx.payload("app-1.0.tfs", b"app-bytes");
    let library = fx.home.join("library");
    fs::create_dir_all(&library).unwrap();
    fs::write(
        library.join("tpkg-registry.yaml"),
        registry_yaml("app", "1.0", &payload_ref, Some("1.0")),
    )
    .unwrap();

    // The URL spelling comes from the one constructor (the drive-recovered
    // `file:///C:/…` form on windows; `file://C:\…` is rejected by the parser).
    let dir_ref = tebako_http::file_url(&library);
    let (outcome, registry) = install::add_registry(&fx.home, &dir_ref).unwrap();
    assert_eq!(outcome, tebako_shim::config::AddRegistryOutcome::Added);
    assert_eq!(registry.payloads.len(), 1);

    // The book holds the RESOLVED document, not the directory spelling:
    // dispatch and every later read go straight at the file.
    let rows = install::list_registries(&fx.home).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(
        rows[0].reference.ends_with("/tpkg-registry.yaml"),
        "expected the resolved document, got {}",
        rows[0].reference
    );
}

#[test]
fn add_registry_book_keys_round_trip_and_render() {
    let fx = Fixture::new("addregbook");
    let payload_ref = fx.payload("app-1.0.tfs", b"app-bytes");
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &registry_yaml("app", "1.0", &payload_ref, Some("1.0")),
    );
    let opts = tebako_shim::config::AddRegistryOptions {
        name: Some("bookish".to_string()),
        require_signed: true,
        default: true,
        ..tebako_shim::config::AddRegistryOptions::default()
    };
    let (outcome, _) = install::add_registry_opts(
        &fx.home,
        &reg_ref,
        &opts,
        install::SigningConsent::Unattended,
    )
    .unwrap();
    assert_eq!(outcome, tebako_shim::config::AddRegistryOutcome::Added);
    let rows = install::list_registries(&fx.home).unwrap();
    assert_eq!(rows.len(), 1);
    // A file:// ref has no derived alias — the authored name is it.
    assert_eq!(rows[0].alias.as_deref(), Some("bookish"));
    assert!(rows[0].default);
    assert!(rows[0].require_signed);

    // A bare re-add is AlreadyPresent and never strips the keys.
    let (outcome, _) = install::add_registry(&fx.home, &reg_ref).unwrap();
    assert_eq!(
        outcome,
        tebako_shim::config::AddRegistryOutcome::AlreadyPresent
    );
    let rows = install::list_registries(&fx.home).unwrap();
    assert!(rows[0].default && rows[0].require_signed);

    // Changing the policy via the CLI path is an in-place update.
    let opts = tebako_shim::config::AddRegistryOptions {
        name: Some("bookish".to_string()),
        require_signed: false,
        default: true,
        ..tebako_shim::config::AddRegistryOptions::default()
    };
    let (outcome, _) = install::add_registry_opts(
        &fx.home,
        &reg_ref,
        &opts,
        install::SigningConsent::Unattended,
    )
    .unwrap();
    assert_eq!(outcome, tebako_shim::config::AddRegistryOutcome::Updated);
    let rows = install::list_registries(&fx.home).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].default && !rows[0].require_signed);
}

#[test]
fn add_registry_rejects_bad_refs_and_unparsable_registries() {
    let fx = Fixture::new("addregbad");
    let err = install::add_registry(&fx.home, "metanorma").unwrap_err();
    assert!(
        err.message.contains("invalid registry reference"),
        "{err:?}"
    );

    let bad = fx.registry("bad.yaml", "schema_version: 99\n");
    let err = install::add_registry(&fx.home, &bad).unwrap_err();
    assert!(err.message.contains("schema_version 99"), "{err:?}");

    let missing = tebako_http::file_url(&fx.mirror.join("missing.yaml"));
    assert!(install::add_registry(&fx.home, &missing).is_err());
    // nothing was registered
    assert!(install::list_registries(&fx.home).unwrap().is_empty());
}

#[test]
fn add_registry_primes_the_dispatch_cache_for_remote_refs() {
    let fx = Fixture::new("addregprime");
    // a GitHub default-branch registry ref, answered by the mock
    // transport (contents API → raw download URL)
    let registry_yaml = "schema_version: 1\npayloads: []\n";
    let contents = r#"{"name":"tpkg-registry.yaml","download_url":"https://raw.example/o/r/HEAD/tpkg-registry.yaml"}"#;
    let t = MockTransport::new()
        .with(
            "https://api.github.com/repos/o/r/contents/tpkg-registry.yaml",
            contents.as_bytes(),
        )
        .with(
            "https://raw.example/o/r/HEAD/tpkg-registry.yaml",
            registry_yaml.as_bytes(),
        );
    // tebako#980: an anonymous default-branch read rides the git
    // transport now — the seam serves the same bytes without a clone.
    let fetcher = Fetcher::with_transport(t)
        .with_git_reader(move |_, _, _| Ok(registry_yaml.as_bytes().to_vec()));

    let (outcome, _) = install::add_registry_with(&fx.home, "tfs:github:o/r", &fetcher).unwrap();
    assert_eq!(outcome, tebako_shim::config::AddRegistryOutcome::Added);

    // the dispatch cache holds exactly the fetched bytes (roadmap 33):
    // the shim resolves this remote registry without a second fetch
    let cached = fx
        .home
        .join("registries")
        .join(format!("{}.yaml", sha256_hex(b"tfs:github:o/r")));
    assert_eq!(fs::read_to_string(&cached).unwrap(), registry_yaml);
    let fetched_at = fx
        .home
        .join("registries")
        .join(format!("{}.fetched-at", sha256_hex(b"tfs:github:o/r")));
    assert!(fetched_at.is_file());

    // doctor-side freshness: the cache is fresh
    assert!(matches!(
        tebako_shim::regcache::freshness(&fx.home, "tfs:github:o/r"),
        tebako_shim::regcache::RegistryFreshness::Fresh(_)
    ));
}

// ---------------------------------------------------------------------
// add-registry signing trust (spec 09 §9.1, tebako#617)
// ---------------------------------------------------------------------

/// A registry document carrying the head `signing:` block: the armored
/// public key, its declared fingerprint, and the publisher cross-check
/// URL. `fingerprint` is a parameter so tests can declare a fingerprint
/// that is NOT the key's own (the self-inconsistency class).
fn signing_registry_yaml(
    key: &tebako_signer::PressKey,
    payload_ref: &str,
    fingerprint: &str,
) -> String {
    let armored = String::from_utf8(key.public_key.clone()).unwrap();
    let indented = armored
        .lines()
        .map(|l| format!("    {l}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "schema_version: 1\nsigning:\n  key: |\n{indented}\n  fingerprint: {fingerprint}\n  url: https://publisher.example/keys.txt\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {payload_ref}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n"
    )
}

/// A home carrying a signing-block registry fixture: the generated key,
/// its uppercase fingerprint, and the registry ref.
fn signing_fixture(tag: &str) -> (Fixture, tebako_signer::PressKey, String, String) {
    let fx = Fixture::new(tag);
    // press_local_key is the convenient real-key generator; the home's
    // keys/ dir is the PRESS side, never a trust input.
    let key = tebako_signer::press_local_key(&fx.home).unwrap();
    let fp = key.fingerprint.to_uppercase();
    let payload_ref = fx.payload("app-1.0.tfs", b"app-bytes");
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &signing_registry_yaml(&key, &payload_ref, &fp),
    );
    (fx, key, fp, reg_ref)
}

#[test]
fn add_registry_signing_block_pins_on_the_expected_fingerprint() {
    let (fx, _key, fp, reg_ref) = signing_fixture("addreg-tofu");
    let (outcome, _) = install::add_registry_full(
        &fx.home,
        &reg_ref,
        &tebako_shim::config::AddRegistryOptions::default(),
        install::SigningConsent::Expect(fp.clone()),
        &Fetcher::new(),
    )
    .unwrap();
    assert_eq!(outcome, tebako_shim::config::AddRegistryOutcome::Added);

    // the pin landed read-only and is a trust input now
    let pin = tebako_signer::pin_path(&fx.home, &fp);
    assert!(pin.is_file(), "the pin file exists at {}", pin.display());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(pin.metadata().unwrap().permissions().mode() & 0o777, 0o444);
    }
    assert!(tebako_signer::is_trusted(&fx.home, &fp).unwrap());

    // the book entry records the fingerprint (the re-add short-circuit)
    let cfg = tebako_shim::config::load_config(&fx.home).unwrap();
    assert_eq!(cfg.registries.len(), 1);
    assert_eq!(
        cfg.registries[0].signing_fingerprint.as_deref(),
        Some(fp.as_str())
    );

    // the journal carries the pin event
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains(&format!("event=registry-key-pinned fingerprint={fp}")),
        "{journal}"
    );

    // a re-add short-circuits on the pin — no consent channel asked
    let (outcome, _) = install::add_registry_full(
        &fx.home,
        &reg_ref,
        &tebako_shim::config::AddRegistryOptions::default(),
        install::SigningConsent::Unattended,
        &Fetcher::new(),
    )
    .unwrap();
    assert_eq!(
        outcome,
        tebako_shim::config::AddRegistryOutcome::AlreadyPresent
    );
}

#[test]
fn add_registry_signing_block_mismatched_expectation_is_named() {
    let (fx, _key, fp, reg_ref) = signing_fixture("addreg-tofu-mismatch");
    let expected = "F".repeat(40);
    let err = install::add_registry_full(
        &fx.home,
        &reg_ref,
        &tebako_shim::config::AddRegistryOptions::default(),
        install::SigningConsent::Expect(expected.clone()),
        &Fetcher::new(),
    )
    .unwrap_err();
    assert_eq!(err.code, 72, "{err:?}");
    assert!(err.message.contains(&fp), "{err:?}");
    assert!(err.message.contains(&expected), "{err:?}");
    // nothing pinned, nothing registered
    assert!(!tebako_signer::pin_path(&fx.home, &fp).exists());
    let cfg = tebako_shim::config::load_config(&fx.home).unwrap();
    assert!(cfg.registries.is_empty());
}

#[test]
fn add_registry_signing_block_unattended_is_named() {
    let (fx, _key, fp, reg_ref) = signing_fixture("addreg-tofu-unattended");
    let err = install::add_registry_full(
        &fx.home,
        &reg_ref,
        &tebako_shim::config::AddRegistryOptions::default(),
        install::SigningConsent::Unattended,
        &Fetcher::new(),
    )
    .unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains(&fp), "{err:?}");
    assert!(err.message.contains("--expect-fingerprint"), "{err:?}");
    assert!(!tebako_signer::pin_path(&fx.home, &fp).exists());
    let cfg = tebako_shim::config::load_config(&fx.home).unwrap();
    assert!(cfg.registries.is_empty());
}

#[test]
fn add_registry_signing_block_already_trusted_needs_no_consent() {
    let (fx, key, fp, reg_ref) = signing_fixture("addreg-tofu-trusted");
    // the keyring leg: imported keys short-circuit the gate entirely
    tebako_signer::register_trusted(&fx.home, &key.public_key).unwrap();
    let (outcome, _) = install::add_registry_full(
        &fx.home,
        &reg_ref,
        &tebako_shim::config::AddRegistryOptions::default(),
        install::SigningConsent::Unattended,
        &Fetcher::new(),
    )
    .unwrap();
    assert_eq!(outcome, tebako_shim::config::AddRegistryOutcome::Added);
    // no pin — the key was trusted another way; the book still records
    assert!(!tebako_signer::pin_path(&fx.home, &fp).exists());
    let cfg = tebako_shim::config::load_config(&fx.home).unwrap();
    assert_eq!(
        cfg.registries[0].signing_fingerprint.as_deref(),
        Some(fp.as_str())
    );
    // no pin event on the journal
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap_or_default();
    assert!(!journal.contains("event=registry-key-pinned"), "{journal}");
}

#[test]
fn add_registry_signing_block_self_inconsistent_is_named() {
    let fx = Fixture::new("addreg-tofu-torn");
    let key = tebako_signer::press_local_key(&fx.home).unwrap();
    let wrong_fp = "0".repeat(40);
    let payload_ref = fx.payload("app-1.0.tfs", b"app-bytes");
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &signing_registry_yaml(&key, &payload_ref, &wrong_fp),
    );
    let err = install::add_registry_full(
        &fx.home,
        &reg_ref,
        &tebako_shim::config::AddRegistryOptions::default(),
        install::SigningConsent::Unattended,
        &Fetcher::new(),
    )
    .unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(
        err.message.contains("self-description is inconsistent"),
        "{err:?}"
    );
    assert!(err.message.contains(&wrong_fp), "{err:?}");
    let cfg = tebako_shim::config::load_config(&fx.home).unwrap();
    assert!(cfg.registries.is_empty());
}

// ---------------------------------------------------------------------
// tebako setup — the official seed (spec 37 §6)
// ---------------------------------------------------------------------

/// A mock transport answering the official registry's GitHub
/// contents-API hop + raw download (the ref is fixed by the seed, so
/// the URLs are too).
fn official_seed_fetcher(registry_yaml: &str) -> Fetcher<MockTransport> {
    let contents = r#"{"name":"tpkg-registry.yaml","download_url":"https://raw.example/tebako-packages/registry/HEAD/tpkg-registry.yaml"}"#;
    let t = MockTransport::new()
        .with(
            "https://api.github.com/repos/tebako-packages/registry/contents/tpkg-registry.yaml",
            contents.as_bytes(),
        )
        .with(
            "https://raw.example/tebako-packages/registry/HEAD/tpkg-registry.yaml",
            registry_yaml.as_bytes(),
        );
    // tebako#980: an anonymous default-branch read rides the git
    // transport now — the seam serves the same bytes without a clone.
    let yaml = registry_yaml.to_string();
    Fetcher::with_transport(t).with_git_reader(move |_, _, _| Ok(yaml.clone().into_bytes()))
}

#[test]
fn setup_seeds_the_official_registry_and_primes_the_cache() {
    let fx = Fixture::new("seedofficial");
    let registry_yaml = "schema_version: 1\npayloads: []\n";
    let fetcher = official_seed_fetcher(registry_yaml);

    let (outcome, _) = install::seed_official_registry_with(&fx.home, &fetcher).unwrap();
    assert_eq!(outcome, tebako_shim::config::AddRegistryOutcome::Added);

    // the seeded entry: the official ref, aliased, the default
    let rows = install::list_registries(&fx.home).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].reference, "tfs:github:tebako-packages/registry");
    assert_eq!(rows[0].alias.as_deref(), Some("official"));
    assert!(rows[0].default);
    assert!(!rows[0].require_signed);

    // the dispatch cache is primed with the fetched bytes
    let cached = fx.home.join("registries").join(format!(
        "{}.yaml",
        sha256_hex(b"tfs:github:tebako-packages/registry")
    ));
    assert_eq!(fs::read_to_string(&cached).unwrap(), registry_yaml);

    // idempotent: a second setup reports AlreadyPresent, changes nothing
    let (outcome, _) = install::seed_official_registry_with(&fx.home, &fetcher).unwrap();
    assert_eq!(
        outcome,
        tebako_shim::config::AddRegistryOutcome::AlreadyPresent
    );
    assert_eq!(install::list_registries(&fx.home).unwrap().len(), 1);
}

#[test]
fn setup_refuses_to_seed_a_second_default() {
    let fx = Fixture::new("seeddefault");
    // a pre-existing book whose entry is already the default
    let payload_ref = fx.payload("app-1.0.tfs", b"app-bytes");
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &registry_yaml("app", "1.0", &payload_ref, Some("1.0")),
    );
    let opts = tebako_shim::config::AddRegistryOptions {
        name: Some("mine".to_string()),
        require_signed: false,
        default: true,
        ..tebako_shim::config::AddRegistryOptions::default()
    };
    install::add_registry_opts(
        &fx.home,
        &reg_ref,
        &opts,
        install::SigningConsent::Unattended,
    )
    .unwrap();

    let fetcher = official_seed_fetcher("schema_version: 1\npayloads: []\n");
    let err = install::seed_official_registry_with(&fx.home, &fetcher).unwrap_err();
    assert!(err.message.contains("DuplicateDefaultRegistry"), "{err:?}");
    // fail-closed: the official entry was NOT written alongside
    let rows = install::list_registries(&fx.home).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].alias.as_deref(), Some("mine"));
}

#[test]
fn update_registries_refreshes_and_reports() {
    let fx = Fixture::new("updateregs");
    // a file:// registry: reported as local, nothing to cache
    let payload_ref = fx.payload("app-1.0.tfs", b"app-bytes");
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &registry_yaml("app", "1.0", &payload_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    let out = install::update_registries(&fx.home).unwrap();
    assert_eq!(out.local, vec![reg_ref.clone()]);
    assert!(out.refreshed.is_empty());
    assert!(out.failed.is_empty());

    // a remote registry whose fetch fails lands in `failed`, not a hard
    // error of the whole run (mock transport: no answers, every GET 404s)
    fs::write(
        fx.home.join("config.yaml"),
        format!("registries:\n  - {reg_ref}\n  - tfs:github:o/unreachable\n"),
    )
    .unwrap();
    let fetcher = Fetcher::with_transport(MockTransport::new());
    let out = install::update_registries_with(&fx.home, &fetcher).unwrap();
    assert_eq!(out.local, vec![reg_ref.clone()]);
    assert_eq!(out.failed.len(), 1);
    assert_eq!(out.failed[0].0, "tfs:github:o/unreachable");
}

// ---------------------------------------------------------------------
// the nickname resolution matrix (spec 16 §3.3)
// ---------------------------------------------------------------------

#[test]
fn install_nickname_without_registries_is_a_named_error_with_the_hint() {
    let fx = Fixture::new("nick0");
    let err = install::install(&fx.home, "metanorma", None, Some(&fx.shim_binary)).unwrap_err();
    assert!(
        err.message
            .contains("no registered registry carries a payload named 'metanorma'"),
        "{err:?}"
    );
    assert!(err.message.contains("(none)"), "{err:?}");
    assert!(err.message.contains("tebako add-registry <ref>"), "{err:?}");
}

#[test]
fn install_nickname_unknown_in_registered_registries_lists_them() {
    let fx = Fixture::new("nick1");
    let payload_ref = fx.payload("app-1.0.tfs", b"app-bytes");
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &registry_yaml("app", "1.0", &payload_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    let err = install::install(&fx.home, "metanorma", None, Some(&fx.shim_binary)).unwrap_err();
    assert!(
        err.message
            .contains("no registered registry carries a payload named 'metanorma'"),
        "{err:?}"
    );
    assert!(err.message.contains(&reg_ref), "{err:?}");
}

#[test]
fn install_nickname_ambiguous_is_a_named_error_listing_the_registries() {
    let fx = Fixture::new("nick2");
    let payload_ref = fx.payload("app-1.0.tfs", b"app-bytes");
    let reg_a = fx.registry(
        "a.yaml",
        &registry_yaml("app", "1.0", &payload_ref, Some("1.0")),
    );
    let reg_b = fx.registry(
        "b.yaml",
        &registry_yaml("app", "1.0", &payload_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &reg_a).unwrap();
    install::add_registry(&fx.home, &reg_b).unwrap();

    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert!(err.message.contains("AmbiguousRegistries"), "{err:?}");
    assert!(
        err.message.contains(&reg_a) && err.message.contains(&reg_b),
        "{err:?}"
    );
}

// ---------------------------------------------------------------------
// spec 37 §3 — the qualified `alias/name` form
// ---------------------------------------------------------------------

#[test]
fn install_qualified_name_scopes_to_the_named_registry() {
    let fx = Fixture::new("nickq");
    let p_a = fx.payload("app-1.0.tfs", b"from-one");
    let p_b = fx.payload("app-2.0.tfs", b"from-two");
    let reg_a = fx.registry("one.yaml", &registry_yaml("app", "1.0", &p_a, Some("1.0")));
    let reg_b = fx.registry("two.yaml", &registry_yaml("app", "2.0", &p_b, Some("2.0")));
    // file:// refs derive no alias — the authored name is the alias.
    let name = |n: &str| tebako_shim::config::AddRegistryOptions {
        name: Some(n.to_string()),
        require_signed: false,
        default: false,
        ..tebako_shim::config::AddRegistryOptions::default()
    };
    install::add_registry_opts(
        &fx.home,
        &reg_a,
        &name("one"),
        install::SigningConsent::Unattended,
    )
    .unwrap();
    install::add_registry_opts(
        &fx.home,
        &reg_b,
        &name("two"),
        install::SigningConsent::Unattended,
    )
    .unwrap();

    // Unscoped, the same name is the ambiguity; scoped, it installs.
    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert!(err.message.contains("AmbiguousRegistries"), "{err:?}");

    let out = install::install(&fx.home, "two/app", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.version, "2.0");
    assert_eq!(fs::read(&out.path).unwrap(), entry_image(b"from-two"));

    let out = install::install(&fx.home, "one/app@1.0", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.version, "1.0");
    assert_eq!(fs::read(&out.path).unwrap(), entry_image(b"from-one"));
}

#[test]
fn install_qualified_name_unknown_alias_is_the_named_error() {
    let fx = Fixture::new("nickqunknown");
    let payload_ref = fx.payload("app-1.0.tfs", b"app-bytes");
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &registry_yaml("app", "1.0", &payload_ref, Some("1.0")),
    );
    let opts = tebako_shim::config::AddRegistryOptions {
        name: Some("mine".to_string()),
        require_signed: false,
        default: false,
        ..tebako_shim::config::AddRegistryOptions::default()
    };
    install::add_registry_opts(
        &fx.home,
        &reg_ref,
        &opts,
        install::SigningConsent::Unattended,
    )
    .unwrap();

    let err = install::install(&fx.home, "nosuch/app", None, Some(&fx.shim_binary)).unwrap_err();
    assert!(err.message.contains("UnknownRegistryAlias"), "{err:?}");
    assert!(err.message.contains("mine"), "{err:?}");
}

#[test]
fn install_qualified_name_scoped_not_found_names_the_registry() {
    let fx = Fixture::new("nickqnotfound");
    let payload_ref = fx.payload("app-1.0.tfs", b"app-bytes");
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &registry_yaml("app", "1.0", &payload_ref, Some("1.0")),
    );
    let opts = tebako_shim::config::AddRegistryOptions {
        name: Some("mine".to_string()),
        require_signed: false,
        default: false,
        ..tebako_shim::config::AddRegistryOptions::default()
    };
    install::add_registry_opts(
        &fx.home,
        &reg_ref,
        &opts,
        install::SigningConsent::Unattended,
    )
    .unwrap();

    let err = install::install(&fx.home, "mine/ghost", None, Some(&fx.shim_binary)).unwrap_err();
    assert!(
        err.message
            .contains("registry 'mine' carries no payload named 'ghost'"),
        "{err:?}"
    );
}

#[test]
fn install_qualified_name_malformed_is_a_usage_error() {
    let fx = Fixture::new("nickqbad");
    let err = install::install(&fx.home, "BAD/app", None, Some(&fx.shim_binary)).unwrap_err();
    assert!(err.message.contains("[a-z][a-z0-9-]*"), "{err:?}");
    let err = install::install(&fx.home, "a/b/c", None, Some(&fx.shim_binary)).unwrap_err();
    assert!(err.message.contains("qualified name"), "{err:?}");
}

// ---------------------------------------------------------------------
// spec 37 §7 — origin binding (upgrade confinement)
// ---------------------------------------------------------------------

/// The two-registry fixture with authored aliases.
fn two_registries(fx: &Fixture, versions: &[(&str, &[u8])]) -> (String, String) {
    let named = |n: &str| tebako_shim::config::AddRegistryOptions {
        name: Some(n.to_string()),
        require_signed: false,
        default: false,
        ..tebako_shim::config::AddRegistryOptions::default()
    };
    let p_a = fx.payload("app-a.tfs", versions[0].1);
    let p_b = fx.payload("app-b.tfs", versions[1].1);
    let reg_a = fx.registry(
        "one.yaml",
        &registry_yaml("app", versions[0].0, &p_a, Some(versions[0].0)),
    );
    let reg_b = fx.registry(
        "two.yaml",
        &registry_yaml("app", versions[1].0, &p_b, Some(versions[1].0)),
    );
    install::add_registry_opts(
        &fx.home,
        &reg_a,
        &named("one"),
        install::SigningConsent::Unattended,
    )
    .unwrap();
    install::add_registry_opts(
        &fx.home,
        &reg_b,
        &named("two"),
        install::SigningConsent::Unattended,
    )
    .unwrap();
    (reg_a, reg_b)
}

#[test]
fn origin_binding_confines_the_bare_install_to_the_origin_registry() {
    let fx = Fixture::new("originconfine");
    let (reg_a, _reg_b) = two_registries(&fx, &[("1.0", b"from-one"), ("9.9", b"from-two")]);

    // Installed through one registry, the entry binds to it.
    let out = install::install(&fx.home, "one/app", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.version, "1.0");
    let cache = tebako_resolve::PayloadCache::with_root(&fx.home);
    assert_eq!(
        cache
            .get("app", "1.0")
            .unwrap()
            .unwrap()
            .registry
            .as_deref(),
        Some(reg_a.as_str())
    );
    assert!(fx.payloads_dir().join("app/1.0.tfs.registry").is_file());

    // The bare form now consults the ORIGIN registry only: no
    // AmbiguousRegistries, and never the other registry's newer row.
    let out = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.version, "1.0");
    assert!(!fx.payloads_dir().join("app/9.9.tfs").exists());
}

#[test]
fn qualified_install_rebinds_the_origin_and_journals_the_switch() {
    let fx = Fixture::new("originrebind");
    let (reg_a, reg_b) = two_registries(&fx, &[("1.0", b"same-bytes"), ("1.0", b"same-bytes")]);

    install::install(&fx.home, "one/app", None, Some(&fx.shim_binary)).unwrap();
    let cache = tebako_resolve::PayloadCache::with_root(&fx.home);
    assert_eq!(
        cache
            .get("app", "1.0")
            .unwrap()
            .unwrap()
            .registry
            .as_deref(),
        Some(reg_a.as_str())
    );

    // The explicit switch: the same bytes vouched by both registries, so
    // the marker rewrites in place and the journal records the rebind.
    install::install(&fx.home, "two/app", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(
        cache
            .get("app", "1.0")
            .unwrap()
            .unwrap()
            .registry
            .as_deref(),
        Some(reg_b.as_str())
    );
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains(&format!(
            "event=origin-rebind name=app version=1.0 from={reg_a} to={reg_b}"
        )),
        "{journal}"
    );
}

#[test]
fn rebind_to_bytes_the_new_registry_does_not_vouch_for_is_refused() {
    let fx = Fixture::new("originmismatch");
    // `?sha256=` pins make each registry's digest assertion explicit.
    let pa = fx.payload("app-a.tfs", b"from-one");
    let pa = format!("{pa}?sha256={}", sha256_hex(&entry_image(b"from-one")));
    let pb = fx.payload("app-b.tfs", b"from-two");
    let pb = format!("{pb}?sha256={}", sha256_hex(&entry_image(b"from-two")));
    let named = |n: &str| tebako_shim::config::AddRegistryOptions {
        name: Some(n.to_string()),
        require_signed: false,
        default: false,
        ..tebako_shim::config::AddRegistryOptions::default()
    };
    let reg_a = fx.registry("one.yaml", &registry_yaml("app", "1.0", &pa, Some("1.0")));
    let reg_b = fx.registry("two.yaml", &registry_yaml("app", "1.0", &pb, Some("1.0")));
    install::add_registry_opts(
        &fx.home,
        &reg_a,
        &named("one"),
        install::SigningConsent::Unattended,
    )
    .unwrap();
    install::add_registry_opts(
        &fx.home,
        &reg_b,
        &named("two"),
        install::SigningConsent::Unattended,
    )
    .unwrap();

    install::install(&fx.home, "one/app", None, Some(&fx.shim_binary)).unwrap();

    // The same name@version under DIFFERENT bytes never rebinds: the
    // cache never overwrites a standing entry, so the switch is the
    // named Sha256Mismatch — and the marker does not move.
    let err = install::install(&fx.home, "two/app", None, Some(&fx.shim_binary)).unwrap_err();
    assert!(err.message.contains("Sha256Mismatch"), "{err:?}");
    let cache = tebako_resolve::PayloadCache::with_root(&fx.home);
    assert_eq!(
        cache
            .get("app", "1.0")
            .unwrap()
            .unwrap()
            .registry
            .as_deref(),
        Some(reg_a.as_str())
    );
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(!journal.contains("event=origin-rebind"), "{journal}");
}

#[test]
fn install_nickname_resolves_default_and_explicit_versions() {
    let fx = Fixture::new("nick3");
    let p10 = fx.payload("app-1.0.tfs", b"v1.0-bytes");
    let p11 = fx.payload("app-1.1.tfs", b"v1.1-bytes");
    let yaml = format!(
        "schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {p10}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n      - version: 1.1\n        platforms: universal\n        release: {{ref: {p11}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n    default: 1.1\n"
    );
    install::add_registry(&fx.home, &fx.registry("tpkg-registry.yaml", &yaml)).unwrap();

    // no @ver → the registry default
    let out = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.version, "1.1");
    assert_eq!(out.status, tebako_resolve::InstallStatus::Installed);
    assert_eq!(fs::read(&out.path).unwrap(), entry_image(b"v1.1-bytes"));
    assert_eq!(out.commands, vec!["app"]);
    assert_eq!(out.shims.len(), 1);
    assert!(out.shims[0].is_symlink() || out.shims[0].is_file());
    // the mirror record + trust anchor exist
    assert!(fx.payloads_dir().join("app/1.1.tfs.sha256").is_file());
    assert!(fx.payloads_dir().join("app/1.1.manifest.yaml").is_file());

    // explicit @ver
    let out = install::install(&fx.home, "app@1.0", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.version, "1.0");
    assert_eq!(fs::read(&out.path).unwrap(), entry_image(b"v1.0-bytes"));

    // reinstall → cache hit, no re-verify
    let out = install::install(&fx.home, "app@1.0", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.status, tebako_resolve::InstallStatus::Hit);

    // unknown version → named error listing the available ones
    let err = install::install(&fx.home, "app@9.9", None, Some(&fx.shim_binary)).unwrap_err();
    assert!(
        err.message.contains("has no version '9.9' of 'app'"),
        "{err:?}"
    );
    assert!(
        err.message.contains("1.0") && err.message.contains("1.1"),
        "{err:?}"
    );
}

#[test]
fn install_nickname_without_default_needs_an_explicit_version() {
    let fx = Fixture::new("nick4");
    let payload_ref = fx.payload("app-1.0.tfs", b"app-bytes");
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &registry_yaml("app", "1.0", &payload_ref, None),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert!(err.message.contains("pins no default for 'app'"), "{err:?}");
    assert!(
        err.message.contains("tebako install app@<version>"),
        "{err:?}"
    );

    let out = install::install(&fx.home, "app@1.0", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.version, "1.0");
}

/// Spec 04 §2's mirrors list (MINOR 10): the primary locator is tried
/// first; when it fails, each mirror afterwards. The row's digest is the
/// only anchor, so a mirror serving the pinned bytes installs exactly as
/// the primary would have.
#[test]
fn install_falls_through_to_a_mirror_that_serves_the_pinned_bytes() {
    let fx = Fixture::new("mirrorfall");
    let good = fx.payload("app-1.0.tfs", b"mirror-bytes");
    let pin = sha256_hex(&entry_image(b"mirror-bytes"));
    let missing = format!(
        "{}?sha256={pin}",
        tebako_http::file_url(&fx.mirror.join("missing-1.0.tfs"))
    );
    let yaml = format!(
        "schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {missing}}}\n        mirrors:\n          - {good}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n    default: 1.0\n"
    );
    install::add_registry(&fx.home, &fx.registry("tpkg-registry.yaml", &yaml)).unwrap();

    let out = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.status, tebako_resolve::InstallStatus::Installed);
    assert_eq!(fs::read(&out.path).unwrap(), entry_image(b"mirror-bytes"));
    // The report names the locator that served — the acceptance's
    // "report naming the mirror used" — and the journal records it.
    let note = out
        .notes
        .iter()
        .find(|n| n.contains("served by its mirror"))
        .unwrap_or_else(|| panic!("no mirror note in {:?}", out.notes));
    assert!(note.contains(&good), "{note}");
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(journal.contains("event=payload-mirror-served"), "{journal}");
    assert!(journal.contains(&good), "{journal}");
}

/// A mirror can only serve the row's bytes: different bytes are the
/// named refusal, never a silent accept, and the error lists every
/// locator that was tried.
#[test]
fn install_refuses_a_mirror_that_serves_different_bytes() {
    let fx = Fixture::new("mirrorwrong");
    let wrong = fx.payload("app-1.0.tfs", b"not-the-pinned-bytes");
    let pin = sha256_hex(&entry_image(b"the-real-bytes"));
    let missing = format!(
        "{}?sha256={pin}",
        tebako_http::file_url(&fx.mirror.join("missing-1.0.tfs"))
    );
    let yaml = format!(
        "schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {missing}}}\n        mirrors:\n          - {wrong}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n    default: 1.0\n"
    );
    install::add_registry(&fx.home, &fx.registry("tpkg-registry.yaml", &yaml)).unwrap();

    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 70, "{err:?}");
    assert!(
        err.message
            .contains("could not be fetched from any of its 2 locators"),
        "{err:?}"
    );
    // nothing entered the store
    assert!(!fx.payloads_dir().join("app/1.0.tfs").is_file());
}

// ---------------------------------------------------------------------
// host-triplet selection (declarative; mock transports for the service leg)
// ---------------------------------------------------------------------

struct MockTransport {
    answers: HashMap<String, Vec<u8>>,
}
impl MockTransport {
    fn new() -> MockTransport {
        MockTransport {
            answers: HashMap::new(),
        }
    }
    fn with_file(mut self, url_path: &str) -> MockTransport {
        let bytes = fs::read(url_path).unwrap();
        self.answers
            .insert(tebako_http::file_url(std::path::Path::new(url_path)), bytes);
        self
    }
    fn with(mut self, url: &str, body: &[u8]) -> MockTransport {
        self.answers.insert(url.to_string(), body.to_vec());
        self
    }
}
impl Transport for MockTransport {
    fn get(&self, url: &str) -> Result<Vec<u8>, tebako_http::FetchError> {
        self.answers
            .get(url)
            .cloned()
            .ok_or_else(|| tebako_http::FetchError::IndexUnavailable(url.to_string()))
    }
}

#[test]
fn per_triplet_selection_fetches_the_host_artifact_with_the_registry_pin() {
    let fx = Fixture::new("triplet");
    let mac_bytes = entry_image(b"mac-payload");
    let registry_path = fx.mirror.join("tpkg-registry.yaml");
    fs::write(
        &registry_path,
        format!(
            "schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms:\n          aarch64-macos:\n            artifact: app-1.0-macos.tfs\n            sha256: {}\n          x86_64-linux-gnu:\n            artifact: app-1.0-linux.tfs\n            sha256: {}\n        release: {{ref: tfs:github:acme/app:1.0}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n    default: 1.0\n",
            sha256_hex(&mac_bytes),
            sha(b'0')
        ),
    )
    .unwrap();
    let api = "https://api.github.com/repos/acme/app/releases/tags/1.0";
    let release = r#"{"assets":[
        {"name":"app-1.0-macos.tfs","browser_download_url":"https://dl/app-1.0-macos.tfs"},
        {"name":"app-1.0-linux.tfs","browser_download_url":"https://dl/app-1.0-linux.tfs"}]}"#;
    let t = MockTransport::new()
        .with_file(registry_path.to_str().unwrap())
        .with(api, release.as_bytes())
        .with("https://dl/app-1.0-macos.tfs", &mac_bytes)
        // served bytes whose digest is NOT the registry's 000…0 pin
        .with(
            "https://dl/app-1.0-linux.tfs",
            &entry_image(b"linux-payload"),
        );
    let fetcher = Fetcher::with_transport(t);

    let reg_ref = tebako_http::file_url(&registry_path);
    install::add_registry_with(&fx.home, &reg_ref, &fetcher).unwrap();

    // a triplet whose registry pin does not match the bytes → sha error,
    // nothing cached (do this first: the version key is host-implicit and
    // the happy-path install below legitimately fills it)
    let err = install::install_with(
        &fx.home,
        "app",
        Some(Platform::X86_64LinuxGnu),
        Some(&fx.shim_binary),
        &fetcher,
    )
    .unwrap_err();
    assert_eq!(err.code, 70, "{err:?}");
    assert!(!fx.payloads_dir().join("app/1.0.tfs").exists());

    // the host triplet picks ITS artifact — declaratively, no adapter magic
    let out = install::install_with(
        &fx.home,
        "app",
        Some(Platform::Aarch64Macos),
        Some(&fx.shim_binary),
        &fetcher,
    )
    .unwrap();
    assert_eq!(fs::read(&out.path).unwrap(), entry_image(b"mac-payload"));
    assert_eq!(out.sha256, sha256_hex(&mac_bytes));

    // a triplet the registry does not publish → the named error
    let err = install::install_with(
        &fx.home,
        "app",
        Some(Platform::X86_64WindowsUcrt),
        Some(&fx.shim_binary),
        &fetcher,
    )
    .unwrap_err();
    assert!(
        err.message
            .contains("is not published for the host triplet x86_64-windows-ucrt"),
        "{err:?}"
    );
    assert!(err.message.contains("aarch64-macos"), "{err:?}");
}

#[test]
fn universal_selection_uses_the_single_tfs_rule() {
    let fx = Fixture::new("universal");
    let registry_path = fx.mirror.join("tpkg-registry.yaml");
    fs::write(
        &registry_path,
        "schema_version: 1\npayloads:\n  - name: tool\n    kind: app\n    versions:\n      - version: 2.0\n        platforms: universal\n        release: {ref: tfs:github:acme/tool:2.0}\n        runtime_requirement: {engine: ruby, constraint: \">= 3.1\"}\n        entrypoints: [tool]\n    default: 2.0\n",
    )
    .unwrap();
    let api = "https://api.github.com/repos/acme/tool/releases/tags/2.0";
    let release = r#"{"assets":[
        {"name":"tool-2.0.tfs","browser_download_url":"https://dl/tool-2.0.tfs"},
        {"name":"notes.txt","browser_download_url":"https://dl/notes.txt"}]}"#;
    let t = MockTransport::new()
        .with_file(registry_path.to_str().unwrap())
        .with(api, release.as_bytes())
        .with("https://dl/tool-2.0.tfs", &entry_image(b"tool-bytes"));
    let fetcher = Fetcher::with_transport(t);
    install::add_registry_with(&fx.home, &tebako_http::file_url(&registry_path), &fetcher).unwrap();

    let out = install::install_with(
        &fx.home,
        "tool",
        Some(Platform::Aarch64Macos),
        Some(&fx.shim_binary),
        &fetcher,
    )
    .unwrap();
    assert_eq!(fs::read(&out.path).unwrap(), entry_image(b"tool-bytes"));
}

#[test]
fn installing_a_runtime_kind_entry_refuses_before_any_download() {
    // tebako#672: a `kind: runtime` registry entry is not payload-store
    // installable — the refusal names the remedy and fires BEFORE any
    // fetch (the mock transport answers NOTHING beyond the registry file,
    // so any download attempt would surface as a fetch error instead).
    // The row's name is NOT its engine (ruby-ng vs ruby): spec 07 §10's
    // engine surface claims a bare token only when the ENGINE resolves
    // (engine_known), so this token still walks the nickname path, where
    // the refusal lives.
    let fx = Fixture::new("runtimekind");
    let registry_path = fx.mirror.join("tpkg-registry.yaml");
    fs::write(
        &registry_path,
        "schema_version: 1\npayloads:\n  - name: ruby-ng\n    kind: runtime\n    engine: ruby\n    versions:\n      - version: 4.0.7-0.17.1\n        platforms: universal\n        release: {ref: tfs:github:acme/ruby:4.0.7-0.17.1}\n    default: 4.0.7-0.17.1\n",
    )
    .unwrap();
    let t = MockTransport::new().with_file(registry_path.to_str().unwrap());
    let fetcher = Fetcher::with_transport(t);
    install::add_registry_with(&fx.home, &tebako_http::file_url(&registry_path), &fetcher).unwrap();

    let err = install::install_with(
        &fx.home,
        "ruby-ng",
        Some(Platform::Aarch64Macos),
        Some(&fx.shim_binary),
        &fetcher,
    )
    .unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("RuntimeKindNotInstallable"), "{err:?}");
    assert!(err.message.contains("kind: runtime"), "{err:?}");
    assert!(err.message.contains("tebako install <app>"), "{err:?}");
    assert!(
        err.message.contains("tebako use --runtime ruby@"),
        "{err:?}"
    );
    // nothing entered the payload store
    assert!(!fx.payloads_dir().join("ruby-ng").exists());
}

#[test]
fn a_registry_carried_engine_name_takes_the_engine_surface() {
    // spec 07 §10: a bare token a registered registry answers with a
    // `kind: runtime` entry (matched on the row's `engine` key) is the
    // ENGINE form of install — never the payload-store refusal of
    // tebako#672. Here the mock serves nothing beyond the registry, so
    // the engine surface's own channel failure (the release index the
    // row names is unreadable) surfaces as the named unavailable class,
    // and nothing enters the payload store.
    let fx = Fixture::new("runtimekind-engine");
    // The engine surface must test its channel failure, not a fixture
    // cache hit: drop the seeded ruby lines.
    let _ = fs::remove_dir_all(fx.home.join("runtimes"));
    let registry_path = fx.mirror.join("tpkg-registry.yaml");
    fs::write(
        &registry_path,
        "schema_version: 1\npayloads:\n  - name: ruby\n    kind: runtime\n    engine: ruby\n    versions:\n      - version: 4.0.7-0.17.1\n        platforms: universal\n        release: {ref: tfs:github:acme/ruby:4.0.7-0.17.1}\n    default: 4.0.7-0.17.1\n",
    )
    .unwrap();
    let t = MockTransport::new().with_file(registry_path.to_str().unwrap());
    let fetcher = Fetcher::with_transport(t);
    install::add_registry_with(&fx.home, &tebako_http::file_url(&registry_path), &fetcher).unwrap();

    let err = install::install_with(
        &fx.home,
        "ruby",
        Some(Platform::Aarch64Macos),
        Some(&fx.shim_binary),
        &fetcher,
    )
    .unwrap_err();
    assert_eq!(err.code, 69, "{err:?}");
    assert!(
        !err.message.contains("RuntimeKindNotInstallable"),
        "the engine surface, not the payload-store refusal: {err:?}"
    );
    assert!(err.message.contains("ruby"), "{err:?}");
    assert!(err.message.contains("4.0.7-0.17.1"), "{err:?}");
    // nothing entered the payload store — runtimes never land there
    assert!(!fx.payloads_dir().join("ruby").exists());
}

/// A ZIP image shaped like a runtime env image: the runtime manifest
/// (spawn surface declared), the layout tip naming the interpreter, and
/// the interpreter file itself. The install path mounts ZIP images
/// through the same reader as any other backend.
fn zip_runtime_image(name: &str, version: &str) -> Vec<u8> {
    let triplet = Platform::host().as_triplet();
    let abi_line = version
        .rsplit_once('.')
        .map(|(line, _)| line)
        .unwrap_or(version);
    let manifest = format!(
        "identity:\n  schema_version: 1\n  kind: runtime\n  name: tebako-runtime-{name}\n  version: \"0.16.9\"\n  producer: {{tool: tebako-runtime-{name}, tool_version: \"0.16.9\"}}\n  created: \"2026-10-21T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  provides:\n    engine: {name}\n    version: \"{version}\"\n    abi_line: \"{abi_line}\"\n    platform: {triplet}\n  built_from:\n    src_sha256: {}\n    patch_set: fixture\n  capabilities:\n    exec: true\n    read: true\n    runtime: true\n  entrypoints:\n    - name: {name}\n      path: /bin/{name}\n",
        "0".repeat(64),
        sha(b'b'),
        sha(b'c'),
    );
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for dir in ["__tpkg__/", "bin/", "lib/", "lib/tebako/"] {
        writer.add_directory(dir, options).unwrap();
    }
    writer
        .start_file("__tpkg__/manifest.yaml", options)
        .unwrap();
    writer.write_all(manifest.as_bytes()).unwrap();
    writer
        .start_file("lib/tebako/layout.yaml", options)
        .unwrap();
    writer
        .write_all(format!("interpreter: /bin/{name}\n").as_bytes())
        .unwrap();
    writer.start_file(format!("bin/{name}"), options).unwrap();
    writer.write_all(b"#!/bin/sh\n").unwrap();
    writer.finish().unwrap().into_inner()
}

#[test]
fn engine_install_seals_a_lazy_runtime_before_reading_its_manifest() {
    // tebako#843: a LAZY_SEEDING runtime entry has no image file until
    // the seal commits (spec 39 §4), while the engine install reads the
    // env image's manifest to learn the spawn surface. The read used to
    // fail with ENOENT and surface as the exit-255 format mismatch with
    // the pair correctly installed. The install now runs the seal pass
    // first: a fresh lazy line installs, the image commits, and the
    // runtime-own claim registers.
    let fx = Fixture::new("engine-lazy");
    // The lazy pair must be the only ruby cache entry the engine form
    // resolves: drop the fixture's seeded ruby lines.
    let _ = fs::remove_dir_all(fx.home.join("runtimes"));
    let platform = tpkg::runtime_store::platform_string();
    let entry_name = format!("ruby-3.3.12-0.16.9-{platform}");
    let entry_dir = fx.home.join("runtimes").join(&entry_name);
    fs::create_dir_all(&entry_dir).unwrap();
    let (exe_name, image_base) =
        tpkg::runtime_store::entry_asset_names(
            &entry_dir,
            "ruby",
            "3.3.12",
            "0.16.9",
            platform,
            tpkg::runtime_store::RuntimeProfile::Full,
        );
    fs::write(entry_dir.join(&exe_name), b"exe").unwrap();
    let origin = fx.dir.join("origin.tfs");
    let bytes = zip_runtime_image("ruby", "3.3.12");
    fs::write(&origin, &bytes).unwrap();
    let blksum = tpkg::lazy::Blksum::from_image_bytes(&bytes);
    let sidecar = blksum.render();
    fs::write(format!("{}.blksum.json", origin.display()), &sidecar).unwrap();
    let seed = tpkg::lazy::LazySeed {
        source: tebako_http::file_url(&origin),
        sha256: blksum.sha256.clone(),
        blksum_sha256: tpkg::lazy::sha256_hex(sidecar.as_bytes()),
        size_bytes: blksum.size_bytes,
        group_count: blksum.group_count(),
    };
    tpkg::lazy::write_descriptor(&entry_dir, &image_base, &seed).unwrap();
    assert!(
        !entry_dir.join(&image_base).exists(),
        "the fixture starts in the LAZY_SEEDING shape: no image file"
    );

    let fetcher = Fetcher::with_transport(MockTransport::new());
    install::install_with(
        &fx.home,
        "ruby",
        Some(Platform::host()),
        Some(&fx.shim_binary),
        &fetcher,
    )
    .unwrap_or_else(|e| panic!("engine install on a fresh lazy line failed: {e:?}"));
    assert!(
        entry_dir.join(&image_base).is_file(),
        "the install's seal committed the image"
    );
    let claims = fs::read_to_string(fx.home.join("shims").join(".runtime-own.yaml")).unwrap();
    assert!(
        claims.contains("ruby"),
        "the runtime-own claim registered: {claims}"
    );
    assert!(
        shim_path(&fx.home, "ruby").symlink_metadata().is_ok(),
        "the shim registered"
    );
}

#[test]
fn a_rows_own_release_ref_names_the_shard_tag_serving_it() {
    // tebako#711 (registry MINOR 6): when a version line unions rows from
    // several per-platform shard tags, the row's additive `release.ref`
    // wins over the version-level ref. Here the macos row rides the
    // `1.0-macos-shard` tag (the version-level tag's asset list does not
    // even carry the mac artifact — success proves the shard tag was
    // fetched), while the linux row carries none and resolves through
    // the version-level tag.
    let fx = Fixture::new("rowref");
    let mac_bytes = entry_image(b"mac-shard-payload");
    let linux_bytes = entry_image(b"linux-payload");
    let registry_path = fx.mirror.join("tpkg-registry.yaml");
    fs::write(
        &registry_path,
        format!(
            "schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms:\n          aarch64-macos:\n            artifact: app-1.0-macos.tfs\n            sha256: {}\n            release: {{ref: tfs:github:acme/app:1.0-macos-shard}}\n          x86_64-linux-gnu:\n            artifact: app-1.0-linux.tfs\n            sha256: {}\n        release: {{ref: tfs:github:acme/app:1.0}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n    default: 1.0\n",
            sha256_hex(&mac_bytes),
            sha256_hex(&linux_bytes)
        ),
    )
    .unwrap();
    let shard_api = "https://api.github.com/repos/acme/app/releases/tags/1.0-macos-shard";
    let shard_release = r#"{"assets":[
        {"name":"app-1.0-macos.tfs","browser_download_url":"https://dl/shard/app-1.0-macos.tfs"}]}"#;
    let version_api = "https://api.github.com/repos/acme/app/releases/tags/1.0";
    let version_release = r#"{"assets":[
        {"name":"app-1.0-linux.tfs","browser_download_url":"https://dl/app-1.0-linux.tfs"}]}"#;
    let t = MockTransport::new()
        .with_file(registry_path.to_str().unwrap())
        .with(shard_api, shard_release.as_bytes())
        .with("https://dl/shard/app-1.0-macos.tfs", &mac_bytes)
        .with(version_api, version_release.as_bytes())
        .with("https://dl/app-1.0-linux.tfs", &linux_bytes);
    let fetcher = Fetcher::with_transport(t);
    let reg_ref = tebako_http::file_url(&registry_path);

    // The store's version key is host-implicit (one host per machine),
    // so each host leg gets its own home; the registry fixture is shared.
    let mac = Fixture::new("rowref-mac");
    install::add_registry_with(&mac.home, &reg_ref, &fetcher).unwrap();
    let out = install::install_with(
        &mac.home,
        "app",
        Some(Platform::Aarch64Macos),
        Some(&mac.shim_binary),
        &fetcher,
    )
    .unwrap();
    assert_eq!(
        fs::read(&out.path).unwrap(),
        entry_image(b"mac-shard-payload")
    );

    let lin = Fixture::new("rowref-lin");
    install::add_registry_with(&lin.home, &reg_ref, &fetcher).unwrap();
    let out = install::install_with(
        &lin.home,
        "app",
        Some(Platform::X86_64LinuxGnu),
        Some(&lin.shim_binary),
        &fetcher,
    )
    .unwrap();
    assert_eq!(fs::read(&out.path).unwrap(), entry_image(b"linux-payload"));
}

// ---------------------------------------------------------------------
// the ref form
// ---------------------------------------------------------------------

/// A mountable payload image (zip) holding the zero-runtime entry the
/// synthesized mirror guesses (`/<name>`) — ref/service-form installs
/// carry no runtime_requirement, so install materializes the entry.
fn zip_image_with_entry(name: &str) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    writer.start_file(name, options).unwrap();
    writer.write_all(b"#!/bin/sh\n").unwrap();
    writer.finish().unwrap().into_inner()
}

#[test]
fn install_pinned_file_reference_is_content_addressed() {
    let fx = Fixture::new("reffile");
    let image = zip_image_with_entry("app");
    let payload_ref = fx.payload("app.tfs", &image);
    let pin = sha256_hex(&image);
    let out = install::install(
        &fx.home,
        &format!("{payload_ref}?sha256={pin}"),
        None,
        Some(&fx.shim_binary),
    )
    .unwrap();
    assert_eq!(out.name, "app");
    assert_eq!(out.version, pin);
    assert!(out.path.ends_with(format!("payloads/app/{pin}.tfs")));
    // the fallback synthesized a single shim named after the payload
    assert_eq!(out.commands, vec!["app"]);
    // …and materialized the zero-runtime entry into the store tree
    assert!(
        fx.payloads_dir()
            .join(format!("app/{pin}.tree/app"))
            .is_file(),
        "the zero-runtime entry lands in the store tree"
    );

    // a wrong pin → the named sha error, nothing cached
    let err = install::install(
        &fx.home,
        &format!("{payload_ref}?sha256={}", sha(b'0')),
        None,
        Some(&fx.shim_binary),
    )
    .unwrap_err();
    assert_eq!(err.code, 70, "{err:?}");

    // unpinned verbatim refs carry no version — a named error, never a guess
    let err = install::install(&fx.home, &payload_ref, None, Some(&fx.shim_binary)).unwrap_err();
    assert!(err.message.contains("carries no version"), "{err:?}");
}

#[test]
fn install_service_reference_via_the_release_api() {
    let fx = Fixture::new("refsvc");
    let api = "https://api.github.com/repos/acme/tool/releases/tags/1.0";
    let release = r#"{"assets":[
        {"name":"tool-1.0-linux.tfs","browser_download_url":"https://dl/linux.tfs"},
        {"name":"tool-1.0-macos.tfs","browser_download_url":"https://dl/macos.tfs"}]}"#;
    let mac_img = zip_image_with_entry("tool");
    let t = MockTransport::new()
        .with(api, release.as_bytes())
        .with("https://dl/macos.tfs", &mac_img);
    let fetcher = Fetcher::with_transport(t);

    // multi-artifact without # → AmbiguousAssets naming every candidate
    let err = install::install_with(
        &fx.home,
        "tfs:github:acme/tool:1.0",
        None,
        Some(&fx.shim_binary),
        &fetcher,
    )
    .unwrap_err();
    assert!(
        err.message.contains("tool-1.0-linux.tfs") && err.message.contains("tool-1.0-macos.tfs"),
        "{err:?}"
    );

    // with # → exactly that asset
    let out = install::install_with(
        &fx.home,
        "tfs:github:acme/tool:1.0#tool-1.0-macos.tfs",
        None,
        Some(&fx.shim_binary),
        &fetcher,
    )
    .unwrap();
    assert_eq!(out.name, "tool");
    assert_eq!(out.version, "1.0");
    assert_eq!(fs::read(&out.path).unwrap(), mac_img);
}

// ---------------------------------------------------------------------
// signatures (spec 09)
// ---------------------------------------------------------------------

fn signed_fixture(tag: &str) -> (Fixture, String, String, Vec<u8>, String) {
    let fx = Fixture::new(tag);
    let key = tebako_signer::press_local_key(&fx.home).unwrap();
    let payload_ref = fx.payload("app-1.0.tfs", b"signed-bytes");
    let asc = tebako_signer::sign_detached(
        &entry_image(b"signed-bytes"),
        &key.secret_key,
        &key.fingerprint,
    )
    .unwrap();
    let asc_ref = fx.payload("app-1.0.tfs.asc", &asc);
    let keyid = tebako_signer::hex_lower(&key.keyid);
    (fx, payload_ref, asc_ref, key.public_key.clone(), keyid)
}

fn signed_registry(payload_ref: &str, asc_ref: &str, keyid: &str) -> String {
    format!(
        "schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {payload_ref}}}\n        signature: {{keyid: \"{keyid}\", asc: \"{asc_ref}\"}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n    default: 1.0\n"
    )
}

#[test]
fn signed_entry_verifies_against_the_trusted_keyring() {
    let (fx, payload_ref, asc_ref, public_key, keyid) = signed_fixture("sig1");
    tebako_signer::register_trusted(&fx.home, &public_key).unwrap();
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &signed_registry(&payload_ref, &asc_ref, &keyid),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    let out = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.signer.as_deref(), Some(keyid.as_str()));
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=payload-signature-trusted"),
        "{journal}"
    );
}

#[test]
fn untrusted_signer_is_the_named_trust_error_and_caches_nothing() {
    let (fx, payload_ref, asc_ref, _public_key, keyid) = signed_fixture("sig2");
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &signed_registry(&payload_ref, &asc_ref, &keyid),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    // spec 09 §10: the unknown signer is looked up on the trust-anchor
    // channel first — point it at an empty LOCAL directory (never the
    // network); a key it does not serve is the named KeyRetrieval
    // failure (72).
    let anchor = fx.home.join("anchor-empty");
    fs::create_dir_all(&anchor).unwrap();
    let old_anchor = std::env::var("TEBAKO_ANCHOR_BASE").ok();
    std::env::set_var("TEBAKO_ANCHOR_BASE", tebako_http::file_url(&anchor));
    let result = install::install(&fx.home, "app", None, Some(&fx.shim_binary));
    match &old_anchor {
        Some(v) => std::env::set_var("TEBAKO_ANCHOR_BASE", v),
        None => std::env::remove_var("TEBAKO_ANCHOR_BASE"),
    }
    let err = result.unwrap_err();
    assert_eq!(err.code, 72, "{err:?}");
    assert!(
        err.message.contains("trust-anchor channel"),
        "the retrieval failure names the channel: {err:?}"
    );
    assert!(
        err.message.contains(&keyid),
        "the untrusted signer is named: {err:?}"
    );
    assert!(
        err.message.contains("tebako keys import"),
        "the manual path is named: {err:?}"
    );
    assert!(!fx.payloads_dir().join("app/1.0.tfs").exists());
}

#[test]
fn invalid_signature_is_the_named_signature_error() {
    let (fx, payload_ref, _asc_ref, public_key, keyid) = signed_fixture("sig3");
    tebako_signer::register_trusted(&fx.home, &public_key).unwrap();
    // sign DIFFERENT bytes than the payload carries
    let key = tebako_signer::press_local_key(&fx.home).unwrap();
    let bad_asc =
        tebako_signer::sign_detached(b"other-bytes", &key.secret_key, &key.fingerprint).unwrap();
    let bad_asc_ref = fx.payload("bad.asc", &bad_asc);
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &signed_registry(&payload_ref, &bad_asc_ref, &keyid),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 71, "{err:?}");
    assert!(!fx.payloads_dir().join("app/1.0.tfs").exists());
}

#[test]
fn unsigned_entry_installs_with_the_legacy_warn_and_journal_line() {
    let fx = Fixture::new("sig4");
    let payload_ref = fx.payload("app-1.0.tfs", b"plain-bytes");
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &registry_yaml("app", "1.0", &payload_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    let out = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.signer, None);
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=legacy-unsigned-accepted"),
        "{journal}"
    );
    assert!(journal.contains("event=payload-installed"), "{journal}");
}

// ---------------------------------------------------------------------
// subkeyed signers (the release-key shape): the pin names the PRIMARY
// ---------------------------------------------------------------------

/// The release-key shape as a checked-in fixture: a certify-only Ed25519
/// primary with a signing Ed25519 subkey (spec 09 §9 — the signature
/// issues from the subkey, the registry pins the primary). librnp's own
/// keygen cannot mint a certify-only primary (allows_sign stays true), so
/// the fixture was minted with gpg; the regeneration recipe lives beside
/// it in tebako-signer's tests/fixtures/README.md.
const SUBKEYED_SECRET: &str =
    include_str!("../../tebako-signer/tests/fixtures/subkeyed-release-shape.key.asc");
const SUBKEYED_PUBLIC: &str =
    include_str!("../../tebako-signer/tests/fixtures/subkeyed-release-shape.pub.asc");
const SUBKEYED_PRIMARY_FP: &str = "58CF65380FB5C5A8FA7239DD50849A8E5658E47A";
const SUBKEYED_SUBKEY_KEYID: &str = "2d6df607dfc5aad5";

fn low16(fp: &str) -> String {
    tebako_signer::hex_lower(&tebako_signer::keyid_bytes_from_fingerprint(fp).unwrap())
}

#[test]
fn subkeyed_signer_verifies_against_the_primary_pin() {
    let fx = Fixture::new("sig5");
    let payload_ref = fx.payload("app-1.0.tfs", b"signed-bytes");
    let asc = tebako_signer::sign_detached(
        &entry_image(b"signed-bytes"),
        SUBKEYED_SECRET.as_bytes(),
        SUBKEYED_PRIMARY_FP,
    )
    .unwrap();
    let issuer_keyid = low16(&tebako_signer::signature_issuer_fingerprint(&asc).unwrap());
    assert_eq!(
        issuer_keyid, SUBKEYED_SUBKEY_KEYID,
        "the signature must issue from the subkey"
    );
    let primary_keyid = low16(SUBKEYED_PRIMARY_FP);
    let asc_ref = fx.payload("app-1.0.tfs.asc", &asc);
    tebako_signer::register_trusted(&fx.home, SUBKEYED_PUBLIC.as_bytes()).unwrap();
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &signed_registry(&payload_ref, &asc_ref, &primary_keyid),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    let out = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    // The outcome reports the verified ISSUER (the fact); the pin named
    // the primary (the identity) and matched through the resolution.
    assert_eq!(out.signer.as_deref(), Some(issuer_keyid.as_str()));
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=payload-signature-trusted"),
        "{journal}"
    );
}

#[test]
fn pin_naming_another_primary_is_the_named_mismatch() {
    let fx = Fixture::new("sig6");
    let payload_ref = fx.payload("app-1.0.tfs", b"signed-bytes");
    let asc = tebako_signer::sign_detached(
        &entry_image(b"signed-bytes"),
        SUBKEYED_SECRET.as_bytes(),
        SUBKEYED_PRIMARY_FP,
    )
    .unwrap();
    let asc_ref = fx.payload("app-1.0.tfs.asc", &asc);
    tebako_signer::register_trusted(&fx.home, SUBKEYED_PUBLIC.as_bytes()).unwrap();
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &signed_registry(&payload_ref, &asc_ref, "0123456789abcdef"),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 72, "{err:?}");
    assert!(err.message.contains("registry pins"), "{err:?}");
    assert!(err.message.contains("the signer key changed"), "{err:?}");
    assert!(!fx.payloads_dir().join("app/1.0.tfs").exists());
}

// ---------------------------------------------------------------------
// hybrid signing (spec 09 §5b): the declared-arms rule at the install
// policy point
// ---------------------------------------------------------------------

fn hybrid_registry(
    payload_ref: &str,
    asc_ref: &str,
    keyid: &str,
    pqc_asc_ref: &str,
    pqc_keyid: &str,
) -> String {
    format!(
        "schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {payload_ref}}}\n        signature: {{keyid: \"{keyid}\", asc: \"{asc_ref}\"}}\n        pqc_signature: {{keyid: \"{pqc_keyid}\", asc: \"{pqc_asc_ref}\"}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n    default: 1.0\n"
    )
}

/// A dual-mode key signs both arms over the same payload bytes: the
/// classical arm from the Ed25519 subkey, the PQC arm from the composite
/// ML-DSA-65+Ed25519 subkey (spec 09 §5b).
fn hybrid_fixture(
    tag: &str,
) -> (
    Fixture,
    String,
    Vec<u8>,
    Vec<u8>,
    tebako_signer::pqc::DualModeKeyResult,
) {
    let fx = Fixture::new(tag);
    let dm = tebako_signer::pqc::generate_dual_mode_key(
        "tebako-cli install hybrid test <install-hybrid@tebako.invalid>",
    )
    .expect("mint a dual-mode key");
    tebako_signer::register_trusted(&fx.home, &dm.public_key).unwrap();
    let data = entry_image(b"hybrid-bytes");
    let payload_ref = fx.payload("app-1.0.tfs", b"hybrid-bytes");
    let asc = tebako_signer::sign_detached(&data, &dm.secret_key, &dm.primary_fingerprint).unwrap();
    let pqc = tebako_signer::sign_detached(&data, &dm.secret_key, &dm.pqc_sub_fingerprint).unwrap();
    (fx, payload_ref, asc, pqc, dm)
}

#[test]
fn hybrid_entry_verifies_both_declared_arms_and_journals_both_keyids() {
    let (fx, payload_ref, asc, pqc, dm) = hybrid_fixture("hyb1");
    let primary = low16(&dm.primary_fingerprint);
    let asc_ref = fx.payload("app-1.0.tfs.asc", &asc);
    let pqc_ref = fx.payload("app-1.0.tfs.pqc.asc", &pqc);
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &hybrid_registry(&payload_ref, &asc_ref, &primary, &pqc_ref, &primary),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    let out = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    let classical_issuer = low16(&tebako_signer::signature_issuer_fingerprint(&asc).unwrap());
    let pqc_issuer = low16(&tebako_signer::signature_issuer_fingerprint(&pqc).unwrap());
    assert_ne!(
        classical_issuer, pqc_issuer,
        "each arm names its own issuer"
    );
    assert_eq!(out.signer.as_deref(), Some(pqc_issuer.as_str()));
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains(&format!("arm=classical signer={classical_issuer}")),
        "{journal}"
    );
    assert!(
        journal.contains(&format!("arm=pqc signer={pqc_issuer}")),
        "{journal}"
    );
}

#[test]
fn declared_pqc_arm_with_a_missing_pqc_asc_fails_named() {
    let (fx, payload_ref, asc, _pqc, dm) = hybrid_fixture("hyb2");
    let primary = low16(&dm.primary_fingerprint);
    let asc_ref = fx.payload("app-1.0.tfs.asc", &asc);
    // The declared `.pqc.asc` is never written to the mirror.
    let pqc_ref = tebako_http::file_url(&fx.mirror.join("app-1.0.tfs.pqc.asc"));
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &hybrid_registry(&payload_ref, &asc_ref, &primary, &pqc_ref, &primary),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 71, "{err:?}");
    assert!(err.message.contains("pqc"), "{err:?}");
    assert!(err.message.contains("declared arm is missing"), "{err:?}");
    assert!(!fx.payloads_dir().join("app/1.0.tfs").exists());
}

#[test]
fn tampered_pqc_signature_fails_named() {
    let (fx, payload_ref, asc, _pqc, dm) = hybrid_fixture("hyb3");
    let primary = low16(&dm.primary_fingerprint);
    let asc_ref = fx.payload("app-1.0.tfs.asc", &asc);
    // A valid-looking pqc signature over DIFFERENT bytes: the key is
    // trusted, the arm does not authenticate the payload.
    let forged =
        tebako_signer::sign_detached(b"different-bytes", &dm.secret_key, &dm.pqc_sub_fingerprint)
            .unwrap();
    let pqc_ref = fx.payload("app-1.0.tfs.pqc.asc", &forged);
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &hybrid_registry(&payload_ref, &asc_ref, &primary, &pqc_ref, &primary),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 71, "{err:?}");
    assert!(err.message.contains("pqc arm"), "{err:?}");
    assert!(!fx.payloads_dir().join("app/1.0.tfs").exists());
}

#[test]
fn pqc_pin_naming_another_primary_is_the_named_mismatch() {
    let (fx, payload_ref, asc, pqc, dm) = hybrid_fixture("hyb4");
    let primary = low16(&dm.primary_fingerprint);
    let asc_ref = fx.payload("app-1.0.tfs.asc", &asc);
    let pqc_ref = fx.payload("app-1.0.tfs.pqc.asc", &pqc);
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &hybrid_registry(
            &payload_ref,
            &asc_ref,
            &primary,
            &pqc_ref,
            "0123456789abcdef",
        ),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 72, "{err:?}");
    assert!(err.message.contains("registry pins"), "{err:?}");
    assert!(err.message.contains("pqc arm"), "{err:?}");
    assert!(err.message.contains("the signer key changed"), "{err:?}");
    assert!(!fx.payloads_dir().join("app/1.0.tfs").exists());
}

#[test]
fn classical_only_row_on_a_dual_mode_key_behaves_as_before() {
    let (fx, payload_ref, asc, _pqc, dm) = hybrid_fixture("hyb5");
    let primary = low16(&dm.primary_fingerprint);
    let asc_ref = fx.payload("app-1.0.tfs.asc", &asc);
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &signed_registry(&payload_ref, &asc_ref, &primary),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    let out = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    let classical_issuer = low16(&tebako_signer::signature_issuer_fingerprint(&asc).unwrap());
    assert_eq!(out.signer.as_deref(), Some(classical_issuer.as_str()));
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=payload-signature-trusted origin="),
        "{journal}"
    );
    assert!(
        journal.contains(&format!("signer={classical_issuer}")),
        "{journal}"
    );
    assert!(!journal.contains("arm=pqc"), "{journal}");
}

#[test]
fn embedded_root_fingerprint_matches_the_signer_const() {
    // The ceremony record: the bootstrap's literals are the signer's v6
    // anchor and its predecessor list (the bootstrap keeps its own
    // literals — it builds without tebako-signer when openpgp-verify is
    // off; the two are one record and must never drift).
    assert_eq!(
        tebako_bootstrap::EMBEDDED_ROOT_FINGERPRINT,
        tebako_signer::V6_ROOT_FINGERPRINT
    );
    assert_eq!(
        tebako_bootstrap::EMBEDDED_PREDECESSOR_ROOT_FINGERPRINTS,
        [tebako_signer::V4_ROOT_FINGERPRINT].as_slice()
    );
    // The signer's set IN EFFECT is the record where the build can read
    // the v6 anchor, and the classical root alone where it cannot. (The
    // bootstrap carries no probe: it trusts the whole record, and a key
    // a build cannot parse never matches a signer.)
    let v6_readable = tebako_signer::root_fingerprint() == tebako_signer::V6_ROOT_FINGERPRINT;
    assert_eq!(
        tebako_signer::predecessor_roots()
            .iter()
            .any(|(fp, _)| *fp == tebako_signer::V4_ROOT_FINGERPRINT),
        v6_readable
    );
}

// ---------------------------------------------------------------------
// the embedded manifest (tier 1, authoritative)
// ---------------------------------------------------------------------

/// The merkle root of the fixture payload tree. The hash covers the tree
/// EXCLUDING `__tpkg__/` (the digest fixed-point rule), which is why a
/// fixture may rewrite its manifest after the tree is fixed: the value is
/// independent of the manifest's own bytes.
fn fixture_tree_hash() -> String {
    tree_hash_of(&[("app/bin/app", b"#!/bin/sh\n".as_slice())])
}

/// The merkle root of an arbitrary fixture tree: a unique scratch dir per
/// call (the test binary is threaded, so a shared path would race between
/// deletions), hashed the way `mkimage` hashes a payload — paths relative
/// to the root, no `__tpkg__/`.
fn tree_hash_of(entries: &[(&str, &[u8])]) -> String {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "tebako-cli-fixture-tree-{}-{n}",
        std::process::id()
    ));
    let src = dir.join("tree");
    let _ = fs::remove_dir_all(&dir);
    for (path, bytes) in entries {
        let dest = src.join(path);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, bytes).unwrap();
    }
    let digest = tpkg::tree_digest(&tpkg::merkle_host::HostTree::new(&src)).unwrap();
    let rendered = tpkg::render_tree_hash(&digest);
    let _ = fs::remove_dir_all(&dir);
    rendered
}

/// Replace whatever `tree_hash:` the fixture wrote with the tree's real
/// root — the install path refuses a manifest that disagrees with its own
/// image (tebako#916 defect 3), so fixtures must not lie either.
fn restamp_tree_hash(manifest_yaml: &str, real: &str) -> String {
    let mut out = String::with_capacity(manifest_yaml.len());
    for line in manifest_yaml.lines() {
        if line.trim_start().starts_with("tree_hash:") {
            let indent = &line[..line.len() - line.trim_start().len()];
            out.push_str(&format!("{indent}tree_hash: \"{real}\"\n"));
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn zip_image_with_manifest(manifest_yaml: &str) -> Vec<u8> {
    let stamped = restamp_tree_hash(manifest_yaml, &fixture_tree_hash());
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    writer
        .start_file("__tpkg__/manifest.yaml", options)
        .unwrap();
    writer.write_all(stamped.as_bytes()).unwrap();
    // Explicit directory entries: the tree walk over an archive sees only
    // what the archive records, so a directory the writer never adds is a
    // directory the merkle root cannot contain (and the stamped hash, which
    // comes from a real tree, would disagree).
    writer.add_directory("app/", options).unwrap();
    writer.add_directory("app/bin/", options).unwrap();
    writer.start_file("app/bin/app", options).unwrap();
    writer.write_all(b"#!/bin/sh\n").unwrap();
    writer.finish().unwrap().into_inner()
}

fn embedded_manifest_yaml(name: &str, version: &str) -> String {
    format!(
        "identity:\n  schema_version: 1\n  kind: app\n  name: {name}\n  version: {version}\n  producer: {{tool: tebako, tool_version: 0.15.9}}\n  created: \"2026-07-26T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  entrypoints:\n    - name: {name}\n      path: /app/bin/{name}\n      runtime_requirement: {{engine: ruby, constraint: \">= 3.3, < 5.0\"}}\n  platforms: universal\n  capabilities: {{exec: true, read: true}}\n",
        "0".repeat(64),
        sha(b'b')
    )
}

/// A home-layout toolkit manifest (the openjdk shape): the payload root
/// IS a runtime home — `annotations.java_home` — and the executable
/// probes its data files relative to its own real path.
fn toolkit_home_manifest_yaml(name: &str, exe: &str, version: &str) -> String {
    format!(
        "identity:\n  schema_version: 1\n  kind: toolkit\n  name: {name}\n  version: \"{version}\"\n  producer: {{tool: tebako, tool_version: 0.15.9}}\n  created: \"2026-07-26T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\n  annotations: {{java_home: \"/\"}}\nprovides:\n  executables:\n    - {{name: {exe}, path: /bin/{exe}, version: \"{version}\"}}\n  platforms: universal\n  capabilities: {{exec: true, read: true}}\n",
        "0".repeat(64),
        sha(b'b')
    )
}

/// A zip image in the home layout: the manifest, the executable at
/// bin/<exe>, and a load-bearing data file at lib/jvm.cfg (the exec
/// closure never sees it — only whole-tree extraction carries it).
/// Directory entries are EXPLICIT (add_directory): the zip backend
/// mirrors the C++ iterator's explicit-only semantics and never
/// synthesizes implicit parents.
fn zip_image_with_home(name: &str, exe: &str, version: &str) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for dir in ["__tpkg__/", "bin/", "lib/"] {
        writer.add_directory(dir, options).unwrap();
    }
    writer
        .start_file("__tpkg__/manifest.yaml", options)
        .unwrap();
    let stamped = restamp_tree_hash(
        &toolkit_home_manifest_yaml(name, exe, version),
        &tree_hash_of(&[
            (&format!("bin/{exe}"), b"#!/bin/sh\n".as_slice()),
            ("lib/jvm.cfg", b"-server KNOWN\n".as_slice()),
        ]),
    );
    writer.write_all(stamped.as_bytes()).unwrap();
    writer.start_file(format!("bin/{exe}"), options).unwrap();
    writer.write_all(b"#!/bin/sh\n").unwrap();
    writer.start_file("lib/jvm.cfg", options).unwrap();
    writer.write_all(b"-server KNOWN\n").unwrap();
    writer.finish().unwrap().into_inner()
}

#[test]
fn home_layout_payloads_materialize_the_whole_tree() {
    let fx = Fixture::new("homelayout");
    let image = zip_image_with_home("jre", "java", "21");
    let payload_ref = fx.payload("jre-21.tfs", &image);
    let yaml = format!(
        "schema_version: 1\npayloads:\n  - name: jre\n    kind: toolkit\n    versions:\n      - version: \"21\"\n        platforms: universal\n        release: {{ref: {payload_ref}}}\n        entrypoints: [java]\n    default: \"21\"\n"
    );
    let reg_ref = fx.registry("tpkg-registry.yaml", &yaml);
    install::add_registry(&fx.home, &reg_ref).unwrap();

    let out = install::install(&fx.home, "jre", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.commands, vec!["java"]);
    let tree = fx.payloads_dir().join("jre/21.tree");
    assert!(tree.join("bin/java").is_file(), "the executable lands");
    assert!(
        tree.join("lib/jvm.cfg").is_file(),
        "the home's data files ride the whole-tree materialization (the openjdk jvm.cfg miss)"
    );
}

#[test]
fn embedded_manifest_drives_the_mirror_when_present() {
    let fx = Fixture::new("embedded");
    let image = zip_image_with_manifest(&embedded_manifest_yaml("app", "1.0"));
    let payload_ref = fx.payload("app-1.0.tfs", &image);
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &registry_yaml("app", "1.0", &payload_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    let out = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert!(out.notes.is_empty(), "{:?}", out.notes);
    assert_eq!(out.commands, vec!["app"]);

    // the mirror comes from the embedded manifest (path + runtime), not
    // the /<command> fallback convention
    let mirror =
        tebako_shim::manifest::Manifest::load(&fx.payloads_dir().join("app/1.0.manifest.yaml"))
            .unwrap();
    let ep = mirror.entrypoint("app").unwrap();
    assert_eq!(ep.path, "/app/bin/app");
    let req = ep.runtime_requirement.as_ref().unwrap();
    assert_eq!(req.engine(), "ruby");
    assert_eq!(req.entries()[0].constraint.as_str(), ">= 3.3, < 5.0");
}

#[test]
fn embedded_manifest_mismatch_with_the_registry_is_a_named_error() {
    let fx = Fixture::new("embeddedbad");
    let image = zip_image_with_manifest(&embedded_manifest_yaml("app", "9.9"));
    let payload_ref = fx.payload("app-1.0.tfs", &image);
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &registry_yaml("app", "1.0", &payload_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert!(err.message.contains("inconsistent"), "{err:?}");
    assert!(err.message.contains("9.9"), "{err:?}");

    // tebako#872: the refusal places NOTHING — the payload and its trust
    // anchor are absent, so a retry is a real fetch, never a cache HIT
    // on bytes the install already refused.
    let store = fx.payloads_dir().join("app");
    assert!(!store.join("1.0.tfs").exists(), "the payload was placed");
    assert!(
        !store.join("1.0.tfs.sha256").exists(),
        "the trust anchor was placed"
    );
    assert!(
        !store.join("1.0.manifest.yaml").exists(),
        "the mirror was written"
    );

    // The retry against a truthful row fetches and installs: the refusal
    // left no state that blocks or shortcuts it.
    let corrected = fx.payload("app-1.0.tfs", &image);
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &registry_yaml("app", "9.9", &corrected, Some("9.9")),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();
    let out = install::install(&fx.home, "app@9.9", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.status, tebako_resolve::InstallStatus::Installed);
    assert_eq!(fs::read(&out.path).unwrap(), image);
}

#[test]
fn plain_bytes_are_a_named_format_error_never_a_synthesized_mirror() {
    let fx = Fixture::new("fallback");
    // Written RAW (not via Fixture::payload, which wraps plain bytes
    // into mountable images): the unmountable-bytes case itself.
    let raw = fx.mirror.join("app-1.0.tfs");
    fs::write(&raw, b"not-an-image").unwrap();
    let payload_ref = tebako_http::file_url(&raw);
    let yaml = format!(
        "schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {payload_ref}}}\n        runtime_requirement: {{engine: ruby, constraint: \"~> 3.3.0\"}}\n        entrypoints: [app, app-helper]\n    default: 1.0\n"
    );
    let reg_ref = fx.registry("tpkg-registry.yaml", &yaml);
    install::add_registry(&fx.home, &reg_ref).unwrap();

    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary))
        .expect_err("an unmountable payload must fail closed");
    let text = err.to_string();
    assert!(text.contains("cannot read"), "{text}");
    assert!(text.contains("upgrade tebako"), "{text}");
    assert!(
        !text.to_lowercase().contains("no embedded manifest"),
        "{text}"
    );
    assert!(
        !fx.payloads_dir().join("app/1.0.manifest.yaml").exists(),
        "no synthesized mirror for an unreadable image"
    );
}

#[test]
fn suite_install_registers_every_entry_shim() {
    // one suite payload (spec 07 §2.0): TWO entrypoints with DIFFERENT
    // runtime requirements — tebako install registers all suite shims and
    // the mirror carries each entry's own requirement (spec 03 §6).
    let fx = Fixture::new("suiteinstall");
    let suite_yaml = "identity:\n  schema_version: 1\n  kind: app\n  name: metasuite\n  version: 2.0.0\n  producer: {tool: tebako, tool_version: 0.15.9}\n  created: \"2026-07-26T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\n    blob_sha256: \"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"\n  signing: {state: unsigned}\n  encryption: {state: none}\nprovides:\n  entrypoints:\n    - name: metanorma\n      path: /app/bin/metanorma\n      runtime_requirement: {engine: ruby, constraint: \"~> 3.3.0\"}\n    - name: mn2pdf\n      path: /app/bin/mn2pdf\n      runtime_requirement: {engine: ruby, constraint: \"~> 3.4.0\"}\n  platforms: universal\n  capabilities: {exec: true, read: true}\n";
    let image = zip_image_with_manifest(suite_yaml);
    let payload_ref = fx.payload("metasuite-2.0.0.tfs", &image);
    let yaml = format!(
        "schema_version: 1\npayloads:\n  - name: metasuite\n    kind: app\n    versions:\n      - version: 2.0.0\n        platforms: universal\n        release: {{ref: {payload_ref}}}\n        entrypoints: [metanorma, mn2pdf]\n    default: 2.0.0\n"
    );
    install::add_registry(&fx.home, &fx.registry("tpkg-registry.yaml", &yaml)).unwrap();

    let out = install::install(&fx.home, "metasuite", None, Some(&fx.shim_binary)).unwrap();
    // spec 07 §1a: entries[0] is the primary (bare), the second is a
    // secondary exposed namespaced <primary>.<secondary>.
    assert_eq!(out.commands, vec!["metanorma", "metanorma.mn2pdf"]);
    assert_eq!(out.shims.len(), 2);
    assert!(shim_path(&fx.home, "metanorma").exists());
    assert!(shim_path(&fx.home, "metanorma.mn2pdf").exists());
    assert!(
        !shim_path(&fx.home, "mn2pdf").exists(),
        "a secondary never takes the bare form by default"
    );

    // the mirror carries each entry's own runtime requirement
    let mirror = tebako_shim::manifest::Manifest::load(
        &fx.payloads_dir().join("metasuite/2.0.0.manifest.yaml"),
    )
    .unwrap();
    let a = mirror.entrypoint("metanorma").unwrap();
    let b = mirror.entrypoint("mn2pdf").unwrap();
    assert_eq!(
        a.runtime_requirement.as_ref().unwrap().entries()[0]
            .constraint
            .as_str(),
        "~> 3.3.0"
    );
    assert_eq!(
        b.runtime_requirement.as_ref().unwrap().entries()[0]
            .constraint
            .as_str(),
        "~> 3.4.0"
    );
    assert_eq!(a.path, "/app/bin/metanorma");
    assert_eq!(b.path, "/app/bin/mn2pdf");
}

#[test]
fn install_links_only_the_active_entrypoints() {
    // spec 03 §2.2's `active`: the declaration is the complete inventory,
    // install PATH-registers only the active subset — the mirror still
    // carries every declared command (enable links the rest on demand).
    let fx = Fixture::new("activeset");
    let manifest = "identity:\n  schema_version: 1\n  kind: app\n  name: metasuite\n  version: 2.0.0\n  producer: {tool: tebako, tool_version: 0.15.9}\n  created: \"2026-07-26T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\n    blob_sha256: \"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"\n  signing: {state: unsigned}\n  encryption: {state: none}\nprovides:\n  entrypoints:\n    - name: metanorma\n      path: /app/bin/metanorma\n      runtime_requirement: {engine: ruby, constraint: \"~> 3.3.0\"}\n    - name: fontist\n      path: /app/bin/fontist\n      active: false\n      runtime_requirement: {engine: ruby, constraint: \"~> 3.3.0\"}\n  platforms: universal\n  capabilities: {exec: true, read: true}\n";
    let image = zip_image_with_manifest(manifest);
    let payload_ref = fx.payload("metasuite-2.0.0.tfs", &image);
    let yaml = format!(
        "schema_version: 1\npayloads:\n  - name: metasuite\n    kind: app\n    versions:\n      - version: 2.0.0\n        platforms: universal\n        release: {{ref: {payload_ref}}}\n        entrypoints: [metanorma, fontist]\n    default: 2.0.0\n"
    );
    install::add_registry(&fx.home, &fx.registry("tpkg-registry.yaml", &yaml)).unwrap();

    let out = install::install(&fx.home, "metasuite", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.commands, vec!["metanorma"]);
    assert_eq!(out.shims.len(), 1);
    assert!(shim_path(&fx.home, "metanorma").exists());
    assert!(!shim_path(&fx.home, "fontist").exists());
    assert!(!shim_path(&fx.home, "metanorma.fontist").exists());

    // the mirror still declares BOTH commands, with the exposure flag
    let mirror = tebako_shim::manifest::Manifest::load(
        &fx.payloads_dir().join("metasuite/2.0.0.manifest.yaml"),
    )
    .unwrap();
    assert!(mirror.entrypoint("metanorma").is_some());
    let inactive = mirror.entrypoint("fontist").unwrap();
    assert!(!inactive.active);
    assert_eq!(inactive.path, "/app/bin/fontist");
}

// ---------------------------------------------------------------------
// the PATH-claim selection (tebako#1004 §2)
// ---------------------------------------------------------------------

/// The two-entrypoint suite fixture, shared by the selection tests.
fn selection_fixture(tag: &str) -> Fixture {
    let fx = Fixture::new(tag);
    let manifest = "identity:\n  schema_version: 1\n  kind: app\n  name: metasuite\n  version: 2.0.0\n  producer: {tool: tebako, tool_version: 0.15.9}\n  created: \"2026-07-26T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\n    blob_sha256: \"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"\n  signing: {state: unsigned}\n  encryption: {state: none}\nprovides:\n  entrypoints:\n    - name: metanorma\n      path: /app/bin/metanorma\n      runtime_requirement: {engine: ruby, constraint: \"~> 3.3.0\"}\n    - name: fontist\n      path: /app/bin/fontist\n      runtime_requirement: {engine: ruby, constraint: \"~> 3.3.0\"}\n  platforms: universal\n  capabilities: {exec: true, read: true}\n";
    let image = zip_image_with_manifest(manifest);
    let payload_ref = fx.payload("metasuite-2.0.0.tfs", &image);
    let yaml = format!(
        "schema_version: 1\npayloads:\n  - name: metasuite\n    kind: app\n    versions:\n      - version: 2.0.0\n        platforms: universal\n        release: {{ref: {payload_ref}}}\n        entrypoints: [metanorma, fontist]\n    default: 2.0.0\n"
    );
    install::add_registry(&fx.home, &fx.registry("tpkg-registry.yaml", &yaml)).unwrap();
    fx
}

#[test]
fn install_only_shims_narrows_the_claim() {
    let fx = selection_fixture("selonly");
    let only = std::collections::BTreeSet::from(["metanorma".to_string()]);
    let out = install::install_selected(
        &fx.home,
        "metasuite",
        None,
        Some(&fx.shim_binary),
        &install::ShimSelection::Only(only),
    )
    .unwrap();
    assert_eq!(out.commands, vec!["metanorma"]);
    assert_eq!(out.shims.len(), 1);
    assert!(shim_path(&fx.home, "metanorma").exists());
    assert!(!shim_path(&fx.home, "fontist").exists());
    assert!(!shim_path(&fx.home, "metanorma.fontist").exists());
    // The mirror still declares both — `tebako run fontist` dispatches.
    let mirror = tebako_shim::manifest::Manifest::load(
        &fx.payloads_dir().join("metasuite/2.0.0.manifest.yaml"),
    )
    .unwrap();
    assert!(mirror.entrypoint("fontist").is_some());
}

#[test]
fn install_no_shims_claims_nothing() {
    let fx = selection_fixture("selnone");
    let out = install::install_selected(
        &fx.home,
        "metasuite",
        None,
        Some(&fx.shim_binary),
        &install::ShimSelection::Nothing,
    )
    .unwrap();
    assert!(out.commands.is_empty());
    assert!(out.shims.is_empty());
    assert!(!shim_path(&fx.home, "metanorma").exists());
    assert!(!shim_path(&fx.home, "fontist").exists());
}

#[test]
fn install_default_subtracts_the_hidden_set() {
    let fx = selection_fixture("selhidden");
    tebako_shim::config::save_hidden(
        &fx.home,
        &std::collections::BTreeSet::from(["metanorma.fontist".to_string()]),
    )
    .unwrap();
    let out = install::install_selected(
        &fx.home,
        "metasuite",
        None,
        Some(&fx.shim_binary),
        &install::ShimSelection::Declared,
    )
    .unwrap();
    assert_eq!(out.commands, vec!["metanorma"]);
    assert!(shim_path(&fx.home, "metanorma").exists());
    assert!(
        !shim_path(&fx.home, "fontist").exists(),
        "a freed name stays freed"
    );
    assert!(!shim_path(&fx.home, "metanorma.fontist").exists());
}

#[test]
fn install_only_shims_refuses_undeclared_and_hidden_names() {
    let fx = selection_fixture("selrefuse");
    let ghost = std::collections::BTreeSet::from(["ghost".to_string()]);
    let err = install::install_selected(
        &fx.home,
        "metasuite",
        None,
        Some(&fx.shim_binary),
        &install::ShimSelection::Only(ghost),
    )
    .unwrap_err();
    assert!(err.to_string().contains("ghost"), "{err}");
    assert!(
        err.to_string().contains("metanorma"),
        "names the declared set: {err}"
    );
    assert!(
        !shim_path(&fx.home, "metanorma").exists(),
        "no partial claim on the refusal"
    );

    tebako_shim::config::save_hidden(
        &fx.home,
        &std::collections::BTreeSet::from(["metanorma.fontist".to_string()]),
    )
    .unwrap();
    let hid = std::collections::BTreeSet::from(["metanorma.fontist".to_string()]);
    let err = install::install_selected(
        &fx.home,
        "metasuite",
        None,
        Some(&fx.shim_binary),
        &install::ShimSelection::Only(hid),
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("expose"),
        "points at expose: {err}"
    );
    assert!(!shim_path(&fx.home, "metanorma").exists());
}

// ---------------------------------------------------------------------
// uninstall
// ---------------------------------------------------------------------

#[test]
fn uninstall_removes_shims_and_cache_and_journals_the_anchors() {
    let fx = Fixture::new("uninstall");
    let p10 = fx.payload("app-1.0.tfs", b"v1.0-bytes");
    let p11 = fx.payload("app-1.1.tfs", b"v1.1-bytes");
    let yaml = format!(
        "schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {p10}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n      - version: 1.1\n        platforms: universal\n        release: {{ref: {p11}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n    default: 1.1\n"
    );
    install::add_registry(&fx.home, &fx.registry("tpkg-registry.yaml", &yaml)).unwrap();
    install::install(&fx.home, "app@1.0", None, Some(&fx.shim_binary)).unwrap();
    install::install(&fx.home, "app@1.1", None, Some(&fx.shim_binary)).unwrap();
    assert!(shim_path(&fx.home, "app").exists());

    let out = install::uninstall(&fx.home, "app").unwrap();
    assert_eq!(out.versions, vec!["1.0", "1.1"]);
    assert_eq!(out.shims_removed.len(), 1);
    assert!(!shim_path(&fx.home, "app").exists());
    assert!(!fx.payloads_dir().join("app").exists());

    // the trust anchors survived in the audit journal
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=payload-uninstalled name=app version=1.0"),
        "{journal}"
    );
    assert!(
        journal.contains(&sha256_hex(&entry_image(b"v1.0-bytes"))),
        "{journal}"
    );
    assert!(
        journal.contains("event=payload-uninstalled name=app version=1.1"),
        "{journal}"
    );

    // uninstall is not idempotent: the named error
    let err = install::uninstall(&fx.home, "app").unwrap_err();
    assert!(err.message.contains("is not installed"), "{err:?}");
}

/// tebako#997: the removal verb's runtime-own form — with no payload
/// versions under the name, a standing runtime-own claim takes its own
/// path: the claim record AND the shim link removed, journaled, and the
/// not-installed error afterwards names both forms.
#[test]
fn uninstall_removes_a_runtime_own_claim_and_its_shim() {
    let fx = Fixture::new("uninstall-runtime-own");
    let shims = fx.home.join("shims");
    fs::create_dir_all(&shims).unwrap();
    fs::write(
        shims.join(".runtime-own.yaml"),
        "ruby:\n  engine: ruby\n  entry: self\n",
    )
    .unwrap();
    let shim = shim_path(&fx.home, "ruby");
    fs::write(&shim, b"link-stand-in").unwrap();

    let out = install::uninstall(&fx.home, "ruby").unwrap();
    assert_eq!(out.runtime_own.as_deref(), Some("ruby"));
    assert!(out.versions.is_empty());
    assert_eq!(out.shims_removed, vec![shim.clone()]);
    assert!(!shim.exists());

    // the claim record is gone, the file stays valid
    let claims = fs::read_to_string(shims.join(".runtime-own.yaml")).unwrap();
    assert!(!claims.contains("ruby:"), "{claims}");

    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=runtime-own-uninstall command=ruby engine=ruby"),
        "{journal}"
    );

    // and the named error now names both forms consulted
    let err = install::uninstall(&fx.home, "ruby").unwrap_err();
    assert!(err.message.contains("no runtime-own claim"), "{err:?}");
}

/// The payload form still wins the name (the collision rule): installed
/// payload versions take the payload path even when a runtime-own claim
/// also stands on the name.
#[test]
fn uninstall_with_a_payload_and_a_runtime_own_claim_takes_the_payload_path() {
    let fx = Fixture::new("uninstall-payload-wins");
    let p10 = fx.payload("app-1.0.tfs", b"v1.0-bytes");
    let yaml = format!(
        "schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {p10}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app]\n    default: 1.0\n"
    );
    install::add_registry(&fx.home, &fx.registry("tpkg-registry.yaml", &yaml)).unwrap();
    install::install(&fx.home, "app@1.0", None, Some(&fx.shim_binary)).unwrap();
    let shims = fx.home.join("shims");
    fs::write(
        shims.join(".runtime-own.yaml"),
        "app:\n  engine: ruby\n  entry: self\n",
    )
    .unwrap();

    let out = install::uninstall(&fx.home, "app").unwrap();
    assert_eq!(out.runtime_own, None);
    assert_eq!(out.versions, vec!["1.0"]);
    assert!(!fx.payloads_dir().join("app").exists());
    // the runtime-own claim is untouched — it never owned the name
    let claims = fs::read_to_string(shims.join(".runtime-own.yaml")).unwrap();
    assert!(claims.contains("app:"), "{claims}");
}

// ---------------------------------------------------------------------
// the dependency closure walk (spec 03 §2.3 `requires:`)
// ---------------------------------------------------------------------

/// An app image whose embedded manifest carries the given `requires:` edges.
fn app_image_with_requires(name: &str, version: &str, requires: &str) -> Vec<u8> {
    let manifest = format!(
        "identity:\n  schema_version: 1\n  kind: app\n  name: {name}\n  version: {version}\n  producer: {{tool: tebako, tool_version: 0.15.9}}\n  created: \"2026-07-26T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  entrypoints:\n    - name: {name}\n      path: /app/bin/{name}\n      runtime_requirement: {{engine: ruby, constraint: \">= 3.3, < 5.0\"}}\n  platforms: universal\n  capabilities: {{exec: true, read: true}}\nrequires:\n{requires}",
        "0".repeat(64),
        sha(b'b')
    );
    zip_image_with_manifest(&manifest)
}

/// A toolkit image: an embedded kind:toolkit manifest with no executables
/// (a pure mountable layer — nothing to materialize, no shims).
fn toolkit_image(name: &str, version: &str) -> Vec<u8> {
    let manifest = format!(
        "identity:\n  schema_version: 1\n  kind: toolkit\n  name: {name}\n  version: {version}\n  producer: {{tool: tebako, tool_version: 0.15.9}}\n  created: \"2026-07-26T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  platforms: universal\n  capabilities: {{exec: false, read: true}}\n",
        "0".repeat(64),
        sha(b'b')
    );
    zip_image_with_manifest(&manifest)
}

/// A data image: an embedded kind:data manifest (mount semantics only).
fn data_image(name: &str, version: &str) -> Vec<u8> {
    let manifest = format!(
        "identity:\n  schema_version: 1\n  kind: data\n  name: {name}\n  version: {version}\n  producer: {{tool: tebako, tool_version: 0.15.9}}\n  created: \"2026-07-26T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  mount_semantics: {{suggested: \"/\"}}\n  capabilities: {{exec: false, read: true}}\n",
        "0".repeat(64),
        sha(b'b')
    );
    zip_image_with_manifest(&manifest)
}

/// A registry carrying one payload at several versions; each version's
/// artifact ref must already be written to the mirror.
fn versions_registry_yaml(name: &str, kind: &str, versions: &[(&str, &str)]) -> String {
    let mut yaml = format!(
        "schema_version: 1\npayloads:\n  - name: {name}\n    kind: {kind}\n    versions:\n"
    );
    for (version, payload_ref) in versions {
        yaml.push_str(&format!(
            "      - version: {version}\n        platforms: universal\n        release: {{ref: {payload_ref}}}\n"
        ));
    }
    yaml
}

#[test]
fn install_walks_the_requires_closure_and_installs_the_deps() {
    let fx = Fixture::new("depwalk");
    let app_image = app_image_with_requires(
        "app",
        "1.0",
        "  - kind: toolkit\n    name: inkscape\n    constraint: \">= 1.3\"\n    mount: /opt/inkscape\n  - kind: data\n    name: fonts\n    constraint: \">= 2\"\n    mount: /opt/fonts\n",
    );
    let app_ref = fx.payload("app-1.0.tfs", &app_image);
    let app_reg = fx.registry(
        "app-registry.yaml",
        &registry_yaml("app", "1.0", &app_ref, Some("1.0")),
    );

    let inkscape_ref = fx.payload("inkscape-1.4.3.tfs", &toolkit_image("inkscape", "1.4.3"));
    let inkscape_reg = fx.registry(
        "inkscape-registry.yaml",
        &versions_registry_yaml("inkscape", "toolkit", &[("1.4.3", &inkscape_ref)]),
    );
    let fonts_ref = fx.payload("fonts-2.1.tfs", &data_image("fonts", "2.1"));
    let fonts_reg = fx.registry(
        "fonts-registry.yaml",
        &versions_registry_yaml("fonts", "data", &[("2.1", &fonts_ref)]),
    );

    install::add_registry(&fx.home, &app_reg).unwrap();
    install::add_registry(&fx.home, &inkscape_reg).unwrap();
    install::add_registry(&fx.home, &fonts_reg).unwrap();

    let out = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.commands, vec!["app"]);

    // the closure landed: images + mirrors + journal, no shims for the
    // executable-less deps
    assert!(fx.payloads_dir().join("inkscape/1.4.3.tfs").is_file());
    assert!(fx
        .payloads_dir()
        .join("inkscape/1.4.3.manifest.yaml")
        .is_file());
    assert!(fx.payloads_dir().join("fonts/2.1.tfs").is_file());
    assert!(!shim_path(&fx.home, "inkscape").exists());
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=payload-installed name=inkscape version=1.4.3"),
        "{journal}"
    );
    assert!(
        journal.contains("event=payload-installed name=fonts version=2.1"),
        "{journal}"
    );
}

#[test]
fn dep_walk_registry_pin_scopes_the_edge_to_the_named_registry() {
    // spec 37 §3/§8: a requires edge carrying `registry: <alias>`
    // resolves through the ONE named book entry — the same payload name
    // in another registry is never the answer.
    let fx = Fixture::new("depwalk-scoped");
    let app_image = app_image_with_requires(
        "app",
        "1.0",
        "  - kind: data\n    name: fonts\n    constraint: \">= 2\"\n    mount: /opt/fonts\n    registry: two\n",
    );
    let app_ref = fx.payload("app-1.0.tfs", &app_image);
    let app_reg = fx.registry(
        "app-registry.yaml",
        &registry_yaml("app", "1.0", &app_ref, Some("1.0")),
    );

    // Both registries carry `fonts`; only `two` carries a satisfying
    // version.
    let one_ref = fx.payload("fonts-1.0.tfs", &data_image("fonts", "1.0"));
    let one_reg = fx.registry(
        "one.yaml",
        &versions_registry_yaml("fonts", "data", &[("1.0", &one_ref)]),
    );
    let two_ref = fx.payload("fonts-2.1.tfs", &data_image("fonts", "2.1"));
    let two_reg = fx.registry(
        "two.yaml",
        &versions_registry_yaml("fonts", "data", &[("2.1", &two_ref)]),
    );
    let named = |n: &str| tebako_shim::config::AddRegistryOptions {
        name: Some(n.to_string()),
        require_signed: false,
        default: false,
        ..tebako_shim::config::AddRegistryOptions::default()
    };
    install::add_registry(&fx.home, &app_reg).unwrap();
    install::add_registry_opts(
        &fx.home,
        &one_reg,
        &named("one"),
        install::SigningConsent::Unattended,
    )
    .unwrap();
    install::add_registry_opts(
        &fx.home,
        &two_reg,
        &named("two"),
        install::SigningConsent::Unattended,
    )
    .unwrap();

    let out = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.commands, vec!["app"]);
    assert!(fx.payloads_dir().join("fonts/2.1.tfs").is_file());
    assert!(
        !fx.payloads_dir().join("fonts/1.0.tfs").exists(),
        "the unpinned registry's row is never the scoped answer"
    );
}

#[test]
fn dep_walk_registry_pin_unknown_alias_is_the_named_error() {
    // spec 37 §3: a pin no book entry carries is UnknownRegistryAlias,
    // never a silent whole-book walk.
    let fx = Fixture::new("depwalk-nosuch-alias");
    let app_image = app_image_with_requires(
        "app",
        "1.0",
        "  - kind: data\n    name: fonts\n    constraint: \">= 2\"\n    mount: /opt/fonts\n    registry: nosuch\n",
    );
    let app_ref = fx.payload("app-1.0.tfs", &app_image);
    let app_reg = fx.registry(
        "app-registry.yaml",
        &registry_yaml("app", "1.0", &app_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &app_reg).unwrap();

    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert!(err.message.contains("UnknownRegistryAlias"), "{err:?}");
    assert!(err.message.contains("nosuch"), "{err:?}");
}

/// Arc 03 §5's ordering contract, proven through the REAL binary: every
/// node's row is on screen before that node's bytes are fetched, and the
/// walk closes with the tally. The tree grows as edges are discovered
/// (edges live only in the parent's embedded manifest), so the header and
/// the app row precede the app's download, each dependency's row precedes
/// its own download, and the tally comes last.
#[test]
fn the_closure_tree_prints_each_row_before_its_bytes_and_closes_with_the_tally() {
    let fx = Fixture::new("treeview");
    let app_image = app_image_with_requires(
        "app",
        "1.0",
        "  - kind: toolkit\n    name: inkscape\n    constraint: \">= 1.3\"\n    mount: /opt/inkscape\n  - kind: data\n    name: fonts\n    constraint: \">= 2\"\n    mount: /opt/fonts\n",
    );
    let app_ref = fx.payload("app-1.0.tfs", &app_image);
    let app_reg = fx.registry(
        "app-registry.yaml",
        &registry_yaml("app", "1.0", &app_ref, Some("1.0")),
    );
    let inkscape_ref = fx.payload("inkscape-1.4.3.tfs", &toolkit_image("inkscape", "1.4.3"));
    let inkscape_reg = fx.registry(
        "inkscape-registry.yaml",
        &versions_registry_yaml("inkscape", "toolkit", &[("1.4.3", &inkscape_ref)]),
    );
    let fonts_ref = fx.payload("fonts-2.1.tfs", &data_image("fonts", "2.1"));
    let fonts_reg = fx.registry(
        "fonts-registry.yaml",
        &versions_registry_yaml("fonts", "data", &[("2.1", &fonts_ref)]),
    );
    install::add_registry(&fx.home, &app_reg).unwrap();
    install::add_registry(&fx.home, &inkscape_reg).unwrap();
    install::add_registry(&fx.home, &fonts_reg).unwrap();

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_tebako"))
        .args(["install", "app"])
        .env("TEBAKO_HOME", &fx.home)
        .env("TEBAKO_SHIM_BINARY", &fx.shim_binary)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);

    let at = |needle: &str| {
        stderr
            .find(needle)
            .unwrap_or_else(|| panic!("{needle:?} missing from:\n{stderr}"))
    };
    let header = at("resolving app");
    let app_row = at("└ app app 1.0");
    let app_download = at("downloading payload app@1.0");
    let toolkit_row = at("└ toolkit inkscape");
    let toolkit_download = at("downloading payload inkscape@1.4.3");
    let data_row = at("└ data fonts");
    let data_download = at("downloading payload fonts@2.1");
    let tally = at("node(s):");

    assert!(header < app_row, "header before the first row:\n{stderr}");
    assert!(
        app_row < app_download,
        "the app's row precedes its bytes:\n{stderr}"
    );
    assert!(
        app_download < toolkit_row,
        "dependencies are discovered after the app lands:\n{stderr}"
    );
    assert!(
        toolkit_row < toolkit_download,
        "the toolkit row precedes its bytes:\n{stderr}"
    );
    assert!(
        toolkit_download < data_row,
        "the walk keeps discovery order:\n{stderr}"
    );
    assert!(
        data_row < data_download,
        "the data row precedes its bytes:\n{stderr}"
    );
    assert!(
        data_download < tally,
        "the tally closes the walk:\n{stderr}"
    );
    let last_line = stderr.trim_end().lines().last().unwrap_or_default();
    assert!(
        last_line.contains("node(s):"),
        "the tally is the last line:\n{stderr}"
    );
}

#[test]
fn install_skips_an_edge_not_covering_this_host() {
    // spec 03 §2.3 (schema_minor 9): a requires edge whose triplets: list
    // does not cover this host is SKIPPED — never resolved, never
    // fetched, never installed — and the skip is journaled loudly. The
    // skipped dep's registry is deliberately NEVER registered: any
    // resolution attempt would fail the test by name.
    let fx = Fixture::new("depwalk-skip");
    let skipped = Platform::ALL
        .iter()
        .find(|p| **p != Platform::host())
        .unwrap()
        .as_triplet();
    let app_image = app_image_with_requires(
        "app",
        "1.0",
        &format!(
            "  - kind: data\n    name: fonts\n    constraint: \">= 2\"\n    triplets: [{skipped}]\n    mount: /opt/fonts\n  - kind: data\n    name: iso-codes\n    constraint: \">= 2024.1\"\n    mount: /opt/iso\n"
        ),
    );
    let app_ref = fx.payload("app-1.0.tfs", &app_image);
    let app_reg = fx.registry(
        "app-registry.yaml",
        &registry_yaml("app", "1.0", &app_ref, Some("1.0")),
    );
    let iso_ref = fx.payload("iso-codes-2025.2.tfs", &data_image("iso-codes", "2025.2"));
    let iso_reg = fx.registry(
        "iso-codes-registry.yaml",
        &versions_registry_yaml("iso-codes", "data", &[("2025.2", &iso_ref)]),
    );

    install::add_registry(&fx.home, &app_reg).unwrap();
    install::add_registry(&fx.home, &iso_reg).unwrap();

    let out = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.commands, vec!["app"]);

    // the covering edge installed; the skipped edge left no trace in the
    // store
    assert!(fx.payloads_dir().join("iso-codes/2025.2.tfs").is_file());
    assert!(
        !fx.payloads_dir().join("fonts").exists(),
        "the skipped edge never installs"
    );
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=edge-platform-skip edge=data:fonts"),
        "{journal}"
    );
    assert!(
        journal.contains(&format!("host={}", Platform::host().as_triplet())),
        "{journal}"
    );
    assert!(
        !journal.contains("event=edge-platform-skip edge=data:iso-codes"),
        "the covering edge is not skipped: {journal}"
    );
}

#[test]
fn dep_walk_requires_cycle_is_a_named_error() {
    // spec 18 §5.6 S32: A requires B and B requires A — the named cycle
    // error at install, never the cache check's silent short-circuit.
    let fx = Fixture::new("depcycle");
    let appa_image = app_image_with_requires(
        "appa",
        "1.0",
        "  - kind: toolkit\n    name: appb\n    constraint: \">= 1.0\"\n    mount: /opt/appb\n",
    );
    let appb_image = app_image_with_requires(
        "appb",
        "1.0",
        "  - kind: toolkit\n    name: appa\n    constraint: \">= 1.0\"\n    mount: /opt/appa\n",
    );
    let appa_ref = fx.payload("appa-1.0.tfs", &appa_image);
    let appb_ref = fx.payload("appb-1.0.tfs", &appb_image);
    let appa_reg = fx.registry(
        "appa-registry.yaml",
        &registry_yaml("appa", "1.0", &appa_ref, Some("1.0")),
    );
    let appb_reg = fx.registry(
        "appb-registry.yaml",
        &registry_yaml("appb", "1.0", &appb_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &appa_reg).unwrap();
    install::add_registry(&fx.home, &appb_reg).unwrap();

    let err = install::install(&fx.home, "appa", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(
        err.message.contains("dependency cycle: appa → appb → appa"),
        "{err}"
    );
}

#[test]
fn dep_walk_failure_leaves_the_parent_invisible_and_the_retry_heals() {
    // spec 05 §3: a partial install is invisible. The closure walks
    // BEFORE the parent's landing, so a dep failure aborts the install
    // with nothing but the parent's staged bytes behind — no mirror, no
    // shim, no journal line — and the retry resumes from the cache hit
    // (never a re-download) and lands.
    let fx = Fixture::new("depabort");
    let app_image = app_image_with_requires(
        "app",
        "1.0",
        "  - kind: toolkit\n    name: inkscape\n    constraint: \">= 1.3\"\n    mount: /opt/inkscape\n",
    );
    let app_ref = fx.payload("app-1.0.tfs", &app_image);
    let app_reg = fx.registry(
        "app-registry.yaml",
        &registry_yaml("app", "1.0", &app_ref, Some("1.0")),
    );
    let inkscape_ref = fx.payload("inkscape-1.4.3.tfs", &toolkit_image("inkscape", "1.4.3"));
    let inkscape_reg = fx.registry(
        "inkscape-registry.yaml",
        &versions_registry_yaml("inkscape", "toolkit", &[("1.4.3", &inkscape_ref)]),
    );
    install::add_registry(&fx.home, &app_reg).unwrap();
    // inkscape's registry is deliberately NOT registered yet: the first
    // attempt fails inside the closure walk.

    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(
        err.message.contains(
            "app 1.0 requires toolkit inkscape (>= 1.3) but no registered registry carries it"
        ),
        "{err}"
    );

    // The abort leaves the staged bytes and NOTHING else: the record is
    // invisible (no mirror), PATH is untouched, the journal is silent.
    assert!(
        fx.payloads_dir().join("app/1.0.tfs").is_file(),
        "the staged bytes survive (the retry never re-downloads)"
    );
    assert!(
        !fx.payloads_dir().join("app/1.0.manifest.yaml").exists(),
        "no mirror — the aborted install is invisible"
    );
    assert!(!shim_path(&fx.home, "app").exists(), "no shim");
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        !journal.contains("event=payload-installed name=app"),
        "no install journal line for the aborted payload: {journal}"
    );

    // The retry heals: register the dep's registry, re-run — the cache
    // hit stands, the closure completes, both records land, dep first.
    install::add_registry(&fx.home, &inkscape_reg).unwrap();
    let out = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.commands, vec!["app"]);
    assert_eq!(out.status, tebako_resolve::InstallStatus::Hit);
    assert!(fx.payloads_dir().join("app/1.0.manifest.yaml").is_file());
    assert!(fx
        .payloads_dir()
        .join("inkscape/1.4.3.manifest.yaml")
        .is_file());
    assert!(shim_path(&fx.home, "app").exists());
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    let dep_at = journal
        .find("event=payload-installed name=inkscape version=1.4.3")
        .expect("the dep landed: {journal}");
    let app_at = journal
        .find("event=payload-installed name=app version=1.0")
        .expect("the parent landed: {journal}");
    assert!(
        dep_at < app_at,
        "the dep lands before its consumer (post-order): {journal}"
    );
}

#[test]
fn dep_walk_reruns_an_aborted_dep_whose_mirror_never_landed() {
    // The closure's cached-pin short-circuit keys on the LANDED record
    // (mirror = the commit point), never on the bare image: an aborted
    // dep (.tfs + anchor, no mirror) re-runs the full tail on the next
    // install instead of standing as a silent skip.
    let fx = Fixture::new("depheal");
    let inkscape_ref = fx.payload("inkscape-1.4.3.tfs", &toolkit_image("inkscape", "1.4.3"));
    let inkscape_reg = fx.registry(
        "inkscape-registry.yaml",
        &versions_registry_yaml("inkscape", "toolkit", &[("1.4.3", &inkscape_ref)]),
    );
    install::add_registry(&fx.home, &inkscape_reg).unwrap();
    install::install(&fx.home, "inkscape@1.4.3", None, Some(&fx.shim_binary)).unwrap();

    // Simulate the abort: the record loses its commit point.
    fs::remove_file(fx.payloads_dir().join("inkscape/1.4.3.manifest.yaml")).unwrap();

    let app_image = app_image_with_requires(
        "app",
        "1.0",
        "  - kind: toolkit\n    name: inkscape\n    constraint: \">= 1.3\"\n    mount: /opt/inkscape\n",
    );
    let app_ref = fx.payload("app-1.0.tfs", &app_image);
    let app_reg = fx.registry(
        "app-registry.yaml",
        &registry_yaml("app", "1.0", &app_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &app_reg).unwrap();

    install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert!(
        fx.payloads_dir()
            .join("inkscape/1.4.3.manifest.yaml")
            .is_file(),
        "the aborted dep was re-run to landing, not short-circuited"
    );
}

#[test]
fn dep_walk_prefers_a_cached_satisfying_version_over_a_newer_registry_one() {
    let fx = Fixture::new("depcached");
    let i143 = fx.payload("inkscape-1.4.3.tfs", &toolkit_image("inkscape", "1.4.3"));
    let i150 = fx.payload("inkscape-1.5.0.tfs", &toolkit_image("inkscape", "1.5.0"));
    let inkscape_reg = fx.registry(
        "inkscape-registry.yaml",
        &versions_registry_yaml("inkscape", "toolkit", &[("1.4.3", &i143), ("1.5.0", &i150)]),
    );
    install::add_registry(&fx.home, &inkscape_reg).unwrap();

    // the user pinned 1.4.3 explicitly; the app only asks for >= 1.3
    install::install(&fx.home, "inkscape@1.4.3", None, Some(&fx.shim_binary)).unwrap();

    let app_image = app_image_with_requires(
        "app",
        "1.0",
        "  - kind: toolkit\n    name: inkscape\n    constraint: \">= 1.3\"\n    mount: /opt/inkscape\n",
    );
    let app_ref = fx.payload("app-1.0.tfs", &app_image);
    let app_reg = fx.registry(
        "app-registry.yaml",
        &registry_yaml("app", "1.0", &app_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &app_reg).unwrap();

    install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert!(fx.payloads_dir().join("inkscape/1.4.3.tfs").is_file());
    assert!(
        !fx.payloads_dir().join("inkscape/1.5.0.tfs").exists(),
        "a cached satisfying version stands — the walk never fetches a newer one"
    );
}

#[test]
fn dep_walk_selects_the_newest_satisfying_registry_version() {
    let fx = Fixture::new("depnewest");
    let i130 = fx.payload("inkscape-1.3.0.tfs", &toolkit_image("inkscape", "1.3.0"));
    let i143 = fx.payload("inkscape-1.4.3.tfs", &toolkit_image("inkscape", "1.4.3"));
    let i150 = fx.payload("inkscape-1.5.0.tfs", &toolkit_image("inkscape", "1.5.0"));
    let inkscape_reg = fx.registry(
        "inkscape-registry.yaml",
        &versions_registry_yaml(
            "inkscape",
            "toolkit",
            &[("1.3.0", &i130), ("1.4.3", &i143), ("1.5.0", &i150)],
        ),
    );
    install::add_registry(&fx.home, &inkscape_reg).unwrap();

    let app_image = app_image_with_requires(
        "app",
        "1.0",
        "  - kind: toolkit\n    name: inkscape\n    constraint: \">= 1.3, < 1.5\"\n    mount: /opt/inkscape\n",
    );
    let app_ref = fx.payload("app-1.0.tfs", &app_image);
    let app_reg = fx.registry(
        "app-registry.yaml",
        &registry_yaml("app", "1.0", &app_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &app_reg).unwrap();

    install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert!(fx.payloads_dir().join("inkscape/1.4.3.tfs").is_file());
    assert!(!fx.payloads_dir().join("inkscape/1.3.0.tfs").exists());
    assert!(!fx.payloads_dir().join("inkscape/1.5.0.tfs").exists());
}

#[test]
fn dep_walk_missing_dep_is_a_named_error_and_the_app_stays_installed() {
    let fx = Fixture::new("depmissing");
    let app_image = app_image_with_requires(
        "app",
        "1.0",
        "  - kind: toolkit\n    name: inkscape\n    constraint: \">= 1.3\"\n    mount: /opt/inkscape\n",
    );
    let app_ref = fx.payload("app-1.0.tfs", &app_image);
    let app_reg = fx.registry(
        "app-registry.yaml",
        &registry_yaml("app", "1.0", &app_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &app_reg).unwrap();

    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert!(err.message.contains("inkscape"), "{err:?}");
    assert!(err.message.contains(">= 1.3"), "{err:?}");
    assert!(err.message.contains("add-registry"), "{err:?}");
    // the app's own install completed before the walk — retrying after
    // the dep's registry lands is a cache hit plus the walk
    assert!(fx.payloads_dir().join("app/1.0.tfs").is_file());
}

#[test]
fn dep_walk_registry_without_a_satisfying_version_is_a_named_error() {
    let fx = Fixture::new("depnosat");
    let i120 = fx.payload("inkscape-1.2.0.tfs", &toolkit_image("inkscape", "1.2.0"));
    let inkscape_reg = fx.registry(
        "inkscape-registry.yaml",
        &versions_registry_yaml("inkscape", "toolkit", &[("1.2.0", &i120)]),
    );
    install::add_registry(&fx.home, &inkscape_reg).unwrap();

    let app_image = app_image_with_requires(
        "app",
        "1.0",
        "  - kind: toolkit\n    name: inkscape\n    constraint: \">= 1.3\"\n    mount: /opt/inkscape\n",
    );
    let app_ref = fx.payload("app-1.0.tfs", &app_image);
    let app_reg = fx.registry(
        "app-registry.yaml",
        &registry_yaml("app", "1.0", &app_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &app_reg).unwrap();

    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert!(err.message.contains("inkscape"), "{err:?}");
    assert!(err.message.contains("1.2.0"), "{err:?}");
    assert!(!fx.payloads_dir().join("inkscape/1.2.0.tfs").exists());
}

#[test]
fn language_requires_edges_are_the_runtime_axis_never_payload_installs() {
    let fx = Fixture::new("deplang");
    let app_image = app_image_with_requires(
        "app",
        "1.0",
        "  - kind: language\n    engine: ruby\n    constraint: \">= 3.1\"\n",
    );
    let app_ref = fx.payload("app-1.0.tfs", &app_image);
    let app_reg = fx.registry(
        "app-registry.yaml",
        &registry_yaml("app", "1.0", &app_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &app_reg).unwrap();

    // no registry carries a payload named "ruby" — a walk of the language
    // edge would fail; the runtime axis resolves at dispatch instead
    let out = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.commands, vec!["app"]);
}

// ---------------------------------------------------------------------
// the spawned-runtime edge (spec 30 §1/§3)
// ---------------------------------------------------------------------

/// A cached java runtime store entry whose env image is a REAL zip image
/// carrying a kind:runtime manifest with the given spawn entrypoints
/// (the install-time expose cross-check reads it through the VFS).
fn cached_java_runtime(fx: &Fixture, entrypoints: &[&str]) {
    let platform = tebako_shim::runtime::platform_string();
    let dir = fx
        .home
        .join("runtimes")
        .join(format!("java-21.0.8-0.3.0-{platform}"));
    fs::create_dir_all(&dir).unwrap();
    let exe = format!(
        "tebako-runtime-0.3.0-21.0.8-{platform}{}",
        tebako_shim::runtime::exe_suffix()
    );
    fs::write(dir.join(&exe), b"fake java runtime exe\n").unwrap();
    let eps: String = entrypoints
        .iter()
        .map(|e| format!("    - {{name: {e}, path: /bin/{e}}}\n"))
        .collect();
    let manifest = format!(
        "identity:\n  schema_version: 1\n  kind: runtime\n  name: tebako-runtime-java\n  version: \"21.0.8\"\n  producer: {{tool: tebako, tool_version: 0.15.9}}\n  created: \"2026-08-31T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  provides: {{engine: java, version: \"21.0.8\", abi_line: \"21\", platform: aarch64-macos}}\n  built_from: {{src_sha256: {}, patch_set: v1}}\n  entrypoints:\n{eps}  capabilities: {{exec: true, read: true, runtime: true}}\n",
        "0".repeat(64),
        sha(b'b'),
        sha(b'c')
    );
    let image = zip_image_with_manifest(&manifest);
    let image_name = format!("tebako-runtime-0.3.0-21.0.8-{platform}.tfs");
    fs::write(dir.join(&image_name), &image).unwrap();
    fs::write(
        dir.join(format!("{image_name}.sha256")),
        format!("{}  {image_name}\n", sha256_hex(&image)),
    )
    .unwrap();
}

#[test]
fn install_runtime_edge_preseeds_the_store_and_registers_the_expose_shims() {
    // spec 30 §1/§3: a payload's runtime edge installs the RUNTIME into
    // runtimes/ (never payloads/), verifies expose against the runtime's
    // own spawn surface, and registers one shim per exposed name.
    let fx = Fixture::new("spawnedge");
    let app_image = app_image_with_requires(
        "app",
        "1.0",
        "  - kind: runtime\n    engine: java\n    constraint: \">= 21\"\n    expose: [java]\n",
    );
    let app_ref = fx.payload("app-1.0.tfs", &app_image);
    let app_reg = fx.registry(
        "app-registry.yaml",
        &registry_yaml("app", "1.0", &app_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &app_reg).unwrap();
    cached_java_runtime(&fx, &["java", "keytool"]);

    install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();

    // the exposed command is on PATH under the namespaced default; the
    // runtime never became a payload
    assert!(shim_path(&fx.home, "app.java").exists());
    assert!(
        !shim_path(&fx.home, "java").exists(),
        "exposed secondaries are namespaced by default (spec 07 §1a)"
    );
    assert!(!shim_path(&fx.home, "app.keytool").exists(), "not exposed");
    assert!(
        !fx.payloads_dir().join("java").exists(),
        "a runtime edge never lands in payloads/"
    );
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains(
            "event=runtime-edge-resolved engine=java lang_version=21.0.8 tebako_version=0.3.0"
        ),
        "{journal}"
    );
}

#[test]
fn install_runtime_edge_expose_outside_the_spawn_surface_is_a_named_error() {
    // spec 30 §3: exposing a name the runtime never declares is the
    // payload author's error — caught at install, before any user hits it.
    let fx = Fixture::new("spawnedge-bad");
    let app_image = app_image_with_requires(
        "app",
        "1.0",
        "  - kind: runtime\n    engine: java\n    constraint: \">= 21\"\n    expose: [javac]\n",
    );
    let app_ref = fx.payload("app-1.0.tfs", &app_image);
    let app_reg = fx.registry(
        "app-registry.yaml",
        &registry_yaml("app", "1.0", &app_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &app_reg).unwrap();
    cached_java_runtime(&fx, &["java"]);

    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert!(
        err.message.contains("declares no entrypoint \"javac\""),
        "{err:?}"
    );
}

// ---------------------------------------------------------------------
// the executable-capability edge (spec 32 §1/§3/§7)
// ---------------------------------------------------------------------

/// A cached ruby runtime store entry (the expose axis's pre-stage
/// resolves from the store — never a network fetch in these tests).
fn cached_ruby_runtime(fx: &Fixture) {
    let platform = tebako_shim::runtime::platform_string();
    let dir = fx
        .home
        .join("runtimes")
        .join(format!("ruby-3.4.2-0.3.0-{platform}"));
    fs::create_dir_all(&dir).unwrap();
    let exe = format!(
        "tebako-runtime-0.3.0-3.4.2-{platform}{}",
        tebako_shim::runtime::exe_suffix()
    );
    fs::write(dir.join(&exe), b"fake ruby runtime exe\n").unwrap();
    let manifest = format!(
        "identity:\n  schema_version: 1\n  kind: runtime\n  name: tebako-runtime-ruby\n  version: \"3.4.2\"\n  producer: {{tool: tebako, tool_version: 0.15.9}}\n  created: \"2026-08-31T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  provides: {{engine: ruby, version: \"3.4.2\", abi_line: \"3.4\", platform: aarch64-macos}}\n  built_from: {{src_sha256: {}, patch_set: v1}}\n  entrypoints:\n    - {{name: ruby, path: /bin/ruby}}\n  capabilities: {{exec: true, read: true, runtime: true}}\n",
        "0".repeat(64),
        sha(b'b'),
        sha(b'c')
    );
    let image = zip_image_with_manifest(&manifest);
    let image_name = format!("tebako-runtime-0.3.0-3.4.2-{platform}.tfs");
    fs::write(dir.join(&image_name), &image).unwrap();
    fs::write(
        dir.join(format!("{image_name}.sha256")),
        format!("{}  {image_name}\n", sha256_hex(&image)),
    )
    .unwrap();
}

/// A provider app image (spec 32): an embedded kind:app manifest whose
/// entrypoint carries a runtime_requirement — the expose cross-check
/// reads it from the installed mirror.
fn provider_image(name: &str, version: &str, entrypoint: &str) -> Vec<u8> {
    let manifest = format!(
        "identity:\n  schema_version: 1\n  kind: app\n  name: {name}\n  version: {version}\n  producer: {{tool: tebako, tool_version: 0.15.9}}\n  created: \"2026-08-31T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  entrypoints:\n    - name: {entrypoint}\n      path: /app/bin/{entrypoint}\n      runtime_requirement: {{engine: ruby, constraint: \">= 3.3, < 5.0\"}}\n  platforms: universal\n  capabilities: {{exec: true, read: true}}\n",
        "0".repeat(64),
        sha(b'b')
    );
    zip_image_with_manifest(&manifest)
}

/// A registry entry whose ENTRYPOINT mirror differs from the payload
/// name (the capability-scan shape: the capability is the entrypoint,
/// never the payload name — spec 32 §1).
fn capability_registry_yaml(
    name: &str,
    version: &str,
    payload_ref: &str,
    entrypoint: &str,
) -> String {
    format!(
        "schema_version: 1\npayloads:\n  - name: {name}\n    kind: app\n    versions:\n      - version: {version}\n        platforms: universal\n        release: {{ref: {payload_ref}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [{entrypoint}]\n    default: {version}\n"
    )
}

#[test]
fn install_executable_edge_installs_the_provider_and_registers_the_expose_shims() {
    // spec 32 §1/§3/§7: the pinned edge resolves the provider into
    // payloads/, pre-stages the provider's runtime into runtimes/, and
    // registers one shim per exposed name.
    let fx = Fixture::new("execedge");
    let consumer = app_image_with_requires(
        "mn",
        "1.0",
        "  - kind: executable\n    name: xml2rfc\n    payload: xml2rfc\n    constraint: \">= 3.0\"\n    expose: [xml2rfc]\n",
    );
    let consumer_ref = fx.payload("mn-1.0.tfs", &consumer);
    let consumer_reg = fx.registry(
        "mn-registry.yaml",
        &registry_yaml("mn", "1.0", &consumer_ref, Some("1.0")),
    );
    let provider_ref = fx.payload(
        "xml2rfc-3.2.1.tfs",
        &provider_image("xml2rfc", "3.2.1", "xml2rfc"),
    );
    let provider_reg = fx.registry(
        "xml2rfc-registry.yaml",
        &registry_yaml("xml2rfc", "3.2.1", &provider_ref, Some("3.2.1")),
    );
    install::add_registry(&fx.home, &consumer_reg).unwrap();
    install::add_registry(&fx.home, &provider_reg).unwrap();
    cached_ruby_runtime(&fx);

    install::install(&fx.home, "mn", None, Some(&fx.shim_binary)).unwrap();

    // the provider is a PAYLOAD (never a runtime); the exposed command is
    // on PATH
    assert!(fx.payloads_dir().join("xml2rfc/3.2.1.tfs").is_file());
    assert!(
        shim_path(&fx.home, "mn.xml2rfc").exists(),
        "the consumer's exposed secondary is namespaced under its primary"
    );
    assert!(
        shim_path(&fx.home, "xml2rfc").exists(),
        "the provider payload's own primary shim is linked too"
    );
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains(
            "event=executable-edge-resolved consumer=mn capability=xml2rfc provider=xml2rfc version=3.2.1"
        ),
        "{journal}"
    );
    assert!(
        journal.contains(
            "event=provider-runtime-resolved provider=xml2rfc entrypoint=xml2rfc engine=ruby"
        ),
        "{journal}"
    );
}

#[test]
fn install_executable_edge_capability_scan_resolves_the_unpinned_provider() {
    // spec 32 §1 + spec 03 §8: no `payload:` pin — the capability scan
    // answers (the registry's ENTRYPOINT mirror; exactly one provider).
    let fx = Fixture::new("execedge-cap");
    let consumer = app_image_with_requires(
        "mn",
        "1.0",
        "  - kind: executable\n    name: xml2rfc\n    constraint: \">= 3.0\"\n    expose: [xml2rfc]\n",
    );
    let consumer_ref = fx.payload("mn-1.0.tfs", &consumer);
    let consumer_reg = fx.registry(
        "mn-registry.yaml",
        &registry_yaml("mn", "1.0", &consumer_ref, Some("1.0")),
    );
    let provider_ref = fx.payload(
        "xml2rfc-pkg-3.2.1.tfs",
        &provider_image("xml2rfc-pkg", "3.2.1", "xml2rfc"),
    );
    let provider_reg = fx.registry(
        "xml2rfc-registry.yaml",
        &capability_registry_yaml("xml2rfc-pkg", "3.2.1", &provider_ref, "xml2rfc"),
    );
    install::add_registry(&fx.home, &consumer_reg).unwrap();
    install::add_registry(&fx.home, &provider_reg).unwrap();
    cached_ruby_runtime(&fx);

    install::install(&fx.home, "mn", None, Some(&fx.shim_binary)).unwrap();

    assert!(fx.payloads_dir().join("xml2rfc-pkg/3.2.1.tfs").is_file());
    assert!(shim_path(&fx.home, "mn.xml2rfc").exists());
    assert!(shim_path(&fx.home, "xml2rfc").exists());
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains("provider=xml2rfc-pkg version=3.2.1"),
        "{journal}"
    );
}

#[test]
fn install_executable_edge_ambiguous_provider_is_a_named_error() {
    // spec 03 §8 + spec 32 §1: an unpinned capability with two registry
    // providers never guesses — the `payload:` pin is the escape hatch.
    let fx = Fixture::new("execedge-amb");
    let consumer = app_image_with_requires(
        "mn",
        "1.0",
        "  - kind: executable\n    name: xml2rfc\n    constraint: \">= 3.0\"\n    expose: [xml2rfc]\n",
    );
    let consumer_ref = fx.payload("mn-1.0.tfs", &consumer);
    let consumer_reg = fx.registry(
        "mn-registry.yaml",
        &registry_yaml("mn", "1.0", &consumer_ref, Some("1.0")),
    );
    let a_ref = fx.payload(
        "xml2rfc-a-3.2.1.tfs",
        &provider_image("xml2rfc-a", "3.2.1", "xml2rfc"),
    );
    let a_reg = fx.registry(
        "a-registry.yaml",
        &capability_registry_yaml("xml2rfc-a", "3.2.1", &a_ref, "xml2rfc"),
    );
    let b_ref = fx.payload(
        "xml2rfc-b-3.2.1.tfs",
        &provider_image("xml2rfc-b", "3.2.1", "xml2rfc"),
    );
    let b_reg = fx.registry(
        "b-registry.yaml",
        &capability_registry_yaml("xml2rfc-b", "3.2.1", &b_ref, "xml2rfc"),
    );
    install::add_registry(&fx.home, &consumer_reg).unwrap();
    install::add_registry(&fx.home, &a_reg).unwrap();
    install::add_registry(&fx.home, &b_reg).unwrap();

    let err = install::install(&fx.home, "mn", None, Some(&fx.shim_binary)).unwrap_err();
    assert!(err.message.contains("AmbiguousProvider"), "{err:?}");
    assert!(err.message.contains("xml2rfc-a"), "{err:?}");
    assert!(err.message.contains("xml2rfc-b"), "{err:?}");
    assert!(err.message.contains("payload:"), "{err:?}");
    // neither provider was installed — the scan precedes any fetch
    assert!(!fx.payloads_dir().join("xml2rfc-a").exists());
    assert!(!fx.payloads_dir().join("xml2rfc-b").exists());
}

#[test]
fn install_executable_edge_expose_outside_the_provider_surface_is_a_named_error() {
    // spec 32 §7: exposing a name the provider never declares is the
    // payload author's error — caught at install, before any user hits it.
    let fx = Fixture::new("execedge-bad");
    let consumer = app_image_with_requires(
        "mn",
        "1.0",
        "  - kind: executable\n    name: xml2rfc\n    payload: xml2rfc\n    constraint: \">= 3.0\"\n    expose: [xml2rfc]\n",
    );
    let consumer_ref = fx.payload("mn-1.0.tfs", &consumer);
    let consumer_reg = fx.registry(
        "mn-registry.yaml",
        &registry_yaml("mn", "1.0", &consumer_ref, Some("1.0")),
    );
    // the provider declares a DIFFERENT entrypoint
    let provider_ref = fx.payload(
        "xml2rfc-3.2.1.tfs",
        &provider_image("xml2rfc", "3.2.1", "other"),
    );
    let provider_reg = fx.registry(
        "xml2rfc-registry.yaml",
        &capability_registry_yaml("xml2rfc", "3.2.1", &provider_ref, "other"),
    );
    install::add_registry(&fx.home, &consumer_reg).unwrap();
    install::add_registry(&fx.home, &provider_reg).unwrap();

    let err = install::install(&fx.home, "mn", None, Some(&fx.shim_binary)).unwrap_err();
    assert!(
        err.message.contains("declares no such entrypoint"),
        "{err:?}"
    );
    assert!(err.message.contains("xml2rfc"), "{err:?}");
}

#[test]
fn install_executable_edge_mount_axis_installs_the_provider_without_spawn_checks() {
    // spec 32 §1: the mount axis alone co-mounts — the provider installs
    // like a toolkit/data edge; no expose, no spawn-surface cross-check,
    // no runtime pre-stage.
    let fx = Fixture::new("execedge-mount");
    let consumer = app_image_with_requires(
        "mn",
        "1.0",
        "  - kind: executable\n    name: pandoc\n    payload: pandoc\n    constraint: \">= 3.0\"\n    mount: /opt/pandoc\n",
    );
    let consumer_ref = fx.payload("mn-1.0.tfs", &consumer);
    let consumer_reg = fx.registry(
        "mn-registry.yaml",
        &registry_yaml("mn", "1.0", &consumer_ref, Some("1.0")),
    );
    let provider_ref = fx.payload("pandoc-3.5.tfs", &provider_image("pandoc", "3.5", "pandoc"));
    let provider_reg = fx.registry(
        "pandoc-registry.yaml",
        &registry_yaml("pandoc", "3.5", &provider_ref, Some("3.5")),
    );
    install::add_registry(&fx.home, &consumer_reg).unwrap();
    install::add_registry(&fx.home, &provider_reg).unwrap();

    install::install(&fx.home, "mn", None, Some(&fx.shim_binary)).unwrap();

    assert!(fx.payloads_dir().join("pandoc/3.5.tfs").is_file());
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal
            .contains("event=executable-edge-resolved consumer=mn capability=pandoc provider=pandoc version=3.5"),
        "{journal}"
    );
    // no expose ⇒ no runtime pre-stage (no cached ruby runtime exists
    // here — a pre-stage attempt would have failed the install)
    assert!(
        !journal.contains("event=provider-runtime-resolved"),
        "{journal}"
    );
}

// ---------------------------------------------------------------------
// withdrawn registry rows (spec 04 §2 — a selected withdrawn row is a
// named refusal, never a silent skip, never a fallback to it)
// ---------------------------------------------------------------------

/// A registry whose newest version (and default) is `status: withdrawn`.
fn withdrawn_registry_yaml(name: &str, ok_ref: &str, bad_ref: &str) -> String {
    format!(
        "schema_version: 1\npayloads:\n  - name: {name}\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {ok_ref}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [{name}]\n      - version: 1.1\n        status: withdrawn\n        platforms: universal\n        release: {{ref: {bad_ref}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [{name}]\n    default: 1.1\n"
    )
}

#[test]
fn withdrawn_selected_version_is_a_named_refusal() {
    let fx = Fixture::new("withdrawn");
    let ok_ref = fx.payload("app-1.0.tfs", b"v1.0-bytes");
    let bad_ref = fx.payload("app-1.1.tfs", b"v1.1-yanked-bytes");
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &withdrawn_registry_yaml("app", &ok_ref, &bad_ref),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();

    // exact pin of the withdrawn row → WithdrawnPayload, exit 69
    let err = install::install(&fx.home, "app@1.1", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 69, "{err:?}");
    assert!(err.message.contains("WithdrawnPayload"), "{err:?}");
    assert!(
        err.message.contains("'app' version '1.1'"),
        "the refusal names the payload and version: {err:?}"
    );

    // the default IS the withdrawn row → the same refusal (never a
    // fallback to the yanked bytes)
    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 69, "{err:?}");
    assert!(err.message.contains("WithdrawnPayload"), "{err:?}");

    // nothing was fetched or cached from the yanked line
    assert!(!fx.payloads_dir().join("app").exists());

    // a non-selected withdrawn row is inert: pinning the healthy version
    // installs it
    let out = install::install(&fx.home, "app@1.0", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.version, "1.0");
    assert_eq!(fs::read(&out.path).unwrap(), entry_image(b"v1.0-bytes"));
}

#[test]
fn dep_walk_newest_satisfying_withdrawn_is_the_named_refusal() {
    // The dependency edge picks the newest satisfying version
    // status-blind; when that pick is withdrawn the refusal surfaces
    // — never a silent skip to an older one.
    let fx = Fixture::new("depwithdrawn");
    let i130 = fx.payload("inkscape-1.3.0.tfs", &toolkit_image("inkscape", "1.3.0"));
    let i140 = fx.payload("inkscape-1.4.0.tfs", &toolkit_image("inkscape", "1.4.0"));
    let yaml = format!(
        "schema_version: 1\npayloads:\n  - name: inkscape\n    kind: toolkit\n    versions:\n      - version: 1.3.0\n        platforms: universal\n        release: {{ref: {i130}}}\n      - version: 1.4.0\n        status: withdrawn\n        platforms: universal\n        release: {{ref: {i140}}}\n"
    );
    let inkscape_reg = fx.registry("inkscape-registry.yaml", &yaml);
    install::add_registry(&fx.home, &inkscape_reg).unwrap();

    let app_image = app_image_with_requires(
        "app",
        "1.0",
        "  - kind: toolkit\n    name: inkscape\n    constraint: \">= 1.3\"\n    mount: /opt/inkscape\n",
    );
    let app_ref = fx.payload("app-1.0.tfs", &app_image);
    let app_reg = fx.registry(
        "app-registry.yaml",
        &registry_yaml("app", "1.0", &app_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &app_reg).unwrap();

    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 69, "{err:?}");
    assert!(err.message.contains("WithdrawnPayload"), "{err:?}");
    assert!(
        err.message.contains("'inkscape' version '1.4.0'"),
        "{err:?}"
    );
    // the older satisfying version was NOT silently installed instead
    assert!(!fx.payloads_dir().join("inkscape/1.3.0.tfs").exists());
}

// ---------------------------------------------------------------------
// per-registry require_signed (spec 37 §2.2): the resolving registry's
// book entry fails closed on rows without a verifying signature — the
// registry-scoped form of TEBAKO_REQUIRE_SIGNED=1
// ---------------------------------------------------------------------

/// A book-entry registration carrying §2.2's policy flag under `name`.
fn require_signed_opts(name: &str) -> tebako_shim::config::AddRegistryOptions {
    tebako_shim::config::AddRegistryOptions {
        name: Some(name.to_string()),
        require_signed: true,
        default: false,
        ..tebako_shim::config::AddRegistryOptions::default()
    }
}

#[test]
fn require_signed_registry_refuses_unsigned_rows() {
    let fx = Fixture::new("reqreg");
    let payload_ref = fx.payload("app-1.0.tfs", b"plain-bytes");
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &registry_yaml("app", "1.0", &payload_ref, Some("1.0")),
    );
    install::add_registry_opts(
        &fx.home,
        &reg_ref,
        &require_signed_opts("priv"),
        install::SigningConsent::Unattended,
    )
    .unwrap();

    // the bare form resolves through the flagged registry → exit 70
    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 70, "{err:?}");
    assert!(err.message.contains("UnsignedRegistryPayload"), "{err:?}");
    assert!(
        err.message.contains("'priv'"),
        "the refusing registry is named by its alias: {err:?}"
    );
    assert!(!fx.payloads_dir().join("app/1.0.tfs").exists());
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap_or_default();
    assert!(
        !journal.contains("event=legacy-unsigned-accepted"),
        "the fail-closed path never rides the legacy acceptance: {journal}"
    );

    // the qualified form rides the same policy
    let err = install::install(&fx.home, "priv/app", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 70, "{err:?}");
    assert!(err.message.contains("UnsignedRegistryPayload"), "{err:?}");

    // dropping the flag (an in-place policy update) restores the legacy
    // warn path — the policy is the book entry's, nothing global
    let opts = tebako_shim::config::AddRegistryOptions {
        name: Some("priv".to_string()),
        require_signed: false,
        default: false,
        ..tebako_shim::config::AddRegistryOptions::default()
    };
    let (outcome, _) = install::add_registry_opts(
        &fx.home,
        &reg_ref,
        &opts,
        install::SigningConsent::Unattended,
    )
    .unwrap();
    assert_eq!(outcome, tebako_shim::config::AddRegistryOutcome::Updated);
    install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert!(fx.payloads_dir().join("app/1.0.tfs").exists());
}

#[test]
fn require_signed_registry_accepts_verifying_rows() {
    let (fx, payload_ref, asc_ref, public_key, keyid) = signed_fixture("reqreg-signed");
    tebako_signer::register_trusted(&fx.home, &public_key).unwrap();
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &signed_registry(&payload_ref, &asc_ref, &keyid),
    );
    install::add_registry_opts(
        &fx.home,
        &reg_ref,
        &require_signed_opts("priv"),
        install::SigningConsent::Unattended,
    )
    .unwrap();

    // §2.2 refuses ABSENT signatures; a verifying row sails through
    let out = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.signer.as_deref(), Some(keyid.as_str()));
    assert!(fx.payloads_dir().join("app/1.0.tfs").exists());
}

#[test]
fn require_signed_registry_governs_dependency_edges() {
    let fx = Fixture::new("reqreg-edge");
    let app_image = app_image_with_requires(
        "app",
        "1.0",
        "  - kind: toolkit\n    name: inkscape\n    constraint: \">= 1.3\"\n    mount: /opt/inkscape\n",
    );
    let app_ref = fx.payload("app-1.0.tfs", &app_image);
    // the CONSUMER's registry is unflagged — §2.2's policy is the
    // PROVIDER's (every install whose plan resolves THROUGH the flagged
    // registry, the closure walk included)
    let app_reg = fx.registry(
        "app-registry.yaml",
        &registry_yaml("app", "1.0", &app_ref, Some("1.0")),
    );
    let inkscape_ref = fx.payload("inkscape-1.4.3.tfs", &toolkit_image("inkscape", "1.4.3"));
    let inkscape_reg = fx.registry(
        "inkscape-registry.yaml",
        &versions_registry_yaml("inkscape", "toolkit", &[("1.4.3", &inkscape_ref)]),
    );
    install::add_registry(&fx.home, &app_reg).unwrap();
    install::add_registry_opts(
        &fx.home,
        &inkscape_reg,
        &require_signed_opts("priv"),
        install::SigningConsent::Unattended,
    )
    .unwrap();

    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 70, "{err:?}");
    assert!(err.message.contains("UnsignedRegistryPayload"), "{err:?}");
    assert!(
        err.message.contains("'priv'"),
        "the provider's registry is named: {err:?}"
    );
    assert!(!fx.payloads_dir().join("inkscape/1.4.3.tfs").exists());
}

// ---------- channel: oci row resolution (spec 38 §11) ----------

/// A per-triplet registry row for the HOST triplet: `oci` present or
/// absent per the leg — the fail-closed assertions need the select() to
/// land on a row on every CI platform.
fn per_triplet_registry_yaml(name: &str, version: &str, oci: Option<&str>) -> String {
    let triplet = tpkg::Platform::host().as_triplet();
    let oci_field = oci
        .map(|locator| format!(", oci: '{locator}'"))
        .unwrap_or_default();
    format!(
        "schema_version: 1\npayloads:\n  - name: {name}\n    kind: app\n    versions:\n      - version: {version}\n        platforms:\n          {triplet}: {{artifact: {name}-{version}-x.tfs, sha256: '{sha}'{oci_field}}}\n        release: {{ref: 'tfs:github:acme/{name}:{version}'}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [{name}]\n    default: {version}\n",
        sha = "0".repeat(64)
    )
}

fn oci_channel_opts() -> tebako_shim::config::AddRegistryOptions {
    tebako_shim::config::AddRegistryOptions {
        channel: Some(tebako_shim::config::BookChannel::Oci),
        ..tebako_shim::config::AddRegistryOptions::default()
    }
}

#[test]
fn channel_oci_resolves_the_rows_oci_locator() {
    let fx = Fixture::new("chanoci");
    // The row's oci: locator names a loopback registry nothing listens
    // on: reaching the CONNECT failure proves the plan resolved the OCI
    // channel (a release.ref fallback would have named the github
    // service instead).
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &per_triplet_registry_yaml("app", "1.0", Some("tfs+oci://127.0.0.1:9/mirror/app:1.0-x")),
    );
    install::add_registry_opts(
        &fx.home,
        &reg_ref,
        &oci_channel_opts(),
        install::SigningConsent::Unattended,
    )
    .unwrap();
    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    // The exact failure depends on the host's docker config (a
    // credsStore answers 65 before the connect; without one the
    // connection refused is a 69) — either way the OCI channel's
    // locator is the one the failure names, never the release.ref.
    assert!(
        err.message.contains("127.0.0.1:9"),
        "the OCI channel's locator is the one resolved: {err:?}"
    );
    assert!(!err.message.contains("github"), "{err:?}");
}

#[test]
fn channel_oci_fails_closed_on_a_row_without_the_oci_locator() {
    let fx = Fixture::new("chanoci-missing");
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &per_triplet_registry_yaml("app", "1.0", None),
    );
    install::add_registry_opts(
        &fx.home,
        &reg_ref,
        &oci_channel_opts(),
        install::SigningConsent::Unattended,
    )
    .unwrap();
    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("channel: oci"), "{err:?}");
    assert!(err.message.contains("carries no `oci:` locator"), "{err:?}");
    assert!(
        err.message.contains(&reg_ref),
        "the registry is named: {err:?}"
    );
    assert!(err.message.contains("app 1.0"), "the row is named: {err:?}");
}

#[test]
fn channel_oci_fails_closed_on_a_universal_row() {
    let fx = Fixture::new("chanoci-univ");
    let payload_ref = fx.payload("app-1.0.tfs", b"app-bytes");
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &registry_yaml("app", "1.0", &payload_ref, Some("1.0")),
    );
    install::add_registry_opts(
        &fx.home,
        &reg_ref,
        &oci_channel_opts(),
        install::SigningConsent::Unattended,
    )
    .unwrap();
    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("universal"), "{err:?}");
    assert!(err.message.contains("channel: oci"), "{err:?}");
}

#[test]
fn a_row_without_the_channel_declaration_never_reads_the_oci_field() {
    let fx = Fixture::new("chanoci-off");
    // The SAME row shape (an oci: mirror present) resolves through the
    // primary release.ref when the book declares no channel — spec 38
    // §11's declared-never-probed law, bit for bit. The release.ref is
    // the github service here: the failure names it, never the OCI
    // host.
    let reg_ref = fx.registry(
        "tpkg-registry.yaml",
        &per_triplet_registry_yaml("app", "1.0", Some("tfs+oci://127.0.0.1:9/mirror/app:1.0-x")),
    );
    install::add_registry(&fx.home, &reg_ref).unwrap();
    let err = install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap_err();
    assert!(
        !err.message.contains("127.0.0.1:9"),
        "the oci: field is inert without the declaration: {err:?}"
    );
}

/// A mountable manifest-less image whose single entry carries `bytes`:
/// install reads it cleanly and synthesizes the mirror from the
/// registry's tier-3 fields (the loud note). Plain fake bytes stopped
/// being acceptable payload fixtures when the reader began failing
/// closed on unmountable images (tebako#744).
fn entry_image(bytes: &[u8]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    writer.start_file("payload", options).unwrap();
    writer.write_all(bytes).unwrap();
    writer.finish().unwrap().into_inner()
}

// ---------------------------------------------------------------------
// the runtime-own command surface (spec 07 §10) — `tebako install
// <engine>[:<command>]`
// ---------------------------------------------------------------------

/// A cached runtime store entry whose env image is a REAL zip image
/// carrying a kind:runtime manifest with the given spawn entrypoints AND
/// a /lib/tebako/layout.yaml declaring `interpreter` (the wrapper
/// pattern's default entry — the bare install form's name source).
fn cached_engine_runtime(
    fx: &Fixture,
    engine: &str,
    entrypoints: &[&str],
    interpreter: Option<&str>,
) {
    let platform = tebako_shim::runtime::platform_string();
    let dir = fx
        .home
        .join("runtimes")
        .join(format!("{engine}-21.0.8-0.3.0-{platform}"));
    fs::create_dir_all(&dir).unwrap();
    let exe = format!(
        "tebako-runtime-0.3.0-21.0.8-{platform}{}",
        tebako_shim::runtime::exe_suffix()
    );
    fs::write(dir.join(&exe), b"fake runtime exe\n").unwrap();
    fs::write(
        dir.join("sha256"),
        format!("{}  {exe}\n", sha256_hex(b"fake runtime exe\n")),
    )
    .unwrap();
    let eps: String = entrypoints
        .iter()
        .map(|e| format!("    - {{name: {e}, path: /bin/{e}}}\n"))
        .collect();
    let manifest = format!(
        "identity:\n  schema_version: 1\n  kind: runtime\n  name: tebako-runtime-{engine}\n  version: \"21.0.8\"\n  producer: {{tool: tebako, tool_version: 0.15.9}}\n  created: \"2026-08-31T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  provides: {{engine: {engine}, version: \"21.0.8\", abi_line: \"21\", platform: aarch64-macos}}\n  built_from: {{src_sha256: {}, patch_set: v1}}\n  entrypoints:\n{eps}  capabilities: {{exec: true, read: true, runtime: true}}\n",
        "0".repeat(64),
        sha(b'b'),
        sha(b'c')
    );
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for dir in ["__tpkg__/", "lib/", "lib/tebako/", "bin/"] {
        writer.add_directory(dir, options).unwrap();
    }
    writer
        .start_file("__tpkg__/manifest.yaml", options)
        .unwrap();
    writer.write_all(manifest.as_bytes()).unwrap();
    if let Some(interp) = interpreter {
        writer
            .start_file("lib/tebako/layout.yaml", options)
            .unwrap();
        writer
            .write_all(format!("interpreter: {interp}\n").as_bytes())
            .unwrap();
    }
    let image = writer.finish().unwrap().into_inner();
    let image_name = format!("tebako-runtime-0.3.0-21.0.8-{platform}.tfs");
    fs::write(dir.join(&image_name), &image).unwrap();
    fs::write(
        dir.join(format!("{image_name}.sha256")),
        format!("{}  {image_name}\n", sha256_hex(&image)),
    )
    .unwrap();
}

#[test]
fn install_engine_bare_registers_the_default_entry() {
    // spec 07 §10: the bare form registers the DEFAULT entry's name — the
    // declared entrypoint whose path IS layout.interpreter (the openjdk
    // shape: engine openjdk, default command java), and the wire token is
    // the reserved `self`.
    let fx = Fixture::new("ro-install-bare");
    cached_engine_runtime(&fx, "openjdk", &["java", "keytool"], Some("/bin/java"));

    let out = install::install(&fx.home, "openjdk", None, Some(&fx.shim_binary)).unwrap();

    assert_eq!(out.name, "openjdk");
    assert_eq!(out.version, "21.0.8");
    assert_eq!(out.commands, vec!["java"]);
    assert_eq!(out.status, tebako_resolve::InstallStatus::Hit);
    assert!(shim_path(&fx.home, "java").exists());
    assert!(
        !shim_path(&fx.home, "keytool").exists(),
        "only the default entry links"
    );
    let claim = tebako_shim::runtime_own::claim_for(&fx.home, "java")
        .unwrap()
        .expect("the claim is recorded");
    assert_eq!(claim.engine, "openjdk");
    assert_eq!(claim.entry, "self");
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=runtime-own-install engine=openjdk"),
        "{journal}"
    );
    assert!(
        journal.contains("event=runtime-own-shim command=java engine=openjdk entry=self"),
        "{journal}"
    );
}

#[test]
fn install_engine_bare_falls_back_to_the_engine_name() {
    // The linked pattern (no layout.interpreter — ruby's shape): the
    // default entry's name is the engine name itself.
    let fx = Fixture::new("ro-install-linked");
    cached_engine_runtime(&fx, "jruby", &["jruby"], None);

    let out = install::install(&fx.home, "jruby", None, Some(&fx.shim_binary)).unwrap();

    assert_eq!(out.commands, vec!["jruby"]);
    let claim = tebako_shim::runtime_own::claim_for(&fx.home, "jruby")
        .unwrap()
        .unwrap();
    assert_eq!(claim.entry, "self");
}

#[test]
fn install_engine_command_form_validates_the_spawn_surface() {
    let fx = Fixture::new("ro-install-cmd");
    cached_engine_runtime(&fx, "openjdk", &["java", "keytool"], Some("/bin/java"));

    let out = install::install(&fx.home, "openjdk:keytool", None, Some(&fx.shim_binary)).unwrap();

    assert_eq!(out.commands, vec!["keytool"]);
    assert!(shim_path(&fx.home, "keytool").exists());
    let claim = tebako_shim::runtime_own::claim_for(&fx.home, "keytool")
        .unwrap()
        .unwrap();
    assert_eq!(claim.engine, "openjdk");
    assert_eq!(
        claim.entry, "keytool",
        "the command form's token is the command"
    );

    // An undeclared command is the named error, listing the declared set.
    let err = install::install(&fx.home, "openjdk:javac", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("javac"), "{err:?}");
    assert!(err.message.contains("java, keytool"), "{err:?}");
    assert!(
        !shim_path(&fx.home, "javac").exists(),
        "a refused command never links"
    );
}

#[test]
fn install_engine_refuses_a_payload_claimed_name() {
    // The collision rule: the command name a payload provides is refused
    // BEFORE anything downloads or links.
    let fx = Fixture::new("ro-install-collision");
    cached_engine_runtime(&fx, "openjdk", &["java", "keytool"], Some("/bin/java"));
    let app_ref = fx.payload("app-1.0.tfs", b"app-bytes");
    let app_reg = fx.registry(
        "app-registry.yaml",
        &registry_yaml("keytool", "1.0", &app_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &app_reg).unwrap();
    install::install(&fx.home, "keytool", None, Some(&fx.shim_binary)).unwrap();

    let err =
        install::install(&fx.home, "openjdk:keytool", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("keytool"), "{err:?}");
    assert!(err.message.contains("payload"), "{err:?}");
    // The payload's own shim stands (never displaced by a refusal).
    assert!(shim_path(&fx.home, "keytool").exists());
    assert!(
        tebako_shim::runtime_own::claim_for(&fx.home, "keytool")
            .unwrap()
            .is_none(),
        "no runtime-own claim was recorded"
    );
}

#[test]
fn install_engine_unknown_engine_falls_through_to_the_nickname_walk() {
    // A bare engine-shaped token nothing answers is a payload nickname —
    // the nickname path's named error (registered registries listed).
    let fx = Fixture::new("ro-install-unknown");
    let err = install::install(&fx.home, "cobol", None, Some(&fx.shim_binary)).unwrap_err();
    assert!(
        err.message
            .contains("no registered registry carries a payload named 'cobol'"),
        "{err:?}"
    );
}

#[test]
fn a_later_payload_install_displaces_the_runtime_own_claim_loudly() {
    // spec 07 §10's collision rule, install side: the payload's claim on
    // the name displaces the runtime-own claim with a surfaced note.
    let fx = Fixture::new("ro-displace");
    cached_engine_runtime(&fx, "openjdk", &["java"], Some("/bin/java"));
    install::install(&fx.home, "openjdk", None, Some(&fx.shim_binary)).unwrap();
    assert!(
        tebako_shim::runtime_own::claim_for(&fx.home, "java")
            .unwrap()
            .is_some(),
        "the claim stands before the payload install"
    );

    let app_ref = fx.payload("app-1.0.tfs", b"app-bytes");
    let app_reg = fx.registry(
        "app-registry.yaml",
        &registry_yaml("java", "1.0", &app_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &app_reg).unwrap();
    let out = install::install(&fx.home, "java", None, Some(&fx.shim_binary)).unwrap();

    assert!(
        out.notes
            .iter()
            .any(|n| n.contains("displaces the runtime-own claim") && n.contains("openjdk")),
        "the displacement note surfaces: {:?}",
        out.notes
    );
    assert!(
        tebako_shim::runtime_own::claim_for(&fx.home, "java")
            .unwrap()
            .is_none(),
        "the payload's claim displaced the runtime-own one"
    );
}

// ---------------------------------------------------------------------
// spec 07 §1a — the namespaced shim exposure, collision matrix, alias
// verbs, expose_primary, and the metanorma-fontist / host-fontist guard.
// ---------------------------------------------------------------------

fn single_entry_image(name: &str, version: &str, entry: &str) -> Vec<u8> {
    let manifest = format!(
        "identity:\n  schema_version: 1\n  kind: app\n  name: {name}\n  version: \"{version}\"\n  producer: {{tool: tebako, tool_version: 0.15.9}}\n  created: \"2026-12-20T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  entrypoints:\n    - name: {entry}\n      path: /app/bin/{entry}\n      runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n  platforms: universal\n  capabilities: {{exec: true, read: true}}\n",
        "0".repeat(64),
        sha(b'b')
    );
    zip_image_with_manifest(&manifest)
}

fn suite_entry_image(name: &str, version: &str, entries: &[&str]) -> Vec<u8> {
    let eps = entries
        .iter()
        .map(|e| {
            format!(
                "    - name: {e}\n      path: /app/bin/{e}\n      runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n"
            )
        })
        .collect::<String>();
    let manifest = format!(
        "identity:\n  schema_version: 1\n  kind: app\n  name: {name}\n  version: \"{version}\"\n  producer: {{tool: tebako, tool_version: 0.15.9}}\n  created: \"2026-12-20T00:00:00Z\"\n  digest:\n    tree_hash: \"sha256:{}\"\n    blob_sha256: \"{}\"\n  signing: {{state: unsigned}}\n  encryption: {{state: none}}\nprovides:\n  entrypoints:\n{eps}  platforms: universal\n  capabilities: {{exec: true, read: true}}\n",
        "0".repeat(64),
        sha(b'b')
    );
    zip_image_with_manifest(&manifest)
}

/// The conflict fixture: two payloads with the same bare primary
/// `pandoc` (pandora 1.0.0 and pandorc 1.2.0).
fn conflict_fixture(tag: &str) -> Fixture {
    let fx = Fixture::new(tag);
    let a_ref = fx.payload(
        "pandora-1.0.0.tfs",
        &single_entry_image("pandora", "1.0.0", "pandoc"),
    );
    let b_ref = fx.payload(
        "pandorc-1.2.0.tfs",
        &single_entry_image("pandorc", "1.2.0", "pandoc"),
    );
    let yaml = format!(
        "schema_version: 1\npayloads:\n  - name: pandora\n    kind: app\n    versions:\n      - version: 1.0.0\n        platforms: universal\n        release: {{ref: {a_ref}}}\n        entrypoints: [pandoc]\n    default: 1.0.0\n  - name: pandorc\n    kind: app\n    versions:\n      - version: 1.2.0\n        platforms: universal\n        release: {{ref: {b_ref}}}\n        entrypoints: [pandoc]\n    default: 1.2.0\n"
    );
    install::add_registry(&fx.home, &fx.registry("tpkg-registry.yaml", &yaml)).unwrap();
    fx
}

#[test]
fn bare_vs_bare_conflict_names_both_origins_and_the_three_verbs() {
    let fx = conflict_fixture("conflict-error");
    install::install(&fx.home, "pandora", None, Some(&fx.shim_binary)).unwrap();
    assert!(shim_path(&fx.home, "pandoc").exists());

    let err = install::install(&fx.home, "pandorc", None, Some(&fx.shim_binary)).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    let text = err.to_string();
    for want in [
        "pandoc",
        "pandora",
        "1.0.0",
        "pandorc",
        "1.2.0",
        "--keep",
        "--replace",
        "--as",
    ] {
        assert!(text.contains(want), "{want} missing from: {text}");
    }
}

#[test]
fn conflict_keep_stays_and_journals() {
    let fx = conflict_fixture("conflict-keep");
    install::install(&fx.home, "pandora", None, Some(&fx.shim_binary)).unwrap();
    let out = install::install_selected_with_policy(
        &fx.home,
        "pandorc",
        None,
        Some(&fx.shim_binary),
        &install::ShimSelection::Declared,
        &install::ConflictPolicy::Keep,
    )
    .unwrap();
    assert!(out.commands.is_empty(), "{:?}", out.commands);
    assert!(
        out.notes
            .iter()
            .any(|n| n.contains("kept the standing owner")),
        "{:?}",
        out.notes
    );
    assert!(shim_path(&fx.home, "pandoc").exists());
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=shim-conflict-keep name=pandoc"),
        "{journal}"
    );
    assert!(
        journal.contains("standing=payload \"pandora\" 1.0.0"),
        "{journal}"
    );
    // The standing owner remains the resolved provider.
    let mut ctx = tebako_shim::Ctx {
        home: fx.home.clone(),
        cwd: fx.dir.clone(),
        env: Default::default(),
    };
    ctx.env
        .insert("TEBAKO_PANDOC_VERSION".into(), "1.0.0".into());
    assert_eq!(
        tebako_shim::resolve::resolve("pandoc", &ctx)
            .unwrap()
            .payload_name,
        "pandora"
    );
}

#[test]
fn conflict_replace_moves_the_shim_and_journals() {
    let fx = conflict_fixture("conflict-replace");
    install::install(&fx.home, "pandora", None, Some(&fx.shim_binary)).unwrap();
    let out = install::install_selected_with_policy(
        &fx.home,
        "pandorc",
        None,
        Some(&fx.shim_binary),
        &install::ShimSelection::Declared,
        &install::ConflictPolicy::Replace,
    )
    .unwrap();
    assert_eq!(out.commands, vec!["pandoc"]);
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=shim-conflict-replace name=pandoc"),
        "{journal}"
    );
    assert!(
        journal.contains("standing=payload \"pandora\" 1.0.0"),
        "{journal}"
    );
    let mut ctx = tebako_shim::Ctx {
        home: fx.home.clone(),
        cwd: fx.dir.clone(),
        env: Default::default(),
    };
    ctx.env
        .insert("TEBAKO_PANDOC_VERSION".into(), "1.2.0".into());
    let res = tebako_shim::resolve::resolve("pandoc", &ctx).unwrap();
    assert_eq!(res.payload_name, "pandorc");
    assert_eq!(res.version, "1.2.0");
}

#[test]
fn conflict_as_exposes_the_newcomer_under_a_chosen_name_and_renames_its_namespace() {
    // The bare-namespace conflict on `metanorma`; --as renames the
    // newcomer's primary AND its namespaced secondary.
    let fx = Fixture::new("conflict-as");
    let a_ref = fx.payload(
        "metanorma-1.0.0.tfs",
        &single_entry_image("metanorma", "1.0.0", "metanorma"),
    );
    let b_ref = fx.payload(
        "metanorma-alt-2.0.0.tfs",
        &suite_entry_image("metanorma-alt", "2.0.0", &["metanorma", "fontist"]),
    );
    let yaml = format!(
        "schema_version: 1\npayloads:\n  - name: metanorma\n    kind: app\n    versions:\n      - version: 1.0.0\n        platforms: universal\n        release: {{ref: {a_ref}}}\n        entrypoints: [metanorma]\n    default: 1.0.0\n  - name: metanorma-alt\n    kind: app\n    versions:\n      - version: 2.0.0\n        platforms: universal\n        release: {{ref: {b_ref}}}\n        entrypoints: [metanorma, fontist]\n    default: 2.0.0\n"
    );
    install::add_registry(&fx.home, &fx.registry("tpkg-registry.yaml", &yaml)).unwrap();
    install::install(&fx.home, "metanorma", None, Some(&fx.shim_binary)).unwrap();

    let out = install::install_selected_with_policy(
        &fx.home,
        "metanorma-alt",
        None,
        Some(&fx.shim_binary),
        &install::ShimSelection::Declared,
        &install::ConflictPolicy::As("metanorma-new".to_string()),
    )
    .unwrap();
    assert_eq!(out.commands, vec!["metanorma-new", "metanorma-new.fontist"]);
    assert!(
        shim_path(&fx.home, "metanorma").exists(),
        "standing primary stays"
    );
    assert!(shim_path(&fx.home, "metanorma-new").exists());
    assert!(shim_path(&fx.home, "metanorma-new.fontist").exists());
    assert!(!shim_path(&fx.home, "metanorma.fontist").exists());
    let journal = fs::read_to_string(fx.home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=shim-conflict-rename name=metanorma as=metanorma-new"),
        "{journal}"
    );
    let aliases = tebako_shim::config::load_aliases(&fx.home).unwrap();
    assert!(matches!(
        aliases.get("metanorma-new"),
        Some(tebako_shim::config::AliasTarget::Payload { payload, entry })
            if payload.as_str() == "metanorma-alt" && entry.as_str() == "metanorma"
    ));

    let mut ctx = tebako_shim::Ctx {
        home: fx.home.clone(),
        cwd: fx.dir.clone(),
        env: Default::default(),
    };
    ctx.env
        .insert("TEBAKO_METANORMA_NEW_VERSION".into(), "2.0.0".into());
    let res = tebako_shim::resolve::resolve("metanorma-new.fontist", &ctx).unwrap();
    assert_eq!(res.payload_name, "metanorma-alt");
    assert_eq!(res.entrypoint_name, "fontist");
}

#[test]
fn metanorma_fontist_fixture_never_shadows_a_host_fontist() {
    // The end-to-end guard: a payload with primary `metanorma` and
    // secondary `fontist` exposes `metanorma.fontist` — no bare
    // `fontist` shim exists, so the host's fontist keeps its PATH name.
    let fx = Fixture::new("fontist-guard");
    let image = suite_entry_image("metanorma", "1.0.0", &["metanorma", "fontist"]);
    let payload_ref = fx.payload("metanorma-1.0.0.tfs", &image);
    let yaml = format!(
        "schema_version: 1\npayloads:\n  - name: metanorma\n    kind: app\n    versions:\n      - version: 1.0.0\n        platforms: universal\n        release: {{ref: {payload_ref}}}\n        entrypoints: [metanorma, fontist]\n    default: 1.0.0\n"
    );
    install::add_registry(&fx.home, &fx.registry("tpkg-registry.yaml", &yaml)).unwrap();
    let out = install::install(&fx.home, "metanorma", None, Some(&fx.shim_binary)).unwrap();
    assert_eq!(out.commands, vec!["metanorma", "metanorma.fontist"]);
    assert!(shim_path(&fx.home, "metanorma").exists());
    assert!(shim_path(&fx.home, "metanorma.fontist").exists());
    assert!(
        !shim_path(&fx.home, "fontist").exists(),
        "the payload's fontist secondary must not claim the bare host name"
    );

    // A host fontist outside the shim dir still resolves first/at all.
    let host = fx.dir.join("hostbin");
    fs::create_dir_all(&host).unwrap();
    let host_fontist = host.join("fontist");
    fs::write(&host_fontist, b"#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&host_fontist, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let shims = fx.home.join("shims");
    let path = std::env::join_paths([shims.as_path(), host.as_path()])
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let env = std::collections::BTreeMap::from([("PATH".to_string(), path)]);
    let shadow = tebako_shim::namespace::host_resolution(&env, &fx.home, "fontist")
        .expect("host fontist resolves");
    assert_eq!(shadow.existing(), host_fontist.as_path());
}

#[test]
fn expose_primary_exposes_the_marked_depended_name_bare() {
    let fx = Fixture::new("expose-primary");
    let app_image = app_image_with_requires(
        "app",
        "1.0",
        "  - kind: runtime\n    engine: java\n    constraint: \">= 21\"\n    expose: [java, keytool]\n    expose_primary: [java]\n",
    );
    let app_ref = fx.payload("app-1.0.tfs", &app_image);
    let app_reg = fx.registry(
        "app-registry.yaml",
        &registry_yaml("app", "1.0", &app_ref, Some("1.0")),
    );
    install::add_registry(&fx.home, &app_reg).unwrap();
    cached_java_runtime(&fx, &["java", "keytool"]);

    install::install(&fx.home, "app", None, Some(&fx.shim_binary)).unwrap();
    assert!(
        shim_path(&fx.home, "java").exists(),
        "expose_primary is bare"
    );
    assert!(!shim_path(&fx.home, "app.java").exists());
    assert!(
        shim_path(&fx.home, "app.keytool").exists(),
        "unmarked expose names stay namespaced"
    );
    assert!(!shim_path(&fx.home, "keytool").exists());
}
