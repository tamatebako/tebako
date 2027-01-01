//! A font loader over a `.tfs` data slice: list every font in the image
//! and print its family name — reading only the bytes it needs.
//!
//! ```text
//! cargo run -p tfs --example font_list -- <fonts-slice.tfs> [in-image-dir]
//! ```
//!
//! The image is a payload slice (a `kind: data` image, spec 03 — no
//! runtime, just a tree). The example walks it with
//! `tfs::embed::Image::read_dir`, selects the font entries by extension,
//! and for TrueType/OpenType files reads the SFNT table directory plus
//! the `name` table through `Image::read` (positioned reads). Over a lazy
//! source only the header region and the name table of each font cross
//! the wire — the font payloads themselves are never read.

use tfs::embed::{EntryKind, Image};

/// A font file found in the slice.
struct Font {
    path: String,
    size: u64,
}

fn collect_fonts(
    image: &Image,
    dir: &str,
    out: &mut Vec<Font>,
) -> Result<(), tfs::embed::EmbedError> {
    for entry in image.read_dir(dir)? {
        let path = if dir.is_empty() {
            entry.name.clone()
        } else {
            format!("{dir}/{}", entry.name)
        };
        if entry.is_dir {
            collect_fonts(image, &path, out)?;
            continue;
        }
        let lower = entry.name.to_ascii_lowercase();
        if [".ttf", ".otf", ".ttc"]
            .iter()
            .any(|ext| lower.ends_with(ext))
        {
            if let Ok(meta) = image.stat(&path) {
                if meta.kind == EntryKind::File {
                    out.push(Font {
                        path,
                        size: meta.size,
                    });
                }
            }
        }
    }
    Ok(())
}

fn be_u16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn be_u32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// "TrueType", "OpenType (CFF)", "collection" — from the SFNT magic.
fn sfnt_kind(image: &Image, path: &str) -> &'static str {
    let mut magic = [0u8; 4];
    match image.read(path, &mut magic, 0) {
        Ok(4) => match &magic {
            b"ttcf" => "collection",
            b"OTTO" => "OpenType (CFF)",
            [0x00, 0x01, 0x00, 0x00] | b"true" => "TrueType",
            b"wOFF" | b"wOF2" => "WOFF",
            _ => "unknown",
        },
        _ => "unknown",
    }
}

/// Decode the family name (nameID 1) from an SFNT `name` table.
///
/// Reads the 12-byte offset table, the `numTables` 16-byte table
/// records to locate `name`, then the name table's records and the
/// selected string. A Windows (platform 3, UTF-16BE) record is preferred;
/// a Macintosh (platform 1, ASCII) record is the fallback.
fn family_name(image: &Image, path: &str) -> Option<String> {
    let mut header = [0u8; 12];
    if image.read(path, &mut header, 0).ok()? != 12 {
        return None;
    }
    let num_tables = be_u16(&header, 4)? as usize;
    let mut directory = vec![0u8; num_tables * 16];
    if image.read(path, &mut directory, 12).ok()? != directory.len() {
        return None;
    }
    let mut name_offset = None;
    for i in 0..num_tables {
        let record = &directory[i * 16..(i + 1) * 16];
        if &record[..4] == b"name" {
            name_offset = Some(be_u32(record, 8)? as u64);
            break;
        }
    }
    let offset = name_offset?;
    let mut table_header = [0u8; 6];
    if image.read(path, &mut table_header, offset).ok()? != 6 {
        return None;
    }
    let count = be_u16(&table_header, 2)? as usize;
    let string_offset = u64::from(be_u16(&table_header, 4)?);
    let mut records = vec![0u8; count * 12];
    if image.read(path, &mut records, offset + 6).ok()? != records.len() {
        return None;
    }
    let mut fallback: Option<(u64, usize, bool)> = None;
    for i in 0..count {
        let record = &records[i * 12..(i + 1) * 12];
        let platform = be_u16(record, 0)?;
        let name_id = be_u16(record, 6)?;
        if name_id != 1 {
            continue;
        }
        let length = be_u16(record, 8)? as usize;
        let start = offset + string_offset + u64::from(be_u16(record, 10)?);
        match platform {
            3 => return read_name(image, path, start, length, true),
            1 if fallback.is_none() => fallback = Some((start, length, false)),
            _ => {}
        }
    }
    let (start, length, utf16) = fallback?;
    read_name(image, path, start, length, utf16)
}

fn read_name(image: &Image, path: &str, offset: u64, len: usize, utf16: bool) -> Option<String> {
    if len == 0 || len > 4096 {
        return None;
    }
    let mut raw = vec![0u8; len];
    if image.read(path, &mut raw, offset).ok()? != len {
        return None;
    }
    let text = if utf16 {
        let units: Vec<u16> = raw
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        raw.iter().map(|&b| b as char).collect()
    };
    let trimmed = text.trim_matches('\0').trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let image_path = args
        .next()
        .ok_or("usage: font_list <fonts-slice.tfs> [in-image-dir]")?;
    let start = args.next().unwrap_or_default();

    let image = Image::open(&image_path)?;
    let mut fonts = Vec::new();
    collect_fonts(&image, &start, &mut fonts)?;
    fonts.sort_by(|a, b| a.path.cmp(&b.path));

    println!(
        "{} font(s) in {} ({} image)",
        fonts.len(),
        image_path,
        image.format()
    );
    for font in &fonts {
        let family =
            family_name(&image, &font.path).unwrap_or_else(|| "(no name table)".to_string());
        println!(
            "  {}  [{}]  {} bytes  family: {family}",
            font.path,
            sfnt_kind(&image, &font.path),
            font.size
        );
    }
    Ok(())
}
