//! The POSIX map tier (spec 20 §10.3): a read-only `mmap` of a VFS file
//! served straight from the mounted image file when the image carries a
//! page-aligned extent for it (a [`crate::backend::MapExtent`]).
//!
//! The tier is an OPTIMIZATION with a named fallback: every call site
//! asks [`crate::Backend::map_extent`] first, and `None` means the
//! caller keeps the read-and-fill (materialize) path — no index, no
//! aligned extent, inlined or compressed content, or a transform
//! stacked above the image (the COW overlay, the ENC transform). The
//! mapping is `MAP_PRIVATE` + `PROT_READ` over the image file: a write
//! by the consumer lands in a private page, never in the image, matching
//! the read-only mount mode; the image file's bytes are read-only
//! store artifacts (spec 05).
//!
//! Windows keeps the materialize tier (spec 43 §2's honesty rule): this
//! module compiles on `unix` only, and the C ABI answers `ENOTSUP` for
//! the map-tier query elsewhere.

#[cfg(unix)]
mod imp {
    use std::os::unix::io::AsRawFd;

    /// A live read-only mapping of `len` bytes of the image file at
    /// `offset` (4 KiB aligned). Dropping unmaps it.
    #[derive(Debug)]
    pub struct MappedRegion {
        ptr: *mut libc::c_void,
        len: usize,
    }

    // The mapping is read-only, immutable and process-shared memory the
    // kernel owns; sharing the handle across threads is the POSIX
    // contract of mmap(2).
    unsafe impl Send for MappedRegion {}
    unsafe impl Sync for MappedRegion {}

    /// Map `[offset, offset + len)` of `path` read-only, privately.
    ///
    /// Fails `EINVAL` when `len` is zero or `offset` is not a multiple
    /// of the OS page size, `ENOENT`/`EACCES`/… when the file cannot be
    /// opened (the open's raw errno), or the kernel's errno when the
    /// mapping is refused.
    pub fn map_region(path: &str, offset: u64, len: u64) -> Result<MappedRegion, i32> {
        if len == 0 {
            return Err(libc::EINVAL);
        }
        let page = page_size();
        if !offset.is_multiple_of(page) {
            return Err(libc::EINVAL);
        }
        let len = usize::try_from(len).map_err(|_| libc::EINVAL)?;
        let file = std::fs::File::open(path).map_err(|e| e.raw_os_error().unwrap_or(libc::EIO))?;
        // SAFETY: a fresh read-only mapping of a live fd; the fd may be
        // closed immediately after mmap(2) — the mapping keeps the file
        // alive. The kernel answers MAP_FAILED on refusal and sets
        // errno.
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_PRIVATE,
                file.as_raw_fd(),
                offset as libc::off_t,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error()
                .raw_os_error()
                .unwrap_or(libc::EIO));
        }
        Ok(MappedRegion { ptr, len })
    }

    /// The OS page size (mmap's offset alignment unit).
    pub fn page_size() -> u64 {
        // SAFETY: sysconf(_SC_PAGESIZE) is a pure query.
        let v = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if v <= 0 {
            4096
        } else {
            v as u64
        }
    }

    impl MappedRegion {
        /// The mapped bytes.
        pub fn bytes(&self) -> &[u8] {
            // SAFETY: the mapping is live for `self`'s lifetime and
            // covers exactly `len` readable bytes.
            unsafe { std::slice::from_raw_parts(self.ptr.cast::<u8>(), self.len) }
        }

        /// The mapping's byte length.
        pub fn len(&self) -> usize {
            self.len
        }

        /// Always false: a mapping of zero bytes is refused.
        pub fn is_empty(&self) -> bool {
            self.len == 0
        }
    }

    impl Drop for MappedRegion {
        fn drop(&mut self) {
            // SAFETY: ptr/len name the live mapping this value created.
            unsafe {
                libc::munmap(self.ptr, self.len);
            }
        }
    }
}

#[cfg(unix)]
pub use imp::{map_region, page_size, MappedRegion};

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_mapped_region_serves_the_file_bytes_at_a_page_aligned_offset() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("image.bin");
        let page = page_size() as usize;
        let mut data = vec![0u8; page * 3];
        for (i, b) in data.iter_mut().enumerate() {
            *b = (i % 251) as u8;
        }
        std::fs::write(&path, &data).unwrap();
        let mapped = map_region(&path.to_string_lossy(), page as u64, (page * 2) as u64).unwrap();
        assert_eq!(mapped.bytes(), &data[page..page * 3]);
        assert_eq!(mapped.len(), page * 2);
        assert!(!mapped.is_empty());

        // Refusals: unaligned offset, empty length, missing file.
        assert_eq!(
            map_region(&path.to_string_lossy(), 1, 16).unwrap_err(),
            libc::EINVAL
        );
        assert_eq!(
            map_region(&path.to_string_lossy(), 0, 0).unwrap_err(),
            libc::EINVAL
        );
        assert_eq!(
            map_region(&tmp.path().join("nope").to_string_lossy(), 0, 16).unwrap_err(),
            libc::ENOENT
        );
    }
}
