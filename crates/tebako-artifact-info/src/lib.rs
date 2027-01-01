//! The marked `artifact-info` card grammar (spec 18 §2.2, spec 19 §7) —
//! the single owner of the block's markers, layout and read path.
//!
//! Every tebako bootstrap form embeds this card so a reader (`tebako
//! inspect`, a press) can learn the artifact's contract set — era,
//! artifact, version, launcher ABI, spoken contract — WITHOUT executing
//! it. The native `tebako-bootstrap` and the portable wasi bootstrap
//! module (`tebako-wasm-bootstrap`) both build their block through
//! [`block`]; readers scan bytes through [`extract`], so the producers
//! and the reader can never drift.
//!
//! This crate owns the GRAMMAR only: the values are the embedding
//! crate's own constants (its contract mirrors), passed to [`block`].

/// The begin marker (own line, LF-delimited on every platform).
pub const BLOCK_BEGIN: &str = "\n--- tebako-artifact-info-v1 ---\n";
/// The end marker.
pub const BLOCK_END: &str = "\n--- /tebako-artifact-info-v1 ---\n";

/// The block's fixed-capacity buffer. Bytes beyond the built length are
/// zero padding and carry no content.
pub const MAX_BLOCK: usize = 512;

const fn push_bytes(
    mut out: [u8; MAX_BLOCK],
    mut pos: usize,
    bytes: &[u8],
) -> ([u8; MAX_BLOCK], usize) {
    let mut i = 0;
    while i < bytes.len() {
        out[pos] = bytes[i];
        pos += 1;
        i += 1;
    }
    (out, pos)
}

const fn push_u32(out: [u8; MAX_BLOCK], pos: usize, n: u32) -> ([u8; MAX_BLOCK], usize) {
    let mut digits = [0u8; 10];
    let mut n = n;
    let mut i = 10;
    loop {
        i -= 1;
        digits[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    let mut out = out;
    let mut pos = pos;
    while i < 10 {
        out[pos] = digits[i];
        pos += 1;
        i += 1;
    }
    (out, pos)
}

/// The block bytes for one artifact: the markers plus the YAML body
/// (`era`, `artifact`, `version`, `launcher_abi`, `contract_version`).
/// The returned length is the content length; the caller embeds the
/// buffer as a `#[used]` static so it survives LTO and `strip`.
pub const fn block(
    era: u32,
    artifact: &str,
    version: &str,
    launcher_abi: u32,
    contract_version: u32,
) -> ([u8; MAX_BLOCK], usize) {
    let out = [0u8; MAX_BLOCK];
    let (out, pos) = push_bytes(out, 0, BLOCK_BEGIN.as_bytes());
    let (out, pos) = push_bytes(out, pos, b"schema: artifact-info\nschema_version: 1\n");
    let (out, pos) = push_bytes(out, pos, b"era: ");
    let (out, pos) = push_u32(out, pos, era);
    let (out, pos) = push_bytes(out, pos, b"\nartifact: ");
    let (out, pos) = push_bytes(out, pos, artifact.as_bytes());
    let (out, pos) = push_bytes(out, pos, b"\nversion: \"");
    let (out, pos) = push_bytes(out, pos, version.as_bytes());
    let (out, pos) = push_bytes(out, pos, b"\"\nlauncher_abi: ");
    let (out, pos) = push_u32(out, pos, launcher_abi);
    let (out, pos) = push_bytes(out, pos, b"\ncontract_version: ");
    let (out, pos) = push_u32(out, pos, contract_version);
    let (out, pos) = push_bytes(out, pos, b"\n");
    let (out, pos) = push_bytes(out, pos, BLOCK_END.as_bytes());
    (out, pos)
}

/// The artifact-info YAML body (the bytes between the markers) of a
/// block built by [`block`] — `bytes` being the embedded buffer and
/// `len` its content length.
pub fn body(bytes: &[u8], len: usize) -> &str {
    let begin = BLOCK_BEGIN.len();
    if len < BLOCK_BEGIN.len() + BLOCK_END.len() || len > bytes.len() {
        return "";
    }
    let end = len - BLOCK_END.len();
    std::str::from_utf8(&bytes[begin..end]).unwrap_or("")
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Scan an artifact's bytes for the embedded block (the `tebako inspect`
/// / press read path): the YAML between the first begin/end marker pair.
/// `None` when no block is present — the era-1 signal (S38: a bootstrap
/// that declares nothing is refused, never assumed).
pub fn extract(bytes: &[u8]) -> Option<&str> {
    let begin = find_subslice(bytes, BLOCK_BEGIN.as_bytes())?;
    let rest = &bytes[begin + BLOCK_BEGIN.len()..];
    let end = find_subslice(rest, BLOCK_END.as_bytes())?;
    std::str::from_utf8(&rest[..end]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field<'a>(yaml: &'a str, key: &str) -> Option<&'a str> {
        let prefix = format!("{key}: ");
        yaml.lines()
            .find_map(|l| l.strip_prefix(&prefix))
            .map(|v| v.trim_matches('"'))
    }

    #[test]
    fn the_block_carries_the_grammar_fields_it_is_built_from() {
        let (buf, len) = block(2, "tebako-bootstrap", "2.8.114", 1, 2);
        let yaml = body(&buf, len);
        assert_eq!(field(yaml, "schema"), Some("artifact-info"));
        assert_eq!(field(yaml, "schema_version"), Some("1"));
        assert_eq!(field(yaml, "era"), Some("2"));
        assert_eq!(field(yaml, "artifact"), Some("tebako-bootstrap"));
        assert_eq!(field(yaml, "version"), Some("2.8.114"));
        assert_eq!(field(yaml, "launcher_abi"), Some("1"));
        assert_eq!(field(yaml, "contract_version"), Some("2"));
    }

    #[test]
    fn extract_round_trips_a_built_block_amid_arbitrary_bytes() {
        let (buf, len) = block(2, "tebako-bootstrap", "2.8.114", 1, 2);
        let yaml = body(&buf, len);
        let mut blob = b"\0asm\x01\x00\x00\x00 wasm prefixes".to_vec();
        blob.extend_from_slice(&buf[..len]);
        blob.extend_from_slice(b"trailing package trailer bytes");
        assert_eq!(extract(&blob), Some(yaml));
        // no block → the era-1 signal
        assert_eq!(extract(b"plain old era-1 binary"), None);
        // a block with only one marker is not a block
        assert_eq!(extract(BLOCK_BEGIN.as_bytes()), None);
        assert_eq!(extract(BLOCK_END.as_bytes()), None);
    }

    #[test]
    fn an_undersized_or_oob_length_yields_no_body() {
        let (buf, len) = block(2, "tebako-bootstrap", "2.8.114", 1, 2);
        assert_eq!(body(&buf, 0), "");
        assert_eq!(body(&buf, BLOCK_BEGIN.len() + BLOCK_END.len() - 1), "");
        assert_eq!(body(&buf, MAX_BLOCK + 1), "");
        assert_eq!(body(&buf, len).is_empty(), false);
    }
}
