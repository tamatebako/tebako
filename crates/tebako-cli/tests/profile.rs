//! Air-gap configuration profile tests (spec 48 §1, tebako#1392):
//! fail-closed profile validation, bundle create → verify → install on a
//! fresh offline TEBAKO_HOME, dispatch visibility of the profile
//! environment/jail/CA, tamper detection and determinism.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use tebako_cli::bundle::{self, ArchiveFormat, BundleRequest, InstallRequest};
use tebako_cli::profile;
use tebako_resolve::Fetcher;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tebako-cli-profile-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn zip_image(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, bytes) in entries {
        writer.start_file(*name, options).unwrap();
        std::io::Write::write_all(&mut writer, bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn exe_suffix() -> &'static str {
    if cfg!(windows) {
        ".exe"
    } else {
        ""
    }
}

fn pem(body: &str) -> String {
    format!("-----BEGIN CERTIFICATE-----\n{body}\n-----END CERTIFICATE-----\n")
}

struct Fixture {
    dir: PathBuf,
    builder_home: PathBuf,
    tools: PathBuf,
    mirror: PathBuf,
    registry_url: String,
    pubkey: PathBuf,
    fingerprint: String,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let dir = scratch(tag);
        let builder_home = dir.join("builder-home");
        let tools = dir.join("tools");
        let mirror = dir.join("mirror");
        fs::create_dir_all(&builder_home).unwrap();
        fs::create_dir_all(&tools).unwrap();
        fs::create_dir_all(&mirror).unwrap();

        for tool in ["tebako", "tebako-shim", "tfs", "tebako-pkg"] {
            let name = format!("{tool}{}", exe_suffix());
            let path = tools.join(&name);
            fs::write(&path, b"fake tool\n").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }

        let payload_path = mirror.join("app-1.0.tfs");
        fs::write(&payload_path, zip_image(&[("bin/app", b"app\n")])).unwrap();
        let registry_path = mirror.join("tpkg-registry.yaml");
        fs::write(
            &registry_path,
            format!(
                "schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app, app-helper]\n    default: 1.0\n",
                tebako_http::file_url(&payload_path),
            ),
        )
        .unwrap();
        let registry_url = tebako_http::file_url(&registry_path);
        fs::write(
            builder_home.join("config.yaml"),
            format!(
                "registries:\n  - {registry_url}\nruntimes:\n  ruby:\n    version: \"3.3.5\"\n    tebako: \"0.0.1\"\n"
            ),
        )
        .unwrap();

        let platform = tebako_shim::runtime::platform_string();
        let rt_dir = mirror.join("v0.0.1");
        fs::create_dir_all(&rt_dir).unwrap();
        let exe_name = format!("tebako-runtime-0.0.1-3.3.5-{platform}{}", exe_suffix());
        let image_name = format!("tebako-runtime-0.0.1-3.3.5-{platform}.tfs");
        let runtime_exe_bytes = b"fake runtime exe\n".to_vec();
        let runtime_image_bytes = zip_image(&[("lib/ruby.rb", b"# runtime\n")]);
        fs::write(rt_dir.join(&exe_name), &runtime_exe_bytes).unwrap();
        fs::write(rt_dir.join(&image_name), &runtime_image_bytes).unwrap();
        fs::write(
            rt_dir.join("manifest.json"),
            format!(
                "[{{\"tebako_version\": \"0.0.1\", \"contract_era\": 2, \"contract_version\": 2, \"mount_root\": \"/__tfs__\", \"ruby_version\": \"3.3.5\", \"platform\": \"{platform}\", \"filename\": \"{exe_name}\", \"sha256\": \"{}\", \"image\": {{\"filename\": \"{image_name}\", \"sha256\": \"{}\"}}}}]\n",
                tebako_resolve::sha256_hex(&runtime_exe_bytes),
                tebako_resolve::sha256_hex(&runtime_image_bytes)
            ),
        )
        .unwrap();

        let key_home = dir.join("key-home");
        fs::create_dir_all(&key_home).unwrap();
        let press = tebako_signer::press_local_key(&key_home).unwrap();
        let pubkey = dir.join("signer.pub");
        fs::write(&pubkey, &press.public_key).unwrap();

        Fixture {
            dir,
            builder_home,
            tools,
            mirror,
            registry_url,
            pubkey,
            fingerprint: press.fingerprint.to_uppercase(),
        }
    }

    fn profile_dir(&self, tag: &str) -> PathBuf {
        let d = self.dir.join(format!("profile-{tag}"));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn profile_yaml(&self, dir: &Path) -> PathBuf {
        fs::write(
            dir.join("corp-root.pem"),
            format!("{}{}", pem("AAEB"), pem("AgIE")),
        )
        .unwrap();
        fs::copy(&self.pubkey, dir.join("signer.pub")).unwrap();
        fs::write(dir.join("fonts.conf"), b"<fontconfig/>\n").unwrap();
        let path = dir.join("org-airgap.yaml");
        fs::write(
            &path,
            format!(
                "schema_version: 1\nid: org-airgap\nenvironment:\n  TEBAKO_MOUNT_ROOT: /__tfs__\n  LANG: en_US.UTF-8\n  TZ: UTC\n  NO_PROXY: \"*.internal,localhost\"\n  RUBY_YJIT_ENABLE: \"1\"\ntrust:\n  extra_ca:\n    - corp-root.pem\n  anchors:\n    - key: signer.pub\n      fingerprint: {}\njail:\n  default: deny\n  mounts:\n    - host: /srv/work\n      mount: /work\n      access: ro\nfiles:\n  - path: etc/fontconfig/fonts.conf\n    source: fonts.conf\n    mode: \"0644\"\n  - path: skel/config.yaml\n    content: |\n      defaults: {{}}\n    mode: \"0600\"\n    owner: root:wheel\nregistries:\n  - {}\nruntime:\n  ruby:\n    version: \"3.3.5\"\n    tebako: \"0.0.1\"\n",
                self.fingerprint, self.registry_url
            ),
        )
        .unwrap();
        path
    }

    fn run(
        &self,
        out: &Path,
        profile: Option<&Path>,
        archive: Option<ArchiveFormat>,
    ) -> Result<bundle::BundleOutcome, tebako_cli::error::TebakoError> {
        let mut env = BTreeMap::new();
        env.insert(
            "TEBAKO_RUNTIME_MIRROR".to_string(),
            self.mirror.to_string_lossy().to_string(),
        );
        bundle::bundle_with(
            &BundleRequest {
                builder_home: &self.builder_home,
                tools_dir: &self.tools,
                target: "app",
                also: &[],
                output: out,
                overlay: None,
                profile,
                evidence: None,
                archive,
                env: &env,
            },
            &Fetcher::new(),
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn profile_validate_is_fail_closed_with_named_errors() {
    let dir = scratch("validate");
    fs::write(
        dir.join("ok.yaml"),
        "schema_version: 1\nid: org-airgap\nenvironment:\n  LANG: en_US.UTF-8\n",
    )
    .unwrap();
    let report = profile::validate(&dir.join("ok.yaml")).unwrap();
    assert_eq!(report.id, "org-airgap");
    assert_eq!(report.environment, 1);
    assert!(report.summary().contains("tebako profile validate: OK"));

    // missing schema_version → named refusal (65)
    fs::write(dir.join("no-version.yaml"), "id: x\n").unwrap();
    let err = profile::validate(&dir.join("no-version.yaml")).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("schema_version"), "{err:?}");

    // wrong schema version
    fs::write(dir.join("v2.yaml"), "schema_version: 2\nid: x\n").unwrap();
    let err = profile::validate(&dir.join("v2.yaml")).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("schema_version 2"), "{err:?}");

    // forbidden environment key
    fs::write(
        dir.join("path.yaml"),
        "schema_version: 1\nid: x\nenvironment:\n  PATH: /evil\n",
    )
    .unwrap();
    let err = profile::validate(&dir.join("path.yaml")).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("PATH"), "{err:?}");

    // traversal in a staged file path
    fs::write(
        dir.join("traverse.yaml"),
        "schema_version: 1\nid: x\nfiles:\n  - path: ../escape\n    content: hi\n",
    )
    .unwrap();
    let err = profile::validate(&dir.join("traverse.yaml")).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("bare relative"), "{err:?}");

    // absolute source path
    fs::write(
        dir.join("abs.yaml"),
        "schema_version: 1\nid: x\nfiles:\n  - path: a\n    source: /etc/passwd\n",
    )
    .unwrap();
    let err = profile::validate(&dir.join("abs.yaml")).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");

    // setuid mode refused
    fs::write(
        dir.join("setuid.yaml"),
        "schema_version: 1\nid: x\nfiles:\n  - path: a\n    content: hi\n    mode: \"4755\"\n",
    )
    .unwrap();
    let err = profile::validate(&dir.join("setuid.yaml")).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("setuid"), "{err:?}");

    // TEBAKO_JAIL env + structured jail conflict
    fs::write(
        dir.join("jail-conflict.yaml"),
        "schema_version: 1\nid: x\nenvironment:\n  TEBAKO_JAIL: deny\njail:\n  default: deny\n",
    )
    .unwrap();
    let err = profile::validate(&dir.join("jail-conflict.yaml")).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("TEBAKO_JAIL"), "{err:?}");

    // malformed CA PEM
    fs::write(
        dir.join("bad-ca.yaml"),
        "schema_version: 1\nid: x\ntrust:\n  extra_ca:\n    - nope.pem\n",
    )
    .unwrap();
    fs::write(dir.join("nope.pem"), b"not a pem\n").unwrap();
    let err = profile::validate(&dir.join("bad-ca.yaml")).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");

    // anchor fingerprint mismatch
    let key_home = dir.join("keys");
    fs::create_dir_all(&key_home).unwrap();
    let press = tebako_signer::press_local_key(&key_home).unwrap();
    fs::write(dir.join("signer.pub"), &press.public_key).unwrap();
    fs::write(
        dir.join("bad-anchor.yaml"),
        format!(
            "schema_version: 1\nid: x\ntrust:\n  anchors:\n    - key: signer.pub\n      fingerprint: {}\n",
            "A".repeat(40)
        ),
    )
    .unwrap();
    let err = profile::validate(&dir.join("bad-anchor.yaml")).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("fingerprints to"), "{err:?}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn profile_validate_and_bundle_roundtrip_offline() {
    let fx = Fixture::new("roundtrip");
    let pdir = fx.profile_dir("org");
    let profile_path = fx.profile_yaml(&pdir);
    let report = profile::validate(&profile_path).unwrap();
    assert_eq!(report.id, "org-airgap");
    assert_eq!(report.environment, 5);
    assert!(report.jail);
    assert_eq!(report.files, 2);
    assert_eq!(report.ca, 1);
    assert_eq!(report.anchors, 1);
    assert_eq!(report.registries, 1);
    assert_eq!(report.runtime, 1);

    let out = fx.dir.join("out");
    let outcome = fx
        .run(&out, Some(&profile_path), Some(ArchiveFormat::TarGz))
        .unwrap();
    assert_eq!(
        outcome.profile,
        Some((
            "org-airgap".to_string(),
            tebako_resolve::sha256_hex(&fs::read(&profile_path).unwrap())
        ))
    );
    assert_eq!(
        fs::read(out.join("home/profile/profile.yaml")).unwrap(),
        fs::read(&profile_path).unwrap()
    );
    assert_eq!(
        fs::read(out.join("home/profile/files/etc/fontconfig/fonts.conf")).unwrap(),
        b"<fontconfig/>\n"
    );
    assert!(out.join("home/trust/ca/corp-root.pem").is_file());
    assert!(out
        .join(format!("home/trust/{}.pub", fx.fingerprint))
        .is_file());

    // config.yaml carries the profile identity + applied defaults
    let cfg = tebako_shim::config::load_config(&out.join("home")).unwrap();
    let identity = cfg.profile.as_ref().expect("profile identity in config");
    assert_eq!(identity.id, "org-airgap");
    assert_eq!(identity.sha256, outcome.profile.as_ref().unwrap().1);
    assert_eq!(
        cfg.environment.get("LANG").map(String::as_str),
        Some("en_US.UTF-8")
    );
    assert_eq!(
        cfg.environment.get("NO_PROXY").map(String::as_str),
        Some("*.internal,localhost")
    );
    let jail = cfg.jail.as_ref().expect("jail default in config");
    assert!(!jail.default_open);
    assert_eq!(jail.mounts.len(), 1);

    // BUNDLE.files.yaml carries the profile block
    let manifest_text = fs::read_to_string(out.join("BUNDLE.files.yaml")).unwrap();
    let doc: serde_norway::Value = serde_norway::from_str(&manifest_text).unwrap();
    assert_eq!(
        doc["profile"]["id"].as_str(),
        Some("org-airgap"),
        "{manifest_text}"
    );
    assert_eq!(doc["profile"]["files"].as_sequence().unwrap().len(), 2);
    assert_eq!(doc["profile"]["ca"].as_sequence().unwrap().len(), 1);
    assert_eq!(doc["profile"]["anchors"].as_sequence().unwrap().len(), 1);

    // bundle verify passes (dir and archive) and reports the profile
    let from_dir = bundle::verify(&out).unwrap();
    let p = from_dir.profile.as_ref().expect("profile report");
    assert_eq!(p.id, "org-airgap");
    assert!(p.jail);
    assert_eq!(p.files.len(), 2);
    assert_eq!(p.ca, vec!["corp-root".to_string()]);
    assert_eq!(p.anchors, vec![fx.fingerprint.clone()]);
    assert!(from_dir.summary().contains("profile org-airgap"));
    assert!(from_dir.profile_lines().iter().any(|l| l.contains("LANG")));
    let from_archive = bundle::verify(&outcome.archive.clone().unwrap()).unwrap();
    assert_eq!(from_archive.profile, from_dir.profile);

    // tampered staged profile → named integrity error (70)
    let tampered = fx.dir.join("tampered");
    copy_tree(&out, &tampered);
    let profile_staged = tampered.join("home/profile/profile.yaml");
    let mut text = fs::read_to_string(&profile_staged).unwrap();
    text.push_str("# tampered\n");
    fs::write(&profile_staged, text).unwrap();
    let err = bundle::verify(&tampered).unwrap_err();
    assert_eq!(err.code, 70, "{err:?}");
    assert!(err.message.contains("profile"), "{err:?}");

    // tampered manifest profile digest → named integrity error (70)
    let tampered2 = fx.dir.join("tampered-manifest");
    copy_tree(&out, &tampered2);
    let manifest_path = tampered2.join("BUNDLE.files.yaml");
    let text = fs::read_to_string(&manifest_path).unwrap();
    let want = outcome.profile.as_ref().unwrap().1.clone();
    // Flip the last digest digit to a DIFFERENT hex char — appending a
    // fixed `0` is a no-op whenever the digest already ends in `0`
    // (a 1-in-16 flake), so the tamper must change the value.
    let flipped = if want.ends_with('0') { '1' } else { '0' };
    let other = format!("{}{flipped}", &want[..63]);
    fs::write(&manifest_path, text.replacen(&want, &other, 1)).unwrap();
    let err = bundle::verify(&tampered2).unwrap_err();
    assert_eq!(err.code, 70, "{err:?}");
    assert!(err.message.contains("profile"), "{err:?}");

    // install on a fresh TEBAKO_HOME with TEBAKO_OFFLINE=1 (no network)
    let fresh = fx.dir.join("fresh-home");
    let mut env = BTreeMap::new();
    env.insert("TEBAKO_OFFLINE".to_string(), "1".to_string());
    let installed = bundle::install_bundle(&InstallRequest {
        source: &outcome.archive.clone().unwrap(),
        prefix: None,
        home: Some(&fresh),
        shim_bin: Some(&fx.tools.join(format!("tebako-shim{}", exe_suffix()))),
        env: &env,
    })
    .unwrap();
    assert_eq!(
        installed.profile,
        Some((
            "org-airgap".to_string(),
            tebako_resolve::sha256_hex(&fs::read(&profile_path).unwrap())
        ))
    );

    let cfg = tebako_shim::config::load_config(&fresh).unwrap();
    assert_eq!(
        cfg.profile.as_ref().map(|p| p.id.as_str()),
        Some("org-airgap")
    );
    assert_eq!(cfg.environment.get("TZ").map(String::as_str), Some("UTC"));
    assert!(cfg.jail.as_ref().is_some_and(|j| !j.default_open));
    assert!(
        fresh.join("home/trust/ca/corp-root.pem").is_file()
            || fresh.join("trust/ca/corp-root.pem").is_file()
    );
    let staged = fresh.join("profile/files/skel/config.yaml");
    assert_eq!(fs::read(&staged).unwrap(), b"defaults: {}\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            staged.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
        let ca = fresh.join("trust/ca/corp-root.pem");
        assert_eq!(ca.metadata().unwrap().permissions().mode() & 0o777, 0o444);
    }
    let journal = fs::read_to_string(fresh.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=profile-applied id=org-airgap sha256="),
        "{journal}"
    );

    // config show reports the applied profile/defaults
    let show = profile::config_show(&fresh).unwrap();
    assert_eq!(
        show.profile.as_ref().map(|(id, _)| id.as_str()),
        Some("org-airgap")
    );
    assert_eq!(
        show.environment.get("LANG").map(String::as_str),
        Some("en_US.UTF-8")
    );
    assert!(show.jail.is_some());
    assert!(show.profile_files.contains(&"skel/config.yaml".to_string()));
    let json = show.to_json();
    assert_eq!(
        json.find("profile")
            .and_then(|p| p.find("id"))
            .and_then(|v| v.as_string()),
        Some("org-airgap".to_string())
    );

    // dispatch visibility: the plan carries the profile env defaults + jail
    let mut ctx_env: BTreeMap<String, String> = BTreeMap::new();
    ctx_env.insert(
        "TEBAKO_HOME".to_string(),
        fresh.to_string_lossy().to_string(),
    );
    let ctx = tebako_shim::Ctx {
        home: fresh.clone(),
        cwd: fx.dir.clone(),
        env: ctx_env,
    };
    let plan = tebako_shim::dispatch::dispatch("app", &[], &ctx).unwrap();
    let env_value = |k: &str| {
        plan.env
            .iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.clone())
    };
    assert_eq!(env_value("TEBAKO_MOUNT_ROOT").as_deref(), Some("/__tfs__"));
    assert_eq!(env_value("TZ").as_deref(), Some("UTC"));
    assert_eq!(env_value("RUBY_YJIT_ENABLE").as_deref(), Some("1"));
    let jail = env_value("TEBAKO_JAIL").expect("profile jail exported");
    assert!(jail.starts_with("deny"), "{jail}");
    assert!(jail.contains("/srv/work:/work:ro"), "{jail}");

    let _ = fs::remove_dir_all(&fx.dir);
}

#[test]
fn profile_bundle_is_deterministic() {
    let fx = Fixture::new("determinism");
    let pdir = fx.profile_dir("org");
    let profile_path = fx.profile_yaml(&pdir);
    let out1 = fx.dir.join("out1");
    let out2 = fx.dir.join("out2");
    let a = fx
        .run(&out1, Some(&profile_path), Some(ArchiveFormat::TarGz))
        .unwrap();
    let b = fx
        .run(&out2, Some(&profile_path), Some(ArchiveFormat::TarGz))
        .unwrap();
    let bytes_a = fs::read(a.archive.unwrap()).unwrap();
    let bytes_b = fs::read(b.archive.unwrap()).unwrap();
    assert_eq!(
        tebako_resolve::sha256_hex(&bytes_a),
        tebako_resolve::sha256_hex(&bytes_b),
        "two bundles from identical inputs + profile must be byte-identical"
    );
    assert_eq!(bytes_a, bytes_b);
    let _ = fs::remove_dir_all(&fx.dir);
}

fn copy_tree(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap().flatten() {
        let path = entry.path();
        let target = dst.join(entry.file_name());
        let meta = fs::symlink_metadata(&path).unwrap();
        if meta.file_type().is_symlink() {
            let link = fs::read_link(&path).unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink(&link, &target).unwrap();
        } else if meta.is_dir() {
            copy_tree(&path, &target);
        } else {
            fs::copy(&path, &target).unwrap();
        }
    }
}
