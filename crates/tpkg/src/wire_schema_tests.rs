//! Reference-decoder tests for `docs/spec/schemas/tpkg-wire.yaml`
//! (spec 02): pin the schema's offset/size/type/meaning tables to the
//! normative tpkg parser constants, then drive the real encoder/parser
//! with valid and invalid fixtures.

use std::io::Cursor;

use serde::Deserialize;

use crate::*;

const CARD: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/spec/schemas/tpkg-wire.yaml"
));

#[derive(Debug, Deserialize)]
struct Card {
    schema: String,
    schema_version: u32,
    schema_minor: u32,
    status: String,
    owner: String,
    evolution: serde_norway::Value,
    grammar: Grammar,
}

#[derive(Debug, Deserialize)]
struct Grammar {
    file_anatomy: FileAnatomy,
    trailer_header: TrailerHeader,
    slot_record: SlotRecord,
    v2_signing_extension: V2ExtensionSchema,
    extension_block: ExtensionBlockSchema,
    package_flags: PackageFlagsSchema,
    format_ids: FormatIdsSchema,
    ext_block_types: ExtBlockTypesSchema,
    validation: serde_norway::Value,
}

#[derive(Debug, Deserialize)]
struct FileAnatomy {
    order: Vec<String>,
    optional: Vec<String>,
    trailer_header_position: String,
    trailer_header_size: u64,
    trailer_header_size_constant: String,
    slot_table_size: String,
    slot_table_entry_size: u64,
    slot_table_entry_size_constant: String,
    magic_prefix_len: u64,
    magic_prefix_len_constant: String,
}

#[derive(Debug, Deserialize)]
struct TrailerHeader {
    size: u64,
    size_constant: String,
    endian: String,
    fields: Vec<Field>,
    total_size: u64,
    total_size_constant: String,
}

#[derive(Debug, Deserialize)]
struct SlotRecord {
    size: u64,
    size_constant: String,
    endian: String,
    fields: Vec<Field>,
    total_size: u64,
    total_size_constant: String,
}

#[derive(Debug, Deserialize)]
struct V2ExtensionSchema {
    present_when: String,
    endian: String,
    fixed_size: u64,
    fixed_size_constant: String,
    fields: Vec<Field>,
    canonical_signed_region: SignedRegion,
}

#[derive(Debug, Deserialize)]
struct SignedRegion {
    contents: Vec<String>,
    excludes: Vec<String>,
    span_order: String,
    reference: String,
    meaning: String,
}

#[derive(Debug, Deserialize)]
struct ExtensionBlockSchema {
    header_size: u64,
    header_size_constant: String,
    endian: String,
    fields: Vec<Field>,
}

#[derive(Debug, Deserialize)]
struct PackageFlagsSchema {
    width: u64,
    unknown_set_bits: String,
    bits: Vec<FlagSchema>,
}

#[derive(Debug, Deserialize)]
struct FlagSchema {
    bit: u32,
    mask: u64,
    name: String,
    constant: String,
    meaning: String,
}

#[derive(Debug, Deserialize)]
struct FormatIdsSchema {
    max_id: u64,
    max_id_constant: String,
    unallocated_from: u64,
    values: Vec<FormatIdSchema>,
}

#[derive(Debug, Deserialize)]
struct FormatIdSchema {
    id: u64,
    name: String,
    constant: String,
    status: Option<String>,
    meaning: String,
}

#[derive(Debug, Deserialize)]
struct ExtBlockTypesSchema {
    critical_flag: ExtFlagSchema,
    base_type_mask: u64,
    reserved_base_type: u64,
    values: Vec<ExtTypeSchema>,
}

#[derive(Debug, Deserialize)]
struct ExtFlagSchema {
    bit: u32,
    mask: u64,
    name: String,
    constant: String,
    meaning: String,
}

#[derive(Debug, Deserialize)]
struct ExtTypeSchema {
    #[serde(rename = "type")]
    block_type: u64,
    name: String,
    constant: String,
    status: String,
    meaning: String,
}

#[derive(Debug, Deserialize)]
struct Field {
    offset: Scalar,
    size: Scalar,
    #[serde(rename = "type")]
    type_: String,
    field: String,
    meaning: String,
    #[serde(default)]
    constant: Option<String>,
    #[serde(default)]
    endian: Option<String>,
    #[serde(default)]
    size_constant: Option<String>,
    #[serde(default)]
    element_size: Option<u64>,
    #[serde(default)]
    element_size_constant: Option<String>,
    #[serde(default)]
    min: Option<u64>,
    #[serde(default)]
    max: Option<u64>,
    #[serde(default)]
    max_constant: Option<String>,
    #[serde(default)]
    value: Option<Scalar>,
    #[serde(default)]
    value_hex: Option<String>,
    #[serde(default)]
    value_nonzero: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum Scalar {
    Int(u64),
    Str(String),
}

impl Scalar {
    fn int(&self, what: &str) -> u64 {
        match self {
            Scalar::Int(n) => *n,
            Scalar::Str(s) => panic!("{what} must be an integer, got string {s:?}"),
        }
    }

    fn text(&self) -> String {
        match self {
            Scalar::Int(n) => n.to_string(),
            Scalar::Str(s) => s.clone(),
        }
    }
}

fn card() -> Card {
    serde_norway::from_str(CARD).expect("docs/spec/schemas/tpkg-wire.yaml parses")
}

fn field<'a>(fields: &'a [Field], name: &str) -> &'a Field {
    fields
        .iter()
        .find(|f| f.field == name)
        .unwrap_or_else(|| panic!("schema field {name:?} is missing"))
}

fn val<'a>(v: &'a serde_norway::Value, path: &[&str]) -> &'a serde_norway::Value {
    let mut cur = v;
    for key in path {
        cur = cur
            .get(*key)
            .unwrap_or_else(|| panic!("missing {key} in {path:?}"));
    }
    cur
}

fn val_u64(v: &serde_norway::Value, path: &[&str]) -> u64 {
    val(v, path)
        .as_u64()
        .unwrap_or_else(|| panic!("{path:?} is not an integer"))
}

fn val_str<'a>(v: &'a serde_norway::Value, path: &[&str]) -> &'a str {
    val(v, path)
        .as_str()
        .unwrap_or_else(|| panic!("{path:?} is not a string"))
}

#[test]
fn schema_card_conventions_and_constants() {
    let card = card();
    assert_eq!(card.schema, "tpkg-wire");
    assert_eq!(card.schema_version, 1);
    assert_eq!(card.schema_minor, 0);
    assert_eq!(card.status, "normative");
    assert!(card.owner.contains("crates/tpkg"), "owner: {}", card.owner);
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
            card.evolution.get(key).is_some(),
            "evolution law key {key:?} missing"
        );
    }
}

#[test]
fn file_anatomy_matches_constants() {
    let g = card().grammar;
    let a = &g.file_anatomy;
    assert_eq!(
        a.order,
        vec![
            "payload_bytes",
            "slot_table",
            "extension_blocks",
            "v2_signing_extension",
            "trailer_header"
        ]
    );
    assert_eq!(a.optional, vec!["extension_blocks", "v2_signing_extension"]);
    assert_eq!(a.trailer_header_position, "logical_eof");
    assert_eq!(a.trailer_header_size, TPKG_HEADER_SIZE as u64);
    assert_eq!(a.trailer_header_size_constant, "TPKG_HEADER_SIZE");
    assert_eq!(a.slot_table_entry_size, TPKG_SLOT_SIZE as u64);
    assert_eq!(a.slot_table_entry_size_constant, "TPKG_SLOT_SIZE");
    assert_eq!(a.slot_table_size, format!("slot_count * {TPKG_SLOT_SIZE}"));
    assert_eq!(a.magic_prefix_len, TPKG_MAGIC_PREFIX_LEN as u64);
    assert_eq!(a.magic_prefix_len_constant, "TPKG_MAGIC_PREFIX_LEN");
}

#[test]
fn trailer_header_offsets_sizes_types_match_codec_constants() {
    let g = card().grammar;
    let h = &g.trailer_header;
    assert_eq!(h.size, TPKG_HEADER_SIZE as u64);
    assert_eq!(h.total_size, TPKG_HEADER_SIZE as u64);
    assert_eq!(h.size_constant, "TPKG_HEADER_SIZE");
    assert_eq!(h.total_size_constant, "TPKG_HEADER_SIZE");
    assert_eq!(h.endian, "little");
    assert_eq!(h.fields.len(), 8);

    let expected: [(&str, usize, usize, &str); 8] = [
        ("magic", off::MAGIC, TPKG_MAGIC_LEN, "bytes[10]"),
        ("version", off::VERSION, 4, "u32"),
        ("package_flags", off::PACKAGE_FLAGS, 4, "u32"),
        ("slot_count", off::SLOT_COUNT, 4, "u32"),
        ("slot_table_offset", off::TABLE, 8, "u64"),
        (
            "runtime_ref",
            off::RUNTIME_REF,
            TPKG_RUNTIME_REF_LEN,
            "char[128]",
        ),
        ("launcher_abi", off::LAUNCHER_ABI, 4, "u32"),
        ("crc32", off::CRC32, 4, "u32"),
    ];
    let mut cursor = 0usize;
    for (name, offset, size, type_) in expected {
        let f = field(&h.fields, name);
        assert_eq!(f.offset.int(name), offset as u64, "offset of {name}");
        assert_eq!(f.size.int(name), size as u64, "size of {name}");
        assert_eq!(f.type_, type_, "type of {name}");
        assert!(f.meaning.len() > 10, "meaning of {name} is prose");
        assert_eq!(f.offset.int(name) as usize, cursor, "{name} is contiguous");
        cursor += size;
        match name {
            "magic" => {
                assert_eq!(f.constant.as_deref(), Some("TPKG_MAGIC"));
                assert_eq!(f.size_constant.as_deref(), Some("TPKG_MAGIC_LEN"));
                let hex = f.value_hex.as_deref().expect("magic value_hex");
                let bytes = hex_decode(hex);
                assert_eq!(bytes.as_slice(), TPKG_MAGIC);
            }
            "version" => {
                assert_eq!(f.constant.as_deref(), Some("TPKG_VERSION"));
                assert_eq!(
                    f.value.as_ref().expect("version value").int("version"),
                    TPKG_VERSION as u64
                );
            }
            "package_flags" => assert_eq!(f.endian.as_deref(), Some("little")),
            "slot_count" => {
                assert_eq!(f.min, Some(1));
                assert_eq!(f.max, Some(TPKG_MAX_SLOTS as u64));
                assert_eq!(f.max_constant.as_deref(), Some("TPKG_MAX_SLOTS"));
            }
            "slot_table_offset" => assert_eq!(f.endian.as_deref(), Some("little")),
            "runtime_ref" => {
                assert_eq!(f.size_constant.as_deref(), Some("TPKG_RUNTIME_REF_LEN"));
            }
            "launcher_abi" => assert_eq!(f.endian.as_deref(), Some("little")),
            "crc32" => assert_eq!(f.endian.as_deref(), Some("little")),
            _ => unreachable!(),
        }
        if !matches!(name, "magic") && !f.type_.starts_with("char") {
            assert_eq!(f.endian.as_deref(), Some("little"), "little-endian {name}");
        }
    }
    assert_eq!(cursor, TPKG_HEADER_SIZE);
}

#[test]
fn slot_record_offsets_sizes_types_match_codec_constants() {
    let g = card().grammar;
    let s = &g.slot_record;
    assert_eq!(s.size, TPKG_SLOT_SIZE as u64);
    assert_eq!(s.total_size, TPKG_SLOT_SIZE as u64);
    assert_eq!(s.size_constant, "TPKG_SLOT_SIZE");
    assert_eq!(s.total_size_constant, "TPKG_SLOT_SIZE");
    assert_eq!(s.endian, "little");
    assert_eq!(s.fields.len(), 5);

    let expected: [(&str, usize, usize, &str); 5] = [
        ("offset", rec::OFFSET, 8, "u64"),
        ("size", rec::SIZE, 8, "u64"),
        ("format_id", rec::FORMAT, 4, "u32"),
        ("flags", rec::FLAGS, 4, "u32"),
        ("mount_point", rec::MOUNT, TPKG_MOUNT_POINT_LEN, "char[256]"),
    ];
    let mut cursor = 0usize;
    for (name, offset, size, type_) in expected {
        let f = field(&s.fields, name);
        assert_eq!(f.offset.int(name), offset as u64, "offset of {name}");
        assert_eq!(f.size.int(name), size as u64, "size of {name}");
        assert_eq!(f.type_, type_, "type of {name}");
        if !type_.starts_with("char") {
            assert_eq!(f.endian.as_deref(), Some("little"), "little-endian {name}");
        }
        assert_eq!(f.offset.int(name) as usize, cursor, "{name} is contiguous");
        assert!(!f.meaning.is_empty());
        if name == "mount_point" {
            assert_eq!(f.size_constant.as_deref(), Some("TPKG_MOUNT_POINT_LEN"));
        }
        cursor += size;
    }
    assert_eq!(cursor, TPKG_SLOT_SIZE);
}

#[test]
fn v2_extension_offsets_and_signed_region_match_codec_constants() {
    let g = card().grammar;
    let v = &g.v2_signing_extension;
    assert_eq!(v.endian, "big");
    assert_eq!(v.fixed_size, TPKG_V2_EXT_FIXED as u64);
    assert_eq!(v.fixed_size_constant, "TPKG_V2_EXT_FIXED");
    assert!(v.present_when.contains("TPKG_FLAG_SIGNED_V2"));
    assert_eq!(
        v.fixed_size as usize,
        TPKG_DIGESTS_SIZE + TPKG_KEYID_LEN + TPKG_SIGLEN_SIZE
    );
    assert_eq!(v.fields.len(), 4);

    let digests = field(&v.fields, "slot_digests");
    assert_eq!(digests.offset.int("slot_digests"), 0);
    assert_eq!(digests.size.int("slot_digests"), TPKG_DIGESTS_SIZE as u64);
    assert_eq!(digests.size_constant.as_deref(), Some("TPKG_DIGESTS_SIZE"));
    assert_eq!(digests.element_size, Some(TPKG_SHA256_LEN as u64));
    assert_eq!(
        digests.element_size_constant.as_deref(),
        Some("TPKG_SHA256_LEN")
    );
    assert_eq!(digests.type_, "sha256[8]");

    let keyid = field(&v.fields, "signer_keyid");
    assert_eq!(keyid.offset.int("signer_keyid"), TPKG_DIGESTS_SIZE as u64);
    assert_eq!(keyid.size.int("signer_keyid"), TPKG_KEYID_LEN as u64);
    assert_eq!(keyid.size_constant.as_deref(), Some("TPKG_KEYID_LEN"));
    assert_eq!(keyid.value_nonzero, Some(true));

    let signature = field(&v.fields, "signature");
    assert_eq!(
        signature.offset.int("signature"),
        (TPKG_DIGESTS_SIZE + TPKG_KEYID_LEN) as u64
    );
    assert_eq!(signature.size.text(), "sig_len");
    assert_eq!(signature.type_, "bytes[sig_len]");

    let sig_len = field(&v.fields, "sig_len");
    assert_eq!(
        sig_len.offset.text(),
        format!("{}+sig_len", TPKG_DIGESTS_SIZE + TPKG_KEYID_LEN)
    );
    assert_eq!(sig_len.size.int("sig_len"), TPKG_SIGLEN_SIZE as u64);
    assert_eq!(sig_len.endian.as_deref(), Some("big"));
    assert_eq!(sig_len.min, Some(1));
    assert_eq!(sig_len.max, Some(TPKG_SIG_MAX as u64));
    assert_eq!(sig_len.max_constant.as_deref(), Some("TPKG_SIG_MAX"));
    assert_eq!(sig_len.size_constant.as_deref(), Some("TPKG_SIGLEN_SIZE"));

    let r = &v.canonical_signed_region;
    assert_eq!(
        r.contents,
        vec![
            "slot_table",
            "extension_blocks",
            "slot_digests",
            "signer_keyid",
            "trailer_header"
        ]
    );
    assert_eq!(r.excludes, vec!["signature", "sig_len"]);
    assert_eq!(r.reference, "tpkg::v2_signed_region");
    assert!(!r.span_order.is_empty());
    assert!(!r.meaning.is_empty());
}

#[test]
fn extension_block_layout_matches_codec_constants() {
    let g = card().grammar;
    let e = &g.extension_block;
    assert_eq!(e.header_size, TPKG_EXT_HEADER_SIZE as u64);
    assert_eq!(e.header_size_constant, "TPKG_EXT_HEADER_SIZE");
    assert_eq!(e.endian, "big");
    assert_eq!(e.fields.len(), 3);

    let t = field(&e.fields, "type");
    assert_eq!(t.offset.int("type"), 0);
    assert_eq!(t.size.int("type"), 4);
    assert_eq!(t.type_, "u32");
    assert_eq!(t.endian.as_deref(), Some("big"));

    let len = field(&e.fields, "length");
    assert_eq!(len.offset.int("length"), 4);
    assert_eq!(len.size.int("length"), 4);
    assert_eq!(len.type_, "u32");
    assert_eq!(len.endian.as_deref(), Some("big"));

    let payload = field(&e.fields, "payload");
    assert_eq!(payload.offset.int("payload"), TPKG_EXT_HEADER_SIZE as u64);
    assert_eq!(payload.size.text(), "length");
    assert_eq!(payload.type_, "bytes[length]");

    let t = &g.ext_block_types;
    assert_eq!(t.reserved_base_type, TPKG_EXT_TYPE_V2_SIGNING as u64);
    assert_eq!(t.critical_flag.bit, 31);
    assert_eq!(t.critical_flag.mask, TPKG_EXT_FLAG_CRITICAL as u64);
    assert_eq!(t.critical_flag.name, "CRITICAL");
    assert_eq!(t.critical_flag.constant, "TPKG_EXT_FLAG_CRITICAL");
    assert!(!t.critical_flag.meaning.is_empty());
    assert_eq!(t.base_type_mask, !TPKG_EXT_FLAG_CRITICAL as u64);
    assert_eq!(t.values.len(), 2);

    let v2 = t.values.iter().find(|x| x.block_type == 1).unwrap();
    assert_eq!(v2.name, "v2-signing-extension");
    assert_eq!(v2.constant, "TPKG_EXT_TYPE_V2_SIGNING");
    assert_eq!(v2.status, "reserved");
    let manifest = t.values.iter().find(|x| x.block_type == 2).unwrap();
    assert_eq!(manifest.name, "package-manifest");
    assert_eq!(manifest.constant, "TPKG_EXT_TYPE_PACKAGE_MANIFEST");
    assert_eq!(manifest.status, "active");
    assert!(manifest.meaning.contains("package-manifest.yaml"));
}

#[test]
fn package_flags_and_format_ids_match_codec_constants() {
    let g = card().grammar;
    let p = &g.package_flags;
    assert_eq!(p.width, 32);
    assert_eq!(p.unknown_set_bits, "reject");
    assert_eq!(p.bits.len(), 4);

    let expected_flags: [(&str, u32, u32, &str); 4] = [
        ("LEAN", 0, TPKG_FLAG_LEAN, "TPKG_FLAG_LEAN"),
        ("SIGNED_V2", 1, TPKG_FLAG_SIGNED_V2, "TPKG_FLAG_SIGNED_V2"),
        (
            "NO_INSTALL",
            2,
            TPKG_FLAG_NO_INSTALL,
            "TPKG_FLAG_NO_INSTALL",
        ),
        (
            "QUIET_NOTICES",
            3,
            TPKG_FLAG_QUIET_NOTICES,
            "TPKG_FLAG_QUIET_NOTICES",
        ),
    ];
    for (name, bit, value, constant) in expected_flags {
        let f = p.bits.iter().find(|f| f.name == name).unwrap();
        assert_eq!(f.bit, bit);
        assert_eq!(f.mask, value as u64);
        assert_eq!(f.mask, 1u64 << bit);
        assert_eq!(f.constant, constant);
        assert!(!f.meaning.is_empty());
    }

    let f = &g.format_ids;
    assert_eq!(f.max_id, TPKG_FORMAT_LIMNIFS as u64);
    assert_eq!(f.max_id_constant, "TPKG_FORMAT_LIMNIFS");
    assert_eq!(f.unallocated_from, TPKG_FORMAT_LIMNIFS as u64 + 1);
    assert_eq!(f.values.len(), 6);
    let expected_formats: [(&str, u64, u32, &str); 6] = [
        ("auto", 0, TPKG_FORMAT_AUTO, "TPKG_FORMAT_AUTO"),
        ("dwarfs", 1, TPKG_FORMAT_DWARFS, "TPKG_FORMAT_DWARFS"),
        ("squashfs", 2, TPKG_FORMAT_SQUASHFS, "TPKG_FORMAT_SQUASHFS"),
        ("zip", 3, TPKG_FORMAT_ZIP, "TPKG_FORMAT_ZIP"),
        ("runtime", 4, TPKG_FORMAT_RUNTIME, "TPKG_FORMAT_RUNTIME"),
        ("limnifs", 5, TPKG_FORMAT_LIMNIFS, "TPKG_FORMAT_LIMNIFS"),
    ];
    for (name, id, value, constant) in expected_formats {
        let v = f.values.iter().find(|v| v.name == name).unwrap();
        assert_eq!(v.id, id);
        assert_eq!(v.id as u32, value);
        assert_eq!(v.constant, constant);
        assert!(!v.meaning.is_empty());
        if name == "runtime" {
            assert_eq!(v.status.as_deref(), Some("legacy-role-wart"));
        }
        if name == "limnifs" {
            assert_eq!(v.status.as_deref(), Some("default"));
        }
    }
}

#[test]
fn validation_limits_match_codec_constants() {
    let v = card().grammar.validation;
    assert_eq!(val_u64(&v, &["version", "const"]), TPKG_VERSION as u64);
    assert_eq!(val_u64(&v, &["slot_count", "min"]), 1);
    assert_eq!(val_u64(&v, &["slot_count", "max"]), TPKG_MAX_SLOTS as u64);
    assert_eq!(
        val_str(&v, &["slot_count", "max_constant"]),
        "TPKG_MAX_SLOTS"
    );
    assert_eq!(
        val_u64(&v, &["format_id", "max"]),
        TPKG_FORMAT_LIMNIFS as u64
    );
    assert_eq!(
        val_str(&v, &["format_id", "max_constant"]),
        "TPKG_FORMAT_LIMNIFS"
    );
    assert_eq!(val_u64(&v, &["v2", "signature_length", "min"]), 1);
    assert_eq!(
        val_u64(&v, &["v2", "signature_length", "max"]),
        TPKG_SIG_MAX as u64
    );
    assert_eq!(
        val_u64(&v, &["extension_block", "reserved_base_type_forbidden"]),
        TPKG_EXT_TYPE_V2_SIGNING as u64
    );
}

fn hex_decode(hex: &str) -> Vec<u8> {
    assert!(hex.len().is_multiple_of(2));
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex pair"))
        .collect()
}

fn read_u32_le(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn read_u32_be(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn read_u64_le(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

fn digest(byte: u8) -> [u8; TPKG_SHA256_LEN] {
    [byte; TPKG_SHA256_LEN]
}

fn golden_manifest() -> Manifest {
    let mut m = Manifest {
        version: TPKG_VERSION,
        package_flags: TPKG_FLAG_LEAN | TPKG_FLAG_SIGNED_V2,
        launcher_abi: 3,
        ..Default::default()
    };
    m.set_runtime_ref(b"tebako-runtime-0.16.0-linux-arm64");
    m.slots
        .push(Slot::new(0, 4778, TPKG_FORMAT_DWARFS, "/__tebako__"));
    m.slots
        .push(Slot::new(4778, 1_048_576, TPKG_FORMAT_LIMNIFS, "/data"));
    m.ext_blocks.push(
        ExtBlock::new(
            TPKG_EXT_TYPE_PACKAGE_MANIFEST,
            b"schema_version: 1\n".to_vec(),
        )
        .unwrap(),
    );
    m.ext_blocks.push(ExtBlock::new(9, vec![0xAB; 3]).unwrap());
    let mut v2 = V2Extension::default();
    v2.slot_digests[0] = digest(0x11);
    v2.slot_digests[1] = digest(0x22);
    v2.signer_keyid = [0xDE, 0xAD, 0xBE, 0xEF, 0xCA, 0xFE, 0xF0, 0x0D];
    v2.signature = vec![0x5A; 130];
    m.v2 = Some(v2);
    m
}

#[test]
fn schema_offsets_decode_the_encoded_fixture() {
    let g = card().grammar;
    let hfields = &g.trailer_header.fields;
    let sfields = &g.slot_record.fields;
    let vfields = &g.v2_signing_extension.fields;
    let efields = &g.extension_block.fields;

    let payload = 8192u64;
    let m = golden_manifest();
    let trailer = encode_trailer(&m, payload).unwrap();

    let h = &trailer[trailer.len() - TPKG_HEADER_SIZE..];
    let hoff = |name: &str| field(hfields, name).offset.int(name) as usize;
    let hsize = |name: &str| field(hfields, name).size.int(name) as usize;

    assert_eq!(
        &h[hoff("magic")..hoff("magic") + hsize("magic")],
        TPKG_MAGIC
    );
    assert_eq!(read_u32_le(h, hoff("version")), TPKG_VERSION);
    assert_eq!(
        read_u32_le(h, hoff("package_flags")),
        TPKG_FLAG_LEAN | TPKG_FLAG_SIGNED_V2
    );
    assert_eq!(read_u32_le(h, hoff("slot_count")), 2);
    assert_eq!(read_u64_le(h, hoff("slot_table_offset")), payload);
    let rref = &h[hoff("runtime_ref")..hoff("runtime_ref") + hsize("runtime_ref")];
    let text_end = rref.iter().position(|&b| b == 0).unwrap();
    assert_eq!(&rref[..text_end], b"tebako-runtime-0.16.0-linux-arm64");
    assert!(rref[text_end..].iter().all(|&b| b == 0));
    assert_eq!(read_u32_le(h, hoff("launcher_abi")), 3);
    let crc_at = hoff("crc32");
    assert_eq!(read_u32_le(h, crc_at), crc32(&h[..crc_at]));

    // slot records at the table start; offsets are the slot record fields.
    let soff = |name: &str| field(sfields, name).offset.int(name) as usize;
    let ssize = |name: &str| field(sfields, name).size.int(name) as usize;
    let slot = &trailer[..TPKG_SLOT_SIZE];
    assert_eq!(read_u64_le(slot, soff("offset")), 0);
    assert_eq!(read_u64_le(slot, soff("size")), 4778);
    assert_eq!(read_u32_le(slot, soff("format_id")), TPKG_FORMAT_DWARFS);
    assert_eq!(read_u32_le(slot, soff("flags")), 0);
    let mount = &slot[soff("mount_point")..soff("mount_point") + ssize("mount_point")];
    assert_eq!(
        &mount[..mount.iter().position(|&b| b == 0).unwrap()],
        b"/__tebako__"
    );
    let slot1 = &trailer[TPKG_SLOT_SIZE..2 * TPKG_SLOT_SIZE];
    assert_eq!(read_u64_le(slot1, soff("offset")), 4778);
    assert_eq!(read_u32_le(slot1, soff("format_id")), TPKG_FORMAT_LIMNIFS);

    // extension blocks after the slot table, walked by the schema's header layout.
    let block_base = 2 * TPKG_SLOT_SIZE;
    let toff = |name: &str| field(efields, name).offset.int(name) as usize;
    assert_eq!(
        read_u32_be(&trailer, block_base + toff("type")),
        TPKG_EXT_TYPE_PACKAGE_MANIFEST
    );
    let len = read_u32_be(&trailer, block_base + toff("length")) as usize;
    assert_eq!(len, b"schema_version: 1\n".len());
    let first_len = g.extension_block.header_size as usize + len;
    let second = block_base + first_len;
    assert_eq!(read_u32_be(&trailer, second + toff("type")), 9);
    assert_eq!(read_u32_be(&trailer, second + toff("length")), 3);
    let second_len = g.extension_block.header_size as usize + 3usize;

    // v2 extension at the tail before the header, decoded at schema offsets.
    let vbase = block_base + first_len + second_len;
    let voff = |name: &str| field(vfields, name).offset.int(name) as usize;
    let vsize = |name: &str| field(vfields, name).size.int(name) as usize;
    assert_eq!(
        &trailer[vbase + voff("slot_digests")..vbase + voff("slot_digests") + TPKG_SHA256_LEN],
        &digest(0x11)
    );
    assert_eq!(
        &trailer[vbase + voff("slot_digests") + TPKG_SHA256_LEN
            ..vbase + voff("slot_digests") + 2 * TPKG_SHA256_LEN],
        &digest(0x22)
    );
    assert!(trailer[vbase + 64..vbase + TPKG_DIGESTS_SIZE]
        .iter()
        .all(|&b| b == 0));
    assert_eq!(
        &trailer
            [vbase + voff("signer_keyid")..vbase + voff("signer_keyid") + vsize("signer_keyid")],
        &[0xDE, 0xAD, 0xBE, 0xEF, 0xCA, 0xFE, 0xF0, 0x0D]
    );
    let sig_at = vbase + voff("signature");
    let sig_len = read_u32_be(&trailer, trailer.len() - TPKG_HEADER_SIZE - 4);
    assert_eq!(sig_len as usize, m.v2.as_ref().unwrap().signature.len());
    assert_eq!(
        &trailer[sig_at..sig_at + sig_len as usize],
        &m.v2.as_ref().unwrap().signature[..]
    );
    assert_eq!(
        vbase + g.v2_signing_extension.fixed_size as usize + sig_len as usize,
        trailer.len() - TPKG_HEADER_SIZE
    );

    // The canonical signed region matches the card's contents/excludes.
    let region = v2_signed_region(&trailer).unwrap();
    let ext_len = TPKG_V2_EXT_FIXED + sig_len as usize;
    let prefix_len = trailer.len() - TPKG_HEADER_SIZE - ext_len;
    let mut expected = Vec::new();
    expected.extend_from_slice(&trailer[..prefix_len + TPKG_DIGESTS_SIZE + TPKG_KEYID_LEN]);
    expected.extend_from_slice(&trailer[prefix_len + ext_len..]);
    assert_eq!(region, expected);
    assert_eq!(
        region.len(),
        2 * TPKG_SLOT_SIZE
            + first_len
            + second_len
            + TPKG_DIGESTS_SIZE
            + TPKG_KEYID_LEN
            + TPKG_HEADER_SIZE
    );
}

#[test]
fn valid_fixture_round_trips_both_readers() {
    let payload = 8192u64;
    let m = golden_manifest();
    let mut image = vec![0u8; payload as usize];
    image.extend_from_slice(&encode_trailer(&m, payload).unwrap());

    let parsed = parse_trailer(&image).unwrap();
    assert_eq!(parsed, m);
    let mut cur = Cursor::new(&image);
    let parsed_io = read_from(&mut cur).unwrap();
    assert_eq!(parsed_io, m);
    // parse -> encode is byte-identical
    let re = encode_trailer(&parsed, payload).unwrap();
    assert_eq!(re, image[payload as usize..]);
}

#[test]
fn invalid_fixtures_fail_closed_with_named_errors() {
    let payload = 8192usize;
    let m = golden_manifest();
    let trailer = encode_trailer(&m, payload as u64).unwrap();

    let mut image = vec![0u8; payload];
    image.extend_from_slice(&trailer);
    assert_eq!(parse_trailer(&image), Ok(m.clone()));

    // absent vs corrupt
    assert_eq!(parse_trailer(&[0x5A; 4096]), Err(TpkgError::NoTrailer));
    assert_eq!(
        parse_trailer(&[0u8; TPKG_HEADER_SIZE - 1]),
        Err(TpkgError::NoTrailer)
    );

    // corrupt magic with intact prefix
    let mut bad = image.clone();
    let hdr = bad.len() - TPKG_HEADER_SIZE;
    bad[hdr + 4] = b'X';
    assert_eq!(parse_trailer(&bad), Err(TpkgError::Magic));

    // corrupt crc
    let mut bad = image.clone();
    bad[hdr + off::LAUNCHER_ABI] ^= 0xFF;
    assert_eq!(parse_trailer(&bad), Err(TpkgError::Crc));

    // unsupported version (crc repaired so Version is reached)
    let mut bad = image.clone();
    bad[hdr + off::VERSION..hdr + off::VERSION + 4].copy_from_slice(&99u32.to_le_bytes());
    let c = crc32(&bad[hdr..hdr + off::CRC32]);
    bad[hdr + off::CRC32..hdr + off::CRC32 + 4].copy_from_slice(&c.to_le_bytes());
    assert_eq!(parse_trailer(&bad), Err(TpkgError::Version));

    // slot_count 0 and > max
    for count in [0u32, TPKG_MAX_SLOTS + 1] {
        let mut bad = image.clone();
        bad[hdr + off::SLOT_COUNT..hdr + off::SLOT_COUNT + 4].copy_from_slice(&count.to_le_bytes());
        let c = crc32(&bad[hdr..hdr + off::CRC32]);
        bad[hdr + off::CRC32..hdr + off::CRC32 + 4].copy_from_slice(&c.to_le_bytes());
        assert_eq!(parse_trailer(&bad), Err(TpkgError::Slots));
    }

    // slot table outside the file / before-header window
    let mut bad = image.clone();
    bad[hdr + off::TABLE..hdr + off::TABLE + 8]
        .copy_from_slice(&(u64::from(u32::MAX)).to_le_bytes());
    let c = crc32(&bad[hdr..hdr + off::CRC32]);
    bad[hdr + off::CRC32..hdr + off::CRC32 + 4].copy_from_slice(&c.to_le_bytes());
    assert_eq!(parse_trailer(&bad), Err(TpkgError::Bounds));

    // structural validation classes: unknown flag bit, format_id > max,
    // unterminated strings, overflowing slot bounds, reserved block type
    let mut unknown_flag = m.clone();
    unknown_flag.package_flags |= 0x10;
    assert_eq!(
        encode_trailer(&unknown_flag, payload as u64),
        Err(TpkgError::Invalid)
    );

    let mut bad_format = m.clone();
    bad_format.slots[0].format_id = TPKG_FORMAT_LIMNIFS + 1;
    assert_eq!(
        encode_trailer(&bad_format, payload as u64),
        Err(TpkgError::Invalid)
    );

    let mut no_nul_ref = m.clone();
    no_nul_ref.runtime_ref = [b'x'; TPKG_RUNTIME_REF_LEN];
    assert_eq!(
        encode_trailer(&no_nul_ref, payload as u64),
        Err(TpkgError::Invalid)
    );

    let mut no_nul_mount = m.clone();
    no_nul_mount.slots[0].mount_point = [b'x'; TPKG_MOUNT_POINT_LEN];
    assert_eq!(
        encode_trailer(&no_nul_mount, payload as u64),
        Err(TpkgError::Invalid)
    );

    let mut overflow = m.clone();
    overflow.slots[0].offset = u64::MAX;
    overflow.slots[0].size = 2;
    assert_eq!(
        encode_trailer(&overflow, payload as u64),
        Err(TpkgError::Invalid)
    );

    let mut reserved = m.clone();
    reserved.ext_blocks = vec![ExtBlock {
        block_type: TPKG_EXT_TYPE_V2_SIGNING,
        payload: vec![0, 1, 2, 3],
    }];
    assert_eq!(
        encode_trailer(&reserved, payload as u64),
        Err(TpkgError::Invalid)
    );

    // v2 invariants
    let mut no_flag = m.clone();
    no_flag.package_flags &= !TPKG_FLAG_SIGNED_V2;
    assert_eq!(
        encode_trailer(&no_flag, payload as u64),
        Err(TpkgError::Invalid)
    );

    let mut no_ext = m.clone();
    no_ext.v2 = None;
    assert_eq!(
        encode_trailer(&no_ext, payload as u64),
        Err(TpkgError::Invalid)
    );

    let mut nonzero_tail = m.clone();
    nonzero_tail.v2.as_mut().unwrap().slot_digests[7] = digest(0xFF);
    assert_eq!(
        encode_trailer(&nonzero_tail, payload as u64),
        Err(TpkgError::Invalid)
    );

    let mut empty_sig = m.clone();
    empty_sig.v2.as_mut().unwrap().signature.clear();
    assert_eq!(
        encode_trailer(&empty_sig, payload as u64),
        Err(TpkgError::Invalid)
    );

    let mut huge_sig = m.clone();
    huge_sig.v2.as_mut().unwrap().signature = vec![0x5A; TPKG_SIG_MAX as usize + 1];
    let huge_image = {
        let mut img = vec![0u8; payload];
        let trailer = encode_trailer(&m, payload as u64).unwrap();
        img.extend_from_slice(&trailer);
        img
    };
    // encode_trailer rejects the oversize signature before writing
    assert_eq!(
        encode_trailer(&huge_sig, payload as u64),
        Err(TpkgError::Invalid)
    );
    // and the parser rejects a forged big sig_len field
    let mut forged = huge_image.clone();
    let siglen_at = forged.len() - TPKG_HEADER_SIZE - TPKG_SIGLEN_SIZE;
    forged[siglen_at..siglen_at + 4].copy_from_slice(&(TPKG_SIG_MAX + 1).to_be_bytes());
    assert_eq!(parse_trailer(&forged), Err(TpkgError::Invalid));

    let mut zero_keyid = m.clone();
    zero_keyid.v2.as_mut().unwrap().signer_keyid = [0; TPKG_KEYID_LEN];
    assert_eq!(
        encode_trailer(&zero_keyid, payload as u64),
        Err(TpkgError::Invalid)
    );

    // truncated signature (sig_len no longer matches the extension length)
    let mut trunc = image.clone();
    let sig_at = payload + 2 * TPKG_SLOT_SIZE + 8 + b"schema_version: 1\n".len() + 8 + 3 + 264 + 20;
    trunc.drain(sig_at..sig_at + 10);
    assert_eq!(parse_trailer(&trunc), Err(TpkgError::Invalid));
}

#[test]
fn extension_block_walker_rejects_garbage_and_strict_validation_names_unknowns() {
    for n in 1..TPKG_EXT_HEADER_SIZE {
        assert_eq!(parse_ext_blocks(&vec![0u8; n]), Err(TpkgError::Invalid));
    }
    let mut overrun = Vec::new();
    overrun.extend_from_slice(&2u32.to_be_bytes());
    overrun.extend_from_slice(&100u32.to_be_bytes());
    overrun.extend_from_slice(&[0u8; 10]);
    assert_eq!(parse_ext_blocks(&overrun), Err(TpkgError::Invalid));

    let mut m = Manifest::default();
    m.slots.push(Slot::new(0, 100, TPKG_FORMAT_ZIP, "/m"));
    m.ext_blocks = vec![
        ExtBlock::new(TPKG_EXT_TYPE_PACKAGE_MANIFEST, b"x".to_vec()).unwrap(),
        ExtBlock::new(9, vec![1]).unwrap(),
    ];
    assert!(matches!(m.validate_strict(), Err(ExtError::UnknownType(9))));

    let mut critical = Manifest::default();
    critical
        .slots
        .push(Slot::new(0, 100, TPKG_FORMAT_ZIP, "/m"));
    critical.ext_blocks = vec![ExtBlock::new_critical(9, vec![1]).unwrap()];
    assert!(matches!(
        critical.validate_strict(),
        Err(ExtError::CriticalType(9))
    ));
    assert_eq!(
        ExtBlock::new(TPKG_EXT_TYPE_V2_SIGNING, vec![])
            .unwrap_err()
            .to_string(),
        ExtError::ReservedType.to_string()
    );
}
