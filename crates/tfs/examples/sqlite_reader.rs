//! Reading a SQLite database that lives inside a `.tfs` image.
//!
//! ```text
//! cargo run -p tfs --example sqlite_reader -- <image.tfs> <in-image.db>
//! ```
//!
//! SQLite has no `sqlite3_open_in_image`; its VFS layer (`sqlite3_vfs` +
//! `sqlite3_io_methods`) asks for a handful of positioned operations on
//! the database file: `xFileSize`, `xRead` at a byte offset, `xWrite`
//! (refused here — the image is read-only), `xLock`/`xUnlock` (no-ops
//! for a read-only image). Every one of those maps onto
//! `tfs::embed::Image`:
//!
//! | SQLite VFS call        | `Image` call                                  |
//! |------------------------|-----------------------------------------------|
//! | `xOpen`/`xFileSize`    | `Image::stat` → `ImageStat::size`             |
//! | `xRead(buf, n, off)`   | `Image::read(path, &mut buf[..n], off)`       |
//! | `xWrite`               | `Err(EACCES)` — read-only by contract         |
//! | `xTruncate`/`xDelete`  | `Err(EACCES)`                                 |
//! | `xAccess`              | `Image::stat` (ENOENT is absence)             |
//!
//! Registering that VFS (`sqlite3_vfs_register`) and opening the file
//! with `sqlite3_open_v2(..., "name", SQLITE_OPEN_READONLY)` is the
//! whole recipe; no SQLite dependency is linked into this crate, so this
//! example ships the file-cursor half — `ImageFile` below is exactly the
//! object the `xRead`/`xFileSize` callbacks would delegate to — and
//! decodes the database header it reads through that cursor.
//!
//! The cursor's reads go through `Image::read` (a `pread` on the image's
//! format backend), so over a lazy LimniFS image only the touched pages
//! are fetched — a SQLite page read is the natural lazy-read unit.

use std::fmt;

use tfs::embed::{EntryKind, Image};

/// The read-only file cursor a SQLite VFS would hold per open database.
struct ImageFile<'a> {
    image: &'a Image,
    path: String,
    size: u64,
}

impl<'a> ImageFile<'a> {
    /// The VFS `xOpen` equivalent: resolve the file and record its size.
    fn open(image: &'a Image, path: &str) -> Result<ImageFile<'a>, Box<dyn std::error::Error>> {
        let meta = image.stat(path)?;
        if meta.kind != EntryKind::File {
            return Err(format!("{path} is not a regular file").into());
        }
        Ok(ImageFile {
            image,
            path: path.to_string(),
            size: meta.size,
        })
    }

    /// `xFileSize`: the database size in bytes.
    fn file_size(&self) -> u64 {
        self.size
    }

    /// `xRead`: fill `buf` with up to `buf.len()` bytes at `offset`.
    /// A short read is end-of-file (SQLite zero-fills the remainder).
    fn x_read(&self, offset: u64, buf: &mut [u8]) -> Result<usize, tfs::embed::EmbedError> {
        self.image.read(&self.path, buf, offset)
    }

    /// `xWrite`: refused — the image is read-only by contract
    /// (`SQLITE_READONLY` in a real VFS).
    fn x_write(&self) -> Result<(), &'static str> {
        Err("the image is read-only")
    }
}

/// The SQLite database header, decoded (https://sqlite.org/fileformat.html).
struct DbHeader {
    page_size: u32,
    write_version: u8,
    read_version: u8,
    page_count: u32,
    text_encoding: &'static str,
}

impl fmt::Display for DbHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "page_size={} pages={} encoding={} write_version={} read_version={}",
            self.page_size,
            self.page_count,
            self.text_encoding,
            self.write_version,
            self.read_version
        )
    }
}

fn be_u16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn be_u32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn parse_header(page1: &[u8]) -> Option<DbHeader> {
    if page1.len() < 100 || &page1[..16] != b"SQLite format 3\0" {
        return None;
    }
    let raw_page_size = be_u16(page1, 16)?;
    let page_size = if raw_page_size == 1 {
        65536
    } else {
        u32::from(raw_page_size)
    };
    let text_encoding = match be_u32(page1, 56)? {
        1 => "utf-8",
        2 => "utf-16le",
        3 => "utf-16be",
        _ => "unknown",
    };
    Some(DbHeader {
        page_size,
        write_version: page1[18],
        read_version: page1[19],
        page_count: be_u32(page1, 28)?,
        text_encoding,
    })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let image_path = args
        .next()
        .ok_or("usage: sqlite_reader <image.tfs> <in-image.db>")?;
    let db_path = args
        .next()
        .ok_or("usage: sqlite_reader <image.tfs> <in-image.db>")?;

    let image = Image::open(&image_path)?;
    let file = ImageFile::open(&image, &db_path)?;
    println!(
        "{db_path}: {} bytes in a {} image",
        file.file_size(),
        image.format()
    );
    assert!(file.x_write().is_err());

    // xRead page 1 (the header lives in its first 100 bytes).
    let mut page1 = vec![0u8; 100];
    let n = file.x_read(0, &mut page1)?;
    if n < 100 {
        return Err(format!("short read: {n} bytes").into());
    }
    match parse_header(&page1) {
        Some(header) => {
            println!("sqlite header: {header}");
            // Walk a handful of pages the way a query cursor would: each
            // read is one positioned read against the image.
            let pages = header.page_count.max(1) as u64;
            let mut page = vec![0u8; header.page_size as usize];
            for index in 0..pages.min(3) {
                let offset = index * u64::from(header.page_size);
                let mut head = [0u8; 16];
                let n = file.x_read(offset, &mut head)?;
                println!("  page {index} at offset {offset}: {n} header bytes {head:02x?}");
            }
            let _ = &mut page;
        }
        None => {
            println!(
                "not a SQLite database; first 16 bytes: {:02x?}",
                &page1[..16]
            );
        }
    }
    Ok(())
}
