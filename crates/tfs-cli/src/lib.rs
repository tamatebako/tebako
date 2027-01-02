//! tfs-cli engine: the generic VFS image operations (info/ls/tree/cat/
//! stat/extract/find/mkimage) with the exact output semantics of the C++
//! tebakofs CLI (libtfs `src/cli/tebakofs.cpp`).
//!
//! Everything goes through the tfs C ABI mounted at `/mnt` (like the C++
//! CLI). Error strings match the C++ message bodies; the CLI layer prints
//! them to stderr and returns exit code 1.

use std::ffi::CString;
use std::io::Write;
use std::path::{Path, PathBuf};

use tfs::c_api::*;

// The ENC verbs compile where tfs ships the `enc` feature (everywhere
// but windows — rnp's mingw build is unproven,); windows
// gets the named-ENOTSUP surface instead. Same module API
// on both sides — keep enc.rs and enc_enotsup.rs in lockstep.
#[cfg(not(windows))]
pub mod enc;
#[cfg(windows)]
#[path = "enc_enotsup.rs"]
pub mod enc;

/// The compose file: declarative composition for `tfs exec --compose`
/// (spec 23 §9 — the post-bake swap channel at the image layer).
pub mod compose;

/// Options shared by the listing commands.
#[derive(Debug, Clone, Default)]
pub struct ListOptions {
    pub recursive: bool,
    pub long_format: bool,
    pub verbose: bool,
    pub quiet: bool,
}

/// Options for extract.
#[derive(Debug, Clone)]
pub struct ExtractOptions {
    pub dest_dir: PathBuf,
    pub verbose: bool,
    pub quiet: bool,
}

impl Default for ExtractOptions {
    fn default() -> Self {
        ExtractOptions {
            dest_dir: PathBuf::from("."),
            verbose: false,
            quiet: false,
        }
    }
}

// ---------------------------------------------------------------------
// Mount guard
// ---------------------------------------------------------------------

/// Mount an image at /mnt via the C ABI; unmounts on drop.
pub struct MountGuard(());

impl MountGuard {
    /// Mount `image`; on failure returns the C++ `open_archive` error text.
    pub fn mount(image: &Path) -> Result<MountGuard, String> {
        let path = cstring(&image.to_string_lossy())?;
        let mp = cstring("/mnt")?;
        let rc = unsafe { tebako_fs_init_from_file(path.as_ptr(), mp.as_ptr()) };
        if rc != 0 {
            let err = unsafe { tebako_get_errno() };
            if err == libc::EIO {
                // The C++ factory succeeds on recognized magic and the mount
                // fails (e.g. corrupt image).
                return Err(format!("Failed to mount archive: {}", image.display()));
            }
            return Err(format!(
                "Failed to open archive: {}\n       Unsupported format or file does not exist",
                image.display()
            ));
        }
        Ok(MountGuard(()))
    }
}

impl Drop for MountGuard {
    fn drop(&mut self) {
        unsafe { tebako_fs_unmount() };
    }
}

fn cstring(s: &str) -> Result<CString, String> {
    CString::new(s).map_err(|_| "path contains interior NUL byte".to_string())
}

// ---------------------------------------------------------------------
// Path helpers (mirror the C++ full_path construction)
// ---------------------------------------------------------------------

/// "/mnt"-prefixed image path for a CLI path argument.
fn full_path(path: &str) -> String {
    if path == "/" || path.is_empty() {
        "/mnt".to_string()
    } else if path.starts_with('/') {
        format!("/mnt{path}")
    } else {
        format!("/mnt/{path}")
    }
}

/// The mounted image's backend name (`"DwarFS"`, `"LimniFS"`, …), or
/// `None` when the ABI reports none. Read after `MountGuard::mount`.
fn mount_backend_name() -> Option<String> {
    let name = unsafe { tebako_get_backend_name() };
    if name.is_null() {
        None
    } else {
        Some(
            unsafe { std::ffi::CStr::from_ptr(name) }
                .to_string_lossy()
                .into_owned(),
        )
    }
}

/// stat helper (errno-valued). TebakoStat is the platform's `struct stat`
/// on unix and the pinned `__stat64`-layout struct on windows (the C ABI
/// authority — c_api.rs).
fn stat_raw(path: &str) -> Result<TebakoStat, i32> {
    let cpath = cstring(path).map_err(|_| libc::EINVAL)?;
    let mut st: TebakoStat = unsafe { std::mem::zeroed() };
    let rc = unsafe { tebako_fs_stat(cpath.as_ptr(), &mut st) };
    if rc != 0 {
        return Err(unsafe { tebako_get_errno() });
    }
    Ok(st)
}

/// The entry itself, never following a link (POSIX lstat).
fn lstat_raw(path: &str) -> Result<TebakoStat, i32> {
    let cpath = cstring(path).map_err(|_| libc::EINVAL)?;
    let mut st: TebakoStat = unsafe { std::mem::zeroed() };
    let rc = unsafe { tebako_fs_lstat(cpath.as_ptr(), &mut st) };
    if rc != 0 {
        return Err(unsafe { tebako_get_errno() });
    }
    Ok(st)
}

/// A link entry's stored target.
fn read_link(path: &str) -> Result<String, i32> {
    let cpath = cstring(path).map_err(|_| libc::EINVAL)?;
    let mut buf = vec![0u8; 4096];
    let n = unsafe { tebako_fs_readlink(cpath.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
    if n < 0 {
        return Err(unsafe { tebako_get_errno() });
    }
    buf.truncate(n as usize);
    String::from_utf8(buf).map_err(|_| libc::EINVAL)
}

// The same st_mode/S_IF* width story as is_file/is_directory above: the
// casts are required on macOS (u16) and identities on Linux, so the lint
// is allowed here deliberately.
#[allow(clippy::unnecessary_cast)]
fn entry_type(st: &TebakoStat) -> u32 {
    st.st_mode as u32 & libc::S_IFMT as u32
}

fn is_symlink(path: &str) -> bool {
    lstat_raw(path).is_ok_and(|st| entry_type(&st) == tfs::backend::S_IFLNK)
}

fn exists(path: &str) -> bool {
    stat_raw(path).is_ok()
}

// st_mode is mode_t on unix (u16 macOS / u32 Linux), u16 in the pinned
// windows tebako_stat, and the S_IF* constant widths follow the platform;
// the widening `as u32` is required on macOS/windows and an identity cast
// on Linux, so the platform-dependent unnecessary_cast lint is allowed
// here deliberately (the c_api::fill_stat pattern).
#[allow(clippy::unnecessary_cast)]
fn is_file(path: &str) -> bool {
    stat_raw(path).is_ok_and(|st| (st.st_mode as u32 & libc::S_IFMT as u32) == libc::S_IFREG as u32)
}

// The same st_mode/S_IF* width story as is_file above.
#[allow(clippy::unnecessary_cast)]
fn is_directory(path: &str) -> bool {
    stat_raw(path).is_ok_and(|st| (st.st_mode as u32 & libc::S_IFMT as u32) == libc::S_IFDIR as u32)
}

struct DirEntry {
    name: String,
    is_dir: bool,
}

fn read_dir(path: &str) -> Result<Vec<DirEntry>, i32> {
    let cpath = cstring(path).map_err(|_| libc::EINVAL)?;
    let dir = unsafe { tebako_fs_opendir(cpath.as_ptr()) };
    if dir.is_null() {
        return Err(unsafe { tebako_get_errno() });
    }
    let mut out = Vec::new();
    loop {
        let entry = unsafe { tebako_fs_readdir(dir) };
        if entry.is_null() {
            break;
        }
        let name = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        let is_dir = unsafe { (*entry).d_type } == tfs::DT_DIR;
        out.push(DirEntry { name, is_dir });
    }
    unsafe { tebako_fs_closedir(dir) };
    Ok(out)
}

// ---------------------------------------------------------------------
// Formatting helpers (exact C++ output)
// ---------------------------------------------------------------------

/// Human-readable size ("%.1f <unit>").
pub fn format_size(size: i64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut unit = 0;
    let mut size_d = size as f64;
    while size_d >= 1024.0 && unit < 4 {
        size_d /= 1024.0;
        unit += 1;
    }
    format!("{size_d:.1} {}", UNITS[unit])
}

/// `ls -l` permission string from entry type (C++ print_entry passes a
/// bare 0755/0644 without the S_IFDIR bit, so the leading char is ALWAYS
/// '-' — the quirk is reproduced for output parity).
fn format_permissions(is_dir: bool) -> String {
    let mode: u32 = if is_dir { 0o755 } else { 0o644 };
    let mut s = String::with_capacity(10);
    s.push('-');
    for (bit, ch) in [
        (0o400, 'r'),
        (0o200, 'w'),
        (0o100, 'x'),
        (0o040, 'r'),
        (0o020, 'w'),
        (0o010, 'x'),
        (0o004, 'r'),
        (0o002, 'w'),
        (0o001, 'x'),
    ] {
        s.push(if mode & bit != 0 { ch } else { '-' });
    }
    s
}

/// "%Y-%m-%d %H:%M:%S" in local time (C++ format_time).
pub fn format_time(mtime: i64) -> String {
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        let t: libc::time_t = mtime as libc::time_t;
        // The reentrant localtime per platform: POSIX localtime_r
        // (time_t*, tm*) returns null on failure; the MS CRT localtime_s
        // takes the REVERSED argument order (tm*, time_t*) and returns an
        // errno_t (0 == success). Both fill `tm` in place on success.
        #[cfg(unix)]
        let failed = libc::localtime_r(&t, &mut tm).is_null();
        #[cfg(windows)]
        let failed = libc::localtime_s(&mut tm, &t) != 0;
        if failed {
            return "1970-01-01 00:00:00".to_string();
        }
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
}

// ---------------------------------------------------------------------
// ls
// ---------------------------------------------------------------------

/// `tfs ls` — single directory listing (or recursive with -r).
pub fn cmd_ls(image: &Path, path: &str, opts: &ListOptions) -> Result<String, (String, i32)> {
    let _guard = MountGuard::mount(image).map_err(|e| (format!("Error: {e}"), 1))?;
    let full = full_path(path);

    if full != "/mnt" && !exists(&full) {
        return Err((format!("Error: Path does not exist: {path}"), 1));
    }

    let mut out = String::new();
    if is_file(&full) || is_symlink(&full) {
        let name = path
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or(path);
        let dir = full.rsplit_once('/').map_or("/mnt", |(d, _)| d);
        let mut entry = entry_info(dir, name);
        entry.name = name.to_string();
        out.push_str(&print_entry(&entry, path, opts.long_format));
        return Ok(out);
    }

    if opts.recursive {
        list_recursive(&full, &mut out, opts.long_format)?;
    } else {
        let entries =
            read_dir(&full).map_err(|_| (format!("Error: Failed to list directory: {path}"), 1))?;
        for e in entries {
            let display = if path.ends_with('/') || path.is_empty() {
                format!("{path}{}", e.name)
            } else {
                format!("{path}/{}", e.name)
            };
            let entry = entry_info(&full, &e.name);
            out.push_str(&print_entry(&entry, &display, opts.long_format));
        }
    }
    Ok(out)
}

fn list_recursive(dir: &str, out: &mut String, long_format: bool) -> Result<(), (String, i32)> {
    let entries =
        read_dir(dir).map_err(|_| (format!("Error: Failed to list directory: {dir}"), 1))?;
    for e in entries {
        let entry_path = format!("{dir}/{}", e.name);
        let display = entry_path
            .strip_prefix("/mnt")
            .unwrap_or(&entry_path)
            .to_string();
        let entry = entry_info(dir, &e.name);
        out.push_str(&print_entry(&entry, &display, long_format));
        if e.is_dir {
            list_recursive(&entry_path, out, long_format)?;
        }
    }
    Ok(())
}

/// One directory entry's lstat answer — what `ls` prints. A symlink
/// shows as a link with its target (spec 11 §9), never as a 0-byte file.
struct EntryInfo {
    name: String,
    is_dir: bool,
    is_link: bool,
    size: i64,
    mtime: i64,
    target: Option<String>,
}

fn entry_info(dir: &str, name: &str) -> EntryInfo {
    let path = if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    };
    let (size, mtime, is_link) = lstat_raw(&path).map_or((0, 0, false), |st| {
        (
            st.st_size,
            st.st_mtime,
            entry_type(&st) == tfs::backend::S_IFLNK,
        )
    });
    EntryInfo {
        name: name.to_string(),
        is_dir: is_directory(&path),
        is_link,
        size,
        mtime,
        target: if is_link { read_link(&path).ok() } else { None },
    }
}

fn print_entry(entry: &EntryInfo, display_path: &str, long_format: bool) -> String {
    if long_format {
        let suffix = match &entry.target {
            Some(target) => format!(" -> {target}"),
            None => String::new(),
        };
        format!(
            "{}  {:>10}  {}  {}{}\n",
            if entry.is_link {
                "lrwxrwxrwx".to_string()
            } else {
                format_permissions(entry.is_dir)
            },
            format_size(entry.size),
            format_time(entry.mtime),
            display_path,
            suffix
        )
    } else {
        let _ = &entry.name;
        format!("{display_path}\n")
    }
}

// ---------------------------------------------------------------------
// tree
// ---------------------------------------------------------------------

/// `tfs tree` — the C++ tree output (├──/└──, trailing '/' on dirs).
pub fn cmd_tree(image: &Path, path: &str) -> Result<String, (String, i32)> {
    let _guard = MountGuard::mount(image).map_err(|e| (format!("Error: {e}"), 1))?;
    let full = full_path(path);

    if full != "/mnt" && !exists(&full) {
        return Err((format!("Error: Path does not exist: {path}"), 1));
    }

    let mut out = format!("{}\n", if path.is_empty() { "/" } else { path });
    print_tree(&full, "", &mut out);
    Ok(out)
}

fn print_tree(dir: &str, prefix: &str, out: &mut String) {
    let Ok(entries) = read_dir(dir) else {
        return;
    };
    let last = entries.len().saturating_sub(1);
    for (i, e) in entries.iter().enumerate() {
        let is_last = i == last;
        out.push_str(prefix);
        out.push_str(if is_last { "└── " } else { "├── " });
        out.push_str(&e.name);
        if e.is_dir {
            out.push('/');
        } else if let Some(target) = entry_info(dir, &e.name).target {
            out.push_str(&format!(" -> {target}"));
        }
        out.push('\n');
        if e.is_dir {
            let new_prefix = format!("{}{}", prefix, if is_last { "    " } else { "│   " });
            print_tree(&format!("{dir}/{}", e.name), &new_prefix, out);
        }
    }
}

// ---------------------------------------------------------------------
// cat
// ---------------------------------------------------------------------

/// `tfs cat` — stream a file to `out` (pread chunks; no full
/// materialization of large files in memory).
pub fn cmd_cat(image: &Path, file: &str, out: &mut dyn Write) -> Result<(), (String, i32)> {
    let _guard = MountGuard::mount(image).map_err(|e| (format!("Error: {e}"), 1))?;
    let full = full_path(file);

    if !exists(&full) {
        return Err((format!("Error: File does not exist: {file}"), 1));
    }
    if is_directory(&full) {
        return Err((format!("Error: Path is a directory: {file}"), 1));
    }

    let cpath = cstring(&full).map_err(|_| ("Error: invalid path".to_string(), 1))?;
    let fd = unsafe { tebako_fs_open(cpath.as_ptr(), libc::O_RDONLY) };
    if fd < 0 {
        return Err((format!("Error: Failed to open file: {file}"), 1));
    }
    let mut buf = [0u8; 4096];
    loop {
        let n = unsafe { tebako_fs_read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            break;
        }
        if out.write_all(&buf[..n as usize]).is_err() {
            unsafe { tebako_fs_close(fd) };
            return Err((format!("Error: write failed for: {file}"), 1));
        }
    }
    unsafe { tebako_fs_close(fd) };
    report_block_cache();
    Ok(())
}

/// Hand the decompressed-block cache's counters over (spec 20 §11,
/// tebako#1442): the audit journal's one `block-cache` line and, on an
/// armed trace bus, the `summary` event. Called at a read command's end —
/// a point where path operations are safe (`crate::journal`'s fd
/// discipline); a process with no cache counts nothing and writes
/// nothing of substance.
fn report_block_cache() {
    if tfs::block_cache::counters() == tfs::block_cache::Counters::default() {
        return;
    }
    tfs::block_cache::journal_summary();
    tfs::block_cache::emit_summary();
}

// ---------------------------------------------------------------------
// stat
// ---------------------------------------------------------------------

/// `tfs stat` — the C++ stat output, extended with the symlink answer
/// (spec 11 §9): the entry itself, so a link reports its target rather
/// than disappearing behind a failed follow.
pub fn cmd_stat(image: &Path, path: &str) -> Result<String, (String, i32)> {
    let _guard = MountGuard::mount(image).map_err(|e| (format!("Error: {e}"), 1))?;
    let full = full_path(path);

    if full != "/mnt" && !exists(&full) && lstat_raw(&full).is_err() {
        return Err((format!("Error: Path does not exist: {path}"), 1));
    }

    let mut out = format!("File: {path}\n");
    if is_symlink(&full) {
        out.push_str("Type: symlink\n");
        if let Ok(st) = lstat_raw(&full) {
            out.push_str(&format!(
                "Size: {} ({} bytes)\n",
                format_size(st.st_size),
                st.st_size
            ));
            out.push_str(&format!("Modified: {}\n", format_time(st.st_mtime)));
        }
        match read_link(&full) {
            Ok(target) => out.push_str(&format!("Target: {target}\n")),
            Err(e) => out.push_str(&format!("Target: <unreadable: {e}>\n")),
        }
    } else if is_directory(&full) {
        out.push_str("Type: directory\n");
    } else {
        out.push_str("Type: file\n");
        let st = stat_raw(&full).map_err(|e| (format!("Error: stat failed ({e})"), 1))?;
        out.push_str(&format!(
            "Size: {} ({} bytes)\n",
            format_size(st.st_size),
            st.st_size
        ));
        out.push_str(&format!("Modified: {}\n", format_time(st.st_mtime)));
    }
    Ok(out)
}

// ---------------------------------------------------------------------
// info
// ---------------------------------------------------------------------

/// `tfs info` — plain-archive summary (exact C++ plain-archive output).
///
/// Error parity with the C++ `cmd_info`: a file that cannot be READ at all
/// produces "tpkg i/o error" (the C++ probes the tpkg trailer first and
/// reports that path's error); an existing but unopenable/unformatted file
/// falls through to the mount failure text. tfs never dumps trailers —
/// that is tebako-pkg's info.
pub fn cmd_info(image: &Path) -> Result<String, (String, i32)> {
    if std::fs::File::open(image).is_err() {
        return Err((format!("Error: {}: tpkg i/o error", image.display()), 1));
    }
    let _guard = MountGuard::mount(image).map_err(|e| (format!("Error: {e}"), 1))?;

    let ext = image
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ty = match ext.as_str() {
        "zip" => "ZIP",
        "sqfs" | "squashfs" => "SquashFS",
        // .tfs is the dwarfs-t-native (FlatBuffers metadata) extension,
        // but the bytes are authoritative: a limnifs image under .tfs
        // reports its own backend (spec 20 §2 — the detection-derived
        // label), never "DwarFS".
        "dwarfs" | "tfs" => match mount_backend_name().as_deref() {
            Some("LimniFS") => "LimniFS",
            _ => "DwarFS",
        },
        _ => "Unknown",
    };

    let mut file_count = 0i64;
    let mut dir_count = 0i64;
    let mut total_size = 0i64;
    count_recursive("/mnt", &mut file_count, &mut dir_count, &mut total_size);

    Ok(format!(
        "Archive: {}\nType: {ty}\nFiles: {file_count}\nDirectories: {dir_count}\nTotal size: {} ({total_size} bytes)\n",
        image.display(),
        format_size(total_size)
    ))
}

fn count_recursive(path: &str, files: &mut i64, dirs: &mut i64, total: &mut i64) {
    let Ok(entries) = read_dir(path) else {
        return;
    };
    for e in entries {
        if e.is_dir {
            *dirs += 1;
            count_recursive(&format!("{path}/{}", e.name), files, dirs, total);
        } else {
            *files += 1;
            if let Ok(st) = stat_raw(&format!("{path}/{}", e.name)) {
                *total += st.st_size;
            }
        }
    }
}

/// `tfs info --backend-json` (beyond-C++ flag): image-level metadata JSON
/// from the backend (dwarfs via item 24's image_info_json; ENOTSUP
/// elsewhere). This was `--json` before spec 15 made `--json` the full
/// info document; the behavior itself is unchanged.
pub fn cmd_info_json(image: &Path) -> Result<String, (String, i32)> {
    match tfs::image_info_json(&image.to_string_lossy()) {
        Ok(json) => Ok(format!("{json}\n")),
        Err(e) => Err((
            format!(
                "Error: image metadata JSON not available for {} (errno {e})",
                image.display()
            ),
            1,
        )),
    }
}

// ---------------------------------------------------------------------
// info: the spec-15 surface (additive flags, engine in tebako-info)
// ---------------------------------------------------------------------

/// The spec-15 `tfs info` flags (all additive; with none of them the
/// output is the legacy parity summary).
#[derive(Debug, Clone, Default)]
pub struct InfoOptions {
    /// `--manifest`: append the parsed manifest re-serialized as YAML.
    pub manifest: bool,
    /// `--provides`: the kind-specialized PROVIDES section.
    pub provides: bool,
    /// `--requires`: the DEPENDS edges.
    pub requires: bool,
    /// `--platforms`: expand the platform axis.
    pub platforms: bool,
    /// `--json`: everything as one JSON document (`"info_schema": 1`).
    pub json: bool,
    /// `--backend-json`: the backend metadata JSON (standalone, or folded
    /// into the `--json` document).
    pub backend_json: bool,
    /// `--verify`: spec 03 validation with strict exit codes.
    pub verify: bool,
    /// `--require-signed`: unsigned fails the signature check (71).
    pub require_signed: bool,
}

impl InfoOptions {
    /// True when any section flag is set.
    pub fn any_section(&self) -> bool {
        self.manifest || self.provides || self.requires || self.platforms
    }

    /// True when the rich (non-legacy) path handles the call.
    pub fn any_rich(&self) -> bool {
        self.any_section() || self.json || self.verify
    }
}

/// `tfs info <dir>` on a cache entry (spec 15 §4): a cache entry IS
/// artifacts + markers; the info surface reads the single `.tfs` payload
/// inside. Named errors when the entry holds none or several.
fn resolve_cache_entry(dir: &Path) -> Result<std::path::PathBuf, (String, i32)> {
    let mut images = Vec::new();
    let children = std::fs::read_dir(dir).map_err(|e| {
        (
            format!("Error: cannot read directory {}: {e}", dir.display()),
            1,
        )
    })?;
    for child in children.flatten() {
        let path = child.path();
        if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some("tfs") {
            images.push(path);
        }
    }
    match images.len() {
        1 => Ok(images.remove(0)),
        0 => Err((
            format!(
                "Error: {}: no .tfs payload in directory (not a cache entry)",
                dir.display()
            ),
            1,
        )),
        _ => Err((
            format!(
                "Error: {}: several .tfs payloads in directory (name one)",
                dir.display()
            ),
            1,
        )),
    }
}

/// The rich `tfs info` (spec 15 §2). Returns the output and the process
/// exit code (0 normally; the spec-15 §5 codes under `--verify`).
pub fn cmd_info_rich(image: &Path, opts: &InfoOptions) -> Result<(String, i32), (String, i32)> {
    let resolved;
    let image = if image.is_dir() {
        resolved = resolve_cache_entry(image)?;
        resolved.as_path()
    } else {
        image
    };

    if opts.verify {
        let checks = tebako_info::verify::verify_image(image, opts.require_signed)
            .map_err(|e| (format!("Error: {e}"), 1))?;
        let code = tebako_info::verify::exit_code_of(&checks);
        if opts.json {
            let p = tebako_info::payload::inspect_image(image)
                .map_err(|e| (format!("Error: {e}"), 1))?;
            let mut doc = tebako_info::payload::payload_json(&p, opts.backend_json);
            if let tebako_json::Value::Object(members) = &mut doc {
                members.push((
                    "checks".to_string(),
                    tebako_info::verify::checks_json(&checks),
                ));
            }
            return Ok((format!("{}\n", tebako_json::to_string(&doc)), code));
        }
        let mut out = String::new();
        if opts.any_section() {
            let p = tebako_info::payload::inspect_image(image)
                .map_err(|e| (format!("Error: {e}"), 1))?;
            out.push_str(&tebako_info::render::manifest_view(&p, sections_of(opts)));
        }
        out.push_str(&tebako_info::verify::render_report(
            &image.display().to_string(),
            &checks,
        ));
        return Ok((out, code));
    }

    let p = tebako_info::payload::inspect_image(image).map_err(|e| (format!("Error: {e}"), 1))?;
    if let Some(err) = &p.mount_error {
        return Err((format!("Error: {}: {err}", image.display()), 1));
    }
    if opts.json {
        let doc = tebako_info::payload::payload_json(&p, opts.backend_json);
        return Ok((format!("{}\n", tebako_json::to_string(&doc)), 0));
    }
    let mut out = tebako_info::render::manifest_view(&p, sections_of(opts));
    if opts.backend_json {
        if let Some(f) = &p.format {
            if let Some(json) = &f.backend_json {
                out.push_str(&format!("  backend: {json}\n"));
            }
        }
    }
    Ok((out, 0))
}

fn sections_of(opts: &InfoOptions) -> tebako_info::render::Sections {
    tebako_info::render::Sections {
        manifest: opts.manifest,
        provides: opts.provides,
        requires: opts.requires,
        platforms: opts.platforms,
    }
}

// ---------------------------------------------------------------------
// extract
// ---------------------------------------------------------------------

/// `tfs extract` — whole archive (C++ extract_all) or selected paths.
///
/// Returns (stdout, stderr, rc): verbose progress and "Extraction
/// complete" go to stdout; warnings/errors go to stderr (the C++ stream
/// split is part of the contract).
pub fn cmd_extract(image: &Path, files: &[String], opts: &ExtractOptions) -> (String, String, i32) {
    let _guard = match MountGuard::mount(image) {
        Ok(g) => g,
        Err(e) => return (String::new(), format!("Error: {e}\n"), 1),
    };
    let mut out = String::new();
    let mut err = String::new();
    let dest = &opts.dest_dir;

    let success = if files.is_empty() {
        if opts.verbose {
            out.push_str(&format!(
                "Extracting entire archive to: {}\n",
                dest.display()
            ));
        }
        let Ok(cdest) = cstring(&dest.to_string_lossy()) else {
            return (out, "Error: invalid dest\n".into(), 1);
        };
        let rc = unsafe { tebako_fs_extract_all(cdest.as_ptr()) };
        rc == 0
    } else {
        if opts.verbose {
            out.push_str(&format!(
                "Extracting {} item(s) to: {}\n",
                files.len(),
                dest.display()
            ));
        }
        extract_selected(files, dest, opts, &mut out, &mut err)
    };

    if success && !opts.quiet {
        out.push_str("Extraction complete\n");
    }
    report_block_cache();
    let rc = if success { 0 } else { 1 };
    (out, err, rc)
}

fn extract_selected(
    files: &[String],
    dest_base: &Path,
    opts: &ExtractOptions,
    out: &mut String,
    err: &mut String,
) -> bool {
    let mut all_success = true;
    for file in files {
        let full = full_path(file);
        if !exists(&full) {
            // C++ prints this warning to stderr.
            err.push_str(&format!("Warning: Path does not exist: {file}\n"));
            all_success = false;
            continue;
        }
        if is_directory(&full) {
            if opts.verbose {
                out.push_str(&format!("Extracting directory: {file}\n"));
            }
            if extract_directory(&full, &dest_base.join(file)).is_err() {
                all_success = false;
            }
        } else {
            if opts.verbose {
                out.push_str(&format!("Extracting file: {file}\n"));
            }
            if extract_single_file(&full, &dest_base.join(file)).is_err() {
                all_success = false;
            }
        }
    }
    all_success
}

fn extract_directory(src: &str, dest: &Path) -> Result<(), ()> {
    std::fs::create_dir_all(dest).map_err(|_| ())?;
    let entries = read_dir(src).map_err(|_| ())?;
    let mut ok = true;
    for e in entries {
        let src_path = format!("{src}/{}", e.name);
        let dest_path = dest.join(&e.name);
        if e.is_dir {
            ok &= extract_directory(&src_path, &dest_path).is_ok();
        } else {
            ok &= extract_single_file(&src_path, &dest_path).is_ok();
        }
    }
    if ok {
        Ok(())
    } else {
        Err(())
    }
}

fn extract_single_file(src: &str, dest: &Path) -> Result<(), ()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|_| ())?;
    }
    let csrc = cstring(src).map_err(|_| ())?;
    let fd = unsafe { tebako_fs_open(csrc.as_ptr(), libc::O_RDONLY) };
    if fd < 0 {
        return Err(());
    }
    let mut out = std::fs::File::create(dest).map_err(|_| ())?;
    let mut buf = [0u8; 8192];
    loop {
        let n = unsafe { tebako_fs_read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n < 0 {
            unsafe { tebako_fs_close(fd) };
            return Err(());
        }
        if n == 0 {
            break;
        }
        if out.write_all(&buf[..n as usize]).is_err() {
            unsafe { tebako_fs_close(fd) };
            return Err(());
        }
    }
    unsafe { tebako_fs_close(fd) };
    Ok(())
}

// ---------------------------------------------------------------------
// find
// ---------------------------------------------------------------------

/// `tfs find` — glob-match entry names (fnmatch semantics), printing
/// archive-relative paths.
pub fn cmd_find(image: &Path, pattern: &str) -> Result<String, (String, i32)> {
    let _guard = MountGuard::mount(image).map_err(|e| (format!("Error: {e}"), 1))?;
    let mut out = String::new();
    find_recursive("/mnt", pattern, &mut out);
    Ok(out)
}

fn find_recursive(dir: &str, pattern: &str, out: &mut String) {
    let Ok(entries) = read_dir(dir) else {
        return;
    };
    for e in entries {
        let entry_path = format!("{dir}/{}", e.name);
        let display = entry_path.strip_prefix("/mnt").unwrap_or(&entry_path);
        if name_matches(pattern, &e.name) {
            out.push_str(&format!("{display}\n"));
        }
        if e.is_dir {
            find_recursive(&entry_path, pattern, out);
        }
    }
}

/// fnmatch(pattern, name, 0) via libc.
#[cfg(unix)]
fn name_matches(pattern: &str, name: &str) -> bool {
    let Ok(p) = CString::new(pattern) else {
        return false;
    };
    let Ok(n) = CString::new(name) else {
        return false;
    };
    unsafe { libc::fnmatch(p.as_ptr(), n.as_ptr(), 0) == 0 }
}

/// fnmatch(pattern, name, 0) in pure Rust — the MS CRT has no fnmatch.
/// Flag-0 semantics: `*` matches any run INCLUDING '/', `?` any single
/// character, `[...]` character classes (ranges, a leading `!` negates, a
/// `]` first is a literal member), `\` quotes the next character (a
/// trailing `\` is a literal backslash), and an unterminated `[` is a
/// literal '['. The classic recursive matcher — find patterns are small.
/// The unit tests run on every platform, so libc's fnmatch stays the
/// oracle this matcher is held to.
#[cfg(windows)]
fn name_matches(pattern: &str, name: &str) -> bool {
    /// One class character at `*i` (`\x` unescaped); None at the end.
    fn class_char(p: &[char], i: &mut usize) -> Option<char> {
        let c = *p.get(*i)?;
        *i += 1;
        if c == '\\' {
            let e = *p.get(*i)?;
            *i += 1;
            Some(e)
        } else {
            Some(c)
        }
    }

    /// The "[...]" at p[0] against `c`: (matched, consumed pattern
    /// length), or None when the class is unterminated.
    fn class_match(p: &[char], c: char) -> Option<(bool, usize)> {
        let mut i = 1;
        let negated = p.get(i) == Some(&'!');
        if negated {
            i += 1;
        }
        let mut matched = false;
        let mut first = true;
        loop {
            match p.get(i) {
                None => return None,
                Some(&']') if !first => return Some((matched != negated, i + 1)),
                _ => {}
            }
            first = false;
            let lo = class_char(p, &mut i)?;
            // A range: '-' followed by a character other than ']'.
            let hi = if p.get(i) == Some(&'-') && p.get(i + 1).is_some_and(|&h| h != ']') {
                i += 1;
                class_char(p, &mut i)?
            } else {
                lo
            };
            if lo <= c && c <= hi {
                matched = true;
            }
        }
    }

    fn mat(p: &[char], n: &[char]) -> bool {
        let (mut pi, mut ni) = (0, 0);
        while pi < p.len() {
            match p[pi] {
                // A star run: try every rest (a trailing star matches the
                // empty rest too).
                '*' => {
                    while p.get(pi + 1) == Some(&'*') {
                        pi += 1;
                    }
                    return (ni..=n.len()).any(|k| mat(&p[pi + 1..], &n[k..]));
                }
                '?' => {
                    if ni == n.len() {
                        return false;
                    }
                    pi += 1;
                    ni += 1;
                }
                '[' => {
                    if ni == n.len() {
                        return false;
                    }
                    match class_match(&p[pi..], n[ni]) {
                        Some((true, len)) => {
                            pi += len;
                            ni += 1;
                        }
                        Some((false, _)) => return false,
                        // Unterminated class: a literal '['.
                        None if n[ni] == '[' => {
                            pi += 1;
                            ni += 1;
                        }
                        None => return false,
                    }
                }
                // `\x` quotes x.
                '\\' if pi + 1 < p.len() => {
                    if n.get(ni) != Some(&p[pi + 1]) {
                        return false;
                    }
                    pi += 2;
                    ni += 1;
                }
                c => {
                    if n.get(ni) != Some(&c) {
                        return false;
                    }
                    pi += 1;
                    ni += 1;
                }
            }
        }
        ni == n.len()
    }

    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    mat(&p, &n)
}

// ---------------------------------------------------------------------
// mkimage (in-process writers: dwarfs-t / limnifs — no binaries anywhere)
// ---------------------------------------------------------------------

/// `tfs mkimage --format <fmt> [--exclude <glob>]... <srcdir> -o <img>` —
/// builds the image in-process (dwarfs: the dwarfs-t Writer, the same C
/// ABI the reader uses; limnifs: `limnifs-write`, spec 20 §6). No
/// mkdwarfs/limni binary, no PATH lookup. An existing output is replaced
/// (the mkdwarfs --force parity). Dwarfs images carry dwarfs-t-native
/// (FlatBuffers) metadata — name them `.tfs` (the `.dwarfs` extension
/// stays for upstream-compatible images).
///
/// `excludes` drops matching payload-root-relative paths from the image
/// build (the same grammar `tebako press --exclude` accepts; exclusions
/// never enter the manifest).
pub fn cmd_mkimage(
    format: &str,
    source_dir: &Path,
    output: &Path,
    excludes: &[String],
) -> Result<(), (String, i32)> {
    cmd_mkimage_with_align(format, source_dir, output, excludes, false)
}

/// As [`cmd_mkimage`], with the spec 20 §10.3 `--align-extents` opt-in:
/// the limnifs image carries page-aligned extents for the POSIX map tier
/// (the path-index side table is always attached to limnifs images).
pub fn cmd_mkimage_with_align(
    format: &str,
    source_dir: &Path,
    output: &Path,
    excludes: &[String],
    align_extents: bool,
) -> Result<(), (String, i32)> {
    let fmt = format.to_lowercase();
    if fmt == "zip" {
        return Err((
            "mkimage --format zip is not supported: the zip backend is read-only (only 'dwarfs' and 'limnifs' can be written)"
                .to_string(),
            1,
        ));
    }
    if fmt == "squashfs" {
        return Err((
            "mkimage --format squashfs is not supported (LGPL; opt-in source builds only)"
                .to_string(),
            1,
        ));
    }
    if fmt != "dwarfs" && fmt != "limnifs" {
        return Err((
            format!("unsupported image format '{format}' (supported: dwarfs, limnifs)"),
            1,
        ));
    }
    if !source_dir.is_dir() {
        return Err((
            format!("source directory not found: {}", source_dir.display()),
            1,
        ));
    }
    let excludes = tpkg::exclude::ExcludeSet::parse(excludes)
        .map_err(|e| (format!("invalid --exclude: {e}"), 1))?;
    // Stamp the payload manifest's `tree_hash` when the source carries a
    // manifest (spec 03 §7 fixed-point rule: the hash excludes
    // `/__tpkg__/`, so the stamp is a fixed point). The stamp is
    // format-neutral (spec 20 §6: the staged hardlink mirror rides ahead
    // of writer selection) — the author's source is never mutated. With
    // exclusions the staged mirror is the FILTERED tree and the hash
    // covers it — the image's actual contents.
    let staged = if excludes.is_empty() {
        stamp_tree_hash(source_dir)?.map(|(t, h)| (t, Some(h)))
    } else {
        Some(stage_filtered_source(source_dir, &excludes)?)
    };
    let staged_tree;
    let source = match &staged {
        Some((tmp, _)) => {
            staged_tree = tmp.path().join("tree");
            staged_tree.as_path()
        }
        None => source_dir,
    };
    // The Writer never overwrites; mkimage keeps the mkdwarfs --force
    // semantics by removing the target first.
    if output.exists() {
        std::fs::remove_file(output)
            .map_err(|e| (format!("cannot replace {}: {e}", output.display()), 1))?;
    }
    match fmt.as_str() {
        "dwarfs" => write_dwarfs_image(source, output)?,
        "limnifs" => write_limnifs_image(source, output, align_extents)?,
        _ => unreachable!("the format gate above admits only dwarfs/limnifs"),
    }
    Ok(())
}

/// `mkimage --format dwarfs` — the dwarfs-t Writer (the same C ABI the
/// reader uses; in-process, no mkdwarfs binary), owned by the tfs crate
/// (`tfs::write_dwarfs_image`). A build without the tfs
/// `backend-dwarfs-t` / `legacy-backends` feature — the default,
/// LimniFS-only build (tamatebako/tebako#1451) — answers the named
/// ENOTSUP there (spec 20 §5's compiled-out rule), never a silent
/// format swap.
fn write_dwarfs_image(source: &Path, output: &Path) -> Result<(), (String, i32)> {
    tfs::write_dwarfs_image(source, output).map_err(|e| (format!("dwarfs writer: {e}"), 1))
}

/// `mkimage --format limnifs`: the tebako single-file layout (spec 20
/// §4) — the writer's manifest bytes verbatim, then every slab appended
/// in slab-ordinal order. Dictionaries are disabled: a dictionary
/// section would sit between the history section and the slab region
/// (and reference per-drop dictionary ids), neither of which the
/// backend resolves. Content drops ride lz4-or-store and the metadata
/// blob rides lz4-HC (codec 0x13 — every reader dispatches it to the
/// SAME fast-lz4 decoder, and the HC match finder keeps a realistic
/// tree's blob small: the native-extension e2e tree is 830 KiB lz4-hc
/// vs 1049 KiB fast lz4, and the metanorma payload tree (≈38 700
/// entries) is ≈7.9 MiB). The shared-inline table stays off
/// (`defaults.shared_inline = false`) — one handle kind, nil wire cost
/// (spec 20 §5 constraint 1). Seekable drop containers are OFF
/// (`defaults.seekable_drops = false`): limnifs-write 0.3.67 switched
/// the container footer from LMSK v1 to v2 (per-frame BLAKE3
/// commitments), and every runtime line published before that carries
/// a reader that cannot decode LMSK v2 — a drop over 1 MiB built by a
/// current CLI failed to materialize on those runtimes (the payload's
/// own lxml/etree `.so` read stops at the LMSK footer). Tebako images
/// therefore emit monolithic drops on every write site; the reader
/// still serves foreign LMSK containers frame-bounded, and the SIEVE
/// drop cache bounds tebako-written images. The metadata is inlined
/// ALWAYS (a self-contained tebako image cannot carry a sidecar) up to
/// the product ceiling
/// `tfs::LIMNIFS_INLINE_METADATA_MAX_BYTES` — the writer's externalize
/// threshold is set to the same value, so the sidecar branch is the
/// named guard, never the recipe.
fn write_limnifs_image(
    source: &Path,
    output: &Path,
    align_extents: bool,
) -> Result<(), (String, i32)> {
    let mut config = limnifs_write::WriteConfig::default_v0_1();
    config.dictionaries.enabled = false;
    config.defaults.metadata_externalize_threshold =
        tfs::LIMNIFS_INLINE_METADATA_MAX_BYTES as usize;
    config.defaults.metadata_codec = "lz4-hc".to_string();
    config.defaults.text_codec = "lz4".to_string();
    config.defaults.binary_codec = "lz4".to_string();
    config.defaults.shared_inline = false;
    // Runtime-floor compatibility: LMSK v2 seekable containers
    // (limnifs-write 0.3.67+) are unreadable by older runtime readers;
    // tebako-written images emit monolithic drops (spec 20 §5).
    config.defaults.seekable_drops = false;
    config.tournament.codecs = vec!["store".to_string(), "lz4".to_string()];
    // Deterministic imaging (#718): a rebuilt tree must emit
    // byte-identical bytes or a publish rerun dies on the write-once
    // asset name. Ownership/permission bits always canonicalize;
    // recorded mtimes pin to the epoch unless the operator set
    // SOURCE_DATE_EPOCH, which the writer then resolves and validates
    // (malformed = its named error).
    config.source_date_epoch = match std::env::var_os("SOURCE_DATE_EPOCH") {
        Some(_) => None,
        None => Some(0),
    };
    config.normalize_metadata = true;
    let artifact = limnifs_write::write_directory_with_config(source, &config).map_err(|e| {
        (
            format!("limnifs writer: scanning {}: {e}", source.display()),
            1,
        )
    })?;
    if let Some(sidecar) = &artifact.metadata_sidecar {
        return Err((
            format!(
                "limnifs writer: the tree's metadata externalized ({} bytes to '{}') past tebako's {} MiB inline ceiling — a self-contained tebako image inlines the metadata; the tree is too large for one image (split the payload, or mkimage with --format dwarfs)",
                sidecar.bytes.len(),
                sidecar.locator,
                tfs::LIMNIFS_INLINE_METADATA_MAX_BYTES / (1024 * 1024)
            ),
            1,
        ));
    }
    let mut image = artifact.bytes;
    for slab in &artifact.slabs {
        image.extend_from_slice(&slab.bytes);
    }
    // The path-index side table (spec 20 §10): baked at press time so
    // mount-open is one hash probe per lookup instead of a tree walk.
    let image = tfs::backends_limnifs::attach_path_index(
        image,
        tfs::backends_limnifs::PathIndexOptions { align_extents },
    )
    .map_err(|errno| (format!("limnifs path index: errno {errno}"), 1))?;
    std::fs::write(output, &image)
        .map_err(|e| (format!("limnifs writer: {}: {e}", output.display()), 1))?;
    Ok(())
}

// ---------------------------------------------------------------------
// exec (spec 07 §8 tier 1: the preload interposition shim launcher)
// ---------------------------------------------------------------------

/// Options for `tfs exec`.
pub struct ExecOptions {
    /// `image[:mount]` tokens (the leading positional + `--image` repeats;
    /// default mount `/mnt`).
    pub images: Vec<String>,
    /// The `--jail` spec (the spec 08 env form shared with the shim), if
    /// given.
    pub jail: Option<String>,
    /// The `--compose` file (spec 23 §9): the WHOLE composition in one
    /// YAML — mutually exclusive with `images`/`jail` (one source of
    /// truth per run).
    pub compose: Option<String>,
    /// Command + args, verbatim (everything after `--`).
    pub cmd: Vec<String>,
}

/// The preload env var for this platform.
#[cfg(target_os = "macos")]
pub fn preload_var() -> &'static str {
    "DYLD_INSERT_LIBRARIES"
}

/// The preload env var for this platform.
#[cfg(target_os = "linux")]
pub fn preload_var() -> &'static str {
    "LD_PRELOAD"
}

/// The shim's library file name for this platform.
#[cfg(target_os = "macos")]
fn preload_lib_name() -> &'static str {
    "libtfs_preload.dylib"
}

/// The shim's library file name for this platform.
#[cfg(target_os = "linux")]
fn preload_lib_name() -> &'static str {
    "libtfs_preload.so"
}

/// Engine errno text for messages.
#[cfg(unix)]
fn errno_text(e: i32) -> String {
    tfs::errno::strerror_text(e).to_string()
}

/// The absent-shim error (tebako#1099): names the install lanes that
/// place the library, never a build instruction — a user of an install
/// lane has no toolchain by construction (the audience law).
#[cfg(unix)]
fn preload_missing_error(cand: &Path) -> (String, i32) {
    (
        format!(
            "Error: the preload shim {} is not installed beside the tfs binary — \
             the install lanes place it there (re-run https://tebako.org/install.sh \
             or `brew reinstall tamatebako/tap/tebako`), or set TEBAKO_TFS_PRELOAD \
             to an existing copy",
            cand.display()
        ),
        1,
    )
}

/// Locate the preload shim: `TEBAKO_TFS_PRELOAD` wins, else the sibling
/// of this binary (`libtfs_preload.{dylib,so}` — same artifact directory).
#[cfg(unix)]
fn exec_shim_path() -> Result<PathBuf, (String, i32)> {
    if let Ok(p) = std::env::var("TEBAKO_TFS_PRELOAD") {
        if !p.is_empty() {
            let path = PathBuf::from(&p);
            if path.is_file() {
                return Ok(path);
            }
            return Err((
                format!("Error: TEBAKO_TFS_PRELOAD points at a missing file: {p}"),
                1,
            ));
        }
    }
    let exe = std::env::current_exe()
        .map_err(|e| (format!("Error: cannot locate the tfs binary: {e}"), 1))?;
    let cand = exe
        .parent()
        .map(|d| d.join(preload_lib_name()))
        .unwrap_or_else(|| PathBuf::from(preload_lib_name()));
    if cand.is_file() {
        return Ok(cand);
    }
    Err(preload_missing_error(&cand))
}

/// `tfs exec` — launch a dynamic native command with the VFS injected
/// through the preload interposition shim (spec 07 §8 tier 1; spec 11 §6
/// access #5). On success this never returns (the process is replaced).
#[cfg(unix)]
pub fn cmd_exec(opts: &ExecOptions) -> Result<(), (String, i32)> {
    use tfs::policy::{HostPolicy, JailSpec};

    const USAGE: &str = "tfs exec <image>[:mount] [--image <image:mount>]... [--jail <spec> | --compose <file.yaml>] -- <cmd> [args...]";
    if opts.cmd.is_empty() {
        return Err((format!("Error: missing command\nusage: {USAGE}"), 1));
    }
    // The composition source (spec 23 §9): --compose IS the whole
    // composition — mixing it with --image/--jail is a named error (one
    // source of truth per run).
    if opts.compose.is_some() && (!opts.images.is_empty() || opts.jail.is_some()) {
        return Err((
            "Error: --compose cannot be combined with --image/--jail — one composition source per run"
                .to_string(),
            1,
        ));
    }
    // Resolve the composition: the compose file lowers to image tokens +
    // a bound jail's env form; the CLI flags carry theirs verbatim.
    let (image_tokens, compose_jail): (Vec<String>, Option<String>) = match &opts.compose {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .map_err(|e| (format!("Error: --compose: cannot read {path}: {e}"), 1))?;
            let spec = compose::parse_compose(&text, &compose_atom_lookup, &compose_exists)
                .map_err(|e| (format!("Error: --compose: {e}"), 1))?;
            let env = match spec.jail {
                Some(jail) => {
                    // The resource axis never rides the preload delivery:
                    // only the runtime driver arms those bounds (spec 08
                    // §2.2), and a run never carries a bound it would
                    // silently drop.
                    if !jail.resources.is_empty() {
                        return Err((
                            "Error: --compose: the jail declares resource bounds (cpu_seconds/memory/processes/wall_seconds) — only the runtime driver arms those (spec 08 §2.2); tfs exec's preload delivery cannot, so this composition is refused"
                                .to_string(),
                            1,
                        ));
                    }
                    if let Some(profile) = jail.hardened {
                        return Err((
                            format!(
                                "Error: --compose: the jail selects the hardened profile '{}' — only the runtime driver's kernel arm enforces it (spec 08 §2.3); tfs exec's preload delivery cannot arm it and refuses to silently downgrade",
                                profile.as_str()
                            ),
                            1,
                        ));
                    }
                    // Validate NOW (grant paths must exist at compose time)
                    // and carry the canonical form into the child.
                    let policy = HostPolicy::bind(
                        jail.default,
                        jail.mounts,
                        jail.arg_files,
                        jail.net_grants,
                    )
                    .map_err(|e| {
                        (
                            format!("Error: --compose: cannot bind policy: {}", errno_text(e)),
                            1,
                        )
                    })?;
                    Some(policy.to_env_spec())
                }
                None => None,
            };
            (spec.images, env)
        }
        None => (opts.images.clone(), None),
    };
    if image_tokens.is_empty() {
        return Err((format!("Error: no images to mount\nusage: {USAGE}"), 1));
    }
    // Parse + canonicalize the mounts: the exec'd child's cwd is not
    // necessarily ours, so image paths must be absolute in the env.
    let mut decls: Vec<tfs::mount_spec::MountDecl> = Vec::with_capacity(image_tokens.len());
    for token in &image_tokens {
        let d = tfs::mount_spec::parse_cli_image_mount(token)
            .map_err(|e| (format!("Error: {e}"), 1))?;
        let canon = std::fs::canonicalize(&d.image)
            .map_err(|_| (format!("Error: Image not found: {}", d.image), 1))?;
        if decls.iter().any(|m| m.mount == d.mount) {
            return Err((format!("Error: duplicate mount point: {}", d.mount), 1));
        }
        decls.push(tfs::mount_spec::MountDecl {
            image: canon.to_string_lossy().into_owned(),
            slot: d.slot,
            mount: d.mount,
        });
    }
    // Validate the jail NOW (grant paths must exist at bind time —
    // failing here beats dying in the child's constructor) and carry the
    // canonical form into the child. The policy is NOT installed in this
    // process.
    let jail_env = match compose_jail {
        Some(env) => Some(env),
        None => match &opts.jail {
            Some(spec) => {
                let parsed = JailSpec::parse(spec).map_err(|e| (format!("Error: {e}"), 1))?;
                if !parsed.resources.is_empty() {
                    return Err((
                        "Error: --jail: resource bounds (cpu_seconds/memory/processes/wall_seconds) are enforced by the runtime driver (spec 08 §2.2); tfs exec's preload delivery cannot arm them and never runs a bound it would silently drop"
                            .to_string(),
                        1,
                    ));
                }
                if let Some(profile) = parsed.hardened {
                    return Err((
                        format!(
                            "Error: --jail: the hardened profile '{}' is enforced by the runtime driver's kernel arm (spec 08 §2.3); tfs exec's preload delivery cannot arm it and refuses to silently downgrade",
                            profile.as_str()
                        ),
                        1,
                    ));
                }
                let policy = HostPolicy::bind(
                    parsed.default,
                    parsed.mounts,
                    parsed.arg_files,
                    parsed.net_grants,
                )
                .map_err(|e| {
                    (
                        format!("Error: --jail: cannot bind policy: {}", errno_text(e)),
                        1,
                    )
                })?;
                Some(policy.to_env_spec())
            }
            None => None,
        },
    };
    let shim = exec_shim_path()?;
    let (cmd0, cmd0_materialized) = materialize_entrypoint(&decls, &opts.cmd[0])?;
    let mounts_env = tfs::mount_spec::to_env_spec(&decls);
    // The audit-journal source label names the composition surface (spec
    // 08 §2): the compose file or the --jail flag.
    let jail_source = if opts.compose.is_some() {
        "tfs exec --compose"
    } else {
        "tfs exec --jail"
    };
    exec_child(
        &shim,
        &mounts_env,
        jail_env.as_deref(),
        jail_source,
        &cmd0,
        cmd0_materialized,
        &opts.cmd[1..],
    )
}

/// The compose-time atom lookup (spec 23 §4): `$HOME`/`$TMPDIR` from the
/// environment, `$CWD` = the working directory at compose time.
#[cfg(unix)]
fn compose_atom_lookup(atom: &str) -> Option<String> {
    match atom {
        "HOME" | "TMPDIR" => std::env::var(atom).ok().filter(|v| !v.is_empty()),
        "CWD" => std::env::current_dir()
            .ok()
            .map(|p| p.to_string_lossy().into_owned()),
        _ => None,
    }
}

/// The compose-time existence probe: canonicalize is the bind-time
/// condition, so it is the probe (a grant that cannot canonicalize could
/// never bind).
#[cfg(unix)]
fn compose_exists(path: &str) -> bool {
    std::fs::canonicalize(path).is_ok()
}

/// `tfs exec` is macOS/linux first (spec 07 §8 tier 1); windows is
/// phase 2 (DLL injection).
#[cfg(not(unix))]
pub fn cmd_exec(_opts: &ExecOptions) -> Result<(), (String, i32)> {
    Err((
        "Error: tfs exec is not supported on this platform yet \
         (the preload shim targets macOS and linux — gnu and musl; windows is not implemented yet)"
            .to_string(),
        1,
    ))
}

// ---------------------------------------------------------------------
// needs (spec 23 §8: the record-mode journal → a draft needs: block)
// ---------------------------------------------------------------------

/// `tfs needs --from-journal <log>` — draft a payload `needs:` block from
/// a record-mode journal. `$HOME`/`$TMPDIR` are re-substituted as the
/// manifest grammar's atoms; the platform floor, the device-node set
/// (spec 08 §1's exemption — kernel devices, not host content), the
/// tebako home, and the exec cache are excluded (a manifest never claims
/// the platform's or tebako's own surface). Returns the YAML.
pub fn cmd_needs_from_journal(journal_path: &str) -> Result<String, (String, i32)> {
    let text = std::fs::read_to_string(journal_path).map_err(|e| {
        (
            format!("Error: cannot read the journal {journal_path}: {e}"),
            1,
        )
    })?;
    let mut substitutions: Vec<(PathBuf, &str)> = Vec::new();
    for (var, atom) in [("HOME", "$HOME"), ("TMPDIR", "$TMPDIR")] {
        if let Ok(v) = std::env::var(var) {
            if !v.is_empty() {
                substitutions.push((PathBuf::from(v), atom));
            }
        }
    }
    let mut exclusions = tfs::policy::platform_floor();
    exclusions.extend(tfs::policy::device_nodes().iter().map(PathBuf::from));
    if let Some(home) = tfs::journal::tebako_home_dir() {
        exclusions.push(home);
    }
    if let Ok(cache) = std::env::var("TEBAKO_EXEC_CACHE") {
        if !cache.is_empty() {
            exclusions.push(PathBuf::from(cache));
        }
    }
    Ok(tfs::needs::needs_from_journal(
        &text,
        &substitutions,
        &exclusions,
        // Probe artifacts (stat'ed-but-absent paths) get `optional: true`;
        // canonicalize is the bind-time condition, so it is the probe.
        &|p| std::fs::canonicalize(p).is_ok(),
    ))
}

/// Mount the declared images TRANSIENTLY to check whether the command is
/// an in-image path; when it is, materialize it through the engine's
/// dlmap2file host cache (execve needs a host path — this is the spec 07
/// §8 tier-1 entrypoint mechanism; only the ENTRYPOINT is materialized,
/// everything the tool reads stays in the image) and hand that path back.
/// Unmounts before returning — the child's shim re-mounts from the env.
///
/// Note: the entrypoint copy lives in the per-process dl tmpdir, whose
/// removal is registered with atexit — exec bypasses atexit, so one small
/// copy leaks per in-image exec (gc is a later milestone; stated honestly
/// in the spec).
#[cfg(unix)]
fn materialize_entrypoint(
    decls: &[tfs::mount_spec::MountDecl],
    cmd: &str,
) -> Result<(String, bool), (String, i32)> {
    use tfs::context::context;

    // A command that is not an absolute path (bare name → PATH search, or
    // relative) is a host command by construction.
    if !cmd.starts_with('/') {
        return Ok((cmd.to_string(), false));
    }
    for d in decls {
        let mount = tfs::mount::build_from_file(&d.image, &d.mount).map_err(|e| {
            (
                format!(
                    "Error: Failed to open archive: {}\n       {}",
                    d.image,
                    errno_text(e)
                ),
                1,
            )
        })?;
        context()
            .write()
            .unwrap()
            .mount_checked(mount)
            .map_err(|e| {
                (
                    format!(
                        "Error: cannot mount {} at {}: {}",
                        d.image,
                        d.mount,
                        errno_text(e)
                    ),
                    1,
                )
            })?;
    }
    let materialized = {
        let mut ctx = context().write().unwrap();
        if ctx.path_is_embedded(cmd) {
            Some(ctx.dlmap2file(cmd).map_err(|e| {
                (
                    format!("Error: cannot materialize {cmd}: {}", errno_text(e)),
                    1,
                )
            })?)
        } else {
            None
        }
    };
    context().write().unwrap().unmount();
    match materialized {
        Some(host) => {
            let path = host.to_string_lossy().into_owned();
            // The kernel needs the exec bit; zip-family backends honestly
            // report 0644, so OR 0111 in explicitly (dlmap2file preserves
            // the image's perms, which may already be fine).
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path)
                .map_err(|e| (format!("Error: cannot stat materialized {path}: {e}"), 1))?
                .permissions()
                .mode();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode | 0o111))
                .map_err(|e| (format!("Error: cannot chmod materialized {path}: {e}"), 1))?;
            Ok((path, true))
        }
        None => Ok((cmd.to_string(), false)),
    }
}

/// sysexits `EX_CONFIG` (78) — the preload tier's configuration refusal
/// (the shim cannot serve this target; libtfs-preload's own EX_CONFIG).
#[cfg(target_os = "macos")]
const EX_CONFIG: i32 = 78;

/// The preload-insertion architecture guard (tamatebako/tebako#1498): on
/// macOS a dylib slice dyld cannot accept in the target process (an
/// arm64-only `libtfs_preload.dylib` inserted into an arm64e system
/// binary) aborts the child with dyld's own SIGABRT before any tebako
/// code runs. Probe the two Mach-O heads first and refuse by name with
/// EX_CONFIG (78); a non-Mach-O, a script or an unreadable file is no
/// verdict — the exec proceeds as before.
#[cfg(target_os = "macos")]
fn preload_arch_guard(shim: &Path, cmd: &str) -> Result<(), (String, i32)> {
    use std::io::Read as _;

    let read_head = |p: &Path| -> Option<Vec<u8>> {
        let mut f = std::fs::File::open(p).ok()?;
        let mut buf = vec![0u8; 64 * 1024];
        let n = f.read(&mut buf).ok()?;
        buf.truncate(n);
        Some(buf)
    };
    let Some(target) = resolve_executable(cmd) else {
        return Ok(());
    };
    let (Some(shim_bytes), Some(target_bytes)) = (read_head(shim), read_head(&target)) else {
        return Ok(());
    };
    match tfs::exec_closure::preload_arch_mismatch(&shim_bytes, &target_bytes) {
        Some(reason) => Err((
            format!(
                "Error: the preload shim {} cannot be inserted into {} — {reason}",
                shim.display(),
                target.display()
            ),
            EX_CONFIG,
        )),
        None => Ok(()),
    }
}

/// Resolve the exec target to a host path: a path containing a separator
/// as given; a bare name searched on PATH.
#[cfg(target_os = "macos")]
fn resolve_executable(cmd: &str) -> Option<PathBuf> {
    if cmd.contains('/') {
        let p = PathBuf::from(cmd);
        return p.is_file().then_some(p);
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join(cmd))
        .find(|p| p.is_file())
}

/// Set the preload env on the CHILD ONLY (scrub any inherited values
/// first, then set exactly the shim contract) and exec with stdio
/// inherited. Grandchildren inherit the env naturally — the process tree
/// stays in the VFS (modulo SIP platform binaries stripping DYLD_*).
/// `jail_source` is the audit-journal's source label (spec 08 §2): which
/// surface authored the policy (`tfs exec --jail` / `tfs exec --compose`).
#[cfg(unix)]
fn exec_child(
    shim: &Path,
    mounts_env: &str,
    jail_env: Option<&str>,
    jail_source: &str,
    cmd: &str,
    cmd_materialized: bool,
    args: &[String],
) -> Result<(), (String, i32)> {
    use std::os::unix::process::CommandExt as _;

    #[cfg(target_os = "macos")]
    preload_arch_guard(shim, cmd)?;

    let mut command = std::process::Command::new(cmd);
    command
        .args(args)
        .env_remove(preload_var())
        .env_remove("TEBAKO_TFS_MOUNTS")
        .env_remove("TEBAKO_MOUNT")
        .env_remove("TEBAKO_JAIL")
        .env_remove("TEBAKO_JAIL_SOURCE")
        .env(preload_var(), shim)
        .env("TEBAKO_TFS_MOUNTS", mounts_env);
    if let Some(j) = jail_env {
        command.env("TEBAKO_JAIL", j);
        command.env("TEBAKO_JAIL_SOURCE", jail_source);
    }
    // tebako#1083: the platform loader's async first-seen assessment of
    // a just-installed file is not instantaneous — an execve that lands
    // inside the window returns EACCES, and the same path execs cleanly
    // tens of milliseconds later (measured on darwin 23 + 24: heal at
    // the first 50 ms retry, stable inode and mode throughout). Retry
    // exactly that errno, only for a path WE materialized into the exec
    // cache this run, bounded — every other failure, and a persistent
    // one, reports exactly as before.
    let mut delay_ms = 50u64;
    let mut attempts_left = 5u32;
    loop {
        let err = command.exec(); // returns only on failure
        if cmd_materialized && err.raw_os_error() == Some(libc::EACCES) && attempts_left > 0 {
            attempts_left -= 1;
            std::thread::sleep(std::time::Duration::from_millis(delay_ms));
            delay_ms += 50;
            continue;
        }
        return Err((format!("Error: cannot exec {cmd}: {err}"), 1));
    }
}

/// When `source_dir` carries `__tpkg__/manifest.yaml`: compute the
/// payload tree hash, fill `identity.digest.tree_hash`, and stage a
/// hardlink mirror with the stamped manifest substituted in. Returns
/// the staging tempdir (its `tree` subdirectory is the image source)
/// and the rendered tree hash. `Ok(None)` for a manifest-less source —
/// plain images stay plain (spec 10's opt-in rule covers the whole
/// trust surface: nothing is ever stamped into existence).
///
/// Stamping is a gate, not a courtesy: a manifest that does not parse is
/// REFUSED by name here (tebako#916), because the alternative is an image
/// carrying bytes the imager never read — the author learns at install
/// time, from a different verb, that their manifest was wrong all along.
/// The digest block must therefore exist before `mkimage` runs; its
/// `tree_hash` value may be a placeholder, which is what this stamps
/// over.
fn stamp_tree_hash(
    source_dir: &Path,
) -> Result<Option<(tempfile::TempDir, String)>, (String, i32)> {
    let manifest_path = source_dir
        .join(tpkg::merkle::MANIFEST_DIR)
        .join("manifest.yaml");
    if !manifest_path.is_file() {
        return Ok(None);
    }
    let digest = tpkg::tree_digest(&tpkg::merkle_host::HostTree::new(source_dir))
        .map_err(|e| (format!("cannot hash the source tree: {e}"), 1))?;
    let authored = std::fs::read_to_string(&manifest_path)
        .map_err(|e| (format!("cannot read {}: {e}", manifest_path.display()), 1))?;
    let filled = match tpkg::merkle_host::fill_tree_hash(&authored, &digest) {
        Ok(text) => text,
        // A document that does not even parse is refused here (tebako#916):
        // an image carrying bytes the imager never read teaches the author
        // at install time, from a different verb.
        Err(e @ tpkg::ManifestError::Yaml(_)) => {
            return Err((
                format!(
                    "the payload manifest at {} does not parse: {e} — mkimage stamps identity.digest.tree_hash over a manifest it can read, so the digest block must be present (its tree_hash value may be a placeholder: this verb computes it)",
                    manifest_path.display()
                ),
                65,
            ))
        }
        // A document that PARSES but violates the locked rules goes in
        // unstamped: `tfs info --verify` grades it 65, and that grading is
        // a product behaviour a foreign-made image must still exercise.
        Err(_) => return Ok(None),
    };
    let tmp = tempfile::tempdir().map_err(|e| (format!("cannot create a staging dir: {e}"), 1))?;
    let tree = tmp.path().join("tree");
    tpkg::merkle_host::stage_tree(source_dir, &tree, &filled)
        .map_err(|e| (format!("cannot stage the source tree: {e}"), 1))?;
    Ok(Some((tmp, tpkg::render_tree_hash(&digest))))
}

/// The `--exclude` flow: stage the FILTERED hardlink mirror, then stamp
/// the tree hash over it (the hash covers the image's actual contents).
/// Returns the staging tempdir plus the rendered hash when a manifest
/// survived the filter and was stamped. The stamp policy is
/// `stamp_tree_hash`'s: a manifest that does not parse is refused by
/// name, never embedded unread.
fn stage_filtered_source(
    source_dir: &Path,
    excludes: &tpkg::exclude::ExcludeSet,
) -> Result<(tempfile::TempDir, Option<String>), (String, i32)> {
    let tmp = tempfile::tempdir().map_err(|e| (format!("cannot create a staging dir: {e}"), 1))?;
    let tree = tmp.path().join("tree");
    tpkg::merkle_host::stage_tree_excluding(source_dir, &tree, None, excludes)
        .map_err(|e| (format!("cannot stage the source tree: {e}"), 1))?;
    let staged_manifest = tree.join(tpkg::merkle::MANIFEST_DIR).join("manifest.yaml");
    if !staged_manifest.is_file() {
        return Ok((tmp, None));
    }
    let digest = tpkg::tree_digest(&tpkg::merkle_host::HostTree::new(&tree))
        .map_err(|e| (format!("cannot hash the source tree: {e}"), 1))?;
    let authored = std::fs::read_to_string(&staged_manifest)
        .map_err(|e| (format!("cannot read {}: {e}", staged_manifest.display()), 1))?;
    let filled = match tpkg::merkle_host::fill_tree_hash(&authored, &digest) {
        Ok(text) => text,
        Err(e @ tpkg::ManifestError::Yaml(_)) => {
            return Err((
                format!(
                    "the payload manifest at {} does not parse: {e} — mkimage stamps identity.digest.tree_hash over a manifest it can read, so the digest block must be present (its tree_hash value may be a placeholder: this verb computes it)",
                    staged_manifest.display()
                ),
                65,
            ))
        }
        Err(_) => return Ok((tmp, None)),
    };
    // The staged manifest is a hardlink to the author's source — remove
    // before writing so the source tree is never mutated.
    std::fs::remove_file(&staged_manifest)
        .and_then(|()| std::fs::write(&staged_manifest, &filled))
        .map_err(|e| {
            (
                format!("cannot stamp {}: {e}", staged_manifest.display()),
                1,
            )
        })?;
    Ok((tmp, Some(tpkg::render_tree_hash(&digest))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(images: &[&str], jail: Option<&str>, cmd: &[&str]) -> ExecOptions {
        ExecOptions {
            images: images.iter().map(|s| s.to_string()).collect(),
            jail: jail.map(|s| s.to_string()),
            compose: None,
            cmd: cmd.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    #[cfg(unix)] // the POSIX device set; the windows arm excludes the NUL spellings
    fn needs_from_journal_excludes_the_device_nodes() {
        // tebako#1128: a record-mode journal carries the exempted device
        // opens; the draft never claims them (a manifest never names a
        // device node — it is the platform's, granted implicitly).
        let dir = std::env::temp_dir().join(format!("tfs-cli-needs-dev-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let journal = dir.join("journal.log");
        std::fs::write(
            &journal,
            "1 event=jail-allow path=/dev/null op=write source=record\n\
             2 event=jail-allow path=/dev/urandom op=read source=record\n\
             3 event=jail-allow path=/work/app/file op=read source=record\n",
        )
        .unwrap();
        let yaml = cmd_needs_from_journal(journal.to_str().unwrap()).unwrap();
        assert!(!yaml.contains("/dev/null"), "{yaml}");
        assert!(!yaml.contains("/dev/urandom"), "{yaml}");
        assert!(yaml.contains("/work/app/file"), "{yaml}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn exec_compose_conflicts_with_cli_composition() {
        // spec 23 §9: --compose is the WHOLE composition — mixing it with
        // --image/--jail is a named error (one source of truth per run).
        let mut o = opts(&["/etc/hosts"], None, &["true"]);
        o.compose = Some("/x.yaml".to_string());
        let (msg, _) = cmd_exec(&o).unwrap_err();
        assert!(msg.contains("one composition source"), "{msg}");
        let mut o = opts(&[], Some("deny"), &["true"]);
        o.compose = Some("/x.yaml".to_string());
        let (msg, _) = cmd_exec(&o).unwrap_err();
        assert!(msg.contains("one composition source"), "{msg}");
    }

    #[test]
    #[cfg(unix)]
    fn exec_compose_missing_file_and_parse_errors_are_named() {
        let mut o = opts(&[], None, &["true"]);
        o.compose = Some("/no/such/compose.yaml".to_string());
        let (msg, _) = cmd_exec(&o).unwrap_err();
        assert!(msg.contains("cannot read"), "{msg}");

        // A key this layer does not own names the shim layer.
        let dir =
            std::env::temp_dir().join(format!("tfs-cli-compose-parse-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("bad.yaml");
        std::fs::write(&file, "runtime: ruby-4.0\n").unwrap();
        let mut o = opts(&[], None, &["true"]);
        o.compose = Some(file.to_string_lossy().into_owned());
        let (msg, _) = cmd_exec(&o).unwrap_err();
        assert!(msg.contains("shim layer"), "{msg}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn exec_compose_without_images_is_a_named_error() {
        let dir =
            std::env::temp_dir().join(format!("tfs-cli-compose-empty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("empty.yaml");
        std::fs::write(&file, "policy: deny\n").unwrap();
        let mut o = opts(&[], None, &["true"]);
        o.compose = Some(file.to_string_lossy().into_owned());
        let (msg, _) = cmd_exec(&o).unwrap_err();
        assert!(msg.contains("no images"), "{msg}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(unix)]
    fn exec_rejects_bad_arguments_before_exec() {
        // Missing image / command.
        assert!(cmd_exec(&opts(&[], None, &["true"])).is_err());
        assert!(cmd_exec(&opts(&["/x.zip"], None, &[])).is_err());
        // Relative image path (the CLI form defaults the mount to /mnt).
        let (msg, _) = cmd_exec(&opts(&["rel.zip"], None, &["true"])).unwrap_err();
        assert!(msg.contains("not absolute"), "{msg}");
        // A mount at "/" is legitimate (spec 17's app-payload mount —
        // covered-but-not-held falls through with the policy gate), so
        // the missing image dominates exactly like any other.
        let (msg, _) = cmd_exec(&opts(&["/x.zip:/"], None, &["true"])).unwrap_err();
        assert!(msg.contains("Image not found"), "{msg}");
        // A missing image.
        let (msg, _) = cmd_exec(&opts(&["/no/such/image.zip"], None, &["true"])).unwrap_err();
        assert!(msg.contains("Image not found"), "{msg}");
        // Duplicate mount points (images must exist to reach the check).
        let (msg, _) = cmd_exec(&opts(
            &["/etc/hosts:/tfs", "/etc/hosts:/tfs"],
            None,
            &["true"],
        ))
        .unwrap_err();
        assert!(msg.contains("duplicate mount point"), "{msg}");
        // A malformed jail spec (validated after the image resolves).
        let (msg, _) = cmd_exec(&opts(&["/etc/hosts"], Some("frob"), &["true"])).unwrap_err();
        assert!(msg.contains("invalid jail spec"), "{msg}");
        // A jail grant whose host path does not exist (bind-time check).
        let (msg, _) = cmd_exec(&opts(
            &["/etc/hosts"],
            Some("deny;/no/such/dir:/w:ro"),
            &["true"],
        ))
        .unwrap_err();
        assert!(msg.contains("cannot bind policy"), "{msg}");
    }

    #[test]
    #[cfg(all(unix, any(target_os = "macos", target_os = "linux")))]
    fn preload_var_matches_platform() {
        if cfg!(target_os = "macos") {
            assert_eq!(preload_var(), "DYLD_INSERT_LIBRARIES");
            assert_eq!(preload_lib_name(), "libtfs_preload.dylib");
        } else {
            assert_eq!(preload_var(), "LD_PRELOAD");
            assert_eq!(preload_lib_name(), "libtfs_preload.so");
        }
    }

    /// tebako#1099: the absent-shim error names the install lanes (the
    /// audience law — a lane user has no toolchain, so it must never
    /// name a build command) and keeps the TEBAKO_TFS_PRELOAD override.
    #[test]
    #[cfg(all(unix, any(target_os = "macos", target_os = "linux")))]
    fn preload_absent_error_names_the_install_lanes() {
        let looked = Path::new("/nonexistent/bin").join(preload_lib_name());
        let (msg, rc) = preload_missing_error(&looked);
        assert_eq!(rc, 1);
        assert!(
            msg.contains(&looked.display().to_string()),
            "names the looked-at path: {msg}"
        );
        assert!(
            msg.contains("install.sh"),
            "names the one-liner lane: {msg}"
        );
        assert!(msg.contains("brew"), "names the brew lane: {msg}");
        assert!(
            msg.contains("TEBAKO_TFS_PRELOAD"),
            "keeps the override: {msg}"
        );
        assert!(!msg.contains("cargo"), "never names a build command: {msg}");
    }

    /// fnmatch flag-0 semantics. Runs on every platform: on unix it
    /// exercises libc::fnmatch (the oracle the windows pure-Rust matcher
    /// is held to), on windows the hand-rolled matcher itself.
    #[test]
    fn name_matches_fnmatch_semantics() {
        // '*' — any run, INCLUDING '/'.
        assert!(name_matches("*.txt", "readme.txt"));
        assert!(name_matches("*", "anything"));
        assert!(name_matches("a*c", "a/b/c"));
        assert!(!name_matches("*.txt", "readme.md"));
        // '?' — exactly one character.
        assert!(name_matches("a?c", "abc"));
        assert!(!name_matches("a?c", "ac"));
        assert!(!name_matches("a?c", "abbc"));
        // '[...]' — members, ranges, leading-'!' negation, literal ']'.
        assert!(name_matches("[abc]at", "bat"));
        assert!(name_matches("[a-z]at", "mat"));
        assert!(!name_matches("[a-z]at", "Mat"));
        assert!(name_matches("[!a-z]at", "9at"));
        assert!(!name_matches("[!abc]x", "bx"));
        assert!(name_matches("[]a]x", "]x"));
        // Backslash quoting.
        assert!(name_matches("\\*", "*"));
        assert!(!name_matches("\\*", "anything"));
        assert!(name_matches("a\\?b", "a?b"));
        // A trailing star matches the empty rest too.
        assert!(name_matches("a*", "a"));
        assert!(name_matches("prefix*", "prefix"));
        assert!(name_matches("a*", "a/b"));
        // (No unterminated-'[' case: the libcs diverge there — BSD
        // refuses the match, glibc and the windows matcher treat '[' as
        // a literal — so the shared oracle cannot pin it.)
    }

    /// `mkimage --format limnifs` (spec 20 §6): the image detects as
    /// limnifs and the backend serves the tree back — on windows too
    /// (the windows tfs ships dwarfs+limnifs; squashfs stays POSIX-only).
    #[test]
    fn mkimage_limnifs_writes_a_mountable_image() {
        let dir = std::env::temp_dir().join(format!("tfs-cli-mkimage-{}", std::process::id()));
        let src = dir.join("src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("hello.txt"), b"hello from mkimage").unwrap();
        std::fs::write(src.join("sub").join("big.bin"), vec![0xABu8; 120_000]).unwrap();
        let out = dir.join("fs.tfs");
        cmd_mkimage("limnifs", &src, &out, &[]).expect("mkimage limnifs");

        {
            let mount = tfs::mount::build_from_file(&out.to_string_lossy(), "/mnt")
                .expect("the written image mounts");
            assert_eq!(mount.backend.name().to_str().unwrap(), "LimniFS");
            assert_eq!(mount.backend.stat("hello.txt").unwrap().size, 18);
            let mut buf = vec![0u8; 120_000];
            let n = mount.backend.pread("sub/big.bin", &mut buf, 0).unwrap();
            assert_eq!(n, 120_000);
            assert!(buf.iter().all(|&b| b == 0xAB));
        }

        // The unsupported-format named error lists the new supported set.
        let (msg, _) = cmd_mkimage("ext4", &src, &out, &[]).unwrap_err();
        assert!(msg.contains("supported: dwarfs, limnifs"), "{msg}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `mkimage --exclude`: matching paths never reach the image — the
    /// mounted backend proves the absence — and the source tree is never
    /// mutated (staging filters a hardlink mirror).
    #[test]
    fn mkimage_limnifs_bakes_the_path_index_and_align_extents() {
        let dir =
            std::env::temp_dir().join(format!("tfs-cli-mkimage-index-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = dir.join("src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("sub").join("blob.bin"), vec![3u8; 8_192]).unwrap();
        let out = dir.join("fs.tfs");
        cmd_mkimage("limnifs", &src, &out, &[]).expect("mkimage limnifs");
        let mount = tfs::mount::build_from_file(&out.to_string_lossy(), "/mnt").unwrap();
        let info = mount
            .backend
            .path_index_info()
            .expect("mkimage bakes the path index");
        assert_eq!(info.entries, 3); // root, sub, sub/blob.bin
        assert_eq!(info.extents, 0);
        assert!(mount.backend.map_extent("sub/blob.bin").is_none());
        drop(mount);

        let aligned = dir.join("aligned.tfs");
        cmd_mkimage_with_align("limnifs", &src, &aligned, &[], true).expect("mkimage aligned");
        let mount = tfs::mount::build_from_file(&aligned.to_string_lossy(), "/mnt").unwrap();
        let extent = mount
            .backend
            .map_extent("sub/blob.bin")
            .expect("--align-extents adds a page-aligned extent");
        assert_eq!(extent.offset % 4096, 0);
        assert_eq!(extent.len, 8_192);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mkimage_exclude_drops_matching_paths_from_the_image() {
        let dir =
            std::env::temp_dir().join(format!("tfs-cli-mkimage-exclude-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = dir.join("src");
        std::fs::create_dir_all(src.join("lib")).unwrap();
        std::fs::create_dir_all(src.join("tmp").join("work")).unwrap();
        std::fs::write(src.join("lib").join("keep.txt"), b"keep").unwrap();
        std::fs::write(src.join("tmp").join("work").join("scratch.o"), b"object").unwrap();
        std::fs::write(src.join("build.log"), b"log").unwrap();
        let out = dir.join("fs.tfs");
        cmd_mkimage(
            "limnifs",
            &src,
            &out,
            &["tmp".to_string(), "*.log".to_string()],
        )
        .expect("mkimage limnifs with excludes");

        let mount = tfs::mount::build_from_file(&out.to_string_lossy(), "/mnt")
            .expect("the written image mounts");
        assert!(mount.backend.stat("lib/keep.txt").is_ok());
        assert!(mount.backend.stat("tmp").is_err());
        assert!(mount.backend.stat("tmp/work/scratch.o").is_err());
        assert!(mount.backend.stat("build.log").is_err());

        // The source tree keeps everything (staging never mutates it).
        assert!(src.join("tmp/work/scratch.o").is_file());
        assert!(src.join("build.log").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The product ceiling regression test: a tree whose lz4-hc metadata
    /// blob overshoots LimniFS's 1 MiB DEFAULT ceiling must still image
    /// with the metadata inline (the writer's externalize threshold rides
    /// `tfs::LIMNIFS_INLINE_METADATA_MAX_BYTES`) and mount through the
    /// raised reader ceiling. The fixture is self-calibrating: batches of
    /// randomized entries (a deterministic xorshift, so names do not
    /// compress to nothing — real trees never do either) until the
    /// on-wire blob provably overshoots the 1 MiB default (the metanorma
    /// payload's ≈38 700 entries take ≈7.9 MiB); the old default
    /// externalized at 1000 KiB and this image would have failed mkimage
    /// outright.
    #[test]
    fn mkimage_limnifs_inlines_metadata_past_the_limnifs_default_ceiling() {
        let dir =
            std::env::temp_dir().join(format!("tfs-cli-mkimage-bigmeta-{}", std::process::id()));
        let src = dir.join("src");
        std::fs::create_dir_all(&src).unwrap();
        // Self-calibrating fixture: generate entries in batches until
        // the on-wire blob provably overshoots the 1 MiB default (the
        // default-ceiling parse erring IS the proof), so the test never
        // silently passes under the old ceiling if per-entry wire costs
        // drift. Hard cap names the re-calibration remedy.
        let mut state = 0x9E3779B97F4A7C15u64;
        let mut rand = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let out = dir.join("big.tfs");
        let mut total = 0u32;
        let mut overshot = false;
        while !overshot && total < 48_000 {
            for _ in 0..6_000u32 {
                total += 1;
                let sub = src.join(format!("d{:04x}", (rand() % 96) as u32));
                std::fs::create_dir_all(&sub).unwrap();
                std::fs::write(
                    sub.join(format!(
                        "file-{total:05}-{:016x}{:016x}.bin",
                        rand(),
                        rand()
                    )),
                    total.to_le_bytes(),
                )
                .unwrap();
            }
            cmd_mkimage("limnifs", &src, &out, &[])
                .expect("mkimage limnifs over the 1 MiB default");
            let image = std::fs::read(&out).unwrap();
            let mut probe = limnifs_core::ManifestCursor::new(&image);
            limnifs_core::parse_manifest_header(&mut probe).unwrap();
            limnifs_core::parse_feature_flags_section(&mut probe).unwrap();
            overshot = limnifs_core::parse_metadata_reference(&mut probe.clone()).is_err();
        }
        assert!(
            overshot,
            "{total} entries still under LimniFS's 1 MiB default inline ceiling — \
             raise the fixture's per-entry entropy"
        );

        // The tebako product ceiling accepts the same image inline.
        let image = std::fs::read(&out).unwrap();
        let mut cursor = limnifs_core::ManifestCursor::new(&image);
        limnifs_core::parse_manifest_header(&mut cursor).unwrap();
        limnifs_core::parse_feature_flags_section(&mut cursor).unwrap();
        let meta_ref = limnifs_core::parse_metadata_reference_with_ceilings(
            &mut cursor,
            limnifs_core::DEFAULT_LOCATOR_MAX_URI_BYTES,
            tfs::LIMNIFS_INLINE_METADATA_MAX_BYTES,
        )
        .expect("the product ceiling parses the reference");
        assert!(meta_ref.inline_metadata.is_some(), "the metadata is inline");

        // The mount walk resolves entries through the raised ceiling;
        // stat a sampled spread.
        let mount = tfs::mount::build_from_file(&out.to_string_lossy(), "/mnt")
            .expect("the over-default image mounts");
        assert_eq!(mount.backend.name().to_str().unwrap(), "LimniFS");
        let mut statted = 0u32;
        for entry in std::fs::read_dir(&src).unwrap().flatten().take(8) {
            let sub = entry.file_name().to_string_lossy().into_owned();
            for file in std::fs::read_dir(entry.path()).unwrap().flatten().take(4) {
                let rel = format!("{sub}/{}", file.file_name().to_string_lossy());
                assert!(mount.backend.stat(&rel).is_ok(), "stat {rel}");
                statted += 1;
            }
        }
        assert!(statted > 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
