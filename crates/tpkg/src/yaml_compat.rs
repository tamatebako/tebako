//! YAML 1.1 scalar compatibility for serialized output.
//!
//! The manifest and registry grammars are YAML 1.2 core schema (timestamps
//! stay strings), and serde_norway serializes with that schema. YAML 1.1
//! consumers — notably Ruby's Psych `YAML.load_file` in the feedstock and
//! runtime factories — resolve unquoted timestamps and `yes`/`no`-style
//! words as non-string types, and Psych's safe loader refuses `Time`
//! outright. Our emitted text is a public wire format, so a string scalar
//! that YAML 1.1 would resolve to a non-string is quoted explicitly.

/// Quote plain scalar values in a serialized block YAML document that a
/// YAML 1.1 parser would resolve as something other than a string.
pub fn quote_yaml11_scalars(yaml: &str) -> String {
    let mut out = String::with_capacity(yaml.len() + 32);
    let mut block_indent: Option<usize> = None;
    for line in yaml.split_inclusive('\n') {
        let (body, newline) = match line.strip_suffix('\n') {
            Some(b) => (b, "\n"),
            None => (line, ""),
        };
        let indent = body.bytes().take_while(|b| *b == b' ').count();
        if let Some(parent) = block_indent {
            if body.trim().is_empty() || indent > parent {
                out.push_str(line);
                continue;
            }
            block_indent = None;
        }
        let mut rest = &body[indent..];
        let mut prefix_len = indent;
        loop {
            if let Some(after) = rest.strip_prefix("- ") {
                prefix_len += 2;
                rest = after;
                continue;
            }
            break;
        }
        let trimmed = rest.trim_end();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            out.push_str(line);
            continue;
        }
        let bytes = rest.as_bytes();
        let mut quote: Option<u8> = None;
        let mut colon = None;
        for (i, &b) in bytes.iter().enumerate() {
            if let Some(q) = quote {
                if b == q {
                    quote = None;
                }
                continue;
            }
            if b == b'\'' || b == b'"' {
                quote = Some(b);
                continue;
            }
            if b == b':' && (i + 1 == bytes.len() || bytes[i + 1] == b' ' || bytes[i + 1] == b'\t')
            {
                colon = Some(i);
                break;
            }
        }
        let value_part = if let Some(c) = colon {
            let after = &rest[c + 1..];
            let v = after.trim_start();
            let v_start = rest.len() - v.len();
            if v.is_empty() {
                out.push_str(line);
                continue;
            }
            if v.starts_with('|') || v.starts_with('>') {
                block_indent = Some(indent);
                out.push_str(line);
                continue;
            }
            Some((prefix_len + v_start, v.trim_end()))
        } else {
            Some((prefix_len, trimmed))
        };
        if let Some((pos, value)) = value_part {
            if is_plain_ambiguous(value) {
                out.push_str(&body[..pos]);
                out.push('"');
                out.push_str(&value.replace('\\', "\\\\").replace('"', "\\\""));
                out.push('"');
                out.push_str(&body[pos + value.len()..]);
                out.push_str(newline);
                continue;
            }
        }
        out.push_str(line);
    }
    out
}

fn is_plain_ambiguous(value: &str) -> bool {
    if value.is_empty()
        || value.starts_with('\'')
        || value.starts_with('"')
        || value.starts_with('[')
        || value.starts_with('{')
        || value.starts_with('|')
        || value.starts_with('>')
        || value.starts_with('&')
        || value.starts_with('*')
        || value.starts_with('!')
        || value.starts_with('%')
        || value.starts_with('@')
        || value.starts_with('`')
        || value.starts_with('#')
    {
        return false;
    }
    if matches!(
        value,
        "yes"
            | "Yes"
            | "YES"
            | "no"
            | "No"
            | "NO"
            | "on"
            | "On"
            | "ON"
            | "off"
            | "Off"
            | "OFF"
            | "y"
            | "Y"
            | "n"
            | "N"
            | "~"
            | "null"
            | "Null"
            | "NULL"
    ) {
        return true;
    }
    looks_like_yaml11_timestamp(value)
}

/// YAML 1.1 timestamp spellings: `YYYY-MM-DD` with an optional time and
/// timezone offset.
fn looks_like_yaml11_timestamp(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() < 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    if !bytes[..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    if bytes.len() == 10 {
        return true;
    }
    if !matches!(bytes[10], b'T' | b't' | b' ') {
        return false;
    }
    let time = &bytes[11..];
    if time.len() < 8
        || !time[..2].iter().all(u8::is_ascii_digit)
        || time[2] != b':'
        || !time[3..5].iter().all(u8::is_ascii_digit)
        || time[5] != b':'
        || !time[6..8].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    let mut rest = &time[8..];
    if rest.first() == Some(&b'.') {
        rest = &rest[1..];
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 {
            return false;
        }
        rest = &rest[digits..];
    }
    if rest.is_empty() {
        return true;
    }
    if rest == b"Z" || rest == b"z" {
        return true;
    }
    if matches!(rest.first(), Some(b'+') | Some(b'-')) {
        let tz = &rest[1..];
        return (tz.len() == 2 && tz.iter().all(u8::is_ascii_digit))
            || (tz.len() == 5
                && tz[..2].iter().all(u8::is_ascii_digit)
                && tz[2] == b':'
                && tz[3..].iter().all(u8::is_ascii_digit));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_timestamps_and_yaml11_booleans() {
        let input = "identity:\n  created: 2026-12-22T18:33:21Z\n  day: 2026-12-22\n  note: yes\n  flag: true\n  count: 5\n  quoted: \"2026-12-22T18:33:21Z\"\n";
        let out = quote_yaml11_scalars(input);
        assert!(out.contains("created: \"2026-12-22T18:33:21Z\""), "{out}");
        assert!(out.contains("day: \"2026-12-22\""), "{out}");
        assert!(out.contains("note: \"yes\""), "{out}");
        assert!(out.contains("flag: true"), "{out}");
        assert!(out.contains("count: 5"), "{out}");
        assert!(out.contains("quoted: \"2026-12-22T18:33:21Z\""), "{out}");
    }

    #[test]
    fn handles_list_items_and_block_scalars() {
        let input = "items:\n  - created: 2026-12-22T18:33:21Z\n  - yes\nscript: |-\n  created: 2026-12-22T18:33:21Z\nnext: off\n";
        let out = quote_yaml11_scalars(input);
        assert!(out.contains("- created: \"2026-12-22T18:33:21Z\""), "{out}");
        assert!(out.contains("- \"yes\""), "{out}");
        assert!(
            out.contains("  created: 2026-12-22T18:33:21Z\nnext: \"off\""),
            "{out}"
        );
    }
}
