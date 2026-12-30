//! ASCII armor decoding (RFC 9580 §6): the header/body/CRC framing and
//! radix-64.

use super::PgpError;

/// The CRC-24 (RFC 9580 §6.1): init 0xB704CE, polynomial 0x1864CFB.
pub fn crc24(data: &[u8]) -> u32 {
    let mut crc: u32 = 0x00B7_04CE;
    for &byte in data {
        crc ^= (byte as u32) << 16;
        for _ in 0..8 {
            crc <<= 1;
            if crc & 0x0100_0000 != 0 {
                crc ^= 0x0186_4CFB;
            }
        }
    }
    crc & 0x00FF_FFFF
}

/// Decode an OpenPGP input that may be armored (one or more
/// `-----BEGIN PGP ...-----` blocks) or already binary packets. The
/// decoded bodies of all armor blocks are concatenated.
pub fn dearmor(input: &[u8]) -> Result<Vec<u8>, PgpError> {
    let start = input
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .ok_or_else(|| PgpError::Armor("empty OpenPGP input".into()))?;
    let rest = &input[start..];
    if !rest.starts_with(b"-----BEGIN PGP ") {
        if rest[0] & 0x80 == 0 {
            return Err(PgpError::Armor(
                "not an armored block and not a binary OpenPGP packet stream".into(),
            ));
        }
        return Ok(rest.to_vec());
    }
    let text = std::str::from_utf8(rest)
        .map_err(|e| PgpError::Armor(format!("armored block is not UTF-8: {e}")))?;
    let mut out = Vec::new();
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
    let mut i = 0usize;
    let mut blocks = 0usize;
    while i < lines.len() {
        let line = lines[i].trim();
        if line.is_empty() {
            i += 1;
            continue;
        }
        if !line.starts_with("-----BEGIN PGP ") || !line.ends_with("-----") {
            return Err(PgpError::Armor(format!(
                "unexpected line outside an armor block: {line:?}"
            )));
        }
        let kind = &line["-----BEGIN PGP ".len()..line.len() - 5];
        if !kind.starts_with("PUBLIC KEY BLOCK")
            && !kind.starts_with("SIGNATURE")
            && !kind.starts_with("PRIVATE KEY BLOCK")
            && !kind.starts_with("MESSAGE")
        {
            return Err(PgpError::Armor(format!("unsupported armor type {kind:?}")));
        }
        i += 1;
        // Armor headers until the blank separator line.
        while i < lines.len() && !lines[i].trim().is_empty() {
            i += 1;
        }
        if i >= lines.len() {
            return Err(PgpError::Armor("armor block has no body".into()));
        }
        i += 1; // the blank line
        let mut b64 = String::new();
        let mut checksum: Option<u32> = None;
        let mut ended = false;
        while i < lines.len() {
            let l = lines[i].trim();
            i += 1;
            if l.starts_with("-----END PGP ") {
                ended = true;
                break;
            }
            if l.is_empty() {
                continue;
            }
            if let Some(crc) = l.strip_prefix('=') {
                let bytes = decode_base64(crc)?;
                if bytes.len() != 3 {
                    return Err(PgpError::Armor("malformed CRC-24 line".into()));
                }
                checksum =
                    Some(((bytes[0] as u32) << 16) | ((bytes[1] as u32) << 8) | bytes[2] as u32);
                continue;
            }
            b64.push_str(l);
        }
        if !ended {
            return Err(PgpError::Armor("armor block has no END line".into()));
        }
        let decoded = decode_base64(&b64)?;
        if let Some(expected) = checksum {
            let actual = crc24(&decoded);
            if actual != expected {
                return Err(PgpError::Armor(format!(
                    "CRC-24 mismatch: header says {expected:06X}, body computes {actual:06X}"
                )));
            }
        }
        out.extend_from_slice(&decoded);
        blocks += 1;
    }
    if blocks == 0 {
        return Err(PgpError::Armor("no armor block found".into()));
    }
    Ok(out)
}

/// Radix-64 decoding (RFC 4648 alphabet, whitespace already stripped).
fn decode_base64(text: &str) -> Result<Vec<u8>, PgpError> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut quad = [0u8; 4];
    let mut n = 0usize;
    let mut padded = 0usize;
    for ch in text.bytes() {
        if ch.is_ascii_whitespace() {
            continue;
        }
        if ch == b'=' {
            quad[n] = 0;
            n += 1;
            padded += 1;
        } else {
            if padded > 0 {
                return Err(PgpError::Armor("base64 data after padding".into()));
            }
            quad[n] = b64_value(ch).ok_or_else(|| {
                PgpError::Armor(format!("invalid base64 character {:?}", ch as char))
            })?;
            n += 1;
        }
        if n == 4 {
            let v = ((quad[0] as u32) << 18)
                | ((quad[1] as u32) << 12)
                | ((quad[2] as u32) << 6)
                | (quad[3] as u32);
            out.push((v >> 16) as u8);
            if padded < 2 {
                out.push((v >> 8) as u8);
            }
            if padded < 1 {
                out.push(v as u8);
            }
            n = 0;
        }
    }
    if n != 0 {
        return Err(PgpError::Armor("truncated base64 quantum".into()));
    }
    Ok(out)
}

fn b64_value(ch: u8) -> Option<u8> {
    match ch {
        b'A'..=b'Z' => Some(ch - b'A'),
        b'a'..=b'z' => Some(ch - b'a' + 26),
        b'0'..=b'9' => Some(ch - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}
