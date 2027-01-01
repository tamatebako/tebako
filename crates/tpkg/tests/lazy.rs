//! The spec 39 lazy models cross-checked against their versioned JSON
//! Schemas (`schema/tpkg-blksum-v1.schema.json`,
//! `schema/tpkg-lazy-seed-v1.schema.json`): every rendered document
//! validates, and the schemas REJECT the malformed classes the parsers
//! name — the schema and the Rust model stay MECE with each other.

use tpkg::lazy::{Blksum, LazySeed, LAZY_GROUP_SIZE};

const HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn schema(name: &str) -> jsonschema::Validator {
    let path = format!("{}/../../schema/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    let json: serde_json::Value = serde_json::from_str(&text).expect("schema json");
    jsonschema::validator_for(&json).expect("the schema itself compiles")
}

fn instance(rendered: &str) -> serde_json::Value {
    serde_json::from_str(rendered).expect("the render is json")
}

#[test]
fn blksum_render_validates_against_the_schema() {
    let validator = schema("tpkg-blksum-v1.schema.json");
    let bytes: Vec<u8> = (0..(LAZY_GROUP_SIZE + 100) as usize)
        .map(|i| (i % 253) as u8)
        .collect();
    let sum = Blksum::from_image_bytes(&bytes);
    let doc = instance(&sum.render());
    assert!(
        validator.is_valid(&doc),
        "the rendered sidecar validates: {:?}",
        validator.iter_errors(&doc).collect::<Vec<_>>()
    );
    // The schema rejects what it can see (the digest/count-vs-size
    // cross-field math is the parser's check — JSON Schema cannot
    // spell it).
    let bad_digest: serde_json::Value = serde_json::from_str(&format!(
        "{{\"schema_version\":1,\"group_size\":4194304,\"size_bytes\":100,\"sha256\":\"{HEX}\",\"groups\":[\"not-hex\"]}}"
    ))
    .unwrap();
    assert!(!validator.is_valid(&bad_digest));
    let empty_groups: serde_json::Value = serde_json::from_str(&format!(
        "{{\"schema_version\":1,\"group_size\":4194304,\"size_bytes\":100,\"sha256\":\"{HEX}\",\"groups\":[]}}"
    ))
    .unwrap();
    assert!(!validator.is_valid(&empty_groups));
    let bad_size = sum.render().replace("4194304", "1048576");
    assert!(!validator.is_valid(&instance(&bad_size)));
}

#[test]
fn lazy_seed_render_validates_against_the_schema() {
    let validator = schema("tpkg-lazy-seed-v1.schema.json");
    let seed = LazySeed {
        source: "https://releases.example.test/tebako-runtime.tfs".to_string(),
        sha256: HEX.to_string(),
        blksum_sha256: HEX.to_string(),
        size_bytes: 2 * LAZY_GROUP_SIZE + 7,
        group_count: 3,
        startup: Vec::new(),
    };
    let doc = instance(&seed.render());
    assert!(
        validator.is_valid(&doc),
        "the rendered descriptor validates: {:?}",
        validator.iter_errors(&doc).collect::<Vec<_>>()
    );
    // The schema rejects what it can see (cross-field count math is
    // the parser's check — JSON Schema cannot spell it).
    let missing = seed.render().replace("\"blksum_sha256\":", "\"blksum\":");
    assert!(!validator.is_valid(&instance(&missing)));
    let bad_version = seed
        .render()
        .replace("\"schema_version\":1", "\"schema_version\":2");
    assert!(!validator.is_valid(&instance(&bad_version)));
}

#[test]
fn the_lazy_wire_is_host_gated_by_the_boot_tier() {
    // tebako#853: the windows materialize tier extracts a host tree from
    // the image FILE, so a seeded entry has nothing to mount there. The
    // predicate is the ONE owner of that capability answer; every fetch
    // planner consults it instead of re-deriving the platform rule.
    if cfg!(windows) {
        assert!(
            !tpkg::lazy::host_boot_reads_lazy(),
            "the windows materialize tier cannot read a seeded entry"
        );
    } else {
        assert!(
            tpkg::lazy::host_boot_reads_lazy(),
            "the POSIX tiers read a seeded entry through the lazy byte source"
        );
    }
}

/// The boot set's fixture entries: one inside group 0, one spanning the
/// group 0/1 boundary, one wholly in group 2.
fn startup_entries() -> Vec<tpkg::lazy::StartupEntry> {
    vec![
        tpkg::lazy::StartupEntry {
            path: "/lib/ruby/3.4/rubygems.rb".to_string(),
            digest: HEX.to_string(),
            offset: 1024,
            length: 2048,
        },
        tpkg::lazy::StartupEntry {
            path: "/lib/ruby/3.4/ruby.rb".to_string(),
            digest: HEX.to_string(),
            offset: LAZY_GROUP_SIZE - 16,
            length: 64,
        },
        tpkg::lazy::StartupEntry {
            path: "/lib/ruby/3.4/rbconfig.rb".to_string(),
            digest: HEX.to_string(),
            offset: 2 * LAZY_GROUP_SIZE,
            length: 7,
        },
    ]
}

#[test]
fn the_startup_list_round_trips_and_validates_against_the_schema() {
    let validator = schema("tpkg-lazy-seed-v1.schema.json");
    let seed = LazySeed {
        source: "https://releases.example.test/tebako-runtime.tfs".to_string(),
        sha256: HEX.to_string(),
        blksum_sha256: HEX.to_string(),
        size_bytes: 2 * LAZY_GROUP_SIZE + 7,
        group_count: 3,
        startup: startup_entries(),
    };
    let rendered = seed.render();
    let doc = instance(&rendered);
    assert!(
        validator.is_valid(&doc),
        "the rendered descriptor with a boot set validates: {:?}",
        validator.iter_errors(&doc).collect::<Vec<_>>()
    );
    // The parse is the inverse: the boot set survives the round trip
    // element for element.
    let parsed = LazySeed::parse(&rendered).expect("the descriptor parses");
    assert_eq!(parsed, seed);
    // A torn boot set is the schema's rejection (the parser drops the
    // element instead — the boot set is a hint, never a failure).
    let torn = rendered.replace("\"length\":2048", "\"length\":0");
    assert!(!validator.is_valid(&instance(&torn)));
    assert!(
        tpkg::lazy::parse_startup_text(
            "[{\"path\":\"/a\",\"digest\":\"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\",\"offset\":0,\"length\":0}]"
        )
        .is_empty(),
        "a zero-length extent is dropped, never an error"
    );
}

#[test]
fn a_seed_without_a_boot_set_renders_byte_identical_with_the_pre_startup_form() {
    let seed = LazySeed {
        source: "https://releases.example.test/tebako-runtime.tfs".to_string(),
        sha256: HEX.to_string(),
        blksum_sha256: HEX.to_string(),
        size_bytes: 2 * LAZY_GROUP_SIZE + 7,
        group_count: 3,
        startup: Vec::new(),
    };
    let rendered = seed.render();
    assert!(
        !rendered.contains("startup"),
        "an empty boot set renders nothing at all: {rendered}"
    );
    // The additive rule: a descriptor that carries no `startup` key
    // (every pre-boot-set seed) parses to the empty list.
    let parsed = LazySeed::parse(&rendered).unwrap();
    assert!(parsed.startup.is_empty());
    // A torn `startup` value is the empty list too — never a parse error.
    let with_torn = rendered.replace(
        "\"group_count\":3",
        "\"group_count\":3,\"startup\":\"nope\"",
    );
    assert!(LazySeed::parse(&with_torn).unwrap().startup.is_empty());
    let with_garbage = rendered.replace(
        "\"group_count\":3",
        "\"group_count\":3,\"startup\":[{\"path\":\"/x\"},7]",
    );
    assert!(LazySeed::parse(&with_garbage).unwrap().startup.is_empty());
}

#[test]
fn the_boot_set_maps_onto_group_indices_in_order() {
    let seed = LazySeed {
        source: "https://releases.example.test/tebako-runtime.tfs".to_string(),
        sha256: HEX.to_string(),
        blksum_sha256: HEX.to_string(),
        size_bytes: 2 * LAZY_GROUP_SIZE + 7,
        group_count: 3,
        startup: startup_entries(),
    };
    // Entry 0 → group 0; entry 1 spans the boundary → groups 0 and 1;
    // entry 2 → group 2. Ascending, deduplicated.
    assert_eq!(seed.startup_groups(), vec![0, 1, 2]);
    // A stale entry (past the image's end) contributes nothing; an
    // extent that runs off the end clamps to the last group.
    let mut stale = seed.clone();
    stale.startup = vec![
        tpkg::lazy::StartupEntry {
            path: "/gone".to_string(),
            digest: HEX.to_string(),
            offset: 5 * LAZY_GROUP_SIZE,
            length: 10,
        },
        tpkg::lazy::StartupEntry {
            path: "/tail".to_string(),
            digest: HEX.to_string(),
            offset: 2 * LAZY_GROUP_SIZE + 1,
            length: LAZY_GROUP_SIZE,
        },
    ];
    assert_eq!(stale.startup_groups(), vec![2]);
    // No boot set → no groups.
    let mut none = seed.clone();
    none.startup = Vec::new();
    assert!(none.startup_groups().is_empty());
}
