//! `tebako bundle` tests (spec 16 §6, roadmap 83): the offline bundle
//! stages the platform's tool set, the payload closure, the warmed
//! primary runtime, a from-reality pinned config.yaml, relocatable
//! shims, and the BUNDLE.yaml descriptor — staged under a tmp dir and
//! renamed into place (a failed bundle never leaves a tree behind).
//! Everything runs against file:// mirrors and temp homes — no network,
//! no process-env mutation (TEBAKO_RUNTIME_MIRROR rides the injected
//! env map, never std::env).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use tebako_cli::bundle::{self, ArchiveFormat, BundleOutcome, BundleRequest, InstallRequest};
use tebako_cli::error::TebakoError;
use tebako_resolve::{sha256_hex, Fetcher};

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tebako-cli-bundle-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A minimal MOUNTABLE image (zip backend) carrying the given entries
/// and no embedded manifest: install reads it cleanly and synthesizes
/// the mirror from the registry's tier-3 fields. Fake non-image bytes
/// stopped being acceptable fixtures when the reader began failing
/// closed on unmountable payloads (tebako#744) — an unreadable image
/// is a named error, never a quiet synthesis.
fn zip_image(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, bytes) in entries {
        writer.start_file(*name, options).unwrap();
        std::io::Write::write_all(&mut writer, bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// A bundle fixture: the builder's TEBAKO_HOME (its config names the
/// registry + the ruby line to stage), a tools dir with the four CLI
/// binaries, and a mirror dir holding the payload, its registry, and a
/// ruby runtime release index.
struct Fixture {
    dir: PathBuf,
    builder_home: PathBuf,
    tools: PathBuf,
    mirror: PathBuf,
    registry_url: String,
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

        // The platform's tool set (fake bytes; the bundle copies, never
        // executes them).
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

        // The app payload (a real mountable zip image without an
        // embedded manifest — install reads it and synthesizes the
        // mirror from the registry's tier-3 fields) and its registry.
        // The two `ext-*` payloads are the `--also` fixtures:
        // content-only data payloads (no entrypoints, no runtime edge)
        // resolving through the same registry.
        let payload_path = mirror.join("app-1.0.tfs");
        fs::write(&payload_path, zip_image(&[("bin/app", b"app\n")])).unwrap();
        let ext_one_path = mirror.join("ext-one-1.0.tfs");
        fs::write(&ext_one_path, zip_image(&[("data/one", b"one\n")])).unwrap();
        let ext_two_path = mirror.join("ext-two-2.0.tfs");
        fs::write(&ext_two_path, zip_image(&[("data/two", b"two\n")])).unwrap();
        let registry_path = mirror.join("tpkg-registry.yaml");
        fs::write(
            &registry_path,
            format!(
                "schema_version: 1\npayloads:\n  - name: app\n    kind: app\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {}}}\n        runtime_requirement: {{engine: ruby, constraint: \">= 3.1\"}}\n        entrypoints: [app, app-helper]\n    default: 1.0\n  - name: ext-one\n    kind: data\n    versions:\n      - version: 1.0\n        platforms: universal\n        release: {{ref: {}}}\n    default: 1.0\n  - name: ext-two\n    kind: data\n    versions:\n      - version: 2.0\n        platforms: universal\n        release: {{ref: {}}}\n    default: 2.0\n",
                tebako_http::file_url(&payload_path),
                tebako_http::file_url(&ext_one_path),
                tebako_http::file_url(&ext_two_path),
            ),
        )
        .unwrap();
        let registry_url = tebako_http::file_url(&registry_path);

        // The builder's config registers the registry and pins the ruby
        // line to stage (the operator flow: the bundle stages the lines
        // the config names; the warm's index probe reads {mirror}/v0.0.1).
        fs::write(
            builder_home.join("config.yaml"),
            format!(
                "registries:\n  - {registry_url}\nruntimes:\n  ruby:\n    version: \"3.3.5\"\n    tebako: \"0.0.1\"\n"
            ),
        )
        .unwrap();

        // The ruby runtime release mirror (the factory's locked index
        // shape, spec 13 §2a): one version, real sha256 anchors.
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
                sha256_hex(&runtime_exe_bytes),
                sha256_hex(&runtime_image_bytes)
            ),
        )
        .unwrap();

        Fixture {
            dir,
            builder_home,
            tools,
            mirror,
            registry_url,
        }
    }

    /// Bundle `app` against this fixture. TEBAKO_RUNTIME_MIRROR rides
    /// the injected env map (the warm's channel-2 download). `also` is
    /// the `--also` slice list (CLI order).
    fn run(
        &self,
        out: &Path,
        overlay: Option<&Path>,
        archive: Option<ArchiveFormat>,
        also: &[&str],
    ) -> Result<BundleOutcome, TebakoError> {
        let mut env = BTreeMap::new();
        env.insert(
            "TEBAKO_RUNTIME_MIRROR".to_string(),
            self.mirror.to_string_lossy().to_string(),
        );
        let also: Vec<String> = also.iter().map(|s| s.to_string()).collect();
        bundle::bundle_with(
            &BundleRequest {
                builder_home: &self.builder_home,
                tools_dir: &self.tools,
                target: "app",
                also: &also,
                output: out,
                overlay,
                profile: None,
                evidence: None,
                archive,
                env: &env,
            },
            &Fetcher::new(),
        )
    }

    fn output(&self) -> PathBuf {
        self.dir.join("out")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn exe_suffix() -> &'static str {
    if cfg!(windows) {
        ".exe"
    } else {
        ""
    }
}

#[test]
fn bundle_stages_a_self_consistent_offline_tree() {
    let fx = Fixture::new("happy");
    let out = fx.output();
    let outcome = fx.run(&out, None, None, &[]).unwrap();

    assert_eq!(outcome.payload, ("app".to_string(), "1.0".to_string()));

    // bin/: the whole tool set.
    for tool in ["tebako", "tebako-shim", "tfs", "tebako-pkg"] {
        assert!(
            out.join("bin")
                .join(format!("{tool}{}", exe_suffix()))
                .is_file(),
            "missing tool {tool}"
        );
    }

    // home/payloads: the payload image + its trust anchor.
    let image = out.join("home/payloads/app/1.0.tfs");
    assert!(image.is_file(), "payload image staged");
    assert_eq!(
        fs::read(&image).unwrap(),
        fs::read(fx.mirror.join("app-1.0.tfs")).unwrap()
    );
    assert!(out.join("home/payloads/app/1.0.tfs.sha256").is_file());

    // home/runtimes: the primary runtime WARMED (install's own
    // entrypoint-runtime rule, spec 16 §3.3/§6 — the bundle is offline,
    // so it must be staged with the injected env).
    let runtimes_dir = out.join("home/runtimes");
    let entries: Vec<_> = fs::read_dir(&runtimes_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(entries.len(), 1, "exactly the primary runtime: {entries:?}");
    let expected = format!(
        "ruby-3.3.5-0.0.1-{}",
        tebako_shim::runtime::platform_string()
    );
    assert_eq!(entries[0], expected);

    // home/config.yaml: the registries survive, and runtimes: is pinned
    // FROM REALITY (the staged store, not the builder's hope).
    let cfg = tebako_shim::config::load_config(&out.join("home")).unwrap();
    assert_eq!(
        cfg.registries,
        vec![tebako_shim::config::RegistryBookEntry::bare(
            fx.registry_url.clone()
        )]
    );
    let ruby = cfg.runtimes.get("ruby").expect("ruby pin");
    assert_eq!(ruby.version, "3.3.5");
    assert_eq!(ruby.tebako, "0.0.1");
    // No --also: no defaults pin on the target — slices are opt-in.
    assert!(
        !cfg.defaults.contains_key("app"),
        "no defaults pin without --also"
    );

    // BUNDLE.yaml: the installer's descriptor — and version round-trips
    // as a STRING ("1.0" must not re-type as a float).
    let text = fs::read_to_string(out.join("BUNDLE.yaml")).unwrap();
    let doc: serde_norway::Value = serde_norway::from_str(&text).unwrap();
    assert_eq!(doc["payload"].as_str(), Some("app"));
    assert_eq!(doc["version"].as_str(), Some("1.0"), "{text}");
    assert_eq!(
        doc["runtimes"][0]["engine"].as_str(),
        Some("ruby"),
        "{text}"
    );
    let commands: Vec<&str> = doc["commands"]
        .as_sequence()
        .unwrap()
        .iter()
        .filter_map(|c| c.as_str())
        .collect();
    assert!(commands.contains(&"app"), "{text}");

    // The shims exist and (unix) are RELATIVE — the tree relocates as
    // one piece.
    let shim = out
        .join("home/shims")
        .join(tebako_shim::manage::shim_file_name("app"));
    assert!(fs::symlink_metadata(&shim).is_ok(), "shim staged");
    #[cfg(unix)]
    {
        let target = fs::read_link(&shim).unwrap();
        assert!(
            !target.is_absolute(),
            "the shim link is relative: {target:?}"
        );
        assert_eq!(
            target,
            Path::new("../../bin").join(format!("tebako-shim{}", exe_suffix()))
        );
        // And it resolves inside the bundle.
        let resolved = shim.parent().unwrap().join(&target);
        assert!(
            resolved
                .canonicalize()
                .unwrap()
                .starts_with(out.canonicalize().unwrap()),
            "the shim resolves inside the bundle"
        );
    }
}

/// The bundle is offline by construction: a runtime that resolved into
/// the staging store as LAZY_SEEDING (spec 39 — the image absent, the
/// seed descriptor in its place) must be SEALED before the pack, or the
/// sealed target mounts nothing (the sealed-network proof caught exactly
/// this: the dispatch died mounting the env image, I/O error).
#[test]
fn bundle_seals_a_lazy_seeded_runtime_before_packing() {
    let fx = Fixture::new("lazy-seal");
    // The mirror gains the blksum sidecar AND the release index's
    // additive `image.blksum` row field anchoring it (spec 39 §3/§7 —
    // the row field is the anchor; a sidecar file alone is the loud
    // eager fallback). The resolver's lazy path then engages.
    let platform = tebako_shim::runtime::platform_string();
    let exe_name = format!("tebako-runtime-0.0.1-3.3.5-{platform}{}", exe_suffix());
    let image_name = format!("tebako-runtime-0.0.1-3.3.5-{platform}.tfs");
    let image = fx.mirror.join("v0.0.1").join(&image_name);
    let image_bytes = fs::read(&image).unwrap();
    let blksum = tpkg::lazy::Blksum::from_image_bytes(&image_bytes);
    let sidecar = blksum.render();
    let sidecar_name = format!("{image_name}.blksum.json");
    fs::write(fx.mirror.join("v0.0.1").join(&sidecar_name), &sidecar).unwrap();
    // Rewrite the release index row with the blksum field aboard.
    let exe_bytes = b"fake runtime exe\n".to_vec();
    fs::write(
        fx.mirror.join("v0.0.1").join("manifest.json"),
        format!(
            "[{{\"tebako_version\": \"0.0.1\", \"contract_era\": 2, \"contract_version\": 2, \"mount_root\": \"/__tfs__\", \"ruby_version\": \"3.3.5\", \"platform\": \"{platform}\", \"filename\": \"{exe_name}\", \"sha256\": \"{}\", \"image\": {{\"filename\": \"{image_name}\", \"sha256\": \"{}\", \"blksum\": {{\"filename\": \"{sidecar_name}\", \"sha256\": \"{}\"}}}}}}]\n",
            sha256_hex(&exe_bytes),
            sha256_hex(&image_bytes),
            sha256_hex(sidecar.as_bytes())
        ),
    )
    .unwrap();

    let out = fx.output();
    fx.run(&out, None, None, &[]).unwrap();

    // The bundle's runtime entry carries the SEALED image — the mirror's
    // bytes, whole — and no lazy descriptor survives the pack.
    let entry = out
        .join("home/runtimes")
        .join(format!("ruby-3.3.5-0.0.1-{platform}"));
    let sealed = entry.join(format!("tebako-runtime-0.0.1-3.3.5-{platform}.tfs"));
    assert!(
        sealed.is_file(),
        "the env image must be sealed into the bundle (entries: {:?})",
        fs::read_dir(&entry)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        fs::read(&sealed).unwrap(),
        image_bytes,
        "byte-identical with the mirror's image"
    );
    let lingering: Vec<_> = fs::read_dir(&entry)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.contains(".lazy.json"))
        .collect();
    assert!(
        lingering.is_empty(),
        "no lazy descriptor may ship: {lingering:?}"
    );
}

#[test]
fn bundle_overlay_layers_the_org_config() {
    let fx = Fixture::new("overlay");
    let overlay = fx.dir.join("org.yaml");
    fs::write(
        &overlay,
        "defaults:\n  app: \"1.0\"\nnetwork:\n  proxy: http://corp:3128\n",
    )
    .unwrap();
    let out = fx.output();
    fx.run(&out, Some(&overlay), None, &[]).unwrap();
    let cfg = tebako_shim::config::load_config(&out.join("home")).unwrap();
    assert_eq!(
        cfg.defaults.get("app").and_then(|p| p.version()),
        Some("1.0")
    );
    assert_eq!(cfg.network.proxy.as_deref(), Some("http://corp:3128"));
    // The from-reality pin still lands over the overlay.
    assert_eq!(cfg.runtimes.get("ruby").unwrap().version, "3.3.5");
}

#[test]
fn bundle_refuses_an_occupied_output_and_a_partial_tool_set() {
    let fx = Fixture::new("guards");
    // Occupied output: refused by name, nothing staged.
    let out = fx.output();
    fs::create_dir_all(&out).unwrap();
    let err = fx.run(&out, None, None, &[]).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("already exists"), "{err:?}");

    // A missing tool: named, not silently skipped.
    fs::remove_file(fx.tools.join(format!("tfs{}", exe_suffix()))).unwrap();
    let out2 = fx.dir.join("out2");
    let err = fx.run(&out2, None, None, &[]).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("incomplete"), "{err:?}");
    assert!(!out2.exists(), "a failed bundle leaves no tree");
}

#[test]
fn bundle_packs_a_relocatable_tarball() {
    let fx = Fixture::new("archive");
    let out = fx.output();
    let outcome = fx.run(&out, None, Some(ArchiveFormat::TarGz), &[]).unwrap();
    let archive = outcome.archive.expect("the archive path");
    assert!(archive.is_file(), "the tarball landed");
    assert_eq!(archive.extension().and_then(|e| e.to_str()), Some("gz"));

    // The tree packed under the bundle's own directory name, symlinks
    // preserved (the relocatable shims ARE the dispatch surface).
    let file = fs::File::open(&archive).unwrap();
    let dec = omnizip::archive_core::formats::gzip::gzip_reader(file);
    let mut tar = tar::Archive::new(dec);
    let mut names = Vec::new();
    let mut link_names = Vec::new();
    for entry in tar.entries().unwrap() {
        let entry = entry.unwrap();
        let path = entry.path().unwrap().to_string_lossy().to_string();
        if entry.header().entry_type() == tar::EntryType::Symlink {
            link_names.push(path.clone());
        }
        names.push(path);
    }
    // The archive's top-level directory is the deterministic
    // `<payload>-<version>` name, independent of the output path.
    assert!(
        names.iter().any(|n| *n == "app-1.0/home/config.yaml"),
        "config packed: {names:?}"
    );
    #[cfg(unix)]
    assert!(
        link_names.iter().any(|n| n.contains("shims/app")),
        "the shim link survived the pack: {link_names:?}"
    );
}

/// Rebuild the fixture's payload with different bytes (a new "release"
/// of the same version) so a second bundle differs from the first.
fn republish_payload(fx: &Fixture, body: &[u8]) {
    let payload_path = fx.mirror.join("app-1.0.tfs");
    let _ = fs::remove_file(&payload_path);
    fs::write(&payload_path, body).unwrap();
}

fn rewrite_manifest_entry(root: &Path, path: &str, sha256: &str, size: u64) {
    let manifest_path = root.join("BUNDLE.files.yaml");
    let text = fs::read_to_string(&manifest_path).unwrap();
    let mut doc: serde_norway::Value = serde_norway::from_str(&text).unwrap();
    let files = doc
        .get_mut("files")
        .and_then(|f| f.as_sequence_mut())
        .unwrap();
    let mut matched = false;
    for entry in files.iter_mut() {
        if entry.get("path").and_then(|p| p.as_str()) == Some(path) {
            let map = entry.as_mapping_mut().unwrap();
            map.insert(
                serde_norway::Value::String("sha256".to_string()),
                serde_norway::Value::String(sha256.to_string()),
            );
            map.insert(
                serde_norway::Value::String("size".to_string()),
                serde_norway::to_value(size).unwrap(),
            );
            matched = true;
        }
    }
    assert!(matched, "manifest entry {path} not found");
    fs::write(&manifest_path, serde_norway::to_string(&doc).unwrap()).unwrap();
}

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn tree_fingerprints(root: &Path, prefix: &str, out: &mut Vec<(String, String)>) {
    let mut children: Vec<_> = fs::read_dir(if prefix.is_empty() {
        root.to_path_buf()
    } else {
        root.join(prefix)
    })
    .unwrap()
    .flatten()
    .collect();
    children.sort_by_key(|e| e.file_name());
    for child in children {
        let name = child.file_name().to_string_lossy().to_string();
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let path = child.path();
        let meta = fs::symlink_metadata(&path).unwrap();
        if meta.file_type().is_symlink() {
            out.push((rel, format!("->{:?}", fs::read_link(&path).unwrap())));
        } else if meta.is_dir() {
            tree_fingerprints(root, &rel, out);
        } else {
            out.push((rel, sha256_hex(&fs::read(&path).unwrap())));
        }
    }
}

#[test]
fn bundle_zip_is_a_named_error_until_pr2() {
    let fx = Fixture::new("zipstub");
    let out = fx.output();
    let err = fx
        .run(&out, None, Some(ArchiveFormat::Zip), &[])
        .unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(
        err.message.contains("zip bundle leg is not written yet"),
        "{err:?}"
    );
    // The tree still staged and renamed — the pack failure post-dates it.
    assert!(out.join("BUNDLE.yaml").is_file());
}

#[test]
fn bundle_also_stages_the_slices_and_pins_them_on_the_target() {
    let fx = Fixture::new("also");
    let out = fx.output();
    // CLI order — deliberately non-alphabetical — is the pin order (the
    // dispatch mount order); a bare name pins the RESOLVED version.
    let outcome = fx
        .run(&out, None, None, &["ext-two@2.0", "ext-one"])
        .unwrap();

    assert_eq!(outcome.payload, ("app".to_string(), "1.0".to_string()));
    assert_eq!(
        outcome.slices,
        vec![
            ("ext-two".to_string(), "2.0".to_string()),
            ("ext-one".to_string(), "1.0".to_string()),
        ]
    );

    // Both slices land in the SAME staging home, byte-identical with what
    // the registry published (image + the sha256 trust anchor).
    let one = out.join("home/payloads/ext-one/1.0.tfs");
    let two = out.join("home/payloads/ext-two/2.0.tfs");
    assert!(one.is_file(), "ext-one staged");
    assert!(two.is_file(), "ext-two staged");
    assert_eq!(
        fs::read(&one).unwrap(),
        fs::read(fx.mirror.join("ext-one-1.0.tfs")).unwrap()
    );
    assert_eq!(
        fs::read(&two).unwrap(),
        fs::read(fx.mirror.join("ext-two-2.0.tfs")).unwrap()
    );
    assert!(out.join("home/payloads/ext-one/1.0.tfs.sha256").is_file());
    assert!(out.join("home/payloads/ext-two/2.0.tfs.sha256").is_file());

    // The rendered config pins the MAIN target in spec 07 §4's map form:
    // the resolved main version plus one name@version per slice, in CLI
    // order — concrete versions, never bare names.
    let cfg = tebako_shim::config::load_config(&out.join("home")).unwrap();
    let pin = cfg.defaults.get("app").expect("the app pin");
    assert_eq!(pin.version(), Some("1.0"));
    assert_eq!(
        pin.slices(),
        &["ext-two@2.0".to_string(), "ext-one@1.0".to_string()]
    );
    // …and the raw render IS the map form (the pin survives the
    // from-reality runtime re-pin, which re-renders the same shape).
    let text = fs::read_to_string(out.join("home/config.yaml")).unwrap();
    assert!(
        text.contains(
            "defaults:\n  app:\n    version: \"1.0\"\n    slices:\n      - ext-two@2.0\n      - ext-one@1.0\n"
        ),
        "{text}"
    );
}

#[test]
fn bundle_also_unknown_payload_is_a_named_error() {
    let fx = Fixture::new("also-missing");
    let out = fx.output();
    let err = fx.run(&out, None, None, &["ghost"]).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(
        err.message
            .contains("no registered registry carries a payload named 'ghost'"),
        "{err:?}"
    );
    assert!(!out.exists(), "a failed bundle leaves no tree");
}

#[test]
fn bundle_writes_and_verifies_an_integrity_manifest() {
    let fx = Fixture::new("verify-ok");
    let out = fx.output();
    fx.run(&out, None, None, &[]).unwrap();

    // The descriptor carries the additive manifest pointer.
    let descriptor = fs::read_to_string(out.join("BUNDLE.yaml")).unwrap();
    let doc: serde_norway::Value = serde_norway::from_str(&descriptor).unwrap();
    assert_eq!(doc["manifest"].as_str(), Some("BUNDLE.files.yaml"));
    assert_eq!(doc["schema_version"].as_u64(), Some(1));

    // The manifest lists every file with sha256 + size (symlinks by target).
    let manifest_text = fs::read_to_string(out.join("BUNDLE.files.yaml")).unwrap();
    let manifest: serde_norway::Value = serde_norway::from_str(&manifest_text).unwrap();
    assert_eq!(manifest["schema_version"].as_u64(), Some(1));
    let files = manifest["files"].as_sequence().unwrap();
    let find = |path: &str| {
        files
            .iter()
            .find(|e| e["path"].as_str() == Some(path))
            .unwrap_or_else(|| panic!("manifest entry {path} missing: {manifest_text}"))
    };
    let payload = find("home/payloads/app/1.0.tfs");
    assert_eq!(
        payload["sha256"].as_str().unwrap(),
        sha256_hex(&fs::read(fx.mirror.join("app-1.0.tfs")).unwrap())
    );
    assert_eq!(
        payload["size"].as_u64().unwrap(),
        fs::metadata(out.join("home/payloads/app/1.0.tfs"))
            .unwrap()
            .len()
    );
    assert!(find("BUNDLE.yaml")["sha256"].as_str().is_some());
    assert!(find(&format!("bin/tebako{}", exe_suffix()))["sha256"]
        .as_str()
        .is_some());
    #[cfg(unix)]
    {
        let shim = find("home/shims/app");
        assert_eq!(
            shim["symlink"].as_str(),
            Some(format!("../../bin/tebako-shim{}", exe_suffix()).as_str())
        );
        assert!(shim["sha256"].is_null());
    }

    // verify OK on the fresh bundle.
    let report = bundle::verify(&out).unwrap();
    assert_eq!(report.payload, "app");
    assert_eq!(report.version, "1.0");
    assert_eq!(report.files, files.len());
    assert_eq!(report.runtimes, 1);
    assert_eq!(
        report.runtime_ids,
        vec![("ruby".to_string(), "3.3.5".to_string(), "0.0.1".to_string())]
    );
    assert_eq!(
        report.summary(),
        format!(
            "tebako bundle verify: OK — {} files, payload app 1.0, runtimes 1",
            files.len()
        )
    );
}

#[test]
fn bundle_verify_fails_named_on_a_tampered_payload() {
    let fx = Fixture::new("tamper");
    let out = fx.output();
    fx.run(&out, None, None, &[]).unwrap();
    let image = out.join("home/payloads/app/1.0.tfs");
    let mut bytes = fs::read(&image).unwrap();
    bytes[0] ^= 0xff;
    fs::remove_file(&image).unwrap();
    fs::write(&image, bytes).unwrap();
    let err = bundle::verify(&out).unwrap_err();
    assert_eq!(err.code, 70, "{err:?}");
    assert!(err.message.contains("sha256 mismatch"), "{err:?}");
    assert!(err.message.contains("home/payloads/app/1.0.tfs"), "{err:?}");
}

#[test]
fn bundle_verify_fails_named_on_a_missing_listed_file() {
    let fx = Fixture::new("missing");
    let out = fx.output();
    fx.run(&out, None, None, &[]).unwrap();
    fs::remove_file(out.join("home/config.yaml")).unwrap();
    let err = bundle::verify(&out).unwrap_err();
    assert_eq!(err.code, 70, "{err:?}");
    assert!(
        err.message.contains("missing file home/config.yaml"),
        "{err:?}"
    );
}

#[test]
fn bundle_verify_fails_named_on_an_extra_file() {
    let fx = Fixture::new("extra");
    let out = fx.output();
    fx.run(&out, None, None, &[]).unwrap();
    fs::write(out.join("home/extra.txt"), b"untracked").unwrap();
    let err = bundle::verify(&out).unwrap_err();
    assert_eq!(err.code, 70, "{err:?}");
    assert!(
        err.message.contains("unexpected file home/extra.txt"),
        "{err:?}"
    );
}

#[test]
fn bundle_verify_checks_the_staged_store_trust_anchors() {
    // Payload tampered AND the integrity manifest rewritten to agree: the
    // payload's own `.sha256` sidecar is the remaining anchor and must fail.
    let fx = Fixture::new("anchor-payload");
    let out = fx.output();
    fx.run(&out, None, None, &[]).unwrap();
    let image = out.join("home/payloads/app/1.0.tfs");
    let mut bytes = fs::read(&image).unwrap();
    bytes[0] ^= 0xff;
    fs::remove_file(&image).unwrap();
    fs::write(&image, &bytes).unwrap();
    rewrite_manifest_entry(
        &out,
        "home/payloads/app/1.0.tfs",
        &sha256_hex(&bytes),
        bytes.len() as u64,
    );
    let err = bundle::verify(&out).unwrap_err();
    assert_eq!(err.code, 70, "{err:?}");
    assert!(err.message.contains("trust anchor mismatch"), "{err:?}");
    assert!(err.message.contains("payload app"), "{err:?}");

    // The same rule for a runtime artifact (the env image).
    let fx = Fixture::new("anchor-runtime");
    let out = fx.output();
    fx.run(&out, None, None, &[]).unwrap();
    let platform = tebako_shim::runtime::platform_string();
    let image_rel = format!(
        "home/runtimes/ruby-3.3.5-0.0.1-{platform}/tebako-runtime-0.0.1-3.3.5-{platform}.tfs"
    );
    let image = out.join(&image_rel);
    let mut bytes = fs::read(&image).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x01;
    fs::remove_file(&image).unwrap();
    fs::write(&image, &bytes).unwrap();
    rewrite_manifest_entry(&out, &image_rel, &sha256_hex(&bytes), bytes.len() as u64);
    let err = bundle::verify(&out).unwrap_err();
    assert_eq!(err.code, 70, "{err:?}");
    assert!(err.message.contains("trust anchor mismatch"), "{err:?}");
    assert!(err.message.contains("runtime"), "{err:?}");
}

#[test]
fn bundle_verify_accepts_a_packed_archive() {
    let fx = Fixture::new("verify-archive");
    let out = fx.output();
    let outcome = fx.run(&out, None, Some(ArchiveFormat::TarGz), &[]).unwrap();
    let archive = outcome.archive.unwrap();
    let from_dir = bundle::verify(&out).unwrap();
    let from_archive = bundle::verify(&archive).unwrap();
    assert_eq!(from_archive.files, from_dir.files);
    assert_eq!(from_archive.payload, "app");
    assert_eq!(from_archive.version, "1.0");
    assert_eq!(from_archive.runtimes, 1);
    assert!(from_archive
        .summary()
        .starts_with("tebako bundle verify: OK —"));
}

#[test]
fn bundle_archive_is_deterministic_across_builds() {
    let fx = Fixture::new("deterministic");
    let out_a = fx.dir.join("out-a");
    let out_b = fx.dir.join("out-b");
    let a = fx
        .run(&out_a, None, Some(ArchiveFormat::TarGz), &[])
        .unwrap();
    let b = fx
        .run(&out_b, None, Some(ArchiveFormat::TarGz), &[])
        .unwrap();
    let sha_a = sha256_hex(&fs::read(a.archive.unwrap()).unwrap());
    let sha_b = sha256_hex(&fs::read(b.archive.unwrap()).unwrap());
    if sha_a != sha_b {
        let mut fa = Vec::new();
        let mut fb = Vec::new();
        tree_fingerprints(&out_a, "", &mut fa);
        tree_fingerprints(&out_b, "", &mut fb);
        let mut diffs = Vec::new();
        for (path, digest) in &fa {
            match fb.iter().find(|(p, _)| p == path) {
                Some((_, other)) if other == digest => {}
                Some((_, other)) => diffs.push(format!("{path}: {digest} vs {other}")),
                None => diffs.push(format!("{path}: only in a")),
            }
        }
        for (path, _) in &fb {
            if !fa.iter().any(|(p, _)| p == path) {
                diffs.push(format!("{path}: only in b"));
            }
        }
        panic!("bundles differ:\n{}", diffs.join("\n"));
    }
}

#[test]
fn bundle_install_into_a_prefix_is_atomic_and_refuses_a_second_install() {
    let fx = Fixture::new("install-prefix");
    let out = fx.output();
    let outcome = fx.run(&out, None, Some(ArchiveFormat::TarGz), &[]).unwrap();
    let archive = outcome.archive.unwrap();
    let prefix = fx.dir.join("installed/prefix");
    let env = BTreeMap::new();
    let installed = bundle::install_bundle(&InstallRequest {
        source: &archive,
        prefix: Some(&prefix),
        home: None,
        shim_bin: None,
        env: &env,
    })
    .unwrap();
    assert_eq!(installed.payload, ("app".to_string(), "1.0".to_string()));
    assert_eq!(installed.prefix.as_deref(), Some(prefix.as_path()));
    assert!(installed.home.is_none());

    // The installer layout: bin/ + home/ (+ descriptor + manifest).
    for tool in ["tebako", "tebako-shim", "tfs", "tebako-pkg"] {
        let path = prefix.join("bin").join(format!("{tool}{}", exe_suffix()));
        assert!(path.is_file(), "missing {}", path.display());
    }
    assert!(prefix.join("BUNDLE.yaml").is_file());
    assert!(prefix.join("BUNDLE.files.yaml").is_file());
    assert_eq!(
        fs::read(prefix.join("home/payloads/app/1.0.tfs")).unwrap(),
        fs::read(fx.mirror.join("app-1.0.tfs")).unwrap()
    );

    // Shims are relative and resolve inside the installed prefix.
    #[cfg(unix)]
    {
        let shim = prefix
            .join("home/shims")
            .join(tebako_shim::manage::shim_file_name("app"));
        let target = fs::read_link(&shim).unwrap();
        assert_eq!(
            target,
            Path::new("../../bin").join(format!("tebako-shim{}", exe_suffix()))
        );
        let resolved = shim.parent().unwrap().join(&target).canonicalize().unwrap();
        assert!(resolved.starts_with(prefix.canonicalize().unwrap()));
    }

    // The audit journal carries the install event.
    let journal_path = prefix.join("home/journal.log");
    let journal = fs::read_to_string(&journal_path).unwrap();
    assert!(
        journal.contains("event=bundle-installed name=app version=1.0 mode=prefix"),
        "{journal}"
    );

    // A second install into the same prefix refuses, leaving it untouched.
    let err = bundle::install_bundle(&InstallRequest {
        source: &archive,
        prefix: Some(&prefix),
        home: None,
        shim_bin: None,
        env: &env,
    })
    .unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("already exists"), "{err:?}");
    let journal_after = fs::read_to_string(&journal_path).unwrap();
    assert_eq!(
        journal_after.matches("event=bundle-installed").count(),
        1,
        "{journal_after}"
    );
}

#[test]
fn bundle_install_into_home_rewrites_shims_only_when_a_target_is_given() {
    let fx = Fixture::new("install-home");
    let out = fx.output();
    fx.run(&out, None, None, &[]).unwrap();

    // Without --prefix / --shim-bin: non-shim content lands, shims are
    // skipped with a note.
    let home = fx.dir.join("home-a");
    let env = BTreeMap::new();
    let outcome = bundle::install_bundle(&InstallRequest {
        source: &out,
        prefix: None,
        home: Some(&home),
        shim_bin: None,
        env: &env,
    })
    .unwrap();
    assert!(home.join("config.yaml").is_file());
    assert!(home.join("payloads/app/1.0.tfs").is_file());
    assert!(home.join("runtimes").is_dir());
    assert!(!home.join("shims/app").exists());
    assert!(
        outcome
            .notes
            .iter()
            .any(|n| n.contains("shims were not installed")),
        "{:?}",
        outcome.notes
    );
    let journal = fs::read_to_string(home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=bundle-installed name=app version=1.0 mode=home"),
        "{journal}"
    );

    // With --shim-bin: every shim points at the given dispatcher.
    let shim_bin = fx.dir.join("installed-tebako-shim");
    fs::write(&shim_bin, b"fake shim\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&shim_bin, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let home2 = fx.dir.join("home-b");
    let outcome2 = bundle::install_bundle(&InstallRequest {
        source: &out,
        prefix: None,
        home: Some(&home2),
        shim_bin: Some(&shim_bin),
        env: &env,
    })
    .unwrap();
    let app_shim = tebako_shim::manage::shim_file_name("app");
    assert!(
        outcome2.shims.contains(&app_shim),
        "want {app_shim} in {:?}",
        outcome2.shims
    );
    #[cfg(unix)]
    {
        let shim = home2
            .join("shims")
            .join(tebako_shim::manage::shim_file_name("app"));
        let target = fs::read_link(&shim).unwrap();
        assert_eq!(target, shim_bin);
    }

    // Without either flag, TEBAKO_HOME is the default --home.
    let home3 = fx.dir.join("home-c");
    let mut env3 = BTreeMap::new();
    env3.insert(
        "TEBAKO_HOME".to_string(),
        home3.to_string_lossy().to_string(),
    );
    let outcome3 = bundle::install_bundle(&InstallRequest {
        source: &out,
        prefix: None,
        home: None,
        shim_bin: None,
        env: &env3,
    })
    .unwrap();
    assert_eq!(outcome3.home.as_deref(), Some(home3.as_path()));
    assert!(home3.join("config.yaml").is_file());

    // Neither flag nor TEBAKO_HOME: named usage error.
    let env4 = BTreeMap::new();
    let err = bundle::install_bundle(&InstallRequest {
        source: &out,
        prefix: None,
        home: None,
        shim_bin: None,
        env: &env4,
    })
    .unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(err.message.contains("needs a target"), "{err:?}");
}

#[test]
fn bundle_install_and_verify_never_touch_the_network() {
    let fx = Fixture::new("offline");
    let out = fx.output();
    let outcome = fx.run(&out, None, Some(ArchiveFormat::TarGz), &[]).unwrap();
    let archive = outcome.archive.unwrap();
    // Remove the source mirror entirely: the bundle must stand alone.
    fs::remove_dir_all(&fx.mirror).unwrap();

    let report = bundle::verify(&archive).unwrap();
    assert_eq!(report.payload, "app");
    assert_eq!(report.version, "1.0");
    // diff against a rebuilt archive copy (same bundle) stays offline too.
    let diff = bundle::diff(&out, &archive).unwrap();
    assert!(diff.is_empty(), "{diff:?}");

    let prefix = fx.dir.join("offline-prefix");
    let env = BTreeMap::new();
    bundle::install_bundle(&InstallRequest {
        source: &archive,
        prefix: Some(&prefix),
        home: None,
        shim_bin: None,
        env: &env,
    })
    .unwrap();
    assert!(prefix.join(format!("bin/tebako{}", exe_suffix())).is_file());
    let home = fx.dir.join("offline-home");
    bundle::install_bundle(&InstallRequest {
        source: &out,
        prefix: None,
        home: Some(&home),
        shim_bin: None,
        env: &env,
    })
    .unwrap();
    assert!(home.join("config.yaml").is_file());
}

#[test]
fn bundle_diff_reports_changed_files_and_stable_json() {
    let fx = Fixture::new("diff");
    let old = fx.dir.join("old-bundle");
    let new = fx.dir.join("new-bundle");
    fx.run(&old, None, None, &[]).unwrap();
    republish_payload(&fx, &zip_image(&[("bin/app", b"app v2\n")]));
    fx.run(&new, None, None, &[]).unwrap();

    let diff = bundle::diff(&old, &new).unwrap();
    assert!(!diff.is_empty());
    assert!(!diff.payload_changed, "same name+version");
    assert!(
        diff.changed
            .iter()
            .any(|p| p == "home/payloads/app/1.0.tfs"),
        "changed: {:?}",
        diff.changed
    );
    assert!(
        diff.added
            .iter()
            .any(|p| p.starts_with("home/pool/sha256/")),
        "added: {:?}",
        diff.added
    );
    assert!(
        diff.removed
            .iter()
            .any(|p| p.starts_with("home/pool/sha256/")),
        "removed: {:?}",
        diff.removed
    );
    let json = diff.to_json();
    assert_eq!(json, bundle::diff(&old, &new).unwrap().to_json());
    let doc = tebako_json::parse(&json).unwrap();
    assert_eq!(doc.find("schema_version").and_then(|v| v.as_u64()), Some(1));
    assert!(json.contains("home/payloads/app/1.0.tfs"), "{json}");
    assert!(json.contains("\"changed\""), "{json}");

    // A bundle compared with itself is empty.
    assert!(bundle::diff(&old, &old).unwrap().is_empty());
}

#[test]
fn bundle_upgrade_installs_only_changed_files_on_a_prefix() {
    let fx = Fixture::new("upgrade-prefix");
    let old_out = fx.output();
    fx.run(&old_out, None, None, &[]).unwrap();
    let prefix = fx.dir.join("prefix-install");
    let env = BTreeMap::new();
    bundle::install_bundle(&InstallRequest {
        source: &old_out,
        prefix: Some(&prefix),
        home: None,
        shim_bin: None,
        env: &env,
    })
    .unwrap();
    let config_path = prefix.join("home/config.yaml");
    let config_before = fs::read(&config_path).unwrap();
    #[cfg(unix)]
    let ino_before = {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(&config_path).unwrap().ino()
    };

    republish_payload(&fx, &zip_image(&[("bin/app", b"app v2\n")]));
    let new_out = fx.dir.join("new-out");
    fx.run(&new_out, None, None, &[]).unwrap();
    let outcome = bundle::upgrade_bundle(&prefix, &new_out).unwrap();
    assert_eq!(outcome.layout, "prefix");
    assert!(outcome.added >= 1, "{outcome:?}");
    assert!(outcome.changed >= 1, "{outcome:?}");
    assert!(outcome.unchanged > 0, "{outcome:?}");
    assert!(!outcome.removed.is_empty(), "{outcome:?}");
    assert_eq!(
        fs::read(prefix.join("home/payloads/app/1.0.tfs")).unwrap(),
        fs::read(fx.mirror.join("app-1.0.tfs")).unwrap()
    );
    // Unchanged files are preserved (same bytes and same inode).
    assert_eq!(fs::read(&config_path).unwrap(), config_before);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(fs::metadata(&config_path).unwrap().ino(), ino_before);
    }
    let journal = fs::read_to_string(prefix.join("home/journal.log")).unwrap();
    assert!(journal.contains("event=bundle-installed"), "{journal}");
    assert!(
        journal.contains("event=bundle-upgrade name=app version=1.0 mode=prefix via=bundle"),
        "{journal}"
    );
    assert_eq!(
        fs::read(prefix.join("BUNDLE.files.yaml")).unwrap(),
        fs::read(new_out.join("BUNDLE.files.yaml")).unwrap()
    );
}

#[test]
fn bundle_upgrade_handles_a_home_layout_and_refuses_an_unknown_target() {
    let fx = Fixture::new("upgrade-home");
    let old_out = fx.output();
    fx.run(&old_out, None, None, &[]).unwrap();
    let home = fx.dir.join("home-store");
    let env = BTreeMap::new();
    bundle::install_bundle(&InstallRequest {
        source: &old_out,
        prefix: None,
        home: Some(&home),
        shim_bin: None,
        env: &env,
    })
    .unwrap();
    let config_before = fs::read(home.join("config.yaml")).unwrap();

    republish_payload(&fx, &zip_image(&[("bin/app", b"app v2\n")]));
    let new_out = fx.dir.join("new-out");
    fx.run(&new_out, None, None, &[]).unwrap();
    let outcome = bundle::upgrade_bundle(&home, &new_out).unwrap();
    assert_eq!(outcome.layout, "home");
    assert!(outcome.added + outcome.changed >= 1, "{outcome:?}");
    assert_eq!(
        fs::read(home.join("payloads/app/1.0.tfs")).unwrap(),
        fs::read(fx.mirror.join("app-1.0.tfs")).unwrap()
    );
    assert_eq!(fs::read(home.join("config.yaml")).unwrap(), config_before);
    let journal = fs::read_to_string(home.join("journal.log")).unwrap();
    assert!(
        journal.contains("event=bundle-installed name=app version=1.0 mode=home"),
        "{journal}"
    );
    assert!(
        journal.contains("event=bundle-upgrade name=app version=1.0 mode=home via=bundle"),
        "{journal}"
    );

    // A directory that is neither a prefix install nor a TEBAKO_HOME fails named.
    let empty = fx.dir.join("not-a-bundle");
    fs::create_dir_all(&empty).unwrap();
    let err = bundle::upgrade_bundle(&empty, &new_out).unwrap_err();
    assert_eq!(err.code, 65, "{err:?}");
    assert!(
        err.message.contains("not an installed bundle layout"),
        "{err:?}"
    );
}

#[test]
fn bundle_cli_verbs_verify_install_diff_and_upgrade() {
    let fx = Fixture::new("cli-verbs");
    let old_out = fx.output();
    let outcome = fx
        .run(&old_out, None, Some(ArchiveFormat::TarGz), &[])
        .unwrap();
    let archive = outcome.archive.unwrap();

    let out = std::process::Command::new(tebako_bin())
        .arg("bundle")
        .arg("verify")
        .arg(&archive)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("tebako bundle verify: OK —"), "{stdout}");
    assert!(stdout.contains("payload app 1.0"), "{stdout}");

    let prefix = fx.dir.join("cli-prefix");
    let out = std::process::Command::new(tebako_bin())
        .arg("bundle")
        .arg("install")
        .arg(&archive)
        .arg("--prefix")
        .arg(&prefix)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(prefix.join(format!("bin/tebako{}", exe_suffix())).is_file());
    assert!(prefix.join("home/config.yaml").is_file());

    republish_payload(&fx, &zip_image(&[("bin/app", b"app v2\n")]));
    let new_out = fx.dir.join("cli-new");
    fx.run(&new_out, None, None, &[]).unwrap();
    let diff_out = std::process::Command::new(tebako_bin())
        .arg("bundle")
        .arg("diff")
        .arg(&old_out)
        .arg(&new_out)
        .arg("--json")
        .output()
        .unwrap();
    assert!(
        diff_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&diff_out.stderr)
    );
    let stdout = String::from_utf8_lossy(&diff_out.stdout);
    let doc = tebako_json::parse(stdout.trim()).unwrap_or_else(|e| {
        panic!("stdout must be the JSON document alone ({e}): {stdout}");
    });
    assert_eq!(doc.find("schema_version").and_then(|v| v.as_u64()), Some(1));
    assert!(stdout.contains("home/payloads/app/1.0.tfs"), "{stdout}");

    let upgrade_out = std::process::Command::new(tebako_bin())
        .arg("bundle")
        .arg("upgrade")
        .arg(&prefix)
        .arg(&new_out)
        .output()
        .unwrap();
    assert!(
        upgrade_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&upgrade_out.stderr)
    );
    let stdout = String::from_utf8_lossy(&upgrade_out.stdout);
    assert!(
        stdout.contains("upgraded app 1.0 -> app 1.0 (prefix)"),
        "{stdout}"
    );
    assert_eq!(
        fs::read(prefix.join("home/payloads/app/1.0.tfs")).unwrap(),
        fs::read(fx.mirror.join("app-1.0.tfs")).unwrap()
    );
}
