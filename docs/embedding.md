# Embedding libtfs: a `.tfs` image as an in-process library

`tfs` (libtfs-rs) is the TFS engine every tebako loader, driver and shim
links. It is also a standalone **embedding product**: open one `.tfs`
image in-process — local file, memory, or a lazy range source — and
`stat`, `pread` and `read_dir` its tree from Rust or C. Nothing is
extracted, no runtime is started, no system library is required (spec 11
§8).

This guide covers the stable Rust API (`tfs::embed::Image`), the
documented C ABI (`include/tebako/fs/embed.h`), the read-only contract,
the COW/ENC transform seam, and the runnable examples under
`examples/embedding/` and `crates/tfs/examples/`.

## Rust: `tfs::embed::Image`

```rust
use tfs::embed::Image;

fn main() -> Result<(), tfs::embed::EmbedError> {
    let image = Image::open("assets.tfs")?;          // format auto-detected
    let st = image.stat("css/site.css")?;            // EmbedError { op, path, errno }
    assert_eq!(st.size, 1234);

    let mut buf = vec![0u8; 512];
    let n = image.read("css/site.css", &mut buf, 0)?; // pread at offset 0

    let head = image.read_at("css/site.css", 0, 64)?; // up to 64 bytes, clamped to EOF
    let whole = image.read_to_vec("index.html")?;     // the whole file

    for entry in image.read_dir("css")? {             // sorted, no "." / ".."
        println!("{}{}", entry.name, if entry.is_dir { "/" } else { "" });
    }
    Ok(())
}
```

The surface:

| Item | Contract |
|------|----------|
| `Image::open(path)` | local file, read-only; ZIP, tar / tar.gz / tar.zst, DwarFS, SquashFS, LimniFS by magic sniff |
| `Image::open_bytes(&[u8])` | in-memory image (bytes copied) |
| `Image::open_source(Arc<dyn ByteSource>)` | lazy source over the existing `ByteSource` seam (spec 39 §2) |
| `Image::open_with_fetch(fetch, len)` | the same over a plain `Fn(offset, len) -> Result<Vec<u8>, E>` closure (`FetchSource` adapts it) |
| `Image::open_cow(path, overlay_dir)` | COW composite stacked over the image (Rust transform layer) |
| `Image::into_backend()` / `Image::from_backend(b)` | the seam for stacking `CowBackend` / `EncBackend` yourself |
| `stat(path)` | `ImageStat { kind, perms, size, mtime }` — a symlink entry reports itself (like `lstat`) |
| `read(path, buf, offset)` | `pread`: up to `buf.len()` bytes; short only at EOF |
| `read_at(path, offset, len)` | `pread` into a fresh `Vec<u8>`, clamped to EOF |
| `read_to_vec(path)` | the whole file |
| `read_dir(path)` | direct children, sorted by name |
| `read_link(path)` | a symlink's stored target (backends that can resolve links) |
| `exists(path)` | whether an entry is present |
| `format()` / `mode()` / `image_info_json()` | backend name, mount mode, backend metadata (JSON, LimniFS) |

In-image paths are `/`-separated and relative to the image root; a
leading `/` is accepted and ignored, `""` or `/` is the root. `..` is not
resolved.

Every failure is an `EmbedError { op, path, errno }`; its `Display` is
the named message (operation, path, the errno text and the errno
value). `Image` is `Send + Sync` and every read method takes `&self`, so
one image can be shared across threads as-is.

## Lazy reads

LimniFS images are seekable by construction: the manifest prefix resolves
path → inode → drop slices, and `pread` materializes only the drops
intersecting the requested window. Open such an image through a range
source and only the touched byte ranges are fetched:

```rust
use tfs::embed::Image;

// `bytes` is any range-capable view of the image (an HTTP client, an
// object store, an mmap, ...).
let total = bytes.len() as u64;
let image = Image::open_with_fetch(
    move |offset: u64, len: usize| {
        let start = (offset as usize).min(bytes.len());
        let end = (start + len).min(bytes.len());
        Ok::<Vec<u8>, String>(bytes[start..end].to_vec())  // any Display error
    },
    Some(total),
)?;
let page = image.read_at("data/big.bin", 5 * 1024 * 1024, 65536)?;
```

The closure's contract is the `ByteSource` contract (`crates/tfs/src/source.rs`):
return the bytes at `[offset, offset + len)`, short **only** at end of
image, deterministic (the same range always yields the same bytes),
never more than `len` bytes. A failing fetch surfaces as `EIO` on the
touching read (spec 39 §6) — never a zero-fill and never a short serve.

- **LimniFS only.** Every other image format is the named `ENOTSUP` —
  the lazy seam is a reader-side capability of the seekable format
  (spec 39 §2).
- **Compiled-out rule.** A build without the `backend-remote` cargo
  feature answers `ENOTSUP` from `open_source` / `open_with_fetch`;
  there is never a silent whole-image download.
- **Caching.** `open_with_fetch` fetches exactly what the backend asks
  for. If you want a local block cache and digest verification per
  block group, construct the store's `RemoteByteSource` (feature
  `backend-remote`, `source_remote.rs`) over your `RangeFetch`
  transport and hand it to `Image::open_source` — the same source the
  driver uses for runtime env images.

The lazy proof lives in `crates/tfs/tests/embed_lazy.rs`: the fixture
image's touched working set fetches less than a quarter of the image
through the closure, and every read is byte-identical to the
file-mounted backend.

## C ABI

`include/tebako/fs/embed.h` declares the handle-based embedding ABI —
the C face of the same `Image`:

```c
#include <tebako/fs/embed.h>

tebako_img *img = NULL;
if (tebako_img_open_file("assets.tfs", &img) != 0) {
    fprintf(stderr, "%s\n", tebako_img_last_error());
    return 1;
}
struct tebako_img_stat st;
tebako_img_stat(img, "css/site.css", &st);
char buf[512];
long long n = tebako_img_pread(img, "css/site.css", buf, sizeof(buf), 0);
tebako_img_close(img);
```

| Function | Purpose |
|----------|---------|
| `tebako_img_open_file(path, &img)` | open a local image file |
| `tebako_img_open_memory(data, size, &img)` | open from memory (bytes copied) |
| `tebako_img_open_lazy(fetch, userdata, size_bytes, &img)` | open through a range-fetch callback + opaque userdata |
| `tebako_img_stat(img, path, &st)` | metadata (`struct tebako_img_stat`: kind, perms, size, mtime) |
| `tebako_img_pread(img, path, buf, len, offset)` | positioned read; answers bytes read or -1 |
| `tebako_img_readdir(img, path, cb, userdata)` | visit direct children (`cb(userdata, name, is_dir)`) |
| `tebako_img_close(img)` | close the handle |
| `tebako_img_last_error()` | the thread's last named failure (empty after success); library-owned, valid until the next call |
| `tebako_img_abi_version()` | `TEBAKO_IMG_ABI_VERSION` (1) |

Returns are `0` (or a byte count) on success, `-1` on failure. On failure
the thread-local errno is set — readable through `tebako_get_errno()` /
`tebako_strerror()` from `include/tebako/fs/c_api.h`, the same channel
the `tebako_fs_*` mount family uses.

The lazy callback is:

```c
typedef long long (*tebako_img_fetch_fn)(void *userdata,
                                         unsigned long long offset,
                                         unsigned long long len,
                                         unsigned char *buf);
```

fill `buf[0..len]` with the image bytes at `[offset, offset + len)` and
answer the number written (short only at end of image), or a negative
value on failure. The library may call it from any thread while the
image is open, so the callback and its userdata must be safe to use
concurrently.

The header is the single authority; `crates/tfs/exports.txt` lists the
exported symbols and `crates/tfs/tests/embed_header.rs` asserts the two
agree in both directions (plus the constant and layout parity).

Compile the example (after `cargo build -p tfs`):

```sh
cc -I include examples/embedding/c/embed_read.c \
   -L target/debug -ltfs -Wl,-rpath,target/debug \
   -o embed_read
./embed_read path/to/image.lmfs
```

`crates/tfs/tests/embed_c_abi.rs` does exactly this with the system C
compiler against the built cdylib and checks the observable answers.
`include/tebako/fs/c_api.h` remains the process-global mount surface
(`tebako_fs_*`), which is what the tebako runtime itself links.

## Limits

- **Read-only.** The format backends never write (spec 00 invariant 5).
  A file opened through `Image` cannot be modified; there is no write
  verb in the Rust or C embedding surface.
- **Transforms are Rust-only.** Copy-on-write overlays and ENC
  decryption stack *above* the format backend (spec 11 §4, spec 39 §2)
  and exist only in the Rust layer: `Image::open_cow` for the COW
  composite, and `Image::into_backend()` → `tfs::CowBackend::new` /
  `tfs::EncBackend::new` (the `enc` cargo feature) →
  `Image::from_backend` for any other stack. The C embedding ABI is
  read-only and exposes no transform.
- **One image per handle.** An `Image` is one image; composition across
  images is the mount table's job (`tebako_fs_*`), or several `Image`
  values side by side in your process.
- **Lazy = LimniFS.** Other formats open eagerly from a file, memory, or
  a file-region (the mount constructors).
- **Trust is a fetch-time decision.** Verify the image's sha256 or
  signature when you fetch/install it (docs/verify-on-the-receiving-side.md,
  docs/replay-evidence.md); embedding reads the bytes it was given and
  never verifies per read.
- **Backend licenses.** Backend selection changes a consumer's
  obligations, stated and never softened (spec 11 §8): LimniFS is pure
  Rust (no C dependency), ZIP is BSD; the vendored DwarFS backend
  (`vendored-dwarfs`) is GPL-3.0 and squashfs-tools-ng
  (`vendored-squashfs`) is LGPL-3.0. Build with
  `default-features = false, features = ["backend-limnifs"]` for a
  pure-Rust, license-clean embedding.

## Examples

| Example | What it shows |
|---------|---------------|
| `crates/tfs/examples/asset_server.rs` | a tiny static-asset HTTP server serving files from one image (std `TcpListener`, no dependencies) |
| `crates/tfs/examples/sqlite_reader.rs` | the read-only file-cursor a SQLite VFS (`xRead`/`xFileSize`) maps onto `Image::read`/`stat`, decoding the database header it reads |
| `crates/tfs/examples/font_list.rs` | a font loader over a `kind: data` slice: walks the tree, reads SFNT headers + the `name` table with positioned reads |
| `examples/embedding/c/embed_read.c` | the C consumer: open from file, memory and a lazy callback; stat, pread, readdir, close, the named last error |

Build the Rust examples with `cargo build -p tfs --examples`; run them
with `cargo run -p tfs --example <name> -- <args>`. See
`examples/embedding/README.md` for the exact commands.

### The SQLite recipe

SQLite has no "open inside an image" entry point, and it does not need
one: a `sqlite3_vfs` with `sqlite3_io_methods` is asked for positioned
reads only.

- `xOpen` / `xFileSize`: `sqlite3_io_methods.xFileSize` → `Image::stat(db_path).size`.
- `xRead(buf, amount, offset)`: `Image::read(db_path, &mut buf[..amount], offset)`.
- `xWrite`, `xTruncate`, `xSync`: fail — the image is read-only
  (`SQLITE_READONLY`).
- `xLock`, `xUnlock`, `xCheckReservedLock`: no-ops for a read-only image.
- `xAccess`: `Image::stat` (ENOENT means absent).
- Register the VFS (`sqlite3_vfs_register`) and open with
  `sqlite3_open_v2(path, &db, SQLITE_OPEN_READONLY, "<vfs-name>")` using
  the in-image path as `path`. SQLite addresses a database by byte
  offset, and so does the image, so every page read is one `pread` —
  and over a lazy image, only the touched pages are fetched.

`crates/tfs/examples/sqlite_reader.rs` ships the cursor half of that
recipe (`ImageFile::x_read` / `file_size`) with no SQLite dependency
linked, and decodes the header it reads through it.

## Spec

The owning section is spec 11 §8 ("libtfs for everyone"): ONE engine
(Rust), ONE machine contract, thin per-language adapters. The lazy seam
is spec 39 §2 (the byte-source mount-source kind). The C ABI export
surface is spec 11 §7.
