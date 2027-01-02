//! The embedding surface (spec 11 §8): open ONE `.tfs` image in-process
//! and read it — local file, memory, or a lazy range source — without
//! the process-global mount table the `tebako_fs_*` C ABI speaks.
//!
//! This is the stable Rust face of libtfs-rs. Every method routes to the
//! same format backends the runtime mounts (ZIP, tar, DwarFS, SquashFS,
//! LimniFS — selected by the same magic sniff), so an embedding consumer
//! sees byte-identical answers to a mounted image, at the cost of no
//! global state: many [`Image`] values may be open at once and every read
//! method takes `&self`.
//!
//! ## Contract
//!
//! - **Read-only.** The format backends never write (spec 00 invariant
//!   5); an [`Image`] is a read-only tree for its whole life.
//! - **Transforms via the Rust layer.** COW overlays and ENC
//!   decryption stack ABOVE the format backend (spec 11 §4, spec 39 §2).
//!   [`Image::open_cow`] stacks the COW composite; the general seam is
//!   [`Image::into_backend`] → wrap with `CowBackend` / `EncBackend`
//!   (the `enc` cargo feature) → [`Image::from_backend`].
//! - **Lazy reads.** [`Image::open_source`] and [`Image::open_with_fetch`]
//!   hand the byte layer a [`ByteSource`] (spec 39 §2's remote-range
//!   mount-source kind). The LimniFS backend fetches the manifest prefix
//!   at open and slab payload bytes on demand at `pread` time; a build
//!   without the `backend-remote` cargo feature answers the named
//!   `ENOTSUP` (spec 39 §2's compiled-out rule).
//! - **Paths.** In-image paths are `/`-separated and relative to the
//!   image root; a leading `/` is accepted and ignored, and `""` or `/`
//!   is the root directory. `..` is not resolved (no such entry).
//! - **Errors.** Every failure is an [`EmbedError`] carrying the
//!   operation, the path, and the errno the VFS layer answered.
//!
//! ```no_run
//! use tfs::embed::Image;
//!
//! # let dir = tempfile::tempdir().unwrap();
//! # std::fs::write(dir.path().join("hello.txt"), b"hi").unwrap();
//! # let zip_path = dir.path().join("img.zip");
//! # {
//! #     let f = std::fs::File::create(&zip_path).unwrap();
//! #     let mut z = zip::ZipWriter::new(f);
//! #     z.start_file("hello.txt", zip::write::SimpleFileOptions::default()).unwrap();
//! #     std::io::Write::write_all(&mut z, b"hi").unwrap();
//! #     z.finish().unwrap();
//! # }
//! let image = Image::open(&zip_path)?;
//! let st = image.stat("hello.txt")?;
//! assert_eq!(st.size, 2);
//! let mut buf = [0u8; 2];
//! image.read("hello.txt", &mut buf, 0)?;
//! assert_eq!(&buf, b"hi");
//! # Ok::<(), tfs::embed::EmbedError>(())
//! ```

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use crate::backend::{Backend, EntryType, RawStat};
use crate::context::Mount;
use crate::errno::strerror_text;
use crate::mount::{self, MountMode, Overlay};
use crate::source::{ByteSource, SourceError};

/// Entry kind of an in-image path (the stable mirror of the backend's
/// `EntryType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// Regular file.
    File,
    /// Directory.
    Directory,
    /// Symbolic link.
    Symlink,
    /// Anything else (device, fifo, socket, unknown).
    Other,
}

impl From<EntryType> for EntryKind {
    fn from(t: EntryType) -> EntryKind {
        match t {
            EntryType::File => EntryKind::File,
            EntryType::Directory => EntryKind::Directory,
            EntryType::Symlink => EntryKind::Symlink,
            EntryType::Other => EntryKind::Other,
        }
    }
}

/// Metadata of one in-image path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageStat {
    /// Entry kind.
    pub kind: EntryKind,
    /// Permission bits (e.g. `0o644`).
    pub perms: u32,
    /// File size in bytes (0 for directories).
    pub size: u64,
    /// Modification time, seconds since the epoch.
    pub mtime: i64,
}

impl From<RawStat> for ImageStat {
    fn from(raw: RawStat) -> ImageStat {
        ImageStat {
            kind: raw.entry_type.into(),
            perms: raw.perms,
            size: u64::try_from(raw.size).unwrap_or(0),
            mtime: raw.mtime,
        }
    }
}

/// One directory entry: a direct child of a listed directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageEntry {
    /// Entry name (never `.` or `..`).
    pub name: String,
    /// True for a directory.
    pub is_dir: bool,
}

/// A named embedding failure: which operation, on which path, and the
/// errno the VFS layer answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbedError {
    /// The operation that failed (`open`, `open_source`, `stat`,
    /// `pread`, `read_dir`, `read_link`).
    pub op: &'static str,
    /// The path the failure is about (empty for an image-level failure).
    pub path: String,
    /// The errno (POSIX spelling) the VFS layer answered.
    pub errno: i32,
}

impl EmbedError {
    fn new(op: &'static str, path: &str, errno: i32) -> EmbedError {
        EmbedError {
            op,
            path: path.to_string(),
            errno,
        }
    }
}

impl fmt::Display for EmbedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = strerror_text(self.errno);
        if self.path.is_empty() {
            write!(f, "{}: {message} (errno {})", self.op, self.errno)
        } else {
            write!(
                f,
                "{} {}: {message} (errno {})",
                self.op, self.path, self.errno
            )
        }
    }
}

impl std::error::Error for EmbedError {}

/// Normalize an in-image path to the backend convention: `/`-separated,
/// no leading or trailing slash, `""` for the root directory.
fn vfs_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(segment);
    }
    out
}

/// A [`ByteSource`] over a plain range-fetch closure: the lazy embedding
/// seam (spec 39 §2's remote-range mount-source kind, caller-supplied).
///
/// The closure returns the bytes at `[offset, offset + len)` — up to
/// `len` bytes, short ONLY at end of image (the [`ByteSource`] contract:
/// deterministic, never more than `len`). Its error type is anything
/// that displays; a failure surfaces as the named fetch error (errno
/// EIO on the touching read, spec 39 §6).
pub struct FetchSource<F> {
    fetch: F,
    len: Option<u64>,
}

impl<F> FetchSource<F> {
    /// Wrap a range-fetch closure; `len` is the image's total byte
    /// length when known (`None` = unknown).
    pub fn new(fetch: F, len: Option<u64>) -> FetchSource<F> {
        FetchSource { fetch, len }
    }
}

impl<F, E> ByteSource for FetchSource<F>
where
    F: Fn(u64, usize) -> Result<Vec<u8>, E> + Send + Sync,
    E: fmt::Display,
{
    fn read_at(&self, offset: u64, len: usize) -> Result<Vec<u8>, SourceError> {
        let bytes = (self.fetch)(offset, len).map_err(|e| {
            SourceError::fetch(format!(
                "the range fetch of {len} bytes at offset {offset} failed: {e}"
            ))
        })?;
        if bytes.len() > len {
            return Err(SourceError::fetch(format!(
                "the range fetch of {len} bytes at offset {offset} returned {} bytes",
                bytes.len()
            )));
        }
        Ok(bytes)
    }

    fn len(&self) -> Option<u64> {
        self.len
    }
}

/// One opened image: a read-only in-image tree.
///
/// `Image` is `Send + Sync`; every read method takes `&self`, so an
/// image may be shared across threads as-is.
pub struct Image {
    backend: Box<dyn Backend>,
    mode: MountMode,
}

impl Image {
    fn from_mount(mount: Mount) -> Image {
        Image {
            backend: mount.backend,
            mode: mount.mode,
        }
    }

    /// Open a local image file (format auto-detected: ZIP, tar / tar.gz /
    /// tar.zst, DwarFS, SquashFS, LimniFS). Read-only.
    pub fn open(path: impl AsRef<Path>) -> Result<Image, EmbedError> {
        let path_str = path.as_ref().to_str().ok_or_else(|| {
            let p = path.as_ref().to_string_lossy().into_owned();
            EmbedError::new("open", &p, libc::EINVAL)
        })?;
        mount::build_from_file(path_str, "/")
            .map(Image::from_mount)
            .map_err(|e| EmbedError::new("open", path_str, e))
    }

    /// Open a local image file with the COW composite stacked over it
    /// (spec 11 §4): reads fall through to the overlay store first, the
    /// image bytes are never touched. The overlay directory is created
    /// when missing. This is the Rust-layer transform seam; a plain
    /// embedder wants [`Image::open`].
    pub fn open_cow(
        path: impl AsRef<Path>,
        overlay_dir: impl AsRef<Path>,
    ) -> Result<Image, EmbedError> {
        let path_str = path.as_ref().to_str().ok_or_else(|| {
            let p = path.as_ref().to_string_lossy().into_owned();
            EmbedError::new("open_cow", &p, libc::EINVAL)
        })?;
        let overlay_dir = overlay_dir.as_ref().to_str().ok_or_else(|| {
            let p = overlay_dir.as_ref().to_string_lossy().into_owned();
            EmbedError::new("open_cow", &p, libc::EINVAL)
        })?;
        let overlay = Overlay::new(overlay_dir);
        mount::build_from_file_with_mode(path_str, "/", MountMode::Cow, Some(&overlay))
            .map(Image::from_mount)
            .map_err(|e| EmbedError::new("open_cow", path_str, e))
    }

    /// Open an image held in memory (the bytes are copied, mirroring the
    /// C ABI's `tebako_fs_init`).
    pub fn open_bytes(bytes: &[u8]) -> Result<Image, EmbedError> {
        mount::build_from_memory(bytes, "/")
            .map(Image::from_mount)
            .map_err(|e| EmbedError::new("open_bytes", "", e))
    }

    /// Open an image through a lazy byte source (spec 39 §2's
    /// remote-range mount-source kind): only the manifest prefix is
    /// fetched at open, and slab payload bytes on demand at read time.
    ///
    /// On a build without the `backend-remote` cargo feature this is
    /// the named `ENOTSUP` — never a silent whole-image download.
    pub fn open_source(source: Arc<dyn ByteSource>) -> Result<Image, EmbedError> {
        #[cfg(feature = "backend-remote")]
        let result: Result<Mount, i32> = mount::build_from_source(source, "/");
        #[cfg(not(feature = "backend-remote"))]
        let result: Result<Mount, i32> = {
            let _ = source;
            Err(libc::ENOTSUP)
        };
        result
            .map(Image::from_mount)
            .map_err(|e| EmbedError::new("open_source", "", e))
    }

    /// [`Image::open_source`] over a plain range-fetch closure:
    /// `fetch(offset, len)` returns the image bytes at `[offset,
    /// offset + len)` (short only at end of image). `len` is the image's
    /// total byte length when known. This is the [`ByteSource`] trait's
    /// `Fn(offset, len) -> Result<Vec<u8>, E>` spelling.
    pub fn open_with_fetch<F, E>(fetch: F, len: Option<u64>) -> Result<Image, EmbedError>
    where
        F: Fn(u64, usize) -> Result<Vec<u8>, E> + Send + Sync + 'static,
        E: fmt::Display + 'static,
    {
        Image::open_source(Arc::new(FetchSource::new(fetch, len)))
    }

    /// Wrap an already-built backend (the transform seam: stack
    /// `tfs::CowBackend` or, under the `enc` feature,
    /// `tfs::EncBackend` over [`Image::into_backend`]).
    pub fn from_backend(backend: Box<dyn Backend>) -> Image {
        Image {
            backend,
            mode: MountMode::ReadOnly,
        }
    }

    /// The underlying backend, for stacking a Rust-layer transform over
    /// the image (`CowBackend`, `EncBackend`).
    pub fn into_backend(self) -> Box<dyn Backend> {
        self.backend
    }

    /// The format backend's name (e.g. `LimniFS`, `ZIP`, `tar`).
    pub fn format(&self) -> String {
        self.backend.name().to_string_lossy().into_owned()
    }

    /// How the image was opened ([`MountMode::ReadOnly`] unless the COW
    /// composite was stacked).
    pub fn mode(&self) -> MountMode {
        self.mode
    }

    /// Image-level metadata as JSON, for backends that expose it
    /// (LimniFS); `None` otherwise.
    pub fn image_info_json(&self) -> Option<String> {
        self.backend.image_info_json()
    }

    /// Stat an in-image path (a symlink entry reports itself:
    /// `EntryKind::Symlink`, like `lstat`).
    pub fn stat(&self, path: &str) -> Result<ImageStat, EmbedError> {
        let rel = vfs_path(path);
        self.backend
            .stat(&rel)
            .map(ImageStat::from)
            .map_err(|e| EmbedError::new("stat", path, e))
    }

    /// Positioned read (`pread`): fill `buf` with up to `buf.len()` bytes
    /// of `path` starting at `offset`. Returns the bytes read (0 at end
    /// of file, short only at EOF).
    pub fn read(&self, path: &str, buf: &mut [u8], offset: u64) -> Result<usize, EmbedError> {
        let rel = vfs_path(path);
        self.backend
            .pread(&rel, buf, offset)
            .map_err(|e| EmbedError::new("pread", path, e))
    }

    /// Positioned read into a fresh buffer: up to `len` bytes of `path`
    /// at `offset`, clamped to the file's end (short or empty only at
    /// EOF).
    pub fn read_at(&self, path: &str, offset: u64, len: usize) -> Result<Vec<u8>, EmbedError> {
        let rel = vfs_path(path);
        let mut out = Vec::with_capacity(len.min(1 << 20));
        let mut buf = vec![0u8; len.min(64 * 1024)];
        while out.len() < len {
            let want = (len - out.len()).min(buf.len());
            let n = self
                .backend
                .pread(&rel, &mut buf[..want], offset + out.len() as u64)
                .map_err(|e| EmbedError::new("pread", path, e))?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
        }
        Ok(out)
    }

    /// The whole content of an in-image file, as a `Vec<u8>`.
    pub fn read_to_vec(&self, path: &str) -> Result<Vec<u8>, EmbedError> {
        let size = self.stat(path)?;
        if size.kind != EntryKind::File {
            let errno = if size.kind == EntryKind::Directory {
                libc::EISDIR
            } else {
                libc::EINVAL
            };
            return Err(EmbedError::new("read_to_vec", path, errno));
        }
        let mut out = Vec::with_capacity(size.size.min(16 << 20) as usize);
        let mut buf = vec![0u8; 64 * 1024];
        let rel = vfs_path(path);
        let mut offset: u64 = 0;
        loop {
            let n = self
                .backend
                .pread(&rel, &mut buf, offset)
                .map_err(|e| EmbedError::new("pread", path, e))?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
            offset += n as u64;
        }
        Ok(out)
    }

    /// Read a symlink's stored target (the backend default: `ENOTSUP`
    /// when the backend cannot resolve targets).
    pub fn read_link(&self, path: &str) -> Result<String, EmbedError> {
        let rel = vfs_path(path);
        self.backend
            .read_link(&rel)
            .map_err(|e| EmbedError::new("read_link", path, e))
    }

    /// List a directory's direct children (no `.`/`..`), sorted by name.
    /// `""` or `/` lists the image root.
    pub fn read_dir(&self, path: &str) -> Result<Vec<ImageEntry>, EmbedError> {
        let rel = vfs_path(path);
        let mut entries = self
            .backend
            .read_dir(&rel)
            .map_err(|e| EmbedError::new("read_dir", path, e))?;
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(entries
            .into_iter()
            .map(|e| ImageEntry {
                name: e.name,
                is_dir: e.is_dir,
            })
            .collect())
    }

    /// Whether the image holds an entry at `path`.
    pub fn exists(&self, path: &str) -> bool {
        self.backend.stat(&vfs_path(path)).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vfs_path_normalizes_leading_and_trailing_slashes() {
        assert_eq!(vfs_path(""), "");
        assert_eq!(vfs_path("/"), "");
        assert_eq!(vfs_path("/a/b"), "a/b");
        assert_eq!(vfs_path("a/b/"), "a/b");
        assert_eq!(vfs_path("//a//./b"), "a/b");
    }

    /// The closure adapter enforces the ByteSource contract: a closure
    /// that over-serves its request is the named fetch error, never a
    /// silent over-read.
    #[test]
    fn fetch_source_rejects_an_overlong_answer() {
        let source = FetchSource::new(
            |_off: u64, len: usize| Ok::<Vec<u8>, String>(vec![0u8; len + 1]),
            None,
        );
        let err = source.read_at(0, 4).expect_err("over-serve is refused");
        assert_eq!(err.kind, crate::source::SourceErrorKind::Fetch);
        assert!(err.detail.contains("returned 5 bytes"), "{}", err.detail);
    }

    #[test]
    fn fetch_source_maps_the_closure_error_to_the_named_fetch_class() {
        let source = FetchSource::new(
            |_off: u64, _len: usize| Err::<Vec<u8>, String>("connection reset".to_string()),
            Some(1024),
        );
        let err = source.read_at(64, 8).expect_err("closure failure surfaces");
        assert_eq!(err.kind, crate::source::SourceErrorKind::Fetch);
        assert_eq!(err.errno(), libc::EIO);
        assert!(err.detail.contains("connection reset"), "{}", err.detail);
        assert_eq!(source.len(), Some(1024));
    }
}
