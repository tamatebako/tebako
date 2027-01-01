//! ZIP backend via the pure-Rust omnizip reader (one codec family shared
//! with limnifs-core; see Cargo.toml). Read-only, whole-archive name index
//! built at mount time.
//!
//! Semantics mirrored from the C++ `ZipBackend` (verified against the
//! tebakofs oracle):
//! - files report mode `S_IFREG|0644`, directories `S_IFDIR|0755`
//!   (ZIP does not reliably store POSIX permissions)
//! - directories are EXPLICIT-ENTRY-ONLY through the C ABI: a non-root
//!   directory stats/opens only via its `name/` entry. Implicit parents of
//!   deeper entries are never synthesized — a zip without directory
//!   entries lists nothing at the root and ENOENTs implicit paths
//!   (exactly the C++ behavior; real fixtures carry explicit entries).
//! - mtime comes from the entry's DOS timestamp (interpreted as UTC — see
//!   `dos_to_unix`; contract tests do not compare mtimes)

use std::fs::File;
use std::io::{self, Cursor, Read, Seek};
use std::sync::Mutex;

use omnizip::zip::ZipStreamReader;

use crate::backend::{Backend, EntryType, RawDirEntry, RawStat};

/// Reader source for the archive: a file on disk or an in-memory image.
enum ZipSource {
    File(File),
    Memory(Cursor<Vec<u8>>),
}

impl Read for ZipSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            ZipSource::File(f) => f.read(buf),
            ZipSource::Memory(c) => c.read(buf),
        }
    }
}

impl Seek for ZipSource {
    fn seek(&mut self, pos: io::SeekFrom) -> io::Result<u64> {
        match self {
            ZipSource::File(f) => f.seek(pos),
            ZipSource::Memory(c) => c.seek(pos),
        }
    }
}

/// Per-entry metadata captured at mount (the central directory is parsed
/// once; stat/read_dir never re-read the archive).
struct ZipEntryMeta {
    name: String,
    size: u64,
    mtime: i64,
}

/// Mounted ZIP archive.
pub struct ZipBackend {
    archive: Mutex<ZipStreamReader<ZipSource>>,
    /// Entry metadata, in archive order (index built once at mount).
    entries: Vec<ZipEntryMeta>,
}

impl ZipBackend {
    /// Open a ZIP archive from a file on disk.
    pub fn from_file(file: File) -> Result<ZipBackend, i32> {
        Self::open(ZipSource::File(file))
    }

    /// Open a ZIP archive from an in-memory image (owned).
    pub fn from_memory(data: Vec<u8>) -> Result<ZipBackend, i32> {
        Self::open(ZipSource::Memory(Cursor::new(data)))
    }

    fn open(source: ZipSource) -> Result<ZipBackend, i32> {
        let archive = ZipStreamReader::new(source).map_err(|_| libc::EINVAL)?;
        let raw = archive.entries();
        let mut entries = Vec::with_capacity(raw.len());
        for entry in raw {
            // omnizip decodes names lossily; U+FFFD means the raw bytes
            // were not valid UTF-8 — a broken entry for us (the old zip
            // reader failed the name decode on exactly these).
            if entry.name.contains('\u{FFFD}') {
                return Err(libc::EINVAL);
            }
            entries.push(ZipEntryMeta {
                name: entry.name,
                size: entry.size.unwrap_or(0),
                mtime: dos_to_unix(entry.dos_date.unwrap_or(0), entry.dos_time.unwrap_or(0))
                    .unwrap_or(0),
            });
        }
        Ok(ZipBackend {
            archive: Mutex::new(archive),
            entries,
        })
    }

    /// The raw entry named `path`, if present.
    fn find_file(&self, path: &str) -> Option<usize> {
        self.entries
            .iter()
            .position(|e| e.name.trim_end_matches('/') == path && !e.name.ends_with('/'))
    }

    /// The explicit directory entry `path/` (C++ zip semantics: only
    /// explicit entries make a non-root directory addressable through the
    /// C ABI — implicit parents of deeper entries are NOT synthesized).
    fn find_explicit_dir(&self, path: &str) -> Option<usize> {
        let want = format!("{path}/");
        self.entries.iter().position(|e| e.name == want)
    }

    /// stat helper for a found file entry.
    fn stat_file(&self, index: usize) -> Result<RawStat, i32> {
        let entry = &self.entries[index];
        Ok(RawStat {
            entry_type: EntryType::File,
            perms: 0o644,
            size: entry.size as i64,
            mtime: entry.mtime,
        })
    }

    /// stat helper for an explicit directory entry (the dir entry carries
    /// its own DOS timestamp, like the C++ zip iterator reports).
    fn stat_explicit_dir(&self, index: usize) -> Result<RawStat, i32> {
        let entry = &self.entries[index];
        Ok(RawStat {
            entry_type: EntryType::Directory,
            perms: 0o755,
            size: 0,
            mtime: entry.mtime,
        })
    }

    fn stat_root() -> RawStat {
        RawStat {
            entry_type: EntryType::Directory,
            perms: 0o755,
            size: 0,
            mtime: 0,
        }
    }
}

/// Normalize an in-image path: no leading or trailing `/`, `""` for root.
fn normalize(path: &str) -> &str {
    path.trim_start_matches('/').trim_end_matches('/')
}

impl Backend for ZipBackend {
    fn name(&self) -> &'static std::ffi::CStr {
        c"ZIP"
    }

    fn has_entry_or_children(&self, path: &str) -> bool {
        let path = normalize(path);
        if path.is_empty() {
            return true; // the root always holds
        }
        let prefix = format!("{path}/");
        self.entries
            .iter()
            .any(|e| e.name.trim_end_matches('/') == path || e.name.starts_with(&prefix))
    }

    fn stat(&self, path: &str) -> Result<RawStat, i32> {
        let path = normalize(path);
        if path.is_empty() {
            return Ok(Self::stat_root());
        }
        if let Some(index) = self.find_file(path) {
            return self.stat_file(index);
        }
        // C++ semantics: a directory stats only via its explicit "path/"
        // entry (exists() is explicit-only through the C ABI).
        if let Some(index) = self.find_explicit_dir(path) {
            return self.stat_explicit_dir(index);
        }
        Err(libc::ENOENT)
    }

    fn pread(&self, path: &str, buf: &mut [u8], offset: u64) -> Result<usize, i32> {
        let path = normalize(path);
        let Some(index) = self.find_file(path) else {
            return Err(if self.find_explicit_dir(path).is_some() {
                libc::EISDIR
            } else {
                libc::ENOENT
            });
        };
        let size = self.entries[index].size;
        if offset >= size || buf.is_empty() {
            return Ok(0);
        }
        let mut archive = self.archive.lock().map_err(|_| libc::EIO)?;
        let mut entry = archive.open_entry(index).map_err(|_| libc::EIO)?;
        // v1: read through the entry sequentially up to the wanted window
        // (zip entries are deflate streams; random access needs decompressing
        // the prefix anyway).
        let want = std::cmp::min(buf.len() as u64, size - offset) as usize;
        let timing = crate::trace::timing_armed().then(std::time::Instant::now);
        let mut skip = vec![0u8; offset as usize];
        entry.read_exact(&mut skip).map_err(|_| libc::EIO)?;
        entry.read_exact(&mut buf[..want]).map_err(|_| libc::EIO)?;
        if let Some(t) = timing {
            crate::metrics::record_decompress_path(
                path,
                1,
                want as u64,
                t.elapsed().as_micros() as u64,
            );
        }
        Ok(want)
    }

    fn read_dir(&self, path: &str) -> Result<Vec<RawDirEntry>, i32> {
        let path = normalize(path);
        if !path.is_empty() && self.find_explicit_dir(path).is_none() {
            // C++ list_directory: an explicit "path/" entry is required to
            // open a non-root directory; an explicit file is ENOTDIR.
            return Err(if self.find_file(path).is_some() {
                libc::ENOTDIR
            } else {
                libc::ENOENT
            });
        }
        let prefix = if path.is_empty() {
            String::new()
        } else {
            format!("{path}/")
        };
        let mut out: Vec<RawDirEntry> = Vec::new();
        for entry in &self.entries {
            let Some(rest) = entry.name.strip_prefix(&prefix) else {
                continue;
            };
            if rest.is_empty() {
                continue; // the directory's own entry
            }
            // C++ zip iterator semantics: yield only EXPLICIT entries at
            // this level — files (no '/'), and directories only via their
            // trailing-slash entry ("name/"). Deeper content is skipped;
            // implicit parents are never synthesized.
            match rest.find('/') {
                None => {
                    if !out.iter().any(|e| e.name == rest) {
                        out.push(RawDirEntry {
                            name: rest.to_string(),
                            is_dir: false,
                        });
                    }
                }
                Some(i) if i == rest.len() - 1 => {
                    let child = &rest[..i];
                    if !child.is_empty() && !out.iter().any(|e| e.name == child) {
                        out.push(RawDirEntry {
                            name: child.to_string(),
                            is_dir: true,
                        });
                    }
                }
                _ => continue,
            }
        }
        Ok(out)
    }
}

/// Convert a ZIP DOS (date, time) pair to unix seconds in the LOCAL
/// timezone (matching libzip, and therefore the C++ oracle: ZIP stores
/// local time with no zone). Uses libc mktime so DST rules match the C
/// library; the ucrt's `_mktime64` is the same function on Windows.
/// Returns None for a calendar-invalid pair (month 0 / day 0 / out of
/// range) — the `zip` crate's `DateTime::try_from_msdos` rejected those.
fn dos_to_unix(dos_date: u16, dos_time: u16) -> Option<i64> {
    let year = i32::from((dos_date >> 9) & 0x7f) + 1980;
    let month = i32::from((dos_date >> 5) & 0x0f);
    let day = i32::from(dos_date & 0x1f);
    let hour = i32::from((dos_time >> 11) & 0x1f);
    let minute = i32::from((dos_time >> 5) & 0x3f);
    let second = i32::from(dos_time & 0x1f) * 2;
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if day > 0 && (year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)) => 29,
        2 => 28,
        _ => return None,
    };
    if day == 0 || day > max_day || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = year - 1900;
    tm.tm_mon = month - 1;
    tm.tm_mday = day;
    tm.tm_hour = hour;
    tm.tm_min = minute;
    tm.tm_sec = second;
    tm.tm_isdst = -1; // let mktime figure out DST
    Some(local_mktime(&mut tm))
}

/// The wasi arm rides the same libc surface (wasi-libc carries mktime;
/// its "local" zone is UTC — the spike's named deviation).
#[cfg(any(unix, target_os = "wasi"))]
fn local_mktime(tm: &mut libc::tm) -> i64 {
    unsafe { libc::mktime(tm) as i64 }
}

#[cfg(windows)]
fn local_mktime(tm: &mut libc::tm) -> i64 {
    unsafe { mktime64(tm) }
}

#[cfg(windows)]
unsafe extern "C" {
    fn _mktime64(tm: *mut libc::tm) -> i64;
}

#[cfg(windows)]
#[allow(non_snake_case)]
unsafe fn mktime64(tm: *mut libc::tm) -> i64 {
    unsafe { _mktime64(tm) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encode civil fields into a DOS (date, time) pair.
    fn msdos(year: u16, month: u16, day: u16, hour: u16, minute: u16, second: u16) -> (u16, u16) {
        let date = ((year - 1980) << 9) | (month << 5) | day;
        let time = (hour << 11) | (minute << 5) | (second >> 1);
        (date, time)
    }

    /// The platform's mktime reference for the oracle comparison.
    fn reference_mktime(tm: &mut libc::tm) -> i64 {
        local_mktime(tm)
    }

    #[test]
    fn dos_time_is_local() {
        // The conversion must agree with libc mktime for the same civil
        // time (local timezone semantics, matching libzip).
        let (d, t) = msdos(1980, 1, 1, 0, 0, 0);
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        tm.tm_year = 80;
        tm.tm_mday = 1;
        tm.tm_isdst = -1;
        let expected = reference_mktime(&mut tm);
        assert_eq!(dos_to_unix(d, t), Some(expected));

        let (d, t) = msdos(2000, 2, 29, 12, 0, 0);
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        tm.tm_year = 100;
        tm.tm_mon = 1;
        tm.tm_mday = 29;
        tm.tm_hour = 12;
        tm.tm_isdst = -1;
        let expected = reference_mktime(&mut tm);
        assert_eq!(dos_to_unix(d, t), Some(expected));
    }

    #[test]
    fn zip64_entries_mount_and_read() {
        // The #913 regression gate: ZIP64 archives whose local headers
        // carry the 0xFFFFFFFF size placeholders (large_file(true))
        // must mount, stat, list and pread through the backend.
        use std::io::Write as _;
        let options = zip::write::SimpleFileOptions::default().large_file(true);
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        writer.add_directory("data/", options).unwrap();
        writer.start_file("data/manifest.json", options).unwrap();
        writer.write_all(b"{\"ok\":true}").unwrap();
        writer.start_file("data/blob.bin", options).unwrap();
        writer.write_all(&[0xAB; 4096]).unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        // The ZIP64 shape #913 was about: the local header carries the
        // 0xFFFFFFFF size placeholders and the real sizes ride the extra.
        let name = b"data/manifest.json";
        let name_at = bytes.windows(name.len()).position(|w| w == name).unwrap();
        let header_at = name_at - 30;
        assert_eq!(&bytes[header_at..header_at + 4], b"PK\x03\x04");
        assert_eq!(&bytes[header_at + 18..header_at + 26], &[0xFF; 8]);
        let backend = ZipBackend::from_memory(bytes).unwrap();
        assert_eq!(backend.stat("data/manifest.json").unwrap().size, 11);
        assert_eq!(backend.stat("data/blob.bin").unwrap().size, 4096);
        let names: Vec<String> = backend
            .read_dir("data")
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(
            names,
            vec!["manifest.json".to_string(), "blob.bin".to_string()]
        );
        let mut buf = [0u8; 11];
        assert_eq!(
            backend.pread("data/manifest.json", &mut buf, 0).unwrap(),
            11
        );
        assert_eq!(&buf, b"{\"ok\":true}");
        let mut window = [0u8; 16];
        assert_eq!(
            backend.pread("data/blob.bin", &mut window, 100).unwrap(),
            16
        );
        assert!(window.iter().all(|&b| b == 0xAB));
    }

    #[test]
    fn dos_time_rejects_invalid_calendar_pairs() {
        // Parity with the retired zip reader: an invalid DOS pair is
        // "no timestamp" (the mount reports mtime 0), never a panic.
        assert_eq!(dos_to_unix(0, 0), None); // month 0, day 0
        assert_eq!(dos_to_unix(msdos(2001, 2, 29, 0, 0, 0).0, 0), None); // non-leap Feb 29
        assert_eq!(dos_to_unix(msdos(2000, 13, 1, 0, 0, 0).0, 0), None); // month 13
        assert_eq!(
            dos_to_unix(msdos(2020, 1, 1, 24, 0, 0).0, msdos(2020, 1, 1, 24, 0, 0).1),
            None
        );
    }
}
