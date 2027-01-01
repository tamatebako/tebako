//! Reference-decoder tests for `docs/spec/schemas/store-layout.yaml`
//! (spec 05 §3 / spec 18 C13): pin the card's path grammar and
//! layout-version marker to the store's owning modules and exercise
//! accept/reject store-layout fixtures.

use std::path::{Path, PathBuf};

use tebako_resolve::store::{
    ensure_layout, LayoutCheck, StoreLayoutError, LAYOUT_VERSION_FILE, STORE_LAYOUT_VERSION,
};

const CARD: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/spec/schemas/store-layout.yaml"
));

fn yaml() -> serde_norway::Value {
    serde_norway::from_str(CARD).expect("docs/spec/schemas/store-layout.yaml parses")
}

fn at<'a>(v: &'a serde_norway::Value, path: &[&str]) -> &'a serde_norway::Value {
    let mut cur = v;
    for key in path {
        cur = cur
            .get(*key)
            .unwrap_or_else(|| panic!("missing {key} in {path:?}"));
    }
    cur
}

fn text_at<'a>(v: &'a serde_norway::Value, path: &[&str]) -> &'a str {
    at(v, path)
        .as_str()
        .unwrap_or_else(|| panic!("{path:?} is not a string"))
}

fn strings_at(v: &serde_norway::Value, path: &[&str]) -> Vec<String> {
    at(v, path)
        .as_sequence()
        .unwrap_or_else(|| panic!("{path:?} is not a sequence"))
        .iter()
        .map(|v| v.as_str().expect("sequence item string").to_string())
        .collect()
}

fn collect_paths(v: &serde_norway::Value, out: &mut Vec<String>) {
    match v {
        serde_norway::Value::Mapping(map) => {
            for (k, val) in map {
                if k.as_str() == Some("path") {
                    if let Some(path) = val.as_str() {
                        out.push(path.to_string());
                    }
                }
                collect_paths(val, out);
            }
        }
        serde_norway::Value::Sequence(items) => {
            for item in items {
                collect_paths(item, out);
            }
        }
        _ => {}
    }
}

fn path_exists(paths: &[String], pattern: &str) -> bool {
    paths.iter().any(|p| p == pattern)
}

fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tebako-store-layout-schema-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn schema_card_conventions_and_header() {
    let card = yaml();
    assert_eq!(text_at(&card, &["schema"]), "store-layout");
    assert_eq!(at(&card, &["schema_version"]).as_u64(), Some(1));
    assert_eq!(at(&card, &["schema_minor"]).as_u64(), Some(2));
    assert_eq!(text_at(&card, &["status"]), "normative");
    assert!(text_at(&card, &["owner"]).contains("crates/tpkg"));
    assert!(text_at(&card, &["owner"]).contains("crates/tebako-wasm"));
    for key in [
        "major_minor",
        "unknown_fields",
        "unknown_major",
        "missing_schema_version",
        "type_changes",
        "deprecation_window",
        "critical_flag",
        "lists_stay_lists",
    ] {
        assert!(
            at(&card, &["evolution"]).get(key).is_some(),
            "evolution key {key:?}"
        );
    }
}

#[test]
fn schema_root_resolution_matches_tebako_home_owner() {
    let card = yaml();
    assert_eq!(text_at(&card, &["declaration", "root"]), "$TEBAKO_HOME");
    assert_eq!(
        strings_at(&card, &["declaration", "root_resolution", "order"]),
        vec!["env", "bundle_sibling", "platform_default"]
    );
    assert_eq!(
        text_at(&card, &["declaration", "root_resolution", "env_var"]),
        "TEBAKO_HOME"
    );
    let markers = strings_at(
        &card,
        &[
            "declaration",
            "root_resolution",
            "bundle_sibling",
            "markers",
        ],
    );
    assert_eq!(
        markers,
        vec![
            "config.yaml",
            "shims",
            "payloads",
            "runtimes",
            "registries",
            "keys",
            "trust"
        ]
    );
    assert_eq!(
        text_at(&card, &["declaration", "root_resolution", "grammar_owner"]),
        "tpkg::runtime_store::tebako_home"
    );
    assert_eq!(
        text_at(
            &card,
            &[
                "declaration",
                "root_resolution",
                "platform_default",
                "posix"
            ]
        ),
        "~/.tebako"
    );

    // Env wins; each listed store marker makes a bundle home; the default
    // tier follows when env and bundle are silent.
    let home = tpkg::runtime_store::tebako_home_with(
        |k| (k == "TEBAKO_HOME").then(|| "/x/env".to_string()),
        None,
    )
    .unwrap();
    assert_eq!(home.0, PathBuf::from("/x/env"));
    assert_eq!(home.1, tpkg::runtime_store::HomeSource::Env);

    for marker in &markers {
        let root = dir(&format!("marker-{}", marker.replace('.', "_")));
        let bundle_home = root.join("bundle").join("home");
        std::fs::create_dir_all(bundle_home.join(marker)).unwrap();
        let tool_dir = root.join("bundle").join("bin");
        std::fs::create_dir_all(&tool_dir).unwrap();
        let exe = tool_dir.join("tebako");
        assert_eq!(
            tpkg::runtime_store::bundle_sibling_home(&exe),
            Some(bundle_home.clone()),
            "marker {marker} must identify the bundle home"
        );
        let resolved = tpkg::runtime_store::tebako_home_with(
            |k| (k == "HOME").then(|| root.to_string_lossy().into_owned()),
            Some(&exe),
        )
        .unwrap();
        assert_eq!(
            resolved,
            (bundle_home, tpkg::runtime_store::HomeSource::BundleSibling)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    let root = dir("default");
    // The platform default keys differ: POSIX reads HOME -> <home>/.tebako;
    // windows reads LOCALAPPDATA -> <local>/tebako (then USERPROFILE -> .tebako).
    let resolved = tpkg::runtime_store::tebako_home_with(
        |k| {
            #[cfg(windows)]
            let key = "LOCALAPPDATA";
            #[cfg(not(windows))]
            let key = "HOME";
            (k == key).then(|| root.to_string_lossy().into_owned())
        },
        None,
    )
    .unwrap();
    #[cfg(windows)]
    let default_dir = root.join("tebako");
    #[cfg(not(windows))]
    let default_dir = root.join(".tebako");
    assert_eq!(resolved.0, default_dir);
    assert_eq!(resolved.1, tpkg::runtime_store::HomeSource::Default);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn layout_version_marker_matches_the_owner_and_accepts_rejects() {
    let card = yaml();
    assert_eq!(
        text_at(&card, &["declaration", "layout_version", "file"]),
        LAYOUT_VERSION_FILE
    );
    assert_eq!(
        at(&card, &["declaration", "layout_version", "current"]).as_u64(),
        Some(STORE_LAYOUT_VERSION as u64)
    );
    assert!(
        text_at(&card, &["declaration", "layout_version", "constant_owner"])
            .contains("STORE_LAYOUT_VERSION")
    );

    let home = dir("layout");
    std::fs::remove_dir_all(&home).unwrap();
    // valid: new store is created at the current version
    assert_eq!(ensure_layout(&home).unwrap(), LayoutCheck::Created);
    assert_eq!(
        std::fs::read_to_string(home.join(LAYOUT_VERSION_FILE)).unwrap(),
        format!("{STORE_LAYOUT_VERSION}\n")
    );
    assert_eq!(ensure_layout(&home).unwrap(), LayoutCheck::Current);

    // reject: newer version is the upgrade refusal (S41)
    std::fs::write(
        home.join(LAYOUT_VERSION_FILE),
        format!("{}\n", STORE_LAYOUT_VERSION + 1),
    )
    .unwrap();
    assert!(matches!(
        ensure_layout(&home),
        Err(StoreLayoutError::Newer { .. })
    ));

    // reject: corrupt stamp is named, never guessed
    std::fs::write(home.join(LAYOUT_VERSION_FILE), "not-a-number\n").unwrap();
    assert!(matches!(
        ensure_layout(&home),
        Err(StoreLayoutError::Corrupt { .. })
    ));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn schema_path_grammar_matches_store_owners() {
    let card = yaml();
    let mut paths = Vec::new();
    collect_paths(at(&card, &["grammar", "entries"]), &mut paths);
    for required in [
        "layout-version",
        "config.yaml",
        "journal.log",
        "journal.log.seal",
        "keys/press-local.pub",
        "keys/press-local.key",
        "keyring/trusted.pgp",
        "keyring/successors/*.asc",
        "keyring/successors/<FINGERPRINT>.pub",
        "keyring/successors/<FINGERPRINT>.revoke.asc",
        "trust/<FINGERPRINT>.pub",
        "trust/ca/<name>.pem",
        "warned-legacy/<sha256(path|size|mtime)>",
        "runtimes/<lang>-<lv>-<ver>-<triplet>/",
        "payloads/<name>/",
        "shims/<command>",
        "shims/.disabled.yaml",
        "shims/.hidden.yaml",
        "shims/.runtime-own.yaml",
        "registries/<sha256-of-canonical-ref>.yaml",
        "registries/<sha256-of-canonical-ref>.fetched-at",
        "registries/<sha256-of-canonical-ref>.oci-manifest",
        "locks/<entry>.lock",
        "locks/resolve-<engine>.lock",
        "tmp/",
        "wasm-aot/",
        "wasm-aot/<host>/<engine-version>/<module-digest>.cwasm",
        "wasm-aot/<host>/<engine-version>/<module-digest>.cwasm.sha256",
        "wasm-aot/<host>/<engine-version>/<module-digest>.cwasm.origin",
    ] {
        assert!(
            path_exists(&paths, required),
            "schema card must list store path {required:?}"
        );
    }

    // Payload store helpers flow the card's path patterns.
    let home = Path::new("/h");
    let expand = |pattern: &str| -> PathBuf {
        pattern
            .replace("<name>", "xml2rfc")
            .replace("<version>", "3.34.0")
            .replace("<image>", "img.tfs")
            .replace("<NNNNNN>", "000007")
            .into()
    };
    let expect_payload = |pattern: &str| home.join(expand(pattern));
    let assert_pattern = |wanted: &str| {
        assert!(
            path_exists(&paths, wanted) || paths.iter().any(|p| p.ends_with(wanted)),
            "schema card must list {wanted:?}"
        );
    };
    assert_pattern("payloads/<name>/<version>.tfs");
    assert_pattern("payloads/<name>/<version>.tfs.sha256");
    assert_pattern("payloads/<name>/<version>.manifest.yaml");
    assert_pattern("payloads/<name>/<version>.tree/");
    assert_eq!(
        tpkg::payload_store::payload_dir(home, "xml2rfc"),
        expect_payload("payloads/<name>/")
    );
    assert_eq!(
        tpkg::payload_store::image_path(home, "xml2rfc", "3.34.0"),
        expect_payload("payloads/<name>/<version>.tfs")
    );
    assert_eq!(
        tpkg::payload_store::sha_marker_path(home, "xml2rfc", "3.34.0"),
        expect_payload("payloads/<name>/<version>.tfs.sha256")
    );
    assert_eq!(
        tpkg::payload_store::manifest_mirror_path(home, "xml2rfc", "3.34.0"),
        expect_payload("payloads/<name>/<version>.manifest.yaml")
    );
    assert_eq!(
        tpkg::payload_store::tree_path(home, "xml2rfc", "3.34.0"),
        expect_payload("payloads/<name>/<version>.tree")
    );

    // Lazy-store spellings flow the card's patterns.
    assert_pattern("<image>.lazy.json");
    assert_pattern("<image>.blksum.json");
    assert_pattern("<image>.blocks/<NNNNNN>.blk");
    assert_eq!(
        tpkg::lazy::descriptor_name("img.tfs"),
        expand("<image>.lazy.json")
    );
    assert_eq!(
        tpkg::lazy::blksum_cache_name("img.tfs"),
        expand("<image>.blksum.json")
    );
    assert_eq!(
        tpkg::lazy::blocks_dir_name("img.tfs"),
        expand("<image>.blocks")
    );
    assert_eq!(tpkg::lazy::block_name(7), expand("<NNNNNN>.blk"));

    // Trust directory spellings.
    assert_eq!(tpkg::runtime_store::trust_dir(home), home.join("trust"));
    assert_eq!(
        tpkg::runtime_store::trust_ca_dir(home),
        home.join("trust/ca")
    );
}

#[test]
fn path_component_rule_accepts_valid_and_rejects_invalid() {
    let card = yaml();
    assert_eq!(
        text_at(&card, &["grammar", "path_component_rule", "owner"]),
        "tpkg::payload_store::check_component"
    );
    for ok in ["xml2rfc", "3.34.0", "metanorma-iso", "v1_2"] {
        assert!(
            tpkg::payload_store::check_component("name", ok).is_ok(),
            "{ok:?} must be accepted"
        );
    }
    for bad in ["", ".", "..", "a/b", "a\\b", "a b", "a\tb", "a\nb"] {
        assert!(
            tpkg::payload_store::check_component("name", bad).is_err(),
            "{bad:?} must be rejected"
        );
    }
}

#[test]
fn schema_refusals_cover_the_named_layout_errors() {
    let card = yaml();
    let refusals = at(&card, &["refusals"])
        .as_sequence()
        .expect("refusals sequence");
    let text: String = refusals
        .iter()
        .map(|r| r.get("case").and_then(|v| v.as_str()).unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    for needle in [
        "layout-version newer",
        "layout-version older",
        "unparseable",
        "component",
        "fingerprint",
        "wasm-aot",
    ] {
        assert!(
            text.to_lowercase().contains(&needle.to_lowercase()),
            "refusal list must mention {needle:?}:\n{text}"
        );
    }
}
