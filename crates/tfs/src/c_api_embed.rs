//! The handle-based embedding C ABI (`tebako_img_*`): the `extern "C"`
//! face of [`crate::embed::Image`], declared byte-for-byte in
//! `include/tebako/fs/embed.h`.
//!
//! Where the `tebako_fs_*` family (c_api.rs) speaks a process-global
//! mount table, this family gives each opened image its own handle:
//! open from a file path, from memory, or through a consumer-supplied
//! lazy range-fetch callback; `stat`, `pread`, `readdir`; close. Many
//! handles may be open at once, and every read entry takes the handle
//! by value and is safe to call concurrently from any thread while the
//! image is open.
//!
//! Every export validates arguments (NULL → EINVAL), stores the errno
//! on the thread-local errno channel (`tebako_get_errno`) AND the
//! human-readable named failure on the thread-local last-error string
//! (`tebako_img_last_error`), and returns `0` (or a byte count) on
//! success / `-1` on failure.

use std::cell::RefCell;
use std::ffi::{c_char, c_int, c_void, CStr, CString};

use crate::embed::Image;
use crate::errno::set_errno;
use crate::source::{ByteSource, SourceError};

/// The consumer's lazy range-fetch callback: fill `buf[0..len]` with
/// the image bytes at `[offset, offset + len)` and return the number of
/// bytes written (short ONLY at end of image), or a negative value on
/// failure. The library may call it from any thread while the image is
/// open.
pub type TebakoImgFetchFn =
    Option<unsafe extern "C" fn(userdata: *mut c_void, offset: u64, len: u64, buf: *mut u8) -> i64>;

/// The consumer's directory-entry callback, called once per child.
pub type TebakoImgDirFn =
    Option<unsafe extern "C" fn(userdata: *mut c_void, name: *const c_char, is_dir: c_int)>;

/// `struct tebako_img_stat` (embed.h): the metadata of one in-image
/// path. `kind` is one of the `TEBAKO_IMG_KIND_*` constants.
#[repr(C)]
pub struct TebakoImgStat {
    /// `TEBAKO_IMG_KIND_*`.
    pub kind: u32,
    /// Permission bits (e.g. `0o644`).
    pub perms: u32,
    /// File size in bytes (0 for directories).
    pub size: u64,
    /// Modification time, seconds since the epoch.
    pub mtime: i64,
}

/// The embedding ABI version (== `TEBAKO_IMG_ABI_VERSION` in embed.h).
pub const TEBAKO_IMG_ABI_VERSION: u32 = 1;

/// The `TEBAKO_IMG_KIND_*` constants (embed.h is the single authority;
/// the layout test in `tests/embed_header.rs` keeps the two in
/// lockstep).
pub const TEBAKO_IMG_KIND_FILE: u32 = 1;
/// Directory.
pub const TEBAKO_IMG_KIND_DIR: u32 = 2;
/// Symbolic link.
pub const TEBAKO_IMG_KIND_SYMLINK: u32 = 3;
/// Anything else.
pub const TEBAKO_IMG_KIND_OTHER: u32 = 4;

const _: () = {
    assert!(std::mem::size_of::<TebakoImgStat>() == 24);
    assert!(std::mem::offset_of!(TebakoImgStat, kind) == 0);
    assert!(std::mem::offset_of!(TebakoImgStat, perms) == 4);
    assert!(std::mem::offset_of!(TebakoImgStat, size) == 8);
    assert!(std::mem::offset_of!(TebakoImgStat, mtime) == 16);
};

thread_local! {
    /// The thread's last named failure (empty after a successful call).
    static LAST_ERROR: RefCell<CString> = RefCell::new(CString::new("").expect("empty CString"));
}

/// Replace the thread's last-error string (interior NULs become spaces —
/// the message is always a valid C string).
fn set_last_error(message: &str) {
    let sanitized = message.replace('\0', " ");
    LAST_ERROR.with(|cell| {
        *cell.borrow_mut() = CString::new(sanitized).unwrap_or_else(|_| {
            CString::new("the failure message could not be rendered").expect("static string")
        });
    });
}

fn clear_last_error() {
    set_last_error("");
}

/// Record a failure: errno channel + last-error string; answers -1.
fn fail(errno: i32, message: &str) -> c_int {
    set_errno(errno);
    set_last_error(message);
    -1
}

/// Record a success: errno 0, last-error cleared; answers `value`.
fn ok(value: c_int) -> c_int {
    set_errno(0);
    clear_last_error();
    value
}

/// Convert a borrowed C string argument to `&str` (EINVAL on NULL or
/// non-UTF-8).
///
/// # Safety
/// `ptr` must be NULL or point to a valid NUL-terminated string that
/// outlives the call.
unsafe fn path_arg<'a>(ptr: *const c_char, op: &str) -> Result<&'a str, c_int> {
    if ptr.is_null() {
        return Err(fail(
            libc::EINVAL,
            &format!("{op}: the path argument is NULL"),
        ));
    }
    // SAFETY: per the caller contract above.
    let cstr = unsafe { CStr::from_ptr(ptr) };
    cstr.to_str().map_err(|_| {
        fail(
            libc::EINVAL,
            &format!("{op}: the path argument is not valid UTF-8"),
        )
    })
}

/// The image handle (`tebako_img *` in embed.h), NULL-checked.
///
/// # Safety
/// `img` must be NULL or a handle returned by a `tebako_img_open_*`
/// call that is not yet closed.
unsafe fn image_ref<'a>(img: *mut Image, op: &str) -> Result<&'a Image, c_int> {
    if img.is_null() {
        return Err(fail(
            libc::EINVAL,
            &format!("{op}: the image handle is NULL"),
        ));
    }
    // SAFETY: per the caller contract above.
    Ok(unsafe { &*img })
}

/// A [`ByteSource`] over the consumer's C fetch callback and opaque
/// userdata.
struct CFetch {
    fetch: unsafe extern "C" fn(userdata: *mut c_void, offset: u64, len: u64, buf: *mut u8) -> i64,
    userdata: *mut c_void,
    len: Option<u64>,
}

// SAFETY: embed.h's callback contract requires the consumer to keep the
// callback and its userdata usable from any thread while the image is
// open — the same obligation `ByteSource: Send + Sync` expresses.
unsafe impl Send for CFetch {}
// SAFETY: as above.
unsafe impl Sync for CFetch {}

impl ByteSource for CFetch {
    fn read_at(&self, offset: u64, len: usize) -> Result<Vec<u8>, SourceError> {
        let mut buf = vec![0u8; len];
        // SAFETY: `buf` is writable for `len` bytes; the callback's
        // contract fills at most `len` bytes and answers the count (or a
        // negative value on failure).
        let n = unsafe { (self.fetch)(self.userdata, offset, len as u64, buf.as_mut_ptr()) };
        if n < 0 {
            return Err(SourceError::fetch(format!(
                "the consumer's range fetch of {len} bytes at offset {offset} failed (callback answered {n})"
            )));
        }
        let n = n as usize;
        if n > len {
            return Err(SourceError::fetch(format!(
                "the consumer's range fetch of {len} bytes at offset {offset} answered {n} bytes"
            )));
        }
        buf.truncate(n);
        Ok(buf)
    }

    fn len(&self) -> Option<u64> {
        self.len
    }
}

// ===================================================================
// Lifecycle
// ===================================================================

/// `tebako_img_open_file`: open a local image file (format
/// auto-detected), read-only. On success `*out` holds the handle the
/// caller closes with `tebako_img_close`.
///
/// # Safety
/// `path` must be a valid C string; `out` must point to a writable
/// `tebako_img *` slot.
#[no_mangle]
pub unsafe extern "C" fn tebako_img_open_file(path: *const c_char, out: *mut *mut Image) -> c_int {
    const OP: &str = "tebako_img_open_file";
    if out.is_null() {
        return fail(libc::EINVAL, &format!("{OP}: the out parameter is NULL"));
    }
    // SAFETY: out was NULL-checked above.
    unsafe { *out = std::ptr::null_mut() };
    let path = match unsafe { path_arg(path, OP) } {
        Ok(p) => p,
        Err(rc) => return rc,
    };
    match Image::open(path) {
        Ok(image) => {
            let handle = Box::into_raw(Box::new(image));
            // SAFETY: out is a valid writable slot.
            unsafe { *out = handle };
            ok(0)
        }
        Err(e) => fail(e.errno, &format!("{OP}: {e}")),
    }
}

/// `tebako_img_open_memory`: open an image held in memory. The bytes
/// are copied; the caller's buffer may be released after the call
/// returns.
///
/// # Safety
/// `data` must point to `size` readable bytes; `out` must point to a
/// writable `tebako_img *` slot.
#[no_mangle]
pub unsafe extern "C" fn tebako_img_open_memory(
    data: *const c_void,
    size: usize,
    out: *mut *mut Image,
) -> c_int {
    const OP: &str = "tebako_img_open_memory";
    if out.is_null() {
        return fail(libc::EINVAL, &format!("{OP}: the out parameter is NULL"));
    }
    // SAFETY: out was NULL-checked above.
    unsafe { *out = std::ptr::null_mut() };
    if data.is_null() || size == 0 {
        return fail(
            libc::EINVAL,
            &format!("{OP}: the data buffer is NULL or empty"),
        );
    }
    // SAFETY: the caller guarantees data/size validity; open_bytes copies.
    let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size) };
    match Image::open_bytes(bytes) {
        Ok(image) => {
            // SAFETY: out is a valid writable slot.
            unsafe { *out = Box::into_raw(Box::new(image)) };
            ok(0)
        }
        Err(e) => fail(e.errno, &format!("{OP}: {e}")),
    }
}

/// `tebako_img_open_lazy`: open an image through the caller's lazy
/// range-fetch callback — only the manifest prefix is fetched at open,
/// slab payload bytes on demand at read time. `size_bytes` is the
/// image's total byte length (0 = unknown). On a build without the
/// `backend-remote` feature this fails with the named ENOTSUP.
///
/// # Safety
/// `fetch` must be a valid function pointer whose callback contract
/// (embed.h) holds for the lifetime of the image; `out` must point to a
/// writable `tebako_img *` slot.
#[no_mangle]
pub unsafe extern "C" fn tebako_img_open_lazy(
    fetch: TebakoImgFetchFn,
    userdata: *mut c_void,
    size_bytes: u64,
    out: *mut *mut Image,
) -> c_int {
    const OP: &str = "tebako_img_open_lazy";
    if out.is_null() {
        return fail(libc::EINVAL, &format!("{OP}: the out parameter is NULL"));
    }
    // SAFETY: out was NULL-checked above.
    unsafe { *out = std::ptr::null_mut() };
    let Some(fetch) = fetch else {
        return fail(libc::EINVAL, &format!("{OP}: the fetch callback is NULL"));
    };
    let source = CFetch {
        fetch,
        userdata,
        len: if size_bytes == 0 {
            None
        } else {
            Some(size_bytes)
        },
    };
    match Image::open_source(std::sync::Arc::new(source)) {
        Ok(image) => {
            // SAFETY: out is a valid writable slot.
            unsafe { *out = Box::into_raw(Box::new(image)) };
            ok(0)
        }
        Err(e) => fail(e.errno, &format!("{OP}: {e}")),
    }
}

/// `tebako_img_close`: close an image handle. NULL is EINVAL.
///
/// # Safety
/// `img` must be NULL or a handle from a `tebako_img_open_*` call that
/// has not been closed yet; the handle is invalid after this call.
#[no_mangle]
pub unsafe extern "C" fn tebako_img_close(img: *mut Image) -> c_int {
    if img.is_null() {
        return fail(libc::EINVAL, "tebako_img_close: the image handle is NULL");
    }
    // SAFETY: per the caller contract above; the Box was leaked by
    // Box::into_raw in the open family.
    drop(unsafe { Box::from_raw(img) });
    ok(0)
}

// ===================================================================
// Metadata and reads
// ===================================================================

/// `tebako_img_stat`: metadata of an in-image path (a symlink entry
/// reports itself).
///
/// # Safety
/// `img` must be an open handle; `path` a valid C string; `st` must
/// point to a writable `struct tebako_img_stat`.
#[no_mangle]
pub unsafe extern "C" fn tebako_img_stat(
    img: *mut Image,
    path: *const c_char,
    st: *mut TebakoImgStat,
) -> c_int {
    const OP: &str = "tebako_img_stat";
    if st.is_null() {
        return fail(libc::EINVAL, &format!("{OP}: the stat output is NULL"));
    }
    let image = match unsafe { image_ref(img, OP) } {
        Ok(i) => i,
        Err(rc) => return rc,
    };
    let path = match unsafe { path_arg(path, OP) } {
        Ok(p) => p,
        Err(rc) => return rc,
    };
    match image.stat(path) {
        Ok(meta) => {
            let kind = match meta.kind {
                crate::embed::EntryKind::File => TEBAKO_IMG_KIND_FILE,
                crate::embed::EntryKind::Directory => TEBAKO_IMG_KIND_DIR,
                crate::embed::EntryKind::Symlink => TEBAKO_IMG_KIND_SYMLINK,
                crate::embed::EntryKind::Other => TEBAKO_IMG_KIND_OTHER,
            };
            // SAFETY: st was NULL-checked above.
            unsafe {
                *st = TebakoImgStat {
                    kind,
                    perms: meta.perms,
                    size: meta.size,
                    mtime: meta.mtime,
                };
            }
            ok(0)
        }
        Err(e) => fail(e.errno, &format!("{OP}: {e}")),
    }
}

/// `tebako_img_pread`: positioned read — fill `buf[0..len]` with up to
/// `len` bytes of `path` starting at `offset`. Answers the bytes read
/// (0 at end of file, short only at EOF), or -1 on failure.
///
/// # Safety
/// `img` must be an open handle; `path` a valid C string; `buf` must be
/// writable for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn tebako_img_pread(
    img: *mut Image,
    path: *const c_char,
    buf: *mut c_void,
    len: usize,
    offset: u64,
) -> i64 {
    const OP: &str = "tebako_img_pread";
    let image = match unsafe { image_ref(img, OP) } {
        Ok(i) => i,
        Err(rc) => return i64::from(rc),
    };
    let path = match unsafe { path_arg(path, OP) } {
        Ok(p) => p,
        Err(rc) => return i64::from(rc),
    };
    if len == 0 {
        set_errno(0);
        clear_last_error();
        return 0;
    }
    if buf.is_null() {
        return i64::from(fail(libc::EINVAL, &format!("{OP}: the buffer is NULL")));
    }
    // SAFETY: the caller guarantees buf is writable for len bytes.
    let slice = unsafe { std::slice::from_raw_parts_mut(buf.cast::<u8>(), len) };
    match image.read(path, slice, offset) {
        Ok(n) => {
            set_errno(0);
            clear_last_error();
            n as i64
        }
        Err(e) => i64::from(fail(e.errno, &format!("{OP}: {e}"))),
    }
}

/// `tebako_img_readdir`: list a directory's direct children, calling
/// `cb(userdata, name, is_dir)` once per child. `""` or `/` lists the
/// image root. Answers 0 on success, -1 on failure.
///
/// # Safety
/// `img` must be an open handle; `path` a valid C string; `cb` must be
/// a valid function pointer callable with `userdata`.
#[no_mangle]
pub unsafe extern "C" fn tebako_img_readdir(
    img: *mut Image,
    path: *const c_char,
    cb: TebakoImgDirFn,
    userdata: *mut c_void,
) -> c_int {
    const OP: &str = "tebako_img_readdir";
    let image = match unsafe { image_ref(img, OP) } {
        Ok(i) => i,
        Err(rc) => return rc,
    };
    let path = match unsafe { path_arg(path, OP) } {
        Ok(p) => p,
        Err(rc) => return rc,
    };
    let Some(cb) = cb else {
        return fail(
            libc::EINVAL,
            &format!("{OP}: the directory-entry callback is NULL"),
        );
    };
    let entries = match image.read_dir(path) {
        Ok(e) => e,
        Err(e) => return fail(e.errno, &format!("{OP}: {e}")),
    };
    for entry in entries {
        let name = match CString::new(entry.name.as_str()) {
            Ok(n) => n,
            Err(_) => {
                return fail(
                    libc::EINVAL,
                    &format!("{OP} {path}: a directory entry name contains a NUL byte"),
                )
            }
        };
        // SAFETY: `cb` is a valid function pointer per the caller
        // contract; `name` outlives the call.
        unsafe { cb(userdata, name.as_ptr(), c_int::from(entry.is_dir)) };
    }
    ok(0)
}

/// `tebako_img_last_error`: the named failure message of the last
/// `tebako_img_*` call on THIS thread (empty string after a successful
/// call). The pointer stays valid until the next `tebako_img_*` call on
/// the same thread; the consumer never frees it.
///
/// # Safety
/// No pointers are taken; the returned pointer is library-owned.
#[no_mangle]
pub unsafe extern "C" fn tebako_img_last_error() -> *const c_char {
    LAST_ERROR.with(|cell| cell.borrow().as_ptr())
}

/// `tebako_img_abi_version`: the embedding ABI version (==
/// `TEBAKO_IMG_ABI_VERSION` in embed.h).
///
/// # Safety
/// Process-global constant; no pointers are taken.
#[no_mangle]
pub unsafe extern "C" fn tebako_img_abi_version() -> c_int {
    TEBAKO_IMG_ABI_VERSION as c_int
}

/// The named message the embed ABI's error text is built from — kept
/// here so the Rust and C views of an errno never diverge.
#[cfg(all(test, feature = "backend-zip"))]
pub(crate) fn error_text(errno: i32) -> &'static str {
    crate::errno::strerror_text(errno)
}

// The fixture is a ZIP image: without the pure-Rust zip reader compiled
// in (tfs's `--no-default-features` build — the zero-C default, spec 20
// §5) the open must fail, so these tests ride the `backend-zip` feature.
#[cfg(all(test, feature = "backend-zip"))]
mod tests {
    use super::*;
    use crate::embed::EntryKind;

    fn write_fixture(dir: &std::path::Path) -> std::path::PathBuf {
        let path = dir.join("fixture.zip");
        let file = std::fs::File::create(&path).expect("create fixture");
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file("hello.txt", zip::write::SimpleFileOptions::default())
            .expect("start_file");
        std::io::Write::write_all(&mut zip, b"hello from the image").expect("write");
        zip.finish().expect("finish");
        path
    }

    #[test]
    fn open_stat_pread_readdir_close_roundtrip() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = write_fixture(tmp.path());
        let c_path = CString::new(path.to_str().expect("utf8 path")).expect("cstring");
        let mut img: *mut Image = std::ptr::null_mut();
        // SAFETY: valid C string + writable out slot.
        assert_eq!(
            unsafe { tebako_img_open_file(c_path.as_ptr(), &mut img) },
            0
        );
        assert!(!img.is_null());

        let name = CString::new("hello.txt").expect("cstring");
        let mut st = TebakoImgStat {
            kind: 0,
            perms: 0,
            size: 0,
            mtime: 0,
        };
        // SAFETY: open handle, valid C string, writable stat.
        assert_eq!(unsafe { tebako_img_stat(img, name.as_ptr(), &mut st) }, 0);
        assert_eq!(st.kind, TEBAKO_IMG_KIND_FILE);
        assert_eq!(st.size, 20);

        let mut buf = [0u8; 5];
        // SAFETY: open handle, valid C string, writable buffer.
        let n = unsafe { tebako_img_pread(img, name.as_ptr(), buf.as_mut_ptr().cast(), 5, 6) };
        assert_eq!(n, 5);
        assert_eq!(&buf, b"from ");

        extern "C" fn collect(userdata: *mut c_void, name: *const c_char, is_dir: c_int) {
            // SAFETY: the test hands a &mut Vec<String> as userdata.
            let names = unsafe { &mut *userdata.cast::<Vec<String>>() };
            // SAFETY: the library passes a valid NUL-terminated name.
            let name = unsafe { CStr::from_ptr(name) }
                .to_string_lossy()
                .into_owned();
            if is_dir != 0 {
                names.push(format!("{name}/"));
            } else {
                names.push(name);
            }
        }
        let mut names: Vec<String> = Vec::new();
        let root = CString::new("/").expect("cstring");
        // SAFETY: open handle, valid C string, valid callback.
        assert_eq!(
            unsafe {
                tebako_img_readdir(
                    img,
                    root.as_ptr(),
                    Some(collect),
                    (&mut names as *mut Vec<String>).cast(),
                )
            },
            0
        );
        assert_eq!(names, vec!["hello.txt".to_string()]);

        // A missing path is the named failure, never a fake zero.
        let missing = CString::new("nope.txt").expect("cstring");
        // SAFETY: open handle, valid C string, writable stat.
        assert_eq!(
            unsafe { tebako_img_stat(img, missing.as_ptr(), &mut st) },
            -1
        );
        assert_eq!(crate::errno::get_errno(), libc::ENOENT);
        // SAFETY: the returned pointer is library-owned and NUL-terminated.
        let message = unsafe { CStr::from_ptr(tebako_img_last_error()) }
            .to_string_lossy()
            .into_owned();
        assert!(message.contains("nope.txt"), "{message}");
        assert!(message.contains("No such file"), "{message}");

        // The stat wrapper's kind mapping matches the Rust API's.
        let meta = crate::embed::Image::open(&path)
            .expect("reopen")
            .stat("hello.txt")
            .expect("stat");
        assert_eq!(meta.kind, EntryKind::File);

        // SAFETY: open handle, closed exactly once.
        assert_eq!(unsafe { tebako_img_close(img) }, 0);
    }

    #[test]
    fn null_arguments_are_the_named_einval() {
        // SAFETY: NULL arguments are exactly what is under test.
        assert_eq!(
            unsafe { tebako_img_open_file(std::ptr::null(), std::ptr::null_mut()) },
            -1
        );
        assert_eq!(crate::errno::get_errno(), libc::EINVAL);
        // SAFETY: NULL handle.
        assert_eq!(unsafe { tebako_img_close(std::ptr::null_mut()) }, -1);
        assert_eq!(crate::errno::get_errno(), libc::EINVAL);
    }

    #[test]
    fn cfetch_enforces_the_callback_contract() {
        unsafe extern "C" fn over_serving(
            _userdata: *mut c_void,
            _offset: u64,
            len: u64,
            _buf: *mut u8,
        ) -> i64 {
            len as i64 + 1
        }
        let source = CFetch {
            fetch: over_serving,
            userdata: std::ptr::null_mut(),
            len: None,
        };
        let err = source.read_at(0, 4).expect_err("over-serve is refused");
        assert_eq!(err.kind, crate::source::SourceErrorKind::Fetch);
        assert_eq!(error_text(libc::ENOENT), "No such file or directory");
    }
}
