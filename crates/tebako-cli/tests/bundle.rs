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

use tebako_cli::bundle::{self, ArchiveFormat, BundleOutcome, BundleRequest};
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
    let dec = flate2::read::GzDecoder::new(file);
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
    let base = out.file_name().unwrap().to_string_lossy().to_string();
    assert!(
        names
            .iter()
            .any(|n| *n == format!("{base}/home/config.yaml")),
        "config packed: {names:?}"
    );
    #[cfg(unix)]
    assert!(
        link_names.iter().any(|n| n.contains("shims/app")),
        "the shim link survived the pack: {link_names:?}"
    );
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
